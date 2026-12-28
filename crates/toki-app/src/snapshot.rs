//! `toki-battle-snap`: plays a button script (see [`script`]) with the real stage, fighters and
//! effects, and saves pictures of some of its ticks. No window opens, so it also works with
//! software Vulkan (lavapipe).
//!
//! Every tick is drawn as the game window draws it, because the effects move on with the frames.
//!
//! With a name that ends in `.wav` it saves what the battle sounds like instead, faster than it
//! would play.

use std::sync::Arc;

use glam::Vec3;
use toki_formats::png;
use toki_formats::stage_list::DEFAULT_STAGE;
use toki_render::Renderer;
use toki_render::menu::Page;
use toki_sim::{
    BattleCamera, BattleWorld, CameraOptions, CameraStick, CameraSystem, FIGHTER_HALF_HEIGHT,
    FlickAssist, PadLayout, script,
};

use crate::controls::ControlSettings;
use crate::options::Settings;
use crate::pause::{PauseMenu, Press};
use crate::{set_up_battle, stage_loader, upload_bundle};

type Error = Box<dyn std::error::Error>;

/// Frames after which nothing in the menu moves any more.
const SETTLED: u32 = 60;

const USAGE: &str = "usage: toki-battle-snap <data.cpk> <out.png> --script SCRIPT --ticks N[,N...]
    [--stage CODE] [--size WxH] [--distance M] [--height M] [--eye X,Y,Z --look X,Y,Z] [--menu PRESSES[,...]]
       toki-battle-snap <data.cpk> <out.wav> --script SCRIPT --ticks LAST [...]
Several ticks save out_N.png each; the sound goes up to the last. --distance puts the target that far ahead,
--height lifts the first fighter into the air above it. --eye and --look
place the camera from the first fighter's feet: right, up and towards the target; without them the
battle camera films. --menu shows the pause menu after these presses: u, d, l and r for the directions,
a, b, x and y for the buttons, - for none. Several save out_menu_N.png each. With +N at the end, N frames
after the last press, while the menu still moves.";

struct Options {
    cpk: String,
    out: String,
    script: Vec<script::Step>,
    ticks: Vec<u64>,
    stage: String,
    size: (u32, u32),
    distance: Option<f32>,
    height: Option<f32>,
    view: Option<(Vec3, Vec3)>,
    /// One picture for each of these.
    menus: Vec<(Vec<Press>, u32)>,
}

fn vec3(text: &str) -> Result<Vec3, Error> {
    let v: Vec<f32> = text.split(',').map(str::parse).collect::<Result<_, _>>()?;
    let v: [f32; 3] = v.try_into().map_err(|_| "expected X,Y,Z")?;
    Ok(v.into())
}

/// Presses in the menu, and frames after the last one.
fn presses(text: &str) -> Result<(Vec<Press>, u32), Error> {
    let (text, frames) = match text.split_once('+') {
        Some((text, frames)) => (text, frames.parse()?),
        None => (text, SETTLED),
    };
    let press = |letter| {
        Ok(match letter {
            'u' => Press::Up,
            'd' => Press::Down,
            'l' => Press::Left,
            'r' => Press::Right,
            'a' => Press::Confirm,
            'b' => Press::Back,
            'x' => Press::Default,
            'y' => Press::Replay,
            _ => return Err(format!("{letter} is not a press").into()),
        })
    };
    let presses = text.chars().filter(|c| *c != '-').map(press);
    Ok((presses.collect::<Result<_, Error>>()?, frames))
}

/// Shows the menu after these presses, so many frames after the last one.
fn show_menu(renderer: &mut Renderer, presses: &[Press], frames: u32, seconds: &mut f32) {
    let mut menu = PauseMenu::new(true, &ControlSettings::default(), &Settings::default());
    let mut run = |page: Option<Page>, frames: u32| {
        for _ in 0..=frames {
            renderer.set_menu(page.clone(), *seconds);
            *seconds += 1.0 / 60.0;
        }
    };
    run(None, SETTLED);
    let mut page = Some(menu.view());
    for press in presses {
        run(page, SETTLED);
        page = match menu.press(*press) {
            Some(_) => None,
            None => Some(menu.view()),
        };
    }
    run(page, frames);
}

fn options(mut args: impl Iterator<Item = String>) -> Result<Options, Error> {
    let mut files = Vec::new();
    let (mut eye, mut look) = (None, None);
    let mut o = Options {
        cpk: String::new(),
        out: String::new(),
        script: Vec::new(),
        ticks: Vec::new(),
        stage: DEFAULT_STAGE.to_owned(),
        size: (1280, 720),
        distance: None,
        height: None,
        view: None,
        menus: Vec::new(),
    };
    while let Some(arg) = args.next() {
        if !arg.starts_with("--") {
            files.push(arg);
            continue;
        }
        let value = args.next().ok_or(USAGE)?;
        match arg.as_str() {
            "--script" => o.script = script::parse(&value).map_err(|w| format!("{w}?"))?,
            "--ticks" => o.ticks = value.split(',').map(str::parse).collect::<Result<_, _>>()?,
            "--stage" => o.stage = value,
            "--size" => {
                let (w, h) = value.split_once('x').ok_or(USAGE)?;
                o.size = (w.parse()?, h.parse()?);
            }
            "--distance" => o.distance = Some(value.parse()?),
            "--height" => o.height = Some(value.parse()?),
            "--menu" => o.menus = value.split(',').map(presses).collect::<Result<_, _>>()?,
            "--eye" => eye = Some(vec3(&value)?),
            "--look" => look = Some(vec3(&value)?),
            _ => return Err(USAGE.into()),
        }
    }
    o.view = eye.zip(look);
    [o.cpk, o.out] = files.try_into().map_err(|_| USAGE)?;
    if o.ticks.is_empty() || o.view.is_none() && (eye.is_some() || look.is_some()) {
        return Err(USAGE.into());
    }
    Ok(o)
}

/// Puts the target `distance` metres before the first fighter, on the ground there.
fn place_target(world: &mut BattleWorld, distance: f32) {
    let ahead = world.fighters[0].facing.with_y(0.0).normalize_or(Vec3::Z);
    let body = world.fighters[1].body;
    let feet = world.fighters[0].position + ahead * distance - Vec3::Y * FIGHTER_HALF_HEIGHT;
    let height = world.terrain.spawn_height(feet, body);
    let target = &mut world.fighters[1];
    target.position = feet.with_y(height + FIGHTER_HALF_HEIGHT);
    target.facing = -ahead;
}

/// Samples per second of the sound it saves.
const SOUND_RATE: u32 = 48_000;

/// Saves the sound of the battle up to the last of the ticks.
fn record(
    o: &Options,
    bundle: &stage_loader::BattleBundle,
    mut world: BattleWorld,
    mut cameras: CameraSystem,
) -> Result<(), Error> {
    let (player, mut mixer) = toki_audio::mixer::mixer(SOUND_RATE);
    player.set_volumes(crate::sound::volumes_from_env(|name| {
        std::env::var(name).ok()
    }));
    let mut sound = toki_audio::battle::BattleSound::new(player);
    sound.begin(bundle.sounds.clone());
    let last = o.ticks.iter().copied().max().unwrap_or(0);
    let mut samples = Vec::new();
    let mut tick_samples = vec![0.0; SOUND_RATE as usize / 60 * 2];
    let steps = o
        .script
        .iter()
        .flat_map(|s| (0..s.frames).map(move |i| (s, i == 0)));
    for (step, first) in steps {
        if world.tick >= last {
            break;
        }
        if first {
            step.begin(&mut world);
        }
        let input = step.input(&world);
        step.tick(&mut world, input);
        cameras.update(&world, &CameraStick::default());
        let mut camera = BattleCamera::default();
        camera.show(&cameras.pose());
        log::debug!("tick {}", world.tick);
        sound.note_tick(&world, world.player_index, false);
        sound.listen(camera.eye, camera.target);
        mixer.render(&mut tick_samples);
        samples.extend(tick_samples.iter().map(|s| (s * 32767.0) as i16));
    }
    std::fs::write(&o.out, wav(&samples))?;
    log::info!("wrote {}: {} ticks", o.out, world.tick);
    Ok(())
}

/// A stereo file with 16 bits per sample.
fn wav(samples: &[i16]) -> Vec<u8> {
    let len = samples.len() as u32 * 2;
    let mut file = Vec::with_capacity(44 + len as usize);
    file.extend(b"RIFF");
    file.extend((36 + len).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // Plain samples, two channels.
    file.extend(1u16.to_le_bytes());
    file.extend(2u16.to_le_bytes());
    file.extend(SOUND_RATE.to_le_bytes());
    file.extend((SOUND_RATE * 4).to_le_bytes());
    file.extend(4u16.to_le_bytes());
    file.extend(16u16.to_le_bytes());
    file.extend(b"data");
    file.extend(len.to_le_bytes());
    file.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    file
}

pub fn run(args: impl Iterator<Item = String>) -> Result<(), Error> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
    )
    .init();
    let o = options(args)?;
    let bundle = stage_loader::load_battle_from_cpk(o.cpk.as_ref(), &o.stage)?;

    let mut world = BattleWorld::new_training_arena();
    let (camera_params, camera_stage) = set_up_battle(&mut world, &bundle, 0);
    // Scripts name the game's buttons, for both fighters.
    for fighter in &mut world.fighters {
        fighter.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
    }
    if let Some(distance) = o.distance {
        place_target(&mut world, distance);
    }
    if let Some(height) = o.height {
        let fighter = &mut world.fighters[0];
        fighter.airborne = true;
        fighter.position.y += height;
    }
    let mut cameras = CameraSystem::new(CameraOptions::default());
    cameras.set_stage(camera_params, Arc::new(camera_stage));
    cameras.reset(&world);

    if o.out.ends_with(".wav") {
        return record(&o, &bundle, world, cameras);
    }

    let (width, height) = o.size;
    let mut renderer = pollster::block_on(Renderer::offscreen(width, height))?;
    upload_bundle(&mut renderer, &bundle);
    let mut menus: Vec<_> = o.menus.iter().map(Some).collect();
    if menus.is_empty() {
        menus.push(None);
    }
    let mut menu_seconds = 0.0;

    let feet = world.fighters[0].position - Vec3::Y * FIGHTER_HALF_HEIGHT;
    let ahead = world.fighters[0].facing.with_y(0.0).normalize_or(Vec3::Z);
    let right = Vec3::Y.cross(ahead);
    let mut camera = BattleCamera::default();
    let last = o.ticks.iter().copied().max().unwrap_or(0);
    for step in &o.script {
        step.begin(&mut world);
        for _ in 0..step.frames {
            if world.tick >= last {
                return Ok(());
            }
            let input = step.input(&world);
            step.tick(&mut world, input);
            cameras.update(&world, &CameraStick::default());
            camera.show(&cameras.pose());
            camera.alone = cameras.alone(&world, world.player_index);
            camera.inside = cameras.inside(world.player_index);
            if let Some((eye, look)) = o.view {
                let place = |p: Vec3| feet + right * p.x + Vec3::Y * p.y + ahead * p.z;
                camera.eye = place(eye);
                camera.target = place(look);
                camera.up = Vec3::Y;
                camera.roll = 0.0;
            }
            // The frames in between only move the effects on.
            let wanted = o.ticks.contains(&world.tick);
            let shrink = if wanted { 1 } else { 16 };
            renderer.resize(width.div_ceil(shrink), height.div_ceil(shrink));
            if !wanted {
                renderer.render_picture(&world, &camera, 0)?;
                continue;
            }
            let stem = o.out.strip_suffix(".png").unwrap_or(&o.out);
            let tick = match o.ticks[..] {
                [_] => String::new(),
                _ => format!("_{}", world.tick),
            };
            for (i, menu) in menus.iter().enumerate() {
                if let Some((presses, frames)) = menu {
                    show_menu(&mut renderer, presses, *frames, &mut menu_seconds);
                }
                let picture = renderer.render_picture(&world, &camera, 0)?;
                let menu = match menus[..] {
                    [_] => String::new(),
                    _ => format!("_menu_{i}"),
                };
                let path = format!("{stem}{tick}{menu}.png");
                std::fs::write(&path, png::encode(width, height, &picture))?;
                log::info!("wrote {path}");
            }
            log::info!("tick {}: {} shots", world.tick, world.shots.len());
        }
    }
    Err(format!("the script ends before tick {last}").into())
}

//! `toki-battle-snap`: plays a button script (see [`script`]) with the real stage, fighters and
//! effects, and saves pictures of some of its ticks. No window opens, so it also works with
//! software Vulkan (lavapipe).
//!
//! Every tick is drawn as the game window draws it, because the effects move on with the frames.

use std::sync::Arc;

use glam::Vec3;
use toki_formats::png;
use toki_formats::stage_list::DEFAULT_STAGE;
use toki_render::Renderer;
use toki_sim::{
    BattleCamera, BattleWorld, CameraOptions, CameraStick, CameraSystem, FIGHTER_HALF_HEIGHT,
    FlickAssist, PadLayout, script,
};

use crate::{set_up_battle, stage_loader, upload_bundle};

type Error = Box<dyn std::error::Error>;

const USAGE: &str = "usage: toki-battle-snap <data.cpk> <out.png> --script SCRIPT --ticks N[,N...]
    [--stage CODE] [--size WxH] [--distance M] [--height M] [--eye X,Y,Z --look X,Y,Z]
Several ticks save out_N.png each. --distance puts the target that far ahead,
--height lifts the first fighter into the air above it. --eye and --look
place the camera from the first fighter's feet: right, up and towards the target; without them the
battle camera films.";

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
}

fn vec3(text: &str) -> Result<Vec3, Error> {
    let v: Vec<f32> = text.split(',').map(str::parse).collect::<Result<_, _>>()?;
    let v: [f32; 3] = v.try_into().map_err(|_| "expected X,Y,Z")?;
    Ok(v.into())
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

pub fn run(args: impl Iterator<Item = String>) -> Result<(), Error> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
    )
    .init();
    let o = options(args)?;
    let bundle = stage_loader::load_battle_from_cpk(o.cpk.as_ref(), &o.stage)?;

    let mut world = BattleWorld::new_training_arena();
    let (camera_params, camera_stage) = set_up_battle(&mut world, &bundle, 0);
    world.fighters[0].set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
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

    let (width, height) = o.size;
    let mut renderer = pollster::block_on(Renderer::offscreen(width, height))?;
    upload_bundle(&mut renderer, &bundle);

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
            let picture = renderer.render_picture(&world, &camera, 0)?;
            if !wanted {
                continue;
            }
            let path = match o.ticks[..] {
                [_] => o.out.clone(),
                _ => {
                    let stem = o.out.strip_suffix(".png").unwrap_or(&o.out);
                    format!("{stem}_{}.png", world.tick)
                }
            };
            std::fs::write(&path, png::encode(width, height, &picture))?;
            log::info!(
                "tick {}: {} shots, wrote {path}",
                world.tick,
                world.shots.len()
            );
        }
    }
    Err(format!("the script ends before tick {last}").into())
}

//! `toki-snap`: renders one character offscreen to a PNG, alone or on a
//! stage, to compare the game's translated shaders with the engine's own.
//!
//! ```text
//! toki-snap <data.cpk> <out.png> [--chara GOK] [--costume 0] [--excac FILE] [--engine]
//!           [--size 512x768] [--yaw DEG] [--frame N] [--stage BFsei]
//!           [--eye X,Y,Z] [--look X,Y,Z] [--at X,Y,Z] [--time SECONDS]
//!           [--shader-cache FILE] [--no-color-correction] [--no-shadows] [--mod DIR]
//!           [--no-culling] [--profile FRAMES] [--hud] [--hud-state H,K,S] [--hud-exact]
//!           [--hud-buff] [--health SHARE] [--lock-on X,Y,Z] [--combo HITS] [--palette 1|2|3] [--training]
//! ```
//!
//! `--health 0.3` shows the character as beaten up as it is in battle with that share of
//! its health.
//!
//! `--hud` adds the battle HUD of a new training battle, with the game's bars
//! from the `data1.cpk` beside the CPK, and `--hud-exact` the numbers on them. `--hud-state 0.4,0.6,0.3`
//! shows both fighters just after they dropped to these shares of their health,
//! ki and stamina; without stamina they are in a stamina break.
//!
//! `--hud-buff` gives the player a buff, poison and slowness, whose icons show under the
//! bars.
//!
//! `--combo 12` adds the hits of a combo next to the cursor of `--lock-on`.
//! `--training` adds the displays of training mode with an example.
//!
//! `--palette 1` adds the skill palette with the names of some supers, and
//! `--palette 2` with skills behind the ultimate button. The last row is one
//! that can't be used.
//!
//! `--mod` names a folder of loose files that replace those under `data/`
//! in the CPK, laid out the same way (`DIR/chara/GOK/...`).
//!
//! `--profile` draws that many frames and prints how long the GPU takes for
//! each part of them (the median, each part on its own).
//!
//! Reads the character and `adam_shader/*.emz` in place from the CPK. Works
//! on any wgpu adapter, including software Vulkan (lavapipe).

use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};

use glam::{Mat4, Quat, Vec3};
use toki_formats::bac::BacFile;
use toki_formats::bcs::Bcs;
use toki_formats::camera::{CHARA_MODEL_PATH, CharaFiles};
use toki_formats::chara::{CharaDef, build_character};
use toki_formats::costume_item::Wardrobe;
use toki_formats::cpk::{CpkEntry, CpkReader};
use toki_formats::dds;
use toki_formats::eepk::EepkFile;
use toki_formats::emb::Emb;
use toki_formats::excac::{Character, PRESET_COUNT};
use toki_formats::fmp::Fmp;
use toki_formats::hci::CharaImages;
use toki_formats::png;
use toki_formats::shader_archive::{ShaderArchive, archive_paths};
use toki_formats::stage::{DYN_TOON_LIGHT_PATH, StageAsset, StageDef, build_stage, map_path};
use toki_formats::wgsl_cache::WgslCache;
use toki_render::bg_edge::BgEdgePass;
use toki_render::camera::{CameraUniform, SceneTargets, SceneView};
use toki_render::chara::{CharaGpu, CharaPipeline};
use toki_render::chara_edge::stencil_reference;
use toki_render::combo_counter::{ComboCounter, ComboCounterArt};
use toki_render::game_shader::GameShaderCache;
use toki_render::gauge::{GaugeArt, Gauges};
use toki_render::hud::{self, HudPass};
use toki_render::hud_font::own_font;
use toki_render::lighting::{DynamicPointLight, SceneLighting, assign_light_chara};
use toki_render::lock_cursor::{LockCursor, LockCursorArt};
use toki_render::low_rez::{LowRezPass, SubScene};
use toki_render::post::{self, PostPass, SCENE_FORMAT};
use toki_render::reflection::{MirrorImage, ReflectionMap};
use toki_render::scene_depth::SceneDepth;
use toki_render::screen_reflection::ScreenReflection;
use toki_render::shadow::{ShadowFrame, ShadowMap, ShadowQuality};
use toki_render::skill_palette::{Page, SkillPalette, SkillPaletteArt, SkillRow, WHILE_OUT};
use toki_render::sprite::SpritePass;
use toki_render::sspl::{SsplPass, has_stage_lights};
use toki_render::stage::StageGpu;
use toki_render::sub_buffer::{CharaSubBufferParams, CharaSubBufferPass};
use toki_render::training_hud::{TrainingDisplay, TrainingHud, TrainingHudArt};
use toki_render::vfx::effect::{VfxCamera, VfxOwnerState};
use toki_render::vfx::loader::{build_vfx_package, package_dependency_paths};
use toki_render::vfx::{PlayVfxParams, VfxSystem};
use toki_render::{DEPTH_FORMAT as DEPTH, begin_main_pass};
use toki_sim::input::pad;
use toki_sim::{BattleWorld, CharaSubBuffer};
use wgpu::util::DeviceExt;

type Error = Box<dyn std::error::Error>;

const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

fn vec3(s: &str) -> Result<Vec3, Error> {
    let v = s
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<f32>, _>>()?;
    let v: [f32; 3] = v.try_into().map_err(|_| "expected X,Y,Z")?;
    Ok(v.into())
}

/// `data.cpk`, with loose files from a mod's folder on top.
struct GameFiles {
    cpk: CpkReader<BufReader<File>>,
    loose: HashMap<String, PathBuf>,
}

impl GameFiles {
    fn read(&mut self, path: &str) -> Result<Vec<u8>, Error> {
        match self.loose.get(&path.to_ascii_lowercase()) {
            Some(file) => Ok(std::fs::read(file)?),
            None => self.cpk.read(path),
        }
    }

    /// Makes the files under `dir` replace those under `path` in the archive.
    fn add_loose(&mut self, dir: &Path, path: &str) -> Result<(), Error> {
        for item in std::fs::read_dir(dir)? {
            let item = item?;
            let path = format!("{path}/{}", item.file_name().to_string_lossy());
            if item.file_type()?.is_dir() {
                self.add_loose(&item.path(), &path)?;
            } else {
                self.loose.insert(path.to_ascii_lowercase(), item.path());
                self.cpk.toc.insert(CpkEntry {
                    path,
                    offset: 0,
                    stored_size: 0,
                    extract_size: 0,
                });
            }
        }
        Ok(())
    }
}

fn load_stage(game: &mut GameFiles, code: &str) -> Result<StageAsset, Error> {
    let map = map_path(code);
    let def = if game.cpk.toc.find(&map).is_some() {
        StageDef::from_fmp(code, &Fmp::parse(&game.read(&map)?)?)
    } else {
        StageDef::resolve(&game.cpk.toc, code).ok_or("stage not found")?
    };
    let mut files = HashMap::new();
    for path in def.required_paths().into_iter().chain(def.optional_paths()) {
        if game.cpk.toc.find(&path).is_some() {
            let bytes = game.read(&path)?;
            files.insert(path, bytes);
        }
    }
    let stage = build_stage(&def, &|p: &str| files.get(p).map(Vec::as_slice))?;
    for w in &stage.warnings {
        log::warn!("stage {code}: {w}");
    }
    Ok(stage)
}

/// The game's bars, from the `data1.cpk` beside `data.cpk`.
fn gauge_art(cpk_path: &Path) -> Result<GaugeArt, Error> {
    let file = File::open(cpk_path.with_file_name("data1.cpk"))?;
    let mut cpk = CpkReader::open(BufReader::new(file))?;
    let [ems, emb] = GaugeArt::PATHS.map(|p| cpk.read(p));
    let mut art = GaugeArt::parse(&ems?, &emb?)?;
    let mut images = CharaImages::default();
    for path in CharaImages::paths() {
        images.add(&cpk.read(&path)?)?;
    }
    // The player is Goku in his first costume.
    let emb = cpk.read(&CharaImages::texture_path("GOK"))?;
    art.read_portrait(0, &images, (0, 0), [], &emb)?;
    Ok(art)
}

fn lock_cursor_art(cpk_path: &Path) -> Result<LockCursorArt, Error> {
    let file = File::open(cpk_path.with_file_name("data1.cpk"))?;
    let mut cpk = CpkReader::open(BufReader::new(file))?;
    let [ems, emb] = LockCursorArt::PATHS.map(|p| cpk.read(p));
    Ok(LockCursorArt::parse(&ems?, &emb?)?)
}

fn training_hud_art(cpk_path: &Path) -> Result<TrainingHudArt, Error> {
    let cpk = cpk_path.with_file_name("data1.cpk");
    let mut cpk = CpkReader::open(BufReader::new(File::open(cpk)?))?;
    let [ems, emb, font] = TrainingHudArt::PATHS.map(|p| cpk.read(p));
    Ok(TrainingHudArt::parse([&ems?, &emb?, &font?])?)
}

fn combo_counter_art(cpk_path: &Path) -> Result<ComboCounterArt, Error> {
    let file = File::open(cpk_path.with_file_name("data1.cpk"))?;
    let mut cpk = CpkReader::open(BufReader::new(file))?;
    let [ems, emb] = ComboCounterArt::PATHS.map(|p| cpk.read(p));
    Ok(ComboCounterArt::parse(&ems?, &emb?)?)
}

fn skill_palette_art(cpk_path: &Path) -> Result<SkillPaletteArt, Error> {
    let file = File::open(cpk_path.with_file_name("data1.cpk"))?;
    let mut cpk = CpkReader::open(BufReader::new(file))?;
    let [ems, emb] = SkillPaletteArt::PATHS.map(|p| cpk.read(p));
    Ok(SkillPaletteArt::parse(&ems?, &emb?)?)
}

/// Rows to look at, as a battle would give them.
fn sample_rows(page: Page) -> [SkillRow; 4] {
    let names = match page {
        Page::Supers => [
            "Meteor Crash",
            "Kamehameha",
            "Dragon Fist",
            "Instant Transmission",
        ],
        Page::WhileOut => WHILE_OUT,
        Page::Ultimates => ["Spirit Bomb", "Super Kamehameha", "Super Saiyan", "Evasive"],
    };
    let buttons = [pad::NORTH, pad::WEST, pad::EAST, pad::SOUTH];
    std::array::from_fn(|i| SkillRow {
        name: names[i].to_owned(),
        is_usable: i != 3,
        button: buttons[i],
    })
}

/// Gives both fighters these shares of their health, ki and stamina.
fn set_hud_state(world: &mut BattleWorld, state: Vec3) {
    for f in &mut world.fighters {
        // Goku's at level 199.
        (f.max_health, f.max_ki, f.max_stamina) = (4995.0, 1194.0, 1295.0);
        f.health = f.max_health * state.x;
        f.ki = f.max_ki * state.y;
        f.stamina = f.max_stamina * state.z;
        if f.stamina <= 0.0 {
            f.stats
                .start_stamina_break(0.0, &mut f.stamina, f.max_stamina);
            f.stamina = f.max_stamina * 0.5;
        }
    }
}

fn main() -> Result<(), Error> {
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("info,wgpu_core=warn,wgpu_hal=warn,naga=warn"),
    )
    .init();
    let mut args = std::env::args().skip(1);
    let mut positional = Vec::new();
    let mut overrides: Vec<(String, Vec<f32>)> = Vec::new();
    let mut excac = None;
    let (mut chara, mut costume, mut engine, mut size, mut yaw, mut frame) = (
        "GOK".to_owned(),
        0u32,
        false,
        (512u32, 768u32),
        180.0f32,
        0.0f32,
    );
    let (mut stage_code, mut shader_cache): (Option<String>, Option<String>) = (None, None);
    let mut color_correction = true;
    let mut glare = true;
    let enhanced_water = toki_render::graphics::enhanced();
    let mut shadows = true;
    let mut culling = true;
    let mut show_hud = false;
    let mut hud_state: Option<Vec3> = None;
    let mut hud_exact = false;
    let mut health = 1.0;
    let mut hud_buff = false;
    let mut lock_target: Option<Vec3> = None;
    let mut combo = 0;
    let mut training = false;
    let mut palette_page: Option<Page> = None;
    let mut profile = 0usize;
    let mut mod_dir: Option<String> = None;
    let mut vfx_spec: Option<(String, u32, u32)> = None;
    let mut vfx_vel = Vec3::ZERO;
    let mut bac_trans2_spec: Option<(String, usize, i32)> = None;
    let mut clip: Option<usize> = None;
    let (mut eye, mut look, mut at, mut time) = (
        Vec3::new(0.0, 1.0, -3.2),
        Vec3::new(0.0, 0.95, 0.0),
        Vec3::ZERO,
        0.0f32,
    );
    while let Some(a) = args.next() {
        match a.as_str() {
            "--chara" => chara = args.next().ok_or("--chara")?,
            "--excac" => excac = Some(args.next().ok_or("--excac FILE")?),
            "--costume" => costume = args.next().ok_or("--costume")?.parse()?,
            "--engine" => engine = true,
            "--no-color-correction" => color_correction = false,
            "--no-glare" => glare = false,
            "--no-shadows" => shadows = false,
            "--no-culling" => culling = false,
            "--hud" => show_hud = true,
            "--hud-state" => {
                show_hud = true;
                hud_state = Some(vec3(&args.next().ok_or("--hud-state H,K,S")?)?);
            }
            "--health" => health = args.next().ok_or("--health SHARE")?.parse()?,
            "--hud-exact" => (show_hud, hud_exact) = (true, true),
            "--hud-buff" => (show_hud, hud_buff) = (true, true),
            "--lock-on" => {
                lock_target = Some(vec3(&args.next().ok_or("--lock-on X,Y,Z")?)?);
            }
            "--training" => training = true,
            "--combo" => combo = args.next().ok_or("--combo HITS")?.parse()?,
            "--palette" => {
                palette_page = Some(match args.next().ok_or("--palette 1|2|3")?.as_str() {
                    "1" => Page::Supers,
                    "2" => Page::Ultimates,
                    "3" => Page::WhileOut,
                    _ => return Err("--palette 1|2|3".into()),
                });
            }
            "--profile" => profile = args.next().ok_or("--profile")?.parse()?,
            "--mod" => mod_dir = Some(args.next().ok_or("--mod")?),
            "--vfx" => {
                // e.g. data/vfx/cmn/BTL_AURA.eepk:31:15
                let s = args.next().ok_or("--vfx PATH:ID:TICKS")?;
                let mut parts = s.split(':');
                let p = parts.next().ok_or("--vfx PATH")?.to_owned();
                let id: u32 = parts.next().ok_or("--vfx ID")?.parse()?;
                let ticks: u32 = parts.next().unwrap_or("12").parse()?;
                vfx_spec = Some((p, id, ticks));
            }
            "--vfx-vel" => vfx_vel = vec3(&args.next().ok_or("--vfx-vel")?)?,
            "--bac-trans2" => {
                // e.g. data/chara/CMN/CMN.bac:700:4
                let s = args.next().ok_or("--bac-trans2 PATH:ENTRY:FRAME")?;
                let mut parts = s.split(':');
                let p = parts.next().ok_or("--bac-trans2 PATH")?.to_owned();
                let entry: usize = parts.next().ok_or("--bac-trans2 ENTRY")?.parse()?;
                let f: i32 = parts.next().ok_or("--bac-trans2 FRAME")?.parse()?;
                bac_trans2_spec = Some((p, entry, f));
            }
            "--clip" => clip = Some(args.next().ok_or("--clip")?.parse()?),
            "--stage" => stage_code = Some(args.next().ok_or("--stage")?),
            "--shader-cache" => shader_cache = Some(args.next().ok_or("--shader-cache")?),
            "--eye" => eye = vec3(&args.next().ok_or("--eye")?)?,
            "--look" => look = vec3(&args.next().ok_or("--look")?)?,
            "--at" => at = vec3(&args.next().ok_or("--at")?)?,
            "--time" => time = args.next().ok_or("--time")?.parse()?,
            // --set g_vColor2_PS=0,0,0,1
            "--set" => {
                let v = args.next().ok_or("--set")?;
                let (name, values) = v.split_once('=').ok_or("--set NAME=a,b,c,d")?;
                let values = values
                    .split(',')
                    .map(str::parse)
                    .collect::<Result<Vec<f32>, _>>()?;
                overrides.push((name.to_owned(), values));
            }
            "--yaw" => yaw = args.next().ok_or("--yaw")?.parse()?,
            "--frame" => frame = args.next().ok_or("--frame")?.parse()?,
            "--size" => {
                let v = args.next().ok_or("--size")?;
                let (w, h) = v.split_once('x').ok_or("--size WxH")?;
                size = (w.parse()?, h.parse()?);
            }
            _ => positional.push(a),
        }
    }
    let [cpk_path, out_path] = &positional[..] else {
        eprintln!(
            "usage: toki-snap <data.cpk> <out.png> [--chara GOK] [--costume 0] [--engine] [--size WxH] [--yaw DEG] [--frame N] [--stage CODE] [--eye X,Y,Z] [--look X,Y,Z] [--at X,Y,Z] [--time S] [--shader-cache FILE] [--no-color-correction] [--no-shadows] [--mod DIR] [--no-culling] [--profile FRAMES] [--hud] [--hud-state H,K,S] [--hud-exact] [--hud-buff] [--lock-on X,Y,Z] [--combo HITS] [--palette 1|2|3] [--training]"
        );
        std::process::exit(2);
    };

    let mut game = GameFiles {
        cpk: CpkReader::open(BufReader::new(File::open(cpk_path)?))?,
        loose: HashMap::new(),
    };
    if let Some(dir) = &mod_dir {
        game.add_loose(Path::new(dir), "data")?;
        log::info!("{} files replaced or added by {dir}", game.loose.len());
    }
    let character = excac
        .map(|path| -> Result<_, Box<dyn std::error::Error>> {
            Ok(Character::parse(&std::fs::read(path)?)?)
        })
        .transpose()?;
    if let Some(character) = &character {
        chara = character.race.code().to_owned();
    }
    let paths = CharaFiles::find(&game.read(CHARA_MODEL_PATH)?, &chara);
    let bcs = Bcs::parse(&game.read(&paths.bcs)?)?;
    let def = if let Some(character) = &character {
        let wardrobe = Wardrobe::load(|path| game.read(path).ok())?;
        let look = wardrobe.look(
            character,
            &character.presets[costume as usize % PRESET_COUNT],
        );
        CharaDef::resolve_avatar(&game.cpk.toc, &chara, paths, &look, &bcs)
    } else {
        CharaDef::resolve(&game.cpk.toc, &chara, paths, costume, &bcs)
    };
    let def = def.ok_or("character or part set not found")?;
    let mut files = HashMap::new();
    for path in def.required_paths() {
        files.insert(path.clone(), game.read(&path)?);
    }
    let asset = build_character(&def, &|p: &str| files.get(p).map(Vec::as_slice))?;
    let stage = stage_code
        .map(|code| load_stage(&mut game, &code))
        .transpose()?;
    for w in &asset.warnings {
        log::warn!("{w}");
    }
    let mut archive = ShaderArchive::new();
    if !engine {
        let paths: Vec<String> =
            archive_paths(game.cpk.toc.entries.iter().map(|e| e.path.as_str()))
                .into_iter()
                .map(str::to_owned)
                .collect();
        log::info!("shader archives: {paths:?}");
        if enhanced_water {
            let name = toki_formats::shader_archive::ENHANCED_WATER_FILE;
            let path = (game.cpk.toc.entries.iter())
                .find(|e| e.path.to_ascii_lowercase().ends_with(name))
                .map(|e| e.path.clone())
                .ok_or(name)?;
            archive.add_file(&game.read(&path)?)?;
            archive.enhanced = true;
        }
        for p in &paths {
            archive.add_file(&game.read(p)?)?;
        }
    }

    let instance = wgpu::Instance::new(toki_render::instance_descriptor());
    let adapter =
        pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))?;
    log::info!("adapter: {:?}", adapter.get_info());
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;

    let (w, h) = size;
    let target = |format, usage| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[format.remove_srgb_suffix()],
            texture_binding_view_dimension: None,
        })
    };
    let color = target(
        COLOR,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
    );
    let depth = target(
        DEPTH,
        wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
    );

    let scene_entry = stage.as_ref().and_then(|s| s.lighting.scene.as_ref());
    let lighting = scene_entry.map_or_else(SceneLighting::fallback, SceneLighting::from_spm);
    let aspect = w as f32 / h as f32;
    let view = glam::camera::lh::view::look_at_mat4(eye, look, Vec3::Y);
    let projection =
        glam::camera::lh::proj::directx::perspective(40f32.to_radians(), aspect, 0.1, 5000.0);
    let shadow_map = ShadowMap::new(&device, ShadowQuality::default());
    let scene = SceneView {
        view,
        projection,
        eye,
        shadow: ShadowFrame::new(
            &lighting.shadow,
            lighting.stage_light.direction,
            view,
            projection,
            eye,
            look,
            &shadow_map,
        ),
        lighting: &lighting,
        time,
        screen: size,
        overrides: &overrides,
    };
    let camera = CameraUniform::new(&scene);
    let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytemuck::bytes_of(&camera),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let camera_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &camera_bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: camera_buffer.as_entire_binding(),
        }],
    });

    let mirror_image = if enhanced_water {
        MirrorImage::game(size)
    } else {
        MirrorImage::default()
    };
    let reflection = ReflectionMap::new(&device, &camera_bgl, SCENE_FORMAT, DEPTH, mirror_image);
    let water_noise = enhanced_water.then(|| toki_render::water_noise::WaterNoise::new(&device));
    let scene_depth = SceneDepth::new(&device);
    let targets = SceneTargets {
        camera_bgl: &camera_bgl,
        color_format: SCENE_FORMAT,
        depth_format: DEPTH,
        shadow: &shadow_map,
        reflection: &reflection,
        depth: &scene_depth,
        water_noise: water_noise.as_ref(),
    };
    let pipeline = CharaPipeline::new(&device, &targets);
    let saved = match &shader_cache {
        Some(path) => WgslCache::from_bytes(&std::fs::read(path).unwrap_or_default()),
        None => WgslCache::default(),
    };
    log::info!("{} saved shaders", saved.len());
    let started = std::time::Instant::now();
    let mut cache =
        (!engine).then(|| GameShaderCache::new(archive.into(), saved, SCENE_FORMAT, DEPTH));
    let mut stage_gpu = stage
        .as_ref()
        .map(|s| StageGpu::new(&device, &queue, &targets, s, cache.as_mut()));
    if let Some(s) = &mut stage_gpu {
        s.cull = culling;
    }
    let environment_toon = stage
        .as_ref()
        .and_then(|s| s.lighting.environment_toon.as_ref());
    let standalone_dyn_toon = if stage
        .as_ref()
        .and_then(|s| s.lighting.dyn_toon_light.as_ref())
        .is_none()
        && game.cpk.toc.find(DYN_TOON_LIGHT_PATH).is_some()
    {
        game.read(DYN_TOON_LIGHT_PATH)
            .ok()
            .and_then(|b| Emb::parse(&b).ok())
            .and_then(|emb| {
                emb.entries
                    .first()
                    .and_then(|e| dds::read_dds(&e.data).ok())
            })
    } else {
        None
    };
    let dyn_toon_light = stage
        .as_ref()
        .and_then(|s| s.lighting.dyn_toon_light.as_ref())
        .or(standalone_dyn_toon.as_ref());
    let mut gpu = CharaGpu::new(
        &device,
        &queue,
        &pipeline,
        &asset,
        cache.as_mut(),
        environment_toon,
        dyn_toon_light,
    );
    log::info!("uploaded in {:.2?}", started.elapsed());
    if let (Some(path), Some(blob)) = (
        &shader_cache,
        cache.as_mut().and_then(|c| c.wgsl_cache().take_unsaved()),
    ) {
        std::fs::write(path, blob)?;
    }
    log::info!(
        "{} of {} draws use the game's shaders",
        gpu.game_shader_draws(),
        asset.draws.len()
    );
    if let Some(cid) = clip {
        gpu.play_clip(cid, true, false, 0.0);
    }
    let model = Mat4::from_rotation_translation(Quat::from_rotation_y(yaw.to_radians()), at);
    gpu.update_pose(&queue, model, 0.0, glam::Quat::IDENTITY, frame);

    let mut vfx = VfxSystem::new(&device, &queue, &targets);
    vfx.set_environment_toon(&device, &queue, environment_toon);
    let vfx_camera = VfxCamera::from_view_proj(view, projection, eye);
    if let Some((eepk_path, effect_id, ticks)) = &vfx_spec {
        let eepk = EepkFile::parse(&game.read(eepk_path)?)?;
        let deps = package_dependency_paths(&eepk, eepk_path);
        let mut vfiles = HashMap::new();
        for p in deps {
            if game.cpk.toc.find(&p).is_some()
                && let Ok(b) = game.read(&p)
            {
                vfiles.insert(p, b);
            }
        }
        let pkg = build_vfx_package((0, 0), eepk_path, eepk, &|p| {
            vfiles.get(p).map(Vec::as_slice)
        });
        vfx.load_package(&device, &queue, &pkg);
        let mut cur_at = at - vfx_vel * (*ticks as f32);
        let make_owner = |pos: Vec3, gpu: &mut CharaGpu| {
            let m = Mat4::from_rotation_translation(Quat::from_rotation_y(yaw.to_radians()), pos);
            gpu.update_pose(&queue, m, 0.0, glam::Quat::IDENTITY, frame);
            let fwd = (Quat::from_rotation_y(yaw.to_radians()) * Vec3::NEG_Z).normalize();
            let bones = gpu.bone_world_matrices();
            let mut map = HashMap::new();
            map.insert(
                0u32,
                VfxOwnerState {
                    world_matrix: m,
                    rotation: Quat::from_rotation_y(yaw.to_radians()),
                    position: pos + Vec3::Y * 0.9,
                    forward: fwd,
                    up: Vec3::Y,
                    ground_height: 0.0,
                    scale: Vec3::ONE,
                    time_scale: 1.0,
                    bone_offsets: gpu.bone_offsets(&bones),
                    bones,
                },
            );
            map
        };
        let owners0 = make_owner(cur_at, &mut gpu);
        vfx.play(
            &PlayVfxParams {
                bank: 0,
                package_id: 0,
                effect_id: *effect_id,
                owner_id: Some(0),
                place: cur_at + Vec3::Y * 1.0,
                direction: (Quat::from_rotation_y(yaw.to_radians()) * Vec3::NEG_Z).normalize(),
                ground_height: 0.0,
                ..Default::default()
            },
            &owners0,
            &vfx_camera,
        );
        for _ in 0..*ticks {
            cur_at += vfx_vel;
            let owners = make_owner(cur_at, &mut gpu);
            vfx.update(1.0, &owners, &vfx_camera);
        }
        log::info!(
            "VFX {}:{effect_id} after {ticks} ticks -> active (ptcl, trc, obj) = {:?}, lights = {}",
            eepk_path,
            vfx.active_counts(),
            vfx.active_lights().len()
        );
    }

    let sub_buffer_params = if let Some((bac_path, entry_id, bac_frame)) = &bac_trans2_spec {
        let bac = BacFile::parse(&game.read(bac_path)?)?;
        let items = bac
            .entry(*entry_id)
            .map(|e| e.transparency2())
            .unwrap_or(&[]);
        // As a fight would get there: one update per frame.
        let mut state = CharaSubBuffer::default();
        for frame in 0..=*bac_frame {
            for item in items {
                let start = i32::from(item.hdr.start_time);
                if (start..start + i32::from(item.hdr.duration)).contains(&frame) {
                    state.run_item(item, frame as f32);
                }
            }
        }
        let params = CharaSubBufferParams::from(&state);
        log::info!(
            "BAC Type 0x17 {bac_path}[{entry_id}] @ frame {bac_frame} -> flags={:#x} slice={:?} skew={:?} tint={:?}",
            params.toon_flags,
            params.slice,
            params.skew_stripe,
            params.tint
        );
        params
    } else {
        CharaSubBufferParams::default()
    };

    // Twice, because the first frame also works out the material values.
    let dyn_lights: Vec<DynamicPointLight> = vfx
        .active_lights()
        .iter()
        .copied()
        .map(DynamicPointLight::from)
        .collect();
    let base_chara_light = lighting.chara_light_world(view);
    let (chara_light, dyn_toon) = assign_light_chara(
        base_chara_light,
        lighting.rim_color,
        gpu.chest_position().unwrap_or(at + Vec3::Y * 0.9),
        &dyn_lights,
    );
    for frame in ["first", "next"] {
        let started = std::time::Instant::now();
        gpu.update_game_constants_with_effects(
            &queue,
            &scene,
            |m| vfx.fighter_fade(0, m),
            chara_light,
            dyn_toon,
            sub_buffer_params,
            toki_sim::battle_damage(health),
        );
        if let Some(s) = &mut stage_gpu {
            s.update_game_constants(&queue, &scene);
        }
        log::info!(
            "{frame} frame: filled shader constants in {:.2?}",
            started.elapsed()
        );
    }
    vfx.prepare(&device, &queue, &scene, &vfx_camera, &[], cache.as_mut());

    if let Some(s) = &stage_gpu {
        let (visible, all) = s.draws_in_view();
        log::info!("{visible} of {all} stage draws in view");
    }

    let color_view = color.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_view = depth.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_only_view = depth.create_view(&wgpu::TextureViewDescriptor {
        aspect: wgpu::TextureAspect::DepthOnly,
        ..Default::default()
    });
    let sspl = SsplPass::new(&device, SCENE_FORMAT, DEPTH, &scene_depth);
    let sspl_active = has_stage_lights(&dyn_lights);
    let mut post = PostPass::new(&device, COLOR, w, h);
    let sub_buffer_pass = CharaSubBufferPass::new(&device, w, h);
    let low_rez = LowRezPass::new(&device, w, h, &depth_only_view);
    let bg_edge = BgEdgePass::new(&device, w, h);
    let correction = if color_correction {
        post::color_correction(&lighting.color_correction)
    } else {
        Mat4::IDENTITY
    };
    post.set_color_correction(&queue, correction);
    post.set_glare(&queue, &lighting.glare, glare);
    let screen_reflection = ScreenReflection::new(&device, enhanced_water);
    let sky = wgpu::Color {
        r: 0.735,
        g: 0.767,
        b: 0.797,
        a: 1.0,
    };
    let stage = stage_gpu.as_ref();
    let scene_color = post.scene_view();
    let scene_glare = post.glare_view();
    // The frame of `Renderer::render`, cut into parts that can be timed.
    type Part<'a> = (&'a str, &'a dyn Fn(&mut wgpu::CommandEncoder));
    let parts: [Part; 12] = [
        ("shadows", &|e| {
            let mut pass = shadow_map.begin(&queue, e, &scene.shadow, time);
            if shadows {
                if let Some(s) = stage {
                    s.draw_shadow(&mut pass);
                }
                gpu.draw_shadow(&mut pass, &pipeline);
            }
        }),
        ("reflected sky", &|e| {
            if let Some(s) = stage {
                s.draw_reflection(&queue, e, &reflection, &scene);
            }
            if let Some(noise) = &water_noise {
                noise.draw(&queue, e, time);
            }
        }),
        ("solid stage", &|e| {
            let mut pass = begin_main_pass(e, scene_color, scene_glare, &depth_view, Some(sky));
            if let Some(s) = stage {
                s.draw_opaque(&mut pass, &camera_bg);
            }
        }),
        ("reflected scenery", &|e| {
            if stage.is_some_and(StageGpu::needs_reflection) {
                screen_reflection.draw(
                    &device,
                    &queue,
                    e,
                    &reflection,
                    &scene,
                    scene_color,
                    &depth_only_view,
                );
            }
        }),
        ("fighter", &|e| {
            let no_outline = stencil_reference(0);
            if sub_buffer_params.is_translucent() {
                let mut sub_pass =
                    sub_buffer_pass.begin_capture(e, &depth_view, sub_buffer_params.merges_last);
                gpu.draw(&mut sub_pass, &pipeline, &camera_bg, no_outline);
                drop(sub_pass);
                if !sub_buffer_params.merges_last {
                    sub_buffer_pass.merge(e, scene_color, scene_glare, false);
                }
            } else {
                let mut pass = begin_main_pass(e, scene_color, scene_glare, &depth_view, None);
                gpu.draw(&mut pass, &pipeline, &camera_bg, no_outline);
            }
        }),
        ("stage outlines", &|e| {
            if stage.is_some() {
                let (line, hdr_filter) = (&lighting.edge_line, true);
                bg_edge.draw(
                    &device,
                    &queue,
                    e,
                    scene_color,
                    &depth_view,
                    &depth_only_view,
                    line,
                    hdr_filter,
                    projection,
                );
            }
        }),
        ("depth copy", &|e| {
            if stage.is_some_and(StageGpu::needs_scene_depth) || vfx.has_draws() || sspl_active {
                scene_depth.capture(&device, e, &depth_only_view);
            }
            if vfx.has_draws() {
                vfx.capture_scene_color(&device, e, scene_color);
            }
        }),
        ("water", &|e| {
            if let Some(s) = stage {
                let mut pass = begin_main_pass(e, scene_color, scene_glare, &depth_view, None);
                s.draw_water(&mut pass, &camera_bg, eye);
            }
        }),
        ("blended stage", &|e| {
            let mut pass = begin_main_pass(e, scene_color, scene_glare, &depth_view, None);
            if let Some(s) = stage {
                s.draw_transparent(&mut pass, &camera_bg, eye);
            }
            vfx.draw(&mut pass, SubScene::Main);
        }),
        ("effect lights", &|e| {
            if sspl_active {
                sspl.draw(&queue, e, scene_color, &depth_view, &scene, &dyn_lights);
            }
        }),
        ("soft effects", &|e| {
            if vfx.has_low_rez_draws() {
                low_rez.draw(e, scene_color, scene_glare, |pass, sub_scene| {
                    vfx.draw(pass, sub_scene);
                });
            }
            if sub_buffer_params.merges_last {
                sub_buffer_pass.merge(e, scene_color, scene_glare, true);
            }
        }),
        ("post-processing", &|e| post.draw(&device, e, &color_view)),
    ];
    let draw_part = |(_, record): &Part| {
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        record(&mut encoder);
        encoder.finish()
    };
    queue.submit(parts.iter().map(draw_part));
    if profile > 0 {
        let mut times = vec![Vec::new(); parts.len()];
        for _ in 0..profile {
            for (part, times) in parts.iter().zip(&mut times) {
                let commands = draw_part(part);
                device.poll(wgpu::PollType::wait_indefinitely())?;
                let started = std::time::Instant::now();
                queue.submit([commands]);
                device.poll(wgpu::PollType::wait_indefinitely())?;
                times.push(started.elapsed());
            }
        }
        for ((name, _), times) in parts.iter().zip(&mut times) {
            times.sort();
            println!("{name:>18}: {:.2?}", times[times.len() / 2]);
        }
    }
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    if let Some(target) = lock_target {
        // The character aims at a point, and has done so for a while.
        let art = lock_cursor_art(Path::new(cpk_path))?;
        let gamma = COLOR.remove_srgb_suffix();
        let mut pass = SpritePass::new(&device, &queue, gamma, &art.textures);
        let mut cursor = LockCursor::new(art);
        let mut world = BattleWorld::new_training_arena();
        let own = gpu.chest_position().unwrap_or(at + Vec3::Y * 0.9);
        for ticks in [0, 120] {
            world.tick += ticks;
            cursor.update(&world, 0, &[own, target], projection * view, (w, h));
        }
        let view = color.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gamma),
            ..Default::default()
        });
        let sprites = cursor.sprites((w, h));
        pass.draw(&device, &queue, &mut encoder, &view, (w, h), &sprites);
        if let Some(place) = cursor.place().filter(|_| combo > 0) {
            let art = combo_counter_art(Path::new(cpk_path))?;
            let mut pass = SpritePass::new(&device, &queue, gamma, &art.textures);
            let mut counter = ComboCounter::new(art);
            world.fighters[1].stats.combo_count = combo;
            for ticks in [0, 60] {
                world.tick += ticks;
                counter.update(&world, 0);
            }
            let sprites = counter.sprites(place, (w, h));
            pass.draw(&device, &queue, &mut encoder, &view, (w, h), &sprites);
        }
    }
    if training {
        let cpk = Path::new(cpk_path);
        let art = training_hud_art(cpk)?;
        let gamma = COLOR.remove_srgb_suffix();
        let view = color.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gamma),
            ..Default::default()
        });
        let mut pass = SpritePass::new(&device, &queue, gamma, &art.textures);
        let mut displays = TrainingHud::new(art);
        displays.show_example();
        let sprites = displays.sprites(TrainingDisplay::All, true, None, (w, h));
        pass.draw(&device, &queue, &mut encoder, &view, (w, h), &sprites);
        let text = displays.text(TrainingDisplay::All, true);
        let mut pass = HudPass::new(&device, gamma);
        if let Some(font) = own_font(cpk) {
            pass.set_font(font);
        }
        pass.draw(&device, &queue, &mut encoder, &view, (w, h), &text);
    }
    if show_hud {
        let gamma = COLOR.remove_srgb_suffix();
        let gamma_view = color.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gamma),
            ..Default::default()
        });
        let mut world = BattleWorld::new_training_arena();
        let text = match gauge_art(Path::new(cpk_path)) {
            Ok(art) => {
                let mut pass = SpritePass::new(&device, &queue, gamma, &art.textures);
                let mut gauges = Gauges::new(art);
                let mut wait = |world: &mut BattleWorld, ticks| {
                    world.tick += ticks;
                    gauges.update(world, 0);
                };
                wait(&mut world, 0);
                wait(&mut world, 60);
                if let Some(state) = hud_state {
                    set_hud_state(&mut world, state);
                    wait(&mut world, 1);
                    wait(&mut world, 12);
                }
                if hud_buff {
                    world.fighters[0].start_test_buff();
                    world.fighters[0].statuses.start_test_statuses();
                    wait(&mut world, 1);
                    wait(&mut world, 12);
                }
                let sprites = gauges.sprites((w, h));
                pass.draw(&device, &queue, &mut encoder, &gamma_view, (w, h), &sprites);
                gauges.text(hud_exact)
            }
            Err(e) => {
                log::warn!("no HUD art: {e}");
                hud::battle_text(&world, 0)
            }
        };
        let mut pass = HudPass::new(&device, gamma);
        if let Some(font) = own_font(Path::new(cpk_path)) {
            pass.set_font(font);
        }
        pass.draw(&device, &queue, &mut encoder, &gamma_view, (w, h), &text);
    }
    if let Some(page) = palette_page {
        let gamma = COLOR.remove_srgb_suffix();
        let gamma_view = color.create_view(&wgpu::TextureViewDescriptor {
            format: Some(gamma),
            ..Default::default()
        });
        let art = skill_palette_art(Path::new(cpk_path))?;
        let mut pass = SpritePass::new(&device, &queue, gamma, &art.textures);
        let mut palette = SkillPalette::new(art);
        palette.show(page, sample_rows(page));
        let sprites = palette.sprites((w, h));
        pass.draw(&device, &queue, &mut encoder, &gamma_view, (w, h), &sprites);
        let text = palette.text();
        let mut pass = HudPass::new(&device, gamma);
        if let Some(font) = own_font(Path::new(cpk_path)) {
            pass.set_font(font);
        }
        pass.draw(&device, &queue, &mut encoder, &gamma_view, (w, h), &text);
    }
    let row = (w * 4).div_ceil(256) * 256;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row * h),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        color.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::wait_indefinitely())?;
    let data = readback.slice(..).get_mapped_range()?.to_vec();
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let start = (y * row) as usize;
        rgba.extend_from_slice(&data[start..start + (w * 4) as usize]);
    }
    std::fs::write(out_path, png::encode(w, h, &rgba))?;
    log::info!("wrote {out_path}");
    Ok(())
}

//! WebGPU (`wgpu`) renderer targeting both native GPUs and browser WebGPU.

pub mod bg_edge;
mod builtin_shader;
pub mod button_text;
pub mod camera;
pub mod chara;
pub mod chara_edge;
mod chara_shaders;
pub mod color_mix;
pub mod combo_counter;
pub mod cut_in;
pub mod demo_text;
mod dialog;
#[cfg(not(target_arch = "wasm32"))]
pub mod display;
pub mod distortion;
pub mod dual_hud;
pub mod frame_data;
pub mod game_shader;
pub mod gauge;
pub mod graphics;
pub mod grip_pictures;
pub mod heat_haze;
pub mod hud;
pub mod hud_edge;
pub mod hud_font;
pub mod lighting;
pub mod loading;
pub mod lock_cursor;
pub mod low_rez;
pub mod menu;
mod menu_motion;
mod menu_placeholder;
pub mod movie;
pub mod options;
#[cfg(not(target_arch = "wasm32"))]
mod portrait;
pub mod post;
mod preview;
pub mod quest_hud;
pub mod quest_menu;
pub mod quest_result;
mod radial_blur;
pub mod reflection;
mod rocks;
pub mod room_list;
pub mod scene_depth;
pub mod scouter;
pub mod screen_effect;
pub mod screen_reflection;
mod secondary;
pub mod select;
pub mod shadow;
pub mod skill_palette;
mod smaa;
pub mod split;
pub mod sprite;
pub mod sspl;
pub mod stage;
pub mod stage_particles;
pub mod stat_chart;
pub mod sub_buffer;
pub mod team_panel;
mod texture;
pub mod title;
pub mod training_hud;
pub mod vfx;
pub mod water_noise;

#[cfg(test)]
mod shader_tests;

use std::collections::HashMap;
use std::sync::Arc;

use glam::{Mat4, Quat, Vec3};
use toki_formats::chara::CharaAsset;
use toki_formats::dds::DdsImage;
use toki_formats::ems::Sprite;
use toki_formats::menu_camera::MenuCamera;
use toki_formats::spm::{Spm, SpmColorCorrection};
use toki_formats::stage::{StageAsset, StageLighting};
use toki_formats::wgsl_cache::WgslCache;
use toki_sim::{BattleCamera, BattleWorld, ButtonMap, FIGHTER_HALF_HEIGHT, Fighter, SplitView};

use crate::bg_edge::BgEdgePass;
use crate::camera::{CameraUniform, SceneTargets, SceneView};
use crate::chara::{ActionBlend, CharaGpu, CharaPipeline};
use crate::chara_edge::{CharaEdgePass, stencil_reference};
use crate::combo_counter::{ComboCounter, ComboCounterArt};
use crate::cut_in::{CutInArt, CutIns};
use crate::demo_text::DemoTextArt;
use crate::distortion::DistortionPass;
use crate::dual_hud::{DualHud, DualHudArt};
use crate::game_shader::GameShaderCache;
use crate::gauge::{GaugeArt, Gauges};
use crate::graphics::Graphics;
use crate::heat_haze::HeatHazePass;
use crate::hud::HudPass;
use crate::hud_edge::HudEdgePass;
use crate::lighting::{DynamicPointLight, Fog, SceneLighting, assign_light_chara};
use crate::loading::{LoadingClock, LoadingScreen, LoadingTime};
use crate::lock_cursor::{LockCursor, LockCursorArt};
use crate::low_rez::{LowRezPass, SubScene};
use crate::menu::{MenuArt, MenuPass, Page, PlacedHint};
use crate::post::{PostPass, SCENE_FORMAT};
use crate::preview::Preview;
use crate::quest_hud::TalkArt;
use crate::quest_result::{QuestResultArt, QuestResultScreen, QuestResultView};
use crate::reflection::{MirrorImage, ReflectionMap};
use crate::scene_depth::SceneDepth;
use crate::scouter::{ScouterArt, ScouterHud};
use crate::screen_effect::ScreenFillPass;
use crate::screen_reflection::ScreenReflection;
use crate::select::{SelectArt, SelectPass, SelectView};
use crate::shadow::{ShadowFrame, ShadowMap, ShadowQuality};
use crate::skill_palette::{SkillPalette, SkillPaletteArt};
use crate::split::{SplitLineArt, SplitPass};
use crate::sprite::SpritePass;
use crate::sspl::{SsplPass, has_stage_lights};
use crate::stage::StageGpu;
use crate::sub_buffer::{CharaSubBufferParams, CharaSubBufferPass};
use crate::training_hud::{TrainingDisplay, TrainingHud, TrainingHudArt};
use crate::vfx::battle::{BattleVfxObserver, ShotEffects, shot_owners};
use crate::vfx::effect::{VfxCamera, VfxOwnerState, quat_from_basis};
use crate::vfx::{VfxPackageAsset, VfxSystem};
use crate::water_noise::WaterNoise;

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;

/// Main WebGPU renderer owning the swapchain surface, device, loading screen,
/// stage geometry, and skinned character pipelines.
pub struct Renderer {
    /// None when drawing to pictures.
    surface: Option<wgpu::Surface<'static>>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth_view: wgpu::TextureView,
    depth_only_view: wgpu::TextureView,
    post: PostPass,
    shadow: ShadowMap,
    reflection: ReflectionMap,
    scene_depth: SceneDepth,
    sspl: SsplPass,
    screen_reflection: ScreenReflection,
    /// Only with the enhanced graphics.
    water_noise: Option<WaterNoise>,
    graphics: Graphics,
    camera_buffer: wgpu::Buffer,
    camera_bgl: wgpu::BindGroupLayout,
    camera_bind_group: wgpu::BindGroup,
    loading_screen: LoadingScreen,
    stage: Option<StageGpu>,
    chara_pipeline: CharaPipeline,
    characters: HashMap<u32, CharaGpu>,
    lighting: SceneLighting,
    /// The stage's texture that the toon shaders add to fighters.
    environment_toon: Option<DdsImage>,
    /// Shared DynToon point-light ramp (`data/lighting/cmn_toon/cmn.emb`, `ps_t14`).
    dyn_toon_light: Option<DdsImage>,
    /// The game's own shaders, when the loader found them in `data.cpk`.
    game_shaders: Option<GameShaderCache>,
    vfx: VfxSystem,
    vfx_observer: BattleVfxObserver,
    sub_buffer: CharaSubBufferPass,
    low_rez: LowRezPass,
    bg_edge: BgEdgePass,
    chara_edge: CharaEdgePass,
    screen_fill: ScreenFillPass,
    distortion: DistortionPass,
    heat_haze: HeatHazePass,
    hud: HudPass,
    menu_pass: MenuPass,
    /// The character and stage select, once its art is there.
    select: Option<SelectPass>,
    preview: Option<Preview>,
    select_hints: &'static [menu::Hint],
    /// The menu that is open.
    menu: Option<Page>,
    /// Its hints, where they were last drawn.
    hints: Vec<PlacedHint>,
    /// The bars and the pass that draws them, once the game's art is loaded.
    gauges: Option<(Gauges, SpritePass)>,
    /// Whether the bars have their exact numbers.
    exact_hud: bool,
    /// Whether hair and cloth swing.
    has_physics: bool,
    /// Those that come loose around fighters; some stages have none.
    rocks: Option<rocks::Rocks>,
    lock_cursor: Option<(LockCursor, SpritePass)>,
    combo_counter: Option<(ComboCounter, SpritePass)>,
    training_hud: Option<(TrainingHud, SpritePass)>,
    training_display: TrainingDisplay,
    shows_frame_data: bool,
    cut_ins: Option<(CutIns, SpritePass)>,
    demo_text: Option<(DemoTextArt, SpritePass)>,
    /// The pass is there once the art is.
    dual_hud: (DualHud, Option<SpritePass>),
    /// What casts say in a quest, with the sizes of the textures.
    talk: Option<(TalkArt, Vec<[u32; 2]>, SpritePass)>,
    quest_result: Option<QuestResultLayer>,
    /// The white over the picture of the battle's end.
    white: SpritePass,
    skill_palette: Option<(SkillPalette, SpritePass)>,
    /// The buttons of the player at this screen.
    pad_buttons: Option<ButtonMap>,
    scouter: ScouterHud,
    scouter_pass: Option<SpritePass>,
    /// The fog and the colour correction seen through the scouter.
    scouter_filter: Option<(Fog, SpmColorCorrection)>,
    hud_edge: HudEdgePass,
    /// The format of the views that the bars are drawn on.
    gamma_format: wgpu::TextureFormat,
    /// For a battle inside of a menu: leaves out everything that lies over it,
    /// and the marks of a beating on the fighters.
    is_bare: bool,
    split: SplitPass,
    split_line: Option<(SplitLineArt, SpritePass)>,
}

/// The formats besides `format` that the views of a target have.
fn gamma_view_formats(
    format: wgpu::TextureFormat,
    gamma_format: wgpu::TextureFormat,
) -> Vec<wgpu::TextureFormat> {
    if gamma_format == format {
        vec![]
    } else {
        vec![gamma_format]
    }
}

fn projection_of(camera: &BattleCamera, aspect: f32) -> Mat4 {
    glam::camera::lh::proj::directx::perspective(
        camera.fov_y_radians,
        aspect.max(0.1),
        camera.near,
        camera.far,
    )
}

/// What draws the things that the ground and the water mirror, and the ripples
/// of the enhanced water.
fn create_reflections(
    device: &wgpu::Device,
    camera_bgl: &wgpu::BindGroupLayout,
    size: (u32, u32),
    enhanced: bool,
) -> (ReflectionMap, ScreenReflection, Option<WaterNoise>) {
    let image = if enhanced {
        MirrorImage::game(size)
    } else {
        MirrorImage::default()
    };
    (
        ReflectionMap::new(device, camera_bgl, SCENE_FORMAT, DEPTH_FORMAT, image),
        ScreenReflection::new(device, enhanced),
        enhanced.then(|| WaterNoise::new(device)),
    )
}

/// What one part of the HUD draws.
enum Layer {
    Sprites(Vec<Sprite>),
    Meshes(Vec<sprite::Mesh>),
}

impl From<Vec<Sprite>> for Layer {
    fn from(sprites: Vec<Sprite>) -> Self {
        Self::Sprites(sprites)
    }
}

/// What pictures are drawn in ([`Renderer::render_picture`]).
const PICTURE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// The wgpu instance settings that the app and the tools share.
///
/// On Windows this leaves out OpenGL. wgpu starts every backend it is given,
/// and its OpenGL one loads the graphics driver, and any overlay hooked into
/// it, on a thread with a 256 KB stack. That thread can overflow and kill the
/// process at launch, even though Vulkan or DirectX 12 would be used.
///
/// `WGPU_BACKEND` (such as `vulkan`, `dx12` or `gl`) overrides the choice.
pub fn instance_descriptor() -> wgpu::InstanceDescriptor {
    let backends = if cfg!(windows) {
        wgpu::Backends::VULKAN | wgpu::Backends::DX12
    } else {
        wgpu::Backends::default()
    };
    wgpu::InstanceDescriptor {
        backends: backends.with_env(),
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    }
}

impl Renderer {
    /// Initializes WebGPU for the given window/canvas surface.
    pub async fn new(
        target: impl Into<wgpu::SurfaceTarget<'static>>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let instance = wgpu::Instance::new(instance_descriptor());
        let surface = instance
            .create_surface(target)
            .map_err(|e| format!("failed to create wgpu surface: {e}"))?;
        Self::with_surface(&instance, Some(surface), width, height).await
    }

    /// Draws to pictures ([`Self::render_picture`]) instead of a window.
    pub async fn offscreen(width: u32, height: u32) -> Result<Self, String> {
        let instance = wgpu::Instance::new(instance_descriptor());
        Self::with_surface(&instance, None, width, height).await
    }

    async fn with_surface(
        instance: &wgpu::Instance,
        surface: Option<wgpu::Surface<'static>>,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let width = width.max(1);
        let height = height.max(1);

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: surface.as_ref(),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|e| format!("failed to find a compatible WebGPU adapter: {e}"))?;

        log::info!("Using GPU adapter: {:?}", adapter.get_info());

        // A software driver takes far longer to get such textures ready than we take to decode them.
        let compression = match adapter.get_info().device_type {
            wgpu::DeviceType::Cpu => wgpu::Features::empty(),
            _ => adapter.features() & texture::COMPRESSION,
        };
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("toki-device"),
                required_features: compression,
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                default_queue: wgpu::QueueDescriptor::default(),
            })
            .await
            .map_err(|e| format!("failed to request WebGPU device: {e}"))?;

        let caps = surface.as_ref().map(|s| s.get_capabilities(&adapter));
        let format = caps.as_ref().map_or(PICTURE_FORMAT, |caps| {
            let mut formats = caps.formats.iter().copied();
            formats
                .find(|f| f.has_srgb_suffix())
                .unwrap_or(caps.formats[0])
        });

        // The game blends its HUD in gamma space, which takes a view without
        // sRGB encoding.
        let flags = adapter.get_downlevel_capabilities().flags;
        let gamma_format = if flags.contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS) {
            format.remove_srgb_suffix()
        } else {
            format
        };

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.map_or(wgpu::CompositeAlphaMode::Auto, |c| c.alpha_modes[0]),
            view_formats: gamma_view_formats(format, gamma_format),
            desired_maximum_frame_latency: 2,
        };
        if let Some(surface) = &surface {
            surface.configure(&device, &config);
        }
        Ok(Self::with_device(
            surface,
            device,
            queue,
            config,
            gamma_format,
        ))
    }

    /// Another one on the same graphics card, which draws battles without the
    /// HUD ([`display::Display`]).
    #[cfg(not(target_arch = "wasm32"))]
    fn beside(&self, width: u32, height: u32) -> Self {
        let config = wgpu::SurfaceConfiguration {
            width: width.max(1),
            height: height.max(1),
            ..self.config.clone()
        };
        let (device, queue) = (self.device.clone(), self.queue.clone());
        let mut other = Self {
            is_bare: true,
            ..Self::with_device(None, device, queue, config, self.gamma_format)
        };
        // Its game shaders are borrowed from this one.
        other.set_enhanced(self.water_noise.is_some());
        other.set_graphics(self.graphics);
        other
    }

    fn with_device(
        surface: Option<wgpu::Surface<'static>>,
        device: wgpu::Device,
        queue: wgpu::Queue,
        config: wgpu::SurfaceConfiguration,
        gamma_format: wgpu::TextureFormat,
    ) -> Self {
        let (width, height) = (config.width, config.height);
        let (depth_view, depth_only_view) = create_depth_views(&device, width, height);

        let split = SplitPass::new(&device, config.format, gamma_format);
        let lighting = SceneLighting::default();
        let mut post = PostPass::new(&device, config.format, width, height);
        post.set_color_correction(&queue, post::color_correction(&lighting.color_correction));
        post.set_glare(&queue, &lighting.glare, true);
        let camera_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("camera-uniform-buffer"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("camera-bind-group-layout"),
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

        let camera_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("camera-bind-group"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let loading_screen = LoadingScreen::new(&device, config.format);
        let hud = HudPass::new(&device, gamma_format);
        let menu_pass = MenuPass::new(&device, &queue, gamma_format, None);
        let white = SpritePass::new(&device, &queue, gamma_format, &[]);
        let hud_edge = HudEdgePass::new(&device, gamma_format);
        let shadow = ShadowMap::new(&device, ShadowQuality::default());
        let (reflection, screen_reflection, water_noise) =
            create_reflections(&device, &camera_bgl, (width, height), graphics::enhanced());
        let scene_depth = SceneDepth::new(&device);
        let sspl = SsplPass::new(&device, SCENE_FORMAT, DEPTH_FORMAT, &scene_depth);
        let scene_targets = SceneTargets {
            camera_bgl: &camera_bgl,
            color_format: SCENE_FORMAT,
            depth_format: DEPTH_FORMAT,
            shadow: &shadow,
            reflection: &reflection,
            depth: &scene_depth,
            water_noise: water_noise.as_ref(),
        };
        let chara_pipeline = CharaPipeline::new(&device, &scene_targets);
        let vfx = VfxSystem::new(&device, &queue, &scene_targets);
        let sub_buffer = CharaSubBufferPass::new(&device, width, height);
        let low_rez = LowRezPass::new(&device, width, height, &depth_only_view);
        let bg_edge = BgEdgePass::new(&device, width, height);
        let screen_fill = ScreenFillPass::new(&device);
        let distortion = DistortionPass::new(&device, config.format, gamma_format);
        let heat_haze = HeatHazePass::new(&device, &queue);
        let chara_edge = CharaEdgePass::new(&device);

        Self {
            surface,
            device,
            queue,
            config,
            depth_view,
            depth_only_view,
            post,
            shadow,
            reflection,
            scene_depth,
            sspl,
            screen_reflection,
            water_noise,
            graphics: Graphics::default(),
            camera_buffer,
            camera_bgl,
            camera_bind_group,
            loading_screen,
            stage: None,
            chara_pipeline,
            characters: HashMap::new(),
            lighting,
            environment_toon: None,
            dyn_toon_light: None,
            game_shaders: None,
            vfx,
            vfx_observer: BattleVfxObserver::default(),
            sub_buffer,
            low_rez,
            bg_edge,
            chara_edge,
            screen_fill,
            distortion,
            heat_haze,
            hud,
            menu_pass,
            select: None,
            preview: None,
            select_hints: &[],
            menu: None,
            hints: Vec::new(),
            gauges: None,
            exact_hud: false,
            has_physics: true,
            rocks: None,
            lock_cursor: None,
            combo_counter: None,
            training_hud: None,
            training_display: TrainingDisplay::default(),
            shows_frame_data: false,
            cut_ins: None,
            demo_text: None,
            dual_hud: Default::default(),
            talk: None,
            quest_result: None,
            white,
            skill_palette: None,
            pad_buttons: None,
            scouter: ScouterHud::default(),
            scouter_pass: None,
            scouter_filter: None,
            hud_edge,
            gamma_format,
            is_bare: false,
            split,
            split_line: None,
        }
    }

    /// Uploads a stage assembled from game data and takes over its lighting.
    /// Call it before [`Self::set_character`]: fighters use the stage's
    /// environment texture.
    pub fn set_stage(&mut self, stage: &StageAsset) {
        self.lighting = match &stage.lighting.scene {
            Some(scene) => SceneLighting::from_spm(scene),
            None => SceneLighting::fallback(),
        };
        self.post.set_color_correction(
            &self.queue,
            post::color_correction(&self.lighting.color_correction),
        );
        self.post.set_glare(&self.queue, &self.lighting.glare, true);
        self.vfx_observer.set_stage_effects(stage.effects.clone());
        self.environment_toon = stage.lighting.environment_toon.clone();
        (self.vfx).set_environment_toon(&self.device, &self.queue, self.environment_toon.as_ref());
        self.dyn_toon_light = stage.lighting.dyn_toon_light.clone();
        self.rocks = rocks::Rocks::new(stage, rocks::Limits::of(self.water_noise.is_some()));
        self.stage = Some(StageGpu::new(
            &self.device,
            &self.queue,
            &SceneTargets {
                camera_bgl: &self.camera_bgl,
                color_format: SCENE_FORMAT,
                depth_format: DEPTH_FORMAT,
                shadow: &self.shadow,
                reflection: &self.reflection,
                depth: &self.scene_depth,
                water_noise: self.water_noise.as_ref(),
            },
            stage,
            self.game_shaders.as_mut(),
        ));
    }

    /// Makes the game's own shaders (read from the user's `data.cpk`) available
    /// to stages and characters uploaded after this call. Materials whose
    /// technique cannot be translated keep the engine's shader. `saved` holds
    /// the translations of earlier runs, or nothing. If they are there already,
    /// this keeps all that is ready.
    pub fn set_game_shaders(
        &mut self,
        archive: Arc<toki_formats::shader_archive::ShaderArchive>,
        saved: WgslCache,
    ) {
        self.set_enhanced(archive.enhanced);
        if (self.game_shaders.as_ref()).is_some_and(|shaders| shaders.is_of(&archive)) {
            return;
        }
        self.game_shaders = Some(GameShaderCache::new(
            archive,
            saved,
            SCENE_FORMAT,
            DEPTH_FORMAT,
        ));
    }

    /// Takes over what the player chose. All of it shows in the next picture.
    pub fn set_graphics(&mut self, graphics: Graphics) {
        let before = std::mem::replace(&mut self.graphics, graphics);
        if graphics.vsync != before.vsync {
            self.config.present_mode = if graphics.vsync {
                wgpu::PresentMode::AutoVsync
            } else {
                wgpu::PresentMode::AutoNoVsync
            };
            if let Some(surface) = &self.surface {
                surface.configure(&self.device, &self.config);
            }
        }
        self.post.set_quality(
            &self.device,
            &self.queue,
            graphics.anti_aliasing,
            graphics.glare,
        );
        if graphics.shadows != before.shadows {
            self.shadow.set_quality(&self.device, graphics.shadows);
            let (device, map) = (&self.device, &self.shadow.view());
            if let Some(stage) = &mut self.stage {
                stage.bind_shadow(device, map);
            }
            for chara in self.characters.values_mut() {
                chara.bind_shadow(device, map);
            }
            self.vfx.bind_shadow(device, map);
            if let Some(preview) = &mut self.preview {
                preview.bind_shadow(device, map);
            }
        }
    }

    /// Gets ready for a stage with or without what [`graphics::enhanced`] says.
    fn set_enhanced(&mut self, enhanced: bool) {
        if self.water_noise.is_some() == enhanced {
            return;
        }
        let size = (self.config.width, self.config.height);
        (self.reflection, self.screen_reflection, self.water_noise) =
            create_reflections(&self.device, &self.camera_bgl, size, enhanced);
    }

    /// Translations to save for the next run, if there are new ones.
    pub fn take_unsaved_shaders(&mut self) -> Option<Vec<u8>> {
        self.game_shaders.as_mut()?.wgsl_cache().take_unsaved()
    }

    /// Uploads a parsed `.eepk` VFX package to the GPU.
    pub fn load_vfx_package(&mut self, asset: &VfxPackageAsset) {
        self.vfx.load_package(&self.device, &self.queue, asset);
    }

    /// Gets the shaders of all loaded effects ready. For the start of a battle, after the last
    /// [`Self::load_vfx_package`].
    pub fn warm_up_vfx(&mut self, clock: LoadingClock) {
        self.warm_up(clock, |renderer, shaders, meanwhile| {
            (renderer.vfx).warm_up(&renderer.device, shaders, meanwhile);
        });
    }

    /// Gets the shaders of all characters ready, so that a new one can show up without a delay.
    pub fn warm_up_characters(&mut self, clock: LoadingClock) {
        self.warm_up(clock, |renderer, shaders, meanwhile| {
            shaders.warm_up(&renderer.device, chara_shaders::draws(), meanwhile);
        });
    }

    /// Gets the shaders of a battle's stage and fighters ready, before they are uploaded.
    pub fn warm_up_models<'a>(
        &mut self,
        stage: &'a StageAsset,
        characters: impl Iterator<Item = &'a CharaAsset>,
        clock: LoadingClock,
    ) {
        self.warm_up(clock, |renderer, shaders, meanwhile| {
            let draws = stage::shader_draws(stage).chain(
                characters
                    .flat_map(CharaAsset::looks)
                    .flat_map(chara::shader_draws),
            );
            shaders.warm_up(&renderer.device, draws, meanwhile);
        });
    }

    fn warm_up(
        &mut self,
        clock: LoadingClock,
        work: impl FnOnce(&Self, &mut GameShaderCache, &mut dyn FnMut()),
    ) {
        let Some(mut shaders) = self.game_shaders.take() else {
            return;
        };
        work(self, &mut shaders, &mut || self.show_loading(clock));
        self.game_shaders = Some(shaders);
    }

    /// Shows the loading screen now if `clock` says so, whether there is a stage or not.
    pub fn show_loading(&self, clock: LoadingClock) {
        let (Some(surface), Some(time)) = (&self.surface, clock()) else {
            return;
        };
        if let wgpu::CurrentSurfaceTexture::Success(frame)
        | wgpu::CurrentSurfaceTexture::Suboptimal(frame) = surface.get_current_texture()
        {
            let view = frame.texture.create_view(&Default::default());
            let size = (self.config.width, self.config.height);
            (self.loading_screen).draw(&self.device, &self.queue, &view, size, time);
            self.queue.present(frame);
        }
    }

    /// Draws the health, ki and stamina bars with the game's art from now on.
    pub fn set_gauge_art(&mut self, art: GaugeArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.gauges = Some((Gauges::new(art), pass));
    }

    /// Whether hair, belts, skirts and capes swing in battles, and rocks come loose.
    pub fn set_physics(&mut self, is_on: bool) {
        self.has_physics = is_on;
        if !is_on {
            self.clear_rocks();
        }
    }

    fn clear_rocks(&mut self) {
        if let Some(rocks) = &mut self.rocks {
            rocks.clear();
        }
    }

    /// Whether the bars show their exact numbers. Without the game's art there
    /// are no bars, and the numbers always show.
    pub fn set_exact_hud(&mut self, exact: bool) {
        self.exact_hud = exact;
    }

    /// Draws the HUD's text with this font from now on.
    pub fn set_hud_font(&mut self, font: hud_font::HudFont) {
        self.hud.set_font(font);
    }

    /// Draws the lock-on cursor from now on.
    pub fn set_lock_cursor_art(&mut self, art: LockCursorArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.lock_cursor = Some((LockCursor::new(art), pass));
    }

    /// Draws menus with the game's art from now on.
    pub fn set_menu_art(&mut self, art: &MenuArt) {
        self.menu_pass = MenuPass::new(&self.device, &self.queue, self.gamma_format, Some(art));
    }

    /// Draws the hits of a combo next to the lock-on cursor from now on.
    pub fn set_combo_counter_art(&mut self, art: ComboCounterArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.combo_counter = Some((ComboCounter::new(art), pass));
    }

    /// Has the damage and input displays of training mode from now on.
    pub fn set_training_hud_art(&mut self, art: TrainingHudArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.training_hud = Some((TrainingHud::new(art), pass));
    }

    /// Which displays of training mode show, and whether the damage display has
    /// the frames of attacks too.
    pub fn set_training_display(&mut self, display: TrainingDisplay, frame_data: bool) {
        self.training_display = display;
        self.shows_frame_data = frame_data;
    }

    /// Shows the cut-ins of ultimate attacks from now on.
    pub fn set_cut_in_art(&mut self, art: CutInArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.cut_ins = Some((CutIns::new(art), pass));
    }

    /// Draws "READY?" and who won with the game's art from now on.
    pub fn set_demo_text_art(&mut self, art: DemoTextArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.demo_text = Some((art, pass));
    }

    /// Draws the banner of DUAL ultimates with the game's art from now on.
    pub fn set_dual_hud_art(&mut self, art: DualHudArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.dual_hud.0.set_art(art);
        self.dual_hud.1 = Some(pass);
    }

    /// Draws the line of split pictures with the game's art from now on.
    pub fn set_split_line_art(&mut self, art: SplitLineArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.split_line = Some((art, pass));
    }

    /// Shows what is said in a quest, until the next battle.
    pub fn set_talk_art(&mut self, art: Option<TalkArt>) {
        self.talk = art.map(|art| {
            let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
            let sizes = art.textures.iter().map(|t| [t.width, t.height]).collect();
            (art, sizes, pass)
        });
    }

    /// Has the art for the end of a quest, until the next battle.
    pub fn set_quest_result_art(&mut self, art: Option<QuestResultArt>) {
        self.quest_result = art.map(|art| QuestResultLayer {
            pass: SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures),
            art,
            screen: None,
        });
    }

    /// Shows what a quest ended with, or nothing any more. Says whether it can.
    pub fn show_quest_result(&mut self, view: Option<QuestResultView>) -> bool {
        let Some(layer) = &mut self.quest_result else {
            return false;
        };
        layer.screen = view.map(|view| QuestResultScreen::new(&layer.art, view));
        true
    }

    /// Whether the result of a quest is there, or was read and left.
    pub fn has_quest_result(&self) -> bool {
        (self.quest_result.as_ref()).is_some_and(|layer| layer.screen.is_some())
    }

    /// The screen with the result of a quest while it is open.
    pub fn quest_result(&mut self) -> Option<&mut QuestResultScreen> {
        self.quest_result.as_mut()?.screen.as_mut()
    }

    /// What the player at this screen has the functions on, for the button
    /// pictures. Without it they follow the fighter's layout.
    pub fn set_pad_buttons(&mut self, buttons: ButtonMap) {
        self.pad_buttons = Some(buttons);
    }

    /// Draws the player's skills with the game's art from now on.
    pub fn set_skill_palette_art(&mut self, art: SkillPaletteArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.skill_palette = Some((SkillPalette::new(art), pass));
    }

    /// Draws the scouter's readings with the game's art from now on.
    pub fn set_scouter_art(&mut self, art: ScouterArt) {
        let pass = SpritePass::new(&self.device, &self.queue, self.gamma_format, &art.textures);
        self.scouter_pass = Some(pass);
        self.scouter.set_art(art);
    }

    /// Takes the look of the scene through the scouter from the game's common
    /// `.spm` ([`scouter::FILTER_PATH`]).
    pub fn set_scouter_filter(&mut self, common: &Spm) {
        let filter = common.find(scouter::FILTER);
        self.scouter_filter = filter.map(|e| (e.fog.into(), e.color_correction));
    }

    /// Installs `data/system/aura_setting.aur` for fighter aura lookups.
    pub fn set_aura_setting(&mut self, aur: toki_formats::aur::AurFile) {
        self.vfx_observer.set_aur(aur);
    }

    /// Lets go of all effect packages but those to `keep`, with all effects
    /// that are on screen.
    pub fn unload_vfx_packages(&mut self, keep: impl Fn((i16, i32)) -> bool) {
        self.vfx.clear_active();
        self.vfx.unload_packages(keep);
    }

    /// Installs `data/pe/cmn.bpe`, the screen effects of moves.
    pub fn set_screen_effects(&mut self, file: toki_formats::bpe::BpeFile) {
        self.vfx_observer.screen.set_file(file);
    }

    /// Tells which effect package belongs to the skill with the id `skill_id`.
    pub fn register_vfx_skill(&mut self, skill_id: i32, package: (i16, i32)) {
        self.vfx_observer.register_skill(skill_id, package);
    }

    /// Takes down the hits and shots of a simulation tick, so that the next frame shows their effects
    /// even when it covers several ticks.
    pub fn note_vfx_tick(&mut self, world: &BattleWorld) {
        self.vfx_observer.note_tick(world);
        if let Some(rocks) = self.rocks.as_mut().filter(|_| self.has_physics) {
            rocks.note_tick(world);
        }
        self.note_training_tick(world);
    }

    /// The displays of training mode need every tick. A tick may come twice.
    fn note_training_tick(&mut self, world: &BattleWorld) {
        if let Some((displays, _)) = &mut self.training_hud {
            displays.note_tick(world, world.player_index);
        }
    }

    /// The mouths of the fighters that speak, by [`toki_sim::Fighter::id`]
    /// ([`CharaGpu::set_mouth`]); those of all others are at rest.
    pub fn set_mouths(&mut self, mouths: &HashMap<u32, Vec<(i16, f32)>>) {
        for (id, chara) in &mut self.characters {
            chara.set_mouth(mouths.get(id).map_or(&[], Vec::as_slice));
        }
    }

    /// Sets the active stage's code and VFX ID (in `vfx_spec.ers` group `1`) and resets active VFX.
    pub fn reset_vfx_for_stage(&mut self, stage_code: &str, stage_vfx_id: i32) {
        self.vfx.clear_active();
        self.clear_rocks();
        self.vfx_observer.reset();
        self.vfx_observer.set_stage(stage_code, stage_vfx_id);
    }

    /// Drops every effect on screen, for a battle that jumps to another
    /// time. The next tick starts those of the actions under way, and
    /// `shots`, the [`Self::shot_effects`] of that time.
    pub fn restart_vfx(&mut self, shots: ShotEffects) {
        self.vfx.clear_active();
        self.clear_rocks();
        self.vfx_observer.jump(shots);
    }

    /// The battle starts over: drops every effect on screen, and the HUD
    /// forgets what it showed.
    pub fn restart_battle(&mut self) {
        self.restart_vfx(ShotEffects::default());
        self.show_quest_result(None);
        self.scouter.restart();
        if let Some((gauges, _)) = &mut self.gauges {
            gauges.restart();
        }
        if let Some((cursor, _)) = &mut self.lock_cursor {
            cursor.restart();
        }
        if let Some((counter, _)) = &mut self.combo_counter {
            counter.restart();
        }
        if let Some((displays, _)) = &mut self.training_hud {
            displays.restart();
        }
        self.dual_hud.0.restart();
        if let Some((cut_ins, _)) = &mut self.cut_ins {
            cut_ins.restart();
        }
        if let Some((palette, _)) = &mut self.skill_palette {
            palette.restart();
        }
    }

    /// Shows this menu over the battle from now on, or none. `seconds` is a
    /// clock that also runs while the battle is paused, for the menu's motion.
    pub fn set_menu(&mut self, menu: Option<Page>, seconds: f32) {
        self.menu_pass.show(menu.as_ref(), seconds);
        if let Some(select) = &mut self.select {
            let options = match &menu {
                Some(Page::Options(options)) => Some(options),
                _ => None,
            };
            select.show_side_chart(options.and_then(|o| o.chart), seconds);
            select.show_side_window(options.map(|o| &**o), seconds);
            let (hud, size) = (&self.hud, (self.config.width, self.config.height));
            let width = |line: &str, letters: f32| hud.text_width(line, letters, size);
            select.show_quests(options.and_then(|o| o.quests.as_ref()), seconds, width);
        }
        self.menu = menu;
    }

    /// Shows the loading screen instead of the battle until the next stage.
    pub fn end_battle(&mut self) {
        self.stage = None;
    }

    /// Draws the character and stage select with this art from now on.
    pub fn set_select_art(&mut self, art: SelectArt) {
        let pass = SelectPass::new(&self.device, &self.queue, self.gamma_format, art);
        self.select = Some(pass);
    }

    /// Shows this select screen instead of the battle, or none. It stays until
    /// it has left; [`Self::is_selecting`] says so.
    pub fn set_select(&mut self, view: Option<&SelectView>, seconds: f32) {
        if let Some(select) = &mut self.select {
            select.show(view, seconds);
            self.select_hints = view.map_or(&[], SelectView::hints);
        }
    }

    /// Lights the characters of the character select with these files from now
    /// on.
    pub fn set_preview_lighting(&mut self, files: StageLighting) {
        let preview = Preview::new(&self.device, self.config.format, self.gamma_format, files);
        self.preview = Some(preview);
    }

    /// Shows this character at the right of the character select, or none.
    pub fn set_preview(&mut self, character: Option<(&CharaAsset, MenuCamera)>) {
        let Some(preview) = &mut self.preview else {
            return;
        };
        match character {
            Some((asset, camera)) => preview.show(
                &self.device,
                &self.queue,
                &self.chara_pipeline,
                self.game_shaders.as_mut(),
                asset,
                camera,
                false,
            ),
            None => preview.hide(),
        }
    }

    /// Shows this character in the place of the last one, which goes on as if
    /// it was the same.
    pub fn change_preview(&mut self, asset: &CharaAsset, camera: MenuCamera) {
        if let Some(preview) = &mut self.preview {
            preview.show(
                &self.device,
                &self.queue,
                &self.chara_pipeline,
                self.game_shaders.as_mut(),
                asset,
                camera,
                true,
            );
        }
    }

    /// Whether the camera shows that character's face from near.
    pub fn look_at_face(&mut self, is_on_face: bool) {
        if let Some(preview) = &mut self.preview {
            preview.look_at_face(is_on_face);
        }
    }

    /// Turns the character of the character select by this angle.
    pub fn turn_preview(&mut self, by: f32) {
        if let Some(preview) = &mut self.preview {
            preview.turn(by);
        }
    }

    /// Whether this pixel of the screen is near that character.
    pub fn is_near_preview(&self, place: [f32; 2]) -> bool {
        let preview = self.preview.as_ref();
        preview.is_some_and(|preview| preview.is_near(place, self.size()))
    }

    pub fn is_selecting(&self) -> bool {
        self.select
            .as_ref()
            .is_some_and(|select| !select.is_empty())
    }

    /// What of the select screen is at this pixel of the screen.
    pub fn select_target_at(&self, place: [f32; 2]) -> Option<select::Target> {
        (self.select.as_ref()?).target_at(place, self.size())
    }

    /// The button hint of the open menu at this pixel of the screen.
    pub fn hint_at(&self, place: [f32; 2]) -> Option<menu::Hint> {
        if self.menu.is_none() && !self.is_selecting() && !self.has_quest_result() {
            return None;
        }
        let size = (self.config.width, self.config.height);
        menu::hint_at(&self.hints, place, size)
    }

    /// The effects of the shots in flight.
    pub fn shot_effects(&self) -> &ShotEffects {
        self.vfx_observer.shot_effects()
    }

    /// Associates a fighter ID with its CMS ID, costume, and character `.eepk` ID: its own, or
    /// those of the character that `stage` of its awoken skill turns it into.
    pub fn register_vfx_fighter(
        &mut self,
        fighter_id: u32,
        stage: Option<i16>,
        chara_cms_id: u32,
        costume: u32,
        chara_vfx_id: i32,
    ) {
        self.vfx_observer
            .register_fighter(fighter_id, stage, chara_cms_id, costume, chara_vfx_id);
    }

    /// Uploads a skinned character model for the fighter with `fighter_id`.
    pub fn set_character(&mut self, fighter_id: u32, asset: &CharaAsset) {
        let gpu = CharaGpu::new(
            &self.device,
            &self.queue,
            &self.chara_pipeline,
            asset,
            self.game_shaders.as_mut(),
            self.environment_toon.as_ref(),
            self.dyn_toon_light.as_ref(),
        );
        log::info!(
            "Fighter {fighter_id}: {} of {} draws use the game's shaders",
            gpu.game_shader_draws(),
            asset.draws.len()
        );
        self.characters.insert(fighter_id, gpu);
    }

    /// Gives a fighter that has a model already the skills of `asset`, and what
    /// they turn it into.
    pub fn set_skills(&mut self, fighter_id: u32, asset: &CharaAsset) {
        if let Some(chara) = self.characters.get_mut(&fighter_id) {
            chara.set_skills(
                &self.device,
                &self.queue,
                &self.chara_pipeline,
                asset,
                self.game_shaders.as_mut(),
                self.environment_toon.as_ref(),
                self.dyn_toon_light.as_ref(),
            );
        }
    }

    pub fn is_battle_ready(&self) -> bool {
        self.stage.is_some()
    }

    /// Resizes the swapchain surface and depth buffer.
    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.configure_surface();
        let (depth_view, depth_only_view) = create_depth_views(&self.device, width, height);
        self.depth_view = depth_view;
        self.depth_only_view = depth_only_view;
        self.post.resize(&self.device, width, height);
        self.sub_buffer.resize(&self.device, width, height);
        self.bg_edge.resize(&self.device, width, height);
        self.low_rez
            .resize(&self.device, width, height, &self.depth_only_view);
    }

    fn configure_surface(&self) {
        if let Some(surface) = &self.surface {
            surface.configure(&self.device, &self.config);
        }
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Renders either the loading screen (while there is no stage) or the active
    /// battle scene, with the HUD of the fighter `player`.
    pub fn render(
        &mut self,
        world: &BattleWorld,
        camera: &BattleCamera,
        player: usize,
        loading: LoadingTime,
    ) {
        let Some(surface) = &self.surface else {
            return;
        };
        let (frame, needs_reconfigure) = match surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.configure_surface();
                return;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                log::error!("WebGPU surface validation error while acquiring frame");
                return;
            }
        };

        self.draw(&frame.texture, world, camera, player, loading);
        self.queue.present(frame);

        if needs_reconfigure {
            self.configure_surface();
        }
    }

    /// A picture to draw on, as large as the renderer's.
    #[cfg(not(target_arch = "wasm32"))]
    fn create_picture(&self, usage: wgpu::TextureUsages) -> wgpu::Texture {
        let (width, height) = self.size();
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("picture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.config.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | usage,
            view_formats: &self.config.view_formats,
            texture_binding_view_dimension: None,
        })
    }

    /// The picture that the menu shows in the panel of a demonstration, or none
    /// while it is not there yet.
    pub fn show_display(&mut self, picture: Option<&wgpu::Texture>) {
        // The menu mixes its colours in gamma space.
        let view = picture.map(|picture| {
            picture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.gamma_format),
                usage: Some(wgpu::TextureUsages::TEXTURE_BINDING),
                ..Default::default()
            })
        });
        self.menu_pass.show_display(&self.device, view.as_ref());
    }

    /// Draws a frame of its own and reads it back as RGBA with 8 bits each, row by row.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn render_picture(
        &mut self,
        world: &BattleWorld,
        camera: &BattleCamera,
        player: usize,
    ) -> Result<Vec<u8>, String> {
        let picture = self.create_picture(wgpu::TextureUsages::COPY_SRC);
        self.draw(&picture, world, camera, player, LoadingTime::default());

        read_texture(&self.device, &self.queue, &picture)
    }

    /// Draws a frame to `view` and moves the effects on.
    fn draw(
        &mut self,
        target: &wgpu::Texture,
        world: &BattleWorld,
        camera: &BattleCamera,
        player: usize,
        loading: LoadingTime,
    ) {
        if self.is_selecting() {
            self.draw_select(target);
            return;
        }
        self.scouter.update(world, player);
        if self.stage.is_some() {
            match camera.split.as_deref() {
                None => {
                    self.split.clear();
                    self.draw_scene(target, world, camera, player, true);
                }
                Some(split) => self.draw_sides(target, world, split, player),
            }
            if self.is_bare {
                return;
            }
        }
        let view = &target.create_view(&wgpu::TextureViewDescriptor::default());
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("toki-render-encoder"),
            });

        if self.stage.is_some() {
            let through_scouter = self.scouter.is_on();
            let view_matrix = camera.view();
            let projection = projection_of(camera, aspect);
            let size = (self.config.width, self.config.height);
            let gamma_view = target.create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.gamma_format),
                ..Default::default()
            });
            // The first layer of the game's HUD, below the bars.
            let chest = |f: &Fighter| {
                let chara = self.characters.get(&f.id);
                chara.and_then(|c| c.chest_position()).unwrap_or(f.position)
            };
            let chests: Vec<_> = world.fighters.iter().map(chest).collect();
            let view_proj = projection * view_matrix;
            if through_scouter {
                self.hud_edge.merge(&self.device, &mut encoder, &gamma_view);
            }
            let has_clock = self.combo_counter.is_some();
            // The sprites from the back to the front.
            let mut layers: Vec<(&mut SpritePass, Layer)> = Vec::new();
            if let Some(split) = &camera.split
                && let Some((line, pass)) = &mut self.split_line
            {
                layers.push((pass, line.sprites(&split.split, size).into()));
            }
            // The first layer of the game's HUD, below the bars.
            if let Some((cursor, pass)) = &mut self.lock_cursor {
                cursor.update(world, player, &chests, view_proj, size);
                layers.push((pass, cursor.sprites(size).into()));
                if let Some((counter, pass)) = &mut self.combo_counter {
                    counter.update(world, player);
                    let mut sprites = counter.clock(world, size).unwrap_or_default();
                    if let Some(place) = cursor.place() {
                        sprites.extend(counter.sprites(place, size));
                    }
                    layers.push((pass, sprites.into()));
                }
            }
            let mut training_text = Vec::new();
            if let Some((displays, pass)) = &mut self.training_hud
                && world.training.is_some()
            {
                let (shown, frame_data) = (self.training_display, self.shows_frame_data);
                let own = self.pad_buttons.as_ref();
                layers.push((pass, displays.sprites(shown, frame_data, own, size).into()));
                training_text = displays.text(shown, frame_data);
            }
            let mut cut_ins = self.cut_ins.as_mut().map(|(cut_ins, pass)| {
                cut_ins.update(world, player, view_proj);
                (pass, Layer::Meshes(cut_ins.draw(size).meshes))
            });
            if !through_scouter {
                layers.extend(cut_ins.take());
            }
            let mut text = if let Some((gauges, pass)) = &mut self.gauges {
                gauges.update(world, player);
                layers.push((pass, gauges.sprites(size).into()));
                gauges.text(self.exact_hud)
            } else {
                hud::battle_text(world, player)
            };
            text.extend(training_text);
            if let Some((palette, pass)) = &mut self.skill_palette {
                palette.update(world, player, self.pad_buttons.as_ref());
                layers.push((pass, palette.sprites(size).into()));
                text.extend(palette.text());
            } else {
                let fighter = world.fighters.get(player);
                let own = self.pad_buttons.as_ref();
                text.extend(fighter.and_then(|f| hud::skill_menu(f, own)));
            }
            let (dual_hud, pass) = &mut self.dual_hud;
            dual_hud.update(world, player);
            let width = |line: &str, letters: f32| self.hud.text_width(line, letters, size);
            let banner = dual_hud.draw(self.pad_buttons.as_ref(), size, width);
            if let Some(pass) = pass {
                layers.push((pass, banner.sprites.into()));
            }
            text.extend(banner.text);
            if let Some(quest) = &world.quest
                && !has_clock
            {
                text.push(quest_hud::clock_text(quest));
            }
            // The scouter's readings take the place of all that but the
            // cut-ins, which still keeps up with the battle.
            if through_scouter {
                let (sprites, readings) =
                    (self.scouter).draw(world, player, &chests, view_proj, size);
                layers.clear();
                layers.extend(
                    self.scouter_pass
                        .as_mut()
                        .map(|pass| (pass, sprites.into())),
                );
                layers.extend(cut_ins);
                text = readings;
            }
            // The HUD only shows during the fight. Before and after it, there
            // is what the sequence itself shows, over the white.
            if !world.shows_hud() {
                layers.clear();
                text.clear();
            }
            if let Some(white) = demo_text::white(world, size) {
                layers.push((&mut self.white, vec![white].into()));
            }
            if let Some((art, pass)) = &mut self.demo_text {
                layers.push((pass, demo_text::sprites(art, world, player, size).into()));
            } else {
                text.extend(demo_text::text(world, player));
            }
            // Casts also talk in cutscenes.
            let spoken = world.quest.as_ref().and_then(|q| q.spoken_line());
            if let (Some((art, sizes, pass)), Some(spoken)) = (&mut self.talk, spoken) {
                layers.push((pass, art.sprites(&spoken, sizes, size).into()));
                let width = |line: &str, letters: f32| self.hud.text_width(line, letters, size);
                text.extend(art.text(&spoken, sizes, width));
            }
            for (pass, layer) in layers {
                let (device, queue) = (&self.device, &self.queue);
                match layer {
                    Layer::Sprites(sprites) => {
                        pass.draw(device, queue, &mut encoder, &gamma_view, size, &sprites);
                    }
                    Layer::Meshes(meshes) => {
                        pass.draw_meshes(device, queue, &mut encoder, &gamma_view, size, &meshes);
                    }
                }
            }
            self.hud.draw(
                &self.device,
                &self.queue,
                &mut encoder,
                &gamma_view,
                size,
                &text,
            );
        } else {
            let size = (self.config.width, self.config.height);
            self.loading_screen
                .draw(&self.device, &self.queue, view, size, loading);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.draw_quest_result(target);
        self.draw_menu(target);
    }

    /// Draws the two sides of a split picture, and puts them together.
    fn draw_sides(
        &mut self,
        target: &wgpu::Texture,
        world: &BattleWorld,
        split: &SplitView,
        player: usize,
    ) {
        let pictures = self.split.pictures(&self.device, self.size());
        for (picture, camera) in pictures.iter().zip(&split.cameras) {
            self.draw_scene(picture, world, camera, player, false);
        }
        let mut encoder = (self.device).create_command_encoder(&Default::default());
        let gamma_view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gamma_format),
            ..Default::default()
        });
        self.split
            .draw(&self.device, &mut encoder, &gamma_view, split.split.angle);
        self.queue.submit([encoder.finish()]);
    }

    /// Draws the battle as a camera sees it, without the HUD. The effects move
    /// on for the HUD of the fighter `player`. Without the stage
    /// (`MainSystem::SetDivided`), all is black behind the fighters.
    fn draw_scene(
        &mut self,
        target: &wgpu::Texture,
        world: &BattleWorld,
        camera: &BattleCamera,
        player: usize,
        shows_stage: bool,
    ) {
        let Some(stage) = &mut self.stage else {
            return;
        };
        let view = &target.create_view(&wgpu::TextureViewDescriptor::default());
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("toki-render-encoder"),
            });

        let through_scouter = self.scouter.is_on();
        let mut lighting = self.lighting;
        if let Some((fog, colors)) = self.scouter_filter.filter(|_| through_scouter) {
            (lighting.fog, lighting.color_correction) = (fog, colors);
        }

        let view_matrix = camera.view();
        let projection = projection_of(camera, aspect);
        let scene = SceneView {
            view: view_matrix,
            projection,
            eye: camera.eye,
            shadow: ShadowFrame::new(
                &lighting.shadow,
                lighting.stage_light.direction,
                view_matrix,
                projection,
                camera.eye,
                camera.target,
                &self.shadow,
            ),
            lighting: &lighting,
            time: world.elapsed_seconds(),
            screen: (self.config.width, self.config.height),
            overrides: &[],
        };
        let cam_uniform = CameraUniform::new(&scene);
        self.queue
            .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&cam_uniform));
        if let Some(rocks) = &mut self.rocks
            && shows_stage
        {
            rocks.retire(projection * view_matrix);
            let places: Vec<_> = rocks.places().collect();
            stage.place_rocks(&self.device, &self.queue, &places);
        }
        stage.update_game_constants(&self.queue, &scene);
        if shows_stage && self.graphics.particles {
            stage.update_particles(&self.queue, &mut encoder, &scene, world.tick);
        }

        // Update skinned character pose buffers (XV2 #EAN animations run at 60 fps).
        let anim_frame = world.elapsed_seconds() * 60.0;
        let mut vfx_owners: HashMap<u32, VfxOwnerState> = HashMap::new();
        for fighter in &world.fighters {
            let clip = fighter.mob_action.current_clip();
            let borrowed = clip.and_then(|clip| {
                let owner_id = fighter.anim_owner(clip.0)?;
                let ean = self.characters.get(&owner_id)?.ean(clip.0)?;
                Some((owner_id, ean))
            });
            if let Some(chara) = self.characters.get_mut(&fighter.id) {
                chara.become_chara(fighter.form().and_then(|f| f.chara()));
                chara.wear(fighter.form().and_then(|f| f.part_set()));
                chara.use_form_skills(fighter.mob_action.has_form_skills());
                let of_form = (fighter.form()).and_then(|f| chara.form_toon_table(f.kind()));
                let toon_table = fighter.mob_action.toon_table().or(of_form);
                chara.set_toon_table(&self.device, &self.queue, toon_table);
                let yaw = (-fighter.facing.x).atan2(-fighter.facing.z);
                let feet = fighter.feet() + Vec3::Y * fighter.raise();
                let stand = Quat::from_rotation_y(yaw) * Quat::from_rotation_z(fighter.lean);
                let turn = stand * Quat::from_rotation_x(fighter.body_pitch());
                let stand = Mat4::from_rotation_translation(stand, feet);
                let blend = ActionBlend {
                    weight: fighter.mob_action.blend_weight(),
                    root_shift: fighter.mob_action.root_shift(),
                    tail: fighter.mob_action.tail_pose(),
                    faces: fighter.mob_action.face_poses(),
                    gaze: fighter.mob_action.gaze(),
                };
                let frame = match clip {
                    Some((ean_type, index, frame, flags))
                        if index >= 0
                            && chara.play_action_clip_with_owner(
                                ean_type,
                                index as usize,
                                flags,
                                blend,
                                borrowed,
                            ) =>
                    {
                        frame
                    }
                    _ => anim_frame,
                };
                chara.set_tick(self.has_physics.then_some(world.tick));
                let model = chara.update_pose(
                    &self.queue,
                    stand,
                    fighter.body_pitch(),
                    fighter.mob_action.chest_bend(),
                    frame,
                );
                let bones = chara.bone_world_matrices();
                vfx_owners.insert(
                    fighter.id,
                    VfxOwnerState {
                        world_matrix: model,
                        rotation: quat_from_basis(model),
                        position: fighter.position,
                        forward: fighter.facing.normalize_or(Vec3::NEG_Z),
                        up: (turn * Vec3::Y).normalize_or(Vec3::Y),
                        ground_height: fighter.position.y
                            - FIGHTER_HALF_HEIGHT
                            - fighter.altitude(),
                        scale: Vec3::ONE,
                        time_scale: fighter.mob_action.anim_speed().max(0.0),
                        bone_offsets: chara.bone_offsets(&bones),
                        bones,
                    },
                );
            }
        }

        vfx_owners.extend(shot_owners(world));
        vfx_owners.extend(self.vfx_observer.stage_owners());
        let assists = self.vfx_observer.assist_owners(world, &vfx_owners);
        vfx_owners.extend(assists);

        // Observe battle triggers & advance VFX before updating character shader constants
        // so `#ECF` ColorFade and BAC Type `0x17` scanline slicing apply on the same frame.
        let vfx_camera = VfxCamera::from_view_proj(view_matrix, projection, camera.eye);
        self.vfx_observer.viewer = world.fighters.get(player).map(|f| f.id);
        self.vfx_observer
            .observe_and_update(world, &vfx_owners, &vfx_camera, &mut self.vfx);
        self.post.set_color_correction(
            &self.queue,
            post::color_correction_with(
                &lighting.color_correction,
                self.vfx_observer.screen.filter(),
            ),
        );
        let blur = (self.vfx_observer.screen.blur())
            .and_then(|blur| radial_blur::blur_matrix(blur, view_matrix, projection));
        self.post.set_blur(&self.queue, blur);
        let exposure = self.vfx_observer.screen.exposure();
        self.post.set_exposure(&self.queue, exposure);

        let lights = self.vfx.active_lights();
        let dyn_lights: Vec<_> = lights
            .iter()
            .copied()
            .map(DynamicPointLight::from)
            .collect();
        let base_chara_light = lighting.chara_light_world(view_matrix);
        for fighter in &world.fighters {
            if let Some(chara) = self.characters.get_mut(&fighter.id) {
                let (light, dyn_toon) = assign_light_chara(
                    base_chara_light,
                    lighting.rim_color,
                    chara.chest_position().unwrap_or(fighter.position),
                    &dyn_lights,
                );
                // Characters in menus stay clean, even in the battles of a demonstration.
                let battle_damage = if self.is_bare {
                    [false; 2]
                } else {
                    fighter.battle_damage()
                };
                chara.update_game_constants_with_effects(
                    &self.queue,
                    &scene,
                    |material| self.vfx.fighter_fade(fighter.id, material),
                    light,
                    dyn_toon,
                    CharaSubBufferParams::from(&fighter.sub_buffer),
                    battle_damage,
                );
            }
        }
        // `Mob +0x74 & 0x10`: a move's recorded camera can leave out the others, with their
        // effects. The scouter's view is from inside the player's head.
        let mut hidden: Vec<u32> = (world.fighters.iter().enumerate())
            .filter(|&(i, _)| {
                camera.alone.is_some_and(|alone| alone != i)
                    || camera.inside == Some(i)
                    || world.fighters[i].is_away()
            })
            .map(|(_, f)| f.id)
            .collect();
        if !shows_stage {
            hidden.extend(self.vfx_observer.stage_owners().map(|(id, _)| id));
        }
        let is_drawn = |f: &Fighter| {
            !f.mob_action.is_hidden() && !f.statuses.is_candy() && !hidden.contains(&f.id)
        };
        self.vfx.prepare(
            &self.device,
            &self.queue,
            &scene,
            &vfx_camera,
            &hidden,
            self.game_shaders.as_mut(),
        );

        let mut pass = self
            .shadow
            .begin(&self.queue, &mut encoder, &scene.shadow, scene.time);
        let has_shadows = self.shadow.is_on();
        if shows_stage && has_shadows {
            stage.draw_shadow(&mut pass);
        }
        for fighter in &world.fighters {
            if has_shadows
                && let Some(chara) = self.characters.get(&fighter.id)
                && is_drawn(fighter)
            {
                chara.draw_shadow(&mut pass, &self.chara_pipeline);
            }
        }
        if has_shadows {
            self.vfx.draw_shadow(&mut pass);
        }
        drop(pass);

        if shows_stage {
            stage.draw_reflection(&self.queue, &mut encoder, &self.reflection, &scene);
        }
        if let Some(noise) = &self.water_noise
            && shows_stage
            && stage.needs_scene_depth()
        {
            noise.draw(&self.queue, &mut encoder, scene.time);
        }

        let sky = if shows_stage {
            wgpu::Color {
                r: 0.964,
                g: 0.973,
                b: 0.982,
                a: 1.0,
            }
        } else {
            wgpu::Color::BLACK
        };
        let color = self.post.scene_view();
        let glare = self.post.glare_view();
        let mut pass = begin_main_pass(&mut encoder, color, glare, &self.depth_view, Some(sky));

        if shows_stage {
            stage.draw_opaque(&mut pass, &self.camera_bind_group);
        }
        if shows_stage && stage.needs_reflection() {
            drop(pass);
            self.screen_reflection.draw(
                &self.device,
                &self.queue,
                &mut encoder,
                &self.reflection,
                &scene,
                color,
                &self.depth_only_view,
            );
            pass = begin_main_pass(&mut encoder, color, glare, &self.depth_view, None);
        }

        // Of the fighters with an outline, by their number in the stencil buffer less one.
        let mut edge_colors = Vec::new();
        let visible: Vec<_> = world
            .fighters
            .iter()
            .filter(|f| is_drawn(f))
            .filter_map(|f| {
                let chara = self.characters.get(&f.id)?;
                let params = CharaSubBufferParams::from(&f.sub_buffer);
                let edge = self.vfx_observer.screen.edge(f.id);
                let number = edge.filter(|_| !params.is_translucent()).map_or(0, |edge| {
                    let place = chara.chest_position().unwrap_or(f.position);
                    let strength = edge.strength(place.distance(camera.eye));
                    edge_colors.push(edge.color.map(|c| c * strength));
                    edge_colors.len() as u32
                });
                Some((chara, params, stencil_reference(number)))
            })
            .collect();
        if through_scouter {
            drop(pass);
            self.hud_edge.before_fighters(
                &self.device,
                &mut encoder,
                &self.depth_only_view,
                (self.config.width, self.config.height),
            );
            pass = begin_main_pass(&mut encoder, color, glare, &self.depth_view, None);
        }
        for (chara, _, stencil) in visible.iter().filter(|(_, p, _)| !p.is_translucent()) {
            chara.draw(
                &mut pass,
                &self.chara_pipeline,
                &self.camera_bind_group,
                *stencil,
            );
        }
        // The see-through ones fill the depth buffer here too, so that
        // water and effects know they are there.
        let see_through = |last: bool| {
            let wanted =
                move |p: &CharaSubBufferParams| p.is_translucent() && p.merges_last == last;
            visible.iter().filter(move |(_, p, _)| wanted(p))
        };
        let merges_at_the_end = see_through(true).next().is_some();
        for last in [false, true] {
            if see_through(last).next().is_none() {
                continue;
            }
            drop(pass);
            let mut sub_pass = self
                .sub_buffer
                .begin_capture(&mut encoder, &self.depth_view, last);
            for (chara, _, stencil) in see_through(last) {
                chara.draw(
                    &mut sub_pass,
                    &self.chara_pipeline,
                    &self.camera_bind_group,
                    *stencil,
                );
            }
            drop(sub_pass);
            if !last {
                self.sub_buffer.merge(&mut encoder, color, glare, last);
            }
            pass = begin_main_pass(&mut encoder, color, glare, &self.depth_view, None);
        }

        if through_scouter {
            drop(pass);
            self.hud_edge.after_fighters(
                &self.device,
                &mut encoder,
                &self.depth_only_view,
                (camera.near, camera.far),
            );
            pass = begin_main_pass(&mut encoder, color, glare, &self.depth_view, None);
        }

        if !edge_colors.is_empty() {
            drop(pass);
            self.chara_edge.find_fighters(
                &self.device,
                &mut encoder,
                &self.depth_view,
                (self.config.width, self.config.height),
                &edge_colors,
            );
            pass = begin_main_pass(&mut encoder, color, glare, &self.depth_view, None);
        }

        if shows_stage {
            self.vfx.draw_craters(&mut pass);
            drop(pass);
            self.bg_edge.draw(
                &self.device,
                &self.queue,
                &mut encoder,
                color,
                &self.depth_view,
                &self.depth_only_view,
                &lighting.edge_line,
                self.graphics.hdr_filter,
                projection,
            );
            pass = begin_main_pass(&mut encoder, color, glare, &self.depth_view, None);
        }

        let sspl_active = has_stage_lights(&dyn_lights);
        if stage.needs_scene_depth() || self.vfx.has_draws() || sspl_active {
            drop(pass);
            self.scene_depth
                .capture(&self.device, &mut encoder, &self.depth_only_view);
            if self.vfx.has_draws() {
                self.vfx
                    .capture_scene_color(&self.device, &mut encoder, color);
            }
            pass = begin_main_pass(&mut encoder, color, glare, &self.depth_view, None);
        }
        if shows_stage {
            stage.draw_water(&mut pass, &self.camera_bind_group, camera.eye);
            stage.draw_transparent(&mut pass, &self.camera_bind_group, camera.eye);
            if self.graphics.particles {
                stage.draw_particles(&mut pass);
            }
        }
        if let Some(fill) = self.vfx_observer.screen.fill() {
            self.screen_fill.draw(&self.device, &mut pass, fill);
        }
        self.vfx.draw(&mut pass, SubScene::Main);
        drop(pass);
        if sspl_active {
            self.sspl.draw(
                &self.queue,
                &mut encoder,
                color,
                &self.depth_view,
                &scene,
                &dyn_lights,
            );
        }
        if self.vfx.has_low_rez_draws() || !edge_colors.is_empty() {
            self.low_rez
                .draw(&mut encoder, color, glare, |pass, sub_scene| {
                    self.vfx.draw(pass, sub_scene);
                    if sub_scene == SubScene::LowRezSmoke && !edge_colors.is_empty() {
                        self.chara_edge.draw(&self.device, pass);
                    }
                });
        }
        // After the effects and their lights (`MergeCharaSubBuffer Final`).
        if merges_at_the_end {
            self.sub_buffer.merge(&mut encoder, color, glare, true);
        }

        let haze: Vec<_> = self.vfx_observer.screen.haze().collect();
        if !haze.is_empty() {
            let size = (self.config.width, self.config.height);
            self.heat_haze.draw(
                &self.device,
                &mut encoder,
                heat_haze::Target {
                    scene: color,
                    depth: &self.depth_only_view,
                    size,
                },
                &vfx_camera,
                &haze,
            );
        }

        let shapes: Vec<_> = self.vfx_observer.screen.shapes().collect();
        if shapes.is_empty() {
            self.post.draw(&self.device, &mut encoder, view);
        } else {
            let size = (self.config.width, self.config.height);
            let picture = self.distortion.picture(&self.device, size);
            self.post.draw(&self.device, &mut encoder, picture);
            let gamma_view = target.create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.gamma_format),
                ..Default::default()
            });
            self.distortion.draw(
                &self.device,
                &mut encoder,
                &gamma_view,
                &vfx_camera,
                &shapes,
            );
        }
        self.queue.submit([encoder.finish()]);
    }

    /// Draws the result of a quest over what was drawn so far.
    fn draw_quest_result(&mut self, target: &wgpu::Texture) {
        let size = (self.config.width, self.config.height);
        let Some(layer) = &mut self.quest_result else {
            return;
        };
        let Some(screen) =
            (layer.screen.as_ref()).filter(|screen| self.stage.is_some() && !screen.is_closed())
        else {
            return;
        };
        let view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gamma_format),
            ..Default::default()
        });
        let (device, queue) = (&self.device, &self.queue);
        let width = |line: &str, letters: f32| self.hud.text_width(line, letters, size);
        self.hints = menu::place_hints(screen.hints(), width);
        let drawing = screen.draw(size);
        let mut lines = (self.menu_pass).hint_layer(&self.hints, &[], size);
        let (seconds, moment) = screen.title();
        lines
            .sprites
            .extend(self.menu_pass.result_title(size, seconds, moment));
        if screen.has_description() {
            lines.sprites.extend(self.menu_pass.guide(size));
        }
        lines.text.extend(drawing.text);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("quest-result-encoder"),
        });
        (layer.pass).draw_meshes(device, queue, &mut encoder, &view, size, &drawing.meshes);
        (self.menu_pass).draw(device, queue, &mut encoder, &view, size, &lines);
        (self.hud).draw(device, queue, &mut encoder, &view, size, &lines.text);
        queue.submit([encoder.finish()]);
    }

    /// Draws the select screen: the background and its pictures, the text over
    /// them, and the hints.
    fn draw_select(&mut self, target: &wgpu::Texture) {
        let size = (self.config.width, self.config.height);
        let width = |line: &str, letters: f32| self.hud.text_width(line, letters, size);
        // A page over the screen has its own, in the same place.
        let hints = self.menu.as_ref().map_or(self.select_hints, |_| &[]);
        self.hints = menu::place_hints(hints, width);
        let Some(select) = &mut self.select else {
            return;
        };
        let view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gamma_format),
            ..Default::default()
        });
        let (device, queue) = (&self.device, &self.queue);
        let picture = select.picture(size);
        let new_encoder = || {
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("select-encoder"),
            })
        };
        let mut encoder = new_encoder();
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("select-clear"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            ..Default::default()
        });
        select.draw_background(device, queue, &mut encoder, &view, size);
        if let Some(preview) = &mut self.preview
            && let Some(seconds) = select.character_clock()
        {
            let tools = preview::Tools {
                device,
                queue,
                charas: &self.chara_pipeline,
                shadow: &self.shadow,
                post: &mut self.post,
                depth: &self.depth_view,
                depth_only: &self.depth_only_view,
                camera_buffer: &self.camera_buffer,
                camera_bind_group: &self.camera_bind_group,
            };
            preview.draw(tools, &mut encoder, &view, size, seconds);
        }
        select.draw(device, queue, &mut encoder, &view, size, &picture.drawing);
        (self.hud).draw(
            device,
            queue,
            &mut encoder,
            &view,
            size,
            &picture.drawing.text,
        );
        queue.submit([encoder.finish()]);
        let layer = (self.menu_pass).hint_layer(&self.hints, &picture.buttons, size);
        let mut encoder = new_encoder();
        (self.menu_pass).draw(device, queue, &mut encoder, &view, size, &layer);
        (self.hud).draw(device, queue, &mut encoder, &view, size, &layer.text);
        queue.submit([encoder.finish()]);
        self.draw_menu(target);
    }

    /// Draws the open menu, or the one that leaves. After the frame was
    /// submitted, because the text of the HUD and that of the menu use the same
    /// buffer.
    fn draw_menu(&mut self, target: &wgpu::Texture) {
        let size = (self.config.width, self.config.height);
        let width = |line: &str, letters: f32| self.hud.text_width(line, letters, size);
        if let Some(menu) = &self.menu {
            self.hints = menu::place_hints(menu.hints(), width);
        }
        if self.menu_pass.is_empty() {
            return;
        }
        let view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(self.gamma_format),
            ..Default::default()
        });
        let (device, queue) = (&self.device, &self.queue);
        let has_character =
            matches!(&self.menu, Some(Page::Options(options)) if options.has_character());
        for (i, layer) in (self
            .menu_pass
            .layers(size, self.pad_buttons.as_ref(), width)
            .into_iter())
        .enumerate()
        {
            if i == 1
                && has_character
                && let Some(preview) = &mut self.preview
            {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("menu-character-encoder"),
                });
                let tools = preview::Tools {
                    device,
                    queue,
                    charas: &self.chara_pipeline,
                    shadow: &self.shadow,
                    post: &mut self.post,
                    depth: &self.depth_view,
                    depth_only: &self.depth_only_view,
                    camera_buffer: &self.camera_buffer,
                    camera_bind_group: &self.camera_bind_group,
                };
                preview.draw(tools, &mut encoder, &view, size, self.menu_pass.seconds());
                if let Some(select) = &mut self.select
                    && let Some(chart) = select.side_chart(size)
                {
                    select.draw(device, queue, &mut encoder, &view, size, &chart);
                    (self.hud).draw(device, queue, &mut encoder, &view, size, &chart.text);
                }
                queue.submit([encoder.finish()]);
            }
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("menu-encoder"),
            });
            (self.menu_pass).draw(device, queue, &mut encoder, &view, size, &layer);
            (self.hud).draw(device, queue, &mut encoder, &view, size, &layer.text);
            queue.submit([encoder.finish()]);
            // The page has the window behind them.
            if i == 1
                && let Some(select) = &mut self.select
                && let Some(teams) = select.side_window(size)
            {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("menu-teams-encoder"),
                });
                select.draw(device, queue, &mut encoder, &view, size, &teams);
                (self.hud).draw(device, queue, &mut encoder, &view, size, &teams.text);
                queue.submit([encoder.finish()]);
            }
        }
    }
}

/// The end of a quest.
struct QuestResultLayer {
    art: QuestResultArt,
    pass: SpritePass,
    screen: Option<QuestResultScreen>,
}

/// Starts drawing the scene: over `clear`, or on top of what is there.
/// Attachment 0 is `Main Scene` and attachment 1 is `Mrt Scene` (cleared to black).
pub fn begin_main_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    glare: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    clear: Option<wgpu::Color>,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("battle-main-pass"),
        color_attachments: &[
            Some(wgpu::RenderPassColorAttachment {
                view: color,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            }),
            Some(wgpu::RenderPassColorAttachment {
                view: glare,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: clear.map_or(wgpu::LoadOp::Load, |_| {
                        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                    }),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            }),
        ],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: clear.map_or(wgpu::LoadOp::Load, |_| wgpu::LoadOp::Clear(1.0)),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: Some(wgpu::Operations {
                load: clear.map_or(wgpu::LoadOp::Load, |_| wgpu::LoadOp::Clear(0)),
                store: wgpu::StoreOp::Store,
            }),
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

/// Reads a texture with 4 bytes a pixel, row by row. This waits for the graphics card.
#[cfg(not(target_arch = "wasm32"))]
fn read_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    texture: &wgpu::Texture,
) -> Result<Vec<u8>, String> {
    let (width, height) = (texture.width(), texture.height());
    let row = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("picture-readback"),
        size: u64::from(row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| e.to_string())?;
    let data = readback
        .slice(..)
        .get_mapped_range()
        .map_err(|e| e.to_string())?;
    Ok(data
        .chunks(row as usize)
        .flat_map(|line| &line[..width as usize * 4])
        .copied()
        .collect())
}

fn create_depth_views(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::TextureView, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("depth-texture"),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: DEPTH_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let full = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let depth_only = texture.create_view(&wgpu::TextureViewDescriptor {
        aspect: wgpu::TextureAspect::DepthOnly,
        ..Default::default()
    });
    (full, depth_only)
}

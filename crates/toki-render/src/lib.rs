//! WebGPU (`wgpu`) renderer targeting both native GPUs and browser WebGPU.

pub mod camera;
pub mod chara;
pub mod game_shader;
pub mod lighting;
pub mod loading;
pub mod post;
pub mod reflection;
pub mod scene_depth;
pub mod screen_reflection;
pub mod shadow;
pub mod stage;
pub mod vfx;
pub mod vfx_driver;

#[cfg(test)]
mod shader_tests;

use std::collections::HashMap;

use glam::{Mat4, Quat, Vec3};
use toki_formats::chara::CharaAsset;
use toki_formats::dds::RgbaImage;
use toki_formats::stage::StageAsset;
use toki_formats::vfx::{AurFile, VfxPackage};
use toki_formats::wgsl_cache::WgslCache;
use toki_sim::{BattleCamera, BattleWorld, FIGHTER_HALF_HEIGHT};

use crate::camera::{CameraUniform, SceneTargets, SceneView};
use crate::chara::{CharaGpu, CharaPipeline};
use crate::game_shader::GameShaderCache;
use crate::lighting::SceneLighting;
use crate::loading::LoadingScreen;
use crate::post::{PostPass, SCENE_FORMAT};
use crate::reflection::ReflectionMap;
use crate::scene_depth::SceneDepth;
use crate::screen_reflection::ScreenReflection;
use crate::shadow::{ShadowFrame, ShadowMap};
use crate::stage::StageGpu;
use crate::vfx::{BoneMatrixLookup, VfxPackageKey, VfxSystem};
use crate::vfx_driver::VfxDriver;

/// Cross-fade between two action clips. BAC animation items carry their own
/// blend time, which is not read yet.
const ACTION_BLEND_SECONDS: f32 = 0.1;
/// A clip that leaves the body turned by more than this (radians) is not blended
/// into the next one.
const ROOT_TURN_NO_BLEND: f32 = 0.2;

const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Main WebGPU renderer owning the swapchain surface, device, loading screen,
/// stage geometry, and skinned character pipelines.
pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    depth_view: wgpu::TextureView,
    post: PostPass,
    shadow: ShadowMap,
    reflection: ReflectionMap,
    scene_depth: SceneDepth,
    screen_reflection: ScreenReflection,
    camera_buffer: wgpu::Buffer,
    camera_bgl: wgpu::BindGroupLayout,
    camera_bind_group: wgpu::BindGroup,
    loading_screen: LoadingScreen,
    stage: Option<StageGpu>,
    chara_pipeline: CharaPipeline,
    characters: HashMap<u32, CharaGpu>,
    vfx: VfxSystem,
    vfx_driver: VfxDriver,
    lighting: SceneLighting,
    /// The stage's texture that the toon shaders add to fighters.
    environment_toon: Option<RgbaImage>,
    /// The game's own shaders, when the loader found them in `data.cpk`.
    game_shaders: Option<GameShaderCache>,
}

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
        let width = width.max(1);
        let height = height.max(1);

        let instance = wgpu::Instance::new(instance_descriptor());
        let surface = instance
            .create_surface(target)
            .map_err(|e| format!("failed to create wgpu surface: {e}"))?;

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: Some(&surface),
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .map_err(|e| format!("failed to find a compatible WebGPU adapter: {e}"))?;

        log::info!("Using GPU adapter: {:?}", adapter.get_info());

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("toki-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults()
                    .using_resolution(adapter.limits()),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                default_queue: wgpu::QueueDescriptor::default(),
            })
            .await
            .map_err(|e| format!("failed to request WebGPU device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.has_srgb_suffix())
            .unwrap_or(caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width,
            height,
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let depth_view = create_depth_view(&device, width, height);

        let lighting = SceneLighting::default();
        let post = PostPass::new(&device, config.format, width, height);
        post.set_color_correction(&queue, post::color_correction(&lighting.color_correction));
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
        let shadow = ShadowMap::new(&device);
        let reflection = ReflectionMap::new(&device, &camera_bgl, SCENE_FORMAT, DEPTH_FORMAT);
        let screen_reflection = ScreenReflection::new(&device);
        let scene_depth = SceneDepth::new(&device);
        let targets = SceneTargets {
            camera_bgl: &camera_bgl,
            color_format: SCENE_FORMAT,
            depth_format: DEPTH_FORMAT,
            shadow: &shadow,
            reflection: &reflection,
            depth: &scene_depth,
        };
        let chara_pipeline = CharaPipeline::new(&device, &targets);
        let vfx = VfxSystem::new(&device, &queue, &targets);

        Ok(Self {
            surface,
            device,
            queue,
            config,
            depth_view,
            post,
            shadow,
            reflection,
            scene_depth,
            screen_reflection,
            camera_buffer,
            camera_bgl,
            camera_bind_group,
            loading_screen,
            stage: None,
            chara_pipeline,
            characters: HashMap::new(),
            vfx,
            vfx_driver: VfxDriver::new(),
            lighting,
            environment_toon: None,
            game_shaders: None,
        })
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
        self.environment_toon = stage.lighting.environment_toon.clone();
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
            },
            stage,
            self.game_shaders.as_mut(),
        ));
    }

    /// Makes the game's own shaders (read from the user's `data.cpk`) available
    /// to stages and characters uploaded after this call. Materials whose
    /// technique cannot be translated keep the engine's shader. `saved` holds
    /// the translations of earlier runs, or nothing.
    pub fn set_game_shaders(
        &mut self,
        archive: toki_formats::shader_archive::ShaderArchive,
        saved: WgslCache,
    ) {
        self.game_shaders = Some(GameShaderCache::new(
            archive,
            saved,
            SCENE_FORMAT,
            DEPTH_FORMAT,
        ));
    }

    /// Translations to save for the next run, if there are new ones.
    pub fn take_unsaved_shaders(&mut self) -> Option<Vec<u8>> {
        self.game_shaders.as_mut()?.wgsl_cache().take_unsaved()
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
        );
        log::info!(
            "Fighter {fighter_id}: {} of {} draws use the game's shaders",
            gpu.game_shader_draws(),
            asset.draws.len()
        );
        self.characters.insert(fighter_id, gpu);
    }

    /// Uploads and registers a decoded `.eepk` VFX package under `key`.
    pub fn set_vfx_package(&mut self, key: VfxPackageKey, pkg: &VfxPackage) {
        self.vfx
            .register_package(&self.device, &self.queue, key, pkg);
    }

    /// Installs `aura_setting.aur` for resolving character boost/dash auras.
    pub fn set_vfx_aur(&mut self, aur: AurFile) {
        self.vfx_driver.set_aur(aur);
    }

    /// Assigns `fighter_id`'s aura ID from `aura_setting.aur`.
    pub fn set_fighter_aura_id(&mut self, fighter_id: u32, aura_id: u32) {
        self.vfx_driver.set_fighter_aura_id(fighter_id, aura_id);
    }

    /// Clears active VFX particles/trails and resets watcher state (on stage reload).
    pub fn reset_vfx(&mut self) {
        self.vfx.clear_active();
        self.vfx_driver.reset();
    }

    /// Advances render-side VFX simulation from the latest [`BattleWorld`] tick.
    pub fn update_vfx(&mut self, world: &BattleWorld) {
        let lookup = CharaBoneLookup {
            characters: &self.characters,
            world,
        };
        self.vfx_driver.update(world, &mut self.vfx, &lookup);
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
        self.surface.configure(&self.device, &self.config);
        self.depth_view = create_depth_view(&self.device, width, height);
        self.post.resize(&self.device, width, height);
    }

    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    /// Renders either the placeholder loading screen (while awaiting CPK assets)
    /// or the active battle scene.
    pub fn render(
        &mut self,
        world: &BattleWorld,
        camera: &BattleCamera,
        wall_elapsed_seconds: f32,
    ) {
        let (frame, needs_reconfigure) = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => (frame, false),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => (frame, true),
            wgpu::CurrentSurfaceTexture::Timeout | wgpu::CurrentSurfaceTexture::Occluded => return,
            wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                self.surface.configure(&self.device, &self.config);
                return;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                log::error!("WebGPU surface validation error while acquiring frame");
                return;
            }
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let aspect = self.config.width as f32 / self.config.height.max(1) as f32;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("toki-render-encoder"),
            });

        if let Some(stage) = &mut self.stage {
            let view_matrix = camera.view();
            let projection = glam::camera::lh::proj::directx::perspective(
                camera.fov_y_radians,
                aspect.max(0.1),
                camera.near,
                camera.far,
            );
            let scene = SceneView {
                view: view_matrix,
                projection,
                eye: camera.eye,
                shadow: ShadowFrame::new(
                    &self.lighting.shadow,
                    self.lighting.stage_light.direction,
                    view_matrix,
                    projection,
                    camera.eye,
                    camera.target,
                ),
                lighting: &self.lighting,
                time: world.elapsed_seconds(),
                screen: (self.config.width, self.config.height),
                overrides: &[],
            };
            let cam_uniform = CameraUniform::new(&scene);
            self.queue
                .write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&cam_uniform));
            stage.update_game_constants(&self.queue, &scene);

            // Update skinned character pose buffers (XV2 #EAN animations run at 60 fps).
            let anim_frame = world.elapsed_seconds() * 60.0;
            for fighter in &world.fighters {
                let borrowed = fighter.grab_anim_owner().and_then(|owner_id| {
                    self.characters
                        .get(&owner_id)?
                        .ean()
                        .map(|ean| (owner_id, ean))
                });
                if let Some(chara) = self.characters.get_mut(&fighter.id) {
                    let yaw = (-fighter.facing.x).atan2(-fighter.facing.z);
                    let feet = fighter.position - Vec3::Y * FIGHTER_HALF_HEIGHT;
                    // The body tilts about its middle, not its feet.
                    let turn = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(fighter.pitch);
                    let middle = Vec3::Y * FIGHTER_HALF_HEIGHT;
                    let model =
                        Mat4::from_rotation_translation(turn, feet + middle - turn * middle);
                    // Pose the clip the fighter's BAC action is playing, at
                    // the sim's frame; without one, keep the idle loop.
                    // The body has just taken over the last clip's turn, so
                    // blending from the old pose would spin it. The game
                    // drops the blend for any turn; a small one hardly
                    // shows.
                    let blend = if fighter.root_turn().abs() > ROOT_TURN_NO_BLEND {
                        0.0
                    } else {
                        ACTION_BLEND_SECONDS
                    };
                    let frame = match fighter.mob_action.current_clip() {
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
                    chara.update_pose(&self.queue, model, frame);
                    chara.update_game_constants(&self.queue, &scene);
                }
            }

            let mut pass = self
                .shadow
                .begin(&self.queue, &mut encoder, &scene.shadow, scene.time);
            stage.draw_shadow(&mut pass);
            for fighter in &world.fighters {
                if let Some(chara) = self.characters.get(&fighter.id)
                    && !fighter.mob_action.is_hidden()
                {
                    chara.draw_shadow(&mut pass, &self.chara_pipeline);
                }
            }
            drop(pass);

            stage.draw_reflection(&self.queue, &mut encoder, &self.reflection, &scene);

            let sky = wgpu::Color {
                r: 0.964,
                g: 0.973,
                b: 0.982,
                a: 1.0,
            };
            let color = self.post.scene_view();
            let mut pass = begin_main_pass(&mut encoder, color, &self.depth_view, Some(sky));

            stage.draw_opaque(&mut pass, &self.camera_bind_group);
            if stage.needs_reflection() {
                drop(pass);
                self.screen_reflection.draw(
                    &self.device,
                    &self.queue,
                    &mut encoder,
                    &self.reflection,
                    &scene,
                    color,
                    &self.depth_view,
                );
                pass = begin_main_pass(&mut encoder, color, &self.depth_view, None);
            }

            for fighter in &world.fighters {
                if let Some(chara) = self.characters.get(&fighter.id)
                    && !fighter.mob_action.is_hidden()
                {
                    chara.draw(&mut pass, &self.chara_pipeline, &self.camera_bind_group);
                }
            }

            if stage.needs_scene_depth() {
                drop(pass);
                self.scene_depth
                    .capture(&self.device, &mut encoder, &self.depth_view);
                pass = begin_main_pass(&mut encoder, color, &self.depth_view, None);
            }
            stage.draw_water(&mut pass, &self.camera_bind_group, camera.eye);
            stage.draw_transparent(&mut pass, &self.camera_bind_group, camera.eye);
            drop(pass);

            self.vfx.prepare(&self.queue, view_matrix, camera.eye);
            let mut vfx_pass = begin_main_pass(&mut encoder, color, &self.depth_view, None);
            self.vfx.draw(&mut vfx_pass, &self.camera_bind_group);
            drop(vfx_pass);

            self.post.draw(&mut encoder, &view);
        } else {
            self.loading_screen
                .update(&self.queue, wall_elapsed_seconds, aspect);

            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("loading-screen-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.02,
                            g: 0.03,
                            b: 0.06,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            self.loading_screen.draw(&mut pass);
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(frame);

        if needs_reconfigure {
            self.surface.configure(&self.device, &self.config);
        }
    }
}

struct CharaBoneLookup<'a> {
    characters: &'a HashMap<u32, CharaGpu>,
    world: &'a BattleWorld,
}

impl BoneMatrixLookup for CharaBoneLookup<'_> {
    fn fighter_root_matrix(&self, fighter_id: u32) -> Option<Mat4> {
        if let Some(c) = self.characters.get(&fighter_id) {
            return Some(c.model_matrix());
        }
        let f = self.world.fighters.iter().find(|f| f.id == fighter_id)?;
        let yaw = (-f.facing.x).atan2(-f.facing.z);
        let feet = f.position - Vec3::Y * FIGHTER_HALF_HEIGHT;
        let turn = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(f.pitch);
        let middle = Vec3::Y * FIGHTER_HALF_HEIGHT;
        Some(Mat4::from_rotation_translation(
            turn,
            feet + middle - turn * middle,
        ))
    }

    fn fighter_bone_by_name(&self, fighter_id: u32, name: &str) -> Option<Mat4> {
        self.characters.get(&fighter_id)?.bone_world_matrix(name)
    }

    fn fighter_bone_by_slot(&self, fighter_id: u32, slot: u16) -> Option<Mat4> {
        self.characters
            .get(&fighter_id)?
            .bone_world_matrix_by_slot(slot)
    }
}

/// Starts drawing the scene: over `clear`, or on top of what is there.
pub fn begin_main_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    color: &wgpu::TextureView,
    depth: &wgpu::TextureView,
    clear: Option<wgpu::Color>,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("battle-main-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: color,
            resolve_target: None,
            ops: wgpu::Operations {
                load: clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear),
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view: depth,
            depth_ops: Some(wgpu::Operations {
                load: clear.map_or(wgpu::LoadOp::Load, |_| wgpu::LoadOp::Clear(1.0)),
                store: wgpu::StoreOp::Store,
            }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    })
}

fn create_depth_view(device: &wgpu::Device, width: u32, height: u32) -> wgpu::TextureView {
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
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

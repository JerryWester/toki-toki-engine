//! The post-processing pass: MRT glare / bloom pyramid, premapped extended
//! Reinhard tone curve, and stage colour correction.
//!
//! The game hands `Main Scene` (`RenderColorBufferId(0)`) and `Mrt Scene`
//! (`RenderColorBufferId(1)`) to YEBIS (`PostFxInterface::applyYebisPfxState`
//! in `render_pass_x64.dll`), which blurs the MRT glare buffer, adds it in
//! premapped HDR space, re-applies the tone curve, and applies the colour
//! correction matrix:
//!
//! - **MRT glare pyramid**: 5-level half-resolution downsample + 9-tap
//!   separable Gaussian blur + progressive tent upsample on `Mrt Scene`,
//!   weighted across scales and scaled by `.spm` `m_postfx_u14[0]` (default
//!   `3.0`).
//! - **Tone curve**: extended Reinhard, exposure 1, white point 32
//!   (`PostFxInterface.cpp`, `sub_18007c4c0(ctx, 1.0, 1.0, -1, 32.0, ...)`),
//!   in its "premapped" form: undone on `Main Scene`, combined additively with
//!   bloom, and redone. When bloom is zero, the inverse and forward curves
//!   cancel to float32 precision.
//! - **Gamma**: 1.0, that is none. The scene image is gamma-space colour from
//!   the shaders to the screen, and blending happens in gamma space too.
//! - **Colour matrix**: built by [`color_correction`] from the stage's `.spm`.
//!
//! Depth of field, motion blur, light shafts and dithering are not covered.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Vec3, Vec4};
use toki_formats::spm::{SpmColorCorrection, SpmGlare};
use wgpu::util::DeviceExt;

/// Format of the scene and MRT glare render targets. Both hold gamma-space
/// colour, so they must not be sRGB formats.
pub const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Format of the intermediate bloom pyramid targets (`Rgba16Float` is
/// renderable and linear-filterable in core WebGPU without optional features).
const GLARE_PYRAMID_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// Extended Reinhard white point (`PostFxInterface::applyYebisPfxState`).
const REINHARD_WHITE: f32 = 32.0;

/// Number of mip levels in the bloom pyramid (`1/2`, `1/4`, `1/8`, `1/16`, `1/32`).
const GLARE_LEVELS: usize = 5;

/// Normalized per-level bloom weights (sum = 1.0), combining a crisp core
/// (`1/2`, `1/4`) with a wide YEBIS-style halo (`1/8`, `1/16`, `1/32`).
const GLARE_LEVEL_WEIGHTS: [f32; GLARE_LEVELS] = [0.15, 0.20, 0.25, 0.22, 0.18];

/// Rec. 709 luminance weights.
const LUMINANCE: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

/// Colour temperature that leaves colours alone.
const NEUTRAL_KELVIN: f32 = 6500.0;

/// The matrix the game applies to the tone mapped image, for column vectors
/// with 1 in the fourth component (`sub_1800706d0` in `render_pass_x64.dll`).
pub fn color_correction(c: &SpmColorCorrection) -> Mat4 {
    let scale = |s: Vec3| Mat4::from_scale(s);
    let contrast = Vec3::from(c.contrast);
    let tint = Vec4::from(c.tint);
    // In the order the game multiplies them: each applies to the result of the
    // ones before it.
    [
        saturation(c.saturation),
        scale(c.scale.into()),
        Mat4::from_translation((Vec3::ONE - contrast) * 0.5) * scale(contrast),
        Mat4::from_translation(c.offset.into()),
        scale(white_balance(c.temperature, c.intensity)),
        // Blends every pixel towards the tint by its alpha.
        Mat4::from_translation(tint.truncate() * tint.w) * scale(Vec3::splat(1.0 - tint.w)),
    ]
    .into_iter()
    .fold(Mat4::IDENTITY, |all, step| step * all)
}

/// Blends each colour with its luminance: 0 is grey, 1 leaves it alone.
fn saturation(s: f32) -> Mat4 {
    let grey = LUMINANCE * (1.0 - s);
    Mat4::from_cols(
        (Vec3::splat(grey.x) + Vec3::X * s).extend(0.0),
        (Vec3::splat(grey.y) + Vec3::Y * s).extend(0.0),
        (Vec3::splat(grey.z) + Vec3::Z * s).extend(0.0),
        Vec4::W,
    )
}

/// RGB factors that turn 6500 K white into `kelvin` white with the luminance
/// `intensity`. Like the game, an intensity of 0 means "leave it alone".
fn white_balance(kelvin: f32, intensity: f32) -> Vec3 {
    if kelvin == NEUTRAL_KELVIN {
        let level = if intensity == 0.0 {
            1.0
        } else {
            intensity.abs()
        };
        return Vec3::splat(level);
    }
    let factors = (daylight_rgb(kelvin) / daylight_rgb(NEUTRAL_KELVIN))
        .as_vec3()
        .max(Vec3::ZERO);
    if intensity > 0.0 {
        factors * intensity / factors.dot(LUMINANCE)
    } else {
        factors
    }
}

/// Linear sRGB colour of CIE daylight at a colour temperature, luminance 1.
fn daylight_rgb(kelvin: f32) -> DVec3 {
    let t = f64::from(kelvin.clamp(2000.0, 25000.0));
    // CIE daylight locus, plus the game's own extension below 4000 K.
    let x = if t < 4000.0 {
        1.208 - 0.012 * t.ln().powi(2)
    } else if t <= 7000.0 {
        -4.607e9 / t.powi(3) + 2.9678e6 / t.powi(2) + 99.11 / t + 0.244063
    } else {
        -2.0064e9 / t.powi(3) + 1.9018e6 / t.powi(2) + 247.48 / t + 0.23704
    };
    let y = -3.0 * x * x + 2.87 * x - 0.275;
    let (xx, zz) = (x / y, (1.0 - x - y) / y);
    DVec3::new(
        3.2404542 * xx - 1.5371385 - 0.4985314 * zz,
        -0.969266 * xx + 1.8760108 + 0.041556 * zz,
        0.0556434 * xx - 0.2040259 + 1.0572252 * zz,
    )
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GlarePassUniform {
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct PostUniform {
    color_correction: [[f32; 4]; 4],
    glare: [f32; 4],
    output: [u32; 4],
}

struct GlareLevel {
    ping: wgpu::TextureView,
    pong: wgpu::TextureView,
    downsample_bg: wgpu::BindGroup,
    blur_h_bg: wgpu::BindGroup,
    blur_v_bg: wgpu::BindGroup,
    upsample_bg: Option<wgpu::BindGroup>,
    _uniforms: Vec<wgpu::Buffer>,
}

struct Targets {
    scene_view: wgpu::TextureView,
    glare_view: wgpu::TextureView,
    levels: Vec<GlareLevel>,
    post_bg: wgpu::BindGroup,
}

/// Owns `Main Scene` and `Mrt Scene`, runs the glare bloom pyramid, and draws
/// the tone-mapped, colour-corrected frame to the output target.
pub struct PostPass {
    post_pipeline: wgpu::RenderPipeline,
    post_layout: wgpu::BindGroupLayout,
    glare_layout: wgpu::BindGroupLayout,
    downsample_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    upsample_pipeline: wgpu::RenderPipeline,
    linear_sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    color_correction: Mat4,
    glare_intensity: f32,
    glare_enabled: bool,
    output_is_srgb: bool,
    targets: Targets,
}

impl PostPass {
    pub fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let linear_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("post-glare-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });

        let glare_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glare-pass-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let glare_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/glare.wgsl"));
        let glare_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("glare-pipeline-layout"),
                bind_group_layouts: &[Some(&glare_layout)],
                immediate_size: 0,
            });
        let make_glare_pipeline = |label, entry, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&glare_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &glare_shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &glare_shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: GLARE_PYRAMID_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let downsample_pipeline = make_glare_pipeline("glare-downsample", "fs_downsample", None);
        let blur_pipeline = make_glare_pipeline("glare-blur", "fs_blur", None);
        let upsample_pipeline = make_glare_pipeline(
            "glare-upsample",
            "fs_upsample",
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::OVER,
            }),
        );

        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-bind-group-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let post_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/post.wgsl"));
        let post_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post-pipeline-layout"),
            bind_group_layouts: &[Some(&post_layout)],
            immediate_size: 0,
        });
        let post_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("post-pipeline"),
            layout: Some(&post_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &post_shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &post_shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(output_format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post-uniform-buffer"),
            size: std::mem::size_of::<PostUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let targets = build_targets(
            device,
            &post_layout,
            &glare_layout,
            &linear_sampler,
            &uniform,
            width,
            height,
        );
        Self {
            post_pipeline,
            post_layout,
            glare_layout,
            downsample_pipeline,
            blur_pipeline,
            upsample_pipeline,
            linear_sampler,
            uniform,
            color_correction: Mat4::IDENTITY,
            glare_intensity: SpmGlare::default().postfx_intensity,
            glare_enabled: true,
            output_is_srgb: output_format.has_srgb_suffix(),
            targets,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.targets = build_targets(
            device,
            &self.post_layout,
            &self.glare_layout,
            &self.linear_sampler,
            &self.uniform,
            width,
            height,
        );
    }

    /// The image to draw the scene into (`Main Scene`), in [`SCENE_FORMAT`].
    pub fn scene_view(&self) -> &wgpu::TextureView {
        &self.targets.scene_view
    }

    /// The MRT glare attachment (`Mrt Scene`), in [`SCENE_FORMAT`].
    pub fn glare_view(&self) -> &wgpu::TextureView {
        &self.targets.glare_view
    }

    /// Sets the colour matrix. Call it before the first [`Self::draw`].
    pub fn set_color_correction(&mut self, queue: &wgpu::Queue, matrix: Mat4) {
        self.color_correction = matrix;
        self.upload_uniform(queue);
    }

    /// Updates the YEBIS glare settings from the stage's `.spm`.
    pub fn set_glare(&mut self, queue: &wgpu::Queue, glare: &SpmGlare, enabled: bool) {
        self.glare_intensity = glare.postfx_intensity.max(0.0);
        self.glare_enabled = enabled && self.glare_intensity > 0.0;
        self.upload_uniform(queue);
    }

    fn upload_uniform(&self, queue: &wgpu::Queue) {
        let data = PostUniform {
            color_correction: self.color_correction.to_cols_array_2d(),
            glare: [
                self.glare_intensity,
                1.0 / (REINHARD_WHITE * REINHARD_WHITE),
                if self.glare_enabled { 1.0 } else { 0.0 },
                0.0,
            ],
            output: [u32::from(self.output_is_srgb), 0, 0, 0],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&data));
    }

    /// Runs the glare bloom pyramid (when enabled) and draws the composited,
    /// tone-mapped, colour-corrected frame over the whole of `output`.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
        if self.glare_enabled {
            let run_pass = |encoder: &mut wgpu::CommandEncoder,
                            label: &str,
                            target: &wgpu::TextureView,
                            load: wgpu::LoadOp<wgpu::Color>,
                            pipeline: &wgpu::RenderPipeline,
                            bg: &wgpu::BindGroup| {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some(label),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, bg, &[]);
                pass.draw(0..3, 0..1);
            };

            // 1. Progressive 4-tap downsample chain from `Mrt Scene` down to 1/32.
            for level in &self.targets.levels {
                run_pass(
                    encoder,
                    "glare-downsample",
                    &level.ping,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    &self.downsample_pipeline,
                    &level.downsample_bg,
                );
            }
            // 2. Separable 9-tap Gaussian blur on each mip level (vertical pass
            //    scales by its normalized energy weight).
            for level in &self.targets.levels {
                run_pass(
                    encoder,
                    "glare-blur-h",
                    &level.pong,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    &self.blur_pipeline,
                    &level.blur_h_bg,
                );
                run_pass(
                    encoder,
                    "glare-blur-v",
                    &level.ping,
                    wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    &self.blur_pipeline,
                    &level.blur_v_bg,
                );
            }
            // 3. Progressive tent upsample from coarsest to finest (additive).
            for i in (0..self.targets.levels.len() - 1).rev() {
                if let Some(bg) = &self.targets.levels[i].upsample_bg {
                    run_pass(
                        encoder,
                        "glare-upsample",
                        &self.targets.levels[i].ping,
                        wgpu::LoadOp::Load,
                        &self.upsample_pipeline,
                        bg,
                    );
                }
            }
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("post-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.post_pipeline);
        pass.set_bind_group(0, &self.targets.post_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn create_rt(
    device: &wgpu::Device,
    label: &str,
    format: wgpu::TextureFormat,
    width: u32,
    height: u32,
) -> wgpu::TextureView {
    device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default())
}

fn glare_bg(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    src: &wgpu::TextureView,
    params: [f32; 4],
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let data = GlarePassUniform { params };
    let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("glare-pass-uniform"),
        contents: bytemuck::bytes_of(&data),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("glare-pass-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: buf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(src),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (buf, bg)
}

fn build_targets(
    device: &wgpu::Device,
    post_layout: &wgpu::BindGroupLayout,
    glare_layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    uniform: &wgpu::Buffer,
    width: u32,
    height: u32,
) -> Targets {
    let w0 = width.max(1);
    let h0 = height.max(1);
    let scene_view = create_rt(device, "scene-texture", SCENE_FORMAT, w0, h0);
    let glare_view = create_rt(device, "mrt-glare-texture", SCENE_FORMAT, w0, h0);

    let mut sizes = Vec::with_capacity(GLARE_LEVELS);
    let mut pings = Vec::with_capacity(GLARE_LEVELS);
    let mut pongs = Vec::with_capacity(GLARE_LEVELS);
    let (mut w, mut h) = (w0, h0);
    for i in 0..GLARE_LEVELS {
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        sizes.push((w, h));
        pings.push(create_rt(
            device,
            &format!("glare-mip-{i}-a"),
            GLARE_PYRAMID_FORMAT,
            w,
            h,
        ));
        pongs.push(create_rt(
            device,
            &format!("glare-mip-{i}-b"),
            GLARE_PYRAMID_FORMAT,
            w,
            h,
        ));
    }

    let mut levels = Vec::with_capacity(GLARE_LEVELS);
    for i in 0..GLARE_LEVELS {
        let (src_w, src_h) = if i == 0 { (w0, h0) } else { sizes[i - 1] };
        let src_view = if i == 0 { &glare_view } else { &pings[i - 1] };
        let (ds_buf, downsample_bg) = glare_bg(
            device,
            glare_layout,
            sampler,
            src_view,
            [0.5 / src_w as f32, 0.5 / src_h as f32, 1.0, 0.0],
        );
        let (lw, lh) = sizes[i];
        let (bh_buf, blur_h_bg) = glare_bg(
            device,
            glare_layout,
            sampler,
            &pings[i],
            [1.0 / lw as f32, 0.0, 1.0, 0.0],
        );
        let (bv_buf, blur_v_bg) = glare_bg(
            device,
            glare_layout,
            sampler,
            &pongs[i],
            [0.0, 1.0 / lh as f32, GLARE_LEVEL_WEIGHTS[i], 0.0],
        );
        let mut uniforms = vec![ds_buf, bh_buf, bv_buf];
        let upsample_bg = if i + 1 < GLARE_LEVELS {
            let (cw, ch) = sizes[i + 1];
            let (up_buf, up_bg) = glare_bg(
                device,
                glare_layout,
                sampler,
                &pings[i + 1],
                [0.5 / cw as f32, 0.5 / ch as f32, 1.0, 0.0],
            );
            uniforms.push(up_buf);
            Some(up_bg)
        } else {
            None
        };
        levels.push(GlareLevel {
            ping: pings[i].clone(),
            pong: pongs[i].clone(),
            downsample_bg,
            blur_h_bg,
            blur_v_bg,
            upsample_bg,
            _uniforms: uniforms,
        });
    }

    let post_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("post-bind-group"),
        layout: post_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&scene_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&levels[0].ping),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });

    Targets {
        scene_view,
        glare_view,
        levels,
        post_bg,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(c: &SpmColorCorrection, rgb: [f32; 3]) -> Vec3 {
        color_correction(c).transform_point3(rgb.into())
    }

    fn assert_close(a: Vec3, b: Vec3) {
        assert!((a - b).abs().max_element() < 1e-3, "{a} is not {b}");
    }

    #[test]
    fn default_correction_changes_nothing() {
        let m = color_correction(&SpmColorCorrection::default());
        assert!(m.abs_diff_eq(Mat4::IDENTITY, 1e-6), "{m}");
    }

    #[test]
    fn steps_apply_in_the_games_order() {
        let c = SpmColorCorrection {
            scale: [0.5, 1.0, 1.0],
            contrast: [0.8, 1.0, 1.0],
            offset: [0.1, 0.0, 0.0],
            intensity: 2.0,
            ..Default::default()
        };
        // ((0.5 * 0.5) * 0.8 + 0.1 + 0.1) * 2
        assert_close(apply(&c, [0.5, 0.2, 0.3]), Vec3::new(0.8, 0.4, 0.6));
    }

    #[test]
    fn saturation_keeps_luminance() {
        let c = SpmColorCorrection {
            saturation: 0.0,
            ..Default::default()
        };
        assert_close(apply(&c, [1.0, 0.0, 0.0]), Vec3::splat(LUMINANCE.x));
        assert_close(apply(&c, [0.4; 3]), Vec3::splat(0.4));
    }

    #[test]
    fn tint_blends_by_its_alpha() {
        let c = SpmColorCorrection {
            tint: [1.0, 0.0, 0.0, 0.25],
            ..Default::default()
        };
        assert_close(apply(&c, [0.4; 3]), Vec3::new(0.55, 0.3, 0.3));
    }

    #[test]
    fn temperature_is_warm_below_neutral_and_cool_above() {
        let (warm, cool) = (white_balance(5000.0, 1.0), white_balance(9000.0, 1.0));
        assert!(warm.x > 1.0 && warm.z < 1.0, "{warm}");
        assert!(cool.x < 1.0 && cool.z > 1.0, "{cool}");
        for white in [warm, cool, white_balance(3000.0, 1.0)] {
            assert!((white.dot(LUMINANCE) - 1.0).abs() < 1e-5);
        }
        // Continuous where the formula changes.
        for t in [4000.0, 7000.0] {
            let step = daylight_rgb(t - 1.0) - daylight_rgb(t + 1.0);
            assert!(step.abs().max_element() < 0.02, "{t}: {step}");
        }
    }

    #[test]
    fn zero_intensity_leaves_brightness_alone() {
        assert_eq!(white_balance(6500.0, 0.0), Vec3::ONE);
        assert!(white_balance(5000.0, 0.0).min_element() > 0.0);
    }

    #[test]
    fn extended_reinhard_roundtrips_and_weights_sum_to_one() {
        let inv_w2 = 1.0 / (REINHARD_WHITE * REINHARD_WHITE);
        let inv = |y: f32| {
            let one_minus = 1.0 - y;
            (2.0 * y) / (one_minus + (one_minus * one_minus + 4.0 * y * inv_w2).sqrt())
        };
        let fwd = |x: f32| (x * (1.0 + x * inv_w2)) / (1.0 + x);
        for &y in &[0.0f32, 0.01, 0.25, 0.5, 0.75, 0.99, 1.0] {
            let rt = fwd(inv(y));
            assert!((rt - y).abs() < 1e-5, "y={y} roundtripped to {rt}");
        }
        assert!((inv(1.0) - REINHARD_WHITE).abs() < 1e-4);
        let sum: f32 = GLARE_LEVEL_WEIGHTS.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6, "weights sum = {sum}");
    }
}

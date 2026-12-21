//! The post-processing pass: a stage's colour correction.
//!
//! The game hands the finished scene to YEBIS (`PostFxInterface::applyYebisPfxState`
//! in `render_pass_x64.dll`), whose last shader tone maps it and applies a
//! colour matrix. The pieces, as the game sets them up:
//!
//! - **Tone curve**: extended Reinhard, exposure 1, white point 32, in its
//!   "premapped" form. The scene image counts as already tone mapped, so the
//!   curve is undone before glare and depth of field and redone after them.
//!   With exposure fixed at 1 the two cancel, so there is nothing to draw here.
//! - **Gamma**: 1.0, that is none. The scene image is gamma-space colour from
//!   the shaders to the screen, and blending happens in gamma space too.
//! - **Colour matrix**: built by [`color_correction`] from the stage's `.spm`.
//!   This is what gives each stage its look.
//!
//! Glare, depth of field and dithering are not covered.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Vec3, Vec4};
use toki_formats::spm::SpmColorCorrection;

/// Format of the image the scene is drawn into. It holds gamma-space colour,
/// so it must not be an sRGB format.
pub const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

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
pub(crate) struct PostUniform {
    color_correction: [[f32; 4]; 4],
    output: [u32; 4],
}

/// Owns the scene image, and draws it to the screen with the stage's colour
/// correction.
pub struct PostPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    uniform: wgpu::Buffer,
    output_is_srgb: bool,
    scene_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

impl PostPass {
    pub fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
            ],
        });
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/post.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("post-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("post-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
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
        let (scene_view, bind_group) = scene_target(device, &layout, &uniform, width, height);
        Self {
            pipeline,
            layout,
            uniform,
            output_is_srgb: output_format.has_srgb_suffix(),
            scene_view,
            bind_group,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        (self.scene_view, self.bind_group) =
            scene_target(device, &self.layout, &self.uniform, width, height);
    }

    /// The image to draw the scene into, in [`SCENE_FORMAT`].
    pub fn scene_view(&self) -> &wgpu::TextureView {
        &self.scene_view
    }

    /// Sets the colour matrix. Call it before the first [`Self::draw`].
    pub fn set_color_correction(&self, queue: &wgpu::Queue, matrix: Mat4) {
        let data = PostUniform {
            color_correction: matrix.to_cols_array_2d(),
            output: [u32::from(self.output_is_srgb), 0, 0, 0],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&data));
    }

    /// Draws the scene image over the whole of `output`.
    pub fn draw(&self, encoder: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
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
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn scene_target(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &wgpu::Buffer,
    width: u32,
    height: u32,
) -> (wgpu::TextureView, wgpu::BindGroup) {
    let view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("scene-texture"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("post-bind-group"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&view),
            },
        ],
    });
    (view, bind_group)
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
}

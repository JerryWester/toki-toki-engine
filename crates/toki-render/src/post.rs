//! The post-processing passes: edge smoothing, bloom ("glare") and stage colour
//! correction.
//!
//! The game hands its scene picture and a second picture of glow factors, which
//! the materials write, to the middleware YEBIS
//! (`PostFxInterface::applyYebisPfxState`). The decomp leaves YEBIS out, so the
//! behaviour below was read from `render_pass_x64.dll`, with the settings the
//! game uses; addresses are given where a step comes from.
//!
//! The numbers are those of the glare level LOW, the default; [`GlareLevel`] has
//! the others.
//!
//! 1. **Bright pass**, into a picture 480 pixels wide whatever the screen: the
//!    tone curve of the scene is undone, light under the `.spm` threshold is
//!    dropped (0x180100b60), and the rest is multiplied by the glow factors
//!    (`SetGlareModulatorSource`, 0x1800ade10). So nothing blooms unless its
//!    material asks for it.
//! 2. **Blur**: five levels, each a Gaussian of the one before; the last three
//!    halve the size every time (0x1800ff600). Red spreads furthest and blue
//!    least (0x180089f60).
//! 3. **Sum** of the five levels, all with the same weight, times
//!    0.035 and the `.spm` intensity (0x180101cb0).
//! 4. **Added** to the scene, uncapped, then the **colour matrix** built by
//!    [`color_correction`] from the stage's `.spm`.
//!
//! - **Tone curve**: the game asks for none (type -1), which for its start-up
//!   flags means "a picture with a logarithmic curve, left as it is" (type
//!   0x50008, 0x18009c170). So the bright pass undoes that curve, with white 32
//!   ([`log_steepness`], 0x1800f9900), and the last pass only adds the bloom
//!   (shader `ps_TonemapHDR_Exposure_Matrix_Gamma_LINEAR`).
//! - **While a move changes the exposure** ([`PostPass::set_exposure`]) the
//!   curve is extended Reinhard (type 0x30003), undone and redone around the
//!   effects. The light is multiplied before the bright pass (0x180100cc1) and
//!   before the curve is redone (0x1800d9900), the white point changes for all
//!   steps, and the bloom is screened over the picture.
//! - **Gamma**: 1.0, that is none. The scene image is gamma-space colour from
//!   the shaders to the screen, and blending happens in gamma space too.
//!
//! While a move blurs the picture ([`crate::radial_blur`]), that comes before all of this. The glow
//! factors stay sharp, which is a guess.
//!
//! Before step 4 the scene goes through **FXAA**, unless the player turned it
//! off or chose [`crate::smaa`] in its place: the game's option of that name turns on YEBIS's own (`SetAntialiasEnable`, 0x1800aa530,
//! shader `ps_Fxaa2`). That it runs before the bloom is added, and that the
//! bright pass reads the scene from before it, are guesses.
//!
//! Not covered: a slight extra blur while YEBIS enlarges the bloom
//! (0x180105b10), the remap factor (1 in every stage), depth of field,
//! light shafts and dithering.

use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat3, Mat4, Vec3, Vec4};
use toki_formats::spm::{SpmColorCorrection, SpmGlare};
use wgpu::util::DeviceExt;

use crate::screen_effect::Exposure;
use crate::smaa::Smaa;

/// Format of the scene picture and the picture of glow factors. Both hold
/// gamma-space colour, so they must not be sRGB formats.
pub const SCENE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Format of the bloom pictures, whose values go far above 1.
const BLOOM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// How bright a white pixel is before the tone curve
/// (`PostFxInterface::applyYebisPfxState`).
const WHITE: f32 = 32.0;

/// What YEBIS keeps the white point within.
const WHITE_RANGE: [f32; 2] = [1.01, 4096.0];

const NORMAL_EXPOSURE: Exposure = Exposure {
    scale: 1.0,
    white: WHITE,
};

/// The game's "Glare Level", which picks one of YEBIS's glare qualities (0, 3
/// and 6, table at 0x1816649c0). Every blur level adds the same share of light
/// (0x1801066f0), so more of them also glow brighter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlareLevel {
    /// What the game calls OFF. Its lowest quality still has a small glow.
    Off,
    /// The default of the game.
    #[default]
    Low,
    High,
}

impl GlareLevel {
    pub const ALL: [Self; 3] = [Self::Off, Self::Low, Self::High];

    /// Width of the bloom's source on any screen that is at least as wide, and
    /// how many blur levels there are.
    fn quality(self) -> (u32, usize) {
        match self {
            Self::Off => (240, 2),
            Self::Low => (480, 5),
            Self::High => (1440, 8),
        }
    }
}

/// What smooths jagged edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AntiAliasing {
    Off,
    /// What the game has, and its default.
    #[default]
    Fxaa,
    /// Ours: sharper, and smoother along slanted lines ([`crate::smaa`]).
    Smaa,
}

impl AntiAliasing {
    pub const ALL: [Self; 3] = [Self::Off, Self::Fxaa, Self::Smaa];
}

/// What YEBIS multiplies the sum of the blur levels with, besides the intensity.
const BLOOM_SCALE: f32 = 0.035;

/// Standard deviation of a blur level's Gaussian for red, in that level's pixels.
/// The halved levels are narrower by `sqrt(0.75)`, because halving blurs too
/// (0x180101600).
fn bloom_sigma(level: usize) -> f32 {
    match level {
        0 => 1.1,
        1 => 2.2,
        _ => 1.905_256,
    }
}

/// How far red, green and blue spread: their wavelengths over red's.
const SPREAD: [f32; 3] = [1.0, 540.0 / 615.0, 465.0 / 615.0];

/// A Gaussian ends where it falls below this share of its peak.
const GAUSSIAN_CUT: f32 = 0.01;

/// Most weights a blur can have on one side, the middle included.
const MAX_WEIGHTS: usize = 8;

/// Rec. 709 luminance weights.
const LUMINANCE: Vec3 = Vec3::new(0.2126, 0.7152, 0.0722);

/// Colour temperature that leaves colours alone.
const NEUTRAL_KELVIN: f32 = 6500.0;

/// The matrix the game applies to the tone mapped image, for column vectors
/// with 1 in the fourth component (`sub_1800706d0` in `render_pass_x64.dll`).
pub fn color_correction(c: &SpmColorCorrection) -> Mat4 {
    fade(c) * grading(c)
}

/// [`color_correction`] with the filter of a screen effect behind that of the stage. Both fades
/// come last (`applyColorFilter` in `PostFxInterface.cpp`).
pub fn color_correction_with(stage: &SpmColorCorrection, effect: &SpmColorCorrection) -> Mat4 {
    fade(effect) * fade(stage) * grading(effect) * grading(stage)
}

/// Blends every pixel towards the tint by its alpha.
fn fade(c: &SpmColorCorrection) -> Mat4 {
    let tint = Vec4::from(c.tint);
    Mat4::from_translation(tint.truncate() * tint.w) * Mat4::from_scale(Vec3::splat(1.0 - tint.w))
}

fn grading(c: &SpmColorCorrection) -> Mat4 {
    let scale = |s: Vec3| Mat4::from_scale(s);
    let contrast = Vec3::from(c.contrast);
    // In the order the game multiplies them: each applies to the result of the
    // ones before it.
    [
        saturation(c.saturation),
        scale(c.scale.into()),
        Mat4::from_translation((Vec3::ONE - contrast) * 0.5) * scale(contrast),
        Mat4::from_translation(c.offset.into()),
        scale(white_balance(c.temperature, c.intensity)),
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

/// Undoes the tone curve for one channel.
fn inv_reinhard(y: f32, white: f32) -> f32 {
    let rest = 1.0 - y;
    2.0 * y / (rest + (rest * rest + 4.0 * y / (white * white)).sqrt())
}

/// Steepness `k` of YEBIS's logarithmic tone curve
/// `y = ln(1 + x * (e^k - 1) / white) / k`, which starts with a slope of 1
/// (0x1800f9610).
fn log_steepness(white: f32) -> f32 {
    (0..20).fold(1.0, |k: f32, _| (k * white).ln_1p())
}

/// Undoes the logarithmic tone curve for one channel (0x1800f9900).
fn inv_log(y: f32, white: f32) -> f32 {
    let k = log_steepness(white);
    white * (y * k).exp_m1() / k.exp_m1()
}

/// Sizes of the blur levels for a screen size.
fn bloom_sizes(glare: GlareLevel, width: u32, height: u32) -> Vec<(u32, u32)> {
    let (most, levels) = glare.quality();
    let (width, height) = (width.max(1), height.max(1));
    let w = width.min(most) as f32;
    let h = (w * height as f32 / width as f32).round().max(16.0);
    let size = |level: usize| {
        let shrink = (1u32 << level.saturating_sub(1)) as f32;
        let part = |size: f32| (size / shrink).round().max(3.0) as u32;
        (part(w), part(h))
    };
    (0..levels).map(size).collect()
}

/// One direction of a blur, `step` texels at a time.
fn gaussian(sigma: f32, step: [f32; 2]) -> GlarePassUniform {
    let mut weights = [[0.0; 4]; MAX_WEIGHTS];
    let mut count = 1;
    for (channel, spread) in SPREAD.into_iter().enumerate() {
        let sigma = sigma * spread;
        let at = |i: usize| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp();
        let used = (0..MAX_WEIGHTS)
            .take_while(|&i| at(i) >= GAUSSIAN_CUT)
            .count();
        let total = 1.0 + 2.0 * (1..used).map(at).sum::<f32>();
        for (i, weight) in weights.iter_mut().enumerate().take(used) {
            weight[channel] = at(i) / total;
        }
        count = count.max(used);
    }
    GlarePassUniform {
        params: [step[0], step[1], count as f32, 0.0],
        weights,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct GlarePassUniform {
    params: [f32; 4],
    weights: [[f32; 4]; MAX_WEIGHTS],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub(crate) struct PostUniform {
    color_correction: [[f32; 4]; 4],
    glare: [f32; 4],
    output: [u32; 4],
    /// Columns.
    blur: [[f32; 4]; 3],
    exposure: [f32; 4],
}

struct BloomLevel {
    /// The finished level, and the picture between the two blur directions.
    blurred: wgpu::TextureView,
    half_done: wgpu::TextureView,
    /// Halves the level before into `blurred`; the first two levels don't.
    shrink: Option<wgpu::BindGroup>,
    blur_h: wgpu::BindGroup,
    blur_v: wgpu::BindGroup,
    /// Adds the finished level to the sum.
    add: wgpu::BindGroup,
}

struct Targets {
    scene_view: wgpu::TextureView,
    glare_view: wgpu::TextureView,
    /// The scene while a move blurs it.
    blurred_view: wgpu::TextureView,
    /// The scene with smooth edges.
    smooth_view: wgpu::TextureView,
    bright_view: wgpu::TextureView,
    sum_view: wgpu::TextureView,
    /// The scene and its glow factors.
    scene_bg: wgpu::BindGroup,
    /// The same with the blurred scene.
    blurred_bg: wgpu::BindGroup,
    levels: Vec<BloomLevel>,
    /// The bloom with the scene with smooth edges.
    smooth_post_bg: wgpu::BindGroup,
    /// The same with the scene, and with the blurred one.
    scene_post_bg: wgpu::BindGroup,
    blurred_post_bg: wgpu::BindGroup,
}

/// What the bind groups are made of; outlives a change of size.
struct Layouts {
    post: wgpu::BindGroupLayout,
    glare: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
}

/// Owns the scene picture and the picture of glow factors, and turns them into
/// the finished frame.
pub struct PostPass {
    post_pipeline: wgpu::RenderPipeline,
    radial_blur_pipeline: wgpu::RenderPipeline,
    fxaa_pipeline: wgpu::RenderPipeline,
    bright_pipeline: wgpu::RenderPipeline,
    copy_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    add_pipeline: wgpu::RenderPipeline,
    layouts: Layouts,
    color_correction: Mat4,
    blur: Option<Mat3>,
    exposure: Exposure,
    glare_intensity: f32,
    glare_threshold: f32,
    glare_enabled: bool,
    output_is_srgb: bool,
    anti_aliasing: AntiAliasing,
    /// Made when it is first chosen.
    smaa: Option<Smaa>,
    glare_level: GlareLevel,
    size: (u32, u32),
    targets: Targets,
}

impl PostPass {
    pub fn new(
        device: &wgpu::Device,
        output_format: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("post-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let uniform_type = wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let texture_type = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let sampler_type = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post-bind-group-layout"),
            entries: &[
                entry(0, uniform_type),
                entry(1, texture_type),
                entry(2, texture_type),
                entry(3, sampler_type),
            ],
        });
        let glare_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glare-bind-group-layout"),
            entries: &[
                entry(0, uniform_type),
                entry(1, texture_type),
                entry(2, sampler_type),
            ],
        });
        let post_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/post.wgsl"));
        let glare_shader = device.create_shader_module(wgpu::include_wgsl!("shaders/glare.wgsl"));
        let pipeline = |label, layout, module, fragment_entry, format, blend| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some(fragment_entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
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
        let bloom_pipeline = |label, fragment_entry, blend| {
            pipeline(
                label,
                &glare_layout,
                &glare_shader,
                fragment_entry,
                BLOOM_FORMAT,
                blend,
            )
        };
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let add = wgpu::BlendState {
            color: add,
            alpha: add,
        };
        let post_pipeline = pipeline(
            "post-pipeline",
            &post_layout,
            &post_shader,
            "fs_main",
            output_format,
            None,
        );
        let radial_blur_pipeline = pipeline(
            "post-radial-blur",
            &post_layout,
            &post_shader,
            "fs_radial_blur",
            SCENE_FORMAT,
            None,
        );
        let fxaa_pipeline = pipeline(
            "post-fxaa",
            &post_layout,
            &post_shader,
            "fs_fxaa",
            SCENE_FORMAT,
            None,
        );
        let bright_pipeline = pipeline(
            "glare-bright",
            &post_layout,
            &post_shader,
            "fs_bright",
            BLOOM_FORMAT,
            None,
        );
        let copy_pipeline = bloom_pipeline("glare-shrink", "fs_copy", None);
        let blur_pipeline = bloom_pipeline("glare-blur", "fs_blur", None);
        let add_pipeline = bloom_pipeline("glare-add", "fs_copy", Some(add));
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post-uniform-buffer"),
            size: std::mem::size_of::<PostUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layouts = Layouts {
            post: post_layout,
            glare: glare_layout,
            sampler,
            uniform,
        };
        let glare_level = GlareLevel::default();
        let targets = build_targets(device, &layouts, glare_level, width, height);
        let glare = SpmGlare::default();
        Self {
            post_pipeline,
            radial_blur_pipeline,
            fxaa_pipeline,
            bright_pipeline,
            copy_pipeline,
            blur_pipeline,
            add_pipeline,
            layouts,
            color_correction: Mat4::IDENTITY,
            blur: None,
            exposure: NORMAL_EXPOSURE,
            glare_intensity: glare.intensity,
            glare_threshold: glare.threshold,
            glare_enabled: true,
            output_is_srgb: output_format.has_srgb_suffix(),
            anti_aliasing: AntiAliasing::default(),
            smaa: None,
            glare_level,
            size: (width, height),
            targets,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.size = (width, height);
        self.targets = build_targets(device, &self.layouts, self.glare_level, width, height);
        if let Some(smaa) = &mut self.smaa {
            smaa.resize(device, self.size);
        }
    }

    /// How the edges are smoothed, and how good the bloom is.
    pub fn set_quality(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        anti_aliasing: AntiAliasing,
        glare: GlareLevel,
    ) {
        self.anti_aliasing = anti_aliasing;
        if anti_aliasing == AntiAliasing::Smaa && self.smaa.is_none() {
            self.smaa = Some(Smaa::new(device, queue, self.size));
        }
        if self.glare_level != glare {
            self.glare_level = glare;
            self.resize(device, self.size.0, self.size.1);
        }
    }

    /// The image to draw the scene into, in [`SCENE_FORMAT`].
    pub fn scene_view(&self) -> &wgpu::TextureView {
        &self.targets.scene_view
    }

    /// The picture of glow factors that is drawn along with the scene, in
    /// [`SCENE_FORMAT`].
    pub fn glare_view(&self) -> &wgpu::TextureView {
        &self.targets.glare_view
    }

    /// Sets the colour matrix. Call it before the first [`Self::draw`].
    pub fn set_color_correction(&mut self, queue: &wgpu::Queue, matrix: Mat4) {
        self.color_correction = matrix;
        self.upload_uniform(queue);
    }

    /// Blurs each place of the picture towards where the matrix puts it, see
    /// [`crate::radial_blur::blur_matrix`]. It stays until it is set again.
    pub fn set_blur(&mut self, queue: &wgpu::Queue, matrix: Option<Mat3>) {
        if self.blur != matrix {
            self.blur = matrix;
            self.upload_uniform(queue);
        }
    }

    /// Makes the picture brighter or darker. It stays until it is set again.
    pub fn set_exposure(&mut self, queue: &wgpu::Queue, exposure: Option<Exposure>) {
        let exposure = exposure.unwrap_or(NORMAL_EXPOSURE);
        if self.exposure != exposure {
            self.exposure = exposure;
            self.upload_uniform(queue);
        }
    }

    /// Sets the stage's bloom, or turns bloom off.
    pub fn set_glare(&mut self, queue: &wgpu::Queue, glare: &SpmGlare, enabled: bool) {
        self.glare_intensity = glare.intensity;
        self.glare_threshold = glare.threshold;
        self.glare_enabled = enabled && glare.intensity > 0.0;
        self.upload_uniform(queue);
    }

    fn upload_uniform(&self, queue: &wgpu::Queue) {
        let [darkest, brightest] = WHITE_RANGE;
        let white = self.exposure.white.clamp(darkest, brightest);
        let threshold = self.glare_threshold.clamp(0.0, 1.0);
        // The game switches to the other curve together with a flash.
        let (steepness, threshold) = if self.exposure == NORMAL_EXPOSURE {
            (log_steepness(white), inv_log(threshold, white))
        } else {
            (0.0, inv_reinhard(threshold, white))
        };
        let data = PostUniform {
            color_correction: self.color_correction.to_cols_array_2d(),
            glare: [
                BLOOM_SCALE * self.glare_intensity,
                // The game's threshold is a colour on the screen; the bright
                // pass compares light from before the tone curve (0x1800c6550).
                threshold,
                1.0 / (white * white),
                f32::from(u8::from(self.glare_enabled)),
            ],
            output: [u32::from(self.output_is_srgb), 0, 0, 0],
            blur: (self.blur.unwrap_or_default().to_cols_array_2d())
                .map(|[x, y, z]| [x, y, z, 0.0]),
            exposure: [self.exposure.scale.max(0.0), steepness, 0.0, 0.0],
        };
        queue.write_buffer(&self.layouts.uniform, 0, bytemuck::bytes_of(&data));
    }

    /// Blurs the scene if a move does so, makes the bloom, if there is any, smooths the edges
    /// and draws the finished frame over the whole of `output`.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
    ) {
        let t = &self.targets;
        let (scene, scene_bg, sharp_bg) = if self.blur.is_some() {
            draw_screen(
                &mut begin_pass(encoder, "post-radial-blur", &t.blurred_view),
                &self.radial_blur_pipeline,
                &t.scene_bg,
            );
            (&t.blurred_view, &t.blurred_bg, &t.blurred_post_bg)
        } else {
            (&t.scene_view, &t.scene_bg, &t.scene_post_bg)
        };
        if self.glare_enabled {
            self.draw_bloom(encoder, scene_bg);
        }
        let post_bg = match (self.anti_aliasing, &self.smaa) {
            (AntiAliasing::Off, _) => sharp_bg,
            (AntiAliasing::Smaa, Some(smaa)) => {
                smaa.draw(device, encoder, scene, &t.smooth_view);
                &t.smooth_post_bg
            }
            _ => {
                draw_screen(
                    &mut begin_pass(encoder, "post-fxaa", &t.smooth_view),
                    &self.fxaa_pipeline,
                    scene_bg,
                );
                &t.smooth_post_bg
            }
        };
        let mut pass = begin_pass(encoder, "post-pass", output);
        draw_screen(&mut pass, &self.post_pipeline, post_bg);
    }

    fn draw_bloom(&self, encoder: &mut wgpu::CommandEncoder, scene_bg: &wgpu::BindGroup) {
        let t = &self.targets;
        let mut run = |label, target, pipeline, bind_group| {
            draw_screen(
                &mut begin_pass(encoder, label, target),
                pipeline,
                bind_group,
            );
        };
        run(
            "glare-bright",
            &t.bright_view,
            &self.bright_pipeline,
            scene_bg,
        );
        for level in &t.levels {
            if let Some(shrink) = &level.shrink {
                run("glare-shrink", &level.blurred, &self.copy_pipeline, shrink);
            }
            run(
                "glare-blur-h",
                &level.half_done,
                &self.blur_pipeline,
                &level.blur_h,
            );
            run(
                "glare-blur-v",
                &level.blurred,
                &self.blur_pipeline,
                &level.blur_v,
            );
        }
        let mut pass = begin_pass(encoder, "glare-add", &t.sum_view);
        for level in &t.levels {
            draw_screen(&mut pass, &self.add_pipeline, &level.add);
        }
    }
}

/// Starts drawing over a cleared `target`.
pub(crate) fn begin_pass<'e>(
    encoder: &'e mut wgpu::CommandEncoder,
    label: &str,
    target: &wgpu::TextureView,
) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: target,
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
    })
}

/// One triangle over the whole target.
pub(crate) fn draw_screen(
    pass: &mut wgpu::RenderPass,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

fn build_targets(
    device: &wgpu::Device,
    layouts: &Layouts,
    glare: GlareLevel,
    width: u32,
    height: u32,
) -> Targets {
    let picture = |label: &str, format, (width, height): (u32, u32)| {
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
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let post_bg = |label, glare: &wgpu::TextureView, scene: &wgpu::TextureView| {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &layouts.post,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: layouts.uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(scene),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(glare),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::Sampler(&layouts.sampler),
                },
            ],
        })
    };
    let glare_bg = |label, source: &wgpu::TextureView, data: GlarePassUniform| {
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(label),
            contents: bytemuck::bytes_of(&data),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &layouts.glare,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(source),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&layouts.sampler),
                },
            ],
        })
    };

    let scene_view = picture("scene-texture", SCENE_FORMAT, (width, height));
    let blurred_view = picture("scene-blurred-texture", SCENE_FORMAT, (width, height));
    let smooth_view = picture("scene-smooth-texture", SCENE_FORMAT, (width, height));
    let glare_view = picture("mrt-glare-texture", SCENE_FORMAT, (width, height));
    let sizes = bloom_sizes(glare, width, height);
    let bright_view = picture("glare-bright-texture", BLOOM_FORMAT, sizes[0]);
    let sum_view = picture("glare-sum-texture", BLOOM_FORMAT, sizes[0]);

    let mut levels: Vec<BloomLevel> = Vec::with_capacity(sizes.len());
    for (i, &size) in sizes.iter().enumerate() {
        let sigma = bloom_sigma(i);
        let source = levels.last().map_or(&bright_view, |l| &l.blurred);
        let blurred = picture("glare-level", BLOOM_FORMAT, size);
        let half_done = picture("glare-level-half-done", BLOOM_FORMAT, size);
        let shrink = (i > 0 && size != sizes[i - 1])
            .then(|| glare_bg("glare-shrink", source, GlarePassUniform::zeroed()));
        // A halved level is blurred in place; the others read the one before.
        let sharp = if shrink.is_some() { &blurred } else { source };
        let blur_h = glare_bg("glare-blur-h", sharp, gaussian(sigma, [1.0, 0.0]));
        let blur_v = glare_bg("glare-blur-v", &half_done, gaussian(sigma, [0.0, 1.0]));
        let add = glare_bg("glare-add", &blurred, GlarePassUniform::zeroed());
        levels.push(BloomLevel {
            blurred,
            half_done,
            shrink,
            blur_h,
            blur_v,
            add,
        });
    }

    Targets {
        scene_bg: post_bg("scene-bind-group", &glare_view, &scene_view),
        blurred_bg: post_bg("scene-blurred-bind-group", &glare_view, &blurred_view),
        smooth_post_bg: post_bg("post-bind-group", &sum_view, &smooth_view),
        scene_post_bg: post_bg("post-sharp-bind-group", &sum_view, &scene_view),
        blurred_post_bg: post_bg("post-blurred-bind-group", &sum_view, &blurred_view),
        scene_view,
        blurred_view,
        smooth_view,
        glare_view,
        bright_view,
        sum_view,
        levels,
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
    fn a_screen_effect_comes_after_the_stage_and_before_its_tint() {
        let stage = SpmColorCorrection {
            offset: [0.1; 3],
            tint: [1.0, 1.0, 1.0, 0.5],
            ..Default::default()
        };
        let effect = SpmColorCorrection {
            scale: [0.5; 3],
            ..Default::default()
        };
        let color = color_correction_with(&stage, &effect).transform_point3(Vec3::splat(0.3));
        // (0.3 + 0.1) * 0.5, and half way to white
        assert_close(color, Vec3::splat(0.6));
        let same = color_correction_with(&stage, &SpmColorCorrection::default());
        assert!(same.abs_diff_eq(color_correction(&stage), 1e-6));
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
    fn undoing_the_tone_curve_makes_white_32() {
        let curve = |x: f32| x * (1.0 + x / (WHITE * WHITE)) / (1.0 + x);
        for y in [0.0, 0.01, 0.25, 0.5, 0.75, 0.99, 1.0] {
            assert!((curve(inv_reinhard(y, WHITE)) - y).abs() < 1e-5, "{y}");
        }
        assert!((inv_reinhard(1.0, WHITE) - WHITE).abs() < 1e-3);
        assert!((inv_reinhard(0.3, WHITE) - 0.4284).abs() < 1e-3);
    }

    #[test]
    fn undoing_the_logarithmic_curve_keeps_dark_colours_and_makes_white_32() {
        let k = log_steepness(WHITE);
        let curve = |x: f32| (x * k.exp_m1() / WHITE).ln_1p() / k;
        for y in [0.0, 0.01, 0.25, 0.5, 0.75, 0.99, 1.0] {
            assert!((curve(inv_log(y, WHITE)) - y).abs() < 1e-5, "{y}");
        }
        assert!((inv_log(0.001, WHITE) / 0.001 - 1.0).abs() < 0.01);
        assert!((inv_log(1.0, WHITE) - WHITE).abs() < 1e-3);
        // Middle tones bloom about three times as much as with Reinhard.
        assert!((inv_log(0.7, WHITE) - 6.77).abs() < 0.02);
    }

    #[test]
    fn bloom_is_480_wide_on_any_larger_screen() {
        let sizes = [(480, 270), (480, 270), (240, 135), (120, 68), (60, 34)];
        let low = |width, height| bloom_sizes(GlareLevel::Low, width, height);
        assert_eq!(low(1920, 1080), sizes);
        assert_eq!(low(3840, 2160), sizes);
        assert_eq!(low(320, 180)[0], (320, 180));
        assert_eq!(low(0, 0)[4], (3, 3));
    }

    #[test]
    fn other_glare_levels_have_other_sizes() {
        let off = bloom_sizes(GlareLevel::Off, 1920, 1080);
        assert_eq!(off, [(240, 135), (240, 135)]);
        let high = bloom_sizes(GlareLevel::High, 1920, 1080);
        assert_eq!(high.len(), 8);
        assert_eq!(high[..3], [(1440, 810), (1440, 810), (720, 405)]);
        assert_eq!(high[7], (23, 13));
    }

    #[test]
    fn blur_keeps_brightness_and_spreads_red_furthest() {
        for sigma in (0..8).map(bloom_sigma) {
            let blur = gaussian(sigma, [1.0, 0.0]);
            for channel in 0..3 {
                let side: f32 = blur.weights[1..].iter().map(|w| w[channel]).sum();
                assert!((blur.weights[0][channel] + 2.0 * side - 1.0).abs() < 1e-5);
            }
            let [r, g, b, _] = blur.weights[0];
            assert!(r < g && g < b);
            // No Gaussian is cut short by the size of the array.
            assert_eq!(blur.weights[MAX_WEIGHTS - 1], [0.0; 4]);
        }
        assert_eq!(gaussian(2.2, [1.0, 0.0]).params[2], 7.0);
    }
}

//! The shadow map: fighters and stage drawn as depth from the stage light, for
//! the game's shaders to look up.
//!
//! What follows the game (`dbxv2_slop_decomp` and `DBXV2.exe`):
//!
//! - One square depth map, 1024 << the shadow quality setting wide (default 1,
//!   [`ShadowQuality`]), lit by the *stage's* light for fighters too (`Scene::MakeLightMatrix`).
//! - Colour, distance, fade, bias and filter width come from the stage's
//!   `.spm` ([`SpmShadow`]). `MapShadow` adds bias when the camera is within
//!   three units of what it looks at.
//! - The map covers the camera's view up to the shadow distance and is warped
//!   by a perspective across the light's rays, so shadows near the camera get
//!   most of the texels (`XG::MapShadow`, exe 0x14033f560 and 0x140340030).
//!
//! The warp is the published light space perspective shadow map method, which
//! `MapShadow` also uses; its extra tuning terms are not reproduced, so texel
//! sizes differ a little from the game's. The second fit the game has
//! (`CommonSceneShadow`, for stages with a scene box) is not covered.

use std::sync::{Arc, Mutex, PoisonError};

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3, Vec4};
use toki_formats::spm::SpmShadow;

/// The game's "Shadow Quality". Better ones only have a larger map, which makes
/// sharper edges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ShadowQuality {
    /// Nothing casts a shadow.
    Off,
    /// The default of the game.
    #[default]
    Low,
    Medium,
    High,
}

impl ShadowQuality {
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];

    /// Width and height of the map (`1 x 1` when off, as in the game).
    fn size(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::Low => 2048,
            Self::Medium => 4096,
            Self::High => 8192,
        }
    }
}

const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// How this frame's shadow map is laid out and read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShadowFrame {
    /// World space to the shadow map's clip space.
    pub view_proj: Mat4,
    /// `g_vShadowMap`: size, 1 / size, depth bias, filter width in texels.
    pub map: Vec4,
    /// `g_vShadowParam`: view depths where shadows start fading and end.
    pub fade: Vec4,
}

impl ShadowFrame {
    /// `eye` and `target` are the camera's position and what it looks at;
    /// `light` is the direction the stage light travels.
    pub fn new(
        settings: &SpmShadow,
        light: Vec3,
        view: Mat4,
        projection: Mat4,
        eye: Vec3,
        target: Vec3,
        map: &ShadowMap,
    ) -> Self {
        Self::with_size(settings, light, view, projection, eye, target, map.size())
    }

    fn with_size(
        settings: &SpmShadow,
        light: Vec3,
        view: Mat4,
        projection: Mat4,
        eye: Vec3,
        target: Vec3,
        size: u32,
    ) -> Self {
        let size = size as f32;
        let bias = settings.bias + (9.0 - eye.distance_squared(target)).max(0.0) * 0.0004;
        Self {
            view_proj: fit(light, view, projection, settings.far),
            map: Vec4::new(size, 1.0 / size, bias, settings.filter_width),
            fade: Vec4::new(settings.far * settings.fade_start, settings.far, 0.0, 0.0),
        }
    }

    /// `g_mWLPB_SM`: from a model's space to shadow map coordinates, with the
    /// depth in `z`, before the division by `w`.
    pub fn lookup(&self, model: Mat4) -> Mat4 {
        let bias = Mat4::from_translation(Vec3::new(0.5, 0.5, 0.0))
            * Mat4::from_scale(Vec3::new(0.5, -0.5, 1.0));
        bias * self.view_proj * model
    }
}

/// A light space perspective matrix that covers what the camera sees up to
/// `far`.
fn fit(light: Vec3, view: Mat4, projection: Mat4, far: f32) -> Mat4 {
    let light = light.try_normalize().unwrap_or(Vec3::NEG_Y);
    let inverse_view = view.inverse();
    let eye = inverse_view.w_axis.truncate();
    let forward = inverse_view.z_axis.truncate();
    let up = inverse_view.y_axis.truncate();

    // Corners of the seen volume, relative to the eye.
    let inverse_projection = projection.inverse();
    let mut near = 0.0;
    let mut corners = [Vec3::ZERO; 8];
    for (i, (x, y)) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)]
        .into_iter()
        .enumerate()
    {
        let a = inverse_projection.project_point3(Vec3::new(x, y, 0.0));
        let b = inverse_projection.project_point3(Vec3::new(x, y, 1.0));
        near = a.z;
        let b = a + (b - a) * ((far.min(b.z) - a.z) / (b.z - a.z));
        corners[i] = inverse_view.transform_vector3(a);
        corners[i + 4] = inverse_view.transform_vector3(b);
    }
    let far = inverse_view
        .z_axis
        .truncate()
        .dot(corners[4])
        .max(near + 0.01);

    // Light space: z follows the camera's view across the light's rays, and
    // depth runs along them. Looking straight along the light, any z will do.
    let across = |v: Vec3| (v - light * v.dot(light)).try_normalize();
    let sin = forward.cross(light).length();
    let z = across(forward)
        .filter(|_| sin > 1e-3)
        .or_else(|| across(up))
        .unwrap_or_else(|| light.any_orthonormal_vector());
    let x = z.cross(light);
    let corners = corners.map(|c| Vec3::new(c.dot(x), c.dot(light), c.dot(z)));
    let min = corners.into_iter().fold(Vec3::INFINITY, Vec3::min);
    let max = corners.into_iter().fold(Vec3::NEG_INFINITY, Vec3::max);

    // Near and far distance of the warp: the closer, the stronger.
    let n = (near + (near * far).sqrt()) / sin.max(1e-3);
    let f = n + (max.z - min.z);
    let offset = n - min.z;
    let (left, right) = corners
        .into_iter()
        .map(|c| c.x / (c.z + offset))
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(l, r), v| {
            (l.min(v), r.max(v))
        });
    let scale = 2.0 / (right - left);
    let center = -(right + left) / (right - left);
    // Depth covers the volume's height at the near side of the warp and
    // grows with distance, which leaves room for casters above the view.
    let depth_scale = n / (max.y - min.y);
    let depth_center = (max.y + min.y) * 0.5;

    // Rows over (x, depth, z, 1) in light space.
    let row_w = Vec4::new(0.0, 0.0, 1.0, offset);
    let row_x = Vec4::new(scale, 0.0, 0.0, 0.0) + row_w * center;
    let row_y = row_w * ((f + n) / (f - n)) - Vec4::W * (2.0 * f * n / (f - n));
    let row_z = Vec4::new(0.0, depth_scale, 0.0, -depth_center * depth_scale) + row_w * 0.5;
    let warp = Mat4::from_cols(row_x, row_y, row_z, row_w).transpose();
    let to_light =
        Mat4::from_cols(x.extend(0.0), light.extend(0.0), z.extend(0.0), Vec4::W).transpose();
    warp * to_light * Mat4::from_translation(-eye)
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct ShadowUniform {
    view_proj: [[f32; 4]; 4],
    /// `x`: elapsed seconds (scrolls cut-out textures).
    params: [f32; 4],
}

/// The shadow map with what is needed to draw into it and read it. Clones
/// share the same map, also after [`Self::set_quality`].
#[derive(Clone)]
pub struct ShadowMap {
    map: Arc<Mutex<Map>>,
    pub(crate) sampler: wgpu::Sampler,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    shader: wgpu::ShaderModule,
}

#[derive(Clone)]
struct Map {
    view: wgpu::TextureView,
    size: u32,
}

impl Map {
    fn new(device: &wgpu::Device, quality: ShadowQuality) -> Self {
        // Not every graphics card, or browser, has the largest.
        let size = (quality.size()).min(device.limits().max_texture_dimension_2d);
        let view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("shadow-map"),
                size: wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SHADOW_FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        Self { view, size }
    }
}

impl ShadowMap {
    pub fn new(device: &wgpu::Device, quality: ShadowQuality) -> Self {
        let map = Map::new(device, quality);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow-uniform"),
            size: std::mem::size_of::<ShadowUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow-bg"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform.as_entire_binding(),
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/shadow.wgsl").into()),
        });
        Self {
            map: Arc::new(Mutex::new(map)),
            sampler,
            uniform,
            bind_group,
            layout,
            shader,
        }
    }

    /// Makes another map. What reads it is bound to the old one until
    /// [`crate::game_shader::GameDraw::bind_shadow`].
    pub(crate) fn set_quality(&self, device: &wgpu::Device, quality: ShadowQuality) {
        *self.map.lock().unwrap_or_else(PoisonError::into_inner) = Map::new(device, quality);
    }

    fn current(&self) -> Map {
        let map = self.map.lock().unwrap_or_else(PoisonError::into_inner);
        map.clone()
    }

    pub(crate) fn view(&self) -> wgpu::TextureView {
        self.current().view
    }

    /// Whether anything is to be drawn into it.
    pub fn is_on(&self) -> bool {
        self.size() > 1
    }

    fn size(&self) -> u32 {
        self.current().size
    }

    /// A pipeline that draws casters into the map. `group1` is the caster's
    /// own bind group (its pose or material).
    pub(crate) fn caster_pipeline(
        &self,
        device: &wgpu::Device,
        label: &str,
        vertex_entry: &str,
        fragment_entry: Option<&str>,
        vertices: wgpu::VertexBufferLayout,
        group1: &wgpu::BindGroupLayout,
    ) -> wgpu::RenderPipeline {
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&self.layout), Some(group1)],
            immediate_size: 0,
        });
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &self.shader,
                entry_point: Some(vertex_entry),
                buffers: &[Some(vertices)],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: fragment_entry.map(|entry| wgpu::FragmentState {
                module: &self.shader,
                entry_point: Some(entry),
                targets: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format: SHADOW_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: wgpu::StencilState::default(),
                // Not from the game: keeps steep surfaces from shading
                // themselves in stripes where a stage's own bias is tiny.
                // Two texels, as far as the filter reaches.
                bias: wgpu::DepthBiasState {
                    slope_scale: 2.0,
                    ..Default::default()
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    /// Clears the map and starts drawing into it, with bind group 0 set.
    pub fn begin<'e>(
        &self,
        queue: &wgpu::Queue,
        encoder: &'e mut wgpu::CommandEncoder,
        frame: &ShadowFrame,
        time: f32,
    ) -> wgpu::RenderPass<'e> {
        let uniform = ShadowUniform {
            view_proj: frame.view_proj.to_cols_array_2d(),
            params: [time, 0.0, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&uniform));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("shadow-pass"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.view(),
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::camera::lh;

    const SETTINGS: SpmShadow = SpmShadow {
        color: [0.5, 0.5, 0.5, 1.0],
        far: 50.0,
        fade_start: 0.5,
        bias: 0.001,
        filter_width: 0.5,
    };

    fn projection() -> Mat4 {
        lh::proj::directx::perspective(0.7, 16.0 / 9.0, 0.1, 5000.0)
    }

    fn frame(light: Vec3, eye: Vec3, target: Vec3, up: Vec3) -> (Mat4, ShadowFrame) {
        let view = lh::view::look_at_mat4(eye, target, up);
        let size = ShadowQuality::Low.size();
        let f = ShadowFrame::with_size(&SETTINGS, light, view, projection(), eye, target, size);
        (view, f)
    }

    #[test]
    fn map_covers_what_the_camera_sees() {
        let cases = [
            (Vec3::NEG_Y, Vec3::new(0.0, 1.5, -5.0), Vec3::Y),
            (
                Vec3::new(0.6, -0.7, 0.3),
                Vec3::new(3.0, 9.0, -4.0),
                Vec3::Y,
            ),
            // Straight along the light, and into it.
            (Vec3::NEG_Y, Vec3::new(0.0, 20.0, 0.0), Vec3::Z),
            (Vec3::NEG_Y, Vec3::new(0.0, -20.0, 0.0), Vec3::Z),
        ];
        for (light, eye, up) in cases {
            let (view, f) = frame(light, eye, Vec3::ZERO, up);
            let to_world = (projection() * view).inverse();
            for depth in [0.2, 1.0, 6.0, 30.0, 49.0] {
                let ndc_z = projection().project_point3(Vec3::Z * depth).z;
                for (x, y) in [(-0.99, -0.99), (0.99, -0.99), (0.0, 0.0), (0.99, 0.99)] {
                    let p = to_world.project_point3(Vec3::new(x, y, ndc_z));
                    let q = f.view_proj * p.extend(1.0);
                    let c = q.truncate() / q.w;
                    assert!(q.w > 0.0, "{light} {eye} {depth}: behind the map");
                    assert!(
                        c.x.abs() <= 1.001 && c.y.abs() <= 1.001,
                        "{light} {eye} {depth}: {c}"
                    );
                    assert!((-0.001..=1.001).contains(&c.z), "{light} {depth}: {c}");
                }
            }
        }
    }

    #[test]
    fn casters_share_a_texel_with_what_they_shade() {
        let light = Vec3::new(0.3, -1.0, 0.2);
        let (_, f) = frame(light, Vec3::new(0.0, 1.5, -5.0), Vec3::Y, Vec3::Y);
        let lookup = f.lookup(Mat4::IDENTITY);
        let ground = lookup.project_point3(Vec3::ZERO);
        let caster = lookup.project_point3(-light * 1.5);
        assert!(ground.truncate().distance(caster.truncate()) < 1e-4);
        assert!(caster.z < ground.z - f.map.z, "{} {}", caster.z, ground.z);
        assert!((0.0..=1.0).contains(&ground.x) && (0.0..=1.0).contains(&ground.y));
    }

    #[test]
    fn near_shadows_get_more_texels() {
        let (_, f) = frame(Vec3::NEG_Y, Vec3::new(0.0, 1.5, -5.0), Vec3::Y, Vec3::Y);
        let m = f.lookup(Mat4::IDENTITY);
        let width = |z: f32| {
            let [a, b] = [0.0, 1.0].map(|x| m.project_point3(Vec3::new(x, 0.0, z)).x);
            (a - b).abs()
        };
        assert!(width(0.0) > 3.0 * width(40.0));
    }

    #[test]
    fn close_camera_raises_the_bias() {
        let at = |z| frame(Vec3::NEG_Y, Vec3::new(0.0, 0.0, z), Vec3::ZERO, Vec3::Y).1;
        assert_eq!(at(-5.0).map.z, 0.001);
        assert!((at(-2.0).map.z - 0.003).abs() < 1e-6);
        assert_eq!(at(-5.0).fade, Vec4::new(25.0, 50.0, 0.0, 0.0));
    }
}

//! The rings and waves of moves (`Pe::Shape` in `Game/Pe/Actor.cpp` of `dbxv2_slop_decomp`): flat
//! shapes that face the camera and show the picture from a slightly different place, so that it
//! looks bent. They come after all post-processing and below the HUD, and nothing hides them.
//!
//! The game draws them with its own shader `AGE_DISTORTION_COLOR`: the picture times the color of
//! the shape. How they meet the picture below is set up for their pass by `SetAlphaBlendPriority`
//! in `xgcore.dll` (0x180019890).

use std::f32::consts::TAU;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use toki_formats::bpe::ShapeKind;
use wgpu::util::DeviceExt;

use crate::screen_effect::Shape;
use crate::vfx::effect::VfxCamera;

const RING_DIVISIONS: usize = 32;

/// A wave is a grid of this many squares in both directions.
const WAVE_SQUARES: usize = 11;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Vertex {
    /// In clip space.
    position: [f32; 4],
    /// The place of the picture that it shows.
    uv: [f32; 2],
    color: [f32; 4],
}

/// Makes the strips of triangles of one shape.
struct Builder<'a> {
    camera: &'a VfxCamera,
    view_proj: Mat4,
    shape: &'a Shape,
    center: Vec3,
}

impl<'a> Builder<'a> {
    fn new(camera: &'a VfxCamera, shape: &'a Shape) -> Self {
        Self {
            camera,
            view_proj: camera.projection * camera.view,
            shape,
            center: shape.center - camera.forward * shape.depth,
        }
    }

    fn strips(&self) -> Vec<Vec<Vertex>> {
        let radius = self.shape.radius;
        let [a, b, c, d, e] = self.shape.params;
        match self.shape.kind {
            ShapeKind::Ring => vec![
                self.ring([radius * a, radius * b], [radius * d, 0.0]),
                self.ring([radius * c, radius], [0.0, radius * e]),
            ],
            ShapeKind::Wave => self.wave(),
        }
    }

    /// At `place` it shows what is behind `source`.
    fn vertex(&self, place: Vec3, source: Vec3) -> Vertex {
        let source = self.view_proj * source.extend(1.0);
        Vertex {
            position: (self.view_proj * place.extend(1.0)).to_array(),
            uv: [
                (source.x / source.w + 1.0) * 0.5,
                (1.0 - source.y / source.w) * 0.5,
            ],
            color: self.shape.color,
        }
    }

    /// `Shape::DrawRing`, between two radii that show the picture from `shifts` farther out.
    fn ring(&self, radii: [f32; 2], shifts: [f32; 2]) -> Vec<Vertex> {
        let camera = self.camera;
        (0..=RING_DIVISIONS)
            .flat_map(|i| {
                let (sin, cos) = (i as f32 * TAU / RING_DIVISIONS as f32).sin_cos();
                let out = camera.right * cos + camera.up * sin;
                [0, 1].map(|side| {
                    let place = self.center + out * radii[side];
                    self.vertex(place, place + out * shifts[side])
                })
            })
            .collect()
    }

    /// `Shape::DrawWave`.
    fn wave(&self) -> Vec<Vec<Vertex>> {
        let radius = self.shape.radius;
        let size = radius * 2.0 / WAVE_SQUARES as f32;
        let at = |column: usize, row: usize| {
            let x = column as f32 * size - radius;
            let y = radius - row as f32 * size;
            let place = self.center + self.camera.right * x + self.camera.up * y;
            let shift = self.wave_shift(place.distance(self.center));
            self.vertex(place, place + self.camera.forward * shift)
        };
        (0..WAVE_SQUARES)
            .map(|row| {
                (0..=WAVE_SQUARES)
                    .flat_map(|column| [at(column, row), at(column, row + 1)])
                    .collect()
            })
            .collect()
    }

    /// `Shape::GetWave`: how far back the wave looks at a distance from its middle.
    fn wave_shift(&self, distance: f32) -> f32 {
        let radius = self.shape.radius;
        let [slowness, height, length, ..] = self.shape.params;
        let weight = if distance >= radius {
            0.0
        } else if distance >= radius * 0.5 {
            radius / (distance + 0.1)
        } else {
            1.0
        };
        let (sin, cos) = (self.shape.time * 0.5 / slowness - distance / length).sin_cos();
        2.0 * weight * height * sin * cos
    }
}

/// By [`Shape::blend`].
fn blend_state(mode: u8) -> Option<wgpu::BlendState> {
    use wgpu::{BlendFactor as Factor, BlendOperation as Operation};
    let (dst_factor, operation) = match mode {
        0 => (Factor::OneMinusSrcAlpha, Operation::Add),
        1 => (Factor::One, Operation::Add),
        2 => (Factor::One, Operation::ReverseSubtract),
        _ => return None,
    };
    Some(wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: Factor::SrcAlpha,
            dst_factor,
            operation,
        },
        alpha: wgpu::BlendComponent::REPLACE,
    })
}

/// The finished picture, before the shapes are drawn over it.
struct Picture {
    size: (u32, u32),
    target: wgpu::TextureView,
    group: wgpu::BindGroup,
}

pub struct DistortionPass {
    format: wgpu::TextureFormat,
    gamma_format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    copy: wgpu::RenderPipeline,
    /// By blend mode.
    shapes: Vec<wgpu::RenderPipeline>,
    picture: Option<Picture>,
}

impl DistortionPass {
    /// `format` is what the post-processing draws into, and `gamma_format` the same without
    /// the conversion of colors.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        gamma_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/distortion.wgsl"));
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("distortion"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                ),
                entry(
                    1,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("distortion"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let vertices = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2, 2 => Float32x4],
        };
        let pipeline = |vertex, fragment, buffers: &[_], topology, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("distortion"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vertex),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers,
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: gamma_format,
                        blend,
                        write_mask: if blend.is_some() {
                            wgpu::ColorWrites::COLOR
                        } else {
                            wgpu::ColorWrites::ALL
                        },
                    })],
                }),
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let list = wgpu::PrimitiveTopology::TriangleList;
        let strip = wgpu::PrimitiveTopology::TriangleStrip;
        Self {
            format,
            gamma_format,
            copy: pipeline("vs_copy", "fs_copy", &[], list, None),
            shapes: (0..)
                .map_while(blend_state)
                .map(|blend| {
                    let buffers = [Some(vertices.clone())];
                    pipeline("vs_shape", "fs_shape", &buffers, strip, Some(blend))
                })
                .collect(),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("distortion"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            layout,
            picture: None,
        }
    }

    /// Where the finished picture goes before [`Self::draw`].
    pub fn picture(&mut self, device: &wgpu::Device, size: (u32, u32)) -> &wgpu::TextureView {
        let picture = match self.picture.take().filter(|p| p.size == size) {
            Some(picture) => picture,
            None => self.make_picture(device, size),
        };
        &self.picture.insert(picture).target
    }

    fn make_picture(&self, device: &wgpu::Device, size: (u32, u32)) -> Picture {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("distortion-picture"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &crate::gamma_view_formats(self.format, self.gamma_format),
            texture_binding_view_dimension: None,
        });
        let view = |format| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(format),
                ..Default::default()
            })
        };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("distortion"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view(self.gamma_format)),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        Picture {
            size,
            target: view(self.format),
            group,
        }
    }

    /// Draws the picture and the shapes over it into `output`, which has the gamma format.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        camera: &VfxCamera,
        shapes: &[Shape],
    ) {
        let Some(picture) = &self.picture else { return };
        let mut vertices = Vec::new();
        let mut draws = Vec::new();
        for shape in shapes {
            let Some(pipeline) = self.shapes.get(usize::from(shape.blend)) else {
                continue;
            };
            for strip in Builder::new(camera, shape).strips() {
                let first = vertices.len() as u32;
                vertices.extend(strip);
                draws.push((pipeline, first..vertices.len() as u32));
            }
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("distortion"),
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
        pass.set_bind_group(0, &picture.group, &[]);
        pass.set_pipeline(&self.copy);
        pass.draw(0..3, 0..1);
        if draws.is_empty() {
            return;
        }
        let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("distortion"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        pass.set_vertex_buffer(0, buffer.slice(..));
        for (pipeline, range) in draws {
            pass.set_pipeline(pipeline);
            pass.draw(range, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> VfxCamera {
        let eye = Vec3::new(0.0, 0.0, -10.0);
        let view = glam::camera::lh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let projection = glam::camera::lh::proj::directx::perspective(1.0, 1.0, 0.1, 100.0);
        VfxCamera::from_view_proj(view, projection, eye)
    }

    fn shape(kind: ShapeKind, params: [f32; 5]) -> Shape {
        Shape {
            kind,
            blend: 0,
            center: Vec3::ZERO,
            depth: 1.0,
            time: 30.0,
            radius: 2.0,
            color: [1.0; 4],
            params,
        }
    }

    /// How far a vertex is from the middle of the screen, and what it shows.
    fn distances(v: &Vertex) -> (f32, f32) {
        let [x, y, _, w] = v.position;
        let [u, v] = v.uv;
        ((x / w).hypot(y / w), (u * 2.0 - 1.0).hypot(1.0 - v * 2.0))
    }

    #[test]
    fn a_ring_shows_the_picture_from_farther_out_at_its_edges_only() {
        let shape = shape(ShapeKind::Ring, [0.2, 0.4, 0.5, 0.1, 0.1]);
        let strips = Builder::new(&camera(), &shape).strips();
        assert_eq!(strips.iter().map(Vec::len).collect::<Vec<_>>(), [66, 66]);
        // One metre in front of the center, nine from the camera.
        let to_screen = 1.0 / (9.0 * 0.5f32.tan());
        let radii = [[0.4, 0.8], [1.0, 2.0]];
        let sources = [[0.6, 0.8], [1.0, 2.2]];
        for (i, strip) in strips.iter().enumerate() {
            for (k, vertex) in strip.iter().enumerate() {
                let (place, source) = distances(vertex);
                assert!((place - radii[i][k % 2] * to_screen).abs() < 1e-4);
                assert!((source - sources[i][k % 2] * to_screen).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn a_wave_is_still_at_its_rim() {
        let shape = shape(ShapeKind::Wave, [10.0, 0.2, 2.0, 0.0, 0.0]);
        let strips = Builder::new(&camera(), &shape).strips();
        assert_eq!(strips.len(), WAVE_SQUARES);
        let (place, source) = distances(&strips[0][0]);
        assert!((place - source).abs() < 1e-4);
        let moved = |v: &&Vertex| {
            let (place, source) = distances(v);
            (place - source).abs() > 1e-3
        };
        assert!(strips.iter().flatten().filter(moved).count() > 50);
    }
}

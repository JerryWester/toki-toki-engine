//! The heat haze of moves (`Pe::Emitter` in `Game/Pe/Actor.cpp` of `dbxv2_slop_decomp`): squares
//! that face the camera and make the scene behind them shimmer.
//!
//! The game hands the squares to YEBIS, which the decomp leaves out, so what happens to them was
//! read from `render_pass_x64.dll` (0x1800e6e60) and its shader `ps_HeatShimmerParticle_SM3_S3`,
//! with the settings of `PostFxInterface`:
//!
//! - A noise picture gives every place a direction and a way, longer the narrower the view is and
//!   shorter the more the camera looks up or down. It does not depend on the distance.
//! - Each corner has its own strength. Nearly all effects only use the one at the bottom right, so
//!   only the lower right half of the square shimmers.
//! - The haze is as deep as the square is wide to one side. It fades on what stands in it, and
//!   nothing in front of it is bent.
//!
//! It comes before the bloom. That it comes before the blur of moves too is a guess.
//!
//! The noise picture is part of the DLL. The engine makes its own with the same look: the size,
//! spread and fineness of the original, measured from its histogram and spectrum.

use std::f32::consts::FRAC_PI_2;

use bytemuck::{Pod, Zeroable};
use glam::{Vec2, Vec3};
use wgpu::util::DeviceExt;

use crate::post::SCENE_FORMAT;
use crate::screen_effect::Haze;
use crate::vfx::effect::VfxCamera;

const NOISE_SIZE: usize = 256;

/// How wide the spots of the noise are (the standard deviation in pixels), and how far the values
/// spread around the middle of the range from -1 to 1.
const NOISE_BLUR: f32 = 1.11;
const NOISE_SPREAD: f32 = 0.134;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct Vertex {
    /// In clip space.
    position: [f32; 4],
    corner: [f32; 2],
    noise_uv: [f32; 2],
    turn: [f32; 4],
    strength: f32,
    depth: f32,
    softness: f32,
}

/// The corners in the order of their strengths, and the two triangles between them.
const CORNERS: [Vec2; 4] = [
    Vec2::new(-1.0, 1.0),
    Vec2::new(1.0, 1.0),
    Vec2::new(-1.0, -1.0),
    Vec2::new(1.0, -1.0),
];
const TRIANGLES: [usize; 6] = [0, 1, 2, 2, 1, 3];

/// The two triangles of a square, or `None` if it is behind the camera or too far away.
fn square(camera: &VfxCamera, haze: &Haze) -> Option<[Vertex; 6]> {
    let center = haze.center - camera.forward * haze.depth;
    let projection = camera.projection;
    let depth_at = |distance: f32| {
        let clip = projection * Vec3::new(0.0, 0.0, distance).extend(1.0);
        clip.z / clip.w
    };
    let distance = camera.view.transform_point3(center).z;
    let depth = depth_at(distance);
    if distance <= 0.0 || !(0.0..1.0).contains(&depth) {
        return None;
    }
    let front = match distance - haze.radius {
        front if front > 0.0 => depth_at(front).max(0.0),
        _ => 0.0,
    };

    // The squares and the noise stay upright when the camera rolls.
    let up = Vec2::new(camera.right.y, camera.up.y).normalize_or(Vec2::Y);
    let right = Vec2::new(up.y, -up.x);
    let pitch = camera.forward.y.clamp(-1.0, 1.0).asin();
    let squash = Vec2::new(1.0, pitch.cos());
    let scale = (1.0 - pitch.abs() / FRAC_PI_2) * projection.y_axis.y;
    let (x, y) = (right * scale * squash.x, up * scale * squash.y);
    let turn = [x.x, y.x, -x.y, -y.y];

    let vertices = [0, 1, 2, 3].map(|i| {
        let corner = CORNERS[i];
        let offset = (right * corner.x + up * corner.y) * haze.radius;
        let place = center + camera.right * offset.x + camera.up * offset.y;
        let noise = (corner + 1.0) * 0.5 * Vec2::from(haze.noise_scale);
        Vertex {
            position: (projection * camera.view * place.extend(1.0)).to_array(),
            corner: corner.to_array(),
            noise_uv: ((noise + Vec2::from(haze.noise_offset)) * squash).to_array(),
            turn,
            strength: haze.corners[i],
            depth,
            softness: 1.0 / (depth - front).max(1e-9),
        }
    });
    Some(TRIANGLES.map(|i| vertices[i]))
}

/// Soft spots that tile, as pairs of numbers from -1 to 1: white noise, blurred.
fn noise() -> Vec<[f32; 2]> {
    let mut seed = 1u32;
    let mut random = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / u32::MAX as f32 - 0.5
    };
    let sharp: Vec<Vec2> = (0..NOISE_SIZE * NOISE_SIZE)
        .map(|_| Vec2::new(random(), random()))
        .collect();
    let weight = |i: usize| (-0.5 * ((i as f32 - 4.0) / NOISE_BLUR).powi(2)).exp();
    let blur = |from: &[Vec2], dx: usize, dy: usize| -> Vec<Vec2> {
        let at = |i: usize| {
            let (x, y) = (i % NOISE_SIZE, i / NOISE_SIZE);
            (0..9)
                .map(|k| {
                    // Four pixels to both sides, around the edges.
                    let moved = |v: usize, d: usize| (v + NOISE_SIZE + d * k - d * 4) % NOISE_SIZE;
                    from[moved(y, dy) * NOISE_SIZE + moved(x, dx)] * weight(k)
                })
                .sum()
        };
        (0..from.len()).map(at).collect()
    };
    let soft = blur(&blur(&sharp, 1, 0), 0, 1);
    let count = soft.len() as f32;
    let mean = soft.iter().sum::<Vec2>() / count;
    let variance = soft.iter().map(|&v| (v - mean) * (v - mean)).sum::<Vec2>() / count;
    let spread = Vec2::new(variance.x.sqrt(), variance.y.sqrt());
    soft.iter()
        .map(|&v| ((v - mean) / spread * NOISE_SPREAD).to_array())
        .collect()
}

/// What the haze is drawn into.
pub struct Target<'a> {
    /// In [`SCENE_FORMAT`].
    pub scene: &'a wgpu::TextureView,
    /// Of the scene, without the stencil.
    pub depth: &'a wgpu::TextureView,
    pub size: (u32, u32),
}

pub struct HeatHazePass {
    copy: wgpu::RenderPipeline,
    haze: wgpu::RenderPipeline,
    noise: wgpu::TextureView,
    picture_sampler: wgpu::Sampler,
    noise_sampler: wgpu::Sampler,
    /// The scene as it was before the haze, and its size.
    picture: Option<(wgpu::TextureView, (u32, u32))>,
}

impl HeatHazePass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/heat_haze.wgsl"));
        let pipeline = |vertex, fragment, buffers: &[_], write_mask| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("heat-haze"),
                layout: None,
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
                        format: SCENE_FORMAT,
                        blend: None,
                        write_mask,
                    })],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let vertices = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x4, 1 => Float32x2, 2 => Float32x2, 3 => Float32x4,
                4 => Float32, 5 => Float32, 6 => Float32
            ],
        };
        let sampler = |address_mode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("heat-haze"),
                address_mode_u: address_mode,
                address_mode_v: address_mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        };
        let to_byte = |v: f32| ((v * 0.5 + 0.5) * 255.0).round() as u8;
        let noise: Vec<u8> = noise().into_iter().flatten().map(to_byte).collect();
        let noise = device.create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("heat-haze-noise"),
                size: wgpu::Extent3d {
                    width: NOISE_SIZE as u32,
                    height: NOISE_SIZE as u32,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rg8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::default(),
            &noise,
        );
        Self {
            copy: pipeline("vs_copy", "fs_copy", &[], wgpu::ColorWrites::ALL),
            haze: pipeline(
                "vs_haze",
                "fs_haze",
                &[Some(vertices)],
                wgpu::ColorWrites::COLOR,
            ),
            noise: noise.create_view(&wgpu::TextureViewDescriptor::default()),
            picture_sampler: sampler(wgpu::AddressMode::ClampToEdge),
            noise_sampler: sampler(wgpu::AddressMode::Repeat),
            picture: None,
        }
    }

    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: Target<'_>,
        camera: &VfxCamera,
        haze: &[Haze],
    ) {
        // None of them bends what another one has bent: the nearest wins.
        let mut squares: Vec<_> = haze.iter().filter_map(|h| square(camera, h)).collect();
        if squares.is_empty() {
            return;
        }
        squares.sort_by(|a, b| b[0].depth.total_cmp(&a[0].depth));

        let picture = match self.picture.take().filter(|(_, size)| *size == target.size) {
            Some(picture) => picture,
            None => (make_picture(device, target.size), target.size),
        };
        let (picture, _) = &*self.picture.insert(picture);
        let view = wgpu::BindingResource::TextureView;
        let group = |pipeline: &wgpu::RenderPipeline, resources: &[wgpu::BindingResource<'_>]| {
            let entries: Vec<_> = (0..)
                .zip(resources)
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding,
                    resource: resource.clone(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("heat-haze"),
                layout: &pipeline.get_bind_group_layout(0),
                entries: &entries,
            })
        };
        let copy_group = group(&self.copy, &[view(target.scene)]);
        let haze_group = group(
            &self.haze,
            &[
                view(picture),
                view(target.depth),
                view(&self.noise),
                wgpu::BindingResource::Sampler(&self.picture_sampler),
                wgpu::BindingResource::Sampler(&self.noise_sampler),
            ],
        );
        let vertices = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("heat-haze"),
            contents: bytemuck::cast_slice(&squares),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let mut pass = begin_pass(encoder, picture, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
        pass.set_pipeline(&self.copy);
        pass.set_bind_group(0, &copy_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        let mut pass = begin_pass(encoder, target.scene, wgpu::LoadOp::Load);
        pass.set_pipeline(&self.haze);
        pass.set_bind_group(0, &haze_group, &[]);
        pass.set_vertex_buffer(0, vertices.slice(..));
        pass.draw(0..squares.as_flattened().len() as u32, 0..1);
    }
}

fn make_picture(device: &wgpu::Device, size: (u32, u32)) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("heat-haze-picture"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SCENE_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

fn begin_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("heat-haze"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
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
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(eye: Vec3, up: Vec3) -> VfxCamera {
        let view = glam::camera::lh::view::look_at_mat4(eye, Vec3::ZERO, up);
        let projection = glam::camera::lh::proj::directx::perspective(1.0, 1.5, 0.1, 100.0);
        VfxCamera::from_view_proj(view, projection, eye)
    }

    fn haze(center: Vec3) -> Haze {
        Haze {
            center,
            depth: 0.0,
            radius: 1.0,
            corners: [0.1, 0.2, 0.3, 0.4],
            noise_scale: [0.3; 2],
            noise_offset: [0.0; 2],
        }
    }

    #[test]
    fn the_haze_ends_a_radius_in_front_of_its_square() {
        let camera = camera(Vec3::new(0.0, 0.0, -10.0), Vec3::Y);
        let [v, ..] = square(&camera, &haze(Vec3::ZERO)).unwrap();
        let room = |z: f32| {
            let depth = camera.projection.project_point3(Vec3::new(0.0, 0.0, z)).z;
            (depth - v.depth) * v.softness + 1.0
        };
        assert!(room(9.0).abs() < 1e-2);
        assert!((room(10.0) - 1.0).abs() < 1e-2);
        assert_eq!(square(&camera, &haze(Vec3::new(0.0, 0.0, -11.0))), None);
    }

    #[test]
    fn squares_stay_upright_when_the_camera_rolls() {
        let eye = Vec3::new(0.0, 0.0, -10.0);
        for up in [Vec3::Y, Vec3::new(0.7, 0.7, 0.0), Vec3::NEG_Y] {
            let camera = camera(eye, up);
            let corners = square(&camera, &haze(Vec3::ZERO)).unwrap();
            let bottom_right = corners[5];
            let clip = glam::Vec4::from(bottom_right.position);
            let wanted = camera.projection * camera.view * Vec3::new(1.0, -1.0, 0.0).extend(1.0);
            assert!((clip - wanted).length() < 1e-3, "{up}: {clip} {wanted}");
            assert_eq!(bottom_right.strength, 0.4);
            // Noise to the right bends towards the right of the world.
            let [a, _, b, _] = bottom_right.turn;
            let way = Vec2::new(a, -b).normalize();
            let wanted = Vec2::new(camera.right.x, camera.up.x);
            assert!((way - wanted).length() < 1e-3, "{up}: {way} {wanted}");
        }
    }

    #[test]
    fn haze_seen_from_above_hardly_moves() {
        let above = camera(Vec3::new(0.0, 10.0, -0.1), Vec3::Y);
        let [v, ..] = square(&above, &haze(Vec3::ZERO)).unwrap();
        assert!(v.turn.iter().all(|t| t.abs() < 0.02), "{:?}", v.turn);
    }

    #[test]
    fn the_noise_is_centered_soft_and_as_strong_as_the_games() {
        let noise = noise();
        let count = noise.len() as f32;
        let mean_of = |f: &dyn Fn(usize) -> f32| (0..noise.len()).map(f).sum::<f32>() / count;
        let (x, y): (Vec<_>, Vec<_>) = noise.iter().map(|&[x, y]| (x, y)).unzip();
        for axis in [x, y] {
            let at = |i: usize| axis[i % axis.len()];
            assert!(mean_of(&at).abs() < 1e-3);
            let power = mean_of(&|i| at(i) * at(i));
            assert!((power.sqrt() - NOISE_SPREAD).abs() < 1e-3);
            // Like its neighbour, unlike what is eight rows below.
            assert!(mean_of(&|i| at(i) * at(i + 1)) > 0.7 * power);
            assert!(mean_of(&|i| at(i) * at(i + 8 * NOISE_SIZE)).abs() < 0.05 * power);
        }
    }
}

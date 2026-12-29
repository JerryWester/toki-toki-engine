//! The floor reflection: the stage's mirror scenery drawn from a camera
//! flipped across the ground, for water and mirror floors to look up.
//!
//! What follows the game (`dbxv2_slop_decomp` and `DBXV2.exe`):
//!
//! - Only map objects whose name starts with `REF` are drawn, and only when
//!   the map also has `WATER` objects (exe 0x140268640, 0x1402680c0). They are
//!   simplified copies of the scenery made for this; fighters never appear.
//! - The view is flipped across the plane `y = 0`, and fog is off
//!   (`render_pass_x64.dll` 0x180033850).
//! - The floor shaders read the image at the pixel's own place on screen, a
//!   little shifted by the floor's normal map.
//!
//! The game's image size and clear colour are not traced.

use glam::{Mat4, Vec3};

use crate::camera::{CameraUniform, SceneView};
use crate::lighting::SceneLighting;

/// Size of the reflection image. The shaders address it by screen fraction,
/// so it does not have to follow the window.
const SIZE: (u32, u32) = (1920, 1080);

/// How large the reflection image is, and its colour where nothing is mirrored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MirrorImage {
    pub size: (u32, u32),
    pub clear: wgpu::Color,
}

impl Default for MirrorImage {
    fn default() -> Self {
        Self {
            size: SIZE,
            clear: wgpu::Color::BLACK,
        }
    }
}

impl MirrorImage {
    /// The game's: a quarter of the screen's width and height, cleared to
    /// `#404040` (canvas "Reflect" and task "Reflect Mask" of `render_pass_x64`).
    pub fn game(screen: (u32, u32)) -> Self {
        let gray = 64.0 / 255.0;
        Self {
            size: ((screen.0 / 4).max(1), (screen.1 / 4).max(1)),
            clear: wgpu::Color {
                r: gray,
                g: gray,
                b: gray,
                a: 1.0,
            },
        }
    }
}

/// The reflection image, and the camera it is drawn with. Clones share both.
#[derive(Clone)]
pub struct ReflectionMap {
    pub(crate) view: wgpu::TextureView,
    pub(crate) sampler: wgpu::Sampler,
    pub(crate) camera_bind_group: wgpu::BindGroup,
    camera: wgpu::Buffer,
    depth: wgpu::TextureView,
    has_stencil: bool,
    clear: wgpu::Color,
}

impl ReflectionMap {
    pub fn new(
        device: &wgpu::Device,
        camera_bgl: &wgpu::BindGroupLayout,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        image: MirrorImage,
    ) -> Self {
        let target = |label, format, usage| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d {
                        width: image.size.0,
                        height: image.size.1,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: usage | wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let camera = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("reflection-camera"),
            size: std::mem::size_of::<CameraUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            view: target(
                "reflection",
                color_format,
                wgpu::TextureUsages::TEXTURE_BINDING,
            ),
            depth: target(
                "reflection-depth",
                depth_format,
                wgpu::TextureUsages::empty(),
            ),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("reflection-sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            camera_bind_group: device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("reflection-camera-bg"),
                layout: camera_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: camera.as_entire_binding(),
                }],
            }),
            camera,
            clear: image.clear,
            has_stencil: depth_format.has_stencil_aspect(),
        }
    }

    /// Clears the image and starts drawing into it. `scene` is the mirrored
    /// scene (see [`mirrored`]).
    pub(crate) fn begin<'e>(
        &self,
        queue: &wgpu::Queue,
        encoder: &'e mut wgpu::CommandEncoder,
        scene: &SceneView,
    ) -> wgpu::RenderPass<'e> {
        queue.write_buffer(
            &self.camera,
            0,
            bytemuck::bytes_of(&CameraUniform::new(scene)),
        );
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("reflection-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(self.clear),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &self.depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: self.has_stencil.then_some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0),
                    store: wgpu::StoreOp::Discard,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }
}

/// The lighting of the reflection image: the scene's, without fog.
pub(crate) fn lighting(lighting: &SceneLighting) -> SceneLighting {
    let mut l = *lighting;
    l.fog.enabled = false;
    l.height_fog.enabled = false;
    l
}

/// The scene as seen in the ground plane `y = 0`.
pub(crate) fn mirrored<'a>(scene: &SceneView<'a>, lighting: &'a SceneLighting) -> SceneView<'a> {
    let flip = Vec3::new(1.0, -1.0, 1.0);
    SceneView {
        view: scene.view * Mat4::from_scale(flip),
        eye: scene.eye * flip,
        lighting,
        screen: SIZE,
        ..*scene
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shadow::ShadowFrame;
    use glam::{Vec4, camera::lh};

    #[test]
    fn mirror_image_lands_where_the_floor_shows_it() {
        let fog = SceneLighting {
            fog: crate::lighting::Fog {
                enabled: true,
                ..crate::lighting::Fog::OFF
            },
            ..SceneLighting::fallback()
        };
        let clear = lighting(&fog);
        assert!(!clear.fog.enabled);

        let eye = Vec3::new(0.0, 2.0, -4.0);
        let scene = SceneView {
            view: lh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y),
            projection: lh::proj::directx::perspective(0.7, 1.5, 0.1, 100.0),
            eye,
            shadow: ShadowFrame {
                view_proj: Mat4::IDENTITY,
                map: Vec4::ZERO,
                fade: Vec4::ZERO,
            },
            lighting: &fog,
            time: 0.0,
            screen: (1, 1),
            overrides: &[],
        };
        let mirror = mirrored(&scene, &clear);
        assert_eq!(mirror.eye, Vec3::new(0.0, -2.0, -4.0));

        // A point 1 above the floor, 2 behind the spot it is seen in.
        let point = Vec3::new(0.0, 1.0, 2.0);
        let spot = eye + (point * Vec3::new(1.0, -1.0, 1.0) - eye) * (2.0 / 3.0);
        assert!(spot.y.abs() < 1e-6);
        let a = (mirror.projection * mirror.view).project_point3(point);
        let b = (scene.projection * scene.view).project_point3(spot);
        assert!(a.truncate().distance(b.truncate()) < 1e-5, "{a} {b}");
    }
}

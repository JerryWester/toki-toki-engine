//! The pictures of fighters in the cut-ins of ultimate attacks, and those of
//! created characters beside their health bars (`Common::PortraitManager`). The
//! game has none in its files: it renders them when a battle starts.

use glam::{Mat4, Quat, Vec3};
use toki_formats::chara::CharaAsset;
use toki_formats::dds::RgbaImage;
use toki_formats::portrait::{PortraitKind, PortraitShot, portrait_shift};
use toki_sim::mob_action::LayerPose;

use crate::Renderer;
use crate::camera::{CameraUniform, SceneView};
use crate::chara::{ActionBlend, CharaGpu};
use crate::chara_edge::stencil_reference;
use crate::preview::{new_picture, overlay, overlay_pipeline, raw_view};
use crate::shadow::ShadowFrame;

const HEAD_BONE: &str = "b_C_Head";
const ROOT_BONE: &str = "b_C_Base";
/// EAN types of the face and of the forehead.
const FACES: [i16; 2] = [10, 11];
/// The game takes the picture at the first frame of the clips.
const FRAME: f32 = 1.0;
const NEAR: f32 = 0.1;
const FAR: f32 = 5000.0;

/// The finished picture, and how much larger it is drawn, for smooth edges.
fn size_of(kind: PortraitKind) -> ((u32, u32), u32) {
    match kind {
        // As large as it is on a screen of 1920x1080.
        PortraitKind::CutIn => ((960, 540), 2),
        PortraitKind::HealthBar => ((512, 256), 3),
    }
}

/// The view and the projection of a camera around `head`.
fn view_of(kind: PortraitKind, shot: &PortraitShot, head: Vec3, shift: Vec3) -> (Mat4, Mat4) {
    // `PortraitTypeParams`: for the HUD the camera nods, and the HUD shows a
    // bit more than the picture.
    let (nod, shown) = match kind {
        PortraitKind::CutIn => (0.0, [1.0, 1.0]),
        PortraitKind::HealthBar => (0.08, [1.16, 1.14]),
    };
    /// Of the screen. The HUD's picture is twice as wide as high, so that
    /// everybody gets a bit wider.
    const ASPECT: f32 = 16.0 / 9.0;
    let turn = Quat::from_rotation_y(shot.turn);
    let place = |at: [f32; 3]| head + turn * Vec3::from(at);
    let view = glam::camera::lh::view::look_at_mat4(place(shot.eye), place(shot.target), Vec3::Y);
    let view = Mat4::from_rotation_x(nod) * Mat4::from_translation(shift) * view;
    let fov = shot.fov.to_radians();
    let projection = glam::camera::lh::proj::directx::perspective(fov, ASPECT, NEAR, FAR);
    let [wide, high] = shown;
    let shown = Mat4::from_translation(Vec3::new(0.0, 1.0 - 1.0 / high, 0.0))
        * Mat4::from_scale(Vec3::new(1.0 / wide, 1.0 / high, 1.0));
    (view, shown * projection)
}

/// Makes a picture smaller by a whole number. What is see-through gives no
/// colour.
fn smaller(rgba: &[u8], width: u32, by: u32) -> Vec<u8> {
    let (width, by) = (width as usize, by as usize);
    let height = rgba.len() / 4 / width;
    let mut out = Vec::with_capacity(rgba.len() / by / by);
    for y in 0..height / by {
        for x in 0..width / by {
            let mut sum = [0u32; 4];
            for i in 0..by * by {
                let at = ((y * by + i / by) * width + x * by + i % by) * 4;
                let alpha = u32::from(rgba[at + 3]);
                for (sum, value) in sum.iter_mut().zip(&rgba[at..at + 3]) {
                    *sum += u32::from(*value) * alpha;
                }
                sum[3] += alpha;
            }
            let color = |i: usize| (sum[i] / sum[3].max(1)) as u8;
            let alpha = (sum[3] / (by * by) as u32) as u8;
            out.extend([color(0), color(1), color(2), alpha]);
        }
    }
    out
}

fn pose(chara: &mut CharaGpu, queue: &wgpu::Queue, shot: &PortraitShot) {
    let faces = FACES.map(|face| {
        let clip = shot.clips.iter().find(|(ean, _)| *ean == face)?.1;
        Some(LayerPose {
            clip: (clip, FRAME),
            weight: 1.0,
            from: None,
        })
    });
    let blend = ActionBlend {
        weight: 1.0,
        faces,
        ..ActionBlend::default()
    };
    if let Some(&(ean, clip)) = shot.clips.iter().find(|(ean, _)| !FACES.contains(ean)) {
        chara.play_action_clip_with_owner(ean, clip.max(0) as usize, 0, blend, None);
    }
    chara.update_pose(queue, Mat4::IDENTITY, 0.0, Quat::IDENTITY, FRAME);
}

impl Renderer {
    /// Takes the picture of a fighter in its costume or in the part set of a
    /// form. It has been given to [`Self::set_character`] before.
    pub fn take_portrait(
        &mut self,
        fighter_id: u32,
        asset: &CharaAsset,
        part_set: Option<u32>,
        kind: PortraitKind,
        shot: &PortraitShot,
    ) -> Option<RgbaImage> {
        let ((width, height), finer) = size_of(kind);
        let size = (width * finer, height * finer);
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let (device, queue) = (&self.device, &self.queue);
        let chara = self.characters.get_mut(&fighter_id)?;
        chara.wear(part_set);
        pose(chara, queue, shot);
        let head = chara.bone_world_matrix(HEAD_BONE)?.w_axis.truncate();
        let root = |&&(bone, _): &&(usize, [f32; 3])| {
            let bone = asset.skeleton.bones.get(bone);
            bone.is_some_and(|b| b.name.eq_ignore_ascii_case(ROOT_BONE))
        };
        let body_size = asset
            .bone_scales
            .iter()
            .find(root)
            .map_or(1.0, |(_, s)| s[2]);
        let shift = portrait_shift(kind, &asset.code, body_size);
        let (view, projection) = view_of(kind, shot, head, shift.into());
        let eye = view.inverse().w_axis.truncate();

        self.post.resize(device, size.0, size.1);
        self.post.set_color_correction(queue, Mat4::IDENTITY);
        (self.post).set_glare(queue, &self.lighting.glare, false);
        let (depth, depth_only) = crate::create_depth_views(device, size.0, size.1);
        let mut lighting = self.lighting;
        lighting.fog = crate::lighting::SceneLighting::fallback().fog;
        let light = lighting.stage_light.direction;
        let scene = SceneView {
            view,
            projection,
            eye,
            shadow: ShadowFrame::new(
                &lighting.shadow,
                light,
                view,
                projection,
                eye,
                head,
                &self.shadow,
            ),
            lighting: &lighting,
            time: 0.0,
            screen: size,
            overrides: &[],
        };
        let uniform = CameraUniform::new(&scene);
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(&uniform));
        chara.update_game_constants(queue, &scene);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("portrait-encoder"),
        });
        let mut pass = (self.shadow).begin(queue, &mut encoder, &scene.shadow, scene.time);
        if self.shadow.is_on() {
            chara.draw_shadow(&mut pass, &self.chara_pipeline);
        }
        drop(pass);
        let mut pass = crate::begin_main_pass(
            &mut encoder,
            self.post.scene_view(),
            self.post.glare_view(),
            &depth,
            Some(wgpu::Color::BLACK),
        );
        chara.draw(
            &mut pass,
            &self.chara_pipeline,
            &self.camera_bind_group,
            stencil_reference(0),
        );
        drop(pass);
        let picture = new_picture(device, size, self.config.format);
        (self.post).draw(
            &self.device,
            &mut encoder,
            &picture.create_view(&Default::default()),
        );
        let cut_out = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("portrait"),
            size: picture.size(),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        overlay(
            device,
            &mut encoder,
            &overlay_pipeline(device, format),
            (&raw_view(&picture), &depth_only),
            &cut_out.create_view(&Default::default()),
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        );
        queue.submit([encoder.finish()]);

        let screen = (self.config.width, self.config.height);
        self.post.resize(device, screen.0, screen.1);
        let colors = crate::post::color_correction(&self.lighting.color_correction);
        self.post.set_color_correction(queue, colors);
        (self.post).set_glare(queue, &self.lighting.glare, true);
        chara.wear(None);
        let pixels = crate::read_texture(device, queue, &cut_out)
            .inspect_err(|e| log::warn!("no portrait of fighter {fighter_id}: {e}"))
            .ok()?;
        Some(RgbaImage {
            width,
            height,
            mips: vec![smaller(&pixels, size.0, finer)],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_looks_at_the_face_from_the_front() {
        let shot = PortraitShot {
            eye: [0.55, -0.064, -0.007],
            target: [0.069, 0.011, -0.002],
            turn: -4.712,
            fov: 35.0,
            ..PortraitShot::default()
        };
        let head = Vec3::new(0.1, 1.5, 0.2);
        let (view, projection) = view_of(PortraitKind::HealthBar, &shot, head, Vec3::ZERO);
        // Fighters look along -Z.
        let eye = view.inverse().w_axis.truncate() - head;
        assert!(eye.z < -0.5 && eye.x.abs() < 0.05, "{eye}");
        let face = (projection * view).project_point3(head + Vec3::new(0.0, 0.05, -0.08));
        assert!(face.x.abs() < 0.2 && face.y.abs() < 0.6, "{face}");
        // Its left hand is at the right of the picture.
        let right = (projection * view).project_point3(head + Vec3::new(-0.1, 0.0, 0.0));
        assert!(right.x.abs() > 0.1, "{right}");
    }

    #[test]
    fn edges_keep_their_color() {
        let row = [200, 100, 0, 255, 0, 0, 0, 0];
        assert_eq!(smaller(&row.repeat(2), 2, 2), [200, 100, 0, 127]);
    }
}

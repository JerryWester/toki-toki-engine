//! Effect placement, bone/camera attachment, orientation, and distance fade
//! (`DBXV2/Game/Vfx/Effect.cpp`, `VfxUtil.cpp`, `Manager.cpp`).

use glam::{EulerRot, Mat4, Quat, Vec3};
use toki_formats::eepk::{SpawnEntry, attach_type, flags20, flags24, turn_mode};

/// Read-only snapshot of a fighter's render state used by VFX placement.
/// Never mutates `BattleWorld`.
#[derive(Debug, Clone)]
pub struct VfxOwnerState {
    pub fighter_id: u32,
    pub world_matrix: Mat4,
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    pub ground_height: f32,
    pub scale: Vec3,
    pub visible: bool,
    pub time_scale: f32,
    pub bones: Vec<(String, Mat4)>,
}

impl VfxOwnerState {
    pub fn find_bone_matrix(&self, name: &str) -> Option<Mat4> {
        // `VfxUtil.cpp::FindOwnerBone`: `"b_C_Hand"` averages both hands.
        if name.eq_ignore_ascii_case("b_C_Hand") {
            let l = self
                .bones
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("b_L_Hand"))
                .map(|(_, m)| *m);
            let r = self
                .bones
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("b_R_Hand"))
                .map(|(_, m)| *m);
            if let (Some(lm), Some(rm)) = (l, r) {
                let pos = (lm.w_axis.truncate() + rm.w_axis.truncate()) * 0.5;
                let ql = Quat::from_mat4(&lm);
                let qr = Quat::from_mat4(&rm);
                let q = ql.lerp(qr, 0.5).normalize();
                return Some(Mat4::from_rotation_translation(q, pos));
            }
        }
        self.bones
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, m)| *m)
            .or_else(|| {
                // `g_C_Pelvis` / `g_C_Head` are helper nodes that map to `b_C_*`
                // on skeletons without separate `g_C_` helper bones.
                let stripped = name
                    .strip_prefix("g_")
                    .or_else(|| name.strip_prefix("G_"))?;
                let fallback = format!("b_{stripped}");
                self.bones
                    .iter()
                    .find(|(n, _)| n.eq_ignore_ascii_case(&fallback))
                    .map(|(_, m)| *m)
            })
    }

    pub fn bone_position(&self, name: Option<&str>) -> Vec3 {
        if let Some(name) = name
            && let Some(m) = self.find_bone_matrix(name)
        {
            return m.w_axis.truncate();
        }
        self.world_matrix.w_axis.truncate()
    }

    /// The scale of a bone, or of the whole owner without one.
    pub fn bone_scale(&self, name: Option<&str>) -> Vec3 {
        let m = name
            .and_then(|n| self.find_bone_matrix(n))
            .unwrap_or(self.world_matrix);
        Vec3::new(
            m.x_axis.truncate().length(),
            m.y_axis.truncate().length(),
            m.z_axis.truncate().length(),
        )
    }

    pub fn bone_rotation(&self, name: Option<&str>) -> Quat {
        let m = name
            .and_then(|n| self.find_bone_matrix(n))
            .unwrap_or(self.world_matrix);
        quat_from_basis(m)
    }
}

/// Camera pose needed by VFX (`kAttachCamera`, `kTurnCamera`, distance fade,
/// billboards, and camera-facing traces).
#[derive(Debug, Clone, Copy)]
pub struct VfxCamera {
    pub view: Mat4,
    pub inv_view: Mat4,
    pub projection: Mat4,
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    pub right: Vec3,
}

impl VfxCamera {
    pub fn from_view_proj(view: Mat4, projection: Mat4, eye: Vec3) -> Self {
        let inv_view = view.inverse();
        let right = inv_view.x_axis.truncate().normalize_or(Vec3::X);
        let up = inv_view.y_axis.truncate().normalize_or(Vec3::Y);
        // LH DirectX view matrix looks along +Z in view space.
        let forward = inv_view.z_axis.truncate().normalize_or(Vec3::Z);
        Self {
            view,
            inv_view,
            projection,
            position: eye,
            forward,
            up,
            right,
        }
    }

    /// `VfxUtil::PlaceBeforeCamera`: one unit in front of the camera.
    pub fn point_before_camera(&self) -> Vec3 {
        self.position + self.forward
    }
}

/// Extracted orthonormal rotation quaternion from a matrix with possible scale.
pub fn quat_from_basis(m: Mat4) -> Quat {
    let x = m.x_axis.truncate().normalize_or(Vec3::X);
    let y = m.y_axis.truncate().normalize_or(Vec3::Y);
    let z = m.z_axis.truncate().normalize_or(Vec3::Z);
    Quat::from_mat3(&glam::Mat3::from_cols(x, y, z))
}

/// Small deterministic visual-only RNG (strictly outside `BattleWorld`).
#[derive(Debug, Clone, Copy)]
pub struct VfxRng(pub u32);

impl VfxRng {
    pub fn next_u32(&mut self) -> u32 {
        // Xorshift32
        let mut x = if self.0 == 0 { 0x6D2B_79F5 } else { self.0 };
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// Uniform float in `[0.0, 1.0)`.
    pub fn next_f32(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0)
    }

    pub fn range(&mut self, min: f32, max: f32) -> f32 {
        if (max - min).abs() < f32::EPSILON {
            min
        } else {
            min + self.next_f32() * (max - min)
        }
    }
}

/// The part of the scale that the owner gives a new effect (`ParticleContainer::vf00`; the
/// containers of the objects do the same).
fn spawn_scale(entry: &SpawnEntry, owner: Option<&VfxOwnerState>) -> f32 {
    let mut scale = 1.0;
    let Some(owner) = owner else {
        return scale;
    };
    if (entry.flags24 & flags24::SPAWN_OWNER_SCALE) != 0 {
        scale *= owner.scale.max_element();
    }
    if (entry.flags24 & flags24::SPAWN_BONE_SCALE) != 0 {
        scale *= owner.bone_scale(entry.bone_name.as_deref()).max_element();
    }
    scale
}

/// Live transform & visibility controller matching `XG::Game::Vfx::Effect`.
#[derive(Debug, Clone)]
pub struct EffectTransform {
    pub owner_id: Option<u32>,
    pub entry: SpawnEntry,
    pub flags_a4: u32,
    pub flags_24: u32,
    pub base_pos: Vec3,
    pub prev_pos: Vec3,
    pub local_offset: Vec3,
    pub base_rot: Quat,
    pub extra_rot: Quat,
    pub base_scale: Vec3,
    pub owner_scale: Vec3,
    pub direction: Vec3,
    pub ground_height: f32,
    pub delay_frames: f32,
    pub world_matrix: Mat4,
    /// Particles scale their positions and sizes by this and leave the random scale of the
    /// entry out of their matrix (`ParticleContainer::vf00`).
    pub particle_scale: f32,
    pub visible: bool,
    /// Of objects only: the game sets it for particles and traces too, but these ignore it.
    pub alpha: f32,
    pub released: bool,
    pub stopped: bool,
    first_update: bool,
}

impl EffectTransform {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        entry: SpawnEntry,
        owner_id: Option<u32>,
        place: Vec3,
        direction: Vec3,
        extra_euler: Vec3,
        ground_height: f32,
        owner: Option<&VfxOwnerState>,
        camera: &VfxCamera,
        rng: &mut VfxRng,
    ) -> Self {
        let mut start_pos = place;
        match entry.attach_type {
            attach_type::BONE => {
                if let Some(o) = owner {
                    start_pos = o.bone_position(entry.bone_name.as_deref());
                }
            }
            attach_type::CAMERA => {
                start_pos = camera.point_before_camera();
            }
            _ => {}
        }
        if (entry.flags20 & flags20::ON_GROUND) != 0 {
            start_pos.y = ground_height;
        }

        let rot_euler = if (entry.flags20 & flags20::RANDOM_ROTATION) != 0 {
            Vec3::new(
                rng.range(entry.rot_x[0], entry.rot_x[1]),
                rng.range(entry.rot_y[0], entry.rot_y[1]),
                rng.range(entry.rot_z[0], entry.rot_z[1]),
            )
        } else {
            extra_euler
        };
        // `EffectQuatFromEuler` = `QuatFromEuler(x, y, z)` (`EmQuatMath.h` = `q_z * q_y * q_x` = `EulerRot::ZYX`).
        let extra_rot = Quat::from_euler(EulerRot::ZYX, rot_euler.z, rot_euler.y, rot_euler.x);

        let s = if entry.scale[0] > 0.0 || entry.scale[1] > 0.0 {
            rng.range(entry.scale[0], entry.scale[1].max(entry.scale[0]))
        } else {
            1.0
        };
        let base_scale = Vec3::splat(if s > 0.0 { s } else { 1.0 });
        let particle_scale = base_scale.x * spawn_scale(&entry, owner);

        let mut fx = Self {
            owner_id,
            flags_a4: entry.flags20,
            flags_24: entry.flags24,
            base_pos: start_pos,
            prev_pos: start_pos,
            local_offset: Vec3::from(entry.offset),
            base_rot: Quat::IDENTITY,
            extra_rot,
            base_scale,
            owner_scale: Vec3::ONE,
            direction: direction.normalize_or(Vec3::NEG_Z),
            ground_height,
            delay_frames: entry.delay_frames.max(0) as f32,
            world_matrix: Mat4::IDENTITY,
            particle_scale,
            visible: true,
            alpha: 1.0,
            released: false,
            stopped: false,
            first_update: true,
            entry,
        };
        fx.update_position(owner, camera);
        fx.update_rotation(owner, camera);
        fx.update_offset_and_scale(owner, camera);
        fx.compose_matrix(camera);
        fx.update_visibility(owner, camera);
        fx.first_update = false;
        fx
    }

    /// The matrix without the random scale of the entry, for particles.
    pub fn particle_matrix(&self) -> Mat4 {
        self.world_matrix * Mat4::from_scale(self.base_scale.recip())
    }

    /// `Effect::vf04`: stop/release by mode (`-1` uses `entry.release_mode`).
    pub fn release_or_stop(&mut self, mode: i32) {
        let kind = if mode >= 0 {
            mode as u8
        } else {
            self.entry.release_mode
        };
        match kind {
            1 => {
                self.released = true;
                self.owner_id = None;
            }
            2 => {
                self.stop();
                self.owner_id = None;
            }
            _ => {
                if kind != 0 {
                    self.owner_id = None;
                }
            }
        }
    }

    /// `Effect::vf25`: stop following/looping.
    pub fn stop(&mut self) {
        self.flags_a4 &= !3;
        self.flags_24 &= !flags24::LOOP;
        self.stopped = true;
    }

    /// Advances delay timer and updates world transform; returns the effective
    /// frame delta (`0.0` while waiting on `delay_frames`).
    pub fn update(
        &mut self,
        delta_frames: f32,
        owner: Option<&VfxOwnerState>,
        camera: &VfxCamera,
    ) -> f32 {
        let step = if (self.flags_a4 & flags20::OWNER_TIMESCALE) != 0 {
            if let Some(o) = owner {
                delta_frames * o.time_scale
            } else {
                self.release_or_stop(-1);
                return 0.0;
            }
        } else {
            delta_frames
        };

        if self.delay_frames > 0.0 {
            self.delay_frames -= step;
            self.visible = false;
            return 0.0;
        }

        if (self.flags_a4 & flags20::FOLLOW_POSITION) != 0 {
            self.update_position(owner, camera);
        }
        if (self.flags_a4 & flags20::FOLLOW_ROTATION) != 0 {
            self.update_rotation(owner, camera);
        }
        self.update_offset_and_scale(owner, camera);
        self.compose_matrix(camera);
        self.update_visibility(owner, camera);
        step
    }

    fn update_position(&mut self, owner: Option<&VfxOwnerState>, camera: &VfxCamera) {
        self.prev_pos = self.base_pos;
        match self.entry.attach_type {
            attach_type::BONE => {
                if let Some(o) = owner {
                    self.base_pos = o.bone_position(self.entry.bone_name.as_deref());
                    self.ground_height = o.ground_height;
                } else if self.owner_id.is_some() {
                    self.release_or_stop(-1);
                    return;
                }
            }
            attach_type::CAMERA => {
                self.base_pos = camera.point_before_camera();
            }
            _ => {}
        }
        if (self.flags_a4 & flags20::ON_GROUND) != 0 {
            if self.ground_height + 2.0 < self.base_pos.y {
                self.release_or_stop(-1);
                return;
            }
            self.base_pos.y = self.ground_height;
        }
    }

    fn update_rotation(&mut self, owner: Option<&VfxOwnerState>, camera: &VfxCamera) {
        match self.entry.turn_mode {
            turn_mode::DIRECTION => {
                if (self.flags_24 & flags24::OWNER_ROTATION) != 0 {
                    if let Some(o) = owner {
                        self.base_rot = quat_from_basis(o.world_matrix);
                    } else {
                        self.base_rot = Quat::from_rotation_arc(Vec3::Y, Vec3::NEG_Z);
                    }
                    return;
                }
                if (self.flags_a4 & flags20::FOLLOW_ROTATION) != 0
                    && let Some(o) = owner
                {
                    self.direction = o.forward.normalize_or(self.direction);
                }
                if (self.flags_a4 & flags20::ON_GROUND) != 0 && self.direction.y > 0.0 {
                    self.direction.y = 0.0;
                    self.direction = self.direction.normalize_or(Vec3::NEG_Z);
                }
                if self.direction.length_squared() > 1e-8 {
                    let dir = self.direction.normalize();
                    let (mut axis, flip) = match self.entry.axis {
                        0 => {
                            if dir.x < 0.0 {
                                (Vec3::NEG_X, Quat::from_rotation_y(std::f32::consts::PI))
                            } else {
                                (Vec3::X, Quat::IDENTITY)
                            }
                        }
                        1 => {
                            if dir.y < 0.0 {
                                (Vec3::NEG_Y, Quat::from_rotation_z(std::f32::consts::PI))
                            } else {
                                (Vec3::Y, Quat::IDENTITY)
                            }
                        }
                        _ => {
                            if -dir.z < 0.0 {
                                (Vec3::Z, Quat::from_rotation_y(std::f32::consts::PI))
                            } else {
                                (Vec3::NEG_Z, Quat::IDENTITY)
                            }
                        }
                    };
                    if (self.flags_24 & flags24::UPRIGHT_IN_OWNER) != 0 {
                        let turn = Quat::from_rotation_arc(axis, dir);
                        let up = owner.map_or(Vec3::Y, |o| o.up);
                        axis = turn * Vec3::Y;
                        let upright = Quat::from_rotation_arc(axis.normalize_or(Vec3::Y), up);
                        self.base_rot = upright * turn * flip;
                    } else {
                        self.base_rot = Quat::from_rotation_arc(axis, dir) * flip;
                    }
                }
            }
            turn_mode::BONE => {
                if let Some(o) = owner {
                    self.base_rot = o.bone_rotation(self.entry.bone_name.as_deref());
                } else if self.owner_id.is_some() {
                    self.release_or_stop(-1);
                }
            }
            turn_mode::CAMERA => {
                self.base_rot = quat_from_basis(camera.inv_view);
            }
            turn_mode::MOVEMENT => {
                let axis = match self.entry.axis {
                    0 => Vec3::X,
                    1 => Vec3::Y,
                    _ => Vec3::NEG_Z,
                };
                let way = self.prev_pos - self.base_pos;
                let mut mv = Vec3::new(way.x, 0.0, way.z);
                let len = (mv.x * mv.x + mv.z * mv.z).sqrt() * 2.0;
                let rest = (1.0 - len).max(0.0);
                mv += (axis - mv) * rest;
                let dir = mv.normalize_or(axis);
                let d = dir.dot(self.direction);
                let turn = if d < -0.133 {
                    0.0
                } else if d > 0.867 {
                    1.0
                } else {
                    d + 0.133
                };
                self.direction = (self.direction + mv * turn).normalize_or(axis);
                self.base_rot = Quat::from_rotation_arc(axis, self.direction);
            }
            _ => {}
        }
    }

    fn update_offset_and_scale(&mut self, owner: Option<&VfxOwnerState>, camera: &VfxCamera) {
        if (self.flags_a4 & flags20::USE_OFFSET) != 0
            && (self.first_update || (self.flags_a4 & flags20::FOLLOW_POSITION) != 0)
        {
            let raw = Vec3::from(self.entry.offset);
            self.local_offset = match self.entry.attach_type {
                attach_type::BONE => {
                    if let Some(o) = owner {
                        let m = self
                            .entry
                            .bone_name
                            .as_deref()
                            .and_then(|n| o.find_bone_matrix(n))
                            .unwrap_or(o.world_matrix);
                        m.transform_vector3(raw)
                    } else {
                        raw
                    }
                }
                attach_type::CAMERA => camera.inv_view.transform_vector3(raw),
                _ => self.base_rot * raw,
            };
        }
        if (self.flags_24 & flags24::OWNER_SCALE) != 0
            && let Some(o) = owner
        {
            self.owner_scale = o.scale;
        }
    }

    fn compose_matrix(&mut self, camera: &VfxCamera) {
        let rot = self.base_rot * self.extra_rot;
        let scale = self.base_scale * self.owner_scale;
        let mut pos = self.base_pos + self.local_offset;
        if self.entry.offset_scale != 0.0 {
            let to_cam = (camera.position - pos).normalize_or(Vec3::ZERO);
            pos += to_cam * self.entry.offset_scale;
        }
        self.world_matrix = Mat4::from_scale_rotation_translation(scale, rot, pos);
    }

    /// Returns true if this spawn entry is outside its hard `[fade_near, fade_far]`
    /// LOD range (when `FADE_NEAR_FAR` smooth fade is not set).
    pub fn is_outside_lod_range(&self, camera: &VfxCamera) -> bool {
        let near = self.entry.fade_near;
        let far = self.entry.fade_far;
        if near < far && (self.flags_24 & flags24::FADE_NEAR_FAR) == 0 {
            let dist = (self.world_matrix.w_axis.truncate() - camera.position).length();
            dist < near || dist > far
        } else {
            false
        }
    }

    fn update_visibility(&mut self, owner: Option<&VfxOwnerState>, camera: &VfxCamera) {
        if self.delay_frames > 0.0 || self.released {
            self.visible = false;
            return;
        }
        if let Some(o) = owner
            && !o.visible
        {
            self.visible = false;
            return;
        }
        self.visible = true;
        self.alpha = 1.0;
        let near = self.entry.fade_near;
        let far = self.entry.fade_far;
        if near < far {
            let dist = (self.world_matrix.w_axis.truncate() - camera.position).length();
            let alpha = if (self.flags_24 & flags24::FADE_NEAR_FAR) != 0 {
                if dist > far {
                    let b = (far + 20.0 - dist).max(0.0);
                    if b > 20.0 { 0.0 } else { b * 0.05 }
                } else if dist >= near + 2.0 {
                    1.0
                } else if dist > near {
                    (dist - near) * 0.5
                } else {
                    0.0
                }
            } else if dist < near || dist > far {
                // Distance-gated LOD entry (e.g. `Btl_HitLOD.emp` `fade=(30, 100)`
                // vs `Btl_HitS.emp` `fade=(0, 30)` in `BTL_CMN.eepk`).
                0.0
            } else {
                ((dist - 1.0) * 0.5).clamp(0.0, 1.0)
            };
            self.alpha = alpha;
            if alpha <= 0.0 {
                self.visible = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_camera(eye: Vec3) -> VfxCamera {
        let view = glam::camera::lh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
        let proj = glam::camera::lh::proj::directx::perspective(0.785, 1.0, 0.1, 200.0);
        VfxCamera::from_view_proj(view, proj, eye)
    }

    fn spawn_entry(fade_near: f32, fade_far: f32, flags24: u32) -> SpawnEntry {
        SpawnEntry {
            resource_index: 0,
            pool_type: 1,
            attach_type: 0,
            turn_mode: 0,
            release_mode: 0,
            axis: 0,
            offset_scale: 0.0,
            delay_frames: 0,
            motion_id: 0,
            flags20: 0,
            flags24,
            offset: [0.0; 3],
            rot_x: [0.0; 2],
            rot_y: [0.0; 2],
            rot_z: [0.0; 2],
            scale: [1.0, 1.0],
            fade_near,
            fade_far,
            loop_start: 0,
            loop_end: 0,
            bone_name: None,
        }
    }

    #[test]
    fn lod_fade_culls_distant_lod_at_close_range() {
        let cam = test_camera(Vec3::new(0.0, 1.0, -5.0));
        let mut rng = VfxRng(42);
        let far_lod = EffectTransform::new(
            spawn_entry(30.0, 100.0, 0),
            None,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &cam,
            &mut rng,
        );
        assert!(far_lod.is_outside_lod_range(&cam));
        assert!(!far_lod.visible);

        let near_lod = EffectTransform::new(
            spawn_entry(0.0, 30.0, 0),
            None,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &cam,
            &mut rng,
        );
        assert!(!near_lod.is_outside_lod_range(&cam));
        assert!(near_lod.visible);
        assert_eq!(near_lod.alpha, 1.0);
    }

    #[test]
    fn smooth_fade_near_far_ramps_alpha() {
        let cam = test_camera(Vec3::new(0.0, 0.0, -11.0));
        let mut rng = VfxRng(7);
        let fx = EffectTransform::new(
            spawn_entry(10.0, 50.0, flags24::FADE_NEAR_FAR),
            None,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &cam,
            &mut rng,
        );
        assert!(!fx.is_outside_lod_range(&cam));
        assert!(fx.visible);
        assert!((fx.alpha - 0.5).abs() < 1e-4);
    }
}

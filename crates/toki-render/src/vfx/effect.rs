//! Effect placement, bone/camera attachment, orientation, and distance fade
//! (`DBXV2/Game/Vfx/Effect.cpp`, `VfxUtil.cpp`, `Manager.cpp`).

use glam::{EulerRot, Mat4, Quat, Vec3};
use toki_formats::eepk::{PoolKind, SpawnEntry, attach_type, flags20, flags24, turn_mode};

/// Read-only snapshot of a fighter or shot for the placement of its effects (`IVfxOwner`).
/// Never mutates `BattleWorld`.
#[derive(Debug, Clone)]
pub struct VfxOwnerState {
    pub world_matrix: Mat4,
    /// What [`flags24::OWNER_ROTATION`] takes (`IVfxOwner::vf12`).
    pub rotation: Quat,
    pub position: Vec3,
    pub forward: Vec3,
    pub up: Vec3,
    pub ground_height: f32,
    pub scale: Vec3,
    pub time_scale: f32,
    pub bones: Vec<(String, Mat4)>,
    /// Where each of `bones` is relative to its parent bone.
    pub bone_offsets: Vec<Vec3>,
}

impl VfxOwnerState {
    fn find_exact(&self, name: &str) -> Option<usize> {
        self.bones
            .iter()
            .position(|(n, _)| n.eq_ignore_ascii_case(name))
    }

    /// A bone, or the `b_` bone behind a missing `g_` helper bone: `g_C_Pelvis` and
    /// `g_C_Head` only exist on some skeletons.
    fn find_bone(&self, name: &str) -> Option<usize> {
        self.find_exact(name).or_else(|| {
            let stripped = name
                .strip_prefix("g_")
                .or_else(|| name.strip_prefix("G_"))?;
            self.find_exact(&format!("b_{stripped}"))
        })
    }

    pub fn find_bone_matrix(&self, name: &str) -> Option<Mat4> {
        if let Some(i) = self.find_bone(name) {
            return Some(self.bones[i].1);
        }
        // `VfxUtil.cpp::FindOwnerBone`: without a `b_C_Hand`, the middle of both hands, or of
        // the lower arms where there are no hands.
        if !name.eq_ignore_ascii_case("b_C_Hand") {
            return None;
        }
        let pair = |l: &str, r: &str| Some((self.find_exact(l)?, self.find_exact(r)?));
        let (l, r) = pair("b_L_Hand", "b_R_Hand").or_else(|| pair("b_L_Arm2", "b_R_Arm2"))?;
        let (lm, rm) = (self.bones[l].1, self.bones[r].1);
        let pos = (lm.w_axis.truncate() + rm.w_axis.truncate()) * 0.5;
        let q = quat_from_basis(lm).lerp(quat_from_basis(rm), 0.5);
        Some(Mat4::from_rotation_translation(q, pos))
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
    /// That of [`PlayVfxParams::scale`](super::PlayVfxParams::scale).
    play_scale: f32,
    pub direction: Vec3,
    pub ground_height: f32,
    /// How far the place has moved over the ground since the ground was last looked for.
    ground_moved: f32,
    pub delay_frames: f32,
    /// What it does not follow for now (1 the place, 2 the rotation) and for how long.
    held: (u32, f32),
    pub world_matrix: Mat4,
    /// Particles scale their positions and sizes by this and leave the random scale of the
    /// entry out of their matrix (`ParticleContainer::vf00`).
    pub particle_scale: f32,
    pub visible: bool,
    /// Of objects only: the game sets it for particles and traces too, but these ignore it.
    pub alpha: f32,
    pub released: bool,
    pub stopped: bool,
    /// It goes on without being seen (`Effect::m_flags150 & 4`).
    unseen: bool,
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
        // Traces only get the random scale of the entry (`TraceContainer::vf00`).
        let base_scale = if entry.pool_kind() == Some(PoolKind::Object) {
            base_scale * spawn_scale(&entry, owner)
        } else {
            base_scale
        };

        let mut fx = Self {
            owner_id,
            flags_a4: entry.flags20,
            flags_24: entry.flags24,
            base_pos: place,
            prev_pos: place,
            local_offset: Vec3::from(entry.offset),
            base_rot: Quat::IDENTITY,
            extra_rot,
            base_scale,
            owner_scale: Vec3::ONE,
            play_scale: 1.0,
            direction: direction.normalize_or_zero(),
            ground_height,
            ground_moved: 0.0,
            delay_frames: entry.delay_frames.max(0) as f32,
            held: (0, 0.0),
            world_matrix: Mat4::IDENTITY,
            particle_scale,
            visible: true,
            alpha: 1.0,
            released: false,
            stopped: false,
            unseen: false,
            first_update: true,
            entry,
        };
        fx.update_position(owner, camera);
        fx.update_rotation(owner, camera);
        fx.update_offset_and_scale(owner, camera);
        fx.compose_matrix(camera);
        fx.update_visibility(camera);
        fx.first_update = false;
        fx
    }

    pub fn set_play_scale(&mut self, scale: f32, camera: &VfxCamera) {
        self.play_scale = scale;
        self.compose_matrix(camera);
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

    /// `Effect::vf07` and `Effect::vf08`: shows the effect or hides it, while its time goes on.
    pub fn set_unseen(&mut self, unseen: bool) {
        self.unseen = unseen;
    }

    /// `Effect::vf09`: stops following for some frames.
    pub fn hold(&mut self, what: u32, frames: f32) {
        self.held = (what, frames);
    }

    /// What every update does once the owner is gone, and what puts out an effect on the ground
    /// that is too far above it: unless the entry asks for a release, the effect plays out.
    fn lose_owner(&mut self) {
        if self.entry.release_mode == 1 {
            self.released = true;
        } else {
            self.stop();
        }
        self.owner_id = None;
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
                if self.owner_id.is_some() {
                    self.lose_owner();
                }
                delta_frames
            }
        } else {
            delta_frames
        };

        // The place is kept up to date while the effect waits.
        if self.delay_frames > 0.0 {
            self.delay_frames -= step;
        }

        if self.held.1 > 0.0 {
            self.held.1 -= step;
        } else {
            self.held.0 = 0;
        }
        if (self.held.0 & 1) == 0 && (self.flags_a4 & flags20::FOLLOW_POSITION) != 0 {
            self.update_position(owner, camera);
        }
        if (self.held.0 & 2) == 0 && (self.flags_a4 & flags20::FOLLOW_ROTATION) != 0 {
            self.update_rotation(owner, camera);
        }
        self.update_offset_and_scale(owner, camera);
        self.compose_matrix(camera);
        self.update_visibility(camera);
        if self.delay_frames > 0.0 { 0.0 } else { step }
    }

    fn update_position(&mut self, owner: Option<&VfxOwnerState>, camera: &VfxCamera) {
        self.prev_pos = self.base_pos;
        match self.entry.attach_type {
            attach_type::BONE => {
                if let Some(o) = owner {
                    self.base_pos = o.bone_position(self.entry.bone_name.as_deref());
                } else if self.owner_id.is_some() {
                    self.lose_owner();
                }
            }
            attach_type::CAMERA => {
                self.base_pos = camera.point_before_camera();
            }
            _ => {}
        }
        if (self.flags_a4 & flags20::ON_GROUND) != 0 {
            if (self.flags_a4 & flags20::FOLLOW_POSITION) != 0 {
                // Looks for the ground again after every five metres. The game casts a ray from
                // two metres above to two below; the ground under the owner stands in for it.
                let moved = (self.base_pos - self.prev_pos).abs();
                self.ground_moved += moved.x + moved.z;
                if self.ground_moved > 5.0 {
                    self.ground_moved -= 5.0;
                    self.ground_height = owner
                        .map(|o| o.ground_height)
                        .filter(|ground| (ground - self.base_pos.y).abs() <= 2.0)
                        .unwrap_or(self.base_pos.y - 3.0);
                }
            }
            if self.ground_height + 2.0 < self.base_pos.y {
                self.lose_owner();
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
                        self.base_rot = o.rotation;
                    } else {
                        self.base_rot = Quat::from_rotation_arc(Vec3::Y, Vec3::NEG_Z);
                    }
                    return;
                }
                if (self.flags_a4 & flags20::FOLLOW_ROTATION) != 0
                    && let Some(o) = owner
                {
                    self.direction = o.forward;
                }
                if (self.flags_a4 & flags20::ON_GROUND) != 0 && self.direction.y > 0.0 {
                    self.direction.y = 0.0;
                    self.direction = self.direction.normalize_or_zero();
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
                    self.lose_owner();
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
        // `OWNER_SCALES_BONE` moves the offset by the bone's own offset times (scale - 1), which
        // is nothing while the fighters keep their size.
        if (self.flags_24 & flags24::LOWER_BY_BONE) != 0
            && (self.flags_a4 & flags20::FOLLOW_POSITION) != 0
            && self.entry.attach_type == attach_type::BONE
            && let Some(o) = owner
            && let Some(bone) = self.entry.bone_name.as_deref().and_then(|n| o.find_bone(n))
        {
            let down = -o.bones[bone].1.y_axis.truncate();
            self.local_offset += down * o.bone_offsets.get(bone).map_or(0.0, |p| p.y);
        }
        let Some(o) = owner else {
            if self.owner_id.is_some()
                && (self.flags_24 & (flags24::OWNER_SCALE | flags24::BONE_SCALE)) != 0
            {
                self.lose_owner();
            }
            return;
        };
        if (self.flags_24 & flags24::OWNER_SCALE) != 0 {
            self.owner_scale = o.scale;
        }
        if (self.flags_24 & flags24::BONE_SCALE) != 0 {
            if (self.flags_24 & flags24::OWNER_SCALE) == 0 {
                self.owner_scale = Vec3::ONE;
            }
            let bone = self.entry.bone_name.as_deref();
            if self.entry.attach_type != attach_type::BONE {
                self.owner_scale *= o.bone_scale(None);
            } else if bone.is_some_and(|n| o.find_bone(n).is_some()) {
                self.owner_scale *= o.bone_scale(bone);
            }
        }
    }

    fn compose_matrix(&mut self, camera: &VfxCamera) {
        let rot = self.base_rot * self.extra_rot;
        let scale = self.base_scale * self.owner_scale * self.play_scale;
        let mut pos = self.base_pos + self.local_offset;
        if self.entry.offset_scale != 0.0 {
            let to_cam = (camera.position - pos).normalize_or(Vec3::ZERO);
            pos += to_cam * self.entry.offset_scale;
        }
        self.world_matrix = Mat4::from_scale_rotation_translation(scale, rot, pos);
    }

    /// Whether a new effect is outside the distances of its entry and does not fade by them.
    ///
    /// `ManagerEntry::Dispatch` (`DBXV2.exe` 0x1409693b0; the decomp only declares it) leaves
    /// such an effect out, so that near and far versions of one spark (0 to 30 m and 30 to
    /// 100 m) do not play on top of each other. Two equal distances set no limit.
    pub fn is_outside_lod_range(&self, camera: &VfxCamera) -> bool {
        let near = self.entry.fade_near;
        let far = self.entry.fade_far;
        if near < far && (self.flags_24 & flags24::FADE_NEAR_FAR) == 0 {
            let dist = (self.world_matrix.w_axis.truncate() - camera.position).length();
            dist < near || dist >= far
        } else {
            false
        }
    }

    /// A fighter whose body is hidden, as in a step vanish (`Mob +0x74 & 1`), keeps its
    /// effects: `MobVfxOwner::IsVisible` asks for other flags, which cutscene-like moves set.
    /// Only its aura goes (`BattleVfxObserver::observe_aura`).
    fn update_visibility(&mut self, camera: &VfxCamera) {
        if self.delay_frames > 0.0 || self.released || self.unseen {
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
            } else {
                ((dist - 1.0) * 0.5).min(1.0)
            };
            if alpha > 0.0 {
                self.alpha = alpha;
            } else {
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
    fn distances_choose_a_version_at_the_start_only() {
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
        assert!(far_lod.visible);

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

        let mut left_behind = near_lod.clone();
        left_behind.update(1.0, None, &test_camera(Vec3::new(0.0, 0.0, -80.0)));
        assert!(left_behind.visible);
        left_behind.update(1.0, None, &test_camera(Vec3::new(0.0, 0.0, -0.9)));
        assert!(!left_behind.visible, "too close to the camera");
    }

    fn owner(position: Vec3, ground_height: f32) -> VfxOwnerState {
        VfxOwnerState {
            world_matrix: Mat4::from_translation(position),
            rotation: Quat::IDENTITY,
            position,
            forward: Vec3::NEG_Z,
            up: Vec3::Y,
            ground_height,
            scale: Vec3::ONE,
            time_scale: 1.0,
            bones: vec![("b_C_Base".into(), Mat4::from_translation(position))],
            bone_offsets: vec![Vec3::new(0.0, 0.25, 0.0)],
        }
    }

    fn attached(entry: SpawnEntry, owner: &VfxOwnerState) -> EffectTransform {
        EffectTransform::new(
            entry,
            Some(1),
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            owner.ground_height,
            Some(owner),
            &test_camera(Vec3::new(0.0, 1.0, -5.0)),
            &mut VfxRng(3),
        )
    }

    #[test]
    fn ground_effect_ends_two_metres_up() {
        let mut entry = spawn_entry(0.0, 0.0, 0);
        entry.attach_type = attach_type::BONE;
        entry.flags20 = flags20::ON_GROUND | flags20::FOLLOW_POSITION;
        let low = attached(entry.clone(), &owner(Vec3::new(0.0, 1.5, 0.0), 0.0));
        assert!(!low.stopped);
        assert_eq!(low.world_matrix.w_axis.y, 0.0);
        let high = attached(entry.clone(), &owner(Vec3::new(0.0, 2.5, 0.0), 0.0));
        assert!(high.stopped && !high.released);
        entry.release_mode = 1;
        assert!(attached(entry, &owner(Vec3::new(0.0, 2.5, 0.0), 0.0)).released);
    }

    #[test]
    fn waiting_effect_keeps_following() {
        let mut entry = spawn_entry(0.0, 0.0, 0);
        entry.attach_type = attach_type::BONE;
        entry.bone_name = Some("b_C_Base".into());
        entry.flags20 = flags20::FOLLOW_POSITION;
        entry.delay_frames = 2;
        let mut fx = attached(entry, &owner(Vec3::ZERO, 0.0));
        assert!(!fx.visible);
        let cam = test_camera(Vec3::new(0.0, 1.0, -5.0));
        let moved = owner(Vec3::X, 0.0);
        assert_eq!(fx.update(1.0, Some(&moved), &cam), 0.0);
        assert_eq!(fx.world_matrix.w_axis.x, 1.0);
        assert_eq!(fx.update(1.0, Some(&moved), &cam), 1.0);
        assert!(fx.visible);
    }

    #[test]
    fn an_unseen_effect_goes_on() {
        let cam = test_camera(Vec3::new(0.0, 1.0, -5.0));
        let mut entry = spawn_entry(0.0, 0.0, flags24::LOOP);
        entry.attach_type = attach_type::BONE;
        entry.flags20 = flags20::FOLLOW_POSITION;
        let mut fx = attached(entry, &owner(Vec3::ZERO, 0.0));
        fx.set_unseen(true);
        assert_eq!(fx.update(1.0, Some(&owner(Vec3::X, 0.0)), &cam), 1.0);
        assert!(!fx.visible && !fx.stopped);
        assert_eq!(fx.world_matrix.w_axis.x, 1.0);
        fx.set_unseen(false);
        fx.update(1.0, Some(&owner(Vec3::X, 0.0)), &cam);
        assert!(fx.visible);
    }

    #[test]
    fn lost_owner_lets_the_effect_play_out() {
        let mut entry = spawn_entry(0.0, 0.0, flags24::LOOP);
        entry.attach_type = attach_type::BONE;
        entry.flags20 = flags20::FOLLOW_POSITION;
        let mut fx = attached(entry, &owner(Vec3::ZERO, 0.0));
        fx.update(1.0, None, &test_camera(Vec3::new(0.0, 1.0, -5.0)));
        assert!(fx.stopped && !fx.released && fx.owner_id.is_none());
        assert_eq!(fx.flags_24 & flags24::LOOP, 0);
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

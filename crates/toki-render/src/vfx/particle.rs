//! `#EMP` particle runtime (`xgcore/Eva/EmParticle.cpp`, `EmParticleNode1.cpp`,
//! `EmParticleNode2.cpp`, `EmParticleTexture.cpp`, `DBXV2/Game/Vfx/Particle.cpp`).

use std::sync::Arc;

use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use toki_formats::emp::{
    EmpFile, EmpNode, EmpTexture, EmpTextureMode, node_flags, node_kind, tex_flags,
};

use crate::vfx::VfxVertex;
use crate::vfx::effect::{EffectTransform, VfxCamera, VfxRng};

const DEG_TO_RAD: f32 = std::f32::consts::PI / 180.0;
const MAX_PARTICLE_NODES: usize = 512;

/// Live UV state of one textured layer (`EmParticleTexture`).
#[derive(Clone)]
struct TextureState {
    rect: [f32; 4], // left, top, right, bottom
    corners: [[f32; 2]; 4],
    time: f32,
    frame: usize,
    looped: bool,
    mirror_x: bool,
    mirror_y: bool,
    turned: bool,
    finished: bool,
}

impl TextureState {
    fn new(data: &EmpTexture, rng: &mut VfxRng) -> Self {
        let mut rect = [0.0f32, 0.0, 1.0, 1.0];
        let mut frame = 0usize;
        let mut finished = false;
        let looped = (data.flags & tex_flags::LOOP) != 0;
        let turned = (data.flags & tex_flags::TURNED) != 0;
        match &data.mode {
            EmpTextureMode::Fixed(r) => {
                rect = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
            }
            EmpTextureMode::Scroll(_) => {}
            EmpTextureMode::Frames(frames) => {
                if frames.is_empty() {
                    finished = true;
                } else {
                    if (data.flags & tex_flags::RANDOM_FRAME) != 0 {
                        frame = (rng.next_u32() as usize) % frames.len();
                        if looped {
                            finished = true;
                        }
                    }
                    let r = frames[frame].rect;
                    rect = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
                }
            }
        }
        let mirror_x = data.mirror_x == 1 || (data.mirror_x == 2 && (rng.next_u32() & 1) != 0);
        let mirror_y = data.mirror_y == 1 || (data.mirror_y == 2 && (rng.next_u32() & 1) != 0);
        if mirror_x {
            rect.swap(0, 2);
        }
        if mirror_y {
            rect.swap(1, 3);
        }
        let mut st = Self {
            rect,
            corners: [[0.0; 2]; 4],
            time: 0.0,
            frame,
            looped,
            mirror_x,
            mirror_y,
            turned,
            finished,
        };
        st.update_corners();
        st
    }

    fn update(&mut self, data: &EmpTexture, step: f32, rng: &mut VfxRng) {
        match &data.mode {
            EmpTextureMode::Fixed(_) => {}
            EmpTextureMode::Scroll(spd) => {
                let mut x = step * spd[0];
                let mut y = step * spd[1];
                if self.turned {
                    std::mem::swap(&mut x, &mut y);
                }
                if self.mirror_x {
                    x = -x;
                }
                if self.mirror_y {
                    y = -y;
                }
                self.rect[0] += x;
                self.rect[2] += x;
                if self.rect[0] > 1.0 && self.rect[2] > 1.0 {
                    self.rect[0] -= 1.0;
                    self.rect[2] -= 1.0;
                } else if self.rect[0] < -1.0 && self.rect[2] < -1.0 {
                    self.rect[0] += 1.0;
                    self.rect[2] += 1.0;
                }
                self.rect[1] += y;
                self.rect[3] += y;
                if self.rect[1] > 1.0 && self.rect[3] > 1.0 {
                    self.rect[1] -= 1.0;
                    self.rect[3] -= 1.0;
                } else if self.rect[1] < -1.0 && self.rect[3] < -1.0 {
                    self.rect[1] += 1.0;
                    self.rect[3] += 1.0;
                }
                self.update_corners();
            }
            EmpTextureMode::Frames(frames) => {
                if self.finished || frames.is_empty() {
                    return;
                }
                self.time += step;
                let dur = frames[self.frame].duration.max(1) as f32;
                if self.time < dur {
                    return;
                }
                while self.time >= dur {
                    self.time -= dur;
                    if (data.flags & tex_flags::RANDOM_FRAME) != 0 {
                        self.frame = (rng.next_u32() as usize) % frames.len();
                    } else {
                        self.frame += 1;
                        if self.frame >= frames.len() {
                            if self.looped {
                                self.frame = 0;
                            } else {
                                self.frame = frames.len() - 1;
                                self.finished = true;
                                break;
                            }
                        }
                    }
                }
                let r = frames[self.frame].rect;
                self.rect = [r[0], r[1], r[0] + r[2], r[1] + r[3]];
                if self.mirror_x {
                    self.rect.swap(0, 2);
                }
                if self.mirror_y {
                    self.rect.swap(1, 3);
                }
                self.update_corners();
            }
        }
    }

    fn update_corners(&mut self) {
        self.corners = [
            [self.rect[0], self.rect[1]],
            [self.rect[2], self.rect[1]],
            [self.rect[0], self.rect[3]],
            [self.rect[2], self.rect[3]],
        ];
        if self.turned {
            self.corners.swap(1, 2);
        }
    }
}

/// Path into an [`EmpFile`] node tree (indices at each depth).
#[derive(Clone)]
struct NodePath(Vec<usize>);

impl NodePath {
    fn resolve<'a>(&self, emp: &'a EmpFile) -> Option<&'a EmpNode> {
        let mut list = emp.roots.as_slice();
        let mut cur = None;
        for &idx in &self.0 {
            let n = list.get(idx)?;
            cur = Some(n);
            list = n.children.as_slice();
        }
        cur
    }
}

struct LiveNode {
    path: NodePath,
    /// Snapshot of world matrix when spawned (used for unattached children).
    world_matrix: Mat4,
    time: f32,
    life: f32,
    emit_timer: f32,
    emit_budget: usize,
    emitted_total: usize,
    looped: bool,
    finished: bool,
    local_pos: Vec3,
    position: Vec3,
    /// Recent world-space positions for `0x203` stripe/trail nodes.
    trail: Vec<Vec3>,
    velocity: Vec3,
    rotation_deg: Vec3,
    rot_offset_deg: Vec3,
    size: Vec3,
    size_offset: Vec3,
    color: Vec4,
    color_offset: Vec4,
    color2: Vec4,
    emit_params: Vec3,
    spin_angle: f32,
    spin_speed: f32,
    spin_speed_offset: f32,
    spin_reverse: bool,
    axis: Vec3,
    textures: Vec<TextureState>,
}

impl LiveNode {
    fn spawn(
        emp: &EmpFile,
        path: NodePath,
        parent_pos: Vec3,
        parent_vel: Vec3,
        world_matrix: Mat4,
        rng: &mut VfxRng,
    ) -> Option<Self> {
        let data = path.resolve(emp)?;
        let life = (data.life.max(1) as f32) + rng.next_f32() * (data.life_random.max(0) as f32);
        let delay = (data.delay as f32) + rng.next_f32() * (data.delay_random as f32);
        let pos_offset = Vec3::new(
            rng.next_f32() * data.position_range[0],
            rng.next_f32() * data.position_range[1],
            rng.next_f32() * data.position_range[2],
        );
        let local_pos = Vec3::new(data.position[0], data.position[1], data.position[2]);
        let position = parent_pos + local_pos + pos_offset;

        let rot_offset_deg = Vec3::new(
            rng.next_f32() * data.rotation_range[0],
            rng.next_f32() * data.rotation_range[1],
            rng.next_f32() * data.rotation_range[2],
        );
        let rotation_deg = Vec3::new(data.rotation[0], data.rotation[1], data.rotation[2]);

        let sx = data.size_x;
        let (sy, sz) = if (data.node_flags & node_flags::SIZES) != 0 {
            (data.size_y, data.size_z)
        } else {
            (sx, sx)
        };
        let rx = data.size_x_range;
        let (ry, rz) = if (data.node_flags & node_flags::SIZE_RANGES) != 0 {
            (data.size_y_range, data.size_z_range)
        } else {
            (rx, rx)
        };
        let (ax, ay, az) = match data.node_flags & node_flags::SAME_MASK {
            m if m == node_flags::SAME_MASK => {
                let r = rng.next_f32();
                (r, r, r)
            }
            m if m == (node_flags::SAME_Y | node_flags::SAME_Z) => {
                let r = rng.next_f32();
                (rng.next_f32(), r, r)
            }
            m if m == (node_flags::SAME_X | node_flags::SAME_Z) => {
                let r = rng.next_f32();
                (r, r, rng.next_f32())
            }
            m if m == (node_flags::SAME_X | node_flags::SAME_Y) => {
                let r = rng.next_f32();
                (r, rng.next_f32(), r)
            }
            _ => (rng.next_f32(), rng.next_f32(), rng.next_f32()),
        };
        let size_offset = Vec3::new(rx * ax, ry * ay, rz * az);

        let color = Vec4::from(data.color).max(Vec4::ZERO);
        let color_offset = Vec4::new(
            rng.next_f32() * data.color_range[0],
            rng.next_f32() * data.color_range[1],
            rng.next_f32() * data.color_range[2],
            rng.next_f32() * data.color_range[3],
        );
        let color2 = if (data.node_flags & node_flags::COLOR2) != 0 {
            Vec4::from(data.color2).max(Vec4::ZERO)
        } else {
            color
        };

        let mut spin_angle = data.angle + rng.next_f32() * data.angle_range;
        let spin_speed = data.angle_speed;
        let spin_speed_offset = rng.next_f32() * data.angle_speed_range;
        let spin_reverse =
            (data.node_flags & node_flags::BOTH_WAYS) != 0 && (rng.next_u32() & 1) != 0;
        if spin_reverse {
            spin_angle = -spin_angle;
        }

        let axis = if (data.node_flags & node_flags::RANDOM_AXIS) != 0 {
            let a = Vec3::new(
                rng.next_f32() * 2.0 - 1.0,
                rng.next_f32() * 2.0 - 1.0,
                rng.next_f32() * 2.0 - 1.0,
            );
            a.normalize_or(Vec3::Z)
        } else {
            Vec3::new(data.axis[0], data.axis[1], data.axis[2]).normalize_or(Vec3::Z)
        };

        let emit_params = Vec3::new(data.emit[0].0, data.emit[1].0, data.emit[2].0);
        let emit_budget = ((data.amount.max(0) as f32)
            + rng.next_f32() * (data.amount_random.max(0) as f32))
            .round() as usize;

        let textures = data
            .textures
            .iter()
            .map(|t| TextureState::new(t, rng))
            .collect();

        let mut trail = Vec::new();
        if data.kind == node_kind::RIBBON_203 {
            trail.push(world_matrix.transform_point3(position));
        }

        Some(Self {
            path,
            world_matrix,
            time: -delay,
            life,
            emit_timer: 0.0,
            emit_budget,
            emitted_total: 0,
            looped: (data.node_flags & node_flags::LOOP) != 0,
            finished: false,
            local_pos,
            position,
            trail,
            velocity: parent_vel,
            rotation_deg,
            rot_offset_deg,
            size: Vec3::new(sx, sy, sz),
            size_offset,
            color,
            color_offset,
            color2,
            emit_params,
            spin_angle,
            spin_speed,
            spin_speed_offset,
            spin_reverse,
            axis,
            textures,
        })
    }
}

/// One live `#EMP` particle effect instance (`XG::Game::Vfx::Particle`).
pub struct ParticleInstance {
    pub effect_id: u32,
    pub package_key: (i16, i32),
    pub resource_index: usize,
    pub transform: EffectTransform,
    pub emp: Arc<EmpFile>,
    nodes: Vec<LiveNode>,
    rng: VfxRng,
    pub finished: bool,
}

impl ParticleInstance {
    pub fn new(
        effect_id: u32,
        package_key: (i16, i32),
        resource_index: usize,
        transform: EffectTransform,
        emp: Arc<EmpFile>,
        seed: u32,
    ) -> Self {
        let mut rng = VfxRng(seed);
        let mut nodes = Vec::new();
        for ri in 0..emp.roots.len() {
            if let Some(n) = LiveNode::spawn(
                &emp,
                NodePath(vec![ri]),
                Vec3::ZERO,
                Vec3::ZERO,
                transform.world_matrix,
                &mut rng,
            ) {
                nodes.push(n);
            }
        }
        Self {
            effect_id,
            package_key,
            resource_index,
            transform,
            emp,
            nodes,
            rng,
            finished: false,
        }
    }

    pub fn stop(&mut self) {
        self.transform.stop();
        for n in &mut self.nodes {
            n.looped = false;
        }
    }

    pub fn update(&mut self, step: f32) {
        if self.transform.released {
            self.finished = true;
            return;
        }
        if step <= 0.0 {
            return;
        }
        if self.transform.stopped {
            for n in &mut self.nodes {
                n.looped = false;
            }
        }
        let dt_sec = step / 60.0;
        let cur_world = self.transform.world_matrix;
        let follow = (self.transform.flags_a4 & toki_formats::eepk::flags20::UPDATE_MATRIX) != 0
            || (self.transform.flags_a4 & toki_formats::eepk::flags20::FOLLOW_POSITION) != 0;

        let existing_len = self.nodes.len();
        let mut spawned = Vec::new();
        for node in &mut self.nodes {
            if follow {
                node.world_matrix = cur_world;
            }
            let prev_time = node.time;
            node.time += step;
            if node.time <= 0.0 {
                continue;
            }
            let mut retire_after = false;
            if node.time >= node.life {
                if node.looped {
                    node.time -= node.life;
                    node.emitted_total = 0;
                } else if prev_time <= 0.0 {
                    // Single-frame (`life == 1`) container nodes emit once before retiring.
                    retire_after = true;
                } else {
                    node.finished = true;
                    continue;
                }
            }
            let Some(data) = node.path.resolve(&self.emp) else {
                node.finished = true;
                continue;
            };
            let pct = if node.life > 1.0 {
                (node.time / (node.life - 1.0) * 100.0).clamp(0.0, 100.0)
            } else {
                100.0
            };

            let prev_local = node.local_pos;
            // Apply node animation tracks (`EmParticleNode2::Animate`):
            // param 0 = local_pos, 1 = rotation (w = spin_speed), 2 = size/emit, 3 = color, 4 = color2
            for track in &data.animation.tracks {
                let Some(val) = track.evaluate(pct) else {
                    continue;
                };
                let c = track.component as usize;
                match track.parameter {
                    0 if c < 3 => node.local_pos[c] = val,
                    1 if c < 3 => node.rotation_deg[c] = val,
                    1 if c == 3 => node.spin_speed = val,
                    2 if c < 3 => {
                        if (data.kind & node_kind::FLAG_TEXTURE) != 0 {
                            node.size[c] = val;
                        } else {
                            node.emit_params[c] = val;
                        }
                    }
                    3 if c < 4 => node.color[c] = val.max(0.0),
                    4 if c < 4 => node.color2[c] = val.max(0.0),
                    _ => {}
                }
            }
            if (data.kind & node_kind::FLAG_TEXTURE) != 0 {
                if (data.node_flags & node_flags::SIZES) == 0 {
                    node.size.y = node.size.x;
                    node.size.z = node.size.x;
                }
                if (data.node_flags & node_flags::COLOR2) == 0 {
                    node.color2 = node.color;
                }
            }

            // Apply modifier animations (`EmParticleAnimation::Apply`).
            for modi in &data.modifiers {
                let mut v0 = Vec4::ZERO;
                let mut v1 = Vec4::ZERO;
                let mut v2 = Vec4::ZERO;
                for track in &modi.tracks {
                    if let Some(val) = track.evaluate(pct) {
                        let c = track.component as usize;
                        if track.parameter == 0 && c < 4 {
                            v0[c] = val;
                        } else if track.parameter == 1 && c < 4 {
                            v1[c] = val;
                        } else if track.parameter == 2 && c < 4 {
                            v2[c] = val;
                        }
                    }
                }
                match modi.kind {
                    1 => node.position += v0.truncate() * dt_sec,
                    2 => node.velocity += v0.truncate() * dt_sec,
                    3 | 11 => {
                        // Drag (`Btl_CrgKzs` slash brake, `Btl_SmashHit` stripe drag).
                        let drag = (1.0 - v0.x * dt_sec).clamp(0.0, 1.0);
                        node.velocity *= drag;
                    }
                    4 => node.velocity.y -= v0.x * dt_sec,
                    5 => {
                        // Directional acceleration / gravity (`v0` = dir, `v1.x` = magnitude).
                        let dir = v0.truncate().normalize_or(Vec3::ZERO);
                        node.velocity += dir * (v1.x * dt_sec);
                    }
                    7 => {
                        // Speed acceleration / deceleration along velocity (`v1.x`).
                        let spd = node.velocity.length();
                        if spd > 1e-5 {
                            let next = (spd + v1.x * dt_sec).max(0.0);
                            node.velocity *= next / spd;
                        }
                    }
                    9 => {
                        // Wave / turbulence (`v1` amplitude, `v2.y` angular frequency).
                        let freq = v2.y.max(1.0);
                        let phase = node.time * 0.15 * freq;
                        let amp = v1.truncate() * (0.25 * dt_sec);
                        node.position += Vec3::new(
                            phase.sin() * amp.x,
                            (phase * 1.3).cos() * amp.y,
                            (phase * 0.7).sin() * amp.z,
                        );
                    }
                    _ => {
                        if v1.x != 0.0 {
                            node.position +=
                                v0.truncate().normalize_or(Vec3::ZERO) * (v1.x * dt_sec);
                        }
                    }
                }
            }

            node.position += (node.local_pos - prev_local) + node.velocity * dt_sec;
            if data.kind == node_kind::RIBBON_203 {
                let wp = node.world_matrix.transform_point3(node.position);
                if node
                    .trail
                    .last()
                    .is_none_or(|&p| (p - wp).length_squared() > 1e-6)
                {
                    node.trail.push(wp);
                    if node.trail.len() > 16 {
                        node.trail.remove(0);
                    }
                }
            }

            // Spin update (`EmParticleSpin::Update`)
            let delta_angle = if node.spin_reverse {
                step * (-node.spin_speed - node.spin_speed_offset)
            } else {
                step * (node.spin_speed + node.spin_speed_offset)
            };
            node.spin_angle += delta_angle;

            // Texture UV update
            for (tex_st, tex_data) in node.textures.iter_mut().zip(&data.textures) {
                tex_st.update(tex_data, step, &mut self.rng);
            }

            // Emit child nodes when this node has children (empty or emitter `0x100..0x104`).
            if !data.children.is_empty() && existing_len + spawned.len() < MAX_PARTICLE_NODES {
                let burst_count = compute_emit_count(data, node, step, &mut self.rng);
                for _ in 0..burst_count {
                    if existing_len + spawned.len() >= MAX_PARTICLE_NODES {
                        break;
                    }
                    let (spawn_off, spawn_vel) = sample_emitter_shape(data, node, &mut self.rng);
                    for ci in 0..data.children.len() {
                        let mut child_path = node.path.0.clone();
                        child_path.push(ci);
                        if let Some(child) = LiveNode::spawn(
                            &self.emp,
                            NodePath(child_path),
                            node.position + spawn_off,
                            spawn_vel,
                            node.world_matrix,
                            &mut self.rng,
                        ) {
                            spawned.push(child);
                        }
                    }
                }
            }
            if retire_after {
                node.finished = true;
            }
        }

        self.nodes.retain(|n| !n.finished);
        self.nodes.extend(spawned);
        self.finished = self.nodes.is_empty();
    }

    /// Builds `VfxVertex` draw batches grouped by `(material_index, texture_index)`.
    pub fn build_batches(&self, camera: &VfxCamera) -> Vec<ParticleDrawBatch> {
        if !self.transform.visible || self.finished {
            return Vec::new();
        }
        let mut batches: Vec<ParticleDrawBatch> = Vec::new();
        let alpha_scale = self.transform.alpha;

        for node in &self.nodes {
            if node.time < 0.0 || node.finished {
                continue;
            }
            let Some(data) = node.path.resolve(&self.emp) else {
                continue;
            };
            if (data.kind & node_kind::FLAG_TEXTURE) == 0
                || (data.node_flags & node_flags::HIDDEN) != 0
            {
                continue;
            }

            let mat_idx = data.material_index;
            let tex_idx = data.textures.first().map(|t| t.texture_index);
            let tex_idx2 = data.textures.get(1).map(|t| t.texture_index);
            let order = data.batch_order;

            let corners = node.textures.first().map(|t| t.corners).unwrap_or([
                [0.0, 0.0],
                [1.0, 0.0],
                [0.0, 1.0],
                [1.0, 1.0],
            ]);
            let corners2 = node.textures.get(1).map(|t| t.corners).unwrap_or(corners);

            let raw_size = node.size + node.size_offset;
            let size = raw_size.max(Vec3::splat(0.0001));
            let col = ((node.color + node.color_offset) * Vec4::new(1.0, 1.0, 1.0, alpha_scale))
                .clamp(Vec4::ZERO, Vec4::splat(8.0));
            let col2 = ((node.color2 + node.color_offset) * Vec4::new(1.0, 1.0, 1.0, alpha_scale))
                .clamp(Vec4::ZERO, Vec4::splat(8.0));

            let world_pos = node.world_matrix.transform_point3(node.position);
            let world_scale = Vec3::new(
                node.world_matrix.x_axis.truncate().length(),
                node.world_matrix.y_axis.truncate().length(),
                node.world_matrix.z_axis.truncate().length(),
            );
            let eff_size = size * world_scale;
            let raw_eff_size = raw_size * world_scale;

            let batch = if let Some(b) = batches.iter_mut().find(|b| {
                b.material_index == mat_idx
                    && b.texture_index == tex_idx
                    && b.texture_index2 == tex_idx2
                    && b.order == order
            }) {
                b
            } else {
                batches.push(ParticleDrawBatch {
                    order,
                    material_index: mat_idx,
                    texture_index: tex_idx,
                    texture_index2: tex_idx2,
                    vertices: Vec::new(),
                    indices: Vec::new(),
                });
                batches.last_mut().unwrap()
            };

            match data.kind {
                node_kind::BILLBOARD => {
                    let (s, c) = (node.spin_angle * DEG_TO_RAD).sin_cos();
                    let rx = (camera.right * c + camera.up * s) * (eff_size.x * 0.5);
                    let ry = (-camera.right * s + camera.up * c) * (eff_size.y * 0.5);
                    let n = -camera.forward;
                    push_quad(batch, world_pos, rx, ry, n, corners, corners2, col, col2);
                }
                node_kind::DIRECTIONAL => {
                    let vel_world = node.world_matrix.transform_vector3(node.velocity);
                    let up = if vel_world.length_squared() > 1e-6 {
                        vel_world.normalize()
                    } else {
                        node.world_matrix.y_axis.truncate().normalize_or(Vec3::Y)
                    };
                    let view = (camera.position - world_pos).normalize_or(Vec3::Z);
                    let right = up.cross(view).normalize_or(camera.right);
                    let rx = right * (eff_size.x * 0.5);
                    let ry = up * (eff_size.y * 0.5);
                    push_quad(batch, world_pos, rx, ry, view, corners, corners2, col, col2);
                }
                node_kind::AXIS_QUAD => {
                    let r = (node.rotation_deg + node.rot_offset_deg) * DEG_TO_RAD;
                    let mut q = Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x);
                    if node.axis.length_squared() > 1e-6 {
                        q = Quat::from_axis_angle(
                            node.axis.normalize(),
                            node.spin_angle * DEG_TO_RAD,
                        ) * q;
                    }
                    let wm = node.world_matrix * Mat4::from_quat(q);
                    let rx = wm.x_axis.truncate().normalize_or(Vec3::X) * (eff_size.x * 0.5);
                    let ry = wm.y_axis.truncate().normalize_or(Vec3::Y) * (eff_size.y * 0.5);
                    let n = wm.z_axis.truncate().normalize_or(Vec3::Z);
                    push_quad(batch, world_pos, rx, ry, n, corners, corners2, col, col2);
                }
                node_kind::RIBBON_203 => {
                    // `0x203`: camera-facing ribbon along recent trail positions.
                    let half_w = eff_size.x * 0.5;
                    if node.trail.len() >= 2 {
                        let n_pts = node.trail.len();
                        let base = batch.vertices.len() as u32;
                        for (i, &pt) in node.trail.iter().enumerate() {
                            let frac = i as f32 / (n_pts - 1) as f32;
                            let dir = if i + 1 < n_pts {
                                (node.trail[i + 1] - pt).normalize_or(Vec3::Y)
                            } else {
                                (pt - node.trail[i - 1]).normalize_or(Vec3::Y)
                            };
                            let view = (camera.position - pt).normalize_or(Vec3::Z);
                            let side = dir.cross(view).normalize_or(camera.right) * half_w;
                            let v = corners[0][1] + (corners[2][1] - corners[0][1]) * (1.0 - frac);
                            let v2 =
                                corners2[0][1] + (corners2[2][1] - corners2[0][1]) * (1.0 - frac);
                            let c = col2.lerp(col, frac);
                            batch.vertices.push(VfxVertex {
                                position: (pt - side).to_array(),
                                normal: view.to_array(),
                                tangent: dir.to_array(),
                                uv0: [corners[0][0], v],
                                uv1: [corners2[0][0], v2],
                                color: c.to_array(),
                            });
                            batch.vertices.push(VfxVertex {
                                position: (pt + side).to_array(),
                                normal: view.to_array(),
                                tangent: dir.to_array(),
                                uv0: [corners[1][0], v],
                                uv1: [corners2[1][0], v2],
                                color: c.to_array(),
                            });
                        }
                        for i in 0..(n_pts - 1) as u32 {
                            let k = base + i * 2;
                            batch.indices.extend_from_slice(&[
                                k,
                                k + 1,
                                k + 2,
                                k + 2,
                                k + 1,
                                k + 3,
                            ]);
                        }
                    } else {
                        let vel_world = node.world_matrix.transform_vector3(node.velocity);
                        let up = if vel_world.length_squared() > 1e-6 {
                            vel_world.normalize()
                        } else {
                            camera.up
                        };
                        let view = (camera.position - world_pos).normalize_or(Vec3::Z);
                        let right = up.cross(view).normalize_or(camera.right);
                        push_quad(
                            batch,
                            world_pos,
                            right * half_w,
                            up * (eff_size.y.max(half_w) * 0.5),
                            view,
                            corners,
                            corners2,
                            col,
                            col2,
                        );
                    }
                }
                node_kind::CONE => {
                    // `EmParticleNode205`: ring/cone swept around local +Z axis
                    // (`EmParticleNode205::Update` spins around `vZ`).
                    let segs = data.segment_count.clamp(3, 64) as usize;
                    let r = (node.rotation_deg + node.rot_offset_deg) * DEG_TO_RAD;
                    let q = Quat::from_rotation_z(node.spin_angle * DEG_TO_RAD)
                        * Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x);
                    let wm = node.world_matrix * Mat4::from_quat(q);
                    let ax = wm.x_axis.truncate().normalize_or(Vec3::X);
                    let ay = wm.y_axis.truncate().normalize_or(Vec3::Y);
                    let az = wm.z_axis.truncate().normalize_or(Vec3::Z);
                    // `size.x` = outer diameter, `size.y` = depth along +Z,
                    // `size.z` = inner diameter (when negative, inset from outer radius).
                    let r_outer = (raw_eff_size.x.abs() * 0.5).max(0.001);
                    let r_inner = if raw_eff_size.z < 0.0 {
                        (r_outer + raw_eff_size.z * 0.5).max(0.0)
                    } else {
                        raw_eff_size.z * 0.5
                    };
                    let half_depth = raw_eff_size.y * 0.5;
                    let base = batch.vertices.len() as u32;
                    for i in 0..=segs {
                        let frac = i as f32 / segs as f32;
                        let ang = frac * std::f32::consts::TAU;
                        let (sa, ca) = ang.sin_cos();
                        let radial = ax * ca + ay * sa;
                        let u = corners[0][0] + (corners[1][0] - corners[0][0]) * frac;
                        let u2 = corners2[0][0] + (corners2[1][0] - corners2[0][0]) * frac;
                        batch.vertices.push(VfxVertex {
                            position: (world_pos + radial * r_outer + az * half_depth).to_array(),
                            normal: az.to_array(),
                            tangent: radial.to_array(),
                            uv0: [u, corners[0][1]],
                            uv1: [u2, corners2[0][1]],
                            color: col.to_array(),
                        });
                        batch.vertices.push(VfxVertex {
                            position: (world_pos + radial * r_inner - az * half_depth).to_array(),
                            normal: az.to_array(),
                            tangent: radial.to_array(),
                            uv0: [u, corners[2][1]],
                            uv1: [u2, corners2[2][1]],
                            color: col2.to_array(),
                        });
                    }
                    for i in 0..segs as u32 {
                        let k = base + i * 2;
                        batch
                            .indices
                            .extend_from_slice(&[k, k + 1, k + 2, k + 2, k + 1, k + 3]);
                    }
                }
                node_kind::MESH => {
                    if let Some(mesh) = &data.mesh {
                        let r = (node.rotation_deg + node.rot_offset_deg) * DEG_TO_RAD;
                        let mut q = Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x);
                        if node.axis.length_squared() > 1e-6 {
                            q = Quat::from_axis_angle(
                                node.axis.normalize(),
                                node.spin_angle * DEG_TO_RAD,
                            ) * q;
                        }
                        let wm = Mat4::from_translation(world_pos)
                            * Mat4::from_quat(q)
                            * Mat4::from_scale(eff_size);
                        for part in &mesh.parts {
                            if part.vertices.len() < 3 {
                                continue;
                            }
                            let base = batch.vertices.len() as u32;
                            for (p, uv) in part.vertices.iter().zip(&part.uvs) {
                                batch.vertices.push(VfxVertex {
                                    position: wm.transform_point3(Vec3::from(*p)).to_array(),
                                    normal: [0.0, 1.0, 0.0],
                                    tangent: [1.0, 0.0, 0.0],
                                    uv0: *uv,
                                    uv1: *uv,
                                    color: col.to_array(),
                                });
                            }
                            for tri in part.indices.as_chunks::<3>().0 {
                                batch.indices.extend_from_slice(&[
                                    base + tri[0] as u32,
                                    base + tri[1] as u32,
                                    base + tri[2] as u32,
                                ]);
                            }
                        }
                    }
                }
                _ => {
                    // Fallback billboard for `0x203` or unknown textured types.
                    let rx = camera.right * (eff_size.x * 0.5);
                    let ry = camera.up * (eff_size.y * 0.5);
                    push_quad(
                        batch,
                        world_pos,
                        rx,
                        ry,
                        -camera.forward,
                        corners,
                        corners2,
                        col,
                        col2,
                    );
                }
            }
        }

        batches.sort_by_key(|b| b.order);
        batches
    }
}

pub struct ParticleDrawBatch {
    pub order: u32,
    pub material_index: i16,
    pub texture_index: Option<u8>,
    pub texture_index2: Option<u8>,
    pub vertices: Vec<VfxVertex>,
    pub indices: Vec<u32>,
}

#[allow(clippy::too_many_arguments)]
fn push_quad(
    batch: &mut ParticleDrawBatch,
    center: Vec3,
    rx: Vec3,
    ry: Vec3,
    normal: Vec3,
    uv0: [[f32; 2]; 4],
    uv1: [[f32; 2]; 4],
    c_top: Vec4,
    c_bot: Vec4,
) {
    let base = batch.vertices.len() as u32;
    let tan = rx.normalize_or(Vec3::X).to_array();
    let n = normal.to_array();
    let pts = [
        (center - rx + ry, uv0[0], uv1[0], c_top),
        (center + rx + ry, uv0[1], uv1[1], c_top),
        (center - rx - ry, uv0[2], uv1[2], c_bot),
        (center + rx - ry, uv0[3], uv1[3], c_bot),
    ];
    for (p, u0, u1, c) in pts {
        batch.vertices.push(VfxVertex {
            position: p.to_array(),
            normal: n,
            tangent: tan,
            uv0: u0,
            uv1: u1,
            color: c.to_array(),
        });
    }
    batch
        .indices
        .extend_from_slice(&[base, base + 1, base + 2, base + 2, base + 1, base + 3]);
}

fn compute_emit_count(data: &EmpNode, node: &mut LiveNode, step: f32, rng: &mut VfxRng) -> usize {
    if data.interval == 0 && data.interval_random == 0 {
        // Total-budget emission over the emitter's active life (for `life <= 2`
        // this emits the full `amount` on tick 1; for `life > 2` like `Btl_CrgKzs`
        // `directional_2`, it distributes `amount` across the emitter's lifetime
        // without stacking 15-20 overlapping copies).
        let budget = node.emit_budget.clamp(1, 32);
        let active_frames = (node.life - 1.0).max(1.0);
        let progress = (node.time / active_frames).clamp(0.0, 1.0);
        let target = ((progress * budget as f32).ceil() as usize)
            .max(1)
            .min(budget);
        let count = target.saturating_sub(node.emitted_total);
        node.emitted_total += count;
        return count;
    }
    node.emit_timer -= step;
    if node.emit_timer <= 0.0 {
        let amount = (data.amount.max(0) as f32
            + rng.next_f32() * (data.amount_random.max(0) as f32))
            .round() as usize;
        let iv = (data.interval as f32) + rng.next_f32() * (data.interval_random as f32);
        node.emit_timer += iv.max(1.0);
        amount.clamp(1, 24)
    } else {
        0
    }
}

fn sample_emitter_shape(data: &EmpNode, node: &LiveNode, rng: &mut VfxRng) -> (Vec3, Vec3) {
    let r = (node.rotation_deg + node.rot_offset_deg) * DEG_TO_RAD;
    let rot = Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x);
    // Roll emit parameter ranges independently per emitted child.
    let p = Vec3::new(
        node.emit_params.x + rng.next_f32() * data.emit[0].1,
        node.emit_params.y + rng.next_f32() * data.emit[1].1,
        node.emit_params.z + rng.next_f32() * data.emit[2].1,
    );
    match data.kind {
        node_kind::EMITTER_0 => {
            // `0x100` (`directional`): filled cone around local +Y with half-angle `p.z` (deg).
            let theta = rng.next_f32() * std::f32::consts::TAU;
            let spread = p.z.abs().min(180.0) * 0.5 * DEG_TO_RAD * rng.next_f32();
            let dir = Vec3::new(
                spread.sin() * theta.cos(),
                spread.cos(),
                spread.sin() * theta.sin(),
            );
            (rot * (dir * (p.x * 0.5)), rot * (dir * p.y))
        }
        node_kind::EMITTER_1 => {
            // `0x101` (`omni`): spherical radial burst.
            let theta = rng.next_f32() * std::f32::consts::TAU;
            let phi = (rng.next_f32() * 2.0 - 1.0).acos();
            let dir = Vec3::new(phi.sin() * theta.cos(), phi.cos(), phi.sin() * theta.sin());
            (rot * (dir * p.x), rot * (dir * p.y))
        }
        node_kind::EMITTER_2 => {
            // `0x102` (`edge`): cone-surface / cylinder-edge emitter around local +Y
            // with cone tilt angle `p.z` (deg) from +Y (`0°` = beam/cylinder along +Y,
            // `90°` = radial ring in XZ).
            let theta = rng.next_f32() * std::f32::consts::TAU;
            let cone = p.z.abs().min(180.0) * DEG_TO_RAD;
            let vel_dir = Vec3::new(
                cone.sin() * theta.cos(),
                cone.cos(),
                cone.sin() * theta.sin(),
            );
            let spawn_local = if cone < 0.05 {
                let ring_dir = Vec3::new(theta.cos(), 0.0, theta.sin());
                let ring_r = (p.x.abs() * 0.35).clamp(0.25, 0.65);
                ring_dir * ring_r + vel_dir * (p.x * 0.5)
            } else {
                vel_dir * (p.x * 0.5)
            };
            (rot * spawn_local, rot * (vel_dir * p.y))
        }
        node_kind::EMITTER_3 => {
            // `0x103`: box volume.
            let off = Vec3::new(
                (rng.next_f32() * 2.0 - 1.0) * p.x,
                (rng.next_f32() * 2.0 - 1.0) * p.y,
                (rng.next_f32() * 2.0 - 1.0) * p.z,
            );
            (rot * off, Vec3::ZERO)
        }
        node_kind::EMITTER_4 => {
            // `0x104`: point emitter with velocity along +Y.
            (Vec3::ZERO, rot * Vec3::new(0.0, p.x, 0.0))
        }
        _ => (Vec3::ZERO, Vec3::ZERO),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::eepk::SpawnEntry;
    use toki_formats::emp::{EmpAnimation, EmpFile, EmpNode};

    fn dummy_node(name: &str, kind: u16, life: i16, interval: u8, amount: i16) -> EmpNode {
        EmpNode {
            name: name.to_owned(),
            node_flags: 0,
            kind,
            life,
            life_random: 0,
            delay: 0,
            delay_random: 0,
            interval,
            interval_random: 0,
            max_particles: 1,
            unk32: 0,
            amount,
            amount_random: 0,
            position: [0.0; 4],
            position_range: [0.0; 4],
            rotation: [0.0; 4],
            rotation_range: [0.0; 4],
            animation: EmpAnimation {
                kind: 0,
                flags: 0,
                tracks: Vec::new(),
            },
            modifiers: Vec::new(),
            emit: [(0.0, 0.0); 3],
            batch_order: 0,
            material_index: -1,
            textures: Vec::new(),
            size_x: 1.0,
            size_x_range: 0.0,
            size_z: 1.0,
            size_z_range: 0.0,
            size_y: 1.0,
            size_y_range: 0.0,
            color: [1.0; 4],
            color_range: [0.0; 4],
            color2: [1.0; 4],
            angle: 0.0,
            angle_range: 0.0,
            angle_speed: 0.0,
            angle_speed_range: 0.0,
            axis: [0.0, 0.0, 1.0, 0.0],
            segment_count: 16,
            mesh: None,
            children: Vec::new(),
        }
    }

    fn dummy_transform() -> EffectTransform {
        let cam = VfxCamera::from_view_proj(
            glam::camera::lh::view::look_at_mat4(Vec3::new(0.0, 1.0, -5.0), Vec3::ZERO, Vec3::Y),
            glam::camera::lh::proj::directx::perspective(0.785, 1.0, 0.1, 200.0),
            Vec3::new(0.0, 1.0, -5.0),
        );
        let entry = SpawnEntry {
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
            flags24: 0,
            offset: [0.0; 3],
            rot_x: [0.0; 2],
            rot_y: [0.0; 2],
            rot_z: [0.0; 2],
            scale: [1.0, 1.0],
            fade_near: 0.0,
            fade_far: 0.0,
            loop_start: 0,
            loop_end: 0,
            bone_name: None,
        };
        let mut rng = VfxRng(1);
        EffectTransform::new(
            entry,
            None,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &cam,
            &mut rng,
        )
    }

    #[test]
    fn interval_zero_distributes_budget_without_over_emitting() {
        let mut root = dummy_node("directional_2", node_kind::EMITTER_0, 4, 0, 5);
        root.children
            .push(dummy_node("child", node_kind::BILLBOARD, 20, 0, 1));
        let emp = Arc::new(EmpFile {
            version: 0x92C0,
            flags: 0,
            roots: vec![root],
        });
        let mut inst = ParticleInstance::new(9, (0, 0), 0, dummy_transform(), emp, 123);
        for _ in 0..5 {
            inst.update(1.0);
        }
        // Emitter retired after 4 frames and emitted exactly 5 children (not 15-20).
        assert_eq!(inst.nodes.len(), 5);
    }

    #[test]
    fn life_one_container_emits_before_retiring() {
        let mut root = dummy_node("null", node_kind::EMPTY, 1, 0, 1);
        root.children
            .push(dummy_node("spark", node_kind::BILLBOARD, 10, 0, 1));
        let emp = Arc::new(EmpFile {
            version: 0x92C0,
            flags: 0,
            roots: vec![root],
        });
        let mut inst = ParticleInstance::new(0, (0, 0), 0, dummy_transform(), emp, 99);
        inst.update(1.0);
        assert_eq!(inst.nodes.len(), 1);
        assert_eq!(inst.nodes[0].path.0, vec![0, 0]);
    }

    #[test]
    fn edge_emitter_zero_cone_shoots_along_rotated_y() {
        let mut root = dummy_node("edge", node_kind::EMITTER_2, 10, 1, 1);
        root.rotation = [90.0, 90.0, 0.0, 0.0];
        root.emit = [(0.5, 0.0), (-6.0, 0.0), (0.0, 0.0)];
        let emp = Arc::new(EmpFile {
            version: 0x92C0,
            flags: 0,
            roots: vec![root],
        });
        let mut rng = VfxRng(7);
        let live = LiveNode::spawn(
            &emp,
            NodePath(vec![0]),
            Vec3::ZERO,
            Vec3::ZERO,
            Mat4::IDENTITY,
            &mut rng,
        )
        .unwrap();
        let (_, vel) = sample_emitter_shape(&emp.roots[0], &live, &mut rng);
        // Rotated +Y by [90, 90, 0] is +X; velocity magnitude -6 along +X -> horizontal!
        assert!(
            vel.y.abs() < 1e-4,
            "expected horizontal velocity, got {vel:?}"
        );
        assert!((vel.length() - 6.0).abs() < 1e-4);
    }
}

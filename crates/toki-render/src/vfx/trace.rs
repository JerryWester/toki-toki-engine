//! `#ETR` trace / ribbon runtime (`xgcore/Eva/EmTrace.cpp`, `IEmTraceEngine.cpp`,
//! `EmTraceVertex.cpp`, `DBXV2/Game/Vfx/Trace.cpp`).
//!
//! The nodes of a strip stay in the world unless the entry asks for the effect's matrix
//! (`flags20::UPDATE_MATRIX`). Mirrored strips are left out: `TraceContainer` never asks for them.

use std::sync::Arc;

use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use toki_formats::eepk::flags20;
use toki_formats::emd::TextureAddress;
use toki_formats::etr::{
    EtrAnimation, EtrEmitter, EtrFile, EtrUvMode, anim_flags, emitter_flags, shape_flags,
};

use crate::vfx::VfxVertex;
use crate::vfx::effect::{EffectTransform, VfxCamera, VfxOwnerState};

const DEG_TO_RAD: f32 = std::f32::consts::PI / 180.0;

#[derive(Clone)]
struct TraceElementState {
    anim_idx: usize,
    values: [Vec4; 3],
}

#[derive(Clone)]
struct TraceNode {
    age: f32,
    time: f32,
    position: Vec3,
    direction: Vec3,
    velocity: Vec3,
    matrix: Mat4,
    edges: [Vec3; 2],
    sides: [Vec3; 2],
    tangents: [Vec3; 2],
    /// `[u0, v0, u1, v1]` for each of the 2 edges.
    uvs: [Vec4; 2],
    colors: [Vec4; 2],
    width: f32,
    elements: Vec<TraceElementState>,
}

impl Default for TraceNode {
    fn default() -> Self {
        Self {
            age: 0.0,
            time: 0.0,
            position: Vec3::ZERO,
            direction: Vec3::Y,
            velocity: Vec3::ZERO,
            matrix: Mat4::IDENTITY,
            edges: [Vec3::ZERO; 2],
            sides: [Vec3::Y; 2],
            tangents: [Vec3::Z; 2],
            uvs: [Vec4::new(0.0, 0.0, 1.0, 1.0); 2],
            colors: [Vec4::ONE; 2],
            width: 1.0,
            elements: Vec::new(),
        }
    }
}

struct TraceEmitterState {
    emitter_idx: usize,
    rot_matrix: Mat4,
    time: f32,
    spawn_time: f32,
    uv_time: f32,
    duration: f32,
    active: bool,
    flags: u32,
    /// The bone it follows; without it the strip never starts.
    bone: String,
    has_bone: bool,
    /// The game's ring of nodes, turned so that the newest is first. The ones after `count` are
    /// free but keep their time, velocity and element values for the node that comes next.
    nodes: Vec<TraceNode>,
    count: usize,
}

impl TraceEmitterState {
    fn new(desc: &EtrEmitter, emitter_idx: usize) -> Self {
        // `MatrixFromEuler(x, y, z)` applies Z * Y * X in column-vector order (`EulerRot::ZYX`).
        let rot_matrix = Mat4::from_quat(Quat::from_euler(
            EulerRot::ZYX,
            desc.rotation[2],
            desc.rotation[1],
            desc.rotation[0],
        ));
        let endless = desc.duration < 0;
        let life = desc.node.life.max(0);
        let length = if endless {
            life
        } else if (desc.flags & emitter_flags::HOLD_AGE) != 0 {
            desc.duration.max(life)
        } else {
            desc.duration.min(life)
        };
        let capacity = (length as usize + 3) & !1;
        let node = TraceNode {
            elements: (0..desc.node.elements.len())
                .map(|anim_idx| TraceElementState {
                    anim_idx,
                    values: [Vec4::ZERO; 3],
                })
                .collect(),
            ..TraceNode::default()
        };
        Self {
            emitter_idx,
            rot_matrix,
            time: 0.0,
            spawn_time: 0.0,
            uv_time: 0.0,
            duration: if endless {
                f32::INFINITY
            } else {
                f32::from(desc.duration)
            },
            active: true,
            flags: desc.flags,
            bone: desc.node_name.clone(),
            has_bone: true,
            nodes: vec![node; capacity],
            count: 0,
        }
    }

    fn live(&self) -> &[TraceNode] {
        &self.nodes[..self.count]
    }

    /// `EmTraceEngine::advance`: starts a node when the emitter has moved or waited enough;
    /// the newest one is written again otherwise.
    fn advance(&mut self, desc: &EtrEmitter, position: Vec3) {
        if (self.flags & emitter_flags::SPAWN_BY_DISTANCE) != 0 {
            if self.count > 1
                && (position - self.nodes[1].matrix.w_axis.truncate()).length()
                    < desc.spawn_distance()
            {
                return;
            }
        } else {
            if self.count > 1 && self.time < self.spawn_time {
                return;
            }
            // The game divides by the interval, so a file with 0 would crash it.
            let interval = desc.interval_frames();
            if interval > 0 {
                let since = self.time as i32 - i32::from(desc.start);
                let count = since / i32::from(interval) + 1;
                self.spawn_time = (count * i32::from(interval) + i32::from(desc.start)) as f32;
            }
        }
        self.nodes.rotate_right(1);
        self.count = (self.count + 1).min(self.nodes.len());
    }

    /// `EmTraceEngine::initializeNode`.
    fn initialize_newest(
        &mut self,
        desc: &EtrEmitter,
        matrix: Mat4,
        eye_local: Vec3,
        camera: Option<&VfxCamera>,
    ) {
        let rot = matrix * self.rot_matrix;
        let node = &mut self.nodes[0];
        node.matrix = matrix;
        node.position =
            matrix.w_axis.truncate() + matrix.transform_vector3(Vec3::from(desc.position));
        node.direction = rot.transform_vector3(Vec3::Y);
        if (self.flags & emitter_flags::CAMERA_FACING) != 0
            && let Some(camera) = camera
        {
            face_camera(&mut self.nodes[..self.count], 0, camera);
        }
        let node = &mut self.nodes[0];
        let toward = if camera.is_some() {
            (eye_local - node.position).normalize_or_zero() * desc.camera_offset
        } else {
            Vec3::ZERO
        };
        node.edges = [
            node.position - node.direction * desc.node.width + toward,
            node.position + node.direction * desc.node.width + toward,
        ];
        node.colors = desc.node.colors.map(|c| Vec4::from(c).max(Vec4::ZERO));
        node.width = desc.node.width;
        node.age = 0.0;
    }

    /// `EmTraceEngine::updateAge`.
    fn update_age(&mut self, index: usize, step: f32, life: i16) -> bool {
        let newest_age = self.nodes[0].age;
        let node = &mut self.nodes[index];
        node.time += step;
        if self.active && (self.flags & emitter_flags::HOLD_AGE) != 0 {
            return true;
        }
        if !self.active && (self.flags & emitter_flags::FADE_TOGETHER) != 0 {
            if node.age > newest_age {
                return true;
            }
            node.age = newest_age;
        }
        node.age += step;
        (node.age as i32) < i32::from(life)
    }

    /// `EmTraceEngine::mergeNewest`: drops the newest node when it is almost where the one
    /// before it is.
    fn merge_newest(&mut self) {
        if self.count < 2 || (self.nodes[0].position - self.nodes[1].position).length() >= 0.01 {
            return;
        }
        self.nodes[1] = self.nodes[0].clone();
        self.nodes.rotate_left(1);
        self.count -= 1;
        self.spawn_time = self.time;
    }

    fn is_visible(&self) -> bool {
        (self.flags & emitter_flags::HIDDEN) == 0
    }
}

/// One live `#ETR` trace instance (`XG::Game::Vfx::Trace`).
pub struct TraceInstance {
    pub effect_id: u32,
    pub package_key: (i16, i32),
    pub resource_index: usize,
    pub transform: EffectTransform,
    pub etr: Arc<EtrFile>,
    emitters: Vec<TraceEmitterState>,
    /// Whether the emitters have looked for their bones and started, as they do when the game
    /// makes the trace.
    started: bool,
    elapsed: f32,
    max_duration: f32,
    pub finished: bool,
}

impl TraceInstance {
    pub fn new(
        effect_id: u32,
        package_key: (i16, i32),
        resource_index: usize,
        transform: EffectTransform,
        etr: Arc<EtrFile>,
    ) -> Self {
        let mut max_duration = 0.0f32;
        let emitters: Vec<_> = etr
            .emitters
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let end = i32::from(e.node.life) + i32::from(e.duration) + i32::from(e.start);
                max_duration = max_duration.max(end as f32);
                TraceEmitterState::new(e, i)
            })
            .collect();
        Self {
            effect_id,
            package_key,
            resource_index,
            transform,
            etr,
            emitters,
            started: false,
            elapsed: 0.0,
            max_duration,
            finished: false,
        }
    }

    pub fn stop(&mut self) {
        self.transform.stop();
        for e in &mut self.emitters {
            e.active = false;
        }
    }

    /// The elapsed time that the shaders get (`Trace::vf02`).
    pub fn elapsed_normalized(&self) -> f32 {
        if self.max_duration > 0.0 {
            self.elapsed / self.max_duration
        } else {
            0.0
        }
    }

    /// `Trace::vf21`: the space of the nodes.
    pub fn matrix(&self) -> Mat4 {
        if (self.transform.flags_a4 & flags20::UPDATE_MATRIX) != 0 {
            self.transform.world_matrix
        } else {
            Mat4::IDENTITY
        }
    }

    /// `EmTraceEngine::CreateTrace`: the nodes that are there before the first update.
    fn start(&mut self, owner: Option<&VfxOwnerState>) {
        self.started = true;
        for em in &mut self.emitters {
            let desc = &self.etr.emitters[em.emitter_idx];
            let Some(matrix) = owner.and_then(|o| o.find_bone_matrix(&em.bone)) else {
                em.has_bone = false;
                em.active = false;
                continue;
            };
            if desc.start <= 0 {
                em.advance(desc, matrix.w_axis.truncate());
                em.initialize_newest(desc, matrix, Vec3::ZERO, None);
            }
        }
    }

    /// `EmTraceEngine::UpdateTrace`.
    pub fn update(&mut self, step: f32, owner: Option<&VfxOwnerState>, camera: &VfxCamera) {
        if self.transform.released {
            self.finished = true;
            return;
        }
        if !self.started {
            self.start(owner);
        }
        if step <= 0.0 {
            return;
        }
        if self.transform.stopped || owner.is_none() {
            self.stop();
        }
        self.elapsed += step;
        let seconds = step / 60.0;
        let trace_mat = self.matrix();
        let inv_trace = trace_mat.inverse();
        let eye_local = inv_trace.transform_point3(camera.position);
        let base = owner.map_or(Mat4::IDENTITY, |o| o.world_matrix);
        let origin = trace_mat.w_axis.truncate();

        for em in &mut self.emitters {
            if !em.has_bone {
                continue;
            }
            let desc = &self.etr.emitters[em.emitter_idx];
            em.time += step;
            if (em.time as i32) < i32::from(desc.start) {
                continue;
            }
            let start = f32::from(desc.start);
            if em.time > start + em.duration {
                em.active = false;
            }

            let mut first = 0usize;
            if em.active {
                let matrix = inv_trace
                    * owner
                        .and_then(|o| o.find_bone_matrix(&em.bone))
                        .unwrap_or(Mat4::IDENTITY);
                em.advance(desc, matrix.w_axis.truncate());
                em.initialize_newest(desc, matrix, eye_local, Some(camera));
                first = 1;
            }

            let cam_offset = em.live().first().map_or(Vec3::ZERO, |newest| {
                (eye_local - newest.position).normalize_or_zero() * desc.camera_offset
            });
            let ratio = if em.count > 1 {
                1.0 / em.count as f32
            } else {
                0.0
            };

            // From the oldest to the newest.
            for j in (first..em.count).rev() {
                if !em.update_age(j, step, desc.node.life) {
                    em.count -= 1;
                    continue;
                }
                let node = &mut em.nodes[j];
                let mut times = [
                    node.age,
                    em.time - start,
                    (j + 1) as f32 * ratio * f32::from(desc.node.life),
                ];
                animate_node(node, &desc.node.animation, &times);
                times[0] = node.time;
                let mut elements = std::mem::take(&mut node.elements);
                for el in &mut elements {
                    let anim = &desc.node.elements[el.anim_idx];
                    if !em.active && (anim.flags & anim_flags::LIVE_ONLY) != 0 {
                        continue;
                    }
                    animate_vecs(&mut el.values, anim, &times);
                    apply_element(node, anim, &el.values, step, seconds, origin, base);
                }
                node.elements = elements;
                node.position += node.velocity * seconds;

                if (em.flags & emitter_flags::CAMERA_FACING) != 0 {
                    face_camera(&mut em.nodes[..em.count], j, camera);
                }
                let node = &mut em.nodes[j];
                node.edges = [
                    node.position - node.direction * node.width + cam_offset,
                    node.position + node.direction * node.width + cam_offset,
                ];
            }

            em.merge_newest();
            if em.count < 2 {
                continue;
            }
            let nodes = &mut em.nodes[..em.count];
            if (em.flags & emitter_flags::SHARED_COLOR) != 0 {
                for n in nodes.iter_mut() {
                    n.colors[1] = n.colors[0];
                }
            }
            calc_tangents(nodes, em.active);
            if (desc.shape & shape_flags::NORMAL) != 0 {
                let last = nodes.len() - 1;
                nodes[..last].iter_mut().for_each(calc_sides);
            }
            update_uvs(desc, em, step);
        }

        self.finished = self.emitters.iter().all(|e| !e.active && e.count == 0);
    }

    /// Builds `VfxVertex` triangle lists for each visible emitter (`EmTraceVertex.cpp`).
    pub fn build_batches(&self) -> Vec<TraceDrawBatch> {
        if !self.transform.visible || self.finished {
            return Vec::new();
        }
        let mut out = Vec::new();
        for em in &self.emitters {
            if !em.is_visible() || em.count < 2 {
                continue;
            }
            let desc = &self.etr.emitters[em.emitter_idx];
            let (vertices, indices) = if desc.node.sides > 2 && !desc.curve_points.is_empty() {
                build_curved_strip(desc, em)
            } else {
                build_flat_strip(desc, em)
            };
            if !indices.is_empty() {
                out.push(TraceDrawBatch {
                    material_index: desc.material_index,
                    textures: desc
                        .textures
                        .iter()
                        .map(|t| (t.texture_index, texture_address(t.address)))
                        .collect(),
                    vertices,
                    indices,
                });
            }
        }
        out
    }
}

pub struct TraceDrawBatch {
    pub material_index: i16,
    /// Texture index and U and V addressing.
    pub textures: Vec<(u8, [TextureAddress; 2])>,
    pub vertices: Vec<VfxVertex>,
    pub indices: Vec<u32>,
}

/// `EmTrace.cpp::getAddress`: unlike models, the files count from 1 for wrapping, with 0 for it as
/// well. The game's border addressing (4) is drawn as clamped.
fn texture_address(address: u8) -> [TextureAddress; 2] {
    [address >> 4, address & 0xF].map(|nibble| match nibble {
        2 => TextureAddress::Mirror,
        3 | 4 => TextureAddress::Clamp,
        _ => TextureAddress::Wrap,
    })
}

fn animate_node(node: &mut TraceNode, anim: &EtrAnimation, times: &[f32; 3]) {
    let mut rows = [
        node.colors[0],
        node.colors[1],
        Vec4::new(node.width, 0.0, 0.0, 0.0),
    ];
    animate_vecs(&mut rows, anim, times);
    node.colors[0] = rows[0];
    node.colors[1] = rows[1];
    node.width = rows[2].x;
}

fn animate_vecs(out: &mut [Vec4; 3], anim: &EtrAnimation, times: &[f32; 3]) {
    let looped = (anim.flags & anim_flags::LOOP) != 0;
    for track in &anim.tracks {
        let mut t = times.get(track.clock as usize).copied().unwrap_or(0.0);
        if looped
            && let Some(&last) = track.times.last()
            && last > 0
        {
            let l = last as f32;
            if t > l {
                t -= (t / l).floor() * l;
            }
        }
        if let Some(val) = track.evaluate(t) {
            let r = track.row as usize;
            let c = track.component();
            if r < 3 && c < 4 {
                out[r][c] = val;
            }
        }
    }
}

fn apply_element(
    node: &mut TraceNode,
    anim: &EtrAnimation,
    vals: &[Vec4; 3],
    step: f32,
    seconds: f32,
    origin: Vec3,
    base: Mat4,
) {
    let base_space = (anim.flags & anim_flags::BASE_SPACE) != 0;
    let m = if base_space { base } else { node.matrix };
    match anim.kind {
        2 => {
            // applyVelocity
            let dir = m.transform_vector3(vals[0].truncate().normalize_or(Vec3::ZERO)) * vals[1].x;
            node.position += dir * seconds;
        }
        3 => {
            // applyAcceleration
            let acc = m.transform_vector3(vals[0].truncate().normalize_or(Vec3::ZERO)) * vals[1].x;
            node.position += acc * (0.5 * seconds * seconds);
            node.velocity += acc * seconds;
        }
        4 | 5 => {
            // applyPointVelocity / applyPointAcceleration
            let center = m.transform_vector3(vals[0].truncate()) + (m.w_axis.truncate() - origin);
            let mut dir = node.position - center;
            let range = vals[1].z - vals[1].y;
            let rate = if range > 0.0 {
                (1.0 - (dir.length() - vals[1].y) / range).clamp(0.0, 1.0)
            } else {
                1.0
            };
            dir = dir.normalize_or(Vec3::ZERO) * (vals[1].x * rate);
            if anim.kind == 4 {
                node.position += dir * seconds;
            } else {
                node.position += dir * (0.5 * seconds * seconds);
                node.velocity += dir * seconds;
            }
        }
        6 => {
            // applyWave
            let dir = m
                .transform_vector3(vals[0].truncate())
                .normalize_or(Vec3::ZERO)
                * vals[1].x;
            let now = (node.time * vals[1].y * DEG_TO_RAD).sin();
            let prev = ((node.time - step) * vals[1].y * DEG_TO_RAD).sin();
            node.position += dir * (now - prev);
        }
        7 => {
            // applyVortex
            let center = m.transform_vector3(vals[0].truncate()) + (m.w_axis.truncate() - origin);
            let axis = m
                .transform_vector3(vals[1].truncate())
                .normalize_or(Vec3::Y);
            let angle = vals[2].y * step * DEG_TO_RAD;
            let rot = Quat::from_axis_angle(axis, angle);
            node.position = center + rot * (node.position - center);
            let pull = (node.position - axis * node.position.dot(axis)).normalize_or(Vec3::ZERO)
                * vals[2].x;
            node.position += pull * seconds;
        }
        _ => {}
    }
}

/// `EmTraceEngine::faceCamera`: turns the cross section of a node so that the strip faces the
/// camera. Like the game, it takes the camera in the world even where the nodes are not.
fn face_camera(nodes: &mut [TraceNode], index: usize, camera: &VfxCamera) {
    if nodes.len() < 2 {
        return;
    }
    let at = |i: usize| nodes[i].position;
    let view = (at(index) - camera.position).normalize_or_zero();
    let tangent = if index == 0 {
        let to_next = at(1) - at(0);
        if to_next == Vec3::ZERO {
            nodes[1].tangents[0].normalize_or_zero()
        } else {
            to_next
        }
    } else if index + 1 == nodes.len() {
        (at(index) - at(index - 1)).normalize_or_zero()
    } else {
        blend_dirs(at(index) - at(index - 1), at(index + 1) - at(index)).normalize_or_zero()
    };
    let mut side = tangent.cross(view);
    if side == Vec3::ZERO {
        side = camera.up.cross(view);
    }
    nodes[index].direction = -side.normalize_or_zero();
}

fn blend_dirs(a: Vec3, b: Vec3) -> Vec3 {
    let la = a.length();
    let lb = b.length();
    let sum = la + lb;
    if sum > 1e-8 {
        a + (b - a) * (la / sum)
    } else {
        a
    }
}

fn calc_tangents(nodes: &mut [TraceNode], active: bool) {
    let n = nodes.len();
    if n <= 1 {
        return;
    }
    for j in 1..n - 1 {
        for e in 0..2 {
            let a = nodes[j].edges[e] - nodes[j - 1].edges[e];
            let b = nodes[j + 1].edges[e] - nodes[j].edges[e];
            nodes[j].tangents[e] = blend_dirs(a, b);
        }
    }
    if !active && n == 2 {
        return;
    }
    for e in 0..2 {
        let mut a = nodes[1].edges[e] - nodes[0].edges[e];
        if n > 2 {
            a = blend_dirs(a, nodes[1].edges[e] - nodes[2].edges[e]);
            if a.length_squared() < 0.01 {
                a = nodes[1].edges[e] - nodes[0].edges[e];
            }
        }
        nodes[0].tangents[e] = a;

        let last = n - 1;
        let mut b = nodes[last].edges[e] - nodes[last - 1].edges[e];
        if n > 2 {
            b = blend_dirs(b, nodes[last - 2].edges[e] - nodes[last - 1].edges[e]);
            if b.length_squared() < 0.01 {
                b = nodes[last].edges[e] - nodes[last - 1].edges[e];
            }
        }
        nodes[last].tangents[e] = b;
    }
}

fn calc_sides(node: &mut TraceNode) {
    let a = node.edges[0] - node.position;
    let b = node.edges[1] - node.position;
    let normal = a.cross(node.tangents[0]);
    node.sides[0] = (a + normal).normalize_or(Vec3::Y);
    node.sides[1] = (b + normal).normalize_or(Vec3::Y);
}

fn update_uvs(desc: &EtrEmitter, em: &mut TraceEmitterState, step: f32) {
    if !em.active && (em.flags & emitter_flags::STOP_UV) != 0 {
        return;
    }
    if !em.active || (em.flags & emitter_flags::HOLD_UV) == 0 {
        em.uv_time += step;
    }
    let count = desc.textures.len().min(2);
    let node_count = em.count;
    for i in 0..count {
        let tex = &desc.textures[i];
        let mut rect = [0.0f32, 0.0, 1.0, 1.0];
        match &tex.uv_mode {
            EtrUvMode::Fixed(r) => rect = *r,
            EtrUvMode::Scroll(spd) => {
                rect[0] = em.uv_time * spd[0];
                rect[1] = em.uv_time * spd[1];
            }
            EtrUvMode::Sequence { length, keys } => {
                if !keys.is_empty() {
                    let mut t = em.uv_time;
                    if *length > 0 {
                        t %= *length as f32;
                    }
                    let mut found = &keys[0];
                    for k in keys {
                        if (t as i32) < k.frame {
                            break;
                        }
                        found = k;
                    }
                    rect = [found.u, found.v, found.width, found.height];
                }
            }
        }
        if (em.flags & emitter_flags::UV_PER_NODE) == 0 && node_count > 1 {
            rect[3] /= (node_count - 1) as f32;
        }
        for (j, node) in em.nodes[..node_count].iter_mut().enumerate() {
            let v = j as f32 * rect[3] + rect[1];
            if i == 0 {
                node.uvs[0].x = rect[0];
                node.uvs[1].x = rect[0] + rect[2];
                node.uvs[0].y = v;
                node.uvs[1].y = v;
            } else {
                node.uvs[0].z = rect[0];
                node.uvs[1].z = rect[0] + rect[2];
                node.uvs[0].w = v;
                node.uvs[1].w = v;
            }
        }
    }
}

fn hermite_weights(desc: &EtrEmitter, j: usize, divisions: usize) -> [f32; 4] {
    if let Some(&w) = desc.curve_weights.get(j) {
        w
    } else {
        let t = j as f32 / divisions as f32;
        let t2 = t * t;
        let t3 = t2 * t;
        [
            2.0 * t3 - 3.0 * t2 + 1.0,
            -2.0 * t3 + 3.0 * t2,
            t3 - 2.0 * t2 + t,
            t3 - t2,
        ]
    }
}

fn build_flat_strip(desc: &EtrEmitter, em: &TraceEmitterState) -> (Vec<VfxVertex>, Vec<u32>) {
    let nodes = em.live();
    let last = nodes.len() - 1;
    let divisions = (desc.divisions.max(0) as usize) + 1;
    let step = 1.0 / divisions as f32;

    let mut verts = Vec::with_capacity((last * divisions + 1) * 2);
    for i in 0..last {
        let a = &nodes[i];
        let b = &nodes[i + 1];
        for j in 0..divisions {
            let t = j as f32 * step;
            let s = 1.0 - t;
            let w = hermite_weights(desc, j, divisions);
            for e in 0..2 {
                let pos = a.edges[e] * w[0]
                    + b.edges[e] * w[1]
                    + a.tangents[e] * w[2]
                    + b.tangents[e] * w[3];
                let normal = (a.sides[e] * s + b.sides[e] * t).normalize_or(Vec3::Y);
                let col = a.colors[e] * s + b.colors[e] * t;
                let tan =
                    (a.tangents[e] + (b.tangents[e] - a.tangents[e]) * t).normalize_or(Vec3::Z);
                verts.push(VfxVertex {
                    position: pos.to_array(),
                    normal: normal.to_array(),
                    tangent: tan.to_array(),
                    uv0: [a.uvs[e].x, a.uvs[e].y * s + b.uvs[e].y * t],
                    uv1: [a.uvs[e].z, a.uvs[e].w * s + b.uvs[e].w * t],
                    color: [
                        col.x.clamp(0.0, 1.0),
                        col.y.clamp(0.0, 1.0),
                        col.z.clamp(0.0, 1.0),
                        col.w.clamp(0.0, 1.0),
                    ],
                });
            }
        }
    }
    let node = &nodes[last];
    for e in 0..2 {
        let col = node.colors[e];
        verts.push(VfxVertex {
            position: node.edges[e].to_array(),
            normal: node.sides[e].to_array(),
            tangent: node.tangents[e].normalize_or(Vec3::Z).to_array(),
            uv0: [node.uvs[e].x, node.uvs[e].y],
            uv1: [node.uvs[e].z, node.uvs[e].w],
            color: [
                col.x.clamp(0.0, 1.0),
                col.y.clamp(0.0, 1.0),
                col.z.clamp(0.0, 1.0),
                col.w.clamp(0.0, 1.0),
            ],
        });
    }

    // Convert triangle strip (2 verts per cross-section) to triangle list.
    let mut indices = Vec::new();
    let sections = verts.len() / 2;
    for s in 0..sections.saturating_sub(1) {
        let i0 = (s * 2) as u32;
        indices.extend_from_slice(&[i0, i0 + 1, i0 + 2, i0 + 2, i0 + 1, i0 + 3]);
    }
    (verts, indices)
}

fn build_curved_strip(desc: &EtrEmitter, em: &TraceEmitterState) -> (Vec<VfxVertex>, Vec<u32>) {
    let nodes = em.live();
    let last = nodes.len() - 1;
    let divisions = (desc.divisions.max(0) as usize) + 1;
    let points = desc.curve_points.len();
    let step = 1.0 / divisions as f32;
    let point_step = 1.0 / desc.node.sides.max(1) as f32;
    let around = (em.flags & emitter_flags::UV_AROUND) != 0;

    let mut verts = Vec::with_capacity((last * divisions + 1) * points);
    for i in 0..last {
        let a = &nodes[i];
        let b = &nodes[i + 1];
        let mut prev_pos = a.position - a.tangents[0];
        for j in 0..divisions {
            let t = j as f32 * step;
            let s = 1.0 - t;
            let w = hermite_weights(desc, j, divisions);
            let pos =
                a.position * w[0] + b.position * w[1] + a.tangents[0] * w[2] + b.tangents[0] * w[3];
            let dir = (pos - prev_pos).normalize_or(Vec3::Z);
            prev_pos = pos;
            let edge =
                a.edges[0] * w[0] + b.edges[0] * w[1] + a.tangents[0] * w[2] + b.tangents[0] * w[3];
            let up = edge - pos;
            let side = dir.cross(up);
            let c0 = a.colors[0] * s + b.colors[0] * t;
            let c1 = a.colors[1] * s + b.colors[1] * t;
            let uv0_v = a.uvs[0].y * s + b.uvs[0].y * t;
            let uv1_v = a.uvs[0].w * s + b.uvs[0].w * t;

            for (k, pt) in desc.curve_points.iter().enumerate() {
                let p = pos + up * pt[1] + side * pt[0];
                let normal = (p - pos).normalize_or(Vec3::Y);
                let across = (1.0 - pt[1]) * 0.5;
                let u = if around {
                    k as f32 * point_step
                } else {
                    across
                };
                let col = c0 * (1.0 - across) + c1 * across;
                verts.push(VfxVertex {
                    position: p.to_array(),
                    normal: normal.to_array(),
                    tangent: dir.to_array(),
                    uv0: [a.uvs[0].x * (1.0 - u) + a.uvs[1].x * u, uv0_v],
                    uv1: [a.uvs[0].z * (1.0 - u) + a.uvs[1].z * u, uv1_v],
                    color: [
                        col.x.clamp(0.0, 1.0),
                        col.y.clamp(0.0, 1.0),
                        col.z.clamp(0.0, 1.0),
                        col.w.clamp(0.0, 1.0),
                    ],
                });
            }
        }
    }
    let node = &nodes[last];
    let dir = node.tangents[0].normalize_or(Vec3::Z);
    let up = -node.direction * node.width;
    let side = dir.cross(up);
    for (k, pt) in desc.curve_points.iter().enumerate() {
        let p = node.position + up * pt[1] + side * pt[0];
        let normal = (p - node.position).normalize_or(Vec3::Y);
        let across = (1.0 - pt[1]) * 0.5;
        let u = if around {
            k as f32 * point_step
        } else {
            across
        };
        let col = node.colors[0] * (1.0 - across) + node.colors[1] * across;
        verts.push(VfxVertex {
            position: p.to_array(),
            normal: normal.to_array(),
            tangent: dir.to_array(),
            uv0: [node.uvs[0].x * (1.0 - u) + node.uvs[1].x * u, node.uvs[0].y],
            uv1: [node.uvs[0].z * (1.0 - u) + node.uvs[1].z * u, node.uvs[0].w],
            color: [
                col.x.clamp(0.0, 1.0),
                col.y.clamp(0.0, 1.0),
                col.z.clamp(0.0, 1.0),
                col.w.clamp(0.0, 1.0),
            ],
        });
    }

    let mut indices = Vec::new();
    let sections = verts.len() / points;
    for s in 0..sections.saturating_sub(1) {
        let b0 = (s * points) as u32;
        let b1 = ((s + 1) * points) as u32;
        for k in 0..points.saturating_sub(1) {
            let k = k as u32;
            indices.extend_from_slice(&[
                b0 + k,
                b1 + k,
                b0 + k + 1,
                b0 + k + 1,
                b1 + k,
                b1 + k + 1,
            ]);
        }
    }
    (verts, indices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfx::effect::VfxRng;
    use toki_formats::eepk::SpawnEntry;
    use toki_formats::etr::EtrNodeParam;

    fn emitter(flags: u32, interval: i16, duration: i16, life: i16) -> EtrEmitter {
        let no_animation = EtrAnimation {
            kind: 0,
            flags: 0,
            tracks: Vec::new(),
        };
        EtrEmitter {
            node_name: "b_C_Base".into(),
            mirror_node_name: String::new(),
            position: [0.0; 3],
            rotation: [0.0; 3],
            inversion: 0,
            divisions: 0,
            start: 0,
            interval_raw: interval as u16,
            duration,
            flags,
            shape: 0x41,
            camera_offset: 0.0,
            material_index: 0,
            textures: Vec::new(),
            curve_weights: Vec::new(),
            curve_points: Vec::new(),
            node: EtrNodeParam {
                colors: [[1.0; 4]; 2],
                width: 0.5,
                sides: 0,
                life,
                elements: Vec::new(),
                animation: no_animation,
            },
        }
    }

    fn camera() -> VfxCamera {
        VfxCamera::from_view_proj(Mat4::IDENTITY, Mat4::IDENTITY, Vec3::new(0.0, 0.0, -10.0))
    }

    fn owner(x: f32) -> VfxOwnerState {
        let matrix = Mat4::from_translation(Vec3::new(x, 0.0, 0.0));
        VfxOwnerState {
            fighter_id: 1,
            world_matrix: matrix,
            position: Vec3::new(x, 0.0, 0.0),
            forward: Vec3::NEG_Z,
            up: Vec3::Y,
            ground_height: 0.0,
            scale: Vec3::ONE,
            visible: true,
            time_scale: 1.0,
            bones: vec![("b_C_Base".into(), matrix)],
            bone_offsets: vec![Vec3::ZERO],
        }
    }

    fn trace(emitter: EtrEmitter, flags20: u32) -> TraceInstance {
        let entry = SpawnEntry {
            flags20,
            ..SpawnEntry::default()
        };
        let transform = EffectTransform::new(
            entry,
            Some(1),
            Vec3::new(5.0, 0.0, 0.0),
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &camera(),
            &mut VfxRng(1),
        );
        let etr = EtrFile {
            emitters: vec![emitter],
        };
        TraceInstance::new(0, (0, 0), 0, transform, Arc::new(etr))
    }

    fn run(trace: &mut TraceInstance, frames: std::ops::Range<i32>) {
        for i in frames {
            trace.update(1.0, Some(&owner(i as f32)), &camera());
        }
    }

    fn positions(trace: &TraceInstance) -> Vec<f32> {
        let nodes = trace.emitters[0].live();
        nodes.iter().map(|n| n.position.x).collect()
    }

    #[test]
    fn strip_stays_in_the_world() {
        let mut t = trace(emitter(0, 1, -1, 4), 0);
        run(&mut t, 0..6);
        // The newest node is at the bone; four frames of life leave three behind it.
        assert_eq!(positions(&t), [5.0, 4.0, 3.0, 2.0]);
        assert_eq!(t.matrix(), Mat4::IDENTITY);
        let t = trace(emitter(0, 1, -1, 4), flags20::UPDATE_MATRIX);
        assert_eq!(t.matrix().w_axis.x, 5.0);
    }

    #[test]
    fn interval_keeps_moving_the_newest_node() {
        let mut t = trace(emitter(0, 3, -1, 20), 0);
        run(&mut t, 0..8);
        // A new node in the frames 2, 3 and 6; the newest is wherever the bone is.
        assert_eq!(positions(&t), [7.0, 4.0, 1.0, 0.0]);
    }

    #[test]
    fn missing_bone_gives_no_strip() {
        let mut e = emitter(0, 1, -1, 4);
        e.node_name = "x_T_Tail".into();
        let mut t = trace(e, 0);
        run(&mut t, 0..1);
        assert!(t.finished && t.build_batches().is_empty());
    }

    #[test]
    fn stopped_strip_fades_with_its_newest_node() {
        let strip = |flags| {
            let mut t = trace(emitter(flags, 1, -1, 10), 0);
            run(&mut t, 0..8);
            t.stop();
            run(&mut t, 8..13);
            positions(&t).len()
        };
        // Without the flag the old nodes go first; with it none is older than the newest yet
        // nodes that already are older stop ageing until it has caught up.
        assert_eq!(strip(0), 5);
        assert_eq!(strip(emitter_flags::FADE_TOGETHER), 8);
    }

    #[test]
    fn addressing_counts_from_one() {
        use TextureAddress::*;
        assert_eq!(texture_address(0x10), [Wrap, Wrap]);
        assert_eq!(texture_address(0x23), [Mirror, Clamp]);
    }
}

//! `#ETR` trace / ribbon runtime (`xgcore/Eva/EmTrace.cpp`, `IEmTraceEngine.cpp`,
//! `EmTraceVertex.cpp`, `DBXV2/Game/Vfx/Trace.cpp`).

use std::sync::Arc;

use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use toki_formats::etr::{EtrAnimation, EtrEmitter, EtrFile, EtrUvMode, anim_flags, emitter_flags};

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
    scale: Vec3,
    time: f32,
    spawn_time: f32,
    uv_time: f32,
    duration: f32,
    active: bool,
    flags: u32,
    bone_name: String,
    nodes: Vec<TraceNode>,
    capacity: usize,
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
        let duration = if desc.duration < 0 {
            f32::INFINITY
        } else {
            desc.duration as f32
        };
        let life = desc.node.life.max(1) as usize;
        let cap = if duration.is_finite() && (desc.flags & emitter_flags::HOLD_AGE) != 0 {
            (duration as usize).max(life) + 4
        } else if duration.is_finite() {
            (duration as usize).min(life) + 4
        } else {
            life + 4
        };
        Self {
            emitter_idx,
            rot_matrix,
            scale: Vec3::ONE,
            time: 0.0,
            spawn_time: desc.start as f32,
            uv_time: 0.0,
            duration,
            active: true,
            flags: desc.flags,
            bone_name: desc.node_name.clone(),
            nodes: Vec::with_capacity(cap.min(256)),
            capacity: cap.clamp(4, 256),
        }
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
                let end = (e.node.life.max(0) + e.duration.max(0) + e.start.max(0)) as f32;
                max_duration = max_duration.max(end);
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

    pub fn elapsed_normalized(&self) -> f32 {
        if self.max_duration > 0.0 {
            self.elapsed / self.max_duration
        } else {
            0.0
        }
    }

    pub fn update(&mut self, step: f32, owner: Option<&VfxOwnerState>, camera: &VfxCamera) {
        if self.transform.released {
            self.finished = true;
            return;
        }
        if step <= 0.0 {
            return;
        }
        if self.transform.stopped {
            for e in &mut self.emitters {
                e.active = false;
            }
        }
        self.elapsed += step;
        let seconds = step / 60.0;

        // Traces operate in trace-local space (world_matrix inverse) so moving
        // or world-anchored traces match `EmTrace::SetMatrix`.
        let trace_mat = self.transform.world_matrix;
        let inv_trace = trace_mat.inverse();
        let eye_local = inv_trace.transform_point3(camera.position);
        let base_mat = owner.map_or(trace_mat, |o| o.world_matrix);

        for em in &mut self.emitters {
            let desc = &self.etr.emitters[em.emitter_idx];
            em.time += step;
            let start = desc.start as f32;
            if em.time < start {
                continue;
            }
            if em.duration.is_finite() && em.time > start + em.duration {
                em.active = false;
            }

            let node_world = if let Some(o) = owner {
                if !em.bone_name.is_empty() {
                    o.find_bone_matrix(&em.bone_name).unwrap_or(trace_mat)
                } else {
                    trace_mat
                }
            } else {
                trace_mat
            };

            let mut first = 0usize;
            if em.active {
                let should_spawn = if (em.flags & emitter_flags::SPAWN_BY_DISTANCE) != 0 {
                    if em.nodes.len() > 1 {
                        let prev = &em.nodes[1];
                        let cur_pos = inv_trace.transform_point3(node_world.w_axis.truncate());
                        (cur_pos - prev.matrix.w_axis.truncate()).length() >= desc.spawn_distance()
                    } else {
                        true
                    }
                } else if em.nodes.len() > 1 && em.time < em.spawn_time {
                    false
                } else {
                    let interval = desc.interval_frames().max(1) as f32;
                    let count = ((em.time - start) / interval).floor() + 1.0;
                    em.spawn_time = start + count * interval;
                    true
                };

                let new_node = make_node(desc, em, node_world, inv_trace, eye_local, camera);
                if should_spawn || em.nodes.is_empty() {
                    em.nodes.insert(0, new_node);
                    if em.nodes.len() > em.capacity {
                        em.nodes.truncate(em.capacity);
                    }
                } else {
                    em.nodes[0] = new_node;
                }
                first = 1;
            }

            let cam_offset = if let Some(newest) = em.nodes.first() {
                (eye_local - newest.position).normalize_or(Vec3::ZERO) * desc.camera_offset
            } else {
                Vec3::ZERO
            };

            let total_nodes = em.nodes.len();
            let ratio = if total_nodes > 1 {
                1.0 / total_nodes as f32
            } else {
                0.0
            };
            let newest_age = em.nodes.first().map_or(desc.node.life as f32, |n| n.age);

            // Age, animate, and apply element modifiers (oldest to newest, matching `UpdateTrace`).
            let mut keep_len = em.nodes.len();
            for j in (first..em.nodes.len()).rev() {
                let node = &mut em.nodes[j];
                node.time += step;
                let alive = if em.active && (em.flags & emitter_flags::HOLD_AGE) != 0 {
                    true
                } else {
                    if !em.active
                        && (em.flags & emitter_flags::FADE_TOGETHER) != 0
                        && node.age < newest_age
                    {
                        node.age = newest_age;
                    }
                    node.age += step;
                    node.age < desc.node.life as f32
                };
                if !alive {
                    keep_len = j;
                    continue;
                }

                let times = [
                    node.age,
                    (em.time - start).max(0.0),
                    (j + 1) as f32 * ratio * desc.node.life as f32,
                ];
                animate_node(node, &desc.node.animation, &times);

                let elem_times = [node.time, times[1], times[2]];
                let mut elements = std::mem::take(&mut node.elements);
                for el in &mut elements {
                    let anim = &desc.node.elements[el.anim_idx];
                    if !em.active && (anim.flags & anim_flags::LIVE_ONLY) != 0 {
                        continue;
                    }
                    animate_vecs(&mut el.values, anim, &elem_times);
                    apply_element(
                        node,
                        anim,
                        &el.values,
                        step,
                        seconds,
                        trace_mat.w_axis.truncate(),
                        base_mat,
                    );
                }
                node.elements = elements;

                node.position += node.velocity * seconds;
            }
            em.nodes.truncate(keep_len);

            // Face camera & compute edges
            for j in 0..em.nodes.len() {
                if (em.flags & emitter_flags::CAMERA_FACING) != 0 && em.nodes.len() >= 2 {
                    face_camera(&mut em.nodes, j, eye_local, camera.up, em.flags);
                }
                let node = &mut em.nodes[j];
                node.edges[0] = node.position - node.direction * node.width + cam_offset;
                node.edges[1] = node.position + node.direction * node.width + cam_offset;
            }

            // Merge newest if coincident (`EmTraceEngine::mergeNewest`)
            if em.nodes.len() >= 2 && (em.nodes[0].position - em.nodes[1].position).length() < 0.01
            {
                let newest = em.nodes.remove(0);
                em.nodes[0] = newest;
                em.spawn_time = em.time;
            }

            if em.nodes.len() < 2 {
                continue;
            }
            if (em.flags & emitter_flags::SHARED_COLOR) != 0 {
                for n in &mut em.nodes {
                    n.colors[1] = n.colors[0];
                }
            }
            calc_tangents(&mut em.nodes, em.active);
            for n in &mut em.nodes {
                calc_sides(n);
            }
            update_uvs(desc, em, step);
        }

        self.finished = self
            .emitters
            .iter()
            .all(|e| !e.active && e.nodes.is_empty());
    }

    /// Builds `VfxVertex` triangle lists for each visible emitter (`EmTraceVertex.cpp`).
    pub fn build_batches(&self) -> Vec<TraceDrawBatch> {
        if !self.transform.visible || self.finished {
            return Vec::new();
        }
        let mut out = Vec::new();
        let alpha = self.transform.alpha;

        for em in &self.emitters {
            if !em.is_visible() || em.nodes.len() < 2 {
                continue;
            }
            let desc = &self.etr.emitters[em.emitter_idx];
            let (vertices, indices) = if desc.node.sides > 2 && !desc.curve_points.is_empty() {
                build_curved_strip(desc, em, alpha)
            } else {
                build_flat_strip(desc, em, alpha)
            };
            if !indices.is_empty() {
                out.push(TraceDrawBatch {
                    material_index: desc.material_index,
                    texture_indices: desc.textures.iter().map(|t| t.texture_index).collect(),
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
    pub texture_indices: Vec<u8>,
    pub vertices: Vec<VfxVertex>,
    pub indices: Vec<u32>,
}

fn make_node(
    desc: &EtrEmitter,
    em: &TraceEmitterState,
    node_world: Mat4,
    inv_trace: Mat4,
    eye_local: Vec3,
    camera: &VfxCamera,
) -> TraceNode {
    let mut node_mat = inv_trace * node_world;
    node_mat.x_axis *= em.scale.x;
    node_mat.y_axis *= em.scale.y;
    node_mat.z_axis *= em.scale.z;

    let offset = node_mat.transform_vector3(Vec3::from(desc.position));
    let pos = node_mat.w_axis.truncate() + offset;
    let rot = node_mat * em.rot_matrix;
    let mut dir = rot.transform_vector3(Vec3::Y).normalize_or(Vec3::Y);
    if (em.flags & emitter_flags::CAMERA_FACING) != 0 && !em.nodes.is_empty() {
        let view = (pos - eye_local).normalize_or(Vec3::Z);
        let tangent = (em.nodes[0].position - pos).normalize_or(Vec3::NEG_Z);
        let side = tangent.cross(view);
        let s = if side.length_squared() > 1e-8 {
            side
        } else {
            camera.up.cross(view)
        };
        dir = (if (em.flags & emitter_flags::MIRRORED) != 0 {
            s
        } else {
            -s
        })
        .normalize_or(Vec3::Y);
    }
    let toward = (eye_local - pos).normalize_or(Vec3::ZERO) * desc.camera_offset;
    let c0 = Vec4::from(desc.node.colors[0]).max(Vec4::ZERO);
    let c1 = Vec4::from(desc.node.colors[1]).max(Vec4::ZERO);
    let elements = (0..desc.node.elements.len())
        .map(|i| TraceElementState {
            anim_idx: i,
            values: [Vec4::ZERO; 3],
        })
        .collect();

    TraceNode {
        age: 0.0,
        time: 0.0,
        position: pos,
        direction: dir,
        velocity: Vec3::ZERO,
        matrix: node_mat,
        edges: [
            pos - dir * desc.node.width + toward,
            pos + dir * desc.node.width + toward,
        ],
        sides: [Vec3::Y; 2],
        tangents: [Vec3::Z; 2],
        uvs: [Vec4::new(0.0, 0.0, 1.0, 1.0); 2],
        colors: [c0, c1],
        width: desc.node.width,
        elements,
    }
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
                t %= l;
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

fn face_camera(nodes: &mut [TraceNode], index: usize, eye: Vec3, cam_up: Vec3, flags: u32) {
    let view = (nodes[index].position - eye).normalize_or(Vec3::Z);
    let tangent = if index == 0 {
        let d = nodes[1].position - nodes[0].position;
        if d.length_squared() > 1e-8 {
            d.normalize()
        } else {
            nodes[1].tangents[0].normalize_or(Vec3::Z)
        }
    } else if index + 1 >= nodes.len() {
        (nodes[index].position - nodes[index - 1].position).normalize_or(Vec3::Z)
    } else {
        blend_dirs(
            nodes[index].position - nodes[index - 1].position,
            nodes[index + 1].position - nodes[index].position,
        )
        .normalize_or(Vec3::Z)
    };
    let mut side = tangent.cross(view);
    if side.length_squared() < 1e-8 {
        side = cam_up.cross(view);
    }
    let dir = if (flags & emitter_flags::MIRRORED) != 0 {
        side
    } else {
        -side
    };
    nodes[index].direction = dir.normalize_or(Vec3::Y);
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
    let node_count = em.nodes.len();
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
        for (j, node) in em.nodes.iter_mut().enumerate() {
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

fn build_flat_strip(
    desc: &EtrEmitter,
    em: &TraceEmitterState,
    alpha: f32,
) -> (Vec<VfxVertex>, Vec<u32>) {
    let last = em.nodes.len() - 1;
    let divisions = (desc.divisions.max(0) as usize) + 1;
    let step = 1.0 / divisions as f32;
    let sign = if (em.flags & emitter_flags::MIRRORED) != 0 {
        -1.0
    } else {
        1.0
    };

    let mut verts = Vec::with_capacity((last * divisions + 1) * 2);
    for i in 0..last {
        let a = &em.nodes[i];
        let b = &em.nodes[i + 1];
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
                let tan = (a.tangents[e] + (b.tangents[e] - a.tangents[e]) * t)
                    .normalize_or(Vec3::Z)
                    * sign;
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
                        (col.w * alpha).clamp(0.0, 1.0),
                    ],
                });
            }
        }
    }
    let node = &em.nodes[last];
    for e in 0..2 {
        let col = node.colors[e];
        verts.push(VfxVertex {
            position: node.edges[e].to_array(),
            normal: node.sides[e].to_array(),
            tangent: (node.tangents[e].normalize_or(Vec3::Z) * sign).to_array(),
            uv0: [node.uvs[e].x, node.uvs[e].y],
            uv1: [node.uvs[e].z, node.uvs[e].w],
            color: [
                col.x.clamp(0.0, 1.0),
                col.y.clamp(0.0, 1.0),
                col.z.clamp(0.0, 1.0),
                (col.w * alpha).clamp(0.0, 1.0),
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

fn build_curved_strip(
    desc: &EtrEmitter,
    em: &TraceEmitterState,
    alpha: f32,
) -> (Vec<VfxVertex>, Vec<u32>) {
    let last = em.nodes.len() - 1;
    let divisions = (desc.divisions.max(0) as usize) + 1;
    let points = desc.curve_points.len();
    let step = 1.0 / divisions as f32;
    let point_step = 1.0 / desc.node.sides.max(1) as f32;
    let around = (em.flags & emitter_flags::UV_AROUND) != 0;
    let sign = if (em.flags & emitter_flags::MIRRORED) != 0 {
        -1.0
    } else {
        1.0
    };

    let mut verts = Vec::with_capacity((last * divisions + 1) * points);
    let mut prev_pos = em.nodes[0].position - em.nodes[0].tangents[0];
    for i in 0..last {
        let a = &em.nodes[i];
        let b = &em.nodes[i + 1];
        for j in 0..divisions {
            let t = j as f32 * step;
            let s = 1.0 - t;
            let w = hermite_weights(desc, j, divisions);
            let pos =
                a.position * w[0] + b.position * w[1] + a.tangents[0] * w[2] + b.tangents[0] * w[3];
            let dir = (pos - prev_pos).normalize_or(Vec3::Z);
            prev_pos = pos;
            let half_w = a.width * s + b.width * t;
            let up = (a.direction * s + b.direction * t).normalize_or(Vec3::Y) * half_w;
            let side = up.cross(dir).normalize_or(Vec3::X) * half_w;
            let c0 = a.colors[0] * s + b.colors[0] * t;
            let c1 = a.colors[1] * s + b.colors[1] * t;
            let uv0_v = a.uvs[0].y * s + b.uvs[0].y * t;
            let uv1_v = a.uvs[0].w * s + b.uvs[0].w * t;

            for (k, pt) in desc.curve_points.iter().enumerate() {
                let p = pos + up * pt[1] + side * pt[0];
                let normal = (p - pos).normalize_or(Vec3::Y);
                let across = ((1.0 - pt[1]) * 0.5).clamp(0.0, 1.0);
                let u = if around {
                    k as f32 * point_step
                } else {
                    across
                };
                let col = c0 * (1.0 - across) + c1 * across;
                verts.push(VfxVertex {
                    position: p.to_array(),
                    normal: normal.to_array(),
                    tangent: (dir * sign).to_array(),
                    uv0: [a.uvs[0].x * (1.0 - u) + a.uvs[1].x * u, uv0_v],
                    uv1: [a.uvs[0].z * (1.0 - u) + a.uvs[1].z * u, uv1_v],
                    color: [
                        col.x.clamp(0.0, 1.0),
                        col.y.clamp(0.0, 1.0),
                        col.z.clamp(0.0, 1.0),
                        (col.w * alpha).clamp(0.0, 1.0),
                    ],
                });
            }
        }
    }
    let node = &em.nodes[last];
    let dir = node.tangents[0].normalize_or(Vec3::Z);
    let up = node.direction.normalize_or(Vec3::Y) * node.width;
    let side = up.cross(dir).normalize_or(Vec3::X) * node.width;
    for (k, pt) in desc.curve_points.iter().enumerate() {
        let p = node.position + up * pt[1] + side * pt[0];
        let normal = (p - node.position).normalize_or(Vec3::Y);
        let across = ((1.0 - pt[1]) * 0.5).clamp(0.0, 1.0);
        let u = if around {
            k as f32 * point_step
        } else {
            across
        };
        let col = node.colors[0] * (1.0 - across) + node.colors[1] * across;
        verts.push(VfxVertex {
            position: p.to_array(),
            normal: normal.to_array(),
            tangent: (dir * sign).to_array(),
            uv0: [node.uvs[0].x * (1.0 - u) + node.uvs[1].x * u, node.uvs[0].y],
            uv1: [node.uvs[0].z * (1.0 - u) + node.uvs[1].z * u, node.uvs[0].w],
            color: [
                col.x.clamp(0.0, 1.0),
                col.y.clamp(0.0, 1.0),
                col.z.clamp(0.0, 1.0),
                (col.w * alpha).clamp(0.0, 1.0),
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

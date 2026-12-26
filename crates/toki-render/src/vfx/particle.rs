//! `#EMP` particle runtime (`xgcore/Eva/EmParticle.cpp`, `EmParticlePools.cpp`,
//! `EmParticleEmitter.cpp`, `EmParticleNode1.cpp`, `EmParticleNode2.cpp`,
//! `EmParticleTexture.cpp`, `EmParticleDraw.cpp`, `DBXV2/Game/Vfx/Particle.cpp`).
//!
//! A particle is a tree of emitters with one emitter for each `EMP_NODE`. An emitter holds
//! the live nodes made from its data, and each of these makes nodes in the emitters below.
//! Guesses, because the decomp does not have the code: what the modifiers do
//! ([`apply_modifier`]), the shape of the types `0x203` and `0x205`, and the short methods of
//! the type `0` nodes.

use std::sync::Arc;

use glam::{EulerRot, Mat4, Quat, Vec3, Vec4};
use toki_formats::emd::TextureAddress;
use toki_formats::emp::{
    EmitShape, EmpAnimation, EmpFile, EmpNode, EmpTexture, EmpTextureMode, node_flags, node_kind,
    tex_flags,
};

use crate::vfx::VfxVertex;
use crate::vfx::effect::{EffectTransform, VfxCamera, VfxRng};

const DEG_TO_RAD: f32 = std::f32::consts::PI / 180.0;
const ONE: i32 = 0x1_0000;
/// Stands in for the pools of the game, which all effects share.
const MAX_PARTICLE_NODES: usize = 4096;
/// Points of the line of a `0x203` node. A guess.
const MAX_LINE_POINTS: usize = 16;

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

/// The first keys and the random parts of a modifier (`EmParticleAnimation`).
struct Modifier {
    values: [Vec4; 3],
    random_offsets: [Vec4; 3],
}

impl Modifier {
    fn new(data: &EmpAnimation, rng: &mut VfxRng) -> Self {
        let mut modifier = Self {
            values: [Vec4::ZERO; 3],
            random_offsets: [Vec4::ZERO; 3],
        };
        for track in &data.tracks {
            let (row, column) = (track.parameter as usize, track.component as usize);
            let offset = rng.next_f32() * track.random_range;
            if row < 3 && column < 4 {
                modifier.values[row][column] = track.values.first().copied().unwrap_or(0.0);
                modifier.random_offsets[row][column] = offset;
            }
        }
        modifier
    }
}

fn animate(rows: &mut [Vec4], data: &EmpAnimation, time: i32) {
    for track in &data.tracks {
        let (row, column) = (track.parameter as usize, track.component as usize);
        if row < rows.len()
            && column < 4
            && let Some(value) = track.evaluate(time)
        {
            rows[row][column] = value;
        }
    }
}

/// Where the space of a node is (`EmParticleInstance`). A new node copies it from the node
/// that made it and then keeps it, unless the effect moves it.
#[derive(Debug, Clone, Copy)]
struct Instance {
    matrix: Mat4,
    position: Vec3,
}

impl Instance {
    fn new(matrix: Mat4) -> Self {
        Self {
            matrix,
            position: matrix.w_axis.truncate(),
        }
    }

    /// Moves by as much as the effect has moved.
    fn set_matrix(&mut self, matrix: Mat4) {
        self.position += (matrix.w_axis - self.matrix.w_axis).truncate();
        self.matrix = matrix;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeState {
    Waiting,
    Running,
    Finished,
}

/// What a node is created with (`EmParticleCreateContext`).
#[derive(Debug, Clone, Copy, Default)]
struct Create {
    position: Vec3,
    velocity: Vec3,
    /// Time before the node starts.
    wait: i32,
}

/// What the emitters of a particle are updated with (`EmParticleUpdateContext`).
struct Context<'a> {
    /// Frames, 16 bits behind the point.
    speed: i32,
    /// The same in seconds.
    step: f32,
    rng: &'a mut VfxRng,
    /// How many more nodes the particle may have.
    room: usize,
}

impl Context<'_> {
    /// From 0 to `range`.
    fn random_int(&mut self, range: i32) -> i32 {
        if range <= 0 {
            return 0;
        }
        (self.rng.next_u32() % (range as u32 + 1)) as i32
    }

    fn random_vec3(&mut self, range: &[f32; 4]) -> Vec3 {
        Vec3::new(
            self.rng.next_f32() * range[0],
            self.rng.next_f32() * range[1],
            self.rng.next_f32() * range[2],
        )
    }
}

/// Rows of the values that the tracks of a node animate, in the order of their parameters.
const LOCAL_POSITION: usize = 0;
/// In degrees; `w` is the speed of the spin of a textured node.
const ROTATION: usize = 1;
/// Textured nodes: half the width of the upper edge, half the height and half the width of
/// the lower edge. The others: distance, speed and angle.
const SIZE: usize = 2;
/// Textured nodes: the color of the upper corners. The others: half sizes of the shape.
const COLOR: usize = 3;
const COLOR2: usize = 4;

/// One live node (`EmParticleNode` and the classes of its types).
struct Node {
    state: NodeState,
    looped: bool,
    /// Time until the next node starts.
    emit_time: f32,
    /// Negative before the start; 16 bits behind the point like `life`.
    time: i32,
    life: i32,
    /// `1 / (life - 1)`.
    life_step: i32,
    velocity: Vec3,
    position: Vec3,
    rotation: Quat,
    instance: Instance,
    rows: [Vec4; 5],
    /// Random parts of `rows`.
    offsets: [Vec4; 5],
    modifiers: Vec<Modifier>,
    /// Type `0x102`: where on the outline the last node started, from 0 to 1.
    outline: f32,
    spin_angle: f32,
    spin_speed_offset: f32,
    spin_reverse: bool,
    axis: Vec3,
    textures: Vec<TextureState>,
    /// Type `0x203`: recent places in the world.
    line: Vec<Vec3>,
}

fn is_textured(data: &EmpNode) -> bool {
    (data.kind & node_kind::FLAG_TEXTURE) != 0
}

fn is_shape(data: &EmpNode) -> bool {
    matches!(data.kind, node_kind::EMITTER_0..=node_kind::EMITTER_4)
}

impl Node {
    /// `EmParticlePools::CreateNode` and the `Initialize` of the type.
    fn new(
        data: &EmpNode,
        create: &Create,
        source: Option<&EmpNode>,
        instance: Instance,
        context: &mut Context,
    ) -> Option<Self> {
        let textures = if is_textured(data) {
            data.textures
                .iter()
                .map(|t| TextureState::new(t, context.rng))
                .collect()
        } else {
            Vec::new()
        };
        let modifiers = data
            .modifiers
            .iter()
            .map(|m| Modifier::new(m, context.rng))
            .collect();

        let (state, time) = if create.wait > 0 {
            (NodeState::Waiting, -create.wait)
        } else if source.is_some() {
            (NodeState::Running, 0)
        } else {
            (NodeState::Waiting, 0)
        };
        let life = (i32::from(data.life) + context.random_int(data.life_random.into())) as i16;
        let life = i32::from(life) << 16;
        // The game repairs one kind of node of its files this way.
        let repaired = source.is_some_and(|s| {
            s.kind == node_kind::EMITTER_0
                && s.name == "directional"
                && data.kind == node_kind::AXIS_QUAD
                && data.name == "plane"
                && data.node_flags == 0x3_b000
                && life == 10 << 16
        });
        let life_step = if life > ONE {
            ((1i64 << 32) / i64::from(life - ONE)) as i32
        } else {
            ONE
        };

        let mut node = Self {
            state,
            looped: (data.node_flags & node_flags::LOOP) != 0 || repaired,
            emit_time: 0.0,
            time,
            life,
            life_step,
            velocity: create.velocity,
            position: create.position,
            rotation: Quat::IDENTITY,
            instance,
            rows: [Vec4::ZERO; 5],
            offsets: [Vec4::ZERO; 5],
            modifiers,
            outline: 0.0,
            spin_angle: 0.0,
            spin_speed_offset: 0.0,
            spin_reverse: false,
            axis: Vec3::ZERO,
            textures,
            line: Vec::new(),
        };
        if is_shape(data) && data.interval == 0 {
            // The first nodes start at once.
            let amount = i32::from(data.amount) + context.random_int(data.amount_random.into());
            node.emit_time = 1.0 - amount as f32;
        }
        node.rows[LOCAL_POSITION] = Vec4::from(data.position).with_w(1.0);
        let offset = context.random_vec3(&data.position_range);
        node.position += node.rows[LOCAL_POSITION].truncate() + offset;
        if is_textured(data) {
            node.initialize_textured(data, context)?;
        } else {
            node.initialize_shape(data, context)?;
        }
        Some(node)
    }

    /// `EmParticleNode1` and its types.
    fn initialize_shape(&mut self, data: &EmpNode, context: &mut Context) -> Option<()> {
        self.initialize_rotation(data, context);
        for i in 0..2 {
            self.rows[SIZE][i] = data.emit[i].0;
            self.offsets[SIZE][i] = data.emit[i].1;
        }
        let (angle, angle_range) = data.emit[2];
        match data.kind {
            node_kind::EMITTER_0 => {
                self.rows[SIZE].z = angle;
                self.offsets[SIZE].z = context.rng.next_f32() * angle_range;
            }
            node_kind::EMITTER_2 | node_kind::EMITTER_3 => {
                self.rows[SIZE].z = angle;
                self.offsets[SIZE].z = angle_range;
                for i in 0..2 {
                    self.rows[COLOR][i] = data.emit[3 + i].0;
                    self.offsets[COLOR][i] = context.rng.next_f32() * data.emit[3 + i].1;
                }
            }
            node_kind::EMITTER_4 => {
                data.emit_model.as_ref()?;
                self.rows[COLOR].x = data.emit[2].0;
                self.offsets[COLOR].x = context.rng.next_f32() * data.emit[2].1;
            }
            _ => {}
        }
        Some(())
    }

    /// `EmParticleNode2` and its types.
    fn initialize_textured(&mut self, data: &EmpNode, context: &mut Context) -> Option<()> {
        self.rows[SIZE] = Vec4::new(data.size_x, data.size_y, data.size_z, 0.0);
        if (data.node_flags & node_flags::SIZES) == 0 {
            self.rows[SIZE] = Vec3::splat(data.size_x).extend(0.0);
        }
        let ranges = if (data.node_flags & node_flags::SIZE_RANGES) != 0 {
            Vec3::new(data.size_x_range, data.size_y_range, data.size_z_range)
        } else {
            Vec3::splat(data.size_x_range)
        };
        let same = data.node_flags & node_flags::SAME_MASK;
        let first = context.rng.next_f32();
        let mut other = || context.rng.next_f32();
        let amount = if same == node_flags::SAME_MASK {
            Vec3::splat(first)
        } else if same == node_flags::SAME_Y | node_flags::SAME_Z {
            Vec3::new(other(), first, first)
        } else if same == node_flags::SAME_X | node_flags::SAME_Z {
            // The game makes x and y equal here, and x and z below.
            Vec3::new(first, first, other())
        } else if same == node_flags::SAME_X | node_flags::SAME_Y {
            Vec3::new(first, other(), first)
        } else {
            Vec3::new(first, other(), other())
        };
        self.offsets[SIZE] = (ranges * amount).extend(0.0);

        self.rows[COLOR] = Vec4::from(data.color).max(Vec4::ZERO);
        self.rows[COLOR2] = if (data.node_flags & node_flags::COLOR2) != 0 {
            Vec4::from(data.color2).max(Vec4::ZERO)
        } else {
            self.rows[COLOR]
        };
        let random = Vec4::from_array(std::array::from_fn(|_| context.rng.next_f32()));
        self.offsets[COLOR] = (random * Vec4::from(data.color_range)).max(Vec4::ZERO);
        self.offsets[COLOR2] = self.offsets[COLOR];

        if data.kind == node_kind::MESH {
            data.mesh.as_ref()?;
        }
        if !matches!(data.kind, node_kind::BILLBOARD | node_kind::DIRECTIONAL) {
            self.rows[ROTATION] = Vec4::from(data.rotation).with_w(1.0);
            self.offsets[ROTATION] = context.random_vec3(&data.rotation_range).extend(0.0);
        }
        if !matches!(data.kind, node_kind::DIRECTIONAL | node_kind::RIBBON_203) {
            self.spin_angle = data.angle + context.rng.next_f32() * data.angle_range;
            self.rows[ROTATION].w = data.angle_speed;
            self.spin_speed_offset = context.rng.next_f32() * data.angle_speed_range;
            if (data.node_flags & node_flags::BOTH_WAYS) != 0 && (context.rng.next_u32() & 1) != 0 {
                self.spin_angle = -self.spin_angle;
                self.spin_reverse = true;
            }
        }
        self.axis = match data.kind {
            node_kind::CONE => Vec3::Z,
            node_kind::AXIS_QUAD | node_kind::MESH => {
                if (data.node_flags & node_flags::RANDOM_AXIS) != 0 {
                    // Only positive numbers, as in the game.
                    context.random_vec3(&[1.0; 4]).normalize_or_zero()
                } else {
                    Vec4::from(data.axis).truncate()
                }
            }
            _ => Vec3::ZERO,
        };
        self.update_rotation();
        Some(())
    }

    fn initialize_rotation(&mut self, data: &EmpNode, context: &mut Context) {
        if (data.node_flags & node_flags::ALONG_VELOCITY) == 0 {
            self.rows[ROTATION] = Vec4::from(data.rotation).with_w(1.0);
            self.offsets[ROTATION] = context.random_vec3(&data.rotation_range).extend(0.0);
        }
        self.update_shape_rotation(data);
    }

    fn euler_rotation(&self) -> Quat {
        let r = (self.rows[ROTATION] + self.offsets[ROTATION]) * DEG_TO_RAD;
        Quat::from_euler(EulerRot::ZYX, r.z, r.y, r.x)
    }

    fn update_shape_rotation(&mut self, data: &EmpNode) {
        self.rotation = if (data.node_flags & node_flags::ALONG_VELOCITY) != 0 {
            let direction = self.velocity.normalize_or_zero();
            if direction == Vec3::ZERO {
                Quat::IDENTITY
            } else {
                Quat::from_rotation_arc(Vec3::Y, direction)
            }
        } else {
            self.euler_rotation()
        };
    }

    /// First the spin around the axis, then the rotation of the node.
    fn update_rotation(&mut self) {
        self.rotation = self.euler_rotation();
        if self.axis != Vec3::ZERO {
            // The game does not normalize an axis from the file; those are unit vectors.
            let axis = self.axis.normalize();
            self.rotation *= Quat::from_axis_angle(axis, self.spin_angle * DEG_TO_RAD);
        }
    }

    /// Moves the time on and tells whether the node runs (`EmParticleNode::Advance`).
    fn advance(&mut self, speed: i32) -> bool {
        self.time += speed;
        self.state = if self.time < 0 {
            NodeState::Waiting
        } else if self.time >= self.life {
            if self.looped {
                self.time -= self.life;
                NodeState::Running
            } else {
                NodeState::Finished
            }
        } else {
            NodeState::Running
        };
        self.time >= speed && self.state == NodeState::Running
    }

    fn update(&mut self, data: &EmpNode, context: &mut Context) {
        let short = (data.node_flags & node_flags::POSITION_ONLY) != 0;
        if self.advance(context.speed) {
            let previous = self.rows[LOCAL_POSITION];
            self.animate(data, context);
            if is_textured(data) {
                if short || (data.node_flags & node_flags::SIZES) == 0 {
                    self.rows[SIZE] = Vec3::splat(self.rows[SIZE].x).extend(0.0);
                }
                if short || (data.node_flags & node_flags::COLOR2) == 0 {
                    self.rows[COLOR2] = self.rows[COLOR];
                }
                for (texture, data) in self.textures.iter_mut().zip(&data.textures) {
                    texture.update(data, context.speed as f32 / ONE as f32, context.rng);
                }
            }
            self.position +=
                (self.rows[LOCAL_POSITION] - previous).truncate() + self.velocity * context.step;
            if !short && !is_textured(data) {
                self.update_shape_rotation(data);
            }
            if data.kind == node_kind::RIBBON_203 {
                self.update_line();
            }
        }
        if !short && is_textured(data) && self.state == NodeState::Running {
            let speed = self.rows[ROTATION].w + self.spin_speed_offset;
            let step = context.speed as f32 / ONE as f32;
            self.spin_angle += if self.spin_reverse { -speed } else { speed } * step;
            self.update_rotation();
        }
    }

    fn animate(&mut self, data: &EmpNode, context: &Context) {
        let share = (i64::from(self.time) * i64::from(self.life_step)) >> 16;
        let time = ((share * i64::from(100 << 16)) >> 16) as i32;
        let mut modifiers = std::mem::take(&mut self.modifiers);
        for (modifier, data) in modifiers.iter_mut().zip(&data.modifiers) {
            animate(&mut modifier.values, data, time);
            apply_modifier(self, data.kind, modifier, context);
        }
        self.modifiers = modifiers;
        animate(&mut self.rows, &data.animation, time);
    }

    fn world_position(&self, scale: f32) -> Vec3 {
        self.instance.position
            + self
                .instance
                .matrix
                .transform_vector3(self.position * scale)
    }

    /// A stand-in: the code that adds the points of a `0x203` node is not decompiled.
    fn update_line(&mut self) {
        let place = self.world_position(1.0);
        if self
            .line
            .last()
            .is_none_or(|p| p.distance_squared(place) > 1e-6)
        {
            self.line.push(place);
            if self.line.len() > MAX_LINE_POINTS {
                self.line.remove(0);
            }
        }
    }

    /// How many nodes start now (`EmParticleNode::Emit`).
    fn emit_count(&mut self, data: &EmpNode, context: &mut Context) -> i32 {
        let speed = context.speed as f32 / ONE as f32;
        let mut count = 0;
        if data.interval == 0 {
            if self.emit_time > 0.0 {
                let amount = i32::from(data.amount) + context.random_int(data.amount_random.into());
                self.emit_time -= speed * amount as f32;
            }
            while self.emit_time <= 0.0 {
                self.emit_time += 1.0;
                count += 1;
            }
        } else {
            self.emit_time -= speed;
            if self.emit_time <= 0.0 {
                count = i32::from(data.amount) + context.random_int(data.amount_random.into());
                let interval =
                    i32::from(data.interval) + context.random_int(data.interval_random.into());
                self.emit_time = (self.emit_time + interval as f32).max(0.0);
            }
        }
        count
    }

    /// Where a new node starts and how fast it is (`Place` of the types).
    fn place(&mut self, data: &EmpNode, rng: &mut VfxRng) -> (Vec3, Vec3) {
        let size = self.rows[SIZE];
        let ranges = self.offsets[SIZE];
        match data.kind {
            node_kind::EMITTER_0 => {
                let least = ((size.z + ranges.z) * DEG_TO_RAD).cos();
                let y = rng.next_f32() * (1.0 - least) + least;
                let radius = (1.0 - y * y).max(0.0).sqrt();
                let (sine, cosine) = (rng.next_f32() * std::f32::consts::TAU).sin_cos();
                let direction = Vec3::new(cosine * radius, y, sine * radius).normalize_or_zero();
                let direction = self.rotation * direction;
                let offset = direction * (rng.next_f32() * ranges.x + size.x);
                let velocity = direction * (rng.next_f32() * ranges.y + size.y);
                (self.position + offset, velocity)
            }
            node_kind::EMITTER_1 => {
                let mut part = || rng.next_f32() - 0.5;
                let direction = Vec3::new(part(), part(), part()).normalize_or_zero();
                let offset = direction * (rng.next_f32() * ranges.x + size.x);
                let velocity = direction * (rng.next_f32() * ranges.y + size.y);
                (self.position + offset, velocity)
            }
            node_kind::EMITTER_2 | node_kind::EMITTER_3 => {
                let point = if data.kind == node_kind::EMITTER_2 {
                    self.place_on_outline(data, rng)
                } else {
                    self.place_in_area(data, rng)
                };
                // Away from the middle, turned from +Y by the angle.
                let axis = Vec3::Y.cross(point).normalize_or_zero();
                let angle = (rng.next_f32() * ranges.z + size.z) * DEG_TO_RAD;
                let direction = if axis == Vec3::ZERO {
                    // The rotation is not of length 1 then; its matrix leaves +Y alone.
                    Vec3::Y
                } else {
                    Quat::from_axis_angle(axis, angle) * Vec3::Y
                };
                let direction = self.rotation * direction;
                let offset = direction * (rng.next_f32() * ranges.x + size.x);
                let velocity = direction * (rng.next_f32() * ranges.y + size.y);
                (self.position + self.rotation * point + offset, velocity)
            }
            node_kind::EMITTER_4 => {
                let mut point = Vec3::ZERO;
                let mut normal = Vec3::Y;
                if let Some(model) = &data.emit_model
                    && !model.mesh_groups.is_empty()
                {
                    let group = rng.next_u32() as usize % model.mesh_groups.len();
                    let group = &model.mesh_groups[group];
                    if !group.vertices.is_empty() {
                        let vertex = rng.next_u32() as usize % group.vertices.len();
                        if matches!(group.vertex_flags, 0x43 | 0x47) {
                            point = Vec3::from(group.vertices[vertex].position);
                            normal = Vec3::from(group.vertices[vertex].normal);
                        }
                    }
                }
                let point = self.rotation * (point * (self.rows[COLOR].x + self.offsets[COLOR].x));
                let normal = self.rotation * normal;
                let offset = normal * (rng.next_f32() * ranges.x + size.x);
                let mut velocity = normal * (rng.next_f32() * ranges.y + size.y);
                if (data.node_flags & node_flags::INWARD) != 0 {
                    velocity = -velocity;
                }
                (self.position + point + offset, velocity)
            }
            _ => (self.position, self.velocity),
        }
    }

    /// Half the sizes of the shape of a `0x102` or `0x103` node.
    fn shape_size(&self) -> (f32, f32) {
        let size = self.rows[COLOR] + self.offsets[COLOR];
        (size.x, size.y)
    }

    fn place_on_outline(&mut self, data: &EmpNode, rng: &mut VfxRng) -> Vec3 {
        let (width, height) = self.shape_size();
        let in_order = (data.node_flags & node_flags::OUTLINE) != 0;
        if data.emit_shape != EmitShape::None && in_order {
            self.outline += data.emit_step;
            if self.outline >= 1.0 {
                self.outline -= 1.0;
            }
        }
        match data.emit_shape {
            EmitShape::Circle => {
                let mut part = rng.next_f32();
                if in_order {
                    part = self.outline;
                }
                let (sine, cosine) = (part * std::f32::consts::TAU).sin_cos();
                Vec3::new(sine * width, 0.0, -cosine * width)
            }
            EmitShape::Rectangle if in_order => {
                let part = self.outline;
                let outline = width * 4.0 + height * 4.0;
                let distance = part * outline;
                let x = if part < (width * 2.0 + height) / outline {
                    distance
                } else {
                    width * 4.0 - distance + height * 2.0
                };
                let z = if part < width / outline + 0.5 {
                    distance - width * 2.0
                } else {
                    outline - distance
                };
                Vec3::new(
                    x.min(width * 2.0).max(0.0) - width,
                    0.0,
                    z.min(height * 2.0).max(0.0) - height,
                )
            }
            EmitShape::Rectangle => {
                let random = rng.next_u32();
                let side = if (random as i32) < 0 { -1.0 } else { 1.0 };
                let along = rng.next_f32() * 2.0 - 1.0;
                if (random & 1) != 0 {
                    Vec3::new(side * width, 0.0, along * height)
                } else {
                    Vec3::new(along * width, 0.0, side * height)
                }
            }
            EmitShape::None => Vec3::ZERO,
        }
    }

    fn place_in_area(&self, data: &EmpNode, rng: &mut VfxRng) -> Vec3 {
        let (width, height) = self.shape_size();
        match data.emit_shape {
            EmitShape::Circle => {
                let radius = width * rng.next_f32();
                let (sine, cosine) = (rng.next_f32() * std::f32::consts::TAU).sin_cos();
                Vec3::new(sine * radius, 0.0, cosine * radius)
            }
            EmitShape::Rectangle => Vec3::new(
                (rng.next_f32() * 2.0 - 1.0) * width,
                0.0,
                (rng.next_f32() * 2.0 - 1.0) * height,
            ),
            EmitShape::None => Vec3::ZERO,
        }
    }
}

/// What a modifier does to its node. `EmParticleAnimation::Apply` (`0x180048c30`) is not
/// decompiled, so everything here is a guess from how the effects look.
fn apply_modifier(node: &mut Node, kind: u8, modifier: &Modifier, context: &Context) {
    let step = context.step;
    let [v0, v1, v2] = std::array::from_fn(|i| modifier.values[i] + modifier.random_offsets[i]);
    match kind {
        1 => node.position += v0.truncate() * step,
        2 => node.velocity += v0.truncate() * step,
        3 | 11 => node.velocity *= (1.0 - v0.x * step).clamp(0.0, 1.0),
        4 => node.velocity.y -= v0.x * step,
        5 => node.velocity += v0.truncate().normalize_or_zero() * (v1.x * step),
        7 => {
            let speed = node.velocity.length();
            if speed > 1e-5 {
                node.velocity *= (speed + v1.x * step).max(0.0) / speed;
            }
        }
        9 => {
            let phase = node.time as f32 / ONE as f32 * 0.15 * v2.y.max(1.0);
            let amplitude = v1.truncate() * (0.25 * step);
            node.position += Vec3::new(
                phase.sin() * amplitude.x,
                (phase * 1.3).cos() * amplitude.y,
                (phase * 0.7).sin() * amplitude.z,
            );
        }
        _ => node.position += v0.truncate().normalize_or_zero() * (v1.x * step),
    }
}

/// Makes the nodes of one `EMP_NODE` (`EmParticleEmitter` and its three kinds).
struct Emitter {
    /// Index of the `EMP_NODE` among its siblings.
    index: usize,
    /// Time of the node above at which the first node starts, 16 bits behind the point.
    start: i32,
    stopped: bool,
    /// Has had a node (`FLAG_UNK10`).
    started: bool,
    finished: bool,
    /// Only the emitters without one above look for the end (`FLAG_AUTO_FINISH`).
    root: bool,
    nodes: Vec<Node>,
    children: Vec<Emitter>,
}

impl Emitter {
    fn new(data: &EmpNode, index: usize, root: bool, context: &mut Context) -> Self {
        let start = i32::from(data.start) + context.random_int(data.start_random.into());
        Self {
            index,
            start: start << 16,
            stopped: false,
            started: false,
            finished: false,
            root,
            nodes: Vec::new(),
            children: data
                .children
                .iter()
                .enumerate()
                .map(|(i, child)| Self::new(child, i, false, context))
                .collect(),
        }
    }

    /// How many more nodes the emitter may have.
    fn room(&self, data: &EmpNode) -> i32 {
        let limit = if data.max_nodes > 0 {
            i32::from(data.max_nodes)
        } else {
            0xffff
        };
        (limit - self.nodes.len() as i32).max(0)
    }

    fn create_node(
        &mut self,
        data: &EmpNode,
        create: &Create,
        source: Option<&EmpNode>,
        instance: Instance,
        context: &mut Context,
    ) -> bool {
        if context.room == 0 {
            return false;
        }
        let Some(mut node) = Node::new(data, create, source, instance, context) else {
            return false;
        };
        context.room -= 1;
        self.started = true;
        let mut made = true;
        if is_shape(data) {
            if node.state == NodeState::Running {
                self.emit_shape(data, &mut node, context);
            }
        } else if !is_textured(data) {
            for child in &mut self.children {
                let child_data = &data.children[child.index];
                if child.start > 0 || child.room(child_data) == 0 {
                    continue;
                }
                let mut next = Create {
                    position: node.position,
                    ..*create
                };
                if (data.node_flags & node_flags::NO_PLACE) == 0 {
                    (next.position, next.velocity) = node.place(data, context.rng);
                }
                if !child.create_node(child_data, &next, Some(data), node.instance, context) {
                    made = false;
                    break;
                }
            }
        }
        self.nodes.push(node);
        made
    }

    fn update(&mut self, data: &EmpNode, context: &mut Context) {
        let shape = is_shape(data);
        if self.stopped && (shape || (data.node_flags & node_flags::LOOP) != 0) {
            for mut node in std::mem::take(&mut self.nodes) {
                if is_textured(data) {
                    self.emit_last(data, &mut node, context);
                }
            }
        }
        for node in &mut self.nodes {
            node.update(data, context);
        }

        if self.root {
            self.update_finished();
        }
        self.children.retain(|child| !child.finished);
        for child in &mut self.children {
            child.update(&data.children[child.index], context);
        }

        let mut nodes = std::mem::take(&mut self.nodes);
        nodes.retain_mut(|node| match node.state {
            NodeState::Waiting => true,
            NodeState::Running => {
                if shape {
                    if !self.emit_shape(data, node, context) {
                        self.stop();
                    }
                } else if !is_textured(data) {
                    self.emit_null(data, node, context);
                }
                true
            }
            NodeState::Finished => {
                self.emit_last(data, node, context);
                false
            }
        });
        self.nodes = nodes;
    }

    /// `EmParticleNodeEmitter::Emit`.
    fn emit_shape(&mut self, data: &EmpNode, node: &mut Node, context: &mut Context) -> bool {
        let count = node.emit_count(data, context);
        for child in &mut self.children {
            if node.time < child.start {
                continue;
            }
            let child_data = &data.children[child.index];
            for _ in 0..count.min(child.room(child_data)) {
                let (position, velocity) = node.place(data, context.rng);
                let create = Create {
                    position,
                    velocity,
                    wait: 0,
                };
                if !child.create_node(child_data, &create, Some(data), node.instance, context) {
                    return false;
                }
            }
        }
        true
    }

    /// `EmParticleNullEmitter::Emit`: one node of each emitter whose time has come.
    fn emit_null(&mut self, data: &EmpNode, node: &mut Node, context: &mut Context) {
        let before = node.time - context.speed;
        for child in &mut self.children {
            let child_data = &data.children[child.index];
            if before >= child.start || node.time < child.start || child.room(child_data) == 0 {
                continue;
            }
            let create = null_create(data, node, 0, context);
            if !child.create_node(child_data, &create, Some(data), node.instance, context) {
                return;
            }
        }
    }

    /// The nodes that start when a node has finished before their time (`EmitLast`).
    fn emit_last(&mut self, data: &EmpNode, node: &mut Node, context: &mut Context) {
        let count = if is_shape(data) {
            let count = i32::from(data.amount) + context.random_int(data.amount_random.into());
            if count == 0 {
                return;
            }
            count
        } else {
            1
        };
        for child in &mut self.children {
            let child_data = &data.children[child.index];
            let late = node.time > child.start;
            let (create, amount) = if is_shape(data) {
                if child.started && late {
                    continue;
                }
                let limit = if child_data.max_nodes > 0 {
                    child_data.max_nodes.into()
                } else {
                    0xffff
                };
                (None, count.min(limit))
            } else {
                if child.room(child_data) == 0 {
                    continue;
                }
                if is_textured(data) {
                    // These wait for their start time after the end of the node.
                    let create = Create {
                        position: node.position,
                        velocity: node.velocity,
                        wait: child.start,
                    };
                    (Some(create), 1)
                } else {
                    if late {
                        continue;
                    }
                    let wait = child.start - node.time;
                    (Some(null_create(data, node, wait, context)), 1)
                }
            };
            for _ in 0..amount {
                let create = create.unwrap_or_else(|| {
                    let (position, velocity) = node.place(data, context.rng);
                    Create {
                        position,
                        velocity,
                        wait: (child.start - node.time).max(0),
                    }
                });
                if !child.create_node(child_data, &create, Some(data), node.instance, context) {
                    break;
                }
            }
        }
    }

    fn stop(&mut self) {
        self.stopped = true;
        for child in &mut self.children {
            child.stop();
        }
    }

    fn update_finished(&mut self) -> bool {
        if !(self.stopped || self.started) || !self.nodes.is_empty() {
            return false;
        }
        let mut finished = true;
        for child in &mut self.children {
            finished &= child.update_finished();
            if !child.started {
                child.finish_leaves();
            }
        }
        self.finished |= finished;
        finished
    }

    fn finish_leaves(&mut self) {
        if self.children.is_empty() {
            self.finished = true;
        }
        for child in &mut self.children {
            child.finish_leaves();
        }
    }

    fn set_matrix(&mut self, matrix: Mat4, with_children: bool) {
        for node in &mut self.nodes {
            node.instance.set_matrix(matrix);
        }
        if with_children {
            for child in &mut self.children {
                child.set_matrix(matrix, true);
            }
        }
    }

    fn node_count(&self) -> usize {
        self.nodes.len() + self.children.iter().map(Self::node_count).sum::<usize>()
    }
}

/// Where a node of type `0` starts one below it.
fn null_create(data: &EmpNode, node: &mut Node, wait: i32, context: &mut Context) -> Create {
    let (position, velocity) = if (data.node_flags & node_flags::NO_PLACE) != 0 {
        (node.position, node.velocity)
    } else {
        node.place(data, context.rng)
    };
    Create {
        position,
        velocity,
        wait,
    }
}

/// One live `#EMP` particle effect instance (`XG::Game::Vfx::Particle`).
pub struct ParticleInstance {
    pub effect_id: u32,
    pub package_key: (i16, i32),
    pub resource_index: usize,
    pub transform: EffectTransform,
    pub emp: Arc<EmpFile>,
    emitters: Vec<Emitter>,
    rng: VfxRng,
    stopped: bool,
    /// Whether a new effect of the same kind close by ends this one.
    pub replaceable: bool,
    /// Frames until it ends for that reason.
    pub time_left: Option<f32>,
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
        let mut context = Context {
            speed: ONE,
            step: 0.0,
            rng: &mut rng,
            room: MAX_PARTICLE_NODES,
        };
        // In the game the nodes that start with the particle get the place of the effect in
        // its first update; here they have it from the start.
        let instance = Instance::new(transform.particle_matrix());
        let mut emitters = Vec::with_capacity(emp.roots.len());
        for (index, data) in emp.roots.iter().enumerate() {
            let mut emitter = Emitter::new(data, index, true, &mut context);
            let create = Create {
                wait: emitter.start,
                ..Create::default()
            };
            emitter.create_node(data, &create, None, instance, &mut context);
            emitters.push(emitter);
        }
        Self {
            effect_id,
            package_key,
            resource_index,
            transform,
            emp,
            emitters,
            rng,
            stopped: false,
            replaceable: false,
            time_left: None,
            finished: false,
        }
    }

    pub fn stop(&mut self) {
        self.transform.stop();
        self.stopped = true;
        for emitter in &mut self.emitters {
            emitter.stop();
        }
    }

    pub fn update(&mut self, step: f32) {
        if self.transform.released {
            self.finished = true;
            return;
        }
        if self.transform.stopped && !self.stopped {
            self.stop();
        }
        // The nodes of the emitters below the first ones stay where they started, unless the
        // effect asks to move them too.
        let matrix = self.transform.particle_matrix();
        let with_children =
            (self.transform.flags_a4 & toki_formats::eepk::flags20::UPDATE_MATRIX) != 0;
        for emitter in &mut self.emitters {
            emitter.set_matrix(matrix, with_children);
        }
        if step <= 0.0 {
            return;
        }
        let nodes: usize = self.emitters.iter().map(Emitter::node_count).sum();
        let mut context = Context {
            speed: (step * ONE as f32) as i32,
            step: step / 60.0,
            rng: &mut self.rng,
            room: MAX_PARTICLE_NODES.saturating_sub(nodes),
        };
        self.emitters.retain(|emitter| !emitter.finished);
        for emitter in &mut self.emitters {
            emitter.update(&self.emp.roots[emitter.index], &mut context);
        }
        self.finished = self.emitters.is_empty();
    }

    /// Builds `VfxVertex` draw batches grouped by `(material_index, texture_index)`.
    pub fn build_batches(&self, camera: &VfxCamera) -> Vec<ParticleDrawBatch> {
        if !self.transform.visible || self.finished {
            return Vec::new();
        }
        let mut batches = Vec::new();
        // Moves the nodes away from the viewer.
        let away =
            (self.transform.world_matrix.w_axis.truncate() - camera.position).normalize_or_zero();
        let view = DrawView {
            camera,
            away,
            scale: self.transform.particle_scale,
        };
        for emitter in &self.emitters {
            view.draw_emitter(&self.emp.roots[emitter.index], emitter, &mut batches);
        }
        batches.sort_by_key(|b| b.order);
        batches
    }
}

pub struct ParticleDrawBatch {
    pub order: u32,
    pub material_index: i16,
    /// The textures with how U and V repeat.
    pub textures: [Option<(u8, [TextureAddress; 2])>; 2],
    pub vertices: Vec<VfxVertex>,
    pub indices: Vec<u32>,
}

/// Corners in the order upper left, upper right, lower left and lower right.
struct Quad {
    corners: [Vec3; 4],
    normals: [Vec3; 4],
}

impl Quad {
    /// `upper` and `lower` are half as wide as the two edges, `side` is half the height.
    fn new(position: Vec3, upper: Vec3, lower: Vec3, side: Vec3) -> Self {
        let normals = [side - upper, side + upper, -lower - side, lower - side];
        Self {
            corners: normals.map(|n| position + n),
            normals,
        }
    }

    /// Halfway to one common direction, which makes the light softer.
    fn bend_normals(mut self, direction: Vec3) -> Self {
        self.normals = self.normals.map(|n| (n + direction) * 0.5);
        self
    }
}

/// The values of a node that the vertices of all types share.
struct Look {
    size: Vec3,
    upper: [f32; 4],
    lower: [f32; 4],
    uv0: [[f32; 2]; 4],
    uv1: [[f32; 2]; 4],
}

struct DrawView<'a> {
    camera: &'a VfxCamera,
    away: Vec3,
    scale: f32,
}

impl DrawView<'_> {
    fn draw_emitter(&self, data: &EmpNode, emitter: &Emitter, out: &mut Vec<ParticleDrawBatch>) {
        if is_textured(data) && (data.node_flags & node_flags::HIDDEN) == 0 {
            for node in &emitter.nodes {
                if node.state == NodeState::Running {
                    self.draw_node(data, node, batch_for(out, data));
                }
            }
        }
        for child in &emitter.children {
            self.draw_emitter(&data.children[child.index], child, out);
        }
    }

    fn draw_node(&self, data: &EmpNode, node: &Node, batch: &mut ParticleDrawBatch) {
        let position = node.world_position(self.scale) + self.away * data.depth_shift;
        let full = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        let uv0 = node.textures.first().map_or(full, |t| t.corners);
        // The vertices hold their colors in 8 bits each.
        let color = |row: usize| {
            (node.rows[row] + node.offsets[row])
                .clamp(Vec4::ZERO, Vec4::ONE)
                .to_array()
        };
        let look = Look {
            size: (node.rows[SIZE] + node.offsets[SIZE]).truncate(),
            upper: color(COLOR),
            lower: color(COLOR2),
            uv0,
            uv1: node.textures.get(1).map_or(uv0, |t| t.corners),
        };
        let size = look.size * self.scale;
        let to_viewer = -self.camera.forward;
        let rotated = node.instance.matrix * Mat4::from_quat(node.rotation);
        match data.kind {
            node_kind::DIRECTIONAL => {
                let direction = node
                    .instance
                    .matrix
                    .transform_vector3(node.velocity)
                    .normalize_or_zero();
                // From the position along the velocity, as wide as the viewer sees it.
                let half = direction * size.y;
                let side = direction.cross(self.camera.forward).normalize_or_zero();
                let quad = Quad::new(position + half, side * size.x, side * size.z, half);
                push_quad(batch, &quad.bend_normals(to_viewer), &look);
            }
            node_kind::AXIS_QUAD => {
                let x = rotated.x_axis.truncate();
                let quad = Quad::new(
                    position,
                    x * size.x,
                    x * size.z,
                    rotated.y_axis.truncate() * size.y,
                );
                push_quad(batch, &quad.bend_normals(to_viewer), &look);
            }
            node_kind::RIBBON_203 if node.line.len() >= 2 => {
                self.push_line(node, &look, size.x, batch);
            }
            node_kind::CONE => push_ring(data, position, rotated, size, &look, batch),
            node_kind::MESH => {
                let world = Mat4::from_translation(position)
                    * Mat4::from_mat3(glam::Mat3::from_mat4(rotated))
                    * Mat4::from_scale(size * 2.0);
                push_mesh(data, world, node, &look, batch);
            }
            _ => {
                let (right, up) = if (data.node_flags & node_flags::UPRIGHT) != 0
                    && data.kind == node_kind::BILLBOARD
                {
                    let middle = node.instance.matrix.w_axis.truncate();
                    let direction = (middle - position).normalize_or_zero();
                    let right = Vec3::Y.cross(direction).normalize_or_zero();
                    (right, direction.cross(right))
                } else {
                    (self.camera.right, self.camera.up)
                };
                let (sine, cosine) = (node.spin_angle * DEG_TO_RAD).sin_cos();
                let x = right * cosine + up * sine;
                let y = right * -sine + up * cosine;
                let quad = Quad::new(position, x * size.x, x * size.z, y * size.y);
                push_quad(batch, &quad.bend_normals(to_viewer), &look);
            }
        }
    }

    /// Type `0x203`, a strip along the last places of the node. A stand-in: the game's code
    /// is not decompiled.
    fn push_line(&self, node: &Node, look: &Look, half_width: f32, batch: &mut ParticleDrawBatch) {
        let points = &node.line;
        let base = batch.vertices.len() as u32;
        for (i, &point) in points.iter().enumerate() {
            let part = i as f32 / (points.len() - 1) as f32;
            let next = points[(i + 1).min(points.len() - 1)];
            let direction =
                (next - points[(i + 1).min(points.len() - 1) - 1]).normalize_or(Vec3::Y);
            let view = (self.camera.position - point).normalize_or(Vec3::Z);
            let side = direction.cross(view).normalize_or(self.camera.right) * half_width;
            let color = Vec4::from(look.lower)
                .lerp(Vec4::from(look.upper), part)
                .to_array();
            let row = |uv: &[[f32; 2]; 4]| uv[0][1] + (uv[2][1] - uv[0][1]) * (1.0 - part);
            for (corner, side) in [(0, -side), (1, side)] {
                batch.vertices.push(VfxVertex {
                    position: (point + side).to_array(),
                    normal: view.to_array(),
                    tangent: direction.to_array(),
                    uv0: [look.uv0[corner][0], row(&look.uv0)],
                    uv1: [look.uv1[corner][0], row(&look.uv1)],
                    color,
                });
            }
        }
        push_strip_indices(batch, base, points.len() as u32 - 1);
    }
}

fn batch_for<'a>(
    batches: &'a mut Vec<ParticleDrawBatch>,
    data: &EmpNode,
) -> &'a mut ParticleDrawBatch {
    let textures = [0, 1].map(|i| data.textures.get(i).map(|t| (t.texture_index, t.address)));
    let found = batches.iter().position(|b| {
        b.order == data.batch_order
            && b.material_index == data.material_index
            && b.textures == textures
    });
    let index = found.unwrap_or_else(|| {
        batches.push(ParticleDrawBatch {
            order: data.batch_order,
            material_index: data.material_index,
            textures,
            vertices: Vec::new(),
            indices: Vec::new(),
        });
        batches.len() - 1
    });
    &mut batches[index]
}

fn push_quad(batch: &mut ParticleDrawBatch, quad: &Quad, look: &Look) {
    let base = batch.vertices.len() as u32;
    for i in 0..4 {
        // Along the two sides that go down from the upper corners.
        let side = i & 1;
        let tangent = (quad.corners[side + 2] - quad.corners[side]).normalize_or_zero();
        batch.vertices.push(VfxVertex {
            position: quad.corners[i].to_array(),
            normal: quad.normals[i].to_array(),
            tangent: tangent.to_array(),
            uv0: look.uv0[i],
            uv1: look.uv1[i],
            color: if i < 2 { look.upper } else { look.lower },
        });
    }
    push_strip_indices(batch, base, 1);
}

/// The triangles of pairs of vertices.
fn push_strip_indices(batch: &mut ParticleDrawBatch, base: u32, count: u32) {
    for i in 0..count {
        let k = base + i * 2;
        batch
            .indices
            .extend_from_slice(&[k, k + 1, k + 2, k + 2, k + 1, k + 3]);
    }
}

/// Type `0x205`, a ring around the z axis of the node with the radii `size.x` and `size.z`.
/// A stand-in: of the game's code only the spin and the number of vertices are known.
fn push_ring(
    data: &EmpNode,
    position: Vec3,
    matrix: Mat4,
    size: Vec3,
    look: &Look,
    batch: &mut ParticleDrawBatch,
) {
    let segments = data.segment_count.clamp(3, 64) as u32;
    let axes = glam::Mat3::from_mat4(matrix);
    let outer = size.x.abs();
    let inner = if size.z < 0.0 {
        (outer + size.z).max(0.0)
    } else {
        size.z
    };
    let base = batch.vertices.len() as u32;
    for i in 0..=segments {
        let part = i as f32 / segments as f32;
        let (sine, cosine) = (part * std::f32::consts::TAU).sin_cos();
        let radial = axes * Vec3::new(cosine, sine, 0.0);
        let depth = axes.z_axis * size.y;
        let column = |uv: &[[f32; 2]; 4]| uv[0][0] + (uv[1][0] - uv[0][0]) * part;
        for (row, place, color) in [
            (0, radial * outer + depth, look.upper),
            (2, radial * inner - depth, look.lower),
        ] {
            batch.vertices.push(VfxVertex {
                position: (position + place).to_array(),
                normal: axes.z_axis.normalize_or(Vec3::Z).to_array(),
                tangent: radial.normalize_or(Vec3::X).to_array(),
                uv0: [column(&look.uv0), look.uv0[row][1]],
                uv1: [column(&look.uv1), look.uv1[row][1]],
                color,
            });
        }
    }
    push_strip_indices(batch, base, segments);
}

/// Type `0x204`. The game gives its shader the colors and the parts of the textures as
/// constants; here they are in the vertices.
fn push_mesh(data: &EmpNode, world: Mat4, node: &Node, look: &Look, batch: &mut ParticleDrawBatch) {
    let Some(group) = data.mesh.as_ref().and_then(|m| m.mesh_groups.first()) else {
        return;
    };
    let Some(mesh) = group.meshes.first() else {
        return;
    };
    let base = batch.vertices.len() as u32;
    let rect = |i: usize| {
        node.textures
            .get(i)
            .map_or([0.0, 0.0, 1.0, 1.0], |t| t.rect)
    };
    let (rect0, rect1) = (rect(0), rect(usize::from(node.textures.len() > 1)));
    let place =
        |uv: [f32; 2], r: [f32; 4]| [r[0] + uv[0] * (r[2] - r[0]), r[1] + uv[1] * (r[3] - r[1])];
    for vertex in &group.vertices {
        let color = Vec4::from(vertex.color.map(|c| f32::from(c) / 255.0));
        let normal = world.transform_vector3(Vec3::from(vertex.normal));
        let tangent = world.transform_vector3(Vec3::from(vertex.tangent));
        batch.vertices.push(VfxVertex {
            position: world
                .transform_point3(Vec3::from(vertex.position))
                .to_array(),
            normal: normal.normalize_or(Vec3::Y).to_array(),
            tangent: tangent.normalize_or(Vec3::X).to_array(),
            uv0: place(vertex.uv, rect0),
            uv1: place(vertex.uv, rect1),
            color: (color * Vec4::from(look.upper)).to_array(),
        });
    }
    batch.indices.extend(
        mesh.indices
            .iter()
            .filter(|&&i| (i as usize) < group.vertices.len())
            .map(|&i| base + i),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::eepk::SpawnEntry;
    use toki_formats::emp::{EmpInterpolation, EmpTrack};

    fn dummy_node(name: &str, kind: u16, life: i16, interval: u8, amount: i16) -> EmpNode {
        EmpNode {
            name: name.to_owned(),
            node_flags: 0,
            kind,
            max_nodes: 0,
            life,
            life_random: 0,
            start: 0,
            start_random: 0,
            interval,
            interval_random: 0,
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
            emit: [(0.0, 0.0); 5],
            emit_shape: EmitShape::Circle,
            emit_step: 0.0,
            emit_model: None,
            batch_order: 0,
            depth_shift: 0.0,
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
            division_count: 0,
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

    fn camera() -> VfxCamera {
        let eye = Vec3::new(0.0, 1.0, -5.0);
        VfxCamera::from_view_proj(
            glam::camera::lh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y),
            glam::camera::lh::proj::directx::perspective(0.785, 1.0, 0.1, 200.0),
            eye,
        )
    }

    fn particle(root: EmpNode) -> ParticleInstance {
        let emp = Arc::new(EmpFile {
            version: 0x92C0,
            flags: 0,
            roots: vec![root],
        });
        ParticleInstance::new(9, (0, 0), 0, dummy_transform(), emp, 123)
    }

    fn below(inst: &ParticleInstance) -> &[Node] {
        inst.emitters
            .first()
            .and_then(|e| e.children.first())
            .map_or(&[], |e| &e.nodes)
    }

    /// Without an interval, the amount counts for every frame.
    #[test]
    fn interval_zero_emits_the_amount_in_every_frame() {
        let mut root = dummy_node("directional", node_kind::EMITTER_0, 4, 0, 5);
        root.children
            .push(dummy_node("child", node_kind::BILLBOARD, 20, 0, 1));
        let mut inst = particle(root);
        let counts: Vec<_> = (0..5)
            .map(|_| {
                inst.update(1.0);
                below(&inst).len()
            })
            .collect();
        // Three frames of life; the one in which it ends makes no more.
        assert_eq!(counts, [5, 10, 15, 15, 15]);
    }

    #[test]
    fn interval_emits_bursts_up_to_the_limit() {
        let mut root = dummy_node("omni", node_kind::EMITTER_1, 20, 3, 2);
        let mut child = dummy_node("child", node_kind::BILLBOARD, 100, 0, 1);
        child.max_nodes = 5;
        root.children.push(child);
        let mut inst = particle(root);
        let counts: Vec<_> = (0..8)
            .map(|_| {
                inst.update(1.0);
                below(&inst).len()
            })
            .collect();
        // The time of the first burst counts for the interval, so the second one is early.
        assert_eq!(counts, [2, 2, 4, 4, 4, 5, 5, 5]);
    }

    #[test]
    fn null_node_starts_each_child_once_at_its_time() {
        let mut root = dummy_node("null", node_kind::EMPTY, 10, 0, 1);
        root.children
            .push(dummy_node("now", node_kind::BILLBOARD, 50, 0, 1));
        let mut later = dummy_node("later", node_kind::BILLBOARD, 50, 0, 1);
        later.start = 3;
        root.children.push(later);
        let mut inst = particle(root);
        let counts: Vec<_> = (0..4)
            .map(|_| {
                inst.update(1.0);
                let children = &inst.emitters[0].children;
                (children[0].nodes.len(), children[1].nodes.len())
            })
            .collect();
        assert_eq!(counts, [(1, 0), (1, 0), (1, 1), (1, 1)]);
    }

    /// A node with a life of one frame ends in its first update and still starts the rest.
    #[test]
    fn short_null_node_hands_over_what_is_left() {
        let mut root = dummy_node("null", node_kind::EMPTY, 1, 0, 1);
        let mut later = dummy_node("later", node_kind::BILLBOARD, 5, 0, 1);
        later.start = 3;
        root.children.push(later);
        let mut inst = particle(root);
        inst.update(1.0);
        assert_eq!(below(&inst)[0].state, NodeState::Waiting);
        inst.update(1.0);
        inst.update(1.0);
        assert_eq!(below(&inst)[0].state, NodeState::Running);
        for _ in 0..8 {
            inst.update(1.0);
        }
        assert!(inst.finished);
    }

    #[test]
    fn element_starts_its_children_when_it_ends() {
        let mut root = dummy_node("first", node_kind::BILLBOARD, 3, 0, 1);
        root.children
            .push(dummy_node("second", node_kind::BILLBOARD, 3, 0, 1));
        let mut inst = particle(root);
        inst.update(1.0);
        inst.update(1.0);
        assert!(below(&inst).is_empty());
        inst.update(1.0);
        assert_eq!(below(&inst).len(), 1);
    }

    #[test]
    fn stop_ends_loops_and_emitters() {
        let mut root = dummy_node("cone", node_kind::EMITTER_0, 10, 1, 1);
        root.node_flags = node_flags::LOOP;
        root.children
            .push(dummy_node("child", node_kind::BILLBOARD, 4, 0, 1));
        let mut inst = particle(root);
        for _ in 0..30 {
            inst.update(1.0);
        }
        assert!(!inst.finished);
        inst.stop();
        inst.update(1.0);
        assert!(inst.emitters[0].nodes.is_empty());
        assert!(!below(&inst).is_empty(), "the last nodes live on");
        for _ in 0..6 {
            inst.update(1.0);
        }
        assert!(inst.finished);
    }

    #[test]
    fn only_first_nodes_follow_unless_asked() {
        for (flag, follows) in [
            (0, false),
            (toki_formats::eepk::flags20::UPDATE_MATRIX, true),
        ] {
            let mut root = dummy_node("null", node_kind::EMPTY, 50, 0, 1);
            root.children
                .push(dummy_node("child", node_kind::BILLBOARD, 50, 0, 1));
            let mut inst = particle(root);
            inst.transform.flags_a4 = flag;
            inst.update(1.0);
            inst.transform.world_matrix = Mat4::from_translation(Vec3::X * 3.0);
            inst.update(1.0);
            assert_eq!(inst.emitters[0].nodes[0].world_position(1.0), Vec3::X * 3.0);
            let expected = if follows { Vec3::X * 3.0 } else { Vec3::ZERO };
            assert_eq!(below(&inst)[0].world_position(1.0), expected);
        }
    }

    #[test]
    fn sizes_are_half_the_edges() {
        let mut root = dummy_node("plane", node_kind::BILLBOARD, 50, 0, 1);
        root.node_flags = node_flags::SIZES;
        (root.size_x, root.size_y, root.size_z) = (1.0, 2.0, 3.0);
        let mut inst = particle(root);
        inst.transform.particle_scale = 2.0;
        inst.update(1.0);
        let batch = &inst.build_batches(&camera())[0];
        let corner = |i: usize| Vec3::from(batch.vertices[i].position);
        assert!((corner(0).distance(corner(1)) - 4.0).abs() < 1e-4);
        assert!((corner(2).distance(corner(3)) - 12.0).abs() < 1e-4);
        let middle = |a, b| (corner(a) + corner(b)) * 0.5;
        assert!((middle(0, 1).distance(middle(2, 3)) - 8.0).abs() < 1e-4);
    }

    #[test]
    fn velocity_quad_starts_at_the_node() {
        let mut root = dummy_node("cone", node_kind::EMITTER_0, 5, 1, 1);
        root.emit[1] = (6.0, 0.0);
        let mut child = dummy_node("spark", node_kind::DIRECTIONAL, 20, 0, 1);
        child.size_x = 0.5;
        root.children.push(child);
        let mut inst = particle(root);
        inst.update(1.0);
        inst.update(1.0);
        let batch = &inst.build_batches(&camera())[0];
        let low = Vec3::from(batch.vertices[2].position) + Vec3::from(batch.vertices[3].position);
        let high = Vec3::from(batch.vertices[0].position) + Vec3::from(batch.vertices[1].position);
        // Six metres a second for one frame, and twice the half length of the quad.
        assert!((low * 0.5 - Vec3::Y * 0.1).length() < 1e-4, "{low:?}");
        assert!((high * 0.5 - Vec3::Y * 1.1).length() < 1e-4, "{high:?}");
    }

    fn placed(data: &EmpNode, count: usize) -> Vec<(Vec3, Vec3)> {
        let mut rng = VfxRng(7);
        let mut context = Context {
            speed: ONE,
            step: 0.0,
            rng: &mut rng,
            room: 1,
        };
        let instance = Instance::new(Mat4::IDENTITY);
        let mut node = Node::new(data, &Create::default(), None, instance, &mut context).unwrap();
        (0..count).map(|_| node.place(data, &mut rng)).collect()
    }

    #[test]
    fn cone_keeps_its_angle() {
        let mut data = dummy_node("cone", node_kind::EMITTER_0, 10, 1, 1);
        data.emit = [(2.0, 0.0), (3.0, 0.0), (30.0, 0.0), (0.0, 0.0), (0.0, 0.0)];
        for (position, velocity) in placed(&data, 200) {
            assert!((position.length() - 2.0).abs() < 1e-4);
            assert!((velocity.length() - 3.0).abs() < 1e-4);
            assert!(position.normalize().y >= 30f32.to_radians().cos() - 1e-4);
        }
    }

    #[test]
    fn edge_is_a_circle_with_the_fourth_value_as_radius() {
        let mut data = dummy_node("edge", node_kind::EMITTER_2, 10, 1, 1);
        data.emit = [(0.0, 0.0), (6.0, 0.0), (90.0, 0.0), (2.5, 0.0), (0.0, 0.0)];
        for (position, velocity) in placed(&data, 50) {
            assert!((position.length() - 2.5).abs() < 1e-4);
            assert!(position.y.abs() < 1e-5);
            // At 90 degrees they move away from the middle.
            assert!((velocity - position.normalize() * 6.0).length() < 1e-3);
        }
        data.emit[2].0 = 0.0;
        for (_, velocity) in placed(&data, 5) {
            assert!((velocity - Vec3::Y * 6.0).length() < 1e-4);
        }
    }

    #[test]
    fn rectangle_outline_goes_round_in_order() {
        let mut data = dummy_node("edge", node_kind::EMITTER_2, 10, 1, 1);
        data.emit[3].0 = 1.0;
        data.emit[4].0 = 2.0;
        data.emit_shape = EmitShape::Rectangle;
        data.node_flags = node_flags::OUTLINE;
        data.emit_step = 1.0 / 12.0;
        let points = placed(&data, 12);
        for (p, _) in &points {
            let on_edge = (p.x.abs() - 1.0).abs() < 1e-4 || (p.z.abs() - 2.0).abs() < 1e-4;
            assert!(on_edge && p.x.abs() < 1.001 && p.z.abs() < 2.001, "{p:?}");
        }
        for pair in points.windows(2) {
            assert!((pair[0].0.distance(pair[1].0) - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn tracks_run_over_the_life_of_the_node() {
        let mut root = dummy_node("plane", node_kind::BILLBOARD, 11, 0, 1);
        root.animation.tracks.push(EmpTrack {
            parameter: 2,
            component: 0,
            interpolation: EmpInterpolation::Linear,
            looped: false,
            random_range: 0.0,
            duration: 101,
            keys: vec![0, 100],
            values: vec![0.0, 1.0],
        });
        let mut inst = particle(root);
        for _ in 0..5 {
            inst.update(1.0);
        }
        // Five of the ten frames between the first and the last one.
        let size = inst.emitters[0].nodes[0].rows[SIZE];
        assert!((size.truncate() - Vec3::splat(0.5)).length() < 1e-3);
    }
}

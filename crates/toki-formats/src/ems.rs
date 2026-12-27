//! `#EMS`: sprite layouts of the Eva engine, such as the battle HUD.
//!
//! A file holds trees of nodes. Most nodes have an *action*: a rectangle with
//! animated tracks for its place, size, colour and texture cell. Drawing a tree
//! at a frame gives [`Sprite`]s, back to front. The textures are in an `.emb`
//! beside the file, and a cell names one by its index.
//!
//! From the decomp: `Eva/IEmSpriteNode.cpp`, `IEmSpriteAction.cpp`,
//! `EmSpriteAccum.cpp` and `EmSpriteControl.cpp` in `xgcore`.

use std::collections::HashMap;

use crate::bin_util::*;
use crate::{FormatError, Result};

/// Bytes of one value, in every kind of track.
const VALUE_SIZE: usize = 0x20;
const KEY_SIZE: usize = 4;
const MATERIAL_EX_SIZE: usize = 0x40;
const NAME_SIZE: usize = 32;
/// Deeper trees are taken for a loop in a broken file. The game's stay below 10.
const MAX_DEPTH: usize = 64;

/// Node flags.
const HIDE_ACTION: u32 = 0x10000;
/// Action flags.
const UV_FULL: u32 = 0x400;
const UV_255: u32 = 0x800;
const RECT_FROM_TEXTURE: u32 = 0x1000;
/// Flags of the tracks handed to the children: take the action's own track.
const LOCAL_BASE_MOTION: u32 = 0x08;
const LOCAL_BASE_TRANS: u32 = 0x10;
const LOCAL_BASE_MATERIAL: u32 = 0x20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interpolation {
    Step,
    Linear,
    Spline,
}

#[derive(Debug, Clone, Copy)]
struct Key {
    frame: i16,
    interpolation: Interpolation,
}

/// Keyed values. Between two keys the first one says how to interpolate.
#[derive(Debug, Clone)]
struct Track<T> {
    keys: Vec<Key>,
    values: Vec<T>,
    frame_count: i16,
    loops: bool,
}

/// Where a frame falls in a track.
struct Place {
    /// The keys before, at, after and two after the frame.
    keys: [usize; 4],
    /// The way from the key to the next one, 0 to 1.
    rate: f32,
    interpolation: Interpolation,
}

impl<T: Copy> Track<T> {
    fn parse(
        d: &[u8],
        header: TrackHeader,
        read: impl Fn(&[u8], usize) -> Result<T>,
    ) -> Result<Option<Self>> {
        let count = usize::try_from(header.count).unwrap_or(0);
        if header.keys == 0 || count == 0 {
            return Ok(None);
        }
        check(d, header.keys, count * KEY_SIZE)?;
        check(d, header.values, count * VALUE_SIZE)?;
        let mut keys = Vec::with_capacity(count);
        let mut values = Vec::with_capacity(count);
        for i in 0..count {
            let key = header.keys + i * KEY_SIZE;
            keys.push(Key {
                frame: i16_at(d, key)?,
                interpolation: match u16_at(d, key + 2)? {
                    0 => Interpolation::Step,
                    1 => Interpolation::Linear,
                    2 => Interpolation::Spline,
                    _ => return Err(FormatError::Unsupported("#EMS key interpolation")),
                },
            });
            values.push(read(d, i)?);
        }
        Ok(Some(Self {
            keys,
            values,
            frame_count: header.frames,
            loops: header.loops,
        }))
    }

    /// `EmSpriteControl::calcCurrentFrame`, `UpdateKey`, `GetInterpolationRate`.
    fn place(&self, frame: f32) -> Place {
        let end = f32::from(self.frame_count);
        let frame = if self.loops && end > 0.0 {
            frame.rem_euclid(end)
        } else {
            frame.clamp(0.0, end.max(0.0))
        };
        let count = self.keys.len();
        let reached = |k: &Key| f32::from(k.frame) <= frame.floor();
        let key = self.keys.iter().rposition(reached).unwrap_or(0);
        let next = (key + 1) % count;
        let start = f32::from(self.keys[key].frame);
        let stop = if next > key {
            f32::from(self.keys[next].frame)
        } else {
            end
        };
        let rate = if stop > start {
            (frame - start) / (stop - start)
        } else {
            0.0
        };
        Place {
            keys: [(key + count - 1) % count, key, next, (key + 2) % count],
            rate,
            interpolation: self.keys[key].interpolation,
        }
    }

    fn at(&self, frame: f32, lerp: impl Fn(T, T, f32) -> T) -> T {
        let place = self.place(frame);
        let [_, a, b, _] = place.keys.map(|k| self.values[k]);
        match place.interpolation {
            Interpolation::Linear => lerp(a, b, place.rate),
            _ => a,
        }
    }
}

struct TrackHeader {
    count: i16,
    frames: i16,
    keys: usize,
    values: usize,
    loops: bool,
}

type Trans = [f32; 3];

/// The scale of the children's places, the scale of the rectangle, and the
/// turn in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Motion {
    trans_scale: [f32; 2],
    scale: [f32; 2],
    rotate: f32,
}

impl Motion {
    const DEFAULT: Self = Self {
        trans_scale: [1.0; 2],
        scale: [1.0; 2],
        rotate: 0.0,
    };

    fn lerp(a: Self, b: Self, t: f32) -> Self {
        Self {
            trans_scale: mix(a.trans_scale, b.trans_scale, t),
            scale: mix(a.scale, b.scale, t),
            rotate: a.rotate * (1.0 - t) + b.rotate * t,
        }
    }
}

/// How a sprite is laid over the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blend {
    Opaque,
    Alpha,
    Add,
    /// Not used by the battle gauges; its exact formula is not traced.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Material {
    /// Of the corners: top left, top right, bottom left, bottom right.
    colors: [[f32; 4]; 4],
    /// Red, green, blue, and how much of it replaces the texture's colour.
    fade: [f32; 4],
    blend: Blend,
}

impl Material {
    const DEFAULT: Self = Self {
        colors: [[1.0; 4]; 4],
        fade: [0.0; 4],
        blend: Blend::Alpha,
    };

    fn lerp(a: Self, b: Self, t: f32) -> Self {
        Self {
            colors: std::array::from_fn(|i| mix(a.colors[i], b.colors[i], t)),
            fade: mix(a.fade, b.fade, t),
            blend: a.blend,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Cell {
    /// Index in the `.emb`; negative for a plain colour.
    texture: i32,
    clamp: [bool; 2],
    point: bool,
    uv: [f32; 4],
}

impl Cell {
    const DEFAULT: Self = Self {
        texture: -1,
        clamp: [false; 2],
        point: false,
        uv: [0.0, 0.0, 1.0, 1.0],
    };
}

fn mix<const N: usize>(a: [f32; N], b: [f32; N], t: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] * (1.0 - t) + b[i] * t)
}

fn trans_at(track: &Track<Trans>, frame: f32) -> Trans {
    let place = track.place(frame);
    if place.interpolation != Interpolation::Spline {
        return track.at(frame, mix);
    }
    let [v0, v1, v2, v3] = place.keys.map(|k| track.values[k]);
    let t = place.rate;
    let (t2, t3) = (t * t, t * t * t);
    let w0 = t2 - (t3 * 0.5 + t * 0.5);
    let w1 = t3 * 1.5 - t2 * 2.5 + 1.0;
    let w2 = t2 + t2 - t3 * 1.5 + t * 0.5;
    let w3 = (t3 - t2) * 0.5;
    std::array::from_fn(|i| v0[i] * w0 + v1[i] * w1 + v2[i] * w2 + v3[i] * w3)
}

/// The three tracks that a parent also hands down.
#[derive(Debug, Clone, Default)]
struct Tracks {
    trans: Option<Track<Trans>>,
    motion: Option<Track<Motion>>,
    material: Option<Track<Material>>,
}

impl Tracks {
    fn trans(&self, frame: f32) -> Trans {
        let track = self.trans.as_ref();
        track.map_or([0.0; 3], |t| trans_at(t, frame))
    }

    fn motion(&self, frame: f32) -> Motion {
        let track = self.motion.as_ref();
        track.map_or(Motion::DEFAULT, |t| t.at(frame, Motion::lerp))
    }

    fn material(&self, frame: f32) -> Material {
        let track = self.material.as_ref();
        track.map_or(Material::DEFAULT, |t| t.at(frame, Material::lerp))
    }
}

#[derive(Debug, Clone)]
struct Action {
    flags: u32,
    frame_count: i32,
    /// Left, top, right, bottom, around the action's own place.
    rect: [f32; 4],
    base: Tracks,
    cell: Option<Track<Cell>>,
    /// What the children get, unless `local_flags` names the base tracks.
    local: Tracks,
    local_flags: u32,
}

#[derive(Debug, Clone)]
pub struct EmsNode {
    pub name: String,
    pub children: Vec<usize>,
    flags: u32,
    action: Option<usize>,
}

/// A parsed `#EMS` file. Places are in pixels of a 1280x720 screen, y down.
#[derive(Debug, Clone)]
pub struct Ems {
    pub nodes: Vec<EmsNode>,
    actions: Vec<Action>,
}

/// How to draw a node: its frame, and what is added on top of its tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub frame: f32,
    /// Picks the texture cells instead of `frame`.
    pub cell_frame: Option<f32>,
    /// Picks the colours instead of `frame`.
    pub material_frame: Option<f32>,
    pub offset: [f32; 2],
    pub scale: [f32; 2],
    pub alpha: f32,
    /// Red, green, blue and strength, added to the tree's own.
    pub fade: [f32; 4],
}

impl Default for Pose {
    fn default() -> Self {
        Self {
            frame: 0.0,
            cell_frame: None,
            material_frame: None,
            offset: [0.0; 2],
            scale: [1.0; 2],
            alpha: 1.0,
            fade: [0.0; 4],
        }
    }
}

impl Pose {
    pub fn at(frame: f32) -> Self {
        Self {
            frame,
            ..Self::default()
        }
    }
}

/// One rectangle to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Sprite {
    /// Top left, top right, bottom left, bottom right.
    pub corners: [[f32; 2]; 4],
    /// Larger is further back.
    pub z: f32,
    /// Index in the `.emb`; `None` for a plain colour.
    pub texture: Option<usize>,
    /// Left, top, right, bottom as shares of the texture.
    pub uv: [f32; 4],
    /// Whether u and v stop at the edge instead of repeating.
    pub clamp: [bool; 2],
    /// Whether the texture is shown without smoothing.
    pub point: bool,
    pub colors: [[f32; 4]; 4],
    pub fade: [f32; 4],
    pub blend: Blend,
}

/// What a node inherits from the nodes above it (`EmSpriteAccum`).
#[derive(Debug, Clone, Copy)]
struct Accum {
    trans: Trans,
    motion: Motion,
    colors: [[f32; 4]; 4],
    fade: [f32; 4],
}

impl Accum {
    fn apply_trans(&self, [x, y, z]: Trans) -> Trans {
        let x = x * self.motion.trans_scale[0];
        let y = y * self.motion.trans_scale[1];
        let (s, c) = self.motion.rotate.to_radians().sin_cos();
        [
            self.trans[0] + x * c - y * s,
            self.trans[1] + x * s + y * c,
            self.trans[2] + z,
        ]
    }

    fn apply_motion(&self, m: Motion) -> Motion {
        let times = |a: [f32; 2], b: [f32; 2]| [a[0] * b[0], a[1] * b[1]];
        Motion {
            trans_scale: times(self.motion.trans_scale, m.trans_scale),
            scale: times(self.motion.scale, m.scale),
            rotate: self.motion.rotate + m.rotate,
        }
    }

    fn apply_material(&self, m: Material) -> Material {
        Material {
            colors: std::array::from_fn(|corner| {
                std::array::from_fn(|i| self.colors[corner][i] * m.colors[corner][i])
            }),
            fade: std::array::from_fn(|i| (self.fade[i] + m.fade[i]).min(1.0)),
            blend: m.blend,
        }
    }
}

impl Ems {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#EMS")?;
        let node_count = u32_at(d, 0x0C)? as usize;
        let node_table = u32_at(d, 0x14)? as usize;
        let action_count = u32_at(d, 0x18)? as usize;
        let action_table = u32_at(d, 0x1C)? as usize;
        let offsets = |table: usize, count: usize| -> Result<Vec<usize>> {
            check(d, table, count.saturating_mul(4))?;
            (0..count)
                .map(|i| Ok(u32_at(d, table + i * 4)? as usize))
                .collect()
        };
        let node_offsets = offsets(node_table, node_count)?;
        let action_offsets = offsets(action_table, action_count)?;

        let has_material_ex = has_material_ex(u16_at(d, 8)?, u16_at(d, 10)?);
        let actions = action_offsets
            .iter()
            .map(|&at| Action::parse(d, at, has_material_ex))
            .collect::<Result<Vec<_>>>()?;

        let index = |offsets: &[usize]| -> HashMap<usize, usize> {
            offsets.iter().enumerate().map(|(i, &o)| (o, i)).collect()
        };
        let node_index = index(&node_offsets);
        let action_index = index(&action_offsets);
        let find = |map: &HashMap<usize, usize>, at: usize| match u32_at(d, at)? {
            0 => Ok(None),
            offset => map
                .get(&(offset as usize))
                .map(|&i| Some(i))
                .ok_or(FormatError::Unsupported("#EMS link outside its table")),
        };
        let mut nodes = Vec::with_capacity(node_count);
        let mut has_parent = vec![false; node_count];
        for &at in &node_offsets {
            let mut children = Vec::new();
            let mut next = find(&node_index, at + 4)?;
            while let Some(child) = next {
                if std::mem::replace(&mut has_parent[child], true) {
                    return Err(FormatError::Unsupported("#EMS node with two parents"));
                }
                children.push(child);
                next = find(&node_index, node_offsets[child] + 8)?;
            }
            nodes.push(EmsNode {
                name: fixed_str_at(d, at + 0x20, NAME_SIZE)?,
                children,
                flags: u32_at(d, at)?,
                action: find(&action_index, at + 0x10)?,
            });
        }
        Ok(Self { nodes, actions })
    }

    /// The first node with this name (`FindSpriteNodeIndex`).
    pub fn find(&self, name: &str) -> Option<usize> {
        self.nodes.iter().position(|n| n.name == name)
    }

    /// The nodes that no other node holds.
    pub fn roots(&self) -> Vec<usize> {
        let mut is_child = vec![false; self.nodes.len()];
        for &child in self.nodes.iter().flat_map(|n| &n.children) {
            is_child[child] = true;
        }
        (0..self.nodes.len()).filter(|&i| !is_child[i]).collect()
    }

    /// How many frames the node's tree plays, from its longest action.
    pub fn frame_count(&self, node: usize) -> i32 {
        fn longest(ems: &Ems, node: usize, depth: usize) -> i32 {
            let n = &ems.nodes[node];
            let own = n.action.map_or(0, |a| ems.actions[a].frame_count);
            if depth == MAX_DEPTH {
                return own;
            }
            let children = n.children.iter();
            children.fold(own, |most, &c| most.max(longest(ems, c, depth + 1)))
        }
        longest(self, node, 0)
    }

    /// Where a node puts itself, and the alpha it gives, at this frame.
    pub fn place(&self, node: usize, frame: f32) -> ([f32; 3], f32) {
        let action = self.nodes[node].action.map(|a| &self.actions[a]);
        action.map_or(([0.0; 3], 1.0), |a| {
            (a.base.trans(frame), a.base.material(frame).colors[0][3])
        })
    }

    /// How much a node grows itself at this frame, and its turn: clockwise, in
    /// degrees.
    pub fn motion(&self, node: usize, frame: f32) -> ([f32; 2], f32) {
        let action = self.nodes[node].action.map(|a| &self.actions[a]);
        let motion = action.map_or(Motion::DEFAULT, |a| a.base.motion(frame));
        (motion.scale, motion.rotate)
    }

    /// The fade colour a node gives at this frame.
    pub fn fade(&self, node: usize, frame: f32) -> [f32; 4] {
        let action = self.nodes[node].action.map(|a| &self.actions[a]);
        action.map_or([0.0; 4], |a| a.base.material(frame).fade)
    }

    /// Adds the sprites of a node's tree. `textures` has the size of each
    /// texture. Sort them with [`sort_sprites`] once everything is added.
    pub fn draw(&self, node: usize, pose: &Pose, textures: &[[u32; 2]], out: &mut Vec<Sprite>) {
        let top = Accum {
            trans: [pose.offset[0], pose.offset[1], 0.0],
            motion: Motion {
                scale: pose.scale,
                ..Motion::DEFAULT
            },
            colors: [[1.0, 1.0, 1.0, pose.alpha]; 4],
            fade: pose.fade,
        };
        self.draw_node(node, pose, textures, &top, 0, out);
    }

    /// `EmSpriteNode::Update` and `Collect`.
    fn draw_node(
        &self,
        node: usize,
        pose: &Pose,
        textures: &[[u32; 2]],
        accum: &Accum,
        depth: usize,
        out: &mut Vec<Sprite>,
    ) {
        if depth == MAX_DEPTH {
            return;
        }
        let node = &self.nodes[node];
        let mut below = *accum;
        if let Some(action) = node.action.map(|a| &self.actions[a]) {
            if node.flags & HIDE_ACTION == 0 {
                out.extend(action.sprite(pose, textures, accum));
            }
            below = action.hand_down(pose.frame, accum);
        }
        for &child in &node.children {
            self.draw_node(child, pose, textures, &below, depth + 1, out);
        }
    }
}

/// Puts sprites in drawing order: the furthest first, and those at the same
/// distance in the order they were added.
pub fn sort_sprites(sprites: &mut [Sprite]) {
    sprites.sort_by(|a, b| b.z.total_cmp(&a.z));
}

/// `HasMaterialEx`: newer files store the other corners' colours too.
fn has_material_ex(low: u16, high: u16) -> bool {
    let version = if low < 0x8000 {
        (((u32::from(low) | 0xFFF0) << 5 | u32::from(high & 0x1F)) << 6) as u16
    } else {
        low
    };
    match (version >> 11) & 0xF {
        0 | 1 => false,
        2 => version & 0x7C0 >= 0x280,
        _ => true,
    }
}

impl Action {
    fn parse(d: &[u8], at: usize, has_ex: bool) -> Result<Self> {
        check(d, at, 0x54)?;
        let group = |field: usize| Ok::<_, FormatError>(u32_at(d, at + field)? as usize);
        // Two tracks: `count1, frames1, count0, frames0`, then their offsets.
        let pair = |group: usize, track: usize| -> Result<TrackHeader> {
            let (counts, offsets, loops) = [(8, 0x18, 2), (4, 0x10, 1)][track];
            Ok(TrackHeader {
                count: i16_at(d, group + counts)?,
                frames: i16_at(d, group + counts + 2)?,
                keys: u32_at(d, group + offsets)? as usize,
                values: u32_at(d, group + offsets + 4)? as usize,
                loops: u32_at(d, group)? & loops != 0,
            })
        };
        let material = |header: TrackHeader| {
            let extra = header.values + usize::try_from(header.count).unwrap_or(0) * VALUE_SIZE;
            let values = header.values;
            Track::parse(d, header, |d, i| {
                let ex = has_ex.then_some(extra + i * MATERIAL_EX_SIZE);
                read_material(d, values + i * VALUE_SIZE, ex)
            })
        };
        let trans = |header: TrackHeader| {
            let values = header.values;
            Track::parse(d, header, |d, i| f32s_at(d, values + i * VALUE_SIZE))
        };
        let motion = |header: TrackHeader| {
            let values = header.values;
            Track::parse(d, header, |d, i| {
                let [tx, ty, x, y, rotate] = f32s_at(d, values + i * VALUE_SIZE)?;
                Ok(Motion {
                    trans_scale: [tx, ty],
                    scale: [x, y],
                    rotate,
                })
            })
        };

        let mut base = Tracks::default();
        let mut cell = None;
        let mut local = Tracks::default();
        let mut local_flags = 0;
        let place_group = group(4)?;
        if place_group != 0 {
            base.trans = trans(pair(place_group, 0)?)?;
            base.motion = motion(pair(place_group, 1)?)?;
        }
        let look_group = group(8)?;
        if look_group != 0 {
            base.material = material(pair(look_group, 0)?)?;
            let header = pair(look_group, 1)?;
            let values = header.values;
            cell = Track::parse(d, header, |d, i| read_cell(d, values + i * VALUE_SIZE))?;
        }
        let local_group = group(12)?;
        if local_group != 0 {
            local_flags = u32_at(d, local_group)?;
            let track = |counts: usize, offsets: usize, loops: u32| {
                Ok::<_, FormatError>(TrackHeader {
                    count: i16_at(d, local_group + counts)?,
                    frames: i16_at(d, local_group + counts + 2)?,
                    keys: u32_at(d, local_group + offsets)? as usize,
                    values: u32_at(d, local_group + offsets + 4)? as usize,
                    loops: local_flags & loops != 0,
                })
            };
            local.motion = motion(track(4, 0x18, 1)?)?;
            local.trans = trans(track(8, 0x20, 2)?)?;
            local.material = material(track(12, 0x28, 4)?)?;
        }
        Ok(Self {
            flags: u32_at(d, at)?,
            frame_count: i32_at(d, at + 0x20)?,
            rect: f32s_at(d, at + 0x24)?,
            base,
            cell,
            local,
            local_flags,
        })
    }

    /// `EmSpriteAction::evaluate`, `updatePolygon` and `updateContext`.
    fn sprite(&self, pose: &Pose, textures: &[[u32; 2]], accum: &Accum) -> Option<Sprite> {
        let sized_by_texture = self.flags & RECT_FROM_TEXTURE != 0;
        if self.rect == [0.0; 4] && !sized_by_texture {
            return None;
        }
        let material_frame = pose.material_frame.unwrap_or(pose.frame);
        let trans = accum.apply_trans(self.base.trans(pose.frame));
        let motion = accum.apply_motion(self.base.motion(pose.frame));
        let material = accum.apply_material(self.base.material(material_frame));
        let cell_frame = pose.cell_frame.unwrap_or(pose.frame);
        let cell = self.cell.as_ref().map_or(Cell::DEFAULT, |t| {
            t.at(cell_frame, |a, b, t| Cell {
                uv: mix(a.uv, b.uv, t),
                ..a
            })
        });

        let texture = usize::try_from(cell.texture).ok();
        let mut rect = self.rect;
        let mut uv = cell.uv;
        if let Some(texture) = texture {
            let [width, height] = textures.get(texture)?.map(|v| v.max(1) as f32);
            if sized_by_texture {
                rect = rect_from_texture(rect, width, height);
            }
            if self.flags & UV_FULL != 0 {
                uv = [0.0, 0.0, 1.0, 1.0];
            } else if self.flags & UV_255 != 0 {
                uv = uv.map(|v| v / 255.0);
            } else {
                let [left, top, right, bottom] = uv;
                uv = [left / width, top / height, right / width, bottom / height];
            }
        }

        let (s, c) = motion.rotate.to_radians().sin_cos();
        let corner = |x: f32, y: f32| {
            let (x, y) = (x * motion.scale[0], y * motion.scale[1]);
            [trans[0] + x * c - y * s, trans[1] + x * s + y * c]
        };
        let [left, top, right, bottom] = rect;
        Some(Sprite {
            corners: [
                corner(left, top),
                corner(right, top),
                corner(left, bottom),
                corner(right, bottom),
            ],
            z: trans[2],
            texture,
            uv,
            clamp: cell.clamp,
            point: cell.point,
            colors: material.colors,
            fade: material.fade,
            blend: material.blend,
        })
    }

    /// What the children inherit: this action's local tracks on top of `accum`.
    fn hand_down(&self, frame: f32, accum: &Accum) -> Accum {
        let from_base = |flag: u32| self.local_flags & flag != 0;
        let has_trans = from_base(LOCAL_BASE_TRANS) || self.local.trans.is_some();
        let trans = if from_base(LOCAL_BASE_TRANS) {
            self.base.trans(frame)
        } else {
            self.local.trans(frame)
        };
        // The game only looks at the local motion when there is a local place.
        let motion = if from_base(LOCAL_BASE_MOTION) {
            self.base.motion(frame)
        } else if has_trans {
            self.local.motion(frame)
        } else {
            Motion::DEFAULT
        };
        let material = if from_base(LOCAL_BASE_MATERIAL) {
            self.base.material(frame)
        } else {
            self.local.material(frame)
        };
        let material = accum.apply_material(material);
        Accum {
            trans: accum.apply_trans(trans),
            motion: accum.apply_motion(motion),
            colors: material.colors,
            fade: material.fade,
        }
    }
}

/// The rectangle says where the middle of the texture goes; its size is the
/// texture's own.
fn rect_from_texture([left, top, right, bottom]: [f32; 4], width: f32, height: f32) -> [f32; 4] {
    let side = |from: f32, to: f32, size: f32| {
        let length = (to - from).abs();
        if length == 0.0 {
            (size * -0.5, size * 0.5)
        } else {
            (from / length * size, to / length * size)
        }
    };
    let (left, right) = side(left, right, width);
    let (top, bottom) = side(top, bottom, height);
    [left, top, right, bottom]
}

fn read_material(d: &[u8], at: usize, ex: Option<usize>) -> Result<Material> {
    let color: [f32; 4] = f32s_at(d, at)?;
    let mut colors = [color; 4];
    if let Some(ex) = ex {
        for (i, corner) in colors[1..].iter_mut().enumerate() {
            *corner = f32s_at(d, ex + i * 16)?;
        }
    }
    let [a, r, g, b] = u32_at(d, at + 0x10)?
        .to_be_bytes()
        .map(|v| f32::from(v) / 255.0);
    Ok(Material {
        colors,
        fade: [r, g, b, a],
        blend: match u32_at(d, at + 0x14)? {
            0 => Blend::Opaque,
            1 => Blend::Alpha,
            2 => Blend::Add,
            _ => Blend::Other,
        },
    })
}

fn read_cell(d: &[u8], at: usize) -> Result<Cell> {
    let address = u32_at(d, at + 4)?;
    Ok(Cell {
        texture: i32_at(d, at)?,
        clamp: [address & 2 != 0, address & 1 != 0],
        point: u32_at(d, at + 0xC)? & 3 != 0,
        uv: f32s_at(d, at + 0x10)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a file: the offsets are fixed up by whoever adds a part.
    struct File(Vec<u8>);

    impl File {
        fn put(&mut self, at: usize, v: u32) {
            self.0[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }

        fn add(&mut self, words: &[u32]) -> u32 {
            let at = self.0.len() as u32;
            self.0.extend(words.iter().flat_map(|w| w.to_le_bytes()));
            at
        }

        fn floats(&mut self, values: &[[f32; 8]]) -> u32 {
            let at = self.0.len() as u32;
            for v in values {
                self.add(&v.map(f32::to_bits));
            }
            at
        }

        /// Keys as (frame, interpolation).
        fn keys(&mut self, keys: &[(u32, u32)]) -> u32 {
            let words: Vec<u32> = keys.iter().map(|(f, i)| f | i << 16).collect();
            self.add(&words)
        }

        fn action(&mut self, rect: [f32; 4], base: u32, cell: u32, local: u32) -> u32 {
            let mut words = [0u32; 21];
            words[1..4].copy_from_slice(&[base, cell, local]);
            words[8] = 11;
            words[9..13].copy_from_slice(&rect.map(f32::to_bits));
            self.add(&words)
        }

        fn node(&mut self, action: u32) -> u32 {
            let mut words = [0u32; 16];
            words[4] = action;
            self.add(&words)
        }
    }

    const RECT: [f32; 4] = [0.0, -4.0, 16.0, 4.0];

    /// A mirrored parent at (100, 50) that turns what is below it half red,
    /// with a child whose place runs from (10, 0) to (30, 0) in 10 frames.
    fn two_nodes() -> File {
        let mut f = File(vec![0; 0x30]);
        f.0[..4].copy_from_slice(b"#EMS");
        f.put(8, 0x8000 | 2 << 11 | 0x280);

        let keys = f.keys(&[(0, 0)]);
        let value = f.floats(&[[100.0, 50.0, 5.0, 1.0, 0.0, 0.0, 0.0, 0.0]]);
        let base = f.add(&[0, 0, 1 | 1 << 16, 0, 0, 0, keys, value]);
        let mirror = f.floats(&[[-1.0, 1.0, -1.0, 1.0, 0.0, 0.0, 0.0, 0.0]]);
        let red = f.add(&[
            1f32.to_bits(),
            1f32.to_bits(),
            1f32.to_bits(),
            0.5f32.to_bits(),
            0x80FF_0000,
            1,
            0,
            0,
        ]);
        f.floats(&[
            [1.0, 1.0, 1.0, 0.5, 1.0, 1.0, 1.0, 0.5],
            [1.0, 1.0, 1.0, 0.5, 0.0, 0.0, 0.0, 0.0],
        ]);
        let one = 1 | 1 << 16;
        let local = f.add(&[0x10, one, 0, one, 0, 0, keys, mirror, 0, 0, keys, red]);
        let parent_action = f.action([0.0; 4], base, 0, local);

        let keys = f.keys(&[(0, 1), (10, 0)]);
        let values = f.floats(&[
            [10.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0],
            [30.0, 0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0],
        ]);
        let base = f.add(&[0, 0, 2 | 11 << 16, 0, 0, 0, keys, values]);
        let cells = f.add(&[
            0,
            3,
            0,
            8,
            0,
            0,
            32f32.to_bits(),
            16f32.to_bits(), //
            1,
            0,
            0,
            1,
            0,
            0,
            64f32.to_bits(),
            64f32.to_bits(),
        ]);
        let cell_keys = f.keys(&[(0, 0), (1, 0)]);
        let cell = f.add(&[0, 2 | 2 << 16, 0, 0, cell_keys, cells, 0, 0]);
        let child_action = f.action(RECT, base, cell, 0);

        let parent = f.node(parent_action);
        let child = f.node(child_action);
        f.0[parent as usize + 0x20..][..4].copy_from_slice(b"BASE");
        f.put(parent as usize + 4, child);
        let nodes = f.add(&[parent, child]);
        let actions = f.add(&[parent_action, child_action]);
        for (at, v) in [
            (0xC, 2),
            (0x10, 1),
            (0x14, nodes),
            (0x18, 2),
            (0x1C, actions),
        ] {
            f.put(at, v);
        }
        f
    }

    const TEXTURES: [[u32; 2]; 2] = [[64, 32], [64, 64]];

    fn draw(ems: &Ems, pose: Pose) -> Vec<Sprite> {
        let mut out = Vec::new();
        ems.draw(ems.find("BASE").unwrap(), &pose, &TEXTURES, &mut out);
        out
    }

    #[test]
    fn a_child_follows_its_mirrored_parent() {
        let ems = Ems::parse(&two_nodes().0).unwrap();
        assert_eq!(ems.roots(), [0]);
        assert_eq!(ems.nodes[0].children, [1]);
        assert_eq!(ems.frame_count(0), 11);
        assert_eq!(ems.place(0, 0.0).0, [100.0, 50.0, 5.0]);

        let sprites = draw(
            &ems,
            Pose {
                cell_frame: Some(0.0),
                ..Pose::at(5.0)
            },
        );
        // The parent has no rectangle, so only the child shows.
        let [s] = &sprites[..] else {
            panic!("{sprites:?}")
        };
        // 20 to the left of the parent, and growing to the left.
        let corners = [[80.0, 46.0], [64.0, 46.0], [80.0, 54.0], [64.0, 54.0]];
        assert_eq!(s.corners, corners);
        assert_eq!(s.z, 6.0);
        assert_eq!(s.uv, [0.0, 0.0, 0.5, 0.5]);
        assert_eq!((s.texture, s.clamp, s.point), (Some(0), [true; 2], false));
        assert_eq!(s.colors, [[1.0, 1.0, 1.0, 0.5]; 4]);
        assert_eq!(s.fade, [1.0, 0.0, 0.0, 128.0 / 255.0]);
        assert_eq!(s.blend, Blend::Alpha);
    }

    #[test]
    fn a_pose_moves_tints_and_picks_the_cell() {
        let ems = Ems::parse(&two_nodes().0).unwrap();
        let sprites = draw(
            &ems,
            Pose {
                cell_frame: Some(1.0),
                offset: [-40.0, 1.0],
                alpha: 0.5,
                fade: [0.0, 0.0, 1.0, 1.0],
                ..Pose::at(99.0)
            },
        );
        let s = &sprites[0];
        // Past its end a track holds its last key.
        assert_eq!(s.corners[0], [30.0, 47.0]);
        assert_eq!((s.texture, s.clamp, s.point), (Some(1), [false; 2], true));
        assert_eq!(s.colors[3], [1.0, 1.0, 1.0, 0.25]);
        // The fades add up and stop at one.
        assert_eq!(s.fade, [1.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn a_looping_track_starts_over() {
        let track = |loops| Track {
            keys: [0, 4]
                .map(|frame| Key {
                    frame,
                    interpolation: Interpolation::Linear,
                })
                .into(),
            values: vec![[0.0], [8.0]],
            frame_count: 6,
            loops,
        };
        let at = |loops, frame| track(loops).at(frame, mix)[0];
        assert_eq!(at(true, 2.0), 4.0);
        // Between the last key and the end it returns to the first one.
        assert_eq!(at(true, 5.0), 4.0);
        assert_eq!(at(true, 8.0), 4.0);
        assert_eq!(at(true, -4.0), 4.0);
    }

    #[test]
    fn sprites_are_sorted_from_the_back() {
        let ems = Ems::parse(&two_nodes().0).unwrap();
        let base = draw(&ems, Pose::default())[0].clone();
        let mut sprites: Vec<Sprite> = [(1.0, 0), (3.0, 1), (1.0, 2)]
            .map(|(z, texture)| Sprite {
                z,
                texture: Some(texture),
                ..base.clone()
            })
            .into();
        sort_sprites(&mut sprites);
        let order: Vec<_> = sprites.iter().map(|s| s.texture.unwrap()).collect();
        assert_eq!(order, [1, 0, 2]);
    }

    #[test]
    fn the_version_says_whether_corners_have_colours() {
        // The words of the game's GAUGE.ems.
        assert!(has_material_ex(0xFFFE, 0x0030));
        assert!(has_material_ex(0x8000 | 2 << 11 | 0x280, 0));
        assert!(!has_material_ex(0x8000 | 2 << 11 | 0x240, 0));
        assert!(!has_material_ex(0x8000 | 1 << 11 | 0x7C0, 0));
    }

    #[test]
    fn broken_files_are_refused() {
        let mut file = two_nodes();
        assert!(Ems::parse(&file.0[..file.0.len() - 4]).is_err());
        assert!(Ems::parse(b"#EMB").is_err());

        // A child that is its own next sibling.
        let ems = Ems::parse(&file.0).unwrap();
        assert_eq!(ems.nodes.len(), 2);
        let table = u32_at(&file.0, 0x14).unwrap() as usize;
        let child = u32_at(&file.0, table + 4).unwrap();
        file.put(child as usize + 8, child);
        assert!(Ems::parse(&file.0).is_err());

        // A child that holds its parent never draws forever.
        let mut file = two_nodes();
        let parent = u32_at(&file.0, table).unwrap();
        file.put(child as usize + 4, parent);
        let looped = Ems::parse(&file.0).unwrap();
        assert!(draw(&looped, Pose::default()).len() <= MAX_DEPTH);
    }
}

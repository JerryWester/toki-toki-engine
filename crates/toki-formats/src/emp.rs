//! `#EMP` (Effect Particle) parser.
//!
//! Layout comes directly from `xgcore/Eva/EmParticleEngine.h`, `EmParticle.cpp`,
//! `EmParticleNode1.cpp`, `EmParticleNode2.cpp`, and `EmParticleTexture.cpp`
//! (`EMP_HEADER`, `EMP_NODE`, `EMP_ANIMATION`, `EMP_TRACK`, `EMP_TEXTURE`,
//! `EMP_TEXTURE_FRAMES`). The models of the types `0x104` and `0x204` are `EMG_HEADER`s,
//! the same as inside an `#EMO` file.

use crate::bin_util::*;
use crate::emd::TextureAddress;
use crate::emo::{EmoModel, parse_emg};
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#EMP";

/// `EMP_NODE::node_flags` (`EmParticleEngine.h`).
pub mod node_flags {
    pub const LOOP: u32 = 0x0000_0002;
    /// Emitters: their nodes only get the short update (`vf04`).
    pub const POSITION_ONLY: u32 = 0x0000_0008;
    pub const ALONG_VELOCITY: u32 = 0x0000_0010;
    pub const HIDDEN: u32 = 0x0000_0800;
    /// Type `0`: new nodes start right where the node is, without `Place`.
    pub const NO_PLACE: u32 = 0x0000_1000;
    pub const SIZES: u32 = 0x0000_1000;
    pub const SIZE_RANGES: u32 = 0x0000_2000;
    pub const COLOR2: u32 = 0x0000_4000;
    pub const SAME_X: u32 = 0x0000_8000;
    pub const SAME_Y: u32 = 0x0001_0000;
    pub const SAME_Z: u32 = 0x0002_0000;
    pub const SAME_MASK: u32 = 0x0003_8000;
    pub const BOTH_WAYS: u32 = 0x0010_0000;
    /// Type `0x102`: along the outline, one after the other, instead of at random.
    pub const OUTLINE: u32 = 0x0010_0000;
    /// Type `0x104`: against the normal of the vertex.
    pub const INWARD: u32 = 0x0010_0000;
    /// Type `0x203`: its colors and textures do not move up while the line gets shorter.
    pub const KEEP_LENGTH: u32 = 0x0020_0000;
    pub const RANDOM_AXIS: u32 = 0x0040_0000;
    /// Type `0x200`: stands upright and faces the effect instead of the viewer.
    pub const UPRIGHT: u32 = 0x0100_0000;
}

/// `EMP_NODE::flags` node kind (`EmParticleEngine.h`).
pub mod node_kind {
    pub const EMPTY: u16 = 0x000;
    /// In a cone around +Y.
    pub const EMITTER_0: u16 = 0x100;
    /// From the centre to every side.
    pub const EMITTER_1: u16 = 0x101;
    /// From the outline of a circle or a rectangle.
    pub const EMITTER_2: u16 = 0x102;
    /// From the area of a circle or a rectangle.
    pub const EMITTER_3: u16 = 0x103;
    /// From the vertices of a model.
    pub const EMITTER_4: u16 = 0x104;
    pub const BILLBOARD: u16 = 0x200;
    pub const DIRECTIONAL: u16 = 0x201;
    pub const AXIS_QUAD: u16 = 0x202;
    pub const RIBBON_203: u16 = 0x203;
    pub const MESH: u16 = 0x204;
    pub const CONE: u16 = 0x205;
    pub const FLAG_TEXTURE: u16 = 0x200;
}

/// `EMP_TEXTURE::flags`.
pub mod tex_flags {
    pub const LOOP: u8 = 0x01;
    pub const RANDOM_FRAME: u8 = 0x02;
    pub const TURNED: u8 = 0x10;
}

/// How an [`EmpTrack`] goes from one key to the next (high nibble of `+0x01`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmpInterpolation {
    /// `0x00`: the value of the last key.
    Step,
    /// `0x10` and `0x20`.
    Linear,
    /// Anything else leaves the animated value alone.
    None,
}

/// One animated channel in an [`EmpAnimation`] (`EMP_TRACK`, 16 bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EmpTrack {
    pub parameter: u8,
    pub component: u8,
    pub interpolation: EmpInterpolation,
    /// Bit 0 of `+0x02`: starts over after `duration - 1` frames.
    pub looped: bool,
    pub random_range: f32,
    /// In frames; from here on the last key counts.
    pub duration: u16,
    pub keys: Vec<i16>,
    pub values: Vec<f32>,
}

impl EmpTrack {
    /// The value at `time` (16 bits behind the point), which runs from 0 to 100 over the
    /// life of a node (`EvaluateAnimation`, `EmParticleNode1.cpp`).
    pub fn evaluate(&self, time: i32) -> Option<f32> {
        let count = self.keys.len().min(self.values.len());
        if count == 0 {
            return None;
        }
        let mut now = time;
        if self.looped {
            let last = (self.duration.max(2) - 1) as i16 as i32;
            if last > 0 && now > last << 16 {
                now -= ((now >> 16) / last * last) << 16;
            }
        }
        let frame = now >> 16;
        // The file has a table with the key before each frame.
        let index = if i32::from(self.duration) <= frame {
            count - 1
        } else {
            self.keys[..count]
                .iter()
                .rposition(|&key| i32::from(key) <= frame)
                .unwrap_or(0)
        };
        match self.interpolation {
            EmpInterpolation::Step => Some(self.values[index]),
            EmpInterpolation::Linear => {
                let next = (index + 1).min(count - 1);
                let start = i32::from(self.keys[index]) << 16;
                let span = (i32::from(self.keys[next]) << 16) - start;
                let part = if span != 0 {
                    (now - start) as f32 / span as f32
                } else {
                    0.0
                };
                Some((1.0 - part) * self.values[index] + part * self.values[next])
            }
            EmpInterpolation::None => None,
        }
    }
}

/// A set of tracks (`EMP_ANIMATION`, 8 bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EmpAnimation {
    pub kind: u8,
    pub flags: u8,
    pub tracks: Vec<EmpTrack>,
}

/// One flipbook frame (`EMP_TEXTURE_FRAME`, 20 bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmpTextureFrame {
    pub duration: i16,
    pub rect: [f32; 4],
}

/// UV mode of an [`EmpTexture`].
#[derive(Debug, Clone, PartialEq)]
pub enum EmpTextureMode {
    Fixed([f32; 4]),
    Scroll([f32; 2]),
    Frames(Vec<EmpTextureFrame>),
}

/// One textured layer of a textured [`EmpNode`] (`EMP_TEXTURE`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmpTexture {
    pub texture_index: u8,
    pub flags: u8,
    /// How U and V repeat, from the bytes 6 and 7. The decomp has no names for these bytes;
    /// XV2-Tools reads them this way.
    pub address: [TextureAddress; 2],
    pub mirror_x: u8,
    pub mirror_y: u8,
    pub mode: EmpTextureMode,
}

/// `EMP_NODE::emit_shape` of the types `0x102` and `0x103`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmitShape {
    Circle,
    Rectangle,
    /// Neither: every node starts in the centre.
    None,
}

/// What only type `0x203` has, in the place of `angle` to `angle_speed_range`. From
/// `xgcore.dll` (0x18004fe10 and 0x180051520); the decomp does not have these functions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EmpRibbon {
    /// Frames that a point of the line lives (`+0x110`), with a random part (`+0x112`).
    pub point_life: i16,
    pub point_life_random: i16,
    /// Frames between two points (`+0x114`).
    pub interval: i16,
    /// How the first point finds its side (`+0x118`): `0` turned with the velocity, `1`
    /// level, anything else along x.
    pub side: i8,
    /// For each step between two points the shares of the two places and of their two
    /// tangents (`+0x11c`, one more than the count at `+0x116`).
    pub weights: Vec<[f32; 4]>,
}

/// What only type `0x205` has, in the place of `axis` (`xgcore.dll` 0x1800564c0).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EmpRing {
    /// Which way the ring looks (`+0x122`): `0` to the viewer, `1` to the middle of the
    /// effect, `2` along the rotation of the node.
    pub facing: i8,
    /// Shares of the y and the x axis at each corner, the last one closes the ring
    /// (`+0x124`, one more than the count at `+0x120`).
    pub corners: Vec<[f32; 2]>,
}

/// One node in a `#EMP` particle tree (`EMP_NODE`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmpNode {
    pub name: String,
    pub node_flags: u32,
    /// Node type (`node_kind::*`, `EMP_NODE::flags`).
    pub kind: u16,
    /// How many nodes its emitter may have at a time, `0`: no limit (`+0x26`).
    pub max_nodes: i16,
    pub life: i16,
    pub life_random: i16,
    /// Frame of the life of the node above at which the emitter of this node starts
    /// (`+0x2c`, with a random part from `+0x2d`).
    pub start: u8,
    pub start_random: u8,
    /// Frames between two bursts, `0`: `amount` nodes in every frame.
    pub interval: u8,
    pub interval_random: u8,
    pub amount: i16,
    pub amount_random: i16,
    pub position: [f32; 4],
    pub position_range: [f32; 4],
    pub rotation: [f32; 4],
    pub rotation_range: [f32; 4],
    pub animation: EmpAnimation,
    pub modifiers: Vec<EmpAnimation>,
    /// Types `0x100..=0x104`: `(value, range)` of the distance, the speed, the angle and
    /// the two half sizes of the shape (`0x104`: distance, speed and scale of the model).
    pub emit: [(f32, f32); 5],
    pub emit_shape: EmitShape,
    /// Type `0x102`: part of the outline between two nodes.
    pub emit_step: f32,
    /// Type `0x104`: nodes start at its vertices.
    pub emit_model: Option<EmoModel>,
    /// Types `0x200..=0x205`: draw batch order (`unka0`).
    pub batch_order: u32,
    /// Moves the node away from the viewer (`+0xa4`).
    pub depth_shift: f32,
    pub material_index: i16,
    pub textures: Vec<EmpTexture>,
    pub size_x: f32,
    pub size_x_range: f32,
    pub size_z: f32,
    pub size_z_range: f32,
    pub size_y: f32,
    pub size_y_range: f32,
    pub color: [f32; 4],
    pub color_range: [f32; 4],
    pub color2: [f32; 4],
    pub angle: f32,
    pub angle_range: f32,
    pub angle_speed: f32,
    pub angle_speed_range: f32,
    pub axis: [f32; 4],
    pub ribbon: Option<EmpRibbon>,
    pub ring: Option<EmpRing>,
    /// Type `0x204`; the game draws the first mesh of the first group.
    pub mesh: Option<EmoModel>,
    pub children: Vec<EmpNode>,
}

/// Parsed `#EMP` file (`EMP_HEADER`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmpFile {
    pub version: u16,
    pub flags: u8,
    pub roots: Vec<EmpNode>,
}

fn parse_emp_animation(d: &[u8], off: usize) -> Result<EmpAnimation> {
    if off + 8 > d.len() {
        return Ok(EmpAnimation {
            kind: 0,
            flags: 0,
            tracks: Vec::new(),
        });
    }
    let kind = u8_at(d, off)?;
    let flags = u8_at(d, off + 1)?;
    let track_count = u16_at(d, off + 2)? as usize;
    let tracks_rel = u32_at(d, off + 4)? as usize;
    let mut tracks = Vec::with_capacity(track_count);
    if tracks_rel != 0 {
        for i in 0..track_count {
            let to = off + tracks_rel + i * 0x10;
            if to + 0x10 > d.len() {
                break;
            }
            let parameter = u8_at(d, to)?;
            let b1 = u8_at(d, to + 1)?;
            let component = b1 & 0x0F;
            let interpolation = match b1 & 0xF0 {
                0x00 => EmpInterpolation::Step,
                0x10 | 0x20 => EmpInterpolation::Linear,
                _ => EmpInterpolation::None,
            };
            let looped = (u8_at(d, to + 2)? & 1) != 0;
            let random_range = f32_at(d, to + 4)?;
            let duration = u16_at(d, to + 8)?;
            let key_count = u16_at(d, to + 0x0A)? as usize;
            let keys_rel = u32_at(d, to + 0x0C)? as usize;
            let mut keys = Vec::with_capacity(key_count);
            let mut values = Vec::with_capacity(key_count);
            if keys_rel != 0 && key_count > 0 {
                let kbase = to + keys_rel;
                let padded = key_count + (key_count & 1);
                let vbase = kbase + padded * 2;
                if vbase + key_count * 4 <= d.len() {
                    for ki in 0..key_count {
                        keys.push(i16_at(d, kbase + ki * 2)?);
                        values.push(f32_at(d, vbase + ki * 4)?);
                    }
                }
            }
            tracks.push(EmpTrack {
                parameter,
                component,
                interpolation,
                looped,
                random_range,
                duration,
                keys,
                values,
            });
        }
    }
    Ok(EmpAnimation {
        kind,
        flags,
        tracks,
    })
}

fn parse_emp_texture(d: &[u8], off: usize) -> Result<EmpTexture> {
    let texture_index = u8_at(d, off + 1)?;
    let flags = u8_at(d, off + 2)?;
    let address = [u8_at(d, off + 6)?, u8_at(d, off + 7)?].map(|mode| match mode {
        3 => TextureAddress::Clamp, // border
        mode => TextureAddress::from_nibble(mode),
    });
    let mirror_x = u8_at(d, off + 8)?;
    let mirror_y = u8_at(d, off + 9)?;
    let mode_raw = i16_at(d, off + 0x0A)?;
    let mode = match mode_raw {
        1 => EmpTextureMode::Scroll(f32s_at(d, off + 0x0C)?),
        2 => {
            let fbase = off + 0x0C;
            let count = i16_at(d, fbase + 0x0A)?.max(0) as usize;
            let frames_rel = u32_at(d, fbase + 0x0C)? as usize;
            let mut frames = Vec::with_capacity(count);
            if frames_rel != 0 {
                for i in 0..count {
                    let fo = fbase + frames_rel + i * 20;
                    if fo + 20 > d.len() {
                        break;
                    }
                    frames.push(EmpTextureFrame {
                        duration: i16_at(d, fo)?,
                        rect: f32s_at(d, fo + 4)?,
                    });
                }
            }
            EmpTextureMode::Frames(frames)
        }
        _ => EmpTextureMode::Fixed(f32s_at(d, off + 0x0C)?),
    };
    Ok(EmpTexture {
        texture_index,
        flags,
        address,
        mirror_x,
        mirror_y,
        mode,
    })
}

/// `count` rows of numbers at `rel` behind the node, none if it has no such table.
fn parse_rows<const N: usize>(
    d: &[u8],
    node: usize,
    rel: u32,
    count: usize,
) -> Result<Vec<[f32; N]>> {
    let start = node + rel as usize;
    if rel == 0 || start + count * N * 4 > d.len() {
        return Ok(Vec::new());
    }
    (0..count).map(|i| f32s_at(d, start + i * N * 4)).collect()
}

fn parse_node_list(
    d: &[u8],
    first_off: usize,
    depth: usize,
    version_norm: u16,
) -> Result<Vec<EmpNode>> {
    if depth > 32 || first_off == 0 || first_off + 0xA0 > d.len() {
        return Ok(Vec::new());
    }
    let mut nodes = Vec::new();
    let mut cur = first_off;
    let mut visited = 0usize;
    while cur != 0 && cur + 0xA0 <= d.len() && visited < 256 {
        visited += 1;
        let name = fixed_str_at(d, cur, 0x20)?;
        let mut node_flags = u32_at(d, cur + 0x20)?;
        let kind = u16_at(d, cur + 0x24)?;
        let max_nodes = i16_at(d, cur + 0x26)?;
        let life = i16_at(d, cur + 0x28)?;
        let life_random = i16_at(d, cur + 0x2A)?;
        let start = u8_at(d, cur + 0x2C)?;
        let start_random = u8_at(d, cur + 0x2D)?;
        let interval = u8_at(d, cur + 0x2E)?;
        let interval_random = u8_at(d, cur + 0x2F)?;
        let amount = i16_at(d, cur + 0x34)?;
        let amount_random = i16_at(d, cur + 0x36)?;
        let position = f32s_at(d, cur + 0x40)?;
        let position_range = f32s_at(d, cur + 0x50)?;
        let rotation = f32s_at(d, cur + 0x60)?;
        let rotation_range = f32s_at(d, cur + 0x70)?;
        let animation = parse_emp_animation(d, cur + 0x88)?;

        let anim_count = i16_at(d, cur + 0x90)?.max(0) as usize;
        let child_count = i16_at(d, cur + 0x92)?.max(0) as usize;
        let anims_rel = u32_at(d, cur + 0x94)? as usize;
        let next_rel = u32_at(d, cur + 0x98)? as usize;
        let child_rel = u32_at(d, cur + 0x9C)? as usize;

        let mut modifiers = Vec::with_capacity(anim_count);
        if anims_rel != 0 {
            for ai in 0..anim_count {
                modifiers.push(parse_emp_animation(d, cur + anims_rel + ai * 8)?);
            }
        }

        let is_textured = (kind & node_kind::FLAG_TEXTURE) != 0;
        let mut emit = [(0.0, 0.0); 5];
        let mut emit_shape = EmitShape::None;
        let mut emit_step = 0.0f32;
        let mut emit_model = None;
        let mut batch_order = 0u32;
        let mut depth_shift = 0.0f32;
        let mut material_index = -1i16;
        let mut textures = Vec::new();
        let mut size_x = 1.0f32;
        let mut size_x_range = 0.0f32;
        let mut size_z = 1.0f32;
        let mut size_z_range = 0.0f32;
        let mut size_y = 1.0f32;
        let mut size_y_range = 0.0f32;
        let mut color = [1.0f32; 4];
        let mut color_range = [0.0f32; 4];
        let mut color2 = [1.0f32; 4];
        let mut angle = 0.0f32;
        let mut angle_range = 0.0f32;
        let mut angle_speed = 0.0f32;
        let mut angle_speed_range = 0.0f32;
        let mut axis = [0.0, 0.0, 1.0, 0.0];
        let mut ribbon = None;
        let mut ring = None;
        let mut mesh = None;

        if is_textured && cur + 0x120 <= d.len() {
            batch_order = u32_at(d, cur + 0xA0)?;
            depth_shift = f32_at(d, cur + 0xA4)?;
            material_index = i16_at(d, cur + 0xB0)?;
            let tex_count = i16_at(d, cur + 0xB2)?.max(0) as usize;
            let tex_table_rel = u32_at(d, cur + 0xB4)? as usize;
            if tex_table_rel != 0 {
                for ti in 0..tex_count {
                    if cur + tex_table_rel + ti * 4 + 4 > d.len() {
                        break;
                    }
                    let trel = u32_at(d, cur + tex_table_rel + ti * 4)? as usize;
                    if trel != 0 && cur + trel + 0x1C <= d.len() {
                        textures.push(parse_emp_texture(d, cur + trel)?);
                    }
                }
            }
            size_x = f32_at(d, cur + 0xB8)?;
            size_x_range = f32_at(d, cur + 0xBC)?;
            size_z = f32_at(d, cur + 0xC0)?;
            size_z_range = f32_at(d, cur + 0xC4)?;
            size_y = f32_at(d, cur + 0xC8)?;
            size_y_range = f32_at(d, cur + 0xCC)?;
            color = f32s_at(d, cur + 0xD0)?;
            color_range = f32s_at(d, cur + 0xE0)?;
            color2 = f32s_at(d, cur + 0xF0)?;
            if kind == node_kind::RIBBON_203 {
                let count = i16_at(d, cur + 0x116)?.max(0) as usize + 1;
                ribbon = Some(EmpRibbon {
                    point_life: i16_at(d, cur + 0x110)?,
                    point_life_random: i16_at(d, cur + 0x112)?,
                    interval: i16_at(d, cur + 0x114)?,
                    side: u8_at(d, cur + 0x118)? as i8,
                    weights: parse_rows(d, cur, u32_at(d, cur + 0x11C)?, count)?,
                });
            }
            angle = f32_at(d, cur + 0x110)?;
            angle_range = f32_at(d, cur + 0x114)?;
            angle_speed = f32_at(d, cur + 0x118)?;
            angle_speed_range = f32_at(d, cur + 0x11C)?;

            // Apply `EmParticle::convert` version < 0x92c0 fixup
            if version_norm < (0x92C0 & 0x7FFF) {
                let unk20_13 = (node_flags >> 13) & 1;
                node_flags &= !node_flags::SAME_MASK;
                if unk20_13 != 0 {
                    node_flags |= 3 << 15;
                    size_z_range = size_x_range;
                } else {
                    node_flags |= 7 << 15;
                }
            }

            if cur + 0x130 <= d.len() {
                axis = f32s_at(d, cur + 0x120)?;
            }
            if kind == node_kind::CONE && cur + 0x128 <= d.len() {
                let count = i16_at(d, cur + 0x120)?.max(0) as usize + 1;
                ring = Some(EmpRing {
                    facing: u8_at(d, cur + 0x122)? as i8,
                    corners: parse_rows(d, cur, u32_at(d, cur + 0x124)?, count)?,
                });
            }
            if kind == node_kind::MESH && cur + 0x138 <= d.len() {
                let mesh_rel = u32_at(d, cur + 0x134)? as usize;
                if mesh_rel != 0 {
                    mesh = parse_emg(d, cur + mesh_rel).ok();
                }
            }
        } else if (kind & 0x100) != 0 && cur + 0xD0 <= d.len() {
            let count = if kind == node_kind::EMITTER_4 { 3 } else { 5 };
            for (ei, slot) in emit.iter_mut().take(count).enumerate() {
                *slot = (
                    f32_at(d, cur + 0xA0 + ei * 8)?,
                    f32_at(d, cur + 0xA4 + ei * 8)?,
                );
            }
            if kind == node_kind::EMITTER_4 {
                let model_rel = u32_at(d, cur + 0xBC)? as usize;
                if model_rel != 0 {
                    emit_model = parse_emg(d, cur + model_rel).ok();
                }
            } else {
                emit_shape = match i16_at(d, cur + 0xC8)? {
                    0 => EmitShape::Circle,
                    1 => EmitShape::Rectangle,
                    _ => EmitShape::None,
                };
                emit_step = f32_at(d, cur + 0xCC)?;
            }
        }

        let children = if child_rel != 0 && child_count > 0 {
            parse_node_list(d, cur + child_rel, depth + 1, version_norm)?
        } else {
            Vec::new()
        };

        nodes.push(EmpNode {
            name,
            node_flags,
            kind,
            max_nodes,
            life,
            life_random,
            start,
            start_random,
            interval,
            interval_random,
            amount,
            amount_random,
            position,
            position_range,
            rotation,
            rotation_range,
            animation,
            modifiers,
            emit,
            emit_shape,
            emit_step,
            emit_model,
            batch_order,
            depth_shift,
            material_index,
            textures,
            size_x,
            size_x_range,
            size_z,
            size_z_range,
            size_y,
            size_y_range,
            color,
            color_range,
            color2,
            angle,
            angle_range,
            angle_speed,
            angle_speed_range,
            axis,
            ribbon,
            ring,
            mesh,
            children,
        });

        if next_rel == 0 {
            break;
        }
        cur += next_rel;
    }
    Ok(nodes)
}

impl EmpFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        if d.len() < 0x14 {
            return Err(FormatError::UnexpectedEof {
                expected: 0x14,
                actual: d.len(),
            });
        }
        let version = u16_at(d, 0x08)?;
        let flags = u8_at(d, 0x0A)?;
        let minor = u16_at(d, 0x0A)?;
        let version_norm = if version < 0x8000 {
            ((((version | 0xFFF0) << 5) | (minor & 0x1F)) << 6) & 0x7FFF
        } else {
            version & 0x7FFF
        };
        let root_off = u32_at(d, 0x10)? as usize;
        let roots = if root_off != 0 {
            parse_node_list(d, root_off, 0, version_norm)?
        } else {
            Vec::new()
        };
        Ok(Self {
            version,
            flags,
            roots,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_magic_and_short_input() {
        assert!(EmpFile::parse(b"BAD!").is_err());
        assert!(EmpFile::parse(b"#EMP\x00\x00").is_err());
    }

    fn track(interpolation: EmpInterpolation, looped: bool) -> EmpTrack {
        EmpTrack {
            parameter: 2,
            component: 0,
            interpolation,
            looped,
            random_range: 0.0,
            duration: 101,
            keys: vec![0, 50, 100],
            values: vec![1.0, 3.0, 5.0],
        }
    }

    #[test]
    fn emp_track_interpolates_and_keeps_the_last_key() {
        let tr = track(EmpInterpolation::Linear, false);
        assert_eq!(tr.evaluate(0), Some(1.0));
        assert_eq!(tr.evaluate(25 << 16), Some(2.0));
        assert_eq!(tr.evaluate(75 << 16), Some(4.0));
        assert_eq!(tr.evaluate(150 << 16), Some(5.0));
    }

    #[test]
    fn emp_track_steps_and_loops() {
        let tr = track(EmpInterpolation::Step, false);
        assert_eq!(tr.evaluate(49 << 16), Some(1.0));
        assert_eq!(tr.evaluate(50 << 16), Some(3.0));
        let tr = EmpTrack {
            duration: 51,
            ..track(EmpInterpolation::Linear, true)
        };
        assert_eq!(tr.evaluate(75 << 16), Some(2.0));
        assert_eq!(track(EmpInterpolation::None, false).evaluate(0), None);
    }
}

//! `#EMP` (Effect Particle) parser.
//!
//! Layout comes directly from `xgcore/Eva/EmParticleEngine.h`, `EmParticle.cpp`,
//! `EmParticleNode1.cpp`, `EmParticleNode2.cpp`, and `EmParticleTexture.cpp`
//! (`EMP_HEADER`, `EMP_NODE`, `EMP_ANIMATION`, `EMP_TRACK`, `EMP_TEXTURE`,
//! `EMP_TEXTURE_FRAMES`, `EMP_MESH`).

use crate::bin_util::*;
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#EMP";

/// `EMP_NODE::node_flags` (`EmParticleEngine.h`).
pub mod node_flags {
    pub const LOOP: u32 = 0x0000_0002;
    pub const ALONG_VELOCITY: u32 = 0x0000_0010;
    pub const HIDDEN: u32 = 0x0000_0800;
    pub const SIZES: u32 = 0x0000_1000;
    pub const SIZE_RANGES: u32 = 0x0000_2000;
    pub const COLOR2: u32 = 0x0000_4000;
    pub const SAME_X: u32 = 0x0000_8000;
    pub const SAME_Y: u32 = 0x0001_0000;
    pub const SAME_Z: u32 = 0x0002_0000;
    pub const SAME_MASK: u32 = 0x0003_8000;
    pub const BOTH_WAYS: u32 = 0x0010_0000;
    pub const RANDOM_AXIS: u32 = 0x0040_0000;
    pub const FLAG_24: u32 = 0x0100_0000;
}

/// `EMP_NODE::flags` node kind (`EmParticleEngine.h`).
pub mod node_kind {
    pub const EMPTY: u16 = 0x000;
    pub const EMITTER_0: u16 = 0x100;
    pub const EMITTER_1: u16 = 0x101;
    pub const EMITTER_2: u16 = 0x102;
    pub const EMITTER_3: u16 = 0x103;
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

/// One animated channel in an [`EmpAnimation`] (`EMP_TRACK`, 16 bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EmpTrack {
    pub parameter: u8,
    pub component: u8,
    pub unk01_hi: u8,
    pub random_range: f32,
    pub keys: Vec<u16>,
    pub values: Vec<f32>,
}

impl EmpTrack {
    /// Evaluates this track at normalized life percent `pct` (`0.0..=100.0`).
    pub fn evaluate(&self, pct: f32) -> Option<f32> {
        let n = self.keys.len().min(self.values.len());
        if n == 0 {
            return None;
        }
        if n == 1 || pct <= self.keys[0] as f32 {
            return Some(self.values[0]);
        }
        if pct >= self.keys[n - 1] as f32 {
            return Some(self.values[n - 1]);
        }
        let mut i0 = 0usize;
        for i in 0..n - 1 {
            if pct >= self.keys[i] as f32 {
                i0 = i;
            } else {
                break;
            }
        }
        let t0 = self.keys[i0] as f32;
        let t1 = self.keys[i0 + 1] as f32;
        let span = t1 - t0;
        let ratio = if span > 0.0 { (pct - t0) / span } else { 0.0 };
        Some(self.values[i0] * (1.0 - ratio) + self.values[i0 + 1] * ratio)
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
    pub address: u8,
    pub filter: u8,
    pub mirror_x: u8,
    pub mirror_y: u8,
    pub mode: EmpTextureMode,
}

/// One mesh part inside a `0x204` (`EMP_MESH_PART`) particle node.
#[derive(Debug, Clone, PartialEq)]
pub struct EmpMeshPart {
    pub vertices: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u16>,
}

/// Embedded mesh for `node_kind::MESH` (`0x204`) particle nodes (`EMP_MESH`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmpMesh {
    pub parts: Vec<EmpMeshPart>,
}

/// One node in a `#EMP` particle tree (`EMP_NODE`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmpNode {
    pub name: String,
    pub node_flags: u32,
    /// Node type (`node_kind::*`, `EMP_NODE::flags`).
    pub kind: u16,
    pub life: i16,
    pub life_random: i16,
    pub delay: u8,
    pub delay_random: u8,
    pub interval: u8,
    pub interval_random: u8,
    pub max_particles: u16,
    pub unk32: u16,
    pub amount: i16,
    pub amount_random: i16,
    pub position: [f32; 4],
    pub position_range: [f32; 4],
    pub rotation: [f32; 4],
    pub rotation_range: [f32; 4],
    pub animation: EmpAnimation,
    pub modifiers: Vec<EmpAnimation>,
    /// Types `0x100..=0x104`: up to 3 `(value, range)` emission parameters.
    pub emit: [(f32, f32); 3],
    /// Types `0x200..=0x205`: draw batch order (`unka0`).
    pub batch_order: u32,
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
    pub segment_count: i16,
    pub mesh: Option<EmpMesh>,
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
            let unk01_hi = b1 >> 4;
            let random_range = f32_at(d, to + 4)?;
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
                        keys.push(u16_at(d, kbase + ki * 2)?);
                        values.push(f32_at(d, vbase + ki * 4)?);
                    }
                }
            }
            tracks.push(EmpTrack {
                parameter,
                component,
                unk01_hi,
                random_range,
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
    let address = u8_at(d, off + 4)?;
    let filter = u8_at(d, off + 5)?;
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
        filter,
        mirror_x,
        mirror_y,
        mode,
    })
}

fn parse_emp_mesh(d: &[u8], off: usize) -> Result<EmpMesh> {
    if off + 8 > d.len() {
        return Ok(EmpMesh { parts: Vec::new() });
    }
    let part_count = u16_at(d, off + 6)? as usize;
    let mut parts = Vec::with_capacity(part_count);
    for i in 0..part_count {
        if off + 8 + i * 4 + 4 > d.len() {
            break;
        }
        let prel = u32_at(d, off + 8 + i * 4)? as usize;
        if prel == 0 {
            continue;
        }
        let po = off + prel;
        if po + 0x18 > d.len() {
            continue;
        }
        // EMP_MESH_PART: +0x10 vertex_count (u16), +0x12 index_count (u16),
        // +0x14 vertex_offset (u32), +0x18 index_offset (u32) — or inline strip.
        // We parse safely when offsets fall inside the file and leave empty otherwise.
        let vert_count = u16_at(d, po + 0x10)? as usize;
        let v_off = u32_at(d, po + 0x14).unwrap_or(0) as usize;
        let mut vertices = Vec::new();
        let mut uvs = Vec::new();
        let mut indices = Vec::new();
        if vert_count > 0 && v_off >= 0x18 && po + v_off + vert_count * 20 <= d.len() {
            let vb = po + v_off;
            vertices.reserve(vert_count);
            uvs.reserve(vert_count);
            for vi in 0..vert_count {
                let vo = vb + vi * 20;
                vertices.push(f32s_at(d, vo)?);
                uvs.push(f32s_at(d, vo + 12)?);
            }
            for vi in 0..vert_count as u16 {
                indices.push(vi);
            }
        }
        parts.push(EmpMeshPart {
            vertices,
            uvs,
            indices,
        });
    }
    Ok(EmpMesh { parts })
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
        let life = i16_at(d, cur + 0x28)?;
        let life_random = i16_at(d, cur + 0x2A)?;
        let delay = u8_at(d, cur + 0x2C)?;
        let delay_random = u8_at(d, cur + 0x2D)?;
        let interval = u8_at(d, cur + 0x2E)?;
        let interval_random = u8_at(d, cur + 0x2F)?;
        let max_particles = u16_at(d, cur + 0x30)?;
        let unk32 = u16_at(d, cur + 0x32)?;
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
        let mut emit = [(0.0, 0.0); 3];
        let mut batch_order = 0u32;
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
        let mut segment_count = 0i16;
        let mut mesh = None;

        if is_textured && cur + 0x120 <= d.len() {
            batch_order = u32_at(d, cur + 0xA0)?;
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
                segment_count = i16_at(d, cur + 0x120)?;
            }
            if kind == node_kind::MESH && cur + 0x138 <= d.len() {
                let mesh_rel = u32_at(d, cur + 0x134)? as usize;
                if mesh_rel != 0 {
                    mesh = Some(parse_emp_mesh(d, cur + mesh_rel)?);
                }
            }
        } else if (kind & 0x100) != 0 && cur + 0xB8 <= d.len() {
            for (ei, slot) in emit.iter_mut().enumerate() {
                *slot = (
                    f32_at(d, cur + 0xA0 + ei * 8)?,
                    f32_at(d, cur + 0xA4 + ei * 8)?,
                );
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
            life,
            life_random,
            delay,
            delay_random,
            interval,
            interval_random,
            max_particles,
            unk32,
            amount,
            amount_random,
            position,
            position_range,
            rotation,
            rotation_range,
            animation,
            modifiers,
            emit,
            batch_order,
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
            segment_count,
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

    #[test]
    fn emp_track_interpolates_and_clamps() {
        let tr = EmpTrack {
            parameter: 2,
            component: 0,
            unk01_hi: 1,
            random_range: 0.0,
            keys: vec![0, 50, 100],
            values: vec![1.0, 3.0, 5.0],
        };
        assert_eq!(tr.evaluate(-10.0), Some(1.0));
        assert_eq!(tr.evaluate(25.0), Some(2.0));
        assert_eq!(tr.evaluate(75.0), Some(4.0));
        assert_eq!(tr.evaluate(150.0), Some(5.0));
    }
}

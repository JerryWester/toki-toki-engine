//! `#EMD` mesh container (models → meshes → submeshes → triangle lists).
//!
//! All offsets are little-endian `u32`s relative to the structure that contains them:
//! the model table is relative to the EMD start, mesh entries to their model,
//! submesh entries to their mesh, and vertex/index/texture data to their submesh.

use crate::bin_util::*;
use crate::{FormatError, Result};

pub mod vertex_flags {
    pub const POSITION: u32 = 0x1;
    pub const NORMAL: u32 = 0x2;
    pub const TEX_UV: u32 = 0x4;
    pub const TEX2_UV: u32 = 0x8;
    pub const COLOR: u32 = 0x40;
    pub const TANGENT: u32 = 0x80;
    pub const BLEND_WEIGHT: u32 = 0x200;
    pub const COMPRESSED: u32 = 0x8000;
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Aabb {
    pub center: [f32; 4],
    pub min: [f32; 4],
    pub max: [f32; 4],
}

/// Decoded vertex in a uniform, renderer-friendly layout.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmdVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub uv2: [f32; 2],
    pub tangent: [f32; 3],
    /// Red, green, blue and alpha.
    pub color: [u8; 4],
    pub blend_indices: [u8; 4],
    pub blend_weights: [f32; 4],
}

impl Default for EmdVertex {
    fn default() -> Self {
        Self {
            position: [0.0; 3],
            normal: [0.0, 1.0, 0.0],
            uv: [0.0; 2],
            uv2: [0.0; 2],
            tangent: [1.0, 0.0, 0.0],
            color: [255; 4],
            blend_indices: [0; 4],
            blend_weights: [0.0; 4],
        }
    }
}

/// Per-submesh texture sampler reference into the companion `.emb`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmdTextureDef {
    pub flags: u8,
    pub texture_index: u8,
    /// Address modes, U in the high nibble and V in the low one
    /// (`EMG_SAMPLER`): 0 wrap, 1 mirror, 2 clamp.
    pub address: u8,
    /// Filters: magnification in the high nibble, minification in the low one.
    pub filter: u8,
    pub tile_u: f32,
    pub tile_v: f32,
}

/// How a texture repeats outside 0..1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureAddress {
    Wrap,
    Mirror,
    Clamp,
}

impl TextureAddress {
    /// `EmMeshGroup::updateSamplers`' address table.
    pub(crate) fn from_nibble(mode: u8) -> Self {
        match mode {
            1 => Self::Mirror,
            2 => Self::Clamp,
            _ => Self::Wrap,
        }
    }
}

impl EmdTextureDef {
    pub fn address_u(&self) -> TextureAddress {
        TextureAddress::from_nibble(self.address >> 4)
    }

    pub fn address_v(&self) -> TextureAddress {
        TextureAddress::from_nibble(self.address & 0xF)
    }
}

#[derive(Debug, Clone)]
pub struct EmdTriangleList {
    pub indices: Vec<u32>,
    pub bone_names: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EmdSubmesh {
    /// Submesh name; matches a material name in the companion `.emm`.
    pub name: String,
    pub aabb: Aabb,
    pub vertex_flags: u32,
    pub vertices: Vec<EmdVertex>,
    pub triangle_lists: Vec<EmdTriangleList>,
    pub texture_defs: Vec<EmdTextureDef>,
}

#[derive(Debug, Clone)]
pub struct EmdMesh {
    pub name: String,
    pub aabb: Aabb,
    pub submeshes: Vec<EmdSubmesh>,
}

#[derive(Debug, Clone)]
pub struct EmdModel {
    pub name: String,
    pub meshes: Vec<EmdMesh>,
}

#[derive(Debug, Clone)]
pub struct Emd {
    pub models: Vec<EmdModel>,
}

/// Computes the stored vertex stride for a given flag set.
pub fn vertex_stride(flags: u32) -> usize {
    use vertex_flags::*;
    let c = flags & COMPRESSED != 0;
    let mut size = 0;
    if flags & POSITION != 0 {
        size += 12;
    }
    if flags & NORMAL != 0 {
        size += if c { 8 } else { 12 };
    }
    if flags & TANGENT != 0 {
        size += if c { 8 } else { 12 };
    }
    if flags & TEX_UV != 0 {
        size += if c { 4 } else { 8 };
    }
    if flags & TEX2_UV != 0 {
        size += if c { 4 } else { 8 };
    }
    if flags & COLOR != 0 {
        size += 4;
    }
    if flags & BLEND_WEIGHT != 0 {
        size += 4 + if c { 8 } else { 12 };
    }
    size
}

fn read_aabb(d: &[u8], off: usize) -> Result<Aabb> {
    Ok(Aabb {
        center: f32s_at::<4>(d, off)?,
        min: f32s_at::<4>(d, off + 16)?,
        max: f32s_at::<4>(d, off + 32)?,
    })
}

pub(crate) fn decode_vertex(d: &[u8], off: usize, flags: u32) -> Result<EmdVertex> {
    read_vertex(d, off, flags)
}

fn read_vertex(d: &[u8], mut o: usize, flags: u32) -> Result<EmdVertex> {
    use vertex_flags::*;
    let c = flags & COMPRESSED != 0;
    let mut v = EmdVertex::default();

    // Exact XV2 #EMD attribute stream order:
    // POSITION (0x1) -> NORMAL (0x2) -> TEX_UV (0x4) -> TEX2_UV (0x8)
    // -> TANGENT (0x80) -> COLOR (0x40) -> BLEND_WEIGHT (0x200).
    if flags & POSITION != 0 {
        v.position = f32s_at::<3>(d, o)?;
        o += 12;
    }
    if flags & NORMAL != 0 {
        if c {
            v.normal = [half_at(d, o)?, half_at(d, o + 2)?, half_at(d, o + 4)?];
            o += 8;
        } else {
            v.normal = f32s_at::<3>(d, o)?;
            o += 12;
        }
    }
    if flags & TEX_UV != 0 {
        if c {
            v.uv = [half_at(d, o)?, half_at(d, o + 2)?];
            o += 4;
        } else {
            v.uv = f32s_at::<2>(d, o)?;
            o += 8;
        }
    }
    if flags & TEX2_UV != 0 {
        if c {
            v.uv2 = [half_at(d, o)?, half_at(d, o + 2)?];
            o += 4;
        } else {
            v.uv2 = f32s_at::<2>(d, o)?;
            o += 8;
        }
    }
    if flags & TANGENT != 0 {
        if c {
            v.tangent = [half_at(d, o)?, half_at(d, o + 2)?, half_at(d, o + 4)?];
            o += 8;
        } else {
            v.tangent = f32s_at::<3>(d, o)?;
            o += 12;
        }
    }
    if flags & COLOR != 0 {
        check(d, o, 4)?;
        // Blue first in the file: format 87, `B8G8R8A8_UNORM`, in the vertex
        // declarations at 0x180113df0 of `xgcore.dll`.
        v.color = [d[o + 2], d[o + 1], d[o], d[o + 3]];
        o += 4;
    }
    if flags & BLEND_WEIGHT != 0 {
        check(d, o, 4)?;
        v.blend_indices = [d[o], d[o + 1], d[o + 2], d[o + 3]];
        o += 4;
        if c {
            let w = [half_at(d, o)?, half_at(d, o + 2)?, half_at(d, o + 4)?];
            v.blend_weights = [w[0], w[1], w[2], 1.0 - w[0] - w[1] - w[2]];
        } else {
            let w = f32s_at::<3>(d, o)?;
            v.blend_weights = [w[0], w[1], w[2], 1.0 - w[0] - w[1] - w[2]];
        }
    }
    Ok(v)
}

/// Reads a triangle list's vertex indices. They are 16-bit unless the list
/// itself has more than 65535 of them; the number of vertices plays no part.
fn read_indices(d: &[u8], off: usize, count: usize) -> Result<Vec<u32>> {
    let wide = count > u16::MAX as usize;
    check(d, off, count * if wide { 4 } else { 2 })?;
    (0..count)
        .map(|i| {
            if wide {
                u32_at(d, off + i * 4)
            } else {
                Ok(u16_at(d, off + i * 2)? as u32)
            }
        })
        .collect()
}

fn read_submesh(d: &[u8], base: usize) -> Result<EmdSubmesh> {
    let aabb = read_aabb(d, base)?;
    let vertex_flags = u32_at(d, base + 0x30)?;
    let vertex_size = u32_at(d, base + 0x34)? as usize;
    let vertex_count = u32_at(d, base + 0x38)? as usize;
    let vertex_offset = u32_at(d, base + 0x3C)? as usize;
    let name = cstr_at(d, base + u32_at(d, base + 0x40)? as usize)?;
    let tex_count = u8_at(d, base + 0x45)? as usize;
    let tri_count = u16_at(d, base + 0x46)? as usize;
    let tex_offset = u32_at(d, base + 0x48)? as usize;
    let tri_table = u32_at(d, base + 0x4C)? as usize;

    if vertex_size < vertex_stride(vertex_flags) {
        return Err(FormatError::Unsupported(
            "EMD vertex stride smaller than flags imply",
        ));
    }

    let vbase = base + vertex_offset;
    check(d, vbase, vertex_size * vertex_count)?;
    let mut vertices = Vec::with_capacity(vertex_count);
    for i in 0..vertex_count {
        vertices.push(read_vertex(d, vbase + i * vertex_size, vertex_flags)?);
    }

    let mut texture_defs = Vec::with_capacity(tex_count);
    for i in 0..tex_count {
        let t = base + tex_offset + i * 12;
        texture_defs.push(EmdTextureDef {
            flags: u8_at(d, t)?,
            texture_index: u8_at(d, t + 1)?,
            address: u8_at(d, t + 2)?,
            filter: u8_at(d, t + 3)?,
            tile_u: f32_at(d, t + 4)?,
            tile_v: f32_at(d, t + 8)?,
        });
    }

    let mut triangle_lists = Vec::with_capacity(tri_count);
    for i in 0..tri_count {
        let t = base + u32_at(d, base + tri_table + i * 4)? as usize;
        let face_count = u32_at(d, t)? as usize;
        let bone_count = u32_at(d, t + 4)? as usize;
        let face_off = t + u32_at(d, t + 8)? as usize;
        let bone_off = u32_at(d, t + 12)? as usize;

        let indices = read_indices(d, face_off, face_count)?;

        let mut bone_names = Vec::with_capacity(bone_count);
        if bone_off != 0 {
            for b in 0..bone_count {
                let name_off = u32_at(d, t + bone_off + b * 4)? as usize;
                bone_names.push(cstr_at(d, t + name_off)?);
            }
        }
        triangle_lists.push(EmdTriangleList {
            indices,
            bone_names,
        });
    }

    Ok(EmdSubmesh {
        name,
        aabb,
        vertex_flags,
        vertices,
        triangle_lists,
        texture_defs,
    })
}

fn read_mesh(d: &[u8], base: usize) -> Result<EmdMesh> {
    let aabb = read_aabb(d, base)?;
    let name = cstr_at(d, base + u32_at(d, base + 0x30)? as usize)?;
    let count = u16_at(d, base + 0x36)? as usize;
    let table = base + u32_at(d, base + 0x38)? as usize;
    let mut submeshes = Vec::with_capacity(count);
    for i in 0..count {
        let off = u32_at(d, table + i * 4)? as usize;
        submeshes.push(read_submesh(d, base + off)?);
    }
    Ok(EmdMesh {
        name,
        aabb,
        submeshes,
    })
}

impl Emd {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#EMD")?;
        let model_count = u16_at(d, 0x12)? as usize;
        let model_table = u32_at(d, 0x14)? as usize;
        let name_table = u32_at(d, 0x18)? as usize;

        let mut models = Vec::with_capacity(model_count);
        for i in 0..model_count {
            let base = u32_at(d, model_table + i * 4)? as usize;
            if base == 0 {
                continue;
            }
            let name = if name_table != 0 {
                cstr_at(d, u32_at(d, name_table + i * 4)? as usize)?
            } else {
                String::new()
            };
            let mesh_count = u16_at(d, base + 2)? as usize;
            let mesh_table = base + u32_at(d, base + 4)? as usize;
            let mut meshes = Vec::with_capacity(mesh_count);
            for m in 0..mesh_count {
                let off = u32_at(d, mesh_table + m * 4)? as usize;
                meshes.push(read_mesh(d, base + off)?);
            }
            models.push(EmdModel { name, meshes });
        }
        Ok(Self { models })
    }

    pub fn submeshes(&self) -> impl Iterator<Item = (&EmdModel, &EmdMesh, &EmdSubmesh)> {
        self.models.iter().flat_map(|model| {
            model
                .meshes
                .iter()
                .flat_map(move |mesh| mesh.submeshes.iter().map(move |s| (model, mesh, s)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn address_modes_are_packed_in_one_byte() {
        let def = |address| EmdTextureDef {
            flags: 0,
            texture_index: 0,
            address,
            filter: 0x22,
            tile_u: 1.0,
            tile_v: 1.0,
        };
        assert_eq!(def(0x00).address_u(), TextureAddress::Wrap);
        assert_eq!(def(0x12).address_u(), TextureAddress::Mirror);
        assert_eq!(def(0x12).address_v(), TextureAddress::Clamp);
    }

    #[test]
    fn index_width_follows_the_index_count() {
        let wide: Vec<u8> = (0..65_538u32).flat_map(|i| (i % 7).to_le_bytes()).collect();
        let got = read_indices(&wide, 0, 65_538).unwrap();
        assert!(got.iter().enumerate().all(|(i, &v)| v == i as u32 % 7));

        let narrow: Vec<u8> = (0..65_535u16).flat_map(|i| (i % 7).to_le_bytes()).collect();
        let got = read_indices(&narrow, 0, 65_535).unwrap();
        assert!(got.iter().enumerate().all(|(i, &v)| v == i as u32 % 7));
    }

    #[test]
    fn tangents_are_read_between_uvs_and_colour() {
        use vertex_flags::*;
        let flags = POSITION | NORMAL | TEX_UV | TANGENT | COLOR;
        let mut d = Vec::new();
        for f in [1.0f32, 2.0, 3.0, 0.0, 1.0, 0.0, 0.5, 0.25, 0.0, 0.0, 1.0] {
            d.extend(f.to_le_bytes());
        }
        d.extend([1, 2, 3, 4]);
        assert_eq!(d.len(), vertex_stride(flags));
        let v = read_vertex(&d, 0, flags).unwrap();
        assert_eq!(v.tangent, [0.0, 0.0, 1.0]);
        assert_eq!(v.color, [3, 2, 1, 4]);
    }
}

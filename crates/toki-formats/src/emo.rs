//! `#EMO` (Effect Object / Embedded `#EMG` Mesh + Skeleton) parser.
//!
//! Layout comes directly from `xgcore/Eva/EmObject.h` and `EmModel.h`
//! (`EMO_HEADER`, `EMO_NODE_HEAD`, `EMO_NODE`, `EMO_MODEL_GROUP_HEAD`,
//! `EMO_MODEL_GROUP`, `EMG_HEADER`, `EMG_MESH_GROUP`, `EMG_MESH`,
//! `EMG_TEXTURE`, `EMG_SAMPLER`).

use glam::Mat4;

use crate::bin_util::*;
use crate::emd::{self, EmdTextureDef, EmdVertex};
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#EMO";

/// One skeleton node in a `#EMO` file (`EMO_NODE`, `0x50` bytes).
#[derive(Debug, Clone)]
pub struct EmoNode {
    pub name: String,
    pub parent: i16,
    pub child: i16,
    pub sibling: i16,
    pub flags: u16,
    pub length: f32,
    /// Rest pose transform relative to parent (`EMO_NODE::matrix`).
    pub local_matrix: Mat4,
    /// Inverse bind matrix when `palette_offset != 0`.
    pub inverse_bind: Option<Mat4>,
}

/// One draw call inside an [`EmoMeshGroup`] (`EMG_MESH`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmoMesh {
    pub material_name: String,
    pub texture_group_index: u16,
    /// The vertices of the group that this draws. A group can hold those of
    /// dozens of meshes.
    pub vertices: Vec<u32>,
    /// Triangle list over [`Self::vertices`] (strips are converted on load).
    pub indices: Vec<u32>,
    /// Skeleton node indices referenced by vertex `blend_indices`.
    pub bones: Vec<u16>,
}

/// Shared vertex buffer and texture sets inside an [`EmoModel`] (`EMG_MESH_GROUP`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmoMeshGroup {
    pub vertex_flags: u32,
    pub vertices: Vec<EmdVertex>,
    pub texture_groups: Vec<Vec<EmdTextureDef>>,
    pub meshes: Vec<EmoMesh>,
}

/// One embedded `#EMG` model (`EMG_HEADER`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmoModel {
    /// Skeleton node index this model is attached to (`-1` if none).
    pub node_index: i16,
    pub mesh_groups: Vec<EmoMeshGroup>,
}

/// One model group (`EMO_MODEL_GROUP`).
#[derive(Debug, Clone)]
pub struct EmoModelGroup {
    pub name: String,
    pub models: Vec<Option<EmoModel>>,
}

/// Parsed `#EMO` file.
#[derive(Debug, Clone, Default)]
pub struct EmoFile {
    pub nodes: Vec<EmoNode>,
    pub model_groups: Vec<EmoModelGroup>,
}

fn read_mat4(d: &[u8], off: usize) -> Result<Mat4> {
    let f = f32s_at::<16>(d, off)?;
    Ok(Mat4::from_cols_array(&f))
}

fn strip_to_triangles(strip: &[u16]) -> Vec<u32> {
    let mut out = Vec::new();
    if strip.len() < 3 {
        return out;
    }
    for i in 0..strip.len() - 2 {
        let a = strip[i];
        let b = strip[i + 1];
        let c = strip[i + 2];
        // Skip degenerate restart triangles
        if a == b || b == c || a == c {
            continue;
        }
        if i % 2 == 0 {
            out.push(a as u32);
            out.push(b as u32);
            out.push(c as u32);
        } else {
            out.push(a as u32);
            out.push(c as u32);
            out.push(b as u32);
        }
    }
    out
}

/// Splits a triangle list into the vertices it uses, in the order of their
/// first use, and a triangle list over those. Leaves out triangles with a
/// vertex that does not exist.
fn used_vertices(triangles: &[u32], vertex_count: usize) -> (Vec<u32>, Vec<u32>) {
    let mut places = vec![None; vertex_count];
    let mut used = Vec::new();
    let mut indices = Vec::with_capacity(triangles.len());
    for triangle in triangles.as_chunks::<3>().0 {
        if triangle.iter().any(|&v| v as usize >= vertex_count) {
            continue;
        }
        indices.extend(triangle.iter().map(|&v| {
            *places[v as usize].get_or_insert_with(|| {
                used.push(v);
                used.len() as u32 - 1
            })
        }));
    }
    (used, indices)
}

impl EmoFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        if d.len() < 0x18 {
            return Err(FormatError::UnexpectedEof {
                expected: 0x18,
                actual: d.len(),
            });
        }
        let model_group_off = u32_at(d, 0x0C)? as usize;
        let skeleton_off = u32_at(d, 0x10)? as usize;

        // Parse skeleton (EMO_NODE_HEAD)
        let mut nodes = Vec::new();
        if skeleton_off != 0 && skeleton_off + 0x24 <= d.len() {
            let node_count = i16_at(d, skeleton_off)?.max(0) as usize;
            let node_rel = u32_at(d, skeleton_off + 0x08)? as usize;
            let name_table_rel = u32_at(d, skeleton_off + 0x0C)? as usize;
            let palette_rel = u32_at(d, skeleton_off + 0x1C)? as usize;

            for i in 0..node_count {
                let no = skeleton_off + node_rel + i * 0x50;
                let parent = i16_at(d, no)?;
                let child = i16_at(d, no + 2)?;
                let sibling = i16_at(d, no + 4)?;
                let flags = u16_at(d, no + 0x0A)?;
                let length = f32_at(d, no + 0x0C)?;
                let local_matrix = read_mat4(d, no + 0x10)?;
                let name = if name_table_rel != 0 {
                    let nrel = u32_at(d, skeleton_off + name_table_rel + i * 4)? as usize;
                    if nrel != 0 {
                        cstr_at(d, skeleton_off + nrel)?
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };
                let inverse_bind = if palette_rel != 0 {
                    let po = skeleton_off + palette_rel + i * 64;
                    if po + 64 <= d.len() {
                        Some(read_mat4(d, po)?)
                    } else {
                        None
                    }
                } else {
                    None
                };
                nodes.push(EmoNode {
                    name,
                    parent,
                    child,
                    sibling,
                    flags,
                    length,
                    local_matrix,
                    inverse_bind,
                });
            }
        }

        // Parse model groups (EMO_MODEL_GROUP_HEAD)
        let mut model_groups = Vec::new();
        if model_group_off != 0 && model_group_off + 8 <= d.len() {
            let group_count = i16_at(d, model_group_off)?.max(0) as usize;
            let name_table_rel = u32_at(d, model_group_off + 4)? as usize;

            for gi in 0..group_count {
                let name = if name_table_rel != 0 {
                    let nrel = u32_at(d, model_group_off + name_table_rel + gi * 4)? as usize;
                    if nrel != 0 {
                        cstr_at(d, model_group_off + nrel)?
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                };

                let grel = u32_at(d, model_group_off + 8 + gi * 4)? as usize;
                let mut models = Vec::new();
                if grel != 0 {
                    let go = model_group_off + grel;
                    let model_count = i16_at(d, go)?.max(0) as usize;
                    for mi in 0..model_count {
                        let mrel = u32_at(d, go + 4 + mi * 4)? as usize;
                        if mrel == 0 {
                            models.push(None);
                            continue;
                        }
                        models.push(Some(parse_emg(d, go + mrel)?));
                    }
                }
                model_groups.push(EmoModelGroup { name, models });
            }
        }

        Ok(Self {
            nodes,
            model_groups,
        })
    }
}

/// One model (`EMG_HEADER`) at `base`; `#EMP` nodes have them too.
pub(crate) fn parse_emg(d: &[u8], base: usize) -> Result<EmoModel> {
    let node_index = i16_at(d, base + 4)?;
    let mg_count = u16_at(d, base + 6)? as usize;
    let mut mesh_groups = Vec::with_capacity(mg_count);

    for mgi in 0..mg_count {
        let mg_rel = u32_at(d, base + 8 + mgi * 4)? as usize;
        if mg_rel == 0 {
            continue;
        }
        let mgo = base + mg_rel;
        let vertex_flags = u16_at(d, mgo)? as u32;
        let tex_count = u16_at(d, mgo + 4)? as usize;
        let tex_table_rel = u32_at(d, mgo + 0x0C)? as usize;
        let vert_count = u16_at(d, mgo + 0x10)? as usize;
        let vert_size = u16_at(d, mgo + 0x12)? as usize;
        let vert_rel = u32_at(d, mgo + 0x14)? as usize;
        let prim_type = u16_at(d, mgo + 0x18)?;
        let mesh_count = u16_at(d, mgo + 0x1A)? as usize;
        let mesh_table_rel = u32_at(d, mgo + 0x1C)? as usize;

        let mut vertices = Vec::with_capacity(vert_count);
        if vert_rel != 0 && vert_size > 0 {
            let vb = mgo + vert_rel;
            for vi in 0..vert_count {
                vertices.push(emd::decode_vertex(d, vb + vi * vert_size, vertex_flags)?);
            }
        }

        let mut texture_groups = Vec::with_capacity(tex_count);
        if tex_table_rel != 0 {
            for ti in 0..tex_count {
                let trel = u32_at(d, mgo + tex_table_rel + ti * 4)? as usize;
                let mut defs = Vec::new();
                if trel != 0 {
                    let to = mgo + trel;
                    let sampler_count = u16_at(d, to)? as usize;
                    for si in 0..sampler_count {
                        let so = to + 4 + si * 12;
                        defs.push(EmdTextureDef {
                            flags: u8_at(d, so)?,
                            texture_index: u8_at(d, so + 1)?,
                            address: u8_at(d, so + 2)?,
                            filter: u8_at(d, so + 3)?,
                            tile_u: f32_at(d, so + 4)?,
                            tile_v: f32_at(d, so + 8)?,
                        });
                    }
                }
                texture_groups.push(defs);
            }
        }

        let mut meshes = Vec::with_capacity(mesh_count);
        if mesh_table_rel != 0 {
            for mi in 0..mesh_count {
                let mrel = u32_at(d, mgo + mesh_table_rel + mi * 4)? as usize;
                if mrel == 0 {
                    continue;
                }
                let mo = mgo + mrel;
                let texture_group_index = u16_at(d, mo + 0x10)?;
                let index_count = u16_at(d, mo + 0x12)? as usize;
                let bone_count = u16_at(d, mo + 0x14)? as usize;
                let material_name = fixed_str_at(d, mo + 0x16, 0x20)?;

                let idx_base = mo + 0x36;
                let mut raw_indices = Vec::with_capacity(index_count);
                for ii in 0..index_count {
                    raw_indices.push(u16_at(d, idx_base + ii * 2)?);
                }
                let triangles: Vec<u32> = if prim_type == 1 {
                    strip_to_triangles(&raw_indices)
                } else {
                    raw_indices.into_iter().map(u32::from).collect()
                };
                let (used, indices) = used_vertices(&triangles, vertices.len());

                let bone_base = idx_base + index_count * 2;
                let mut bones = Vec::with_capacity(bone_count);
                for bi in 0..bone_count {
                    bones.push(u16_at(d, bone_base + bi * 2)?);
                }

                meshes.push(EmoMesh {
                    material_name,
                    texture_group_index,
                    vertices: used,
                    indices,
                    bones,
                });
            }
        }

        mesh_groups.push(EmoMeshGroup {
            vertex_flags,
            vertices,
            texture_groups,
            meshes,
        });
    }

    Ok(EmoModel {
        node_index,
        mesh_groups,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_magic_and_short_input() {
        assert!(EmoFile::parse(b"BAD!").is_err());
        assert!(EmoFile::parse(b"#EMO\x00\x00").is_err());
    }

    #[test]
    fn meshes_list_only_the_vertices_they_draw() {
        let (used, indices) = used_vertices(&[7, 3, 5, 5, 3, 9, 3, 5, 10], 10);
        assert_eq!(used, [7, 3, 5, 9]);
        assert_eq!(indices, [0, 1, 2, 2, 1, 3], "the last one has no vertex 10");
    }
}

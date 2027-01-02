//! Collision shapes from Havok tagfiles (`TAG0`, SDK 2015.01).
//!
//! An `#FMP` map embeds one small tagfile per physics shape. Only the pieces
//! needed to rebuild a shape's surface are read: the type names, the item
//! index and the shape object itself. A tagfile is a tree of big-endian
//! chunks; the objects inside `DATA` are little-endian, and every pointer or
//! array field in them holds an index into the `ITEM` table.

use glam::Vec3;

use crate::bin_util::*;
use crate::{FormatError, Result};

/// A shape's surface in its own space. Faces of convex shapes wind outward.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShapeMesh {
    pub vertices: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    /// How far the shape reaches beyond its surface (`hknpShape::m_convexRadius`).
    pub margin: f32,
}

#[derive(Debug, Clone, Copy)]
struct Item {
    type_id: usize,
    /// Absolute offset of the first element.
    offset: usize,
    count: usize,
}

struct Tagfile<'a> {
    d: &'a [u8],
    /// Type names, indexed by type id.
    types: Vec<String>,
    items: Vec<Item>,
}

/// Byte ranges of the chunks we use.
#[derive(Default)]
struct Chunks {
    data: Option<(usize, usize)>,
    type_strings: Option<(usize, usize)>,
    type_names: Option<(usize, usize)>,
    items: Option<(usize, usize)>,
}

const MISSING: FormatError = FormatError::Unsupported("Havok tagfile without the expected chunks");
const BAD_INDEX: FormatError = FormatError::Unsupported("Havok tagfile index out of range");

impl Chunks {
    fn walk(&mut self, d: &[u8], mut o: usize, end: usize) {
        while o + 8 <= end {
            let head = u32::from_be_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]]);
            let size = (head & 0x3FFF_FFFF) as usize;
            if size < 8 || o + size > end {
                return;
            }
            let body = (o + 8, o + size);
            match &d[o + 4..o + 8] {
                b"DATA" => self.data = Some(body),
                b"TSTR" => self.type_strings = Some(body),
                b"TNAM" => self.type_names = Some(body),
                b"ITEM" => self.items = Some(body),
                // The top two bits are clear when the chunk holds chunks.
                _ if head >> 30 == 0 => self.walk(d, body.0, body.1),
                _ => {}
            }
            o += size;
        }
    }
}

/// Havok's variable-length integer: the leading bits give the byte count.
fn packed_int(d: &[u8], o: &mut usize) -> Result<usize> {
    let first = u8_at(d, *o)?;
    let (len, mask) = match first {
        0x00..=0x7F => (1, 0x7F),
        0x80..=0xBF => (2, 0x3FFF),
        0xC0..=0xDF => (3, 0x1F_FFFF),
        0xE0..=0xE7 => (4, 0x7FF_FFFF),
        _ => return Err(FormatError::Unsupported("Havok packed integer")),
    };
    let value = slice_at(d, *o, len)?
        .iter()
        .fold(0usize, |v, &b| v << 8 | b as usize);
    *o += len;
    Ok(value & mask)
}

impl<'a> Tagfile<'a> {
    fn parse(d: &'a [u8]) -> Result<Self> {
        let mut chunks = Chunks::default();
        chunks.walk(d, 0, d.len());
        let (data, data_end) = chunks.data.ok_or(MISSING)?;
        let (names, names_end) = chunks.type_strings.ok_or(MISSING)?;
        let (mut o, _) = chunks.type_names.ok_or(MISSING)?;
        let (items, items_end) = chunks.items.ok_or(MISSING)?;

        let names: Vec<_> = d[names..names_end].split(|&b| b == 0).collect();
        let mut types = vec![String::new()];
        for _ in 1..packed_int(d, &mut o)? {
            let name = names.get(packed_int(d, &mut o)?).ok_or(BAD_INDEX)?;
            types.push(String::from_utf8_lossy(name).into_owned());
            for _ in 0..2 * packed_int(d, &mut o)? {
                packed_int(d, &mut o)?;
            }
        }

        let items = (items..items_end)
            .step_by(12)
            .take_while(|o| o + 12 <= items_end)
            .map(|o| {
                let offset = data + u32_at(d, o + 4)? as usize;
                if offset > data_end {
                    return Err(BAD_INDEX);
                }
                Ok(Item {
                    type_id: (u32_at(d, o)? & 0xFF_FFFF) as usize,
                    offset,
                    count: u32_at(d, o + 8)? as usize,
                })
            })
            .collect::<Result<_>>()?;
        Ok(Self { d, types, items })
    }

    fn type_name(&self, item: Item) -> &str {
        self.types.get(item.type_id).map_or("", String::as_str)
    }

    /// Follows the array or pointer field at `offset`.
    fn follow(&self, offset: usize) -> Result<Item> {
        let index = u32_at(self.d, offset)? as usize;
        self.items.get(index).copied().ok_or(BAD_INDEX)
    }

    /// An array of 16-byte vectors.
    fn vectors(&self, item: Item) -> Result<Vec<Vec3>> {
        check(self.d, item.offset, item.count.saturating_mul(16))?;
        (0..item.count)
            .map(|i| Ok(Vec3::from(f32s_at::<3>(self.d, item.offset + i * 16)?)))
            .collect()
    }
}

/// Field offset in `hknpShape`.
const CONVEX_RADIUS: usize = 8;
/// Field offsets in `hknpConvexShape` and `hknpConvexPolytopeShape`.
const CONVEX_VERTICES: usize = 24;
const CONVEX_FACES: usize = 32;
const CONVEX_INDICES: usize = 36;

/// Reads the shape a tagfile holds as triangles.
pub fn read_shape(d: &[u8]) -> Result<ShapeMesh> {
    let tag = Tagfile::parse(d)?;
    // Item 0 is unused; item 1 is the root object.
    let root = *tag.items.get(1).ok_or(BAD_INDEX)?;
    let mut mesh = match tag.type_name(root) {
        "hknpConvexPolytopeShape" | "hknpTriangleShape" => read_polytope(&tag, root.offset)?,
        // Bare point sets, only ever used for a flat quad.
        "hknpConvexShape" => {
            let vertices = tag.vectors(tag.follow(root.offset + CONVEX_VERTICES)?)?;
            let triangles = fan(&(0..vertices.len() as u32).collect::<Vec<_>>()).collect();
            ShapeMesh {
                vertices,
                triangles,
                margin: 0.0,
            }
        }
        "hknpExternMeshShape" => read_extern_mesh(&tag)?,
        _ => return Err(FormatError::Unsupported("Havok shape type")),
    };
    [mesh.margin] = f32s_at(d, root.offset + CONVEX_RADIUS)?;
    let count = mesh.vertices.len() as u32;
    if mesh.triangles.iter().flatten().any(|&i| i >= count) {
        return Err(BAD_INDEX);
    }
    Ok(mesh)
}

fn fan(face: &[u32]) -> impl Iterator<Item = [u32; 3]> + '_ {
    (2..face.len()).map(|i| [face[0], face[i - 1], face[i]])
}

fn read_polytope(tag: &Tagfile, root: usize) -> Result<ShapeMesh> {
    let vertices = tag.vectors(tag.follow(root + CONVEX_VERTICES)?)?;
    let faces = tag.follow(root + CONVEX_FACES)?;
    let indices = tag.follow(root + CONVEX_INDICES)?;
    let mut triangles = Vec::new();
    for i in 0..faces.count {
        let face = faces.offset + i * 4;
        let first = u16_at(tag.d, face)? as usize;
        let len = u8_at(tag.d, face + 2)? as usize;
        let face: Vec<u32> = slice_at(tag.d, indices.offset + first, len)?
            .iter()
            .map(|&i| i as u32)
            .collect();
        triangles.extend(fan(&face));
    }
    Ok(ShapeMesh {
        vertices,
        triangles,
        margin: 0.0,
    })
}

/// The triangles of an extern mesh are in a separate `hkGeometry` object.
fn read_extern_mesh(tag: &Tagfile) -> Result<ShapeMesh> {
    let geometry = tag
        .items
        .iter()
        .find(|&&i| tag.type_name(i) == "hkGeometry")
        .ok_or(FormatError::Unsupported("Havok mesh without geometry"))?;
    let vertices = tag.vectors(tag.follow(geometry.offset)?)?;
    let tris = tag.follow(geometry.offset + 12)?;
    check(tag.d, tris.offset, tris.count.saturating_mul(16))?;
    let triangles = (0..tris.count)
        .map(|i| {
            let o = tris.offset + i * 16;
            Ok([
                u32_at(tag.d, o)?,
                u32_at(tag.d, o + 4)?,
                u32_at(tag.d, o + 8)?,
            ])
        })
        .collect::<Result<_>>()?;
    Ok(ShapeMesh {
        vertices,
        triangles,
        margin: 0.0,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn chunk(tag: &[u8; 4], leaf: bool, body: &[u8]) -> Vec<u8> {
        let size = (body.len() + 8) as u32 | if leaf { 0x4000_0000 } else { 0 };
        [&size.to_be_bytes()[..], tag, body].concat()
    }

    /// A tagfile whose types are `types` and whose items (from index 1) are
    /// `(type id, bytes, count)`.
    fn tagfile(types: &[&str], objects: &[(u32, Vec<u8>, u32)]) -> Vec<u8> {
        let mut names = vec![types.len() as u8 + 1];
        for i in 0..types.len() {
            names.extend([i as u8, 0]);
        }
        let mut data = Vec::new();
        let mut items = vec![0u8; 12];
        for (ty, bytes, count) in objects {
            for v in [*ty | 0x1000_0000, data.len() as u32, *count] {
                items.extend(v.to_le_bytes());
            }
            data.extend(bytes);
        }
        let types = [
            chunk(b"TSTR", true, types.join("\0").as_bytes()),
            chunk(b"TNAM", true, &names),
        ]
        .concat();
        let body = [
            chunk(b"DATA", true, &data),
            chunk(b"TYPE", false, &types),
            chunk(b"INDX", false, &chunk(b"ITEM", true, &items)),
        ]
        .concat();
        chunk(b"TAG0", false, &body)
    }

    fn vectors(v: &[[f32; 3]]) -> Vec<u8> {
        v.iter()
            .flat_map(|v| [v[0], v[1], v[2], 0.0])
            .flat_map(f32::to_le_bytes)
            .collect()
    }

    /// A polytope with a single quad face in the XZ plane, side `2 * half`.
    pub(crate) fn quad_tagfile(half: f32) -> Vec<u8> {
        let mut root = vec![0u8; 40];
        root[8..12].copy_from_slice(&0.01f32.to_le_bytes());
        root[24] = 2;
        root[32] = 3;
        root[36] = 4;
        let corners = [[-1.0, -1.0], [-1.0, 1.0], [1.0, 1.0], [1.0, -1.0]];
        tagfile(
            &["hknpConvexPolytopeShape", "hkVector4", "Face", "hkUint8"],
            &[
                (1, root, 1),
                (
                    2,
                    vectors(&corners.map(|[x, z]| [x * half, 0.0, z * half])),
                    4,
                ),
                (3, vec![0, 0, 4, 0], 1),
                (4, vec![0, 1, 2, 3], 4),
            ],
        )
    }

    #[test]
    fn polytope_faces_become_fans() {
        let mesh = read_shape(&quad_tagfile(2.0)).unwrap();
        assert_eq!(mesh.vertices[2], Vec3::new(2.0, 0.0, 2.0));
        assert_eq!(mesh.triangles, [[0, 1, 2], [0, 2, 3]]);
        assert_eq!(mesh.margin, 0.01);
    }

    #[test]
    fn extern_mesh_reads_its_geometry() {
        let mut geometry = vec![0u8; 24];
        geometry[0] = 3;
        geometry[12] = 4;
        let tri = |i: [u32; 4]| i.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
        let file = |last| {
            tagfile(
                &["hknpExternMeshShape", "hkGeometry", "hkVector4", "Tri"],
                &[
                    (1, vec![0; 16], 1),
                    (2, geometry.clone(), 1),
                    (3, vectors(&[[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]]), 3),
                    (4, tri([0, 1, last, 7]), 1),
                ],
            )
        };
        assert_eq!(read_shape(&file(2)).unwrap().triangles, [[0, 1, 2]]);
        assert!(read_shape(&file(3)).is_err(), "vertex index out of range");
    }

    #[test]
    fn rejects_truncated_files() {
        let d = quad_tagfile(1.0);
        for len in 0..d.len() {
            assert!(read_shape(&d[..len]).is_err());
        }
    }
}

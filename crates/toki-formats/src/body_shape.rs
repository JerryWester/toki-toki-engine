//! `chara_body_shape.cbs`: how large a character's body is, and the hitboxes
//! of the moves that it shares with others.
//!
//! Hitboxes of shared moves are made for a body of the usual size. The table
//! fits them to small and large ones, by the height of created characters too.

use crate::Result;
use crate::bin_util::*;

pub const BODY_SHAPE_PATH: &str = "data/system/chara_body_shape.cbs";

const ROW_SIZE: usize = 0x30;

/// Factors of a body. What 0 stands for differs: hitboxes of that size are
/// points, and a part of the body keeps its size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyShape {
    /// Hitboxes in the character's own clips.
    pub own_hits: f32,
    /// In the actions of skills.
    pub skill_hits: f32,
    /// In clips that all characters share, which goes before the other two.
    pub shared_hits: f32,
    /// The spheres of the head and the pelvis that can be hit.
    pub head: f32,
    pub pelvis: f32,
    /// The capsule of the body.
    pub height: f32,
    pub radius: f32,
}

impl BodyShape {
    pub const USUAL: Self = Self {
        own_hits: 1.0,
        skill_hits: 1.0,
        shared_hits: 1.0,
        head: 1.0,
        pelvis: 1.0,
        height: 1.0,
        radius: 1.0,
    };

    /// `FindCharaBody` (0x14085c850). `body` is that of a created character,
    /// else 0. A body that is not in the table is of the usual size.
    pub fn find(cbs: &[u8], chara: i32, body: u32) -> Result<Self> {
        expect_magic(cbs, b"#CBS")?;
        let count = u32_at(cbs, 0x08)? as usize;
        let start = u32_at(cbs, 0x0C)? as usize;
        check(cbs, start, count.saturating_mul(ROW_SIZE))?;
        for row in (0..count).map(|i| start + i * ROW_SIZE) {
            if i32::from(u16_at(cbs, row)?) != chara || u32::from(u16_at(cbs, row + 2)?) != body {
                continue;
            }
            let hits: [f32; 3] = f32s_at(cbs, row + 0x04)?;
            let part = |o| Ok::<_, crate::FormatError>(positive(f32_at(cbs, row + o)?));
            return Ok(Self {
                own_hits: hits[0],
                skill_hits: hits[1],
                shared_hits: hits[2],
                head: part(0x10)?,
                pelvis: part(0x14)?,
                height: part(0x18)?,
                radius: part(0x1C)?,
            });
        }
        Ok(Self::USUAL)
    }
}

fn positive(factor: f32) -> f32 {
    if factor > 0.0 { factor } else { 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_is_found_by_character_and_body() {
        let mut d = b"#CBS\xFE\xFF\x10\0".to_vec();
        d.extend([2u32, 0x10].map(u32::to_le_bytes).concat());
        for (chara, body, first) in [(100u16, 0u16, 0.5f32), (100, 3, 2.0)] {
            d.extend(chara.to_le_bytes());
            d.extend(body.to_le_bytes());
            // The pelvis has no factor.
            let row = [first, 1.5, 2.5, 3.0, 0.0, 0.75, 0.25, 1.2, 1.2, 0.25, 0.4];
            d.extend(row.map(f32::to_le_bytes).concat());
        }
        let shape = BodyShape {
            own_hits: 2.0,
            skill_hits: 1.5,
            shared_hits: 2.5,
            head: 3.0,
            pelvis: 1.0,
            height: 0.75,
            radius: 0.25,
        };
        assert_eq!(BodyShape::find(&d, 100, 3).unwrap(), shape);
        assert_eq!(BodyShape::find(&d, 100, 0).unwrap().own_hits, 0.5);
        for (chara, body) in [(100, 12), (3, 0), (-1, 0)] {
            assert_eq!(BodyShape::find(&d, chara, body).unwrap(), BodyShape::USUAL);
        }
        assert!(BodyShape::find(&d[..d.len() - 1], 100, 3).is_err());
    }
}

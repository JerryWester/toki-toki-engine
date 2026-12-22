//! Battle camera framing: `camera.cam`, and the two tables that say which of
//! its records a character uses.
//!
//! A `#CAM` record (`CameraSkillData` in the decomp) frames a fight for one
//! character. `parameter_spec_char.psc` gives each costume its record ids and
//! `char_model_spec.cms` each character its size class.

use crate::bin_util::*;
use crate::{FormatError, Result};

pub const CAMERA_PATH: &str = "data/system/camera.cam";
pub const CHARA_SPEC_PATH: &str = "data/system/parameter_spec_char.psc";
pub const CHARA_MODEL_PATH: &str = "data/system/char_model_spec.cms";

/// Record with the values of the camera without a target.
pub const COMMON_RECORD: i32 = 999;
/// Size classes of characters: 0 smallest, 5 and 6 giants.
pub const SIZE_COUNT: usize = 7;

const VERSION: u32 = 1;
const RECORD_SIZE: usize = 0x194;
const NEAR: usize = 0x04;
const FAR: usize = 0x84;
const PSC_ENTRY_SIZE: usize = 0x0C;
const PSC_SPEC_SIZE: usize = 0xC8;
const CMS_ENTRY_SIZE: usize = 0x54;

/// `CameraViewKind`: framing for one size class of target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewKind {
    /// Scales the camera's distance to the fighter. In the common record:
    /// added to the distance when there is no target.
    pub distance_rate: f32,
    /// Degrees off the line to the target. In the common record: how far the
    /// player can look up and down without a target.
    pub angle: f32,
    /// Camera height. In the common record: height of the point it turns
    /// around, above the point it follows on the fighter.
    pub height: f32,
}

/// `CameraViewSet`: framing for one distance between fighter and target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewSet {
    /// Distance to the target this set is for.
    pub distance: f32,
    /// Where on the line from fighter to target the camera looks.
    pub interest_rate: f32,
    /// Turn speed, in 1/300 of the way per frame. In the common record: how
    /// fast the stick turns.
    pub turn_rate: f32,
    /// Share of the height difference taken off the camera's height: from
    /// the near set below the target, from the far set above it.
    pub height_rate: f32,
    /// Vertical field of view in degrees.
    pub fov_y: f32,
    /// As `distance`, for the difference in height.
    pub height: f32,
    /// Extra distance when the view is steeper than the pitch limit.
    pub distance_below: f32,
    /// Steepest view upwards, in degrees.
    pub pitch_up: f32,
    pub distance_above: f32,
    /// Steepest view downwards, in degrees.
    pub pitch_down: f32,
    /// By size class of the target.
    pub kinds: [ViewKind; SIZE_COUNT],
}

/// `CameraSkillData`: a near and a far [`ViewSet`], blended by distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewData {
    pub near: ViewSet,
    pub far: ViewSet,
}

/// The records of `camera.cam`.
#[derive(Debug, Clone, Default)]
pub struct CameraTable {
    records: Vec<(i32, ViewData)>,
}

impl CameraTable {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#CAM")?;
        let start = u16_at(d, 0x06)? as usize;
        let count = u32_at(d, 0x08)? as usize;
        if u32_at(d, 0x0C)? != VERSION {
            return Err(FormatError::Unsupported("#CAM version"));
        }
        check(d, start, count.saturating_mul(RECORD_SIZE))?;
        let records = (0..count)
            .map(|i| {
                let o = start + i * RECORD_SIZE;
                let data = ViewData {
                    near: read_view_set(d, o + NEAR)?,
                    far: read_view_set(d, o + FAR)?,
                };
                Ok((i32_at(d, o)?, data))
            })
            .collect::<Result<_>>()?;
        Ok(Self { records })
    }

    pub fn get(&self, id: i32) -> Option<&ViewData> {
        self.records.iter().find(|r| r.0 == id).map(|r| &r.1)
    }

    /// The record the game uses for an id: record 0 if there is no such one.
    pub fn get_or_default(&self, id: i32) -> Option<&ViewData> {
        self.get(id).or_else(|| self.get(0))
    }
}

fn read_view_set(d: &[u8], o: usize) -> Result<ViewSet> {
    let v = f32s_at::<11>(d, o)?;
    let mut kinds = [ViewKind {
        distance_rate: 0.0,
        angle: 0.0,
        height: 0.0,
    }; SIZE_COUNT];
    for (i, kind) in kinds.iter_mut().enumerate() {
        let [distance_rate, angle, height] = f32s_at::<3>(d, o + 0x2C + i * 0x0C)?;
        *kind = ViewKind {
            distance_rate,
            angle,
            height,
        };
    }
    Ok(ViewSet {
        distance: v[0],
        interest_rate: v[1],
        turn_rate: v[2],
        // v[3] smooths the camera in a mode the engine does not have.
        height_rate: v[4],
        fov_y: v[5],
        height: v[6],
        distance_below: v[7],
        pitch_up: v[8],
        distance_above: v[9],
        pitch_down: v[10],
        kinds,
    })
}

/// Which camera records a character uses (`Mob +0xc8`, `+0xcc` and `+0xd4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CameraIds {
    /// Against targets of ordinary size.
    pub usual: i32,
    /// Against targets of size class 5.
    pub giant: i32,
    /// Against targets of size class 6.
    pub huge: i32,
}

/// Reads a costume's record ids from `parameter_spec_char.psc`. A costume
/// without an entry of its own gets the character's first one.
pub fn camera_ids(psc: &[u8], chara: i32, costume: i32) -> Result<Option<CameraIds>> {
    expect_magic(psc, b"#PSC")?;
    let start = u16_at(psc, 0x06)? as usize;
    let count = u32_at(psc, 0x08)? as usize;
    let groups = u32_at(psc, 0x10)? as usize;
    let table_len = count.saturating_mul(groups).saturating_mul(PSC_ENTRY_SIZE);
    check(psc, start, table_len)?;
    // The specs of all entries follow the entry table in order.
    let mut spec = start + table_len;
    for i in 0..count {
        let entry = start + i * PSC_ENTRY_SIZE;
        let specs = u32_at(psc, entry + 4)? as usize;
        if i32_at(psc, entry)? != chara {
            spec = spec.saturating_add(specs.saturating_mul(PSC_SPEC_SIZE));
            continue;
        }
        check(psc, spec, specs.saturating_mul(PSC_SPEC_SIZE))?;
        let own = |o: &usize| i32_at(psc, *o).is_ok_and(|c| c == costume);
        let mut all = (0..specs).map(|j| spec + j * PSC_SPEC_SIZE);
        let Some(o) = all.clone().find(own).or_else(|| all.next()) else {
            return Ok(None);
        };
        return Ok(Some(CameraIds {
            usual: i32_at(psc, o + 0x08)?,
            giant: i32_at(psc, o + 0x0C)?,
            huge: i32_at(psc, o + 0x14)?,
        }));
    }
    Ok(None)
}

/// A character's entry in `char_model_spec.cms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharaModelSpec {
    pub id: i32,
    /// Size class, an index into [`ViewSet::kinds`].
    pub size: usize,
}

/// Finds a character by its three-letter code.
pub fn chara_model_spec(cms: &[u8], code: &str) -> Result<Option<CharaModelSpec>> {
    expect_magic(cms, b"#CMS")?;
    let count = u32_at(cms, 0x08)? as usize;
    let start = u32_at(cms, 0x0C)? as usize;
    for i in 0..count {
        let o = start + i * CMS_ENTRY_SIZE;
        check(cms, o, CMS_ENTRY_SIZE)?;
        if cms[o + 4..o + 7] == *code.as_bytes() {
            return Ok(Some(CharaModelSpec {
                id: i32_at(cms, o)?,
                size: (u32_at(cms, o + 0x10)? as usize).min(SIZE_COUNT - 1),
            }));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: &mut [u8], o: usize, v: i32) {
        d[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }

    fn header(magic: &[u8; 4], start: u16, count: i32, len: usize) -> Vec<u8> {
        let mut d = vec![0; len];
        d[..4].copy_from_slice(magic);
        d[6..8].copy_from_slice(&start.to_le_bytes());
        put(&mut d, 8, count);
        d
    }

    #[test]
    fn reads_camera_records() {
        let mut d = header(b"#CAM", 16, 2, 16 + 2 * RECORD_SIZE);
        put(&mut d, 0x0C, 1);
        // Every float of the second record holds its own index.
        let o = 16 + RECORD_SIZE;
        put(&mut d, o, 7);
        for i in 0..64 {
            d[o + 4 + i * 4..o + 8 + i * 4].copy_from_slice(&(i as f32).to_le_bytes());
        }
        let table = CameraTable::parse(&d).unwrap();
        let r = table.get(7).unwrap();
        assert_eq!((r.near.distance, r.near.height_rate), (0.0, 4.0));
        assert_eq!((r.near.fov_y, r.near.pitch_down), (5.0, 10.0));
        assert_eq!(r.near.kinds[6].height, 31.0);
        assert_eq!((r.far.distance, r.far.kinds[0].angle), (32.0, 44.0));
        assert!(table.get(5).is_none());
        assert_eq!(table.get_or_default(5), table.get(0));

        assert!(CameraTable::parse(&d[..d.len() - 1]).is_err());
        put(&mut d, 0x0C, 2);
        assert!(CameraTable::parse(&d).is_err());
    }

    #[test]
    fn finds_the_camera_ids_of_a_costume() {
        // Two characters in two groups; the first has one spec, the other two.
        let specs = 0x14 + 4 * PSC_ENTRY_SIZE;
        let mut d = header(b"#PSC", 0x14, 2, specs + 6 * PSC_SPEC_SIZE);
        put(&mut d, 0x10, 2);
        for (i, (chara, count)) in [(3, 1), (5, 2), (3, 1), (5, 2)].into_iter().enumerate() {
            put(&mut d, 0x14 + i * PSC_ENTRY_SIZE, chara);
            put(&mut d, 0x18 + i * PSC_ENTRY_SIZE, count);
        }
        for i in 0..6 {
            let o = specs + i * PSC_SPEC_SIZE;
            put(&mut d, o, if i == 2 { 4 } else { 0 });
            put(&mut d, o + 0x08, 10 + i as i32);
            put(&mut d, o + 0x0C, 20);
            put(&mut d, o + 0x14, 30);
        }
        let usual = |chara, costume| {
            camera_ids(&d, chara, costume)
                .unwrap()
                .map(|ids| (ids.usual, ids.giant, ids.huge))
        };
        assert_eq!(usual(3, 0), Some((10, 20, 30)));
        assert_eq!(usual(5, 4), Some((12, 20, 30)));
        assert_eq!(usual(5, 9), Some((11, 20, 30)));
        assert_eq!(usual(1, 0), None);
    }

    #[test]
    fn finds_a_character_by_code() {
        let mut d = header(b"#CMS", 0, 2, 16 + 2 * CMS_ENTRY_SIZE);
        put(&mut d, 0x0C, 16);
        let o = 16 + CMS_ENTRY_SIZE;
        put(&mut d, o, 9);
        d[o + 4..o + 7].copy_from_slice(b"ABC");
        put(&mut d, o + 0x10, 3);
        let spec = chara_model_spec(&d, "ABC").unwrap();
        assert_eq!(spec, Some(CharaModelSpec { id: 9, size: 3 }));
        assert_eq!(chara_model_spec(&d, "XYZ").unwrap(), None);
    }
}

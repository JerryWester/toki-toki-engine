//! Battle camera framing: `camera.cam`, and the two tables that say which of
//! its records a character uses.
//!
//! A `#CAM` record (`CameraSkillData` in the decomp) frames a fight for one
//! character. `parameter_spec_char.psc` gives each costume its record ids and
//! `char_model_spec.cms` each character its size class.

use crate::bin_util::*;
use crate::chara_stats::costume_spec;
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
const CLOSE: usize = 0x128;
const CLOSE_SIZE: usize = 0x24;
pub(crate) const CMS_ENTRY_SIZE: usize = 0x54;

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

/// `CameraSkillEntry`: a view fixed to a fighter's body, in character space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloseView {
    /// 0 the head, 1 or -1 the hips, 2 the ground below.
    pub bone: i32,
    /// Both from the bone.
    pub position: [f32; 3],
    pub interest: [f32; 3],
}

/// `CameraSkillData`: a near and a far [`ViewSet`], blended by distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewData {
    pub near: ViewSet,
    pub far: ViewSet,
    /// Shows the fighter after a fight: standing, on the back and on the
    /// front (`m_steps128`).
    pub close: [CloseView; 3],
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
                    close: [
                        read_close_view(d, o + CLOSE)?,
                        read_close_view(d, o + CLOSE + CLOSE_SIZE)?,
                        read_close_view(d, o + CLOSE + 2 * CLOSE_SIZE)?,
                    ],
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

fn read_close_view(d: &[u8], o: usize) -> Result<CloseView> {
    let [px, py, pz, _, ix, iy, iz] = f32s_at::<7>(d, o + 0x04)?;
    Ok(CloseView {
        bone: i32_at(d, o)?,
        position: [px, py, pz],
        interest: [ix, iy, iz],
    })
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
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CameraIds {
    /// Against targets of ordinary size.
    pub usual: i32,
    /// Against targets of size class 5.
    pub giant: i32,
    /// Against targets of size class 6.
    pub huge: i32,
}

/// Reads a costume's record ids from `parameter_spec_char.psc`.
pub fn camera_ids(psc: &[u8], chara: i32, costume: i32) -> Result<Option<CameraIds>> {
    let Some(o) = costume_spec(psc, chara, costume)? else {
        return Ok(None);
    };
    Ok(Some(CameraIds {
        usual: i32_at(psc, o + 0x08)?,
        giant: i32_at(psc, o + 0x0C)?,
        huge: i32_at(psc, o + 0x14)?,
    }))
}

/// [`CharaModelSpec::build`] of Great Apes and other giants.
pub const GIANT_BUILD: u8 = 8;

/// A character's entry in `char_model_spec.cms`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CharaModelSpec {
    pub id: i32,
    /// Size class, an index into [`ViewSet::kinds`].
    pub size: usize,
    /// How large it is to moves that suit some targets only: 4 for most,
    /// [`GIANT_BUILD`] for giants. Not the same as [`Self::size`].
    pub build: u8,
    /// How the picture beside its health bar is taken, if the game renders it.
    pub portrait: u8,
    /// The same for the picture in the cut-in of its ultimate attacks.
    pub cut_in: u8,
}

/// Finds a character by its three-letter code.
pub fn chara_model_spec(cms: &[u8], code: &str) -> Result<Option<CharaModelSpec>> {
    let Some(o) = cms_entry(cms, code)? else {
        return Ok(None);
    };
    Ok(Some(CharaModelSpec {
        id: i32_at(cms, o)?,
        size: (u32_at(cms, o + 0x10)? as usize).min(SIZE_COUNT - 1),
        build: u8_at(cms, o + 0x1B)?,
        portrait: u8_at(cms, o + 0x17)?,
        cut_in: u8_at(cms, o + 0x15)?,
    }))
}

fn cms_entry(cms: &[u8], code: &str) -> Result<Option<usize>> {
    expect_magic(cms, b"#CMS")?;
    let count = u32_at(cms, 0x08)? as usize;
    let start = u32_at(cms, 0x0C)? as usize;
    for i in 0..count {
        let o = start + i * CMS_ENTRY_SIZE;
        check(cms, o, CMS_ENTRY_SIZE)?;
        if cms[o + 4..o + 7] == *code.as_bytes() {
            return Ok(Some(o));
        }
    }
    Ok(None)
}

/// Where a character's files are. Many characters use some files of another
/// one: Cell (Semi-Perfect) has the body of Cell (Perfect).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharaFiles {
    pub bcs: String,
    pub esk: String,
    pub ean: String,
    /// The face (EAN type 10), and the forehead and brows of characters that
    /// have these apart from it (type 11), as created characters do.
    pub face_ean: String,
    pub forehead_ean: Option<String>,
    pub cam_ean: String,
    pub bac: String,
    pub bcm: String,
    pub bdm: String,
    /// The rules of its AI.
    pub bai: String,
}

impl CharaFiles {
    /// Reads them from [`CHARA_MODEL_PATH`]. A character that is not in it has
    /// all files in a folder of its own.
    pub fn find(cms: &[u8], code: &str) -> Self {
        let entry = cms_entry(cms, code).ok().flatten();
        // Relative to the character's folder, without the end of the name.
        let base = |field: usize| {
            let name = entry.and_then(|o| {
                let at = u32_at(cms, o + field).ok()? as usize;
                let len = cms.get(at..)?.iter().position(|&b| b == 0)?;
                std::str::from_utf8(&cms[at..at + len]).ok()
            });
            match name.filter(|n| !n.is_empty()) {
                Some(name) => match name.strip_prefix("../") {
                    Some(name) => format!("data/chara/{name}"),
                    None => format!("data/chara/{code}/{name}"),
                },
                None => format!("data/chara/{code}/{code}"),
            }
        };
        let has =
            |field: usize| entry.is_some_and(|o| u32_at(cms, o + field).is_ok_and(|at| at != 0));
        let body = base(0x20);
        Self {
            bcs: format!("{body}.bcs"),
            esk: format!("{body}_000.esk"),
            ean: base(0x24) + ".ean",
            face_ean: base(0x2C) + ".fce.ean",
            forehead_ean: has(0x30).then(|| base(0x30) + ".ean"),
            cam_ean: base(0x38) + ".cam.ean",
            bac: base(0x3C) + "_PLAYER.bac",
            bcm: base(0x40) + "_PLAYER.bcm",
            bai: base(0x44) + ".bai",
            // Not every entry names it. The one beside the actions is a guess
            // that fits where the files are.
            bdm: base(if has(0x50) { 0x50 } else { 0x3C }) + "_PLAYER.bdm",
        }
    }
}

/// The three-letter code of the character with this id.
pub fn chara_model_code(cms: &[u8], id: i32) -> Result<Option<String>> {
    expect_magic(cms, b"#CMS")?;
    let count = u32_at(cms, 0x08)? as usize;
    let start = u32_at(cms, 0x0C)? as usize;
    for i in 0..count {
        let o = start + i * CMS_ENTRY_SIZE;
        if i32_at(cms, o)? == id {
            return Ok(Some(fixed_str_at(cms, o + 4, 3)?));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chara_stats::{PSC_ENTRY_SIZE, PSC_SPEC_SIZE};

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
    fn finds_borrowed_files() {
        let names = b"\0../CL3/CL3\0CL4\0";
        let end = 16 + CMS_ENTRY_SIZE;
        let mut d = header(b"#CMS", 0, 1, end);
        put(&mut d, 0x0C, 16);
        d[20..23].copy_from_slice(b"CL4");
        for (field, name) in [
            (0x20, 1),
            (0x24, 12),
            (0x38, 1),
            (0x3C, 12),
            (0x40, 12),
            (0x44, 1),
        ] {
            put(&mut d, 16 + field, end as i32 + name);
        }
        d.extend(names);
        let files = CharaFiles::find(&d, "CL4");
        assert_eq!(files.bcs, "data/chara/CL3/CL3.bcs");
        assert_eq!(files.esk, "data/chara/CL3/CL3_000.esk");
        assert_eq!(files.ean, "data/chara/CL4/CL4.ean");
        assert_eq!(files.cam_ean, "data/chara/CL3/CL3.cam.ean");
        assert_eq!(files.bac, "data/chara/CL4/CL4_PLAYER.bac");
        assert_eq!(files.bcm, "data/chara/CL4/CL4_PLAYER.bcm");
        assert_eq!(files.bdm, "data/chara/CL4/CL4_PLAYER.bdm");
        assert_eq!(files.bai, "data/chara/CL3/CL3.bai");
        // The fields of an unknown character follow its code.
        let other = CharaFiles::find(&d, "ABC");
        assert_eq!(other.bcs, "data/chara/ABC/ABC.bcs");
        assert_eq!(other.bdm, "data/chara/ABC/ABC_PLAYER.bdm");
    }

    #[test]
    fn finds_the_camera_ids_of_a_costume() {
        // Two characters in two groups; the first has one spec, the other two.
        // The second group counts.
        let specs = 0x14 + 4 * PSC_ENTRY_SIZE;
        let mut d = header(b"#PSC", 0x14, 2, specs + 6 * PSC_SPEC_SIZE);
        put(&mut d, 0x10, 2);
        for (i, (chara, count)) in [(3, 1), (5, 2), (3, 1), (5, 2)].into_iter().enumerate() {
            put(&mut d, 0x14 + i * PSC_ENTRY_SIZE, chara);
            put(&mut d, 0x18 + i * PSC_ENTRY_SIZE, count);
        }
        for i in 0..6 {
            let o = specs + i * PSC_SPEC_SIZE;
            put(&mut d, o, if i == 5 { 4 } else { 0 });
            put(&mut d, o + 0x08, 10 + i as i32);
            put(&mut d, o + 0x0C, 20);
            put(&mut d, o + 0x14, 30);
        }
        let usual = |chara, costume| {
            camera_ids(&d, chara, costume)
                .unwrap()
                .map(|ids| (ids.usual, ids.giant, ids.huge))
        };
        assert_eq!(usual(3, 0), Some((13, 20, 30)));
        assert_eq!(usual(5, 4), Some((15, 20, 30)));
        assert_eq!(usual(5, 9), Some((14, 20, 30)));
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
        d[o + 0x15] = 7;
        d[o + 0x17] = 200;
        let spec = chara_model_spec(&d, "ABC").unwrap().unwrap();
        assert_eq!(
            (spec.id, spec.size, spec.portrait, spec.cut_in),
            (9, 3, 200, 7)
        );
        assert_eq!(chara_model_spec(&d, "XYZ").unwrap(), None);
        assert_eq!(chara_model_code(&d, 9).unwrap().as_deref(), Some("ABC"));
        assert_eq!(chara_model_code(&d, 8).unwrap(), None);
    }
}

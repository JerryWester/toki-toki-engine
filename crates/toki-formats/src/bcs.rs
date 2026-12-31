//! `#BCS` costume description (`data/chara/<CODE>/<CODE>.bcs`).
//!
//! A character's file lists its **part sets** (one per costume or
//! transformation). A part set has ten slots ([`PartType`]); each filled slot
//! names the model, texture bank and toon ramp to use, the colours to apply,
//! which other slots it hides, and the physics parts (hair, belt, skirt, cape)
//! that hang from it.
//!
//! Layout: header offsets are relative to the file, part offsets to their part
//! set, and everything a part points to is relative to that part.

use crate::Result;
use crate::bin_util::*;

/// The ten slots of a part set, in file order. The discriminant is also the
/// slot's bit in the hide masks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartType {
    FaceBase = 0,
    FaceForehead = 1,
    FaceEye = 2,
    FaceNose = 3,
    FaceEar = 4,
    Hair = 5,
    Bust = 6,
    Pants = 7,
    Rist = 8,
    Boots = 9,
}

impl PartType {
    pub const ALL: [Self; 10] = [
        Self::FaceBase,
        Self::FaceForehead,
        Self::FaceEye,
        Self::FaceNose,
        Self::FaceEar,
        Self::Hair,
        Self::Bust,
        Self::Pants,
        Self::Rist,
        Self::Boots,
    ];

    /// The part's name in archive paths: `<CODE>_<NNN>_<suffix>.emd`.
    pub fn file_suffix(self) -> &'static str {
        match self {
            Self::FaceBase => "Face_base",
            Self::FaceForehead => "Face_forehead",
            Self::FaceEye => "Face_eye",
            Self::FaceNose => "Face_nose",
            Self::FaceEar => "Face_ear",
            Self::Hair => "Hair",
            Self::Bust => "Bust",
            Self::Pants => "Pants",
            Self::Rist => "Rist",
            Self::Boots => "Boots",
        }
    }

    pub fn mask(self) -> u32 {
        1 << self as u32
    }
}

pub mod part_flags {
    /// The toon ramp (`.dyt.emb`) comes from the texture bank's model number
    /// instead of the mesh's.
    pub const DYT_FROM_TEXTURE: u32 = 0x2;
}

/// Flags only physics parts use. [`part_flags::DYT_FROM_TEXTURE`] works on
/// them too.
pub mod physics_flags {
    /// Shares the toon ramp of the part it hangs from.
    pub const DYT_FROM_PARENT: u32 = 0x1;
    /// Loaded only with an accessory part set, not with a costume.
    pub const ACCESSORY: u32 = 0x4;
}

/// Picks one colour out of a [`PartColors`] group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColorSelector {
    pub group: u16,
    pub color: u16,
}

/// A colour that is none of its [`PartColors`] group, which only this engine
/// has: red, green and blue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixedColor {
    pub group: u16,
    pub rgb: [u8; 3],
}

/// Explicit file stems, relative to `data/chara/<code>/`, without extension.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PartFiles {
    pub emd: Option<String>,
    pub emm: Option<String>,
    pub emb: Option<String>,
    pub ean: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BcsPart {
    /// Mesh and material number; -1 for none.
    pub model: i16,
    /// Texture bank (`.emb`) number; -1 for none.
    pub model2: i16,
    /// Entry of the `.dyt.emb` to use as toon ramp.
    pub texture: i16,
    pub shader: i16,
    pub flags: u32,
    /// Slots whose whole part this one hides ([`PartType::mask`]).
    pub hide_parts: u32,
    /// Slots whose body (skin) materials this one hides.
    pub hide_mats: u32,
    /// For the eyes: how far the pupils move with their bones, across and up;
    /// 0 is as much as usual.
    pub eye_scale: [f32; 2],
    /// Character folder and file prefix, which may be another character's.
    pub code: String,
    pub files: PartFiles,
    pub colors: Vec<ColorSelector>,
    pub physics: Vec<PhysicsPart>,
}

/// A mesh with its own `.esk`/`.scd` skeleton, attached to a body bone.
#[derive(Debug, Clone, PartialEq)]
pub struct PhysicsPart {
    pub model: i16,
    pub model2: i16,
    pub texture: i16,
    pub flags: u32,
    pub hide_parts: u32,
    pub hide_mats: u32,
    pub code: String,
    pub files: PartFiles,
    /// Body bone the part hangs from.
    pub bone: Option<String>,
    pub scd: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PartSet {
    /// Indexed by [`PartType`].
    pub parts: [Option<BcsPart>; 10],
    /// Colours for all parts, over those that each has of its own. The file
    /// has none: they are what the player chose for a created character.
    pub colors: Vec<ColorSelector>,
    /// Colours that take the place of the selected ones of their groups.
    pub mixed: Vec<MixedColor>,
}

impl PartSet {
    pub fn part(&self, ty: PartType) -> Option<&BcsPart> {
        self.parts[ty as usize].as_ref()
    }

    /// This set with the parts of `over` in the place of its own.
    pub fn with(&self, over: &PartSet) -> PartSet {
        let part = |i: usize| over.parts[i].as_ref().or(self.parts[i].as_ref()).cloned();
        PartSet {
            parts: std::array::from_fn(part),
            colors: self.colors.clone(),
            mixed: self.mixed.clone(),
        }
    }

    /// Slots present in the set, in file order.
    pub fn iter(&self) -> impl Iterator<Item = (PartType, &BcsPart)> {
        PartType::ALL
            .into_iter()
            .filter_map(|ty| Some((ty, self.part(ty)?)))
    }
}

/// A named group of colour choices (`SKIN_`, `HAIR_`, `EYE_`, ...).
#[derive(Debug, Clone, PartialEq)]
pub struct PartColors {
    pub name: String,
    /// Four RGBA colours per choice.
    pub colors: Vec<[[f32; 4]; 4]>,
}

impl PartColors {
    /// The four colours for one of the player's own, made as all of the game's
    /// are: the middle two are half as bright, and half way to grey. Eyes only
    /// have the last one.
    pub fn mixed(&self, rgb: [u8; 3]) -> [[f32; 4]; 4] {
        // The shaders leave the ramp as it is for a colour that is all black.
        let rgb = if rgb == [0; 3] { [1; 3] } else { rgb };
        let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
        let most = r.max(g).max(b);
        let [x, y, z] = [r, g, b].map(|c| (c + most) / 4.0);
        let (full, half) = ([r, g, b, 1.0], [x, y, z, 1.0]);
        match self.name.starts_with("eye_") {
            true => [[0.0; 4], [0.0; 4], [0.0; 4], full],
            false => [full, half, half, full],
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoneScale {
    pub bone: String,
    pub scale: [f32; 3],
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bcs {
    pub race: u8,
    pub gender: u8,
    /// Size that the battle camera follows the character by (`Chara::vf98`);
    /// 1 for Goku.
    pub view_height: f32,
    /// How high above the feet the point is that attacks lead to (`Mob::vf16`).
    pub center_height: f32,
    /// The size beside it, `Chara::vf97`: 1 for Goku, and compared in some grabs.
    pub reach: f32,
    /// Height and radius of the collision capsule, in metres; 0 when unset.
    pub body_height: f32,
    pub body_radius: f32,
    /// Indexed by part set id; unused ids are `None`.
    pub part_sets: Vec<Option<PartSet>>,
    pub part_colors: Vec<Option<PartColors>>,
    /// Bone scale lists, indexed by body id.
    pub bodies: Vec<Vec<BoneScale>>,
}

/// Header size of the Xenoverse 2 version (Xenoverse 1 uses 72).
const HEADER_SIZE: usize = 0x4C;
const PARTS_PER_SET: u32 = 10;
const PHYSICS_SIZE: usize = 0x48;
const COLOR_STRIDE: usize = 80;

impl Bcs {
    pub fn parse(d: &[u8]) -> Result<Self> {
        check(d, 0, HEADER_SIZE)?;
        // Half of the shipped files have their first 8 bytes zeroed: no magic
        // and no header size, but the same Xenoverse 2 layout.
        if d[..8] != [0; 8] {
            expect_magic(d, b"#BCS")?;
        }
        if !matches!(u16_at(d, 6)? as usize, 0 | HEADER_SIZE) {
            return Err(crate::FormatError::Unsupported("#BCS header version"));
        }
        let table = |count: usize, offset: usize| -> Result<Vec<usize>> {
            let (n, base) = (u16_at(d, count)? as usize, u32_at(d, offset)? as usize);
            (0..n)
                .map(|i| Ok(u32_at(d, base + i * 4)? as usize))
                .collect()
        };

        let part_sets = table(0x0C, 0x18)?
            .into_iter()
            .map(|o| (o != 0).then(|| read_part_set(d, o)).transpose())
            .collect::<Result<_>>()?;
        let part_colors = table(0x0E, 0x1C)?
            .into_iter()
            .map(|o| (o != 0).then(|| read_part_colors(d, o)).transpose())
            .collect::<Result<_>>()?;
        let bodies = table(0x10, 0x20)?
            .into_iter()
            .map(|o| {
                if o != 0 {
                    read_body(d, o)
                } else {
                    Ok(Vec::new())
                }
            })
            .collect::<Result<_>>()?;

        Ok(Self {
            race: u8_at(d, 0x2C)?,
            gender: u8_at(d, 0x2D)?,
            view_height: f32_at(d, 0x34)?,
            center_height: f32_at(d, 0x38)?,
            reach: f32_at(d, 0x30)?,
            body_height: f32_at(d, 0x3C)?,
            body_radius: f32_at(d, 0x40)?,
            part_sets,
            part_colors,
            bodies,
        })
    }

    pub fn part_set(&self, id: u32) -> Option<&PartSet> {
        self.part_sets.get(id as usize)?.as_ref()
    }

    /// The four RGBA colours a selector picks.
    pub fn color(&self, sel: ColorSelector) -> Option<&[[f32; 4]; 4]> {
        self.part_colors
            .get(sel.group as usize)?
            .as_ref()?
            .colors
            .get(sel.color as usize)
    }
}

/// Reads the string `offset_at` points to, relative to `base`.
fn rel_str(d: &[u8], base: usize, offset_at: usize) -> Result<Option<String>> {
    let off = u32_at(d, base + offset_at)? as usize;
    if off == 0 {
        return Ok(None);
    }
    Ok(Some(cstr_at(d, base + off)?).filter(|s| !s.is_empty()))
}

fn read_files(d: &[u8], base: usize, first: usize) -> Result<PartFiles> {
    Ok(PartFiles {
        emd: rel_str(d, base, first)?,
        emm: rel_str(d, base, first + 4)?,
        emb: rel_str(d, base, first + 8)?,
        ean: rel_str(d, base, first + 12)?,
    })
}

fn read_part_set(d: &[u8], base: usize) -> Result<PartSet> {
    if u32_at(d, base + 0x14)? != PARTS_PER_SET {
        return Err(crate::FormatError::Unsupported("#BCS part count"));
    }
    let table = base + u32_at(d, base + 0x18)? as usize;
    let mut out = PartSet::default();
    for (i, slot) in out.parts.iter_mut().enumerate() {
        let off = u32_at(d, table + i * 4)? as usize;
        if off != 0 {
            *slot = Some(read_part(d, base + off)?);
        }
    }
    Ok(out)
}

fn read_part(d: &[u8], o: usize) -> Result<BcsPart> {
    let color_base = o + u32_at(d, o + 0x14)? as usize;
    let colors = (0..u16_at(d, o + 0x12)? as usize)
        .map(|i| {
            Ok(ColorSelector {
                group: u16_at(d, color_base + i * 4)?,
                color: u16_at(d, color_base + i * 4 + 2)?,
            })
        })
        .collect::<Result<_>>()?;
    let physics_base = o + u32_at(d, o + 0x4C)? as usize;
    let physics = (0..u16_at(d, o + 0x4A)? as usize)
        .map(|i| read_physics(d, physics_base + i * PHYSICS_SIZE))
        .collect::<Result<_>>()?;
    Ok(BcsPart {
        model: i16_at(d, o)?,
        model2: i16_at(d, o + 2)?,
        texture: i16_at(d, o + 4)?,
        shader: i16_at(d, o + 0x10)?,
        flags: u32_at(d, o + 0x18)?,
        hide_parts: u32_at(d, o + 0x1C)?,
        hide_mats: u32_at(d, o + 0x20)?,
        eye_scale: f32s_at(d, o + 0x24)?,
        code: fixed_str_at(d, o + 0x34, 4)?,
        files: read_files(d, o, 0x38)?,
        colors,
        physics,
    })
}

fn read_physics(d: &[u8], o: usize) -> Result<PhysicsPart> {
    Ok(PhysicsPart {
        model: i16_at(d, o)?,
        model2: i16_at(d, o + 2)?,
        texture: i16_at(d, o + 4)?,
        flags: u32_at(d, o + 0x18)?,
        hide_parts: u32_at(d, o + 0x1C)?,
        hide_mats: u32_at(d, o + 0x20)?,
        code: fixed_str_at(d, o + 0x24, 4)?,
        files: read_files(d, o, 0x28)?,
        bone: rel_str(d, o, 0x38)?,
        scd: rel_str(d, o, 0x3C)?,
    })
}

fn read_part_colors(d: &[u8], o: usize) -> Result<PartColors> {
    let base = o + u32_at(d, o + 0x0C)? as usize;
    let colors = (0..u16_at(d, o + 0x0A)? as usize)
        .map(|i| {
            let c = base + i * COLOR_STRIDE;
            Ok([
                f32s_at(d, c)?,
                f32s_at(d, c + 16)?,
                f32s_at(d, c + 32)?,
                f32s_at(d, c + 48)?,
            ])
        })
        .collect::<Result<_>>()?;
    Ok(PartColors {
        name: rel_str(d, o, 0)?.unwrap_or_default(),
        colors,
    })
}

fn read_body(d: &[u8], o: usize) -> Result<Vec<BoneScale>> {
    let base = o + u32_at(d, o + 4)? as usize;
    (0..u16_at(d, o + 2)? as usize)
        .map(|i| {
            let s = base + i * 16;
            Ok(BoneScale {
                scale: f32s_at(d, s)?,
                bone: rel_str(d, s, 12)?.unwrap_or_default(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put16(d: &mut [u8], o: usize, v: u16) {
        d[o..o + 2].copy_from_slice(&v.to_le_bytes());
    }

    fn put32(d: &mut [u8], o: usize, v: u32) {
        d[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }

    /// Two part set ids (0 unused); set 1 has only Pants, with one colour
    /// selector and one physics part.
    fn sample() -> Vec<u8> {
        let mut d = vec![0u8; 0x300];
        d[..4].copy_from_slice(b"#BCS");
        put16(&mut d, 4, 0xFFFE);
        put16(&mut d, 6, 0x4C);
        put16(&mut d, 0x0C, 2);
        put32(&mut d, 0x18, 0x4C);
        d[0x2C] = 1;
        put32(&mut d, 0x34, 1.5f32.to_bits());
        put32(&mut d, 0x3C, 2.0f32.to_bits());
        put32(&mut d, 0x40, 0.65f32.to_bits());
        let set = 0x60;
        put32(&mut d, 0x4C + 4, set as u32);
        put32(&mut d, set + 0x14, 10);
        put32(&mut d, set + 0x18, 0x20);
        put32(&mut d, set + 0x20 + 7 * 4, 0x48);
        let part = set + 0x48;
        put16(&mut d, part, 3);
        put16(&mut d, part + 2, 0xFFFF);
        put16(&mut d, part + 4, 2);
        put16(&mut d, part + 0x12, 1);
        put32(&mut d, part + 0x14, 0x58);
        put32(&mut d, part + 0x18, part_flags::DYT_FROM_TEXTURE);
        put32(&mut d, part + 0x20, 0x40);
        d[part + 0x34..part + 0x37].copy_from_slice(b"ABC");
        put16(&mut d, part + 0x4A, 1);
        put32(&mut d, part + 0x4C, 0x5C);
        put16(&mut d, part + 0x58, 6);
        put16(&mut d, part + 0x5A, 9);
        let phys = part + 0x5C;
        put32(&mut d, phys + 0x18, physics_flags::DYT_FROM_PARENT);
        d[phys + 0x24..phys + 0x27].copy_from_slice(b"ABC");
        put32(&mut d, phys + 0x28, 0x48);
        d[phys + 0x48..phys + 0x4F].copy_from_slice(b"ABC_obi");
        put32(&mut d, phys + 0x38, 0x50);
        d[phys + 0x50..phys + 0x5A].copy_from_slice(b"b_C_Pelvis");
        d
    }

    #[test]
    fn mixed_colors_are_made_like_the_games() {
        let group = |name: &str| PartColors {
            name: name.into(),
            colors: Vec::new(),
        };
        let [first, second, third, last] = group("HAIR_").mixed([255, 51, 0]);
        assert_eq!((first, third), (last, second));
        assert_eq!(first, [1.0, 0.2, 0.0, 1.0]);
        assert_eq!(second, [0.5, 0.3, 0.25, 1.0]);
        let eyes = group("eye_").mixed([255, 51, 0]);
        assert_eq!((eyes[0], eyes[3]), ([0.0; 4], last));
        // All black would leave the ramp as it is.
        assert!(group("HAIR_").mixed([0; 3])[0][0] > 0.0);
    }

    #[test]
    fn parses_part_sets() {
        let bcs = Bcs::parse(&sample()).unwrap();
        assert_eq!((bcs.race, bcs.part_sets.len()), (1, 2));
        assert_eq!((bcs.body_height, bcs.body_radius), (2.0, 0.65));
        assert_eq!(bcs.view_height, 1.5);
        assert!(bcs.part_set(0).is_none() && bcs.part_set(2).is_none());
        let set = bcs.part_set(1).unwrap();
        assert_eq!(set.iter().count(), 1);
        let pants = set.part(PartType::Pants).unwrap();
        assert_eq!((pants.model, pants.model2, pants.texture), (3, -1, 2));
        assert_eq!((pants.code.as_str(), pants.hide_mats), ("ABC", 0x40));
        assert_eq!(pants.colors, [ColorSelector { group: 6, color: 9 }]);
        let belt = &pants.physics[0];
        assert_eq!(belt.files.emd.as_deref(), Some("ABC_obi"));
        assert_eq!(belt.files.emb, None);
        assert_eq!(belt.bone.as_deref(), Some("b_C_Pelvis"));
    }

    #[test]
    fn accepts_a_zeroed_signature_only() {
        let mut d = sample();
        d[..8].fill(0);
        assert!(Bcs::parse(&d).is_ok());
        d[0] = b'X';
        assert!(Bcs::parse(&d).is_err());
        let mut old = sample();
        put16(&mut old, 6, 72);
        assert!(Bcs::parse(&old).is_err());
    }
}

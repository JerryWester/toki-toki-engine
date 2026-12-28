//! `data/system/chara_sound.cso`: the sound and voice banks of the characters
//! (`FindCharaSound` in the decomp's `SystemTables.cpp`).

use crate::Result;
use crate::bin_util::*;

pub const CHARA_SOUND_PATH: &str = "data/system/chara_sound.cso";
const ROW_SIZE: usize = 0x20;

/// Names of the banks of one costume, without folder and ending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharaSound {
    pub chara: i32,
    pub costume: i32,
    pub sound: String,
    pub voice: String,
    /// For [`crate::lips::lip_path`].
    pub lips: String,
    /// In the names of the voices of skills, for those that do not go by the
    /// code of the character.
    pub skill_voice: String,
}

#[derive(Debug, Clone, Default)]
pub struct CharaSoundFile {
    pub rows: Vec<CharaSound>,
}

impl CharaSoundFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#CSO")?;
        let count = u32_at(d, 0x08)? as usize;
        let start = u32_at(d, 0x0C)? as usize;
        let mut rows = Vec::new();
        for i in 0..count {
            let o = start + i * ROW_SIZE;
            let text = |at: usize| match u32_at(d, o + at)? as usize {
                0 => Ok(String::new()),
                offset => cstr_at(d, offset),
            };
            rows.push(CharaSound {
                chara: i32_at(d, o)?,
                costume: i32_at(d, o + 0x04)?,
                sound: text(0x08)?,
                voice: text(0x0C)?,
                lips: text(0x10)?,
                skill_voice: text(0x14)?,
            });
        }
        Ok(Self { rows })
    }

    /// The row of the costume, or else the first of the character.
    pub fn find(&self, chara: i32, costume: i32) -> Option<&CharaSound> {
        let rows = || self.rows.iter().filter(|r| r.chara == chara);
        rows()
            .find(|r| r.costume == costume)
            .or_else(|| rows().next())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_the_first_costume() {
        let mut d = vec![0; 0x10 + 2 * ROW_SIZE];
        d[..4].copy_from_slice(b"#CSO");
        d[8] = 2;
        d[12] = 0x10;
        let text = d.len() as u8;
        d.extend(b"ABC_SE\0ABC_VOX\0");
        d[0x10] = 7;
        d[0x18] = text;
        d[0x1c] = text + 7;
        d[0x30] = 7;
        d[0x34] = 2;
        d[0x38] = text;
        let file = CharaSoundFile::parse(&d).unwrap();
        assert_eq!(file.find(7, 2).unwrap().voice, "");
        let other = file.find(7, 5).unwrap();
        assert_eq!(
            (other.sound.as_str(), other.voice.as_str()),
            ("ABC_SE", "ABC_VOX")
        );
        assert!(file.find(8, 0).is_none());
    }
}

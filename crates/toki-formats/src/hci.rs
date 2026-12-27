//! `#CHI` (`.hci`): which picture of a character the menus and the battle HUD
//! show for a costume and a transformation.
//!
//! The pictures are the entries of `data/ui/texture/<CODE>.emb`. From the
//! decomp: `Common/CharaImage.cpp`.

use crate::Result;
use crate::bin_util::*;

const ROW_SIZE: usize = 0x10;

#[derive(Debug, Clone, Copy)]
struct Row {
    chara: u16,
    /// Below 0: any.
    costume: i16,
    /// Below 0: any, also none.
    form: i16,
    image: u16,
}

/// All `.hci` files together. A later one goes before an earlier one.
#[derive(Debug, Clone, Default)]
pub struct CharaImages {
    files: Vec<Vec<Row>>,
}

impl CharaImages {
    /// The endings of the files, one for each update that has its own.
    const UPDATES: [&'static str; 28] = [
        "", "_day1", "_TU1", "_TU2", "_TU3", "_TU4", "_TU4_5", "_TU5", "_TU6", "_TU7", "_TU8",
        "_TU9", "_TU10", "_TU11", "_TU12", "_TU13", "_TU13_5", "_TU14", "_TU15", "_TU16",
        "_TU16_5", "_TU17", "_TU18", "_TU19", "_TU20", "_TU21", "_TU22", "_TU23",
    ];

    /// The files in `data1.cpk`, in the order in which to add them.
    pub fn paths() -> impl Iterator<Item = String> {
        Self::UPDATES
            .iter()
            .map(|update| format!("data/ui/CharaImage/chara_image{update}.hci"))
    }

    /// The pictures of a character.
    pub fn texture_path(code: &str) -> String {
        format!("data/ui/texture/{code}.emb")
    }

    pub fn add(&mut self, d: &[u8]) -> Result<()> {
        expect_magic(d, b"#CHI")?;
        let count = u32_at(d, 0x08)? as usize;
        let start = u32_at(d, 0x0C)? as usize;
        check(d, start, count.saturating_mul(ROW_SIZE))?;
        let row = |i: usize| {
            let at = start + i * ROW_SIZE;
            Ok(Row {
                chara: u16_at(d, at)?,
                costume: i16_at(d, at + 2)?,
                form: i16_at(d, at + 4)?,
                image: u16_at(d, at + 8)?,
            })
        };
        self.files.push((0..count).map(row).collect::<Result<_>>()?);
        Ok(())
    }

    /// The entry in the character's `.emb`. `form` is the transformation, -1
    /// for none. A character that no file lists has its first picture.
    pub fn image(&self, chara: u32, costume: u32, form: i32) -> usize {
        let is_match = |row: &&Row| {
            u32::from(row.chara) == chara
                && (row.costume < 0 || row.costume as u32 == costume)
                && (row.form < 0 || i32::from(row.form) == form)
        };
        // The game takes 0 for nothing found and goes on to the file before.
        let images = self.files.iter().rev();
        let mut images = images.filter_map(|rows| rows.iter().find(is_match));
        images
            .find(|row| row.image != 0)
            .map_or(0, |row| usize::from(row.image))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(rows: &[[i16; 4]]) -> Vec<u8> {
        let mut d = b"#CHI\xFE\xFF\0\0".to_vec();
        d.extend((rows.len() as u32).to_le_bytes());
        d.extend(0x10u32.to_le_bytes());
        for &[chara, costume, form, image] in rows {
            for v in [chara, costume, form, -1, image, 0, 0, 0] {
                d.extend(v.to_le_bytes());
            }
        }
        d
    }

    #[test]
    fn picks_by_costume_and_form() {
        let mut images = CharaImages::default();
        images
            .add(&file(&[
                [0, 1, 0, 5],
                [0, 1, -1, 4],
                [0, -1, 0, 1],
                [0, -1, -1, 0],
                [7, -1, -1, 2],
            ]))
            .unwrap();
        assert_eq!(images.image(0, 0, -1), 0);
        assert_eq!(images.image(0, 0, 0), 1);
        assert_eq!(images.image(0, 1, -1), 4);
        assert_eq!(images.image(0, 1, 0), 5);
        // A form without a picture of its own has the costume's.
        assert_eq!(images.image(0, 1, 9), 4);
        assert_eq!(images.image(99, 0, -1), 0);

        // A later file goes first, and an earlier one fills in for it.
        images.add(&file(&[[7, 3, -1, 8]])).unwrap();
        assert_eq!(images.image(7, 3, -1), 8);
        assert_eq!(images.image(7, 0, -1), 2);
    }

    #[test]
    fn rejects_a_cut_off_file() {
        let whole = file(&[[0, -1, -1, 1]]);
        let mut images = CharaImages::default();
        assert!(images.add(&whole[..whole.len() - 1]).is_err());
        assert!(images.add(b"#EMB").is_err());
    }
}

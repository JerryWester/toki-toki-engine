//! `CameraLimitValue.cml`: where the camera of the menus stands to show a
//! character (`Menu::Camera`, read by `DBXV2.exe` 0x140659190).

use crate::Result;
use crate::bin_util::*;

pub const MENU_CAMERA_PATH: &str = "data/system/CameraLimitValue.cml";

const START: usize = 4;
const ENTRY_SIZE: usize = 0x70;
/// The id of the entries for every other character of a size class.
const ANYONE: u16 = 0xFFFF;

/// A camera that looks at a point one metre above the character's feet.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuCamera {
    pub distance: f32,
    /// Radians around the character and up.
    pub yaw: f32,
    pub pitch: f32,
    /// Moves the picture to the right and down, in pixels of 1280 x 720.
    pub offset: [f32; 2],
}

impl MenuCamera {
    /// How the character select shows a character. `id` and `size` are those
    /// of `char_model_spec.cms`. `None` if the file has no entry for them.
    pub fn of_character_select(file: &[u8], id: i32, size: usize) -> Result<Option<Self>> {
        let count = u32_at(file, 0)? as usize;
        let mut anyone = None;
        for i in 0..count {
            let o = START + i * ENTRY_SIZE;
            check(file, o, ENTRY_SIZE)?;
            let entry = u16_at(file, o)?;
            if i32::from(entry) == id {
                return Self::read(file, o).map(Some);
            }
            if entry == ANYONE && u32_at(file, o + 4)? as usize == size {
                anyone.get_or_insert(o);
            }
        }
        anyone.map(|o| Self::read(file, o)).transpose()
    }

    fn read(file: &[u8], o: usize) -> Result<Self> {
        Ok(Self {
            distance: f32_at(file, o + 0x08)?,
            yaw: f32_at(file, o + 0x50)?,
            pitch: f32_at(file, o + 0x54)?,
            offset: [f32_at(file, o + 0x5C)?, f32_at(file, o + 0x58)?],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u16, size: u32, distance: f32) -> Vec<u8> {
        let mut entry = vec![0; ENTRY_SIZE];
        entry[..2].copy_from_slice(&id.to_le_bytes());
        entry[4..8].copy_from_slice(&size.to_le_bytes());
        for (at, value) in [
            (0x08, distance),
            (0x50, 0.1),
            (0x54, 0.2),
            (0x58, -75.0),
            (0x5C, 380.0),
        ] {
            entry[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        entry
    }

    #[test]
    fn a_character_without_an_entry_takes_that_of_its_size() {
        let entries = [
            entry(ANYONE, 2, 3.3),
            entry(ANYONE, 1, 3.0),
            entry(7, 2, 5.0),
        ];
        let mut file = 3u32.to_le_bytes().to_vec();
        file.extend(entries.concat());
        let camera = |id, size| MenuCamera::of_character_select(&file, id, size).unwrap();

        assert_eq!(camera(7, 1).unwrap().distance, 5.0);
        let small = camera(8, 1).unwrap();
        assert_eq!(small.distance, 3.0);
        assert_eq!((small.yaw, small.pitch), (0.1, 0.2));
        assert_eq!(small.offset, [380.0, -75.0]);
        assert_eq!(camera(8, 4), None);
    }
}

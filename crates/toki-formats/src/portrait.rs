//! `PortraitSituation.bev`: how the game takes the pictures of created
//! characters that lie beside their health bars (`Mob` 0x1400ddfe0 and
//! 0x1400e4140, `CSPortraitManager` 0x14022ec40 and 0x14022dc70 in
//! `DBXV2.exe`).
//!
//! It renders each of them once when a battle starts, and once for every form,
//! in a pose of its own. All other characters have painted pictures.

use crate::Result;
use crate::bin_util::*;

pub const PORTRAIT_PATH: &str = "data/portrait/PortraitSituation.bev";

const SITUATION_SIZE: usize = 0x1C;
/// Kinds of a situation's steps, and of what is posed.
const POSE: u16 = 0;
const CAMERA: u16 = 1;
const POSE_CLIP: i16 = 2;

/// The pose, and the camera at the head. Its places are in metres from that
/// bone, for a character that looks along -Z after the turn.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PortraitShot {
    /// EAN types with the clips that they play, the body's first.
    pub clips: Vec<(i16, i16)>,
    pub eye: [f32; 3],
    pub target: [f32; 3],
    /// Radians around Y.
    pub turn: f32,
    /// Degrees from the top to the bottom.
    pub fov: f32,
}

impl PortraitShot {
    /// `situation` is [`crate::camera::CharaModelSpec::portrait`].
    pub fn parse(file: &[u8], situation: u8) -> Result<Option<Self>> {
        expect_magic(file, b"#AEV")?;
        let count = u32_at(file, 8)? as usize;
        let start = u32_at(file, 0x0C)? as usize;
        for i in 0..count {
            let o = start + i * SITUATION_SIZE;
            if u32_at(file, o + 4)? != u32::from(situation) {
                continue;
            }
            let mut shot = Self::default();
            let steps = u32_at(file, o + 0x14)? as usize;
            for step in 0..u32_at(file, o + 0x10)? as usize {
                let at = u32_at(file, steps + step * 8 + 4)? as usize;
                match u16_at(file, steps + step * 8)? {
                    POSE if i16_at(file, at + 0x0C)? == POSE_CLIP => {
                        let clip = (i16_at(file, at + 8)?, i16_at(file, at + 0x0E)?);
                        shot.clips.push(clip);
                    }
                    CAMERA => {
                        shot.target = f32s_at(file, at + 0x10)?;
                        shot.eye = f32s_at(file, at + 0x28)?;
                        shot.turn = f32_at(file, at + 0x44)?;
                        shot.fov = f32_at(file, at + 0x4C)?;
                    }
                    _ => {}
                }
            }
            return Ok((shot.fov > 0.0).then_some(shot));
        }
        Ok(None)
    }
}

/// How far the game then moves the finished view of a created character, by its
/// code and the size of its body, 1 being the usual one: to the right, up and
/// away.
pub fn portrait_shift(code: &str, size: f32) -> [f32; 3] {
    // `PortraitTypeParams` of the HUD in `render_pass_x64.dll`.
    const MOVED: [f32; 3] = [0.0, 0.023, 0.106];
    let is_small = size < 1.0;
    let mut nearer = 0.45;
    let mut usual = 1.0;
    let by = match code {
        "HUF" | "SYF" if size > 1.0 => [0.0, -0.023, -0.111],
        "HUF" | "SYF" => [0.0, -0.027, -0.056],
        "NMC" if is_small => {
            nearer += 0.156;
            [0.0, -0.008, 0.0]
        }
        "FRI" if is_small => {
            nearer -= 0.28;
            [0.0, -0.015, 0.0]
        }
        "FRI" => {
            usual += (size - 1.0) * 0.7;
            [0.0; 3]
        }
        _ => [0.0; 3],
    };
    let mut moved = [0, 1, 2].map(|i| MOVED[i] + by[i]);
    moved[2] -= nearer * (usual - size);
    moved
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_pose_and_the_camera() {
        let mut file = b"#AEV".to_vec();
        file.resize(0x120, 0);
        let mut put = |at: usize, bytes: &[u8]| file[at..at + bytes.len()].copy_from_slice(bytes);
        for (at, value) in [
            (0x08, 1u32),
            (0x0C, 0x20),
            (0x24, 201),
            (0x30, 2),
            (0x34, 0x40),
            (0x44, 0x50),
            (0x48, 1),
            (0x4C, 0x90),
        ] {
            put(at, &value.to_le_bytes());
        }
        put(0x5C, &2i16.to_le_bytes());
        put(0x5E, &159i16.to_le_bytes());
        for (at, value) in [(0x10, 0.06f32), (0x28, 0.6), (0x44, -4.7), (0x4C, 35.0)] {
            put(0x90 + at, &value.to_le_bytes());
        }
        let shot = PortraitShot::parse(&file, 201).unwrap().unwrap();
        assert_eq!(shot.clips, [(0, 159)]);
        assert_eq!((shot.eye[0], shot.target[0]), (0.6, 0.06));
        assert_eq!((shot.turn, shot.fov), (-4.7, 35.0));
        assert_eq!(PortraitShot::parse(&file, 200).unwrap(), None);
    }

    #[test]
    fn small_characters_are_seen_from_nearer() {
        let away = |code, size| portrait_shift(code, size)[2];
        assert_eq!(away("HUM", 1.0), 0.106);
        assert!(away("HUM", 0.9) < away("HUM", 1.0));
        assert!(away("NMC", 0.9) < away("HUM", 0.9));
        assert!(away("FRI", 0.9) > away("HUM", 0.9));
    }
}

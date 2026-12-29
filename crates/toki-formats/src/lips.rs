//! `data/chara/XXX/XXX.amk`: how the mouth of a character moves with its voice
//! (`CharaLipFile` in the decomp's `Chara.h`).
//!
//! A line has the number of the cue that is heard with it.

use crate::Result;
use crate::bin_util::*;

/// Mouths of each expression, 0 is closed. The face clip that shows one is
/// `mouth + 6 * expression`.
pub const MOUTHS: i16 = 6;

/// The mouth from a frame on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LipKey {
    /// Counted from 1.
    pub frame: i16,
    pub mouth: i8,
    pub expression: i8,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LipLine {
    /// Frames until the mouth closes.
    pub frames: i32,
    pub keys: Vec<LipKey>,
}

#[derive(Debug, Clone, Default)]
pub struct LipFile {
    pub lines: Vec<LipLine>,
}

/// The file that [`crate::chara_sound::CharaSound::lips`] names.
pub fn lip_path(name: &str) -> Option<String> {
    (!name.is_empty()).then(|| format!("data/chara/{name}.amk"))
}

impl LipFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        const LINE: usize = 0x10;
        const KEY: usize = 0x04;
        let count = u32_at(d, 0x14)? as usize;
        let start = u32_at(d, 0x18)? as usize;
        let mut lines = Vec::new();
        for i in 0..count {
            let o = start + i * LINE;
            let mut line = LipLine {
                frames: i32_at(d, o)?,
                keys: Vec::new(),
            };
            let (keys, at) = (i32_at(d, o + 0x04)?, u32_at(d, o + 0x0c)? as usize);
            // Without a place there are no keys.
            for k in 0..if at == 0 { 0 } else { keys.max(0) as usize } {
                let key = u32_at(d, at + k * KEY)?.to_le_bytes();
                line.keys.push(LipKey {
                    frame: i16::from_le_bytes([key[0], key[1]]),
                    mouth: key[2] as i8,
                    expression: key[3] as i8,
                });
            }
            lines.push(line);
        }
        Ok(Self { lines })
    }
}

impl LipLine {
    /// The face clip at a frame, counted from 0 (`CharaSub798::GetMouth` and
    /// `FindKey`, 0x140290760).
    pub fn clip(&self, frame: f32) -> i16 {
        let key = match self.keys.last() {
            // The last key comes a frame sooner than the others.
            Some(last) if f32::from(last.frame) - 1.0 <= frame => Some(last),
            _ => (self.keys.iter().rev())
                .find(|k| f32::from(k.frame) <= frame)
                .or(self.keys.first()),
        };
        key.map_or(0, |k| i16::from(k.mouth) + MOUTHS * i16::from(k.expression))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lines_and_finds_the_mouth_of_a_frame() {
        let mut d = vec![0u8; 0x20];
        d[0x14] = 2;
        d[0x18] = 0x20;
        for v in [10u32, 3, 0, 0x40, 5, 0, 0, 0] {
            d.extend(v.to_le_bytes());
        }
        d.extend([1, 0, 0, 0, 4, 0, 2, 0, 8, 0, 1, 1]);
        let file = LipFile::parse(&d).unwrap();
        assert_eq!(file.lines.len(), 2);
        let line = &file.lines[0];
        assert_eq!(line.frames, 10);
        let at = [0.0, 3.0, 4.0, 6.0, 7.0, 20.0].map(|f| line.clip(f));
        assert_eq!(at, [0, 0, 2, 2, 7, 7]);
        assert_eq!(file.lines[1].clip(3.0), 0);
        assert!(LipFile::parse(&d[..0x30]).is_err());
    }
}

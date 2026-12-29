//! `#BPE` (`data/pe/cmn.bpe`): the screen effects that moves start, such as the darkening of an
//! awoken skill. An effect has tracks of several types. Only the fills are read (`Pe::Track`,
//! `TYPE_FILL`); their layout is that of `Game/Pe/EffectData.h` in `dbxv2_slop_decomp`.

use crate::Result;
use crate::bin_util::*;

const MAGIC: [u8; 4] = *b"#BPE";

const TRACK_SIZE: usize = 0x30;
const TRACK_FILL: u16 = 8;
const FILL_KEY_SIZE: usize = 0x1C;
const FLAG_LOOP: u32 = 1;

/// One color of a fill (`FillKey`). The "use the scene's values" switch at +4 is off everywhere
/// in the game's file and not read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FillKey {
    pub frame: u16,
    /// How the color meets the picture (`BgFillParam::blend_mode`).
    pub blend: u32,
    pub color: [f32; 4],
}

/// Covers the picture with one color.
#[derive(Debug, Clone, PartialEq)]
pub struct FillTrack {
    pub start: u16,
    pub end: u16,
    /// The last key is for the end of a loop.
    pub keys: Vec<FillKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScreenEffect {
    pub is_loop: bool,
    /// In frames.
    pub length: i16,
    pub fill: Option<FillTrack>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BpeFile {
    effects: Vec<Option<ScreenEffect>>,
}

impl BpeFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        let count = usize::from(u16_at(d, 0x12)?);
        let table = u32_at(d, 0x14)? as usize;
        let effects = (0..count)
            .map(|i| match u32_at(d, table + i * 4)? {
                0 => Ok(None),
                offset => parse_effect(d, offset as usize).map(Some),
            })
            .collect::<Result<_>>()?;
        Ok(Self { effects })
    }

    pub fn effect(&self, id: usize) -> Option<&ScreenEffect> {
        self.effects.get(id)?.as_ref()
    }
}

fn parse_effect(d: &[u8], at: usize) -> Result<ScreenEffect> {
    let tracks = at + u32_at(d, at + 0x0C)? as usize;
    let mut fill = None;
    for i in 0..usize::from(u16_at(d, at + 0x0A)?) {
        let track = tracks + i * TRACK_SIZE;
        // The game takes the first track of each type.
        if u16_at(d, track)? == TRACK_FILL && fill.is_none() {
            fill = Some(parse_fill(d, track)?);
        }
    }
    Ok(ScreenEffect {
        is_loop: u32_at(d, at)? & FLAG_LOOP != 0,
        length: i16_at(d, at + 4)?,
        fill,
    })
}

fn parse_fill(d: &[u8], at: usize) -> Result<FillTrack> {
    let keys = at + u32_at(d, at + 0x2C)? as usize;
    Ok(FillTrack {
        start: u16_at(d, at + 4)?,
        end: u16_at(d, at + 6)?,
        keys: (0..usize::from(u16_at(d, at + 0x2A)?))
            .map(|i| {
                let key = keys + i * FILL_KEY_SIZE;
                Ok(FillKey {
                    frame: u16_at(d, key)?,
                    blend: u32_at(d, key + 8)?,
                    color: f32s_at(d, key + 0x0C)?,
                })
            })
            .collect::<Result<_>>()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_fill_behind_other_tracks() {
        let mut d = vec![0u8; 0x18 + 8 + 0x10 + 2 * TRACK_SIZE + FILL_KEY_SIZE];
        let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, &MAGIC);
        put(0x12, &2u16.to_le_bytes());
        put(0x14, &0x18u32.to_le_bytes());
        // Effect 0 is empty.
        put(0x1C, &0x20u32.to_le_bytes());
        put(0x20, &1u32.to_le_bytes());
        put(0x24, &100i16.to_le_bytes());
        put(0x2A, &2u16.to_le_bytes());
        put(0x2C, &0x10u32.to_le_bytes());
        let fill = 0x30 + TRACK_SIZE;
        put(fill, &8u16.to_le_bytes());
        put(fill + 6, &100u16.to_le_bytes());
        put(fill + 0x2A, &1u16.to_le_bytes());
        put(fill + 0x2C, &(TRACK_SIZE as u32).to_le_bytes());
        let key = fill + TRACK_SIZE;
        put(key, &7u16.to_le_bytes());
        put(key + 8, &3u32.to_le_bytes());
        put(key + 0x18, &0.5f32.to_le_bytes());

        let file = BpeFile::parse(&d).unwrap();
        assert_eq!(file.effect(0), None);
        assert_eq!(file.effect(2), None);
        let effect = file.effect(1).unwrap();
        assert!(effect.is_loop);
        assert_eq!(effect.length, 100);
        let fill = effect.fill.as_ref().unwrap();
        assert_eq!((fill.start, fill.end), (0, 100));
        let key = FillKey {
            frame: 7,
            blend: 3,
            color: [0.0, 0.0, 0.0, 0.5],
        };
        assert_eq!(fill.keys, [key]);
    }
}

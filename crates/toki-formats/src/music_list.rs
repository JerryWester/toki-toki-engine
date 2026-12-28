//! `#OBL` (`OptionBGMList.obl`): the music that the options offer.
//!
//! The columns are those of `OptionMusicTable` and `OptionMusicRow` in the
//! decomp.

use crate::Result;
use crate::bin_util::*;

/// In `data.cpk`.
pub const MUSIC_LIST_PATH: &str = "data/system/OptionBGMList.obl";

const HEADER_SIZE: usize = 0x20;
const ROW_SIZE: usize = 0x14;
/// The lists follow each other: the lobby, battles, quests and tournaments.
const BATTLES: usize = 1;
/// Rows with a cue of `CAR_BGM`. The others are the music packs, which are
/// downloadable content, and random choices from them.
const BASE_GAME: u32 = 1;

/// A piece of music to choose for battles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Song {
    /// Its cue in [`crate::sound_files::MUSIC`].
    pub cue: u32,
    /// The number of its name, `OPT_BGM_nnn`.
    pub name: u32,
}

/// The music for battles that belongs to the game itself.
pub fn battle_songs(d: &[u8]) -> Result<Vec<Song>> {
    expect_magic(d, b"#OBL")?;
    let count = |list: usize| Ok(u32_at(d, 0x08 + list * 4)? as usize);
    let first: usize = (0..BATTLES).map(count).sum::<Result<_>>()?;
    let count = count(BATTLES)?;
    let start = HEADER_SIZE.saturating_add(first.saturating_mul(ROW_SIZE));
    check(d, start, count.saturating_mul(ROW_SIZE))?;
    let mut songs = Vec::new();
    for at in (0..count).map(|i| start + i * ROW_SIZE) {
        if u32_at(d, at)? == BASE_GAME {
            songs.push(Song {
                cue: u32_at(d, at + 0x04)?,
                name: u32_at(d, at + 0x08)?,
            });
        }
    }
    Ok(songs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_battle_music_of_the_game_itself_is_read() {
        let mut file = b"#OBL".to_vec();
        let none = u32::MAX;
        for word in [0, 1, 4, 1, 0, 0, 0] {
            file.extend(u32::to_le_bytes(word));
        }
        let rows = [
            [1, 68, 68, none, 0],
            [0, none, none, none, 0],
            [1, 30, 31, none, 0],
            [2, 0, 300, 19, 0],
            [5, none, 402, none, 1],
            [1, 7, 7, none, 0],
        ];
        for word in rows.into_iter().flatten() {
            file.extend(u32::to_le_bytes(word));
        }
        let song = Song { cue: 30, name: 31 };
        assert_eq!(battle_songs(&file).unwrap(), [song]);
        for len in 0..HEADER_SIZE + 5 * ROW_SIZE {
            assert!(battle_songs(&file[..len]).is_err(), "{len}");
        }
    }
}

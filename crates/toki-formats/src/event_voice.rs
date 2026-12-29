//! `data/system/special_event_voice.sev`: what fighters say to each other
//! before and after a fight (`Battle::SpecialEventVoice`, exe 0x140194170 to
//! 0x140196500).
//!
//! The lines of a fighter are sorted by opponent, then by occasion. Of several
//! for the same occasion the game picks one at random.

use crate::Result;
use crate::bin_util::*;

pub const EVENT_VOICE_PATH: &str = "data/system/special_event_voice.sev";

/// Any costume, or any opponent.
const ANY: i32 = -1;

/// When something is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Occasion {
    /// While the fighters show themselves before the fight.
    Entrance = 0,
    Won = 2,
    Lost = 3,
    /// Right after a KO.
    Ko = 5,
}

/// The bank that has a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineBank {
    /// The voice of the fighter who speaks, or of the other one.
    Own,
    Other,
    /// [`crate::sound_files::dialogue_banks`].
    Dialogue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    /// Said by the opponent, not by the fighter whose lines these are.
    pub by_opponent: bool,
    /// Ticks before it starts, counted from the end of the line before it.
    pub delay: u32,
    pub cue: u32,
    pub bank: LineBank,
    /// The line of the speaker's [`crate::lips::LipFile`] that moves the mouth.
    pub mouth: Option<u32>,
}

/// A line, and mostly the answer to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Talk {
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone)]
struct Opponent {
    chara: i32,
    costume: i32,
    occasions: Vec<(i32, Vec<Talk>)>,
}

#[derive(Debug, Clone)]
struct Speaker {
    chara: i32,
    costume: i32,
    /// Opponents that are not here can be with the lines for any costume.
    falls_back: bool,
    opponents: Vec<Opponent>,
}

#[derive(Debug, Clone, Default)]
pub struct EventVoiceFile {
    speakers: Vec<Speaker>,
}

/// A character and its costume.
pub type Who = (i32, i32);

impl EventVoiceFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        const HEADER: usize = 0x10;
        const SPEAKER: usize = 0x14;
        const OPPONENT: usize = 0x10;
        const OCCASION: usize = 0x0c;
        const TALK: usize = 0x24;

        expect_magic(d, b"#SEV")?;
        // Each table follows the one before it, all in the same order.
        let speakers = u32_at(d, 0x08)? as usize;
        let sum = |start: usize, size: usize, count: usize, at: usize| {
            (0..count).try_fold(0, |n, i| Ok(n + u32_at(d, start + i * size + at)? as usize))
        };
        let mut opponent_at = HEADER + speakers * SPEAKER;
        let opponents: usize = sum(HEADER, SPEAKER, speakers, 0x0c)?;
        let mut occasion_at = opponent_at + opponents * OPPONENT;
        let occasions: usize = sum(opponent_at, OPPONENT, opponents, 0x08)?;
        let mut talk_at = occasion_at + occasions * OCCASION;

        let mut file = Self::default();
        for at in (0..speakers).map(|i| HEADER + i * SPEAKER) {
            let mut speaker = Speaker {
                chara: i32_at(d, at)?,
                costume: i32_at(d, at + 0x04)?,
                falls_back: u32_at(d, at + 0x08)? != 0,
                opponents: Vec::new(),
            };
            for _ in 0..u32_at(d, at + 0x0c)? {
                let mut opponent = Opponent {
                    chara: i32_at(d, opponent_at)?,
                    costume: i32_at(d, opponent_at + 0x04)?,
                    occasions: Vec::new(),
                };
                for _ in 0..u32_at(d, opponent_at + 0x08)? {
                    let mut talks = Vec::new();
                    for _ in 0..u32_at(d, occasion_at + 0x04)? {
                        talks.push(talk(d, talk_at)?);
                        talk_at += TALK;
                    }
                    (opponent.occasions).push((i32_at(d, occasion_at)?, talks));
                    occasion_at += OCCASION;
                }
                speaker.opponents.push(opponent);
                opponent_at += OPPONENT;
            }
            file.speakers.push(speaker);
        }
        Ok(file)
    }

    fn speaker(&self, (chara, costume): Who) -> Option<&Speaker> {
        let fits = |s: &&Speaker| s.chara == chara && (s.costume == ANY || s.costume == costume);
        self.speakers.iter().find(fits)
    }

    /// What a fighter can say to this opponent and to no one else.
    pub fn to_opponent(&self, who: Who, opponent: Who, occasion: Occasion) -> &[Talk] {
        fn find(s: &Speaker, (chara, costume): Who) -> Option<&Opponent> {
            let fits =
                |o: &&Opponent| o.chara == chara && (o.costume == ANY || o.costume == costume);
            s.opponents.iter().find(fits)
        }
        let Some(speaker) = self.speaker(who) else {
            return &[];
        };
        let found = find(speaker, opponent).or_else(|| {
            let any = self
                .speaker((who.0, ANY))
                .filter(|_| speaker.falls_back && who.1 != ANY)?;
            find(any, opponent)
        });
        found.map_or(&[], |o| o.talks(occasion))
    }

    /// What a fighter can say to anyone.
    pub fn to_anyone(&self, who: Who, occasion: Occasion) -> &[Talk] {
        let find = |who: Who| {
            let anyone = |o: &&Opponent| o.chara == ANY;
            self.speaker(who)?.opponents.iter().find(anyone)
        };
        let found = find(who).or_else(|| find((who.0, ANY)));
        found.map_or(&[], |o| o.talks(occasion))
    }

    /// The cues of the dialogue banks that these fighters need, each once.
    pub fn dialogue_cues(&self, fighters: &[Who]) -> Vec<u32> {
        use Occasion::*;
        let mut cues = Vec::new();
        for who in fighters {
            for occasion in [Entrance, Won, Lost, Ko] {
                let to_opponents =
                    (fighters.iter()).flat_map(|other| self.to_opponent(*who, *other, occasion));
                let lines = to_opponents
                    .chain(self.to_anyone(*who, occasion))
                    .flat_map(|t| &t.lines);
                let lines = lines.filter(|l| l.bank == LineBank::Dialogue);
                cues.extend(lines.map(|l| l.cue));
            }
        }
        cues.sort_unstable();
        cues.dedup();
        cues
    }
}

impl Opponent {
    fn talks(&self, occasion: Occasion) -> &[Talk] {
        let found = self.occasions.iter().find(|(o, _)| *o == occasion as i32);
        found.map_or(&[], |(_, talks)| talks)
    }
}

/// Not read: at +0x1c and +0x20 the lines that move the mouth of whoever
/// speaks first.
fn talk(d: &[u8], at: usize) -> Result<Talk> {
    // Only the fighter's own line has a mouth, whoever speaks first, and only
    // if the talk allows it (0x140195670).
    let mouth = i32_at(d, at + 0x20)?;
    let mouth = u32::try_from(mouth).ok();
    let mouth = mouth.filter(|_| i32_at(d, at + 0x1c).is_ok_and(|on| on != 0));
    // The first belongs to the fighter, the second to the opponent.
    let line = |at: usize, by_opponent: bool| {
        let cue = i32_at(d, at + 0x04)?;
        let bank = match i32_at(d, at + 0x08)? {
            0 => LineBank::Own,
            1 => LineBank::Other,
            _ => LineBank::Dialogue,
        };
        Ok(u32::try_from(cue).ok().map(|cue| Line {
            by_opponent,
            delay: i32_at(d, at).unwrap_or(0).max(0) as u32,
            cue,
            bank,
            mouth: mouth.filter(|_| !by_opponent && bank != LineBank::Other),
        }))
    };
    let mut lines = vec![line(at, false)?, line(at + 0x0c, true)?];
    let opponent_first = i32_at(d, at + 0x18)? == 1;
    if opponent_first {
        lines.reverse();
    }
    Ok(Talk {
        lines: lines.into_iter().flatten().collect(),
    })
}

/// A file with these `(speaker, falls back, opponent, occasion, talk)`, each
/// talk as the nine numbers in the file.
#[doc(hidden)]
pub fn sample(rows: &[(Who, bool, Who, Occasion, [i32; 9])]) -> Vec<u8> {
    let mut tables = [const { Vec::<i32>::new() }; 4];
    for (who, falls_back, opponent, occasion, talk) in rows {
        tables[0].extend([who.0, who.1, i32::from(*falls_back), 1, 0]);
        tables[1].extend([opponent.0, opponent.1, 1, 0]);
        tables[2].extend([*occasion as i32, 1, 0]);
        tables[3].extend(talk);
    }
    let mut d = b"#SEV\xfe\xff\x10\0".to_vec();
    d.extend((rows.len() as u32).to_le_bytes());
    d.extend([0; 4]);
    d.extend(tables.iter().flatten().flat_map(|n| n.to_le_bytes()));
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: i32 = -1;

    fn cues(talks: &[Talk]) -> Vec<(u32, bool)> {
        let lines = talks.iter().flat_map(|t| &t.lines);
        lines.map(|l| (l.cue, l.by_opponent)).collect()
    }

    #[test]
    fn finds_the_lines_of_a_pair() {
        use Occasion::*;
        let d = sample(&[
            // A costume with lines of its own for one opponent only.
            (
                (1, 4),
                true,
                (2, ANY),
                Entrance,
                [45, 10, 2, 30, 11, 2, 0, 1, 7],
            ),
            (
                (1, 5),
                false,
                (2, ANY),
                Entrance,
                [45, 12, 2, 30, 13, 2, 1, 1, 7],
            ),
            (
                (3, ANY),
                false,
                (ANY, ANY),
                Won,
                [30, 67, 0, 0, NONE, 0, 0, 0, NONE],
            ),
        ]);
        let file = EventVoiceFile::parse(&d).unwrap();
        let first = file.to_opponent((1, 4), (2, 0), Entrance);
        assert_eq!(cues(first), [(10, false), (11, true)]);
        assert_eq!(
            first[0].lines.iter().map(|l| l.delay).collect::<Vec<_>>(),
            [45, 30]
        );
        // The opponent begins.
        let second = file.to_opponent((1, 5), (2, 0), Entrance);
        assert_eq!(cues(second), [(13, true), (12, false)]);
        assert!(file.to_opponent((1, 5), (3, 0), Entrance).is_empty());
        assert!(file.to_opponent((1, 6), (2, 0), Entrance).is_empty());

        // An answer without a cue is none.
        assert_eq!(cues(file.to_anyone((3, 9), Won)), [(67, false)]);
        assert!(file.to_anyone((3, 9), Lost).is_empty());
        assert!(file.to_anyone((1, 4), Won).is_empty());

        // Only the dialogue banks are read line by line.
        assert_eq!(file.dialogue_cues(&[(1, 4), (2, 0), (3, 0)]), [10, 11]);
    }

    #[test]
    fn a_costume_falls_back_only_if_it_says_so() {
        let talk = |cue| [45, cue, 2, 0, NONE, 0, 0, 1, 1];
        for falls_back in [false, true] {
            let d = sample(&[
                ((1, 4), falls_back, (2, ANY), Occasion::Entrance, talk(10)),
                ((1, ANY), false, (3, ANY), Occasion::Entrance, talk(20)),
            ]);
            let file = EventVoiceFile::parse(&d).unwrap();
            let found = file.to_opponent((1, 4), (3, 0), Occasion::Entrance);
            assert_eq!(!found.is_empty(), falls_back);
        }
    }

    #[test]
    fn a_short_file_is_an_error() {
        let talk = [45, 1, 2, 0, NONE, 0, 0, 1, 1];
        let d = sample(&[((1, 0), false, (2, 0), Occasion::Ko, talk)]);
        assert!(EventVoiceFile::parse(&d[..d.len() - 0x10]).is_err());
    }
}

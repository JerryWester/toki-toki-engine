//! CRIWARE `.acb` cue sheets and the `.awb` archives of their waves.
//!
//! The game asks for a sound by the number of a cue. A cue plays a sequence,
//! whose tracks start waves after a wait; what sets the volume, the category
//! and so on are lists of commands beside each of them. All of it is `@UTF`
//! tables ([`crate::utf`]). The waves are HCA, in the `.acb` itself or in the
//! `.awb` of the same name.
//!
//! The meaning of the commands was worked out from the game's own files, where
//! the names of the cues tell much of it (`Stop_4_Charge` has nothing but a
//! 7101 for the cue of the charge). Commands with an unknown meaning, all of
//! them rare, are skipped.

use std::collections::HashMap;
use std::ops::Range;

use crate::utf::UtfTable;
use crate::{FormatError, Result};

/// Numbers of the commands in the lists.
mod op {
    pub const ENVELOPE_ATTACK: u16 = 36;
    pub const ENVELOPE_DECAY: u16 = 38;
    pub const ENVELOPE_RELEASE: u16 = 40;
    pub const CATEGORY: u16 = 65;
    pub const CUE_LIMIT: u16 = 79;
    pub const VOLUME: u16 = 87;
    pub const BUS_SEND: u16 = 111;
    pub const LOOP_END: u16 = 1200;
    pub const LOOP_START: u16 = 1201;
    pub const NOTE_ON: u16 = 2000;
    pub const WAIT: u16 = 2001;
    pub const ACTION_PLAY: u16 = 7100;
    pub const ACTION_STOP: u16 = 7101;
}

/// Where the waves of a cue sheet are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wave {
    /// In the `.awb` beside the `.acb`, not in the `.acb` itself.
    pub streamed: bool,
    /// Its id in that archive.
    pub id: u16,
    /// In samples: goes back from the second to the first.
    pub looped: Option<(u32, u32)>,
}

/// How much of a cue goes to each bus of the game's mixer ([`crate::acf::Acf`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sends {
    /// Straight to the output.
    pub main: f32,
    /// `BUS1`: most sounds of a battle.
    pub battle: f32,
    /// `BUS6`: hits. Goes on to `BUS1`.
    pub hits: f32,
}

impl Default for Sends {
    fn default() -> Self {
        Self {
            main: 1.0,
            battle: 0.0,
            hits: 0.0,
        }
    }
}

/// What a list of commands sets for a sequence, a track or a wave.
#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    pub volume: f32,
    pub category: Option<u32>,
    /// Only counts for a sequence: tracks and waves have all of them at 1.
    pub sends: Sends,
    /// Fade in, and fade out after a stop, in milliseconds.
    pub attack: Option<u32>,
    pub release: Option<u32>,
    /// How many of the cue may play at once.
    pub limit: Option<u16>,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            volume: 1.0,
            category: None,
            sends: Sends::default(),
            attack: None,
            release: None,
            limit: None,
        }
    }
}

/// One step of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackStep {
    /// Starts the wave [`CueSheet::synths`] has at this index.
    Play(usize),
    /// Milliseconds.
    Wait(u32),
    LoopStart,
    /// Goes back to the last [`Self::LoopStart`], for ever.
    LoopEnd,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Track {
    pub params: Params,
    pub steps: Vec<TrackStep>,
}

/// A wave with its own settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Synth {
    pub params: Params,
    /// Index in [`CueSheet::waves`].
    pub wave: Option<usize>,
}

/// Which tracks of a sequence play.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// All of them.
    Together,
    /// The next one each time.
    InTurn,
    Random,
    /// The same one never twice in a row.
    Shuffle,
}

/// What a cue does to another cue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// Name of the cue sheet that has the other cue.
    pub sheet: String,
    pub cue: u32,
    /// Starts it if true, stops it if not.
    pub plays: bool,
    /// Milliseconds until then.
    pub wait: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sequence {
    pub params: Params,
    pub order: Order,
    pub tracks: Vec<Track>,
    /// How often [`Order::Random`] and [`Order::Shuffle`] take each track.
    pub weights: Vec<u16>,
    /// How often they take none, on the same scale: most fighters stay silent
    /// at about two of three light hits.
    pub silence: u16,
    /// Curves of [`crate::acf::Acf`] that change it with the distance.
    pub curves: Vec<String>,
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cue {
    pub id: u32,
    pub name: String,
    pub sequence: Sequence,
}

/// A parsed `.acb`.
#[derive(Debug, Clone, Default)]
pub struct CueSheet {
    pub name: String,
    pub volume: f32,
    pub cues: Vec<Cue>,
    pub synths: Vec<Synth>,
    pub waves: Vec<Wave>,
    /// The waves that are not streamed: an `.awb` in itself. Empty without any.
    pub memory: Vec<u8>,
}

/// A list of commands: number and data of each.
fn commands(mut list: &[u8]) -> Vec<(u16, &[u8])> {
    let mut found = Vec::new();
    while let [hi, lo, len, rest @ ..] = list {
        let Some((data, rest)) = rest.split_at_checked(usize::from(*len)) else {
            break;
        };
        found.push((u16::from_be_bytes([*hi, *lo]), data));
        list = rest;
    }
    found
}

fn be16(data: &[u8], at: usize) -> Option<u16> {
    let bytes = data.get(at..at + 2)?;
    Some(u16::from_be_bytes(bytes.try_into().ok()?))
}

fn be32(data: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(..4)?.try_into().ok()?))
}

fn be16s(data: &[u8]) -> impl Iterator<Item = u16> + '_ {
    data.as_chunks().0.iter().map(|b| u16::from_be_bytes(*b))
}

/// The tables of a file that the cues refer to.
struct Tables {
    commands: Option<UtfTable>,
    tracks: Option<UtfTable>,
    sequences: Option<UtfTable>,
    curves: Option<UtfTable>,
    actions: Option<UtfTable>,
    strings: Option<UtfTable>,
}

impl Tables {
    fn commands(&self, table: Option<&UtfTable>, row: usize, column: &str) -> Vec<(u16, &[u8])> {
        let list = table
            .and_then(|t| t.get_u64(row, column))
            .and_then(|i| self.commands.as_ref()?.get_bytes(i as usize, "Command"));
        commands(list.unwrap_or_default())
    }

    fn params(&self, list: &[(u16, &[u8])]) -> Params {
        let mut params = Params::default();
        for (number, data) in list {
            match *number {
                op::VOLUME => {
                    params.volume = be16(data, 0).map_or(1.0, |v| f32::from(v) / 100.0);
                }
                op::CATEGORY => params.category = be32(data),
                op::ENVELOPE_ATTACK => params.attack = be16(data, 0).map(u32::from),
                op::ENVELOPE_RELEASE => params.release = be16(data, 0).map(u32::from),
                op::CUE_LIMIT => params.limit = be16(data, 0),
                op::BUS_SEND => {
                    let (Some(bus), Some(level)) = (be16(data, 0), be16(data, 2)) else {
                        continue;
                    };
                    let name = self
                        .strings
                        .as_ref()
                        .and_then(|t| t.get_str(usize::from(bus), "StringValue"));
                    let level = f32::from(level) / 10_000.0;
                    match name {
                        Some("MasterOut") => params.sends.main = level,
                        Some("BUS1") => params.sends.battle = level,
                        Some("BUS6") => params.sends.hits = level,
                        // BUS2 is silent and BUS4 a reverb. The others have
                        // no effects, and no sound of a battle uses them.
                        _ => {}
                    }
                }
                // Every wave with a decay goes on at full volume after it.
                op::ENVELOPE_DECAY => {}
                _ => {}
            }
        }
        params
    }

    fn track(&self, row: usize) -> Track {
        let table = self.tracks.as_ref();
        let steps = self
            .commands(table, row, "EventIndex")
            .into_iter()
            .filter_map(|(number, data)| match number {
                op::NOTE_ON => {
                    const SYNTH: u16 = 2;
                    let kind = be16(data, 0)?;
                    (kind == SYNTH).then_some(TrackStep::Play(usize::from(be16(data, 2)?)))
                }
                op::WAIT => be32(data).map(TrackStep::Wait),
                op::LOOP_START => Some(TrackStep::LoopStart),
                op::LOOP_END => Some(TrackStep::LoopEnd),
                _ => None,
            })
            .collect();
        Track {
            params: self.params(&self.commands(table, row, "CommandIndex")),
            steps,
        }
    }

    fn action(&self, row: usize) -> Option<Action> {
        let table = self.actions.as_ref()?;
        // 0 means "any": one unused cue has it.
        const ONE_CUE: u64 = 1;
        if table.get_u64(row, "TargetType") != Some(ONE_CUE) {
            return None;
        }
        let mut wait = 0;
        for (number, data) in self.commands(Some(table), row, "CommandIndex") {
            match number {
                op::WAIT => wait += be32(data)?,
                op::ACTION_PLAY | op::ACTION_STOP => {
                    return Some(Action {
                        sheet: table.get_str(row, "TargetAcbName")?.to_owned(),
                        cue: table.get_u64(row, "TargetId")? as u32,
                        plays: number == op::ACTION_PLAY,
                        wait,
                    });
                }
                _ => {}
            }
        }
        None
    }

    fn sequence(&self, row: usize) -> Option<Sequence> {
        let table = self.sequences.as_ref()?;
        let number = |column: &str| table.get_u64(row, column).unwrap_or(0) as usize;
        let range = |start: &str, count: &str| -> Range<usize> {
            let start = number(start);
            start..start + number(count)
        };
        let order = match number("Type") {
            1 => Order::InTurn,
            3 => Order::Random,
            4 => Order::Shuffle,
            _ => Order::Together,
        };
        let tracks = be16s(table.get_bytes(row, "TrackIndex").unwrap_or_default())
            .take(number("NumTracks"))
            .map(|i| self.track(usize::from(i)))
            .collect();
        let mut weights: Vec<u16> =
            be16s(table.get_bytes(row, "TrackValues").unwrap_or_default()).collect();
        // One more than there are tracks: with the others it adds up to 100.
        let silence = match weights.len().checked_sub(number("NumTracks")) {
            Some(1) => weights.pop().unwrap_or(0),
            _ => 0,
        };
        let curves = range("GlobalAisacStartIndex", "GlobalAisacNumRefs")
            .filter_map(|i| Some(self.curves.as_ref()?.get_str(i, "Name")?.to_owned()))
            .collect();
        Some(Sequence {
            params: self.params(&self.commands(Some(table), row, "CommandIndex")),
            order,
            tracks,
            weights,
            silence,
            curves,
            actions: range("ActionTrackStartIndex", "NumActionTracks")
                .filter_map(|i| self.action(i))
                .collect(),
        })
    }
}

impl CueSheet {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let header = UtfTable::parse(data)?;
        let table = |name: &str| header.get_table(0, name);
        let tables = Tables {
            commands: table("CommandTable")?,
            tracks: table("TrackTable")?,
            sequences: table("SequenceTable")?,
            curves: table("GlobalAisacReferenceTable")?,
            actions: table("ActionTrackTable")?,
            strings: table("StringValueTable")?,
        };

        let mut names = HashMap::new();
        if let Some(t) = table("CueNameTable")? {
            for row in 0..t.rows.len() {
                if let (Some(name), Some(cue)) =
                    (t.get_str(row, "CueName"), t.get_u64(row, "CueIndex"))
                {
                    names.insert(cue as usize, name.to_owned());
                }
            }
        }
        let mut cues = Vec::new();
        if let Some(t) = table("CueTable")? {
            for row in 0..t.rows.len() {
                // The few cues of other kinds are music in blocks, for menus.
                const SEQUENCE: u64 = 3;
                if t.get_u64(row, "ReferenceType") != Some(SEQUENCE) {
                    continue;
                }
                let (Some(id), Some(index)) =
                    (t.get_u64(row, "CueId"), t.get_u64(row, "ReferenceIndex"))
                else {
                    continue;
                };
                if let Some(sequence) = tables.sequence(index as usize) {
                    cues.push(Cue {
                        id: id as u32,
                        name: names.remove(&row).unwrap_or_default(),
                        sequence,
                    });
                }
            }
        }

        let mut synths = Vec::new();
        if let Some(t) = table("SynthTable")? {
            for row in 0..t.rows.len() {
                const WAVE: u16 = 1;
                let item = t.get_bytes(row, "ReferenceItems").unwrap_or_default();
                let wave = (be16(item, 0) == Some(WAVE))
                    .then(|| be16(item, 2))
                    .flatten();
                synths.push(Synth {
                    params: tables.params(&tables.commands(Some(&t), row, "CommandIndex")),
                    wave: wave.map(usize::from),
                });
            }
        }

        let loops = table("WaveformExtensionDataTable")?;
        let mut waves = Vec::new();
        if let Some(t) = table("WaveformTable")? {
            for row in 0..t.rows.len() {
                const HCA: u64 = 2;
                if t.get_u64(row, "EncodeType") != Some(HCA) {
                    return Err(FormatError::Unsupported("sound that is not HCA"));
                }
                let streamed = t.get_u64(row, "Streaming").unwrap_or(0) != 0;
                // Older files have one id for both.
                let id = t
                    .get_u64(
                        row,
                        if streamed {
                            "StreamAwbId"
                        } else {
                            "MemoryAwbId"
                        },
                    )
                    .or_else(|| t.get_u64(row, "Id"))
                    .unwrap_or(0) as u16;
                let looped = t.get_u64(row, "ExtensionData").and_then(|i| {
                    let loops = loops.as_ref()?;
                    let at = |column| Some(loops.get_u64(i as usize, column)? as u32);
                    Some((at("LoopStart")?, at("LoopEnd")?))
                });
                waves.push(Wave {
                    streamed,
                    id,
                    looped: looped.filter(|(start, end)| start < end),
                });
            }
        }

        let volume = match header.get(0, "AcbVolume") {
            Some(crate::utf::UtfValue::F32(v)) => *v,
            _ => 1.0,
        };
        Ok(Self {
            name: header.get_str(0, "Name").unwrap_or_default().to_owned(),
            volume,
            cues,
            synths,
            waves,
            memory: header.get_bytes(0, "AwbFile").unwrap_or_default().to_vec(),
        })
    }

    pub fn cue(&self, id: u32) -> Option<&Cue> {
        self.cues.iter().find(|c| c.id == id)
    }

    /// Whether any wave is in the `.awb`.
    pub fn streams(&self) -> bool {
        self.waves.iter().any(|w| w.streamed)
    }
}

/// The table of contents of an `.awb` (`AFS2`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WaveArchive {
    /// Id and place of each wave.
    files: Vec<(u16, Range<usize>)>,
}

impl WaveArchive {
    pub fn parse(data: &[u8]) -> Result<Self> {
        crate::bin_util::expect_magic(data, b"AFS2")?;
        let read = |at: usize, size: usize| -> Result<usize> {
            match size {
                2 => Ok(usize::from(crate::bin_util::u16_at(data, at)?)),
                4 => Ok(crate::bin_util::u32_at(data, at)? as usize),
                _ => Err(FormatError::Unsupported("AFS2 number size")),
            }
        };
        let offset_size = usize::from(crate::bin_util::u8_at(data, 5)?);
        let id_size = usize::from(crate::bin_util::u8_at(data, 6)?);
        let count = crate::bin_util::u32_at(data, 8)? as usize;
        let align = usize::from(crate::bin_util::u16_at(data, 12)?).max(1);
        let offsets = 16 + count * id_size;
        let mut files = Vec::new();
        for i in 0..count {
            let id = read(16 + i * id_size, id_size)? as u16;
            let start = read(offsets + i * offset_size, offset_size)?.next_multiple_of(align);
            let end = read(offsets + (i + 1) * offset_size, offset_size)?;
            files.push((id, start..end));
        }
        Ok(Self { files })
    }

    pub fn find(&self, id: u16) -> Option<Range<usize>> {
        let (_, place) = self.files.iter().find(|(i, _)| *i == id)?;
        Some(place.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_list_of_commands() {
        let list = [
            0x07, 0xd1, 4, 0, 0, 0, 50, 0x07, 0xd0, 4, 0, 2, 0, 7, 0, 0, 0,
        ];
        let found = commands(&list);
        assert_eq!(found.len(), 3);
        assert_eq!(found[0], (op::WAIT, &[0, 0, 0, 50][..]));
        assert_eq!(found[1].0, op::NOTE_ON);
        // One that is cut off ends the list.
        assert_eq!(commands(&[0, 87, 2, 0]).len(), 0);
    }

    #[test]
    fn reads_what_commands_set() {
        let strings = None;
        let tables = Tables {
            commands: None,
            tracks: None,
            sequences: None,
            curves: None,
            actions: None,
            strings,
        };
        let params = tables.params(&[
            (op::VOLUME, &[0, 140]),
            (op::CATEGORY, &[0, 0, 0, 5]),
            (op::ENVELOPE_RELEASE, &[1, 47, 0, 100]),
        ]);
        assert_eq!(params.volume, 1.4);
        assert_eq!(params.category, Some(5));
        assert_eq!(params.release, Some(303));
        assert_eq!(params.sends, Sends::default());
    }

    #[test]
    fn finds_waves_in_an_archive() {
        let mut d = b"AFS2".to_vec();
        d.extend([1, 4, 2, 0]);
        d.extend(2u32.to_le_bytes());
        d.extend(32u16.to_le_bytes());
        d.extend([0, 0]);
        for id in [3u16, 9] {
            d.extend(id.to_le_bytes());
        }
        for offset in [32u32, 70, 100] {
            d.extend(offset.to_le_bytes());
        }
        let archive = WaveArchive::parse(&d).unwrap();
        assert_eq!(archive.find(3), Some(32..70));
        // The start is aligned, the end of the one before is not.
        assert_eq!(archive.find(9), Some(96..100));
        assert_eq!(archive.find(4), None);
    }
}

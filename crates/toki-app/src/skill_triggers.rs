//! Which skills set off the shots of others. "Destruction's Conductor" does
//! it for the meteors of the "Destruction's Concerto" skills: its actions name
//! their files, and a number that their shots wait for.

use std::collections::HashMap;

use toki_formats::avatar::Race;
use toki_formats::bac::{BacFile, BacProjectile, BacTypeItems};
use toki_formats::bsa::{BsaItems, condition_flags};
use toki_formats::costume_item::{ItemHead, SKILL_ITEM_PATH, is_open};
use toki_formats::owned_dlc::OwnedDlc;
use toki_formats::skill::{CustomSkillFile, SLOT_COUNT, SkillAsset};

use crate::archive::Archive;
use toki_formats::character_rules::SKILL_KINDS;

/// Tells the shots of one file a number (BAC type 0x0f), or all shots.
const SHOT_TIME: u16 = 0x26;
const SHOTS_TIME: u16 = 0x10;

/// What an action tells shots.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Signal {
    /// Category and id of their file, or all of them.
    to: Option<(i32, i32)>,
    value: f32,
}

/// The files of a skill's shots.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Shots {
    category: i32,
    number: i32,
    id: i32,
}

impl Signal {
    /// The same rule as `ShotBank::has`.
    fn names(&self, shots: &Shots) -> bool {
        const SKILL: i32 = BacProjectile::SKILL as i32;
        match self.to {
            Some((SKILL, id)) => id == shots.id,
            Some((category, number)) => (category, number) == (shots.category, shots.number),
            None => false,
        }
    }

    fn all(actions: &BacFile) -> Vec<Self> {
        let mut found = Vec::new();
        for items in actions.entries.iter().flat_map(|e| &e.types) {
            let BacTypeItems::Function(items) = items else {
                continue;
            };
            for item in items {
                let [value, category, id, ..] = item.params;
                let to = match item.func_type {
                    SHOT_TIME => Some((category as i32, id as i32)),
                    SHOTS_TIME => None,
                    _ => continue,
                };
                let signal = Self { to, value };
                if !found.contains(&signal) {
                    found.push(signal);
                }
            }
        }
        found
    }
}

/// The numbers that the skill's shots wait for and that it never tells them
/// itself.
fn open_waits(skill: &SkillAsset) -> Vec<f32> {
    let shots = shots(skill);
    let own = skill.bac.as_ref().map(Signal::all).unwrap_or_default();
    let mut sent: Vec<_> = (own.iter())
        .filter(|s| s.to.is_none() || s.names(&shots))
        .map(|s| s.value)
        .collect();
    let entries = || skill.bsa.iter().flat_map(|f| f.entries.iter().flatten());
    for items in entries().flat_map(|e| &e.sections) {
        if let BsaItems::Time(items) = items {
            sent.extend(items.iter().map(|t| t.item.scale));
        }
    }
    let conditions = entries().flat_map(|e| e.conditions());
    let exact = conditions.filter(|c| {
        c.item.kind == 5
            && c.item.flags & condition_flags::EXACT_SPEED != 0
            && c.item.flags & condition_flags::KEEP_ENTRY == 0
    });
    let values = exact.map(|c| c.item.value);
    values.filter(|value| !sent.contains(value)).collect()
}

fn shots(skill: &SkillAsset) -> Shots {
    Shots {
        category: i32::from(BacProjectile::category_of(skill.def.kind_index)),
        number: i32::from(skill.def.spec.number),
        id: i32::from(skill.def.spec.id),
    }
}

/// A skill that tells the shots of others something.
struct Trigger {
    /// The first slot that it fits in.
    slot: usize,
    id: i16,
    /// Bits of the races that can have it.
    races: u32,
    signals: Vec<Signal>,
}

/// All skills that created characters can have and that set off others.
pub struct Triggers(Vec<Trigger>);

impl Triggers {
    /// Reads the actions of all skills, which takes about half a second.
    pub fn read(cpk: &Archive, skills: &CustomSkillFile, owned: &OwnedDlc) -> Self {
        let items = cpk.read(SKILL_ITEM_PATH).map_err(|e| e.to_string());
        let items = items.and_then(|b| ItemHead::parse_all(&b).map_err(|e| e.to_string()));
        let items = items
            .inspect_err(|e| log::warn!("{SKILL_ITEM_PATH}: {e}"))
            .unwrap_or_default();
        // The folders are named by the numbers of the skills.
        let mut paths = HashMap::new();
        for entry in &cpk.toc.entries {
            let path = entry.path.strip_prefix("data/skill/");
            let Some((folder, name)) = path.and_then(|p| p.split_once('/')) else {
                continue;
            };
            let number = name.split('_').next().and_then(|n| n.parse::<i16>().ok());
            if let (Some(number), true) = (number, name.ends_with(".bac")) {
                paths.insert((folder, number), &entry.path);
            }
        }
        let folder = |slot: usize| match slot {
            0..4 => "SPA",
            4..6 => "ULT",
            6 => "ESC",
            _ => "MET",
        };
        let (mut found, mut files) = (Vec::new(), Vec::new());
        for item in items.iter().filter(|item| is_open(item.key, owned)) {
            let kind = SKILL_KINDS.iter().find(|(_, kind, _)| *kind == item.kind);
            let Some(&(slot, _, first)) = kind else {
                continue;
            };
            let id = i16::try_from(first + i32::from(item.id)).ok();
            let Some(spec) = id.and_then(|id| skills.skill(slot, id)) else {
                continue;
            };
            if let Some(path) = paths.get(&(folder(slot), spec.number)) {
                files.push((*path).clone());
                found.push(Trigger {
                    slot,
                    id: spec.id,
                    races: spec.flags & 0xFF,
                    signals: Vec::new(),
                });
            }
        }
        for (trigger, (_, file)) in found.iter_mut().zip(cpk.read_all(files)) {
            let actions = file.ok().and_then(|b| BacFile::parse(&b).ok());
            trigger.signals = actions.as_ref().map(Signal::all).unwrap_or_default();
            trigger.signals.retain(|s| s.to.is_some());
        }
        found.retain(|t| !t.signals.is_empty());
        Self(found)
    }

    /// The skills that set off the shots of the one in `slot`, with a slot for
    /// each.
    fn of(&self, slot: usize, skill: &SkillAsset, race: Race, waits: &[f32]) -> Vec<(usize, i16)> {
        let shots = shots(skill);
        let fits = |t: &&Trigger| {
            let tells = |s: &Signal| s.names(&shots) && waits.contains(&s.value);
            t.id != skill.def.spec.id
                && t.races & race.skill_bit() != 0
                && t.signals.iter().any(tells)
        };
        let found = self.0.iter().filter(fits);
        found
            .filter_map(|t| Some((free_slot(t.slot, slot)?, t.id)))
            .collect()
    }
}

/// A slot for a skill of this kind beside the one that is taken.
fn free_slot(first: usize, taken: usize) -> Option<usize> {
    let slots = match first {
        0..4 => 0..4,
        4..6 => 4..6,
        slot => slot..(slot + 1).min(SLOT_COUNT),
    };
    slots.into_iter().find(|slot| *slot != taken)
}

/// The skills that set off the shots of the one in `slot`. `triggers` are read
/// when a skill needs them for the first time.
pub fn of(
    slot: usize,
    skill: &SkillAsset,
    race: Race,
    triggers: &mut Option<Triggers>,
    read: impl FnOnce() -> Triggers,
) -> Vec<(usize, i16)> {
    match open_waits(skill) {
        waits if waits.is_empty() => Vec::new(),
        waits => triggers
            .get_or_insert_with(read)
            .of(slot, skill, race, &waits),
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::bac::{BacEntry, BacFunction, BacItemHeader};

    use super::*;

    #[test]
    fn an_action_names_the_shots_that_it_sets_off() {
        let tell = |func_type, value, category: f32, id: f32| BacFunction {
            hdr: BacItemHeader {
                start_time: 0,
                duration: 1,
                unk04: 0,
                cond_flags: 0,
            },
            func_type,
            unk0a: 0,
            params: [value, category, id, 0.0, 0.0],
        };
        let conductor = BacFile {
            header_floats: [0.0; 12],
            entries: vec![BacEntry {
                index: 0,
                flags: 0,
                unk06: 0,
                types: vec![BacTypeItems::Function(vec![
                    tell(SHOT_TIME, 1.0, 5.0, 1362.0),
                    // Twice, and something else.
                    tell(SHOT_TIME, 1.0, 5.0, 1362.0),
                    tell(4, 1.0, 5.0, 1360.0),
                ])],
            }],
        };
        let signals = Signal::all(&conductor);
        assert_eq!(signals.len(), 1);
        let shots = |category, number, id| Shots {
            category,
            number,
            id,
        };
        assert!(signals[0].names(&shots(5, 1362, 1362)));
        assert!(!signals[0].names(&shots(5, 1361, 1361)));
        // An ultimate with the same number.
        assert!(!signals[0].names(&shots(6, 1362, 6362)));
    }

    #[test]
    fn the_other_skill_gets_a_slot_of_its_own() {
        assert_eq!(free_slot(0, 0), Some(1));
        assert_eq!(free_slot(0, 2), Some(0));
        assert_eq!(free_slot(4, 4), Some(5));
        assert_eq!(free_slot(4, 0), Some(4));
        assert_eq!(free_slot(6, 6), None);
    }
}

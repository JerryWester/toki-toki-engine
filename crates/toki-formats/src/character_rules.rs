//! What a character may be and have in a match against other players.
//!
//! Both players check both characters with this, so it goes by `data.cpk` alone,
//! which is the same for the two. In particular, it asks neither for names nor
//! for downloadable content that somebody owns: nobody can tell what the other
//! player owns.

use std::collections::{HashMap, HashSet};

use crate::avatar::{BUILDS, HEIGHTS, Race, VOICE_COUNT};
use crate::camera::chara_model_spec;
use crate::chara_stats::super_soul;
use crate::costume_item::{ACCESSORIES, ItemHead, Wardrobe, is_open};
use crate::excac::{Character, MAX_POINTS};
use crate::owned_dlc::OwnedDlc;
use crate::skill::{AWOKEN_SLOT, CustomSkillFile, SLOT_COUNT, SkillSet};

/// All attribute points of a character of level 199, which everybody has here
/// ([`crate::chara_stats::FIGHTER_LEVEL`]). Lower levels have fewer, by a curve
/// of the game's.
pub const ALL_POINTS: i32 = 600;

/// The first slot of each kind of skill, by the kind of its item, and the first
/// id of that kind.
pub const SKILL_KINDS: [(usize, u16, i32); 4] = [
    (0, 0, 0),
    (4, 1, 5000),
    (6, 2, 10000),
    (AWOKEN_SLOT, 5, 25000),
];

/// The place in [`SKILL_KINDS`] of the skills for a slot. The ki blasts are no
/// items.
pub fn kind_of_slot(slot: usize) -> Option<usize> {
    match slot {
        0..=3 => Some(0),
        4 | 5 => Some(1),
        6 => Some(2),
        AWOKEN_SLOT => Some(3),
        _ => None,
    }
}

/// Whether a Super Soul is one that created characters can have. Those without
/// a name of their own have the first one's.
pub fn is_super_soul(item: &ItemHead, owned: &OwnedDlc) -> bool {
    (item.text != 0 || item.id == 0) && item.races != 0 && is_open(item.key, owned)
}

/// What is wrong with a character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Breach {
    /// More attribute points than there are, or too many in one attribute.
    Points,
    /// A body or a voice that the creator does not offer.
    Body,
    /// Clothes, an accessory or a Super Soul that it can't have.
    Item,
    /// A skill that it can't have, or has twice.
    Skill,
}

/// The rules, read from the game's files.
#[derive(Debug, Clone, Default)]
pub struct CharacterRules {
    /// The races ([`Race::skill_bit`]) that can have a skill, by slot and id.
    skills: [HashMap<i16, u32>; SLOT_COUNT],
    super_souls: Vec<u16>,
    /// The skills for each slot and the Super Souls that there are at all, also
    /// those that only the cast has.
    any_skills: [HashSet<i16>; SLOT_COUNT],
    any_souls: HashSet<u16>,
    /// The races ([`Race::item_bit`]) that can wear an item, by kind and id.
    clothes: [HashMap<i32, u32>; ACCESSORIES + 1],
    /// Those of the cast, with `char_model_spec.cms` and
    /// `parameter_spec_char.psc`.
    cast: Option<(Vec<SkillSet>, Vec<u8>, Vec<u8>)>,
}

impl CharacterRules {
    /// `skill_items` and `super_souls` are the items of both.
    pub fn new(
        skills: &CustomSkillFile,
        skill_items: &[ItemHead],
        super_souls: &[ItemHead],
        wardrobe: &Wardrobe,
    ) -> Self {
        let all = OwnedDlc::everything();
        let races_of = |slot, id| Some(skills.skill(slot, id)?.flags & 0xFF);
        let of_slot = |slot| match kind_of_slot(slot) {
            Some(kind) => {
                let (first_slot, item_kind, first) = SKILL_KINDS[kind];
                let items = skill_items.iter();
                let items = items.filter(|i| i.kind == item_kind && is_open(i.key, &all));
                let ids = items.filter_map(|i| i16::try_from(first + i32::from(i.id)).ok());
                ids.filter_map(|id| Some((id, races_of(first_slot, id)?)))
                    .collect()
            }
            None => {
                let sets = skills.skills.iter().flatten();
                let ids = sets.map(|skill| skill.id);
                ids.filter_map(|id| Some((id, races_of(slot, id)?)))
                    .collect()
            }
        };
        let souls = super_souls.iter().filter(|item| is_super_soul(item, &all));
        let any_of_slot = |slot| {
            let ids = skills.skills.iter().flatten().map(|skill| skill.id);
            ids.filter(|&id| skills.skill(slot, id).is_some()).collect()
        };
        Self {
            any_skills: std::array::from_fn(any_of_slot),
            any_souls: super_souls.iter().map(|item| item.id).collect(),
            skills: std::array::from_fn(of_slot),
            super_souls: souls.map(|item| item.id).collect(),
            clothes: std::array::from_fn(|kind| {
                let items = wardrobe.items[kind].iter();
                let items = items.filter(|item| is_open(item.key, &all));
                items.map(|item| (item.id, item.races())).collect()
            }),
            cast: None,
        }
    }

    /// With the files at [`crate::camera::CHARA_MODEL_PATH`] and
    /// [`crate::chara_stats::CHARA_SPEC_PATH`], which say what the cast has.
    pub fn with_cast(self, skills: &CustomSkillFile, models: Vec<u8>, specs: Vec<u8>) -> Self {
        Self {
            cast: Some((skills.sets.clone(), models, specs)),
            ..self
        }
    }

    /// Whether a character of the cast comes with these skills and this Super
    /// Soul in that costume: one of the game's sets, or none named. Once players
    /// can change the cast as they do mentors in the game, this is the place for
    /// what they can give them. Without the files, everything is fine.
    pub fn allows_cast(
        &self,
        code: &str,
        costume: u32,
        skills: Option<[i16; SLOT_COUNT]>,
        soul: Option<u16>,
    ) -> bool {
        let Some((sets, models, specs)) = &self.cast else {
            return true;
        };
        let Some(model) = chara_model_spec(models, code).ok().flatten() else {
            return false;
        };
        let costume = costume as i32;
        // The first costume's stand in for missing ones (`CustomSkillFile::set`).
        let mut own = (sets.iter())
            .filter(|set| set.chara == model.id && [0, costume].contains(&set.costume));
        let is_own_soul = || super_soul(specs, model.id, costume).is_ok_and(|own| own == soul);
        skills.is_none_or(|skills| own.any(|set| set.skills == skills))
            && (soul.is_none() || is_own_soul())
    }

    /// Whether there is such a Super Soul, for characters without restrictions.
    pub fn is_any_soul(&self, id: u16) -> bool {
        self.any_souls.contains(&id)
    }

    /// The same for a skill in this slot.
    pub fn is_any_skill(&self, slot: usize, id: i16) -> bool {
        self.any_skills[slot].contains(&id)
    }

    /// Whether the character, in the clothes and with the skills of that preset,
    /// is one that everybody could have made.
    ///
    /// Parts and colours are not looked at. They change nothing but the looks,
    /// and characters that came from the first game have other ones.
    ///
    /// With `is_unrestricted`, it can have every Super Soul and every skill that
    /// fits the slot, also those of the cast and of other races.
    pub fn check(
        &self,
        character: &Character,
        preset: usize,
        is_unrestricted: bool,
    ) -> Result<(), Breach> {
        let Some(preset) = character.presets.get(preset) else {
            return Err(Breach::Item);
        };
        let points = character.points;
        if points.iter().any(|p| !(0..=MAX_POINTS).contains(p))
            || points.iter().sum::<i32>() > ALL_POINTS
        {
            return Err(Breach::Points);
        }
        if character.voice >= VOICE_COUNT || character.body >= HEIGHTS * BUILDS {
            return Err(Breach::Body);
        }
        let race = character.race;
        let worn = preset.clothes.into_iter().map(Some);
        for (id, items) in worn.chain([preset.accessory]).zip(&self.clothes) {
            let fits = |id: i32| items.get(&id).is_some_and(|r| r & race.item_bit() != 0);
            if !id.is_none_or(fits) {
                return Err(Breach::Item);
            }
        }
        let soul = preset.super_soul;
        let is_soul =
            |id: u16| self.super_souls.contains(&id) || is_unrestricted && self.is_any_soul(id);
        if !soul.is_none_or(is_soul) {
            return Err(Breach::Item);
        }
        for (slot, id) in preset.skills.into_iter().enumerate() {
            // Empty slots.
            if id < 0 {
                continue;
            }
            let races = self.skills[slot].get(&id).copied().unwrap_or(0);
            // Ids say what kind of skill it is, so only the same kind can match.
            let is_double = preset.skills[..slot].contains(&id);
            let is_skill =
                races & race.skill_bit() != 0 || is_unrestricted && self.is_any_skill(slot, id);
            if !is_skill || is_double {
                return Err(Breach::Skill);
            }
        }
        Ok(())
    }

    /// Rules under which the race can have these and nothing else, for tests.
    pub fn of_test(race: Race, clothes: i32, skills: &[(usize, i16)]) -> Self {
        let mut rules = Self::default();
        for kind in &mut rules.clothes {
            kind.insert(clothes, race.item_bit());
        }
        for &(slot, id) in skills {
            rules.skills[slot].insert(id, race.skill_bit());
        }
        rules
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::excac::Preset;

    fn character() -> Character {
        let mut character = Character::new("Ann", Race::SaiyanFemale);
        character.points = [200, 200, 200, 0, 0, 0];
        character.presets[2] = Preset {
            clothes: [7; 4],
            accessory: Some(7),
            skills: [3, -1, 4, -1, -1, -1, -1, 21080, -1],
            ..Preset::default()
        };
        character
    }

    fn rules() -> CharacterRules {
        let mut rules =
            CharacterRules::of_test(Race::SaiyanFemale, 7, &[(0, 3), (2, 4), (3, 4), (7, 21080)]);
        rules.super_souls = vec![0, 30];
        rules.any_souls = [31].into();
        rules.any_skills[0] = [5].into();
        rules
    }

    #[test]
    fn a_character_of_the_creator_is_fine() {
        assert_eq!(rules().check(&character(), 2, false), Ok(()));
        // The first preset wears number 0, which nobody can.
        assert_eq!(rules().check(&character(), 0, false), Err(Breach::Item));
        assert_eq!(rules().check(&character(), 8, false), Err(Breach::Item));
    }

    #[test]
    fn whoever_breaks_a_rule_is_found_out() {
        type Change = fn(&mut Character);
        let changes: [(Change, Breach); 13] = [
            (|c| c.points[5] = 1, Breach::Points),
            (|c| c.points = [201, 0, 0, 0, 0, 0], Breach::Points),
            (|c| c.points = [-1, 0, 0, 0, 0, 0], Breach::Points),
            // That of the Giant Form.
            (|c| c.body = 12, Breach::Body),
            (|c| c.voice = 15, Breach::Body),
            (|c| c.presets[2].clothes[1] = 8, Breach::Item),
            (|c| c.presets[2].accessory = Some(8), Breach::Item),
            (|c| c.presets[2].super_soul = Some(31), Breach::Item),
            (|c| c.presets[2].skills[0] = 5, Breach::Skill),
            // One for another kind of slot.
            (|c| c.presets[2].skills[4] = 3, Breach::Skill),
            (|c| c.presets[2].skills[7] = 20340, Breach::Skill),
            (|c| c.presets[2].skills[3] = 4, Breach::Skill),
            (|c| c.race = Race::HumanFemale, Breach::Item),
        ];
        for (i, (change, breach)) in changes.into_iter().enumerate() {
            let mut character = character();
            change(&mut character);
            assert_eq!(
                rules().check(&character, 2, false),
                Err(breach),
                "change {i}"
            );
        }
        let mut soul = character();
        soul.presets[2].super_soul = Some(30);
        assert_eq!(rules().check(&soul, 2, false), Ok(()));
    }

    #[test]
    fn without_restrictions_skills_and_souls_of_the_cast_are_fine() {
        let check = |change: fn(&mut Preset)| {
            let mut character = character();
            change(&mut character.presets[2]);
            rules().check(&character, 2, true)
        };
        assert_eq!(check(|_| {}), Ok(()));
        assert_eq!(check(|p| p.super_soul = Some(31)), Ok(()));
        assert_eq!(check(|p| p.skills[0] = 5), Ok(()));
        // What there is not, or not for this slot.
        assert_eq!(check(|p| p.super_soul = Some(32)), Err(Breach::Item));
        assert_eq!(check(|p| p.skills[1] = 5), Err(Breach::Skill));
        assert_eq!(check(|p| p.skills[3] = 4), Err(Breach::Skill));
        assert_eq!(check(|p| p.clothes[1] = 8), Err(Breach::Item));
        let mut strong = character();
        strong.points[5] = 1;
        assert_eq!(rules().check(&strong, 2, true), Err(Breach::Points));
    }

    #[test]
    fn the_cast_keeps_to_the_skills_of_the_game() {
        let mut models = b"#CMS".to_vec();
        models.extend([[0; 4], 1u32.to_le_bytes(), 16u32.to_le_bytes()].concat());
        models.extend(6i32.to_le_bytes());
        models.extend(b"VGT");
        models.resize(0x400, 0);
        let set = |costume, preset, first| SkillSet {
            chara: 6,
            costume,
            skills: [first, 1, 2, 3, 5000, 5001, 10000, 21000, -1],
            preset,
        };
        let sets = [set(0, 0, 10), set(1, 0, 11), set(1, 1, 12), set(2, 0, 13)];
        let skills = CustomSkillFile {
            sets: sets.to_vec(),
            ..CustomSkillFile::default()
        };
        let rules = CharacterRules::default();
        let ids = |first| Some(set(0, 0, first).skills);
        assert!(rules.allows_cast("VGT", 1, ids(99), Some(1)));
        let rules = rules.with_cast(&skills, models, Vec::new());
        let allows = |first| rules.allows_cast("VGT", 1, ids(first), None);
        assert_eq!(
            [10, 11, 12, 13, 99].map(allows),
            [true, true, true, false, false]
        );
        assert!(rules.allows_cast("VGT", 1, None, None));
        assert!(!rules.allows_cast("XYZ", 1, None, None));
        // Nothing says that it comes with this one.
        assert!(!rules.allows_cast("VGT", 1, None, Some(1)));
    }
}

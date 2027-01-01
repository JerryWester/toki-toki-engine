//! Skills: which ones a costume has (`data/system/custom_skill.cus`), and the
//! files each one is made of (`data/skill/<kind>/<name>/`).
//!
//! The list's layout is `CustomSkillFile` in the decomp's `CharaParamFiles.h`.
//! How the game names the files is not in the decomp; it was read from
//! `DBXV2.exe` (0x140262520 for the folder, 0x140260ba0 to 0x140261310 for the
//! single files).

use std::sync::Arc;

use crate::Result;
use crate::ai::AiRules;
use crate::bac::BacFile;
use crate::bcm::BcmFile;
use crate::bcs::Bcs;
use crate::bdm::BdmFile;
use crate::bin_util::{check, cstr_at, expect_magic, fixed_str_at, i16_at, i32_at, u16_at, u32_at};
use crate::bsa::BsaFile;
use crate::camera::chara_model_code;
use crate::ean::Ean;
use crate::msg::MsgFile;
use crate::soul_text::SkillSort;

pub const CUSTOM_SKILL_PATH: &str = "data/system/custom_skill.cus";

/// Skill slots of a fighter: supers 0-3, ultimates 4-5, evasive, ki blast,
/// awoken.
pub const SLOT_COUNT: usize = 9;

/// Which of the list's six tables a slot's skill is in.
const SLOT_CATEGORY: [usize; SLOT_COUNT] = [0, 0, 0, 0, 1, 1, 2, 4, 5];
const CATEGORY_COUNT: usize = 6;
/// The first id in each table.
const FIRST_IDS: [i16; CATEGORY_COUNT] = [0, 5000, 10000, 15000, 20000, 25000];
const SUPER_SLOTS: usize = 4;
/// After the ultimates.
const EVASIVE_SLOT: usize = 6;
/// The ki blasts of basic attacks.
pub const BLAST_SLOT: usize = 7;
pub const AWOKEN_SLOT: usize = 8;

const SET_SIZE: usize = 0x20;
const SPEC_SIZE: usize = 0x5C;

/// Characters with these ids are created ones (0x1402900c0).
const CREATED: std::ops::RangeInclusive<i32> = 100..=109;

/// Folder per kind of skill (table 0x14148a148). `flags` hold its number.
const KIND_FOLDERS: [&str; 6] = ["SPA", "ULT", "ESC", "ACT", "BLT", "MET"];
/// The kind whose file names leave out the character.
const KIND_ACT: usize = 3;

/// [`SkillSpec::flags`]: which files a skill has.
mod flags {
    pub const BAC: u32 = 0x1000;
    pub const BCM: u32 = 0x2000;
    pub const EAN: u32 = 0x4000;
    /// Animations of their own for female bodies, and for large Majins.
    pub const EAN_FEMALE: u32 = 0x8000;
    pub const EAN_MAJIN: u32 = 0x1_0000;
    pub const CAMERA: u32 = 0x2_0000;
    /// Effects of the action and its shots.
    pub const EEPK: u32 = 0x4_0000;
    pub const BSA: u32 = 0x8_0000;
    /// Banks of sounds and of voice lines.
    pub const SOUND: u32 = 0x10_0000;
    pub const VOICE: u32 = 0x20_0000;
    pub const BDM: u32 = 0x400_0000;
    /// Some characters have animations, or cameras, of their own.
    pub const EAN_PER_CHARA: u32 = 0x800_0000;
    pub const CAMERA_PER_CHARA: u32 = 0x1000_0000;
    /// Actions and commands that take the place of the character's own while
    /// it is transformed.
    pub const FORM_BAC: u32 = 0x2000_0000;
    pub const FORM_BCM: u32 = 0x4000_0000;
    /// A ki blast whose button shows an effect while it is held.
    pub const HOLD_EFFECT: u32 = 0x8000_0000;
}

/// One skill of `custom_skill.cus`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillSpec {
    /// Short name, part of the file names.
    pub code: String,
    /// What the costumes refer to it by.
    pub id: i16,
    /// The number in its file names.
    pub number: i16,
    pub flags: u32,
    /// Another skill's animations or cameras, below `data/skill/`.
    pub ean: Option<String>,
    pub camera: Option<String>,
    /// Another skill's effects, as `SPA/000_GOK_KMH`.
    pub effects: Option<String>,
    /// Another skill's sounds and voice lines, by the names of their banks.
    pub sound: Option<String>,
    pub voice: Option<String>,
    /// The character's actions and commands while it is transformed, by their
    /// paths below `data/skill/` without the ending.
    pub form_bac: Option<String>,
    pub form_bcm: Option<String>,
    /// 1 and 10: its hits count as ki blasts, not as blows (`Mob::vf28`).
    pub kind: u16,
    /// Whom the AI uses it on: 0 not on allies, 1 not on enemies.
    pub ai_side: u16,
    /// How far away the target may be for the AI: 1 near, 2 in the middle, 4
    /// far, 8 out of reach.
    pub ai_ranges: u16,
    /// What the AI takes it for, 0 an attack.
    pub ai_kind: i16,
    /// The buff that it gives ([`crate::power_up`]). `None` for a
    /// transformation, whose stages have one each.
    pub power_up: Option<i32>,
    pub transformation: Option<Transformation>,
}

/// Stages of a transformation that can have a part set of their own.
const FORM_STAGES: usize = 3;

/// What a skill, mostly an awoken one, turns its user into (`SkillData` in the decomp's
/// `MobStatsB0.h`, +0x38 to +0x58).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transformation {
    /// The kind of the first stage (`Mob +0x22ec`). The later ones follow it.
    pub first_kind: i16,
    pub stages: i16,
    /// The power-up of the first stage, which the others follow too.
    pub power_up: i16,
    /// The part sets that the stages put on, -1 for none.
    part_sets: [i16; FORM_STAGES],
    /// Each stage has its own entry of `part_sets`.
    own_part_sets: bool,
    /// The characters that the stages turn the user into, by their
    /// `char_model_spec.cms` ids, and which of their skill sets they get; -1
    /// for none.
    charas: [i16; FORM_STAGES],
    skill_sets: [i16; FORM_STAGES],
}

/// Another character that a transformation turns its user into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormCharaRef {
    /// The `char_model_spec.cms` id.
    pub chara: i32,
    pub part_set: u32,
    /// The skill set that it fights with. Without one the user's skills stay.
    pub skill_set: Option<FormSkillSet>,
}

/// Whose skill set, and which of them, a form fights with
/// (`Mob::Func0E7A00`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormSkillSet {
    /// One of the character that the user turns into.
    Other(i16),
    /// Another one of the user's: "Purification" gives Majins set 1 of theirs,
    /// with "Quick Sleep" and Buu's skills.
    User(i16),
}

/// The kind of a transformation whose skill names none: `Mob::StartForm`
/// (0x1400ca320) goes by the part set and, for a few skills, by their short
/// name. The festival versions of some ultimates are like that: Goku's "Super
/// Spirit Bomb" makes him a Super Saiyan for a moment.
///
/// Left out: skills without a part set either (three old versions of Kaioken),
/// Super Saiyan 3 of Gohan and Gogeta, who get kind 3 for part set 102, and
/// that kinds 0x11 and 0x12 stay when they are on already. No fighter has a
/// skill that would need them.
pub fn kind_of_part_set(part_set: i16, code: &str) -> Option<i16> {
    let is_evolved = matches!(code, "EVL" | "EVS1" | "EVS2");
    match part_set {
        100 => Some(if is_evolved { 8 } else { 0 }),
        101 => Some(if is_evolved { 9 } else { 1 }),
        102 => Some(2),
        _ => None,
    }
}

impl Transformation {
    /// One whose part sets follow each other from `part_set` on.
    pub fn new(first_kind: i16, stages: i16, power_up: i16, part_set: i16) -> Self {
        Self {
            first_kind,
            stages,
            power_up,
            part_sets: [part_set, -1, -1],
            own_part_sets: false,
            charas: [-1; FORM_STAGES],
            skill_sets: [-1; FORM_STAGES],
        }
    }

    pub(crate) fn set_first_part_set(&mut self, set: i16) {
        self.part_sets[0] = set;
    }

    /// The other character that this stage turns the user into
    /// (0x1400e7a00). Created Majins become `MAP`.
    pub fn chara(&self, stage: i16) -> Option<FormCharaRef> {
        let i = usize::try_from(stage).ok().filter(|i| *i < FORM_STAGES)?;
        let chara = i32::from(self.charas[i]);
        let part_set = u32::try_from(self.part_sets[i]).ok()?;
        (chara >= 0).then(|| FormCharaRef {
            chara,
            part_set,
            skill_set: if self.own_part_sets {
                let set = self.skill_sets[i];
                (set >= 0).then_some(FormSkillSet::Other(set))
            } else {
                // The game only looks at the first one then.
                let set = self.skill_sets[0];
                (set >= 0).then_some(FormSkillSet::User(set))
            },
        })
    }

    /// Which other of the user's skill sets it fights with, in a form that
    /// stays the same character.
    pub fn own_skill_set(&self) -> Option<i16> {
        let set = self.skill_sets[0];
        (set >= 0 && !self.own_part_sets && self.charas[0] < 0).then_some(set)
    }

    /// All of [`Self::chara`], with their stages.
    pub fn charas(&self) -> impl Iterator<Item = (i16, FormCharaRef)> + '_ {
        (0..self.stages.max(1)).filter_map(|stage| Some((stage, self.chara(stage)?)))
    }

    /// The character's part set in this stage, counted from 0. A stage that
    /// turns it into another character has none.
    pub fn part_set(&self, stage: i16) -> Option<u32> {
        if self.chara(stage).is_some() {
            return None;
        }
        let set = if self.own_part_sets {
            *self.part_sets.get(usize::try_from(stage).ok()?)?
        } else {
            match self.part_sets[0] {
                first @ 0.. => first + stage,
                none => none,
            }
        };
        u32::try_from(set).ok()
    }

    pub fn power_up_of(&self, stage: i16) -> i32 {
        i32::from(self.power_up) + i32::from(stage)
    }

    /// Every part set that it can put on, with the kind of its stage.
    pub fn all_part_sets(&self) -> impl Iterator<Item = (u32, i16)> + '_ {
        let stages = 0..self.stages.max(1);
        stages.filter_map(|stage| Some((self.part_set(stage)?, self.first_kind + stage)))
    }
}

impl SkillSpec {
    pub fn has_sound(&self) -> bool {
        self.flags & flags::SOUND != 0
    }

    pub fn has_voice(&self) -> bool {
        self.flags & flags::VOICE != 0
    }
}

/// Whether a `char_model_spec.cms` id is that of a created character.
pub fn is_created(chara: i32) -> bool {
    CREATED.contains(&chara)
}

/// The skills one costume starts a battle with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillSet {
    pub chara: i32,
    pub costume: i32,
    /// Skill ids by slot, -1 for none.
    pub skills: [i16; SLOT_COUNT],
    pub preset: i16,
}

/// `data/system/custom_skill.cus`.
#[derive(Debug, Clone, Default)]
pub struct CustomSkillFile {
    pub sets: Vec<SkillSet>,
    pub skills: [Vec<SkillSpec>; CATEGORY_COUNT],
}

impl CustomSkillFile {
    pub fn parse(data: &[u8]) -> Result<Self> {
        expect_magic(data, b"#CUS")?;
        let count = u32_at(data, 0x08)? as usize;
        let start = u32_at(data, 0x0C)? as usize;
        let mut file = Self::default();
        for i in 0..count {
            let o = start + i * SET_SIZE;
            check(data, o, SET_SIZE)?;
            let mut skills = [-1; SLOT_COUNT];
            for (slot, id) in skills.iter_mut().enumerate() {
                *id = i16_at(data, o + 0x08 + slot * 2)?;
            }
            file.sets.push(SkillSet {
                chara: i32_at(data, o)?,
                costume: i32_at(data, o + 0x04)?,
                skills,
                preset: i16_at(data, o + 0x1A)?,
            });
        }
        for (category, skills) in file.skills.iter_mut().enumerate() {
            let count = u32_at(data, 0x10 + category * 4)? as usize;
            let start = u32_at(data, 0x28 + category * 4)? as usize;
            for i in 0..count {
                let o = start + i * SPEC_SIZE;
                check(data, o, SPEC_SIZE)?;
                let path = |at: usize| match u32_at(data, o + at)? as usize {
                    0 => Ok(None),
                    text => cstr_at(data, text).map(|s| (!s.is_empty()).then_some(s)),
                };
                let code = fixed_str_at(data, o, 8)?;
                let part_set = i16_at(data, o + 0x40)?;
                let form_kind = match i16_at(data, o + 0x3A)? {
                    kind @ 0.. => Some(kind),
                    _ => kind_of_part_set(part_set, &code),
                };
                skills.push(SkillSpec {
                    code,
                    id: i16_at(data, o + 0x08)?,
                    number: i16_at(data, o + 0x0A)?,
                    flags: u32_at(data, o + 0x0C)?,
                    ean: path(0x14)?,
                    camera: path(0x18)?,
                    effects: path(0x1C)?,
                    sound: path(0x20)?,
                    voice: path(0x24)?,
                    form_bac: path(0x28)?,
                    form_bcm: path(0x2C)?,
                    kind: u16_at(data, o + 0x36)?,
                    ai_side: u16_at(data, o + 0x30)?,
                    ai_ranges: u16_at(data, o + 0x32)?,
                    ai_kind: i16_at(data, o + 0x34)?,
                    power_up: match (i16_at(data, o + 0x38)?, form_kind) {
                        (id @ 0.., None) => Some(i32::from(id)),
                        _ => None,
                    },
                    transformation: match form_kind {
                        Some(first_kind) => Some(Transformation {
                            first_kind,
                            stages: i16_at(data, o + 0x3C)?,
                            power_up: i16_at(data, o + 0x38)?,
                            part_sets: [part_set, i16_at(data, o + 0x42)?, i16_at(data, o + 0x44)?],
                            own_part_sets: u32_at(data, o + 0x58)? & 4 != 0,
                            charas: [
                                i16_at(data, o + 0x46)?,
                                i16_at(data, o + 0x48)?,
                                i16_at(data, o + 0x4A)?,
                            ],
                            skill_sets: [
                                i16_at(data, o + 0x4C)?,
                                i16_at(data, o + 0x4E)?,
                                i16_at(data, o + 0x50)?,
                            ],
                        }),
                        None => None,
                    },
                });
            }
        }
        Ok(file)
    }

    /// `FindCustomSkillSet`: a costume without skills of its own has the
    /// character's last set that fits it or its first costume.
    pub fn set(&self, chara: i32, costume: i32, preset: i16) -> Option<&SkillSet> {
        let sets = || self.sets.iter().filter(|s| s.chara == chara);
        sets()
            .find(|s| s.costume == costume && s.preset == preset)
            .or_else(|| sets().rfind(|s| s.costume == costume || s.costume == 0))
    }

    pub fn skill(&self, slot: usize, id: i16) -> Option<&SkillSpec> {
        let skills = &self.skills[*SLOT_CATEGORY.get(slot)?];
        skills.iter().find(|s| s.id == id)
    }

    /// The files of the skills that a character's costume has, by slot.
    pub fn resolve(
        &self,
        cms: &[u8],
        owner: &SkillOwner,
        exists: &dyn Fn(&str) -> bool,
    ) -> Result<[Option<SkillDef>; SLOT_COUNT]> {
        let mut out: [Option<SkillDef>; SLOT_COUNT] = Default::default();
        let set = self.set(owner.id, owner.costume as i32, owner.preset);
        let Some(ids) = owner.others.ids.or(set.map(|s| s.skills)) else {
            return Ok(out);
        };
        for (slot, def) in out.iter_mut().enumerate() {
            let other = owner.others.number(slot).and_then(|n| {
                let skills = &self.skills[SLOT_CATEGORY[slot]];
                skills.iter().find(|s| s.number == n)
            });
            if let Some(spec) = other.or_else(|| self.skill(slot, ids[slot])) {
                *def = Some(SkillDef::resolve(spec, cms, owner, exists)?);
            }
        }
        Ok(out)
    }

    /// The skills in a form that fights with the set of `owner`: those of the
    /// set, or the `users` where it has none to say (`Mob::Func0E7A00`).
    pub fn resolve_form(
        &self,
        cms: &[u8],
        owner: &SkillOwner,
        users: &[Option<SkillDef>; SLOT_COUNT],
        exists: &dyn Fn(&str) -> bool,
    ) -> Result<[Option<SkillDef>; SLOT_COUNT]> {
        let Some(set) = self.set(owner.id, owner.costume as i32, owner.preset) else {
            return Ok(users.clone());
        };
        let mut out = self.resolve(cms, owner, exists)?;
        for (slot, id) in set.skills.into_iter().enumerate() {
            // -1 empties the slot. The number before that, counted from the
            // first id of the slot's table, leaves it as it is.
            let first = FIRST_IDS[SLOT_CATEGORY[slot]];
            if id != -1 && id < first - 1 {
                out[slot].clone_from(&users[slot]);
            }
        }
        Ok(out)
    }
}

/// The slots whose skills a form changes, with the skill or none.
pub type SkillChanges<T> = Vec<(usize, Option<T>)>;

/// What [`CustomSkillFile::resolve_form`] found that differs from the `users`
/// skills.
pub fn skill_changes(
    users: &[Option<SkillDef>; SLOT_COUNT],
    form: [Option<SkillDef>; SLOT_COUNT],
) -> SkillChanges<SkillDef> {
    let id = |skill: &Option<SkillDef>| skill.as_ref().map(|s| s.spec.id);
    let all = form.into_iter().enumerate();
    all.filter(|(slot, skill)| id(skill) != id(&users[*slot]))
        .collect()
}

/// Whoever uses a skill: some skills have files for certain characters or
/// bodies.
#[derive(Debug, Clone, Copy)]
pub struct SkillOwner<'a> {
    /// `char_model_spec.cms` id.
    pub id: i32,
    pub code: &'a str,
    pub costume: u32,
    /// Which of the sets for this costume.
    pub preset: i16,
    pub race: u8,
    pub gender: u8,
    pub others: &'a OtherSkills,
}

/// The id of the first skill that fits in a slot. Some files count from there.
pub fn first_id(slot: usize) -> i16 {
    FIRST_IDS[SLOT_CATEGORY[slot]]
}

/// Skills to have in the place of the costume's own, by the numbers in their
/// file names. Those that don't exist change nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OtherSkills {
    /// From the first slot on, and after the supers the ultimates.
    pub supers: Vec<i16>,
    pub awoken: Option<i16>,
    /// The skills of all slots, by their ids ([`SkillSpec::id`]), -1 for none.
    /// Those of a created character.
    pub ids: Option<[i16; SLOT_COUNT]>,
}

static NO_OTHERS: OtherSkills = OtherSkills::NONE;

impl OtherSkills {
    pub const NONE: Self = Self {
        supers: Vec::new(),
        awoken: None,
        ids: None,
    };

    /// Reads numbers of supers, such as `204,1240` for "Fighting Pose K" and
    /// "Do or Die", numbers of ultimates, and the number of an awoken skill.
    pub fn parse(supers: &str, ultimates: &str, awoken: &str) -> std::result::Result<Self, String> {
        let number = |n: &str| n.parse().map_err(|_| format!("{n} is not a skill"));
        let numbers = |text: &'_ str| {
            let numbers = text.split(',').map(str::trim).filter(|n| !n.is_empty());
            numbers
                .map(number)
                .collect::<std::result::Result<Vec<_>, _>>()
        };
        let (mut supers, ultimates) = (numbers(supers)?, numbers(ultimates)?);
        if !ultimates.is_empty() {
            supers.resize(SUPER_SLOTS, -1);
            supers.extend(ultimates);
        }
        Ok(Self {
            supers,
            awoken: numbers(awoken)?.first().copied(),
            ids: None,
        })
    }

    fn number(&self, slot: usize) -> Option<i16> {
        match slot {
            AWOKEN_SLOT => self.awoken,
            0..EVASIVE_SLOT => self.supers.get(slot).copied(),
            _ => None,
        }
    }
}

impl<'a> SkillOwner<'a> {
    pub fn new(id: i32, code: &'a str, costume: u32, bcs: &Bcs) -> Self {
        Self {
            id,
            code,
            costume,
            preset: 0,
            race: bcs.race,
            gender: bcs.gender,
            others: &NO_OTHERS,
        }
    }

    fn is_female(&self) -> bool {
        self.gender == 1
    }

    fn is_large_majin(&self) -> bool {
        self.race == 4 && !self.is_female()
    }

    /// The code in the names of the files made for this character.
    fn file_code(&self) -> &str {
        if self.code == "JNG" { "JNB" } else { self.code }
    }
}

/// Archive files of one skill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDef {
    /// Its name in the archive, such as `000_GOK_KMH`.
    pub name: String,
    pub spec: SkillSpec,
    pub kind_index: usize,
    pub bcm: Option<String>,
    pub bac: Option<String>,
    pub bdm: Option<String>,
    pub ean: Option<String>,
    /// [`Self::ean`] was made for this character alone, and moves the face too.
    pub own_ean: bool,
    pub cam_ean: Option<String>,
    /// [`Self::cam_ean`] was made for this character alone (0x140262ca0).
    pub own_camera: bool,
    /// What its shots do, and the damage of these.
    pub bsa: Option<String>,
    pub shot_bdm: Option<String>,
    /// Actions and commands for the time that it transforms its user.
    pub form_bac: Option<String>,
    pub form_bcm: Option<String>,
    /// How the AI uses it.
    pub bas: Option<String>,
    /// Its effect package. [`Self::paths`] leaves it out, because only a
    /// renderer needs it and it names more files.
    pub eepk: Option<String>,
    /// Files that it should have and that the archive lacks.
    pub missing: Vec<String>,
}

/// What a skill uses, as the menus show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillCost {
    Ki(u32),
    Stamina(u32),
}

/// What the menus say about a skill beside its text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillFacts {
    pub skill_type: SkillType,
    /// None if it uses neither.
    pub cost: Option<SkillCost>,
}

/// What the game's lists of skills call them, each with an icon of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkillType {
    Strike,
    KiBlast,
    Transformation,
    PowerUp,
    Other,
}

impl SkillSpec {
    /// [`Self::kind`] goes on with those of "DUAL" ultimates (5 to 8: strike, ki
    /// blast, power up, other) and of the Crystal Raids (9 to 13), which the
    /// game's menus tell apart by their names (`ITM_STR_02_020` to `_028`).
    pub fn skill_type(&self) -> SkillType {
        match self.kind {
            0 | 5 | 9 => SkillType::Strike,
            1 | 6 | 10 => SkillType::KiBlast,
            2 | 11 => SkillType::Transformation,
            3 | 7 | 12 => SkillType::PowerUp,
            _ => SkillType::Other,
        }
    }
}

impl SkillDef {
    /// The folder of its kind, such as `SPA`.
    pub fn kind_folder(&self) -> &'static str {
        KIND_FOLDERS[self.kind_index]
    }

    fn resolve(
        spec: &SkillSpec,
        cms: &[u8],
        owner: &SkillOwner,
        exists: &dyn Fn(&str) -> bool,
    ) -> Result<Self> {
        let kind = ((spec.flags >> 8) & 0xF).saturating_sub(1) as usize;
        let kind = if kind < KIND_FOLDERS.len() { kind } else { 0 };
        let name = if kind == KIND_ACT {
            format!("{:03}_{}", spec.number, spec.code)
        } else {
            let from = i32::from(spec.number) / 10;
            let code = if CREATED.contains(&from) {
                None
            } else {
                chara_model_code(cms, from)?
            };
            let code = code.as_deref().unwrap_or("CMN");
            format!("{:03}_{code}_{}", spec.number, spec.code)
        };
        let stem = format!("data/skill/{}/{name}/{name}", KIND_FOLDERS[kind]);
        let has = |flag: u32| spec.flags & flag != 0;
        let borrowed = |path: &Option<String>| {
            path.as_ref().map_or_else(
                || stem.clone(),
                // Three costumes write `SPA//000_GOK_KMH`.
                |p| format!("data/skill/{p}").replace("//", "/"),
            )
        };

        let mut own_ean = false;
        let ean = has(flags::EAN).then(|| {
            let stem = borrowed(&spec.ean);
            let own = format!("{stem}_{}.ean", owner.file_code());
            if has(flags::EAN_PER_CHARA) && !CREATED.contains(&owner.id) && exists(&own) {
                own_ean = true;
                return own;
            }
            let body = if owner.is_female() && has(flags::EAN_FEMALE) {
                "_F"
            } else if owner.is_large_majin() && has(flags::EAN_MAJIN) {
                "_MAM"
            } else {
                ""
            };
            format!("{stem}{body}.ean")
        });
        let mut own_camera = false;
        let cam_ean = has(flags::CAMERA).then(|| {
            let stem = borrowed(&spec.camera);
            let mut own = Vec::new();
            if has(flags::CAMERA_PER_CHARA) {
                let path = format!("{stem}_{}.cam.ean", owner.file_code());
                own_camera = !CREATED.contains(&owner.id) && exists(&path);
                own.push(path);
                if owner.is_female() {
                    own.push(format!("{stem}_F.cam.ean"));
                }
            }
            own.into_iter()
                .find(|p| exists(p))
                .unwrap_or_else(|| format!("{stem}.cam.ean"))
        });

        let form_file = |flag: u32, path: &Option<String>, ending: &str| {
            let path = path.as_ref().filter(|_| has(flag))?;
            Some(format!("data/skill/{path}.{ending}"))
        };

        // Every shot also has a package of its own (flag 0x1000000, else the one of
        // `CMN`) with a model that nothing draws; it only names the nodes.
        let mut missing = Vec::new();
        let mut found = |path: Option<String>| {
            let path = path?;
            if exists(&path) {
                return Some(path);
            }
            missing.push(path);
            None
        };
        Ok(Self {
            bcm: found(has(flags::BCM).then(|| format!("{stem}_PLAYER.bcm"))),
            bac: found(has(flags::BAC).then(|| format!("{stem}.bac"))),
            bdm: found(has(flags::BDM).then(|| format!("{stem}_PLAYER.bdm"))),
            ean: found(ean),
            own_ean,
            own_camera,
            cam_ean: found(cam_ean),
            bsa: found(has(flags::BSA).then(|| format!("{stem}.bsa"))),
            // No flag tells whether there is one.
            shot_bdm: has(flags::BSA)
                .then(|| format!("{stem}_PLAYER.shot.bdm"))
                .filter(|path| exists(path)),
            form_bac: found(form_file(flags::FORM_BAC, &spec.form_bac, "bac")),
            form_bcm: found(form_file(flags::FORM_BCM, &spec.form_bcm, "bcm")),
            bas: Some(format!("{stem}.bas")).filter(|path| exists(path)),
            // The folder is named like the file (`ResourceContainer::BuildPath`).
            eepk: found(has(flags::EEPK).then(|| match &spec.effects {
                Some(path) => {
                    let file = path.get(4..).unwrap_or_default();
                    format!("data/skill/{path}/{file}.eepk")
                }
                None => format!("{stem}.eepk"),
            })),
            name,
            spec: spec.clone(),
            kind_index: kind,
            missing,
        })
    }

    pub fn paths(&self) -> impl Iterator<Item = &String> {
        [
            &self.bcm,
            &self.bac,
            &self.bdm,
            &self.ean,
            &self.cam_ean,
            &self.bsa,
            &self.shot_bdm,
            &self.form_bac,
            &self.form_bcm,
            &self.bas,
        ]
        .into_iter()
        .flatten()
    }

    /// Parses the files; problems go to `warnings`.
    pub fn load<'f>(
        &self,
        files: &dyn Fn(&str) -> Option<&'f [u8]>,
        warnings: &mut Vec<String>,
    ) -> SkillAsset {
        fn part<'f, T>(
            path: &Option<String>,
            files: &dyn Fn(&str) -> Option<&'f [u8]>,
            parse: fn(&[u8]) -> Result<T>,
            warnings: &mut Vec<String>,
        ) -> Option<T> {
            let path = path.as_deref()?;
            let parsed = files(path).map(parse)?;
            parsed
                .inspect_err(|e| warnings.push(format!("{path}: {e}")))
                .ok()
        }
        for path in &self.missing {
            warnings.push(format!("{path}: not in the archive"));
        }
        SkillAsset {
            title: None,
            awoken_names: None,
            is_ki_blast: matches!(self.spec.kind, 1 | 10),
            has_hold_effect: self.spec.flags & flags::HOLD_EFFECT != 0,
            bcm: part(&self.bcm, files, BcmFile::parse, warnings),
            bac: part(&self.bac, files, BacFile::parse, warnings),
            bdm: part(&self.bdm, files, BdmFile::parse, warnings),
            ean: part(&self.ean, files, |d| Ean::parse(d).map(Arc::new), warnings),
            cam_ean: part(&self.cam_ean, files, Ean::parse, warnings),
            bsa: part(&self.bsa, files, BsaFile::parse, warnings),
            shot_bdm: part(&self.shot_bdm, files, BdmFile::parse, warnings),
            form_bac: part(&self.form_bac, files, BacFile::parse, warnings),
            form_bcm: part(&self.form_bcm, files, BcmFile::parse, warnings),
            bas: part(&self.bas, files, AiRules::parse_skill, warnings),
            def: self.clone(),
        }
    }
}

/// One skill, loaded.
#[derive(Debug, Clone)]
pub struct SkillAsset {
    pub def: SkillDef,
    /// What the game calls it, from [`SkillNames`].
    pub title: Option<String>,
    /// [`SkillNames::awoken`].
    pub awoken_names: Option<AwokenNames>,
    /// Its hits use the attack and defence values of ki blast supers.
    pub is_ki_blast: bool,
    /// A ki blast that shows an effect while its button is held.
    pub has_hold_effect: bool,
    pub bcm: Option<BcmFile>,
    pub bac: Option<BacFile>,
    pub bdm: Option<BdmFile>,
    pub ean: Option<Arc<Ean>>,
    pub cam_ean: Option<Ean>,
    pub bsa: Option<BsaFile>,
    pub shot_bdm: Option<BdmFile>,
    /// What the character does with its own commands while this skill has it
    /// transformed.
    pub form_bac: Option<BacFile>,
    pub form_bcm: Option<BcmFile>,
    pub bas: Option<AiRules>,
}

/// What the skill palette calls an awoken skill: each stage has a name, and
/// so has going back to normal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AwokenNames {
    pub stages: [Option<String>; FORM_STAGES],
    pub release: Option<String>,
}

impl SkillAsset {
    /// The name to show: the game's, or the archive's without its number.
    pub fn display_name(&self) -> &str {
        self.title.as_deref().unwrap_or(&self.def.spec.code)
    }
}

/// The names that the game shows for skills, in English.
#[derive(Debug, Clone, Default)]
pub struct SkillNames {
    files: [Option<MsgFile>; 5],
}

impl SkillNames {
    /// In the order [`SkillNames::new`] takes them. They are in `data1.cpk`.
    pub const PATHS: [&str; 5] = [
        "data/msg/proper_noun_skill_spa_name_en.msg",
        "data/msg/proper_noun_skill_ult_name_en.msg",
        "data/msg/proper_noun_skill_esc_name_en.msg",
        "data/msg/proper_noun_skill_met_name_en.msg",
        "data/msg/quest_btlhud_en.msg",
    ];

    pub fn new(files: [Option<MsgFile>; 5]) -> Self {
        Self { files }
    }

    /// Ki blasts have no name.
    pub fn get(&self, skill: &SkillDef) -> Option<&str> {
        let (file, prefix) = match KIND_FOLDERS[skill.kind_index] {
            "SPA" => (0, "spe_skill"),
            "ULT" => (1, "ult"),
            "ESC" => (2, "avoid_skill"),
            "MET" => (3, "met_skill"),
            _ => return None,
        };
        let name = format!("{prefix}_{:04}", skill.spec.number);
        self.files[file].as_ref()?.get(&name)
    }

    /// What the skill palette calls an awoken skill (0x1401c1d80).
    pub fn awoken(&self, skill: &SkillDef) -> Option<AwokenNames> {
        if KIND_FOLDERS[skill.kind_index] != "MET" {
            return None;
        }
        let file = self.files[4].as_ref()?;
        let get = |name: &str| file.get(name).map(str::to_owned);
        let number = skill.spec.number;
        Some(AwokenNames {
            stages: std::array::from_fn(|stage| get(&format!("BHD_MET_{number:04}_{stage}"))),
            release: get("BHD_MET_RELEASE"),
        })
    }

    /// The name of the skill of this kind with this number.
    pub fn of_sort(&self, sort: SkillSort, number: i32) -> Option<&str> {
        let (file, prefix) = match sort {
            SkillSort::Super => (0, "spe_skill"),
            SkillSort::Ultimate => (1, "ult"),
            SkillSort::Evasive => (2, "avoid_skill"),
            SkillSort::Awoken => (3, "met_skill"),
        };
        let name = self.files[file].as_ref()?;
        let name = name.get(&format!("{prefix}_{number:04}"))?;
        (!name.is_empty()).then_some(name)
    }

    /// The name of a skill in this slot.
    pub fn of_slot(&self, slot: usize, spec: &SkillSpec) -> Option<&str> {
        let (file, prefix) = match SLOT_CATEGORY.get(slot)? {
            0 => (0, "spe_skill"),
            1 => (1, "ult"),
            2 => (2, "avoid_skill"),
            5 => (3, "met_skill"),
            _ => return None,
        };
        let name = format!("{prefix}_{:04}", spec.number);
        self.files[file].as_ref()?.get(&name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_stages_turn_into_another_character() {
        let mut t = Transformation::new(0x23, 2, 130, 0);
        t.part_sets = [0, 0, -1];
        t.charas = [230, 231, -1];
        t.skill_sets = [0, 1, -1];
        t.own_part_sets = true;
        let form = |chara, skill_set| FormCharaRef {
            chara,
            part_set: 0,
            skill_set,
        };
        let all: Vec<_> = t.charas().collect();
        let other = |set| Some(FormSkillSet::Other(set));
        assert_eq!(all, [(0, form(230, other(0))), (1, form(231, other(1)))]);
        // They wear no part set of the user's.
        assert_eq!(t.part_set(0), None);

        // Without entries for each stage it is another set of the user's.
        // Majins become a created character.
        t.own_part_sets = false;
        t.charas[0] = 108;
        t.skill_sets = [1, -1, -1];
        let user = Some(FormSkillSet::User(1));
        assert_eq!((t.chara(0), t.part_set(0)), (Some(form(108, user)), None));
        // Without a set the user's skills stay.
        t.skill_sets[0] = -1;
        assert_eq!(t.chara(0), Some(form(108, None)));
    }

    fn put(d: &mut [u8], o: usize, v: &[u8]) {
        d[o..o + v.len()].copy_from_slice(v);
    }

    /// Two costumes' sets, and supers 5 (`KMH`, number 0) and 7 (`TST`).
    fn list(kmh_flags: u32, borrowed: &str) -> Vec<u8> {
        let (sets, skills) = (0x40, 0x40 + 3 * SET_SIZE);
        let text = skills + 2 * SPEC_SIZE;
        let mut d = vec![0; text];
        put(&mut d, 0, b"#CUS");
        put(&mut d, 0x08, &3u32.to_le_bytes());
        put(&mut d, 0x0C, &(sets as u32).to_le_bytes());
        put(&mut d, 0x10, &2u32.to_le_bytes());
        put(&mut d, 0x28, &(skills as u32).to_le_bytes());
        for (i, (chara, costume, super1)) in [(0, 0, 5i16), (0, 2, 7), (1, 0, 7)].iter().enumerate()
        {
            let o = sets + i * SET_SIZE;
            put(&mut d, o, &i32::to_le_bytes(*chara));
            put(&mut d, o + 4, &i32::to_le_bytes(*costume));
            d[o + 8..o + 0x1A].fill(0xFF);
            put(&mut d, o + 8, &super1.to_le_bytes());
        }
        for (i, (code, id, number, flags)) in [("KMH", 5i16, 0i16, kmh_flags), ("TST", 7, 1001, 0)]
            .iter()
            .enumerate()
        {
            let o = skills + i * SPEC_SIZE;
            put(&mut d, o, code.as_bytes());
            put(&mut d, o + 0x08, &id.to_le_bytes());
            put(&mut d, o + 0x0A, &number.to_le_bytes());
            put(&mut d, o + 0x0C, &(flags | 0x100).to_le_bytes());
            put(&mut d, o + 0x36, &1u16.to_le_bytes());
            // The second one gives a buff, the first one transforms.
            put(&mut d, o + 0x38, &12i16.to_le_bytes());
            put(&mut d, o + 0x3A, &(-(i as i16)).to_le_bytes());
        }
        if !borrowed.is_empty() {
            put(&mut d, skills + 0x14, &(text as u32).to_le_bytes());
        }
        d.extend_from_slice(borrowed.as_bytes());
        d.push(0);
        d
    }

    /// Goku (0) and Vegeta (1).
    fn models() -> Vec<u8> {
        const SIZE: usize = crate::camera::CMS_ENTRY_SIZE;
        let mut d = vec![0; 0x10 + 2 * SIZE];
        put(&mut d, 0, b"#CMS");
        put(&mut d, 0x08, &2u32.to_le_bytes());
        put(&mut d, 0x0C, &0x10u32.to_le_bytes());
        for (i, code) in ["GOK", "VGT"].iter().enumerate() {
            put(&mut d, 0x10 + i * SIZE, &(i as u32).to_le_bytes());
            put(&mut d, 0x14 + i * SIZE, code.as_bytes());
        }
        d
    }

    const GOKU: SkillOwner = SkillOwner {
        id: 0,
        code: "GOK",
        costume: 0,
        preset: 0,
        race: 0,
        gender: 0,
        others: &NO_OTHERS,
    };

    fn first(list: &[u8], owner: &SkillOwner, exists: &dyn Fn(&str) -> bool) -> SkillDef {
        let file = CustomSkillFile::parse(list).unwrap();
        let [skill, rest @ ..] = file.resolve(&models(), owner, exists).unwrap();
        assert!(rest.iter().all(Option::is_none));
        skill.unwrap()
    }

    #[test]
    fn a_costume_without_a_set_has_the_first_ones() {
        let file = CustomSkillFile::parse(&list(0, "")).unwrap();
        let super1 = |chara, costume| file.set(chara, costume, 0).map(|s| s.skills[0]);
        assert_eq!(super1(0, 0), Some(5));
        assert_eq!(super1(0, 2), Some(7));
        assert_eq!(super1(0, 9), Some(5));
        assert_eq!(super1(1, 3), Some(7));
        assert_eq!(super1(2, 0), None);
        assert_eq!(file.skill(3, 7).unwrap().code, "TST");
        assert_eq!(file.skill(4, 7), None);
        assert!(CustomSkillFile::parse(&list(0, "")[..0x80]).is_err());
    }

    #[test]
    fn other_supers_can_take_the_place_of_the_costumes_own() {
        let supers = |n| OtherSkills {
            supers: vec![n],
            awoken: None,
            ids: None,
        };
        let owner = SkillOwner {
            others: &supers(1001),
            ..GOKU
        };
        let other = first(&list(0, ""), &owner, &|_| true);
        assert_eq!((other.spec.number, other.spec.power_up), (1001, Some(12)));
        let unknown = SkillOwner {
            others: &supers(999),
            ..GOKU
        };
        let own = first(&list(0, ""), &unknown, &|_| true);
        assert_eq!((own.spec.number, own.spec.power_up), (0, None));
    }

    #[test]
    fn a_form_has_the_skills_of_its_set_or_keeps_the_users() {
        let form = |super1: i16, ult1: i16| {
            let mut list = list(0, "");
            // Vegeta's set. Goku's has super 5 and no ultimate.
            let o = u32_at(&list, 0x0C).unwrap() as usize + 2 * SET_SIZE;
            put(&mut list, o + 0x08, &super1.to_le_bytes());
            put(&mut list, o + 0x10, &ult1.to_le_bytes());
            let file = CustomSkillFile::parse(&list).unwrap();
            let cms = models();
            let mut users = file.resolve(&cms, &GOKU, &|_| true).unwrap();
            users[4] = users[0].clone();
            let vegeta = SkillOwner { id: 1, ..GOKU };
            let form = file.resolve_form(&cms, &vegeta, &users, &|_| true);
            let form = form.unwrap();
            [0, 4].map(|slot| form[slot].as_ref().map(|s| s.spec.id))
        };
        assert_eq!(form(7, -1), [Some(7), None]);
        // One less than -1, or than the last id before the ultimates.
        assert_eq!(form(-2, 4998), [Some(5), Some(5)]);
        assert_eq!(form(-1, 4999), [None, None]);
    }

    #[test]
    fn a_form_only_lists_the_slots_that_change() {
        let file = CustomSkillFile::parse(&list(0, "")).unwrap();
        let of = |owner| file.resolve(&models(), &owner, &|_| true).unwrap();
        let (users, other) = (of(GOKU), of(SkillOwner { id: 1, ..GOKU }));
        assert_eq!(skill_changes(&users, users.clone()), []);
        let changes = skill_changes(&users, other.clone());
        assert_eq!(changes, [(0, other[0].clone())]);
        assert_eq!(skill_changes(&users, Default::default()), [(0, None)]);

        let mut t = Transformation::new(12, 1, 106, -1);
        assert_eq!(t.own_skill_set(), None);
        t.skill_sets[0] = 1;
        assert_eq!(t.own_skill_set(), Some(1));
        // That one is for the other character.
        t.charas[0] = 108;
        assert_eq!(t.own_skill_set(), None);
    }

    #[test]
    fn a_skill_without_a_kind_transforms_by_its_part_set() {
        let parse = |code: &str, part_set: i16| {
            let mut list = list(0, "");
            let skill = CustomSkillFile::parse(&list).unwrap().skills[0][1].clone();
            assert_eq!((skill.transformation, skill.power_up), (None, Some(12)));
            let o = u32_at(&list, 0x28).unwrap() as usize + SPEC_SIZE;
            put(&mut list, o, code.as_bytes());
            put(&mut list, o + 0x3C, &1i16.to_le_bytes());
            put(&mut list, o + 0x40, &part_set.to_le_bytes());
            put(&mut list, o + 0x42, &[0xFF; 0x10]);
            let mut file = CustomSkillFile::parse(&list).unwrap();
            file.skills[0].remove(1)
        };
        // "Super Spirit Bomb (Festival)" makes a Super Saiyan of Goku.
        let goku = parse("GOKS", 100);
        let form = goku.transformation.unwrap();
        assert_eq!((form.first_kind, form.part_set(0)), (0, Some(100)));
        assert_eq!((form.power_up_of(0), goku.power_up), (12, None));
        assert_eq!(parse("GHMS", 101).transformation.unwrap().first_kind, 1);
        assert_eq!(parse("EVS2", 101).transformation.unwrap().first_kind, 9);
        assert_eq!(parse("3XK", -1).transformation, None);
    }

    #[test]
    fn files_are_named_after_the_skill() {
        let all = flags::BAC | flags::BCM | flags::EAN | flags::CAMERA | flags::BDM;
        let def = first(&list(all, ""), &GOKU, &|_| true);
        let stem = "data/skill/SPA/000_GOK_KMH/000_GOK_KMH";
        assert_eq!(def.name, "000_GOK_KMH");
        assert_eq!(
            def.paths().cloned().collect::<Vec<_>>(),
            [
                "_PLAYER.bcm",
                ".bac",
                "_PLAYER.bdm",
                ".ean",
                ".cam.ean",
                ".bas"
            ]
            .map(|end| format!("{stem}{end}"))
        );
        // Files that the archive lacks are told apart from ones it needn't have.
        let def = first(&list(flags::BAC | flags::EAN, ""), &GOKU, &|p| {
            p.ends_with(".bac")
        });
        assert_eq!(def.missing, [format!("{stem}.ean")]);
        assert_eq!((def.paths().count(), def.bcm), (1, None));
        // The moves of a form are where the skill says, and only if it has them.
        let mut spec = CustomSkillFile::parse(&list(flags::FORM_BAC, ""))
            .unwrap()
            .skills[0][0]
            .clone();
        spec.form_bac = Some("MET/A/A_AFTER".to_owned());
        spec.form_bcm = Some("MET/A/A_AFTER_PLAYER".to_owned());
        let def = SkillDef::resolve(&spec, &models(), &GOKU, &|_| true).unwrap();
        assert_eq!(
            def.form_bac.as_deref(),
            Some("data/skill/MET/A/A_AFTER.bac")
        );
        assert_eq!(def.form_bcm, None);
        // Number 1001 belongs to a created character.
        let vegeta = SkillOwner { id: 1, ..GOKU };
        assert_eq!(first(&list(0, ""), &vegeta, &|_| true).name, "1001_CMN_TST");
    }

    #[test]
    fn skills_that_shoot_have_more_files() {
        let stem = "data/skill/SPA/000_GOK_KMH/000_GOK_KMH";
        let shoots = list(flags::BSA | flags::EEPK, "");
        let def = first(&shoots, &GOKU, &|_| true);
        assert_eq!(def.eepk, Some(format!("{stem}.eepk")));
        // Some use the effects of another skill.
        let mut spec = def.spec.clone();
        spec.effects = Some("SPA/001_GOK_KMC".to_owned());
        assert_eq!(
            (SkillDef::resolve(&spec, &models(), &GOKU, &|_| true)
                .unwrap()
                .eepk)
                .as_deref(),
            Some("data/skill/SPA/001_GOK_KMC/001_GOK_KMC.eepk")
        );
        assert_eq!(
            def.paths().cloned().collect::<Vec<_>>(),
            [".bsa", "_PLAYER.shot.bdm", ".bas"].map(|end| format!("{stem}{end}"))
        );
        // Shots that do no damage have no `.shot.bdm`, and that is no mistake.
        let def = first(&shoots, &GOKU, &|p| !p.ends_with(".bdm"));
        assert_eq!((def.shot_bdm, def.missing.len()), (None, 0));
    }

    #[test]
    fn some_users_have_animations_of_their_own() {
        let every = flags::EAN | flags::EAN_FEMALE | flags::EAN_MAJIN | flags::EAN_PER_CHARA;
        let ean = |flags, borrowed: &str, owner, own: bool| {
            let exists = |p: &str| own || !p.ends_with("_GOK.ean");
            let path = first(&list(flags, borrowed), &owner, &exists).ean.unwrap();
            path.rsplit_once('/').unwrap().1.to_owned()
        };
        let woman = SkillOwner { gender: 1, ..GOKU };
        let majin = SkillOwner { race: 4, ..GOKU };
        assert_eq!(ean(every, "", GOKU, true), "000_GOK_KMH_GOK.ean");
        assert_eq!(ean(every, "", GOKU, false), "000_GOK_KMH.ean");
        assert_eq!(ean(every, "", woman, false), "000_GOK_KMH_F.ean");
        assert_eq!(ean(every, "", majin, false), "000_GOK_KMH_MAM.ean");
        assert_eq!(ean(flags::EAN, "", woman, true), "000_GOK_KMH.ean");

        // Another skill's, one of them written with a slash too many.
        let def = first(&list(flags::EAN, "SPA//A/A"), &GOKU, &|_| true);
        assert_eq!(def.ean.unwrap(), "data/skill/SPA/A/A.ean");
    }

    #[test]
    fn some_users_have_cameras_of_their_own() {
        let camera = |flags, owner, ending: &str| {
            let exists = |p: &str| p.ends_with(ending) || p.ends_with("KMH.cam.ean");
            let def = first(&list(flags, ""), &owner, &exists);
            let path = def.cam_ean.unwrap();
            (
                path.rsplit_once("KMH").unwrap().1.to_owned(),
                def.own_camera,
            )
        };
        let every = flags::CAMERA | flags::CAMERA_PER_CHARA;
        let woman = SkillOwner { gender: 1, ..GOKU };
        let own = |ending: &str, own| (ending.to_owned(), own);
        assert_eq!(
            camera(every, GOKU, "_GOK.cam.ean"),
            own("_GOK.cam.ean", true)
        );
        assert_eq!(camera(every, GOKU, "-"), own(".cam.ean", false));
        // Those of all women do not count.
        assert_eq!(camera(every, woman, "_F.cam.ean"), own("_F.cam.ean", false));
        assert_eq!(
            camera(flags::CAMERA, GOKU, "_GOK.cam.ean"),
            own(".cam.ean", false)
        );
    }

    #[test]
    fn skills_show_the_games_name_or_their_code() {
        let def = first(&list(0, ""), &GOKU, &|_| true);
        let text = crate::msg::tests::msg(&[("spe_skill_0000", "Kamehameha")]);
        let names = SkillNames::new([Some(MsgFile::parse(&text).unwrap()), None, None, None, None]);
        assert_eq!(names.get(&def), Some("Kamehameha"));

        let mut skill = def.load(&|_| None, &mut Vec::new());
        assert!(skill.is_ki_blast);
        assert_eq!(skill.display_name(), "KMH");
        skill.title = Some("Kamehameha".into());
        assert_eq!(skill.display_name(), "Kamehameha");
    }

    #[test]
    fn awoken_skills_have_a_name_for_each_stage() {
        let mut def = first(&list(0, ""), &GOKU, &|_| true);
        let text = crate::msg::tests::msg(&[
            ("BHD_MET_RELEASE", "Back"),
            ("BHD_MET_0040_0", "One"),
            ("BHD_MET_0040_2", "Three"),
        ]);
        let hud = Some(MsgFile::parse(&text).unwrap());
        let names = SkillNames::new([None, None, None, None, hud]);
        assert_eq!(names.awoken(&def), None);

        def.kind_index = KIND_FOLDERS.iter().position(|k| *k == "MET").unwrap();
        def.spec.number = 40;
        let awoken = names.awoken(&def).unwrap();
        let stages = awoken.stages.each_ref().map(Option::as_deref);
        assert_eq!(stages, [Some("One"), None, Some("Three")]);
        assert_eq!(awoken.release.as_deref(), Some("Back"));
    }
}

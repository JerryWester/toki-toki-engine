//! How created characters look: the parts, colours and body that the game puts
//! together for them, and what the character creator offers.
//!
//! The assembly is `CharaResourceBase` in the decomp (`GetAvatarPart`,
//! `FindAttachments`), what forms change `Mob::StartForm`. What the creator
//! offers was worked out from the numbers it shows for a known character.

use crate::bcs::{Bcs, BcsPart, ColorSelector, MixedColor, PartSet, PartType, physics_flags};
use crate::skill::Transformation;

/// The races of created characters, in the order of the save file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Race {
    HumanMale = 0,
    HumanFemale = 1,
    SaiyanMale = 2,
    SaiyanFemale = 3,
    Namekian = 4,
    Frieza = 5,
    MajinMale = 6,
    MajinFemale = 7,
}

impl Race {
    pub const ALL: [Self; 8] = [
        Self::HumanMale,
        Self::HumanFemale,
        Self::SaiyanMale,
        Self::SaiyanFemale,
        Self::Namekian,
        Self::Frieza,
        Self::MajinMale,
        Self::MajinFemale,
    ];

    pub fn from_index(index: i32) -> Option<Self> {
        Self::ALL.get(usize::try_from(index).ok()?).copied()
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.code() == code)
    }

    /// The code of its files.
    pub fn code(self) -> &'static str {
        ["HUM", "HUF", "SYM", "SYF", "NMC", "FRI", "MAM", "MAF"][self as usize]
    }

    /// The item of `talisman_item.idb` that holds what the race can do by
    /// itself. Nothing in the files or the exe was found that names the race
    /// of each: they are told apart by their effects, which fit what players
    /// know of the races.
    pub fn trait_item(self) -> u16 {
        match self {
            // Ki comes by itself, and full ki makes normal attacks stronger.
            Self::HumanMale | Self::HumanFemale => 230,
            // Stronger once health is low, and after a revival.
            Self::SaiyanMale | Self::SaiyanFemale => 231,
            // Health comes back while it is low.
            Self::Namekian => 232,
            // Hits give stamina, and low health speed.
            Self::Frieza => 233,
            // Takes less damage with stamina, and more without.
            Self::MajinMale => 234,
            // Does nothing: her guard break is shorter, which is one of the
            // stats of her body (`parameter_spec_char.psc`).
            Self::MajinFemale => 235,
        }
    }

    /// The `char_model_spec.cms` id.
    pub fn chara(self) -> i32 {
        100 + self as i32
    }

    pub fn is_female(self) -> bool {
        matches!(
            self,
            Self::HumanFemale | Self::SaiyanFemale | Self::MajinFemale
        )
    }

    /// The bit of items that it can wear.
    pub fn item_bit(self) -> u32 {
        1 << self as u32
    }

    /// The bit of skills and Super Souls that it can have.
    pub fn skill_bit(self) -> u32 {
        [1, 0x20, 2, 0x40, 4, 8, 0x10, 0x80][self as usize]
    }

    /// How many of the first colours are its skin's.
    pub fn skin_colors(self) -> usize {
        match self {
            Self::Namekian => 3,
            Self::Frieza => 4,
            _ => 1,
        }
    }

    pub fn has_hair_color(self) -> bool {
        (self as usize) < 4
    }
}

/// Voices that each gender can choose from.
pub const VOICE_COUNT: u8 = 15;

/// The code of a voice in the names of its sound files.
pub fn voice_code(race: Race, voice: u8) -> String {
    let gender = if race.is_female() { 'F' } else { 'M' };
    format!("{gender}{voice:02}")
}

/// The colour groups of skin (four), hair, eyes and make-up (three).
pub const COLOR_GROUPS: [u16; 9] = [0, 1, 2, 3, 4, 5, 22, 23, 24];
/// The first of the groups of the clothes, four for each piece.
pub const CLOTHES_COLOR_GROUP: u16 = 6;
/// Heights and builds of [`AvatarLook::body`].
pub const HEIGHTS: u32 = 4;
pub const BUILDS: u32 = 3;
/// The body of the Giant Form, which only Namekians have.
const GIANT_BODY: u32 = 12;

/// The part sets that the creator offers. Those before are the first game's,
/// those after belong to transformations and clothes.
const CREATOR_SETS: std::ops::Range<u32> = 50..290;

/// Everything that makes the look of a created character.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AvatarLook {
    /// Entry of [`Bcs::bodies`].
    pub body: u32,
    /// The part set that each part comes from, -1 for none.
    pub parts: [i32; 10],
    /// The part set of the accessory.
    pub accessory: Option<i32>,
    /// Over the colours that the parts have of their own.
    pub colors: Vec<ColorSelector>,
    /// Over those of the same groups.
    pub mixed: Vec<MixedColor>,
}

impl AvatarLook {
    /// `CharaResourceBase::GetAvatarPart` and `FindAttachments`: the accessory
    /// takes the place of parts, or hangs from them.
    pub fn part_set(&self, bcs: &Bcs) -> PartSet {
        let set = |id: i32| bcs.part_set(u32::try_from(id).ok()?);
        let accessory = self.accessory.and_then(set);
        let part = |i: usize| -> Option<BcsPart> {
            let worn = accessory.and_then(|a| a.parts[i].as_ref());
            let own = set(self.parts[i]).and_then(|s| s.parts[i].as_ref());
            let replaces = worn.filter(|p| p.flags & physics_flags::ACCESSORY != 0);
            let mut part = replaces.or(own)?.clone();
            let hangs = worn.into_iter().flat_map(|p| &p.physics);
            let hangs = hangs.filter(|p| p.flags & physics_flags::ACCESSORY != 0);
            if replaces.is_some() {
                part.physics.clear();
            }
            part.physics.extend(hangs.cloned().map(|mut p| {
                // It is worn now, unlike those that wait in a costume's parts.
                p.flags &= !physics_flags::ACCESSORY;
                p
            }));
            Some(part)
        };
        PartSet {
            parts: std::array::from_fn(part),
            colors: self.colors.clone(),
            mixed: self.mixed.clone(),
        }
    }
}

/// What the creator offers for a part, by the part sets: the first is "Type 1".
pub fn part_choices(bcs: &Bcs, part: PartType) -> Vec<u32> {
    let has = |id: &u32| bcs.part_set(*id).is_some_and(|s| s.part(part).is_some());
    CREATOR_SETS.filter(has).collect()
}

/// The colours that a part brings for the groups from `first` on, which are 0
/// where it has none.
pub fn own_colors<const N: usize>(part: Option<&BcsPart>, groups: [u16; N]) -> [u16; N] {
    let selectors = part.map_or(&[][..], |p| &p.colors);
    groups.map(|group| {
        let own = selectors.iter().find(|s| s.group == group);
        own.map_or(0, |s| s.color)
    })
}

/// The table of the toon ramps with the colours of a fighter in golden light:
/// `MobStatsB0 +0x28` in the stats that every fighter starts from.
const GOLD: i16 = 2;

/// The table that the toon ramps of a fighter show during a transformation of
/// this kind, `None` for the costume's (`Mob::GetFormColor`, 0x1400e1840).
/// Created characters change more than that, see [`FormLook`].
pub fn form_toon_table(kind: i16, code: &str) -> Option<i16> {
    if Race::from_code(code).is_some() {
        return None;
    }
    match kind {
        // The brighter one of Super Saiyan 3.
        2 | 3 if !matches!(code, "TG1" | "TG2") => Some(GOLD + 3),
        0..=3 | 8 | 9 | 0x0d | 0x11 | 0x12 | 0x1a | 0x1b => Some(GOLD),
        // Kaioken.
        4..=6 if code == "GOK" => Some(8),
        0x14 => Some(4),
        0x15 => Some(5),
        0x18 | 0x19 => Some(9),
        _ => None,
    }
}

/// How a transformation changes the look of a created character, besides the
/// part set that it puts on (`Mob::StartForm`, 0x1400ca320).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FormLook {
    /// The table of the toon ramps.
    pub toon_table: Option<usize>,
    /// Groups whose colours give way, by the start of their names.
    off: &'static [&'static str],
    /// Colours for others.
    on: &'static [(&'static str, u16)],
    /// Of the part set only the eyes count.
    only_eyes: bool,
    pub body: Option<u32>,
}

impl FormLook {
    /// `form` is the kind of the transformation.
    pub fn new(form: i16, code: &str) -> Self {
        const HAIR_AND_EYES: &[&str] = &["HAIR_", "eye_"];
        let has_hair = matches!(code, "HUM" | "HUF" | "SYM" | "SYF");
        let gold = Self {
            toon_table: Some(GOLD as usize),
            off: HAIR_AND_EYES,
            ..Self::default()
        };
        match form {
            0..=3 | 8 | 9 | 0x11 | 0x12 | 0x1b => gold,
            0x0c => Self {
                body: Some(GIANT_BODY),
                ..Self::default()
            },
            0x0d => Self {
                off: &["HAIR_", "eye_", "SKIN_"],
                ..gold
            },
            0x14 | 0x15 => Self {
                toon_table: Some(if form == 0x14 { 4 } else { 5 }),
                ..gold
            },
            0x18 => Self {
                toon_table: Some(9),
                on: &[("HAIR_", 0x3c), ("eye_", 0x3c)],
                ..gold
            },
            0x19 => Self {
                toon_table: Some(9),
                on: &[("HAIR_", 0x43), ("eye_", 0x43)],
                only_eyes: true,
                ..gold
            },
            0x1a => Self {
                on: &[("HAIR_", 0xa), ("eye_", 0xb)],
                only_eyes: true,
                ..gold
            },
            0x1c if has_hair => Self {
                off: HAIR_AND_EYES,
                on: &[("eye_", 0xb), ("HAIR_", 5)],
                ..Self::default()
            },
            0x1c => Self {
                off: &["eye_"],
                on: &[("eye_", 0xb)],
                ..Self::default()
            },
            0x1e => Self {
                off: if has_hair { HAIR_AND_EYES } else { &["eye_"] },
                on: if has_hair { &[("HAIR_", 5)] } else { &[] },
                only_eyes: code != "NMC",
                ..Self::default()
            },
            _ => Self::default(),
        }
    }

    pub fn changes_something(&self) -> bool {
        *self != Self::default()
    }

    /// The part set `own` in the form, over which `over` goes if there is one.
    pub fn part_set(&self, bcs: &Bcs, own: &PartSet, over: Option<&PartSet>) -> PartSet {
        let mut over = over.cloned().unwrap_or_default();
        if self.only_eyes {
            for part in PartType::ALL
                .into_iter()
                .filter(|p| *p != PartType::FaceEye)
            {
                over.parts[part as usize] = None;
            }
        }
        let mut set = own.with(&over);
        let group = |id: u16| bcs.part_colors.get(usize::from(id))?.as_ref();
        let is_off =
            |id: u16| group(id).is_some_and(|g| self.off.iter().any(|off| g.name.starts_with(off)));
        let stays = |s: &ColorSelector| !is_off(s.group);
        set.colors.retain(stays);
        set.mixed.retain(|m| !is_off(m.group));
        for part in set.parts.iter_mut().flatten() {
            part.colors.retain(stays);
        }
        for (name, color) in self.on {
            let named = |g: &Option<_>| {
                g.as_ref()
                    .is_some_and(|g: &crate::bcs::PartColors| g.name.starts_with(name))
            };
            if let Some(group) = bcs.part_colors.iter().position(named) {
                set.colors.push(ColorSelector {
                    group: group as u16,
                    color: *color,
                });
            }
        }
        set
    }
}

/// The part set of stages that change the look, but put on no part set that
/// the character has. No file goes that far.
const OWN_LOOK: i16 = 30000;

/// Gives stages without a part set one of their own, if the form changes the
/// look: Golden Form, Giant Form.
pub(crate) fn mark_own_look(transformation: &mut Transformation, code: &str) {
    if FormLook::new(transformation.first_kind, code).changes_something()
        && transformation.part_set(0).is_none()
        && transformation.chara(0).is_none()
    {
        transformation.set_first_part_set(OWN_LOOK);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bcs::{PartColors, PhysicsPart};

    #[test]
    fn super_saiyans_show_the_golden_table_of_their_toon_ramps() {
        assert_eq!(form_toon_table(0, "GOK"), Some(2));
        assert_eq!(form_toon_table(2, "GOK"), Some(5), "Super Saiyan 3");
        assert_eq!(form_toon_table(2, "TG1"), Some(2));
        assert_eq!(form_toon_table(4, "GOK"), Some(8), "Kaioken");
        assert_eq!(form_toon_table(4, "KLL"), None);
        assert_eq!(form_toon_table(7, "GOK"), None);
        // `FormLook` does it for created characters.
        assert_eq!(form_toon_table(0, "SYM"), None);
    }

    #[test]
    fn only_majins_differ_by_gender_in_their_trait() {
        let traits = Race::ALL.map(Race::trait_item);
        assert_eq!(traits, [230, 230, 231, 231, 232, 233, 234, 235]);
    }

    fn part(model: i16, flags: u32) -> BcsPart {
        BcsPart {
            model,
            model2: model,
            texture: 0,
            shader: 0,
            flags,
            hide_parts: 0,
            hide_mats: 0,
            eye_scale: [0.0; 2],
            code: "HUF".into(),
            files: Default::default(),
            colors: vec![ColorSelector { group: 1, color: 3 }],
            physics: Vec::new(),
        }
    }

    fn bcs() -> Bcs {
        let mut sets = vec![None; 60];
        let hair = PartType::Hair as usize;
        let eyes = PartType::FaceEye as usize;
        for (id, model) in [(3, 1), (50, 2), (52, 3)] {
            let mut set = PartSet::default();
            set.parts[hair] = Some(part(model, 0));
            sets[id] = Some(set);
        }
        let mut accessory = PartSet::default();
        let mut scouter = part(-1, 0);
        for flags in [physics_flags::ACCESSORY, 0] {
            scouter.physics.push(PhysicsPart {
                model: -1,
                model2: -1,
                texture: 0,
                flags,
                hide_parts: 0,
                hide_mats: 0,
                code: "HUF".into(),
                files: Default::default(),
                bone: None,
                scd: None,
            });
        }
        accessory.parts[hair] = Some(scouter);
        accessory.parts[eyes] = Some(part(9, physics_flags::ACCESSORY));
        sets[55] = Some(accessory);
        let group = |name: &str| {
            Some(PartColors {
                name: name.into(),
                colors: vec![[[0.0; 4]; 4]; 100],
            })
        };
        Bcs {
            part_sets: sets,
            part_colors: vec![group("SKIN_"), group("HAIR_"), group("eye_")],
            ..Bcs::default()
        }
    }

    fn look() -> AvatarLook {
        let mut look = AvatarLook {
            parts: [-1; 10],
            ..AvatarLook::default()
        };
        look.parts[PartType::Hair as usize] = 52;
        look
    }

    #[test]
    fn an_accessory_hangs_from_parts_or_replaces_them() {
        let bcs = bcs();
        let mut look = look();
        let plain = look.part_set(&bcs);
        assert_eq!(plain.iter().count(), 1);
        assert!(plain.part(PartType::Hair).unwrap().physics.is_empty());
        look.accessory = Some(55);
        let set = look.part_set(&bcs);
        let hair = set.part(PartType::Hair).unwrap();
        assert_eq!((hair.model, hair.physics.len()), (3, 1));
        assert_eq!(hair.physics[0].flags, 0);
        assert_eq!(set.part(PartType::FaceEye).unwrap().model, 9);
    }

    #[test]
    fn the_creator_leaves_out_the_first_games_parts() {
        let choices = part_choices(&bcs(), PartType::Hair);
        assert_eq!(choices, [50, 52, 55]);
        assert!(part_choices(&bcs(), PartType::Boots).is_empty());
    }

    #[test]
    fn gold_hair_takes_the_place_of_the_chosen_color() {
        let bcs = bcs();
        let mut look = look();
        look.mixed = [0, 1]
            .map(|group| MixedColor { group, rgb: [9; 3] })
            .to_vec();
        look.colors = [(0, 7), (1, 8), (2, 9)]
            .map(|(group, color)| ColorSelector { group, color })
            .to_vec();
        let own = look.part_set(&bcs);
        let form = |kind| FormLook::new(kind, "HUF").part_set(&bcs, &own, None);
        let gold = form(0);
        assert_eq!(gold.colors, [ColorSelector { group: 0, color: 7 }]);
        assert!(gold.part(PartType::Hair).unwrap().colors.is_empty());
        assert_eq!(gold.mixed.iter().map(|m| m.group).collect::<Vec<_>>(), [0]);
        // Super Saiyan God has colours of its own.
        let god = form(0x1a);
        let [_, hair, eyes] = god.colors[..] else {
            panic!("{:?}", god.colors)
        };
        assert_eq!((hair.group, hair.color), (1, 0xa));
        assert_eq!((eyes.group, eyes.color), (2, 0xb));
        assert!(form(0x0d).colors.is_empty());
        assert_eq!(form(4), own);
    }

    #[test]
    fn forms_that_only_change_colors_have_a_part_set_too() {
        let mut golden = Transformation::new(0x0d, 1, 107, -1);
        mark_own_look(&mut golden, "FRI");
        assert_eq!(golden.part_set(0), Some(OWN_LOOK as u32));
        let mut kaioken = Transformation::new(4, 3, 2, -1);
        mark_own_look(&mut kaioken, "HUM");
        assert_eq!(kaioken.part_set(0), None);
    }

    #[test]
    fn voices_go_by_gender() {
        assert_eq!(voice_code(Race::HumanFemale, 10), "F10");
        assert_eq!(voice_code(Race::Frieza, 0), "M00");
        assert_eq!(Race::from_code("SYF"), Some(Race::SaiyanFemale));
        assert_eq!(Race::SaiyanFemale.chara(), 103);
    }
}

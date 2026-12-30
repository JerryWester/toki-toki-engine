//! What created characters can choose from: parts, colours, clothes, skills and
//! Super Souls, with the game's names. Things of its own cast are not among
//! them, nor those of downloadable content that somebody does not own.

use std::collections::HashMap;
use std::sync::Arc;

use toki_formats::avatar::{CLOTHES_COLOR_GROUP, Race, own_colors, part_choices};
use toki_formats::bcs::{Bcs, PartType};
use toki_formats::camera::{CHARA_MODEL_PATH, CHARA_SPEC_PATH, CharaFiles};
use toki_formats::chara_stats::{
    BATTLE_SETTING_PATH, FIGHTER_LEVEL, LEVEL_PARAM_PATH, SUPER_SOUL_PATH, avatar_chart,
};
use toki_formats::character_rules::{CharacterRules, SKILL_KINDS, is_super_soul, kind_of_slot};
use toki_formats::costume_item::{
    ACCESSORIES, CLOTHES_PARTS, CostumeItem, ItemHead, NAME_PATHS, SKILL_ITEM_PATH, Wardrobe,
    is_open,
};
use toki_formats::excac::{Character, Preset};
use toki_formats::ki_blast::KiBlast;
use toki_formats::msg::MsgFile;
use toki_formats::owned_dlc::OwnedDlc;
use toki_formats::skill::{CUSTOM_SKILL_PATH, CustomSkillFile, SkillFacts, SkillNames};
use toki_formats::soul_text::describe;
use toki_formats::super_soul::SuperSoul;

use toki_render::stat_chart::ChartValues;

use crate::characters::Saved;
use crate::select::{CustomRoster, Details};
use crate::stage_loader::SKILL_ROWS;

/// Something with a name to choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: i32,
    pub name: String,
    /// What it does, in the game's words. [`Catalog::describe_soul`] says it for
    /// Super Souls.
    pub info: String,
    /// Of a skill.
    pub skill: Option<SkillFacts>,
    pub soul: Option<SoulFacts>,
}

/// What the lists tell about a Super Soul besides its effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SoulFacts {
    pub stars: u16,
    /// The ki blasts that it gives instead of the race's.
    pub ki_blast: Option<KiBlast>,
    /// See [`Catalog::limit_burst`].
    pub limit_burst: u16,
}

/// Explain skills, in `data1.cpk`: the start of the texts'
/// names, and the file.
const INFO_PATHS: [(&str, &str); 4] = [
    (
        "spe_skill_eff",
        "data/msg/proper_noun_skill_spa_info_en.msg",
    ),
    ("ult_eff", "data/msg/proper_noun_skill_ult_info_en.msg"),
    (
        "avoid_skill_eff",
        "data/msg/proper_noun_skill_esc_info_en.msg",
    ),
    (
        "met_skill_eff",
        "data/msg/proper_noun_skill_met_info_en.msg",
    ),
];
const SUPER_SOUL_INFO: &str = "data/msg/proper_noun_talisman_info_en.msg";
const LIMIT_BURSTS: &str = "data/msg/proper_noun_talisman_info_olt_en.msg";
const SUPER_SOUL_NAMES: &str = "data/msg/proper_noun_talisman_name_en.msg";

/// What the game's creator starts with, from a table of `DBXV2.exe`
/// (0x1410d6c20, bodies 0x1410d6f20).
struct FirstLook {
    body: u32,
    /// By [`toki_formats::avatar::COLOR_GROUPS`].
    colors: [u16; 9],
    /// The part sets of face, forehead, eyes, nose, ears and hair.
    parts: [i32; 6],
}

const fn first_look(body: u32, colors: [u16; 9], parts: [i32; 6]) -> FirstLook {
    FirstLook {
        body,
        colors,
        parts,
    }
}

/// By race.
const FIRST_LOOKS: [FirstLook; 8] = [
    first_look(
        6,
        [20, 0, 0, 0, 10, 10, 0, 9, 13],
        [86, 128, 132, 62, 50, 107],
    ),
    first_look(
        4,
        [103, 0, 0, 0, 76, 69, 13, 9, 11],
        [50, 142, 142, 90, 50, 167],
    ),
    first_look(
        11,
        [108, 0, 0, 0, 14, 14, 0, 65, 13],
        [80, 62, 64, 62, 56, 135],
    ),
    first_look(
        4,
        [107, 0, 0, 0, 70, 70, 26, 65, 11],
        [118, 118, 119, 66, 58, 150],
    ),
    first_look(7, [58, 41, 12, 0, 0, 0, 0, 9, 0], [60, 60, 68, 50, 53, 54]),
    first_look(
        4,
        [83, 79, 109, 87, 0, 9, 71, 71, 77],
        [118, 85, 90, 118, 50, 101],
    ),
    first_look(
        7,
        [12, 0, 0, 0, 0, 1, 0, 9, 0],
        [117, 115, 115, -1, 68, 102],
    ),
    first_look(
        4,
        [12, 0, 0, 0, 0, 11, 13, 9, 11],
        [80, 135, 139, -1, 90, 125],
    ),
];
/// The Time Patroller clothes of the first race, all four pieces. The others
/// follow it.
const FIRST_CLOTHES: i32 = 235;

/// A skill, and the bits of the races that can have it.
type Skill = (u32, Entry);

pub struct Catalog {
    /// By race.
    bcs: Vec<Option<Arc<Bcs>>>,
    wardrobe: Wardrobe,
    /// The names of clothes, by kind and id.
    clothes: Vec<HashMap<i32, String>>,
    /// In the order of [`SKILL_KINDS`].
    skills: [Vec<Skill>; 4],
    super_souls: Vec<Entry>,
    skill_names: SkillNames,
    /// The game's texts about Super Souls, by their ids.
    soul_texts: HashMap<i32, String>,
    limit_bursts: Option<MsgFile>,
    /// The skills that a race starts with.
    first_skills: Vec<[i16; 9]>,
    /// For the chart: stats of the bodies and levels, its ends, Super Souls.
    chart_files: [Vec<u8>; 4],
    owned: OwnedDlc,
    /// For matches against others.
    pub rules: Arc<CharacterRules>,
}

/// On one line.
fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Catalog {
    /// `read` gives the files of `data.cpk`, `read_text` those of `data1.cpk`.
    pub fn load(
        read: impl Fn(&str) -> Result<Vec<u8>, String>,
        read_text: impl Fn(&str) -> Result<Vec<u8>, String>,
        owned: OwnedDlc,
    ) -> Result<Self, String> {
        let failed = |path: &str| {
            let path = path.to_owned();
            move |e: toki_formats::FormatError| format!("{path}: {e}")
        };
        let models = read(CHARA_MODEL_PATH)?;
        let mut known: HashMap<String, Arc<Bcs>> = HashMap::new();
        let mut bcs = Vec::new();
        for race in Race::ALL {
            let path = CharaFiles::find(&models, race.code()).bcs;
            let found = match known.get(&path) {
                Some(found) => Some(found.clone()),
                None => read(&path)
                    .and_then(|file| Bcs::parse(&file).map_err(failed(&path)))
                    .inspect_err(|e| log::warn!("no {}: {e}", race.code()))
                    .ok()
                    .map(Arc::new),
            };
            if let Some(found) = &found {
                known.insert(path, found.clone());
            }
            bcs.push(found);
        }

        let text = |path: &str| {
            let file = read_text(path).and_then(|b| MsgFile::parse(&b).map_err(failed(path)));
            file.inspect_err(|e| log::warn!("{e}")).ok()
        };
        let wardrobe = Wardrobe::load(|path| read(path).ok()).map_err(|e| e.to_string())?;
        let [clothes_names, accessory_names] = NAME_PATHS.map(text);
        let clothes = (wardrobe.items.iter().enumerate()).map(|(kind, items)| {
            let names = match kind {
                ACCESSORIES => &accessory_names,
                _ => &clothes_names,
            };
            let name = |item: &CostumeItem| {
                let name = names.as_ref().and_then(|names| item.name(names));
                let name = name.map_or_else(|| format!("No. {}", item.id), plain);
                (item.id, name)
            };
            items.iter().map(name).collect()
        });
        let clothes = clothes.collect();

        let infos = INFO_PATHS.map(|(start, path)| (start, text(path)));
        let info = |kind: usize, number: u16, digits: usize| {
            let (start, file) = &infos[kind];
            let name = format!("{start}_{number:0digits$}");
            let found = file.as_ref().and_then(|file| file.get(&name));
            found.map(plain).unwrap_or_default()
        };
        let set = read(CUSTOM_SKILL_PATH)?;
        let set = CustomSkillFile::parse(&set).map_err(failed(CUSTOM_SKILL_PATH))?;
        let items = read(SKILL_ITEM_PATH)?;
        let items = ItemHead::parse_all(&items).map_err(failed(SKILL_ITEM_PATH))?;
        let names = SkillNames::new(SkillNames::PATHS.map(text));
        let mut kinds = SKILL_KINDS.iter().enumerate();
        let skills = std::array::from_fn(|_| {
            let Some((kind, &(slot, item_kind, first))) = kinds.next() else {
                return Vec::new();
            };
            let skill = |item: &ItemHead| {
                let id = first + i32::from(item.id);
                let spec = set.skill(slot, i16::try_from(id).ok()?)?;
                let races = spec.flags & 0xFF;
                let name = plain(names.of_slot(slot, spec)?);
                let info = info(kind, item.info, 4);
                let is_there = !name.is_empty() && races != 0 && is_open(item.key, &owned);
                is_there.then_some((
                    races,
                    Entry {
                        id,
                        name,
                        info,
                        skill: Some(SkillFacts {
                            skill_type: spec.skill_type(),
                            cost: item.cost,
                        }),
                        soul: None,
                    },
                ))
            };
            let items = items.iter().filter(|item| item.kind == item_kind);
            let mut skills: Vec<_> = items.filter_map(skill).collect();
            skills.sort_by(|(_, a), (_, b)| (&a.name, a.id).cmp(&(&b.name, b.id)));
            skills
        });

        let souls = read(SUPER_SOUL_PATH)?;
        let all_souls = ItemHead::parse_all(&souls).map_err(failed(SUPER_SOUL_PATH))?;
        let rules = CharacterRules::new(&set, &items, &all_souls, &wardrobe).with_cast(
            &set,
            read(CHARA_MODEL_PATH)?,
            read(CHARA_SPEC_PATH)?,
        );
        let soul_names = text(SUPER_SOUL_NAMES);
        let soul_infos = text(SUPER_SOUL_INFO);
        let mut soul_texts = HashMap::new();
        let soul = |item: ItemHead| {
            let is_there = is_super_soul(&item, &owned);
            let name = format!("talisman_{:03}", item.text);
            let name = soul_names.as_ref()?.get(&name)?;
            let id = i32::from(item.id);
            let info = soul_infos.as_ref();
            let info = info.and_then(|file| file.get(&format!("talisman_eff_{:03}", item.info)));
            if let Some(info) = info.filter(|_| is_there) {
                soul_texts.insert(id, info.to_owned());
            }
            is_there.then(|| Entry {
                id,
                name: plain(name),
                info: String::new(),
                skill: None,
                soul: Some(SoulFacts {
                    stars: item.stars,
                    ki_blast: item.ki_blast,
                    limit_burst: item.limit_burst,
                }),
            })
        };
        let mut super_souls: Vec<_> = all_souls.into_iter().filter_map(soul).collect();
        super_souls.sort_by(|a, b| (&a.name, a.id).cmp(&(&b.name, b.id)));
        let first_skills = Race::ALL.map(|race| {
            let set = set.set(race.chara(), 0, 0);
            set.map_or([-1; 9], |set| set.skills)
        });
        Ok(Self {
            bcs,
            wardrobe,
            clothes,
            skills,
            super_souls,
            skill_names: names,
            soul_texts,
            limit_bursts: text(LIMIT_BURSTS),
            first_skills: first_skills.into(),
            chart_files: [
                read(CHARA_SPEC_PATH)?,
                read(LEVEL_PARAM_PATH)?,
                read(BATTLE_SETTING_PATH)?,
                souls,
            ],
            owned,
            rules: Arc::new(rules),
        })
    }

    fn bcs(&self, race: Race) -> Option<&Bcs> {
        self.bcs[race as usize].as_deref()
    }

    /// Whether the files of a race are there.
    pub fn has(&self, race: Race) -> bool {
        self.bcs(race).is_some()
    }

    /// The part sets that a part can come from.
    pub fn parts(&self, race: Race, part: PartType) -> Vec<u32> {
        self.bcs(race)
            .map_or(Vec::new(), |bcs| part_choices(bcs, part))
    }

    /// The colours of a group: red, green and blue.
    pub fn colors(&self, race: Race, group: u16) -> Vec<[u8; 3]> {
        let group = self
            .bcs(race)
            .and_then(|bcs| bcs.part_colors.get(usize::from(group))?.as_ref());
        let shown = |colors: &[[f32; 4]; 4]| {
            // Eyes only have the last one, and all others have it too.
            let [r, g, b, _] = colors[3];
            [r, g, b].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
        };
        group.map_or(Vec::new(), |group| group.colors.iter().map(shown).collect())
    }

    /// The clothes (by the kinds of [`Wardrobe::items`]) that fit.
    pub fn clothes(&self, race: Race, kind: usize) -> Vec<Entry> {
        let items = self.wardrobe.items[kind].iter();
        let items = items.filter(|i| i.fits(race) && is_open(i.key, &self.owned));
        let entry = |item: &CostumeItem| Entry {
            id: item.id,
            name: self.clothes_name(kind, item.id),
            info: String::new(),
            skill: None,
            soul: None,
        };
        items.map(entry).collect()
    }

    pub fn clothes_name(&self, kind: usize, id: i32) -> String {
        let name = self.clothes[kind].get(&id);
        name.cloned().unwrap_or_else(|| format!("No. {id}"))
    }

    pub fn skills(&self, race: Race, slot: usize) -> Vec<Entry> {
        let Some(kind) = kind_of_slot(slot) else {
            return Vec::new();
        };
        let skills = self.skills[kind].iter();
        let skills = skills.filter(|(races, _)| races & race.skill_bit() != 0);
        skills.map(|(_, entry)| entry.clone()).collect()
    }

    pub fn super_souls(&self) -> &[Entry] {
        &self.super_souls
    }

    /// What a Super Soul does, worked out from its effects each time. The game's
    /// own text only says whose it is, which the effects do not tell; it is also
    /// what is left if there is an effect that cannot be described.
    pub fn describe_soul(&self, id: i32) -> String {
        let text = self.soul_texts.get(&id).map_or("", String::as_str);
        let skill = |sort, number| Some(plain(self.skill_names.of_sort(sort, number)?));
        let soul = u16::try_from(id).ok();
        let soul = soul.and_then(|id| SuperSoul::parse(&self.chart_files[3], id, |_| None).ok()?);
        let Some(effects) = soul.and_then(|soul| describe(&soul, &skill)) else {
            return text.to_owned();
        };
        match text.lines().next().filter(|line| !line.starts_with('[')) {
            Some(owner) => format!("{owner}\n{effects}"),
            None => effects,
        }
    }

    /// The facts about one of [`Self::super_souls`].
    pub fn soul(&self, id: i32) -> Option<SoulFacts> {
        self.super_souls.iter().find(|soul| soul.id == id)?.soul
    }

    /// What this Limit Burst does, in the game's words.
    pub fn limit_burst(&self, number: u16) -> String {
        let text = (self.limit_bursts.as_ref())
            .and_then(|file| file.get(&format!("talisman_olt_{number:03}")));
        text.map(plain).unwrap_or_default()
    }

    /// The colours that a piece of clothing comes with, and which of the four it
    /// has at all.
    pub fn clothes_colors(&self, race: Race, kind: usize, id: i32) -> ([u16; 4], [bool; 4]) {
        let first = CLOTHES_COLOR_GROUP + 4 * kind as u16;
        let groups = std::array::from_fn(|i| first + i as u16);
        let set = self.wardrobe.item(kind, id).map(|item| item.part_set);
        let set = set.and_then(|set| self.bcs(race)?.part_set(u32::try_from(set).ok()?));
        let part = set.and_then(|set| set.part(CLOTHES_PARTS[kind]));
        let has = |group| part.is_some_and(|p| p.colors.iter().any(|c| c.group == group));
        (own_colors(part, groups), groups.map(has))
    }

    /// Puts on another piece of clothing, in its own colours.
    pub fn wear(&self, race: Race, preset: &mut Preset, kind: usize, id: i32) {
        preset.clothes[kind] = id;
        preset.clothes_colors[kind] = self.clothes_colors(race, kind, id).0;
        preset.clothes_mixed[kind] = [None; 4];
    }

    /// A new character as the game's creator starts with it: the race's own
    /// Time Patroller clothes, face and colours. The skills are those of its
    /// first preset; the game asks for a fighting style instead.
    pub fn fresh(&self, name: &str, race: Race) -> Character {
        let first = &FIRST_LOOKS[race as usize];
        let mut character = Character::new(name, race);
        character.body = first.body;
        character.colors = first.colors;
        for part in PartType::ALL {
            let all = self.parts(race, part);
            let own = first.parts.get(part as usize).copied();
            let is_there = |set: &i32| all.iter().any(|one| *one as i32 == *set);
            let or_first = || all.first().map_or(-1, |set| *set as i32);
            character.parts[part as usize] = own.filter(is_there).unwrap_or_else(or_first);
        }
        let mut preset = Preset {
            skills: self.first_skills[race as usize],
            ..Preset::default()
        };
        for kind in 0..preset.clothes.len() {
            let all = self.clothes(race, kind);
            let suit = FIRST_CLOTHES + race as i32;
            let suit = all.iter().find(|item| item.id == suit).or(all.first());
            if let Some(item) = suit {
                self.wear(race, &mut preset, kind, item.id);
            }
        }
        character.presets = std::array::from_fn(|_| preset.clone());
        character
    }

    /// The colours that a race starts with.
    pub fn first_colors(race: Race) -> [u16; 9] {
        FIRST_LOOKS[race as usize].colors
    }

    /// What the character select shows of a preset.
    pub fn details(&self, character: &Character, preset: &Preset) -> Details {
        let name = |all: &[Skill], id: i32| {
            let found = all.iter().find(|(_, entry)| entry.id == id);
            found.map(|(_, entry)| entry.name.clone())
        };
        let skill = |&slot: &usize| {
            let kind = kind_of_slot(slot)?;
            name(&self.skills[kind], i32::from(preset.skills[slot]))
        };
        let soul = preset.super_soul.map(i32::from);
        let soul = self.super_souls.iter().find(|entry| Some(entry.id) == soul);
        let shown = (SKILL_ROWS.iter().map(skill)).chain([soul.map(|entry| entry.name.clone())]);
        Details {
            // The character has them itself.
            skill_ids: None,
            super_soul: None,
            skills: shown.map(|n| n.unwrap_or_else(|| "---".into())).collect(),
            chart: self.chart(character, preset),
        }
    }

    /// Its stats in that preset.
    pub fn chart(&self, character: &Character, preset: &Preset) -> Option<ChartValues> {
        let chart = avatar_chart(
            self.chart_files.each_ref().map(Vec::as_slice),
            character.race.chara(),
            character.body as i32,
            FIGHTER_LEVEL,
            &self.wardrobe.bonus(character, preset),
            preset.super_soul,
        );
        chart.ok().flatten()
    }

    /// The created characters for the character select.
    /// With `is_unrestricted`, they keep the skills and Super Souls that only the
    /// cast has.
    pub fn roster(&self, characters: &[Saved], is_unrestricted: bool) -> CustomRoster {
        let characters = characters.iter().filter(|c| self.has(c.character.race));
        let characters = characters.map(|c| Arc::new(self.allowed(&c.character, is_unrestricted)));
        CustomRoster::new(characters, |character, preset| {
            self.details(character, preset)
        })
    }

    /// The character without what it can't have here: imported ones can come
    /// with things of downloadable content that somebody does not own.
    pub fn allowed(&self, character: &Character, is_unrestricted: bool) -> Character {
        let mut allowed = character.clone();
        let race = character.race;
        let clothes: Vec<_> = (0..5).map(|kind| self.clothes(race, kind)).collect();
        let skills: Vec<_> = (0..9).map(|slot| self.skills(race, slot)).collect();
        let has = |all: &[Entry], id: i32| all.iter().any(|entry| entry.id == id);
        for preset in &mut allowed.presets {
            for (kind, clothes) in clothes.iter().take(ACCESSORIES).enumerate() {
                if let Some(first) = clothes.first()
                    && !has(clothes, preset.clothes[kind])
                {
                    self.wear(race, preset, kind, first.id);
                }
            }
            preset.accessory = preset
                .accessory
                .filter(|id| has(&clothes[ACCESSORIES], *id));
            let soul = preset.super_soul;
            preset.super_soul = soul.filter(|id| {
                has(&self.super_souls, i32::from(*id))
                    || is_unrestricted && self.rules.is_any_soul(*id)
            });
            for (slot, id) in preset.skills.iter_mut().enumerate() {
                let can_choose = kind_of_slot(slot).is_some();
                let is_fine = has(&skills[slot], i32::from(*id))
                    || is_unrestricted && self.rules.is_any_skill(slot, *id);
                if can_choose && !is_fine {
                    *id = -1;
                }
            }
        }
        allowed
    }
}

#[cfg(test)]
impl Catalog {
    /// One with colours and Super Souls, but without the game's files.
    pub fn of_test() -> Self {
        use toki_formats::bcs::PartColors;
        let shade = |i: usize| [i as f32 * 20.0 / 255.0, 0.2, 0.4, 1.0];
        let group = |i: usize| {
            (!matches!(i, 1..=3)).then(|| PartColors {
                name: ["SKIN_", "", "", "", "HAIR_", "eye_"][i].to_owned(),
                colors: (0..13)
                    .map(|c| match i {
                        5 => [[0.0; 4], [0.0; 4], [0.0; 4], shade(c)],
                        _ => [shade(c); 4],
                    })
                    .collect(),
            })
        };
        let bcs = Bcs {
            part_colors: (0..6).map(group).collect(),
            ..Bcs::default()
        };
        let entry = |(id, name): (usize, &str)| Entry {
            id: id as i32,
            name: name.to_owned(),
            info: String::new(),
            skill: None,
            soul: None,
        };
        // The second one gives bomb ki blasts.
        let soul = |(id, name)| Entry {
            soul: Some(SoulFacts {
                stars: id as u16 + 3,
                ki_blast: KiBlast::of_item(if id == 1 { 3 } else { 0 }),
                limit_burst: 2,
            }),
            ..entry((id, name))
        };
        let names = ["Big Bang", "Bang Again", "I'll Never Lose!", "Never Mind"];
        Self {
            bcs: vec![Some(Arc::new(bcs)); 8],
            wardrobe: Wardrobe::default(),
            clothes: vec![HashMap::new(); 5],
            skills: [
                vec![(!0, entry((3, "Kamehameha"))), (!0, entry((8, "Masenko")))],
                Vec::new(),
                Vec::new(),
                Vec::new(),
            ],
            super_souls: names.into_iter().enumerate().map(soul).collect(),
            first_skills: vec![[-1; 9]; 8],
            skill_names: SkillNames::default(),
            soul_texts: HashMap::from([
                (1, "Somebody's Super Soul\n[Always]\nWrong.".to_owned()),
                (3, "Nobody's Super Soul\n[Always]\nGiven.".to_owned()),
            ]),
            limit_bursts: None,
            chart_files: [Vec::new(), Vec::new(), Vec::new(), super_soul_of_test()],
            owned: OwnedDlc::default(),
            rules: Default::default(),
        }
    }
}

/// Super Soul 1, which always gives 5% to normal attacks.
#[cfg(test)]
fn super_soul_of_test() -> Vec<u8> {
    use toki_formats::super_soul::condition;
    let mut idb = vec![0; 0x10 + 0x310];
    let mut put = |o: usize, v: [u8; 4]| idb[o..o + 4].copy_from_slice(&v);
    put(0, *b"#IDB");
    put(8, 1u32.to_le_bytes());
    put(12, 0x10u32.to_le_bytes());
    put(0x10, 1u32.to_le_bytes());
    let effect = |i: usize| 0x10 + 0x310 - (3 - i) * 0xF0;
    put(effect(0) + 0x04, condition::ALWAYS.to_le_bytes());
    put(effect(0) + 0x08, (-1i32).to_le_bytes());
    put(effect(0) + 0x6C, 0i32.to_le_bytes());
    put(effect(0) + 0x9C, 0.05f32.to_le_bytes());
    put(effect(1), (-1i32).to_le_bytes());
    put(effect(2), (-1i32).to_le_bytes());
    idb
}

#[cfg(test)]
mod tests {
    use toki_formats::character_rules::Breach;

    use super::*;

    #[test]
    fn super_souls_are_described_by_their_effects() {
        let catalog = Catalog::of_test();
        assert_eq!(
            catalog.describe_soul(1),
            "Somebody's Super Soul\n[Always]\nBoosts normal attacks. (5%)"
        );
        // Without its effects, the game's text is all there is.
        assert_eq!(
            catalog.describe_soul(3),
            "Nobody's Super Soul\n[Always]\nGiven."
        );
    }

    /// Whatever the creator offers can go online. Run it with `TOKI_CPK` and
    /// `--ignored`.
    #[test]
    #[ignore = "needs the game files"]
    fn the_creator_offers_only_what_is_allowed_with_the_real_files() {
        let cpk = std::env::var("TOKI_CPK").expect("TOKI_CPK names data.cpk");
        let catalog = crate::stage_loader::load_select_from_cpk(cpk.as_ref()).unwrap();
        let catalog = catalog.catalog.expect("the files for created characters");
        let mut tried = 0;
        for race in Race::ALL {
            let fresh = catalog.fresh("Test", race);
            for preset in 0..fresh.presets.len() {
                assert_eq!(
                    catalog.rules.check(&fresh, preset, false),
                    Ok(()),
                    "{race:?}"
                );
            }
            let mut check = |change: &dyn Fn(&mut Preset)| {
                let mut character = fresh.clone();
                change(&mut character.presets[0]);
                tried += 1;
                catalog.rules.check(&character, 0, false)
            };
            for slot in 0..9 {
                for skill in catalog.skills(race, slot) {
                    let id = skill.id as i16;
                    let result = check(&|preset| {
                        preset.skills = [-1; 9];
                        preset.skills[slot] = id;
                    });
                    assert_eq!(result, Ok(()), "{race:?} {skill:?}");
                }
            }
            for soul in catalog.super_souls() {
                let result = check(&|preset| preset.super_soul = Some(soul.id as u16));
                assert_eq!(result, Ok(()), "{soul:?}");
            }
            for kind in 0..=ACCESSORIES {
                for item in catalog.clothes(race, kind) {
                    let result = check(&|preset| match preset.clothes.get_mut(kind) {
                        Some(clothes) => *clothes = item.id,
                        None => preset.accessory = Some(item.id),
                    });
                    assert_eq!(result, Ok(()), "{race:?} {item:?}");
                }
            }
            // "Ultra Instinct!" is only for the cast.
            let result = check(&|preset| preset.super_soul = Some(151));
            assert_eq!(result, Err(Breach::Item));
        }
        println!("tried {tried}");
    }
}

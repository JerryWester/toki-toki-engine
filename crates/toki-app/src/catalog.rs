//! What created characters can choose from: parts, colours, clothes, skills and
//! Super Souls, with the game's names. Things of its own cast are not among
//! them, nor those of downloadable content that somebody does not own.

use std::collections::HashMap;
use std::sync::Arc;

use toki_formats::avatar::{CLOTHES_COLOR_GROUP, COLOR_GROUPS, Race, own_colors, part_choices};
use toki_formats::bcs::{Bcs, PartType};
use toki_formats::camera::{CHARA_MODEL_PATH, CHARA_SPEC_PATH, CharaFiles};
use toki_formats::chara_stats::{
    BATTLE_SETTING_PATH, FIGHTER_LEVEL, LEVEL_PARAM_PATH, SUPER_SOUL_PATH, avatar_chart,
};
use toki_formats::costume_item::{
    ACCESSORIES, CLOTHES_PARTS, CostumeItem, ItemHead, NAME_PATHS, SKILL_ITEM_PATH, Wardrobe,
    is_open,
};
use toki_formats::excac::{Character, Preset};
use toki_formats::msg::MsgFile;
use toki_formats::owned_dlc::OwnedDlc;
use toki_formats::skill::{AWOKEN_SLOT, CUSTOM_SKILL_PATH, CustomSkillFile, SkillNames};

use toki_render::stat_chart::ChartValues;

use crate::characters::Saved;
use crate::select::{CustomRoster, Details};
use crate::stage_loader::SKILL_ROWS;

/// Something with a name to choose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: i32,
    pub name: String,
    /// What it does, in the game's words.
    pub info: String,
}

/// The first slot of each kind of skill, by the kind of its item, and the first
/// id of that kind.
const SKILL_KINDS: [(usize, u16, i32); 4] = [
    (0, 0, 0),
    (4, 1, 5000),
    (6, 2, 10000),
    (AWOKEN_SLOT, 5, 25000),
];
/// Explain skills and Super Souls, in `data1.cpk`: the start of the texts'
/// names, and the file.
const INFO_PATHS: [(&str, &str); 5] = [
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
    ("talisman_eff", "data/msg/proper_noun_talisman_info_en.msg"),
];
const SUPER_SOUL_NAMES: &str = "data/msg/proper_noun_talisman_name_en.msg";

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
    /// The skills that a race starts with.
    first_skills: Vec<[i16; 9]>,
    /// For the chart: stats of the bodies and levels, its ends, Super Souls.
    chart_files: [Vec<u8>; 4],
    owned: OwnedDlc,
}

/// The game's texts are written for a page with links.
fn plain(text: &str) -> String {
    let text = text.replace("&apos;", "'").replace("&quot;", "\"");
    let text = text.replace("&lt;", "<").replace("&gt;", ">");
    let words: Vec<_> = text.split_whitespace().collect();
    words.join(" ").replace("&amp;", "&")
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
                is_there.then_some((races, Entry { id, name, info }))
            };
            let items = items.iter().filter(|item| item.kind == item_kind);
            let mut skills: Vec<_> = items.filter_map(skill).collect();
            skills.sort_by(|(_, a), (_, b)| (&a.name, a.id).cmp(&(&b.name, b.id)));
            skills
        });

        let souls = read(SUPER_SOUL_PATH)?;
        let all_souls = ItemHead::parse_all(&souls).map_err(failed(SUPER_SOUL_PATH))?;
        let soul_names = text(SUPER_SOUL_NAMES);
        let soul = |item: ItemHead| {
            // Those without a name of their own have the first one's.
            let has_name = item.text != 0 || item.id == 0;
            let is_there = has_name && item.races != 0 && is_open(item.key, &owned);
            let name = format!("talisman_{:03}", item.text);
            let name = soul_names.as_ref()?.get(&name)?;
            is_there.then(|| Entry {
                id: i32::from(item.id),
                name: plain(name),
                info: info(4, item.info, 3),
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
            first_skills: first_skills.into(),
            chart_files: [
                read(CHARA_SPEC_PATH)?,
                read(LEVEL_PARAM_PATH)?,
                read(BATTLE_SETTING_PATH)?,
                souls,
            ],
            owned,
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
            let [r, g, b, _] = colors[0];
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
        };
        items.map(entry).collect()
    }

    pub fn clothes_name(&self, kind: usize, id: i32) -> String {
        let name = self.clothes[kind].get(&id);
        name.cloned().unwrap_or_else(|| format!("No. {id}"))
    }

    fn kind_of_slot(slot: usize) -> Option<usize> {
        match slot {
            0..=3 => Some(0),
            4 | 5 => Some(1),
            6 => Some(2),
            AWOKEN_SLOT => Some(3),
            // The ki blasts belong to the race.
            _ => None,
        }
    }

    pub fn skills(&self, race: Race, slot: usize) -> Vec<Entry> {
        let Some(kind) = Self::kind_of_slot(slot) else {
            return Vec::new();
        };
        let skills = self.skills[kind].iter();
        let skills = skills.filter(|(races, _)| races & race.skill_bit() != 0);
        skills.map(|(_, entry)| entry.clone()).collect()
    }

    pub fn super_souls(&self) -> &[Entry] {
        &self.super_souls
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
    }

    /// A new character: the first of everything.
    pub fn fresh(&self, name: &str, race: Race) -> Character {
        let mut character = Character::new(name, race);
        for part in PartType::ALL {
            let first = self.parts(race, part).first().copied();
            character.parts[part as usize] = first.map_or(-1, |set| set as i32);
        }
        // Its parts say which colours they are meant to have.
        for part in PartType::ALL {
            let set = u32::try_from(character.parts[part as usize]).ok();
            let set = set.and_then(|set| self.bcs(race)?.part_set(set));
            let own = own_colors(set.and_then(|set| set.part(part)), COLOR_GROUPS);
            for (color, own) in character.colors.iter_mut().zip(own) {
                if own != 0 {
                    *color = own;
                }
            }
        }
        let mut preset = Preset {
            skills: self.first_skills[race as usize],
            ..Preset::default()
        };
        for kind in 0..preset.clothes.len() {
            if let Some(first) = self.clothes(race, kind).first() {
                self.wear(race, &mut preset, kind, first.id);
            }
        }
        character.presets = std::array::from_fn(|_| preset.clone());
        character
    }

    /// What the character select shows of a preset.
    pub fn details(&self, character: &Character, preset: &Preset) -> Details {
        let name = |all: &[Skill], id: i32| {
            let found = all.iter().find(|(_, entry)| entry.id == id);
            found.map(|(_, entry)| entry.name.clone())
        };
        let skill = |&slot: &usize| {
            let kind = Self::kind_of_slot(slot)?;
            name(&self.skills[kind], i32::from(preset.skills[slot]))
        };
        let soul = preset.super_soul.map(i32::from);
        let soul = self.super_souls.iter().find(|entry| Some(entry.id) == soul);
        let shown = (SKILL_ROWS.iter().map(skill)).chain([soul.map(|entry| entry.name.clone())]);
        Details {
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
    pub fn roster(&self, characters: &[Saved]) -> CustomRoster {
        let characters = characters.iter().filter(|c| self.has(c.character.race));
        let characters = characters.map(|c| Arc::new(self.allowed(&c.character)));
        CustomRoster::new(characters, |character, preset| {
            self.details(character, preset)
        })
    }

    /// The character without what it can't have here: imported ones can come
    /// with things of downloadable content that somebody does not own.
    pub fn allowed(&self, character: &Character) -> Character {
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
            preset.super_soul = soul.filter(|id| has(&self.super_souls, i32::from(*id)));
            for (slot, id) in preset.skills.iter_mut().enumerate() {
                let can_choose = Self::kind_of_slot(slot).is_some();
                if can_choose && !has(&skills[slot], i32::from(*id)) {
                    *id = -1;
                }
            }
        }
        allowed
    }
}

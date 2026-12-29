//! The menu in which characters are created: everything about one of them on
//! pages beside each other, with the character standing next to them.
//!
//! The game spreads this over its character creator, the lobby's menu and a
//! shop. The pages here use the panels of the options, with the game's words
//! where it has some.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use toki_audio::battle::MenuSound;
use toki_formats::avatar::{BUILDS, COLOR_GROUPS, HEIGHTS, Race, VOICE_COUNT};
use toki_formats::bcs::PartType;
use toki_formats::costume_item::ACCESSORIES;
use toki_formats::excac::{Character, MAX_POINTS, PRESET_COUNT, Preset, QqBang};
use toki_formats::skill::AWOKEN_SLOT;
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{
    Answer, Dialog, Emblem, Kind, Name, Options, PALETTE_COLUMNS, Pushed, Row, Target, Value,
};
use toki_render::stat_chart::ChartValues;
use toki_render::title::CREATE_CHARACTER;
use toki_sim::input::pad;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::catalog::{Catalog, Entry};
use crate::characters::{Characters, Saved};
use crate::pause::{PadInput, Press};
use crate::select::Fighter;

/// The most letters that can be typed.
const LONGEST_NAME: usize = 16;
/// What a pad goes through for each letter.
const PAD_LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 -_.'!";
const TYPING: &str =
    "Type the name. On a controller, up and down change a letter, right adds one, left removes it.";
const NEW_NAME: &str = "New Character";

const PEOPLES: [&str; 5] = ["Earthling", "Saiyan", "Namekian", "Frieza Race", "Majin"];
const GENDERS: [&str; 2] = ["Male", "Female"];

/// The pages of a character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Character,
    Appearance,
    Colors,
    Equipment,
    EquipmentColors,
    Skills,
    Attributes,
}

const TABS: [Tab; 7] = [
    Tab::Character,
    Tab::Appearance,
    Tab::Colors,
    Tab::Equipment,
    Tab::EquipmentColors,
    Tab::Skills,
    Tab::Attributes,
];

impl Tab {
    fn name(self) -> &'static str {
        match self {
            Self::Character => "Character",
            Self::Appearance => "Appearance",
            Self::Colors => "Colors",
            Self::Equipment => "Equipment",
            Self::EquipmentColors => "Equipment Colors",
            Self::Skills => "Skills",
            Self::Attributes => "Attributes",
        }
    }
}

/// What a row changes or does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Name,
    People,
    Gender,
    Voice,
    Copy,
    Delete,
    Height,
    BodyType,
    Part(PartType),
    /// One of [`COLOR_GROUPS`].
    Color(usize),
    Preset,
    CopyPreset,
    /// By the kinds of [`toki_formats::costume_item::Wardrobe::items`].
    Clothes(usize),
    SuperSoul,
    QqBang,
    QqBangBonus(usize),
    /// Kind, and which of its four colours.
    ClothesColor(usize, usize),
    Skill(usize),
    Points(usize),
}

/// One of the things that a row can have.
struct Pick {
    value: i32,
    label: String,
    info: String,
}

impl Pick {
    fn new(value: i32, label: impl Into<String>) -> Self {
        Self {
            value,
            label: label.into(),
            info: String::new(),
        }
    }
}

const NONE: i32 = -1;
const NOTHING: &str = "---";

fn with_nothing(entries: impl IntoIterator<Item = Entry>) -> Vec<Pick> {
    let entries = entries.into_iter().map(|entry| Pick {
        value: entry.id,
        label: entry.name,
        info: entry.info,
    });
    std::iter::once(Pick::new(NONE, NOTHING))
        .chain(entries)
        .collect()
}

/// The five peoples and their genders.
fn race_of(people: usize, is_female: bool) -> Race {
    match (people, is_female) {
        (0, false) => Race::HumanMale,
        (0, true) => Race::HumanFemale,
        (1, false) => Race::SaiyanMale,
        (1, true) => Race::SaiyanFemale,
        (2, _) => Race::Namekian,
        (3, _) => Race::Frieza,
        (_, false) => Race::MajinMale,
        (_, true) => Race::MajinFemale,
    }
}

fn people_of(race: Race) -> usize {
    match race {
        Race::HumanMale | Race::HumanFemale => 0,
        Race::SaiyanMale | Race::SaiyanFemale => 1,
        Race::Namekian => 2,
        Race::Frieza => 3,
        Race::MajinMale | Race::MajinFemale => 4,
    }
}

impl What {
    fn label(self) -> String {
        let text = match self {
            Self::Name => "Name",
            Self::People => "Race",
            Self::Gender => "Gender",
            Self::Voice => "Voice",
            Self::Copy => "Copy This Character",
            Self::Delete => "Delete This Character",
            Self::Height => "Height",
            Self::BodyType => "Body Type",
            Self::Part(part) => match part {
                PartType::Hair => "Head/Hair",
                PartType::FaceForehead => "Eyes",
                PartType::FaceEye => "Pupils",
                PartType::FaceNose => "Nose",
                PartType::FaceEar => "Ears",
                _ => "Mouth/Jaw",
            },
            Self::Color(0) => "Skin Tone",
            Self::Color(i @ 1..=3) => return format!("Skin Tone {}", i + 1),
            Self::Color(4) => "Hair Color",
            Self::Color(5) => "Eye Color",
            Self::Color(i) => return format!("Makeup Color {}", i - 5),
            Self::Preset => "Preset",
            Self::CopyPreset => "Copy to All Presets",
            Self::Clothes(kind) | Self::ClothesColor(kind, 0) => {
                ["Upper Body", "Lower Body", "Hands", "Feet", "Accessory"][kind]
            }
            Self::ClothesColor(kind, i) => {
                return format!("{} {}", Self::Clothes(kind).label(), i + 1);
            }
            Self::SuperSoul => "Super Soul",
            Self::QqBang => "QQ Bang",
            Self::QqBangBonus(i) | Self::Points(i) => {
                let names = match self {
                    Self::Points(_) => POINTS,
                    _ => BONUSES,
                };
                names[i]
            }
            Self::Skill(slot @ 0..=3) => return format!("Super Attack {}", slot + 1),
            Self::Skill(slot @ 4..=5) => return format!("Ultimate Attack {}", slot - 3),
            Self::Skill(6) => "Evasive Skill",
            Self::Skill(_) => "Awoken Skill",
        };
        text.to_owned()
    }

    fn description(self) -> &'static str {
        match self {
            Self::Name => "Select it to type another name.",
            Self::People => "Each race has a body, stats, skills and clothes of its own.",
            Self::Gender => "The genders of a race differ in their stats, voices and clothes.",
            Self::Voice => "Select it to hear the voice.",
            Self::Copy => "Make another character that starts out the same.",
            Self::Delete => "Remove the character for good.",
            Self::Height | Self::BodyType => "The body also changes health, speed and strength.",
            Self::Part(_) => "Select it to see all types.",
            Self::Color(_) => "Select it to see all colors.",
            Self::Preset => "A character has eight sets of equipment and skills.",
            Self::CopyPreset => "Give all presets the equipment, colors and skills of this one.",
            Self::Clothes(_) => "Changes the stats, unless a QQ Bang is equipped.",
            Self::SuperSoul => "Has an effect of its own in battle.",
            Self::QqBang => "Its bonuses take the place of those of the clothes.",
            Self::QqBangBonus(_) => "From -5 to +5.",
            Self::ClothesColor(..) => "Press X for the color that the piece comes with.",
            Self::Skill(_) => "Select it to see all skills that this race can learn.",
            Self::Points(i) => POINTS_INFO[i],
        }
    }

    /// Whether the camera goes near the face.
    fn is_on_face(self) -> bool {
        matches!(self, Self::Part(_) | Self::Color(4..=8))
    }
}

const POINTS: [&str; 6] = [
    "Max Health",
    "Max Ki",
    "Basic Attacks",
    "Strike Supers",
    "Ki Blast Supers",
    "Max Stamina",
];
/// The page has them in the order of the chart, clockwise.
const POINTS_ORDER: [usize; 6] = [0, 1, 5, 2, 3, 4];
/// What the game says of them.
const POINTS_INFO: [&str; 6] = [
    "Boost maximum health.",
    "Boost maximum Ki.",
    "Boost strength of regular attacks and ki blasts.",
    "Boost strength of strike Super Attacks, Ultimate Attacks, and Evasive Skills.",
    "Boost strength of ki blast Super Attacks, Ultimate Attacks, and Evasive Skills.",
    "Boost maximum Stamina.",
];
/// All attribute points of a character of level 199, which everybody has here
/// (`FIGHTER_LEVEL`). Lower levels have fewer, by a curve of the game's.
const ALL_POINTS: i32 = 600;

/// The points that are not given out yet. An imported character can have more
/// than there are.
fn points_left(character: &Character) -> i32 {
    (ALL_POINTS - character.points.iter().sum::<i32>()).max(0)
}
const BONUSES: [&str; 6] = [
    "QQ Bang: Health",
    "QQ Bang: Ki",
    "QQ Bang: Stamina",
    "QQ Bang: Basic Attacks",
    "QQ Bang: Strike Supers",
    "QQ Bang: Ki Blast Supers",
];

/// The parts of the page with the appearance, in its order.
const FACE: [PartType; 6] = [
    PartType::Hair,
    PartType::FaceForehead,
    PartType::FaceEye,
    PartType::FaceNose,
    PartType::FaceBase,
    PartType::FaceEar,
];

/// The character that is open.
struct Open {
    /// Its file, if it has one yet.
    path: Option<PathBuf>,
    character: Character,
    /// As it was opened or saved.
    before: Character,
    /// What it was in other races, in case the player goes back.
    others: HashMap<Race, Character>,
    preset: usize,
    tab: usize,
    /// The selected row of each page, and the first in view.
    rows: [(usize, usize); TABS.len()],
    typed: Option<String>,
    /// The open list of what a row can have.
    list: Option<List>,
}

struct List {
    what: What,
    picks: Vec<Pick>,
    selected: usize,
    first: usize,
    /// The character without the choice, and the preset that was open.
    before: (Box<Character>, usize),
}

/// A question over the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Question {
    Save,
    Delete,
}

impl Question {
    fn text(self) -> &'static str {
        match self {
            Self::Save => "Save changes and return?",
            Self::Delete => "Delete this character for good?",
        }
    }
}

/// The menu while it is open.
pub struct Creator {
    catalog: Arc<Catalog>,
    folder: Characters,
    all: Vec<Saved>,
    /// The selected row and the first in view of the list of characters. The
    /// first row makes a new one.
    selected: usize,
    first: usize,
    open: Option<Open>,
    question: Option<(Question, Answer)>,
    pushed: Option<Pushed>,
    problem: Option<&'static str>,
    sounds: Vec<MenuSound>,
    voice: Option<(Race, u8)>,
    /// Who stands beside the menu.
    shown: Option<Fighter>,
    is_done: bool,
}

const NOT_SAVED: &str = "The file could not be written. The log says why.";

impl Creator {
    pub fn new(catalog: Arc<Catalog>, folder: Characters) -> Self {
        let mut creator = Self {
            all: folder.load(),
            catalog,
            folder,
            selected: 0,
            first: 0,
            open: None,
            question: None,
            pushed: None,
            problem: None,
            sounds: Vec::new(),
            voice: None,
            shown: None,
            is_done: false,
        };
        creator.selected = usize::from(!creator.all.is_empty());
        creator.show();
        creator
    }

    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    /// A voice to hear.
    pub fn take_voice(&mut self) -> Option<(Race, u8)> {
        self.voice.take()
    }

    pub fn is_typing(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.typed.is_some())
    }

    /// Whether the player went back from the first page.
    pub fn is_done(&self) -> bool {
        self.is_done
    }

    /// Who stands beside the menu.
    pub fn fighter(&self) -> Option<&Fighter> {
        self.shown.as_ref()
    }

    /// Whether the camera shows the face from near.
    pub fn is_on_face(&self) -> bool {
        self.open.as_ref().is_some_and(|open| match &open.list {
            Some(list) => list.what.is_on_face(),
            None => self.what(open).is_on_face(),
        })
    }

    /// A file was dropped on the window.
    pub fn import(&mut self, path: &std::path::Path) {
        if self.open.is_some() {
            return;
        }
        match self.folder.import(path) {
            Ok(saved) => {
                self.reload(Some(&saved.path));
                self.sounds.push(MenuSound::Confirm);
            }
            Err(e) => {
                log::warn!("{e}");
                self.problem = Some("That file is not a character of the save editor (.excac).");
            }
        }
    }

    /// Reads the files again and selects this one.
    fn reload(&mut self, path: Option<&std::path::Path>) {
        self.all = self.folder.load();
        let found = path.and_then(|path| self.all.iter().position(|s| s.path == path));
        let row = found.map_or(self.selected, |i| i + 1);
        self.selected = row.min(self.all.len());
        self.first = Kind::List.first_shown(self.first, self.selected, self.all.len() + 1);
        self.show();
    }

    /// Notes who stands beside the menu now.
    fn show(&mut self) {
        let saved = self.selected.checked_sub(1).and_then(|i| self.all.get(i));
        let (character, preset) = match &self.open {
            Some(open) => (&open.character, open.preset),
            None => match saved {
                Some(saved) => (&saved.character, 0),
                None => {
                    self.shown = None;
                    return;
                }
            },
        };
        // What can't be seen does not matter: it would only load again.
        let mut looks = character.clone();
        looks.name.clear();
        looks.voice = 0;
        looks.points = [0; 6];
        let worn = Preset {
            super_soul: None,
            qq_bang: None,
            skills: [-1; 9],
            ..looks.presets[preset].clone()
        };
        looks.presets = Default::default();
        looks.presets[0] = worn;
        let fighter = Fighter::created(Arc::new(looks), 0);
        if self.shown.as_ref() != Some(&fighter) {
            self.shown = Some(fighter);
        }
    }

    /// The rows of the open page.
    fn rows(&self, open: &Open) -> Vec<What> {
        let race = open.character.race;
        let preset = &open.character.presets[open.preset];
        match TABS[open.tab] {
            Tab::Character => {
                let mut rows = vec![What::Name, What::People, What::Gender, What::Voice];
                if open.path.is_some() {
                    rows.extend([What::Copy, What::Delete]);
                }
                if matches!(race, Race::Namekian | Race::Frieza) {
                    rows.retain(|what| *what != What::Gender);
                }
                rows
            }
            Tab::Appearance => {
                let parts = FACE.into_iter();
                let parts = parts.filter(|part| self.catalog.parts(race, *part).len() > 1);
                [What::Height, What::BodyType]
                    .into_iter()
                    .chain(parts.map(What::Part))
                    .collect()
            }
            Tab::Colors => {
                let has = |i: &usize| match i {
                    0..=3 => *i < race.skin_colors(),
                    4 => race.has_hair_color(),
                    _ => !self.catalog.colors(race, COLOR_GROUPS[*i]).is_empty(),
                };
                let colors = 0..COLOR_GROUPS.len();
                colors.filter(has).map(What::Color).collect()
            }
            Tab::Equipment => {
                let mut rows = vec![What::Preset];
                rows.extend((0..=ACCESSORIES).map(What::Clothes));
                rows.extend([What::SuperSoul, What::QqBang]);
                if preset.qq_bang.is_some() {
                    rows.extend((0..BONUSES.len()).map(What::QqBangBonus));
                }
                rows.push(What::CopyPreset);
                rows
            }
            Tab::EquipmentColors => {
                let mut rows = vec![What::Preset];
                for (kind, id) in preset.clothes.into_iter().enumerate() {
                    let (_, has) = self.catalog.clothes_colors(race, kind, id);
                    let has = (0..4).filter(|i| has[*i]);
                    rows.extend(has.map(|i| What::ClothesColor(kind, i)));
                }
                rows
            }
            Tab::Skills => {
                let mut rows = vec![What::Preset];
                rows.extend((0..=6).chain([AWOKEN_SLOT]).map(What::Skill));
                rows
            }
            Tab::Attributes => POINTS_ORDER.map(What::Points).to_vec(),
        }
    }

    /// What the selected row changes.
    fn what(&self, open: &Open) -> What {
        let rows = self.rows(open);
        rows[open.rows[open.tab].0.min(rows.len() - 1)]
    }

    /// The colours that a row can have.
    fn colors(&self, open: &Open, what: What) -> Vec<[u8; 3]> {
        let group = match what {
            What::Color(i) => COLOR_GROUPS[i],
            What::ClothesColor(kind, i) => {
                toki_formats::avatar::CLOTHES_COLOR_GROUP + (4 * kind + i) as u16
            }
            _ => return Vec::new(),
        };
        self.catalog.colors(open.character.race, group)
    }

    /// What else a row can have.
    fn picks(&self, open: &Open, what: What) -> Vec<Pick> {
        let race = open.character.race;
        let numbered = |count: u32, name: &str| -> Vec<Pick> {
            let pick = |i| Pick::new(i as i32, format!("{name} {}", i + 1));
            (0..count).map(pick).collect()
        };
        let named = |names: &[&str]| -> Vec<Pick> {
            let names = names.iter().enumerate();
            names.map(|(i, name)| Pick::new(i as i32, *name)).collect()
        };
        match what {
            What::People => {
                let mut all = named(&PEOPLES);
                all.retain(|pick| self.catalog.has(race_of(pick.value as usize, false)));
                all
            }
            What::Gender => named(&GENDERS),
            What::Voice => numbered(u32::from(VOICE_COUNT), "Voice"),
            What::Height => numbered(HEIGHTS, "Height"),
            What::BodyType => numbered(BUILDS, "Body Type"),
            What::Part(part) => {
                let sets = self.catalog.parts(race, part).into_iter().enumerate();
                let pick = |(i, set)| Pick::new(set as i32, format!("Type {}", i + 1));
                sets.map(pick).collect()
            }
            What::Color(_) | What::ClothesColor(..) => {
                let count = self.colors(open, what).len() as i32;
                (0..count).map(|i| Pick::new(i, "")).collect()
            }
            What::Preset => numbered(PRESET_COUNT as u32, "Preset"),
            What::Clothes(ACCESSORIES) => with_nothing(self.catalog.clothes(race, ACCESSORIES)),
            What::Clothes(kind) => {
                let mut all = with_nothing(self.catalog.clothes(race, kind));
                all.remove(0);
                all
            }
            What::SuperSoul => with_nothing(self.catalog.super_souls().iter().cloned()),
            What::QqBang => named(&["None", "Equipped"]),
            What::QqBangBonus(_) => (-5..=5)
                .map(|i| Pick::new(i, format!("{i:+}").replace("+0", "0")))
                .collect(),
            What::Skill(slot) => with_nothing(self.catalog.skills(race, slot)),
            What::Points(i) => (0..=(open.character.points[i] + points_left(&open.character))
                .min(MAX_POINTS))
                .map(|i| Pick::new(i, i.to_string()))
                .collect(),
            What::Name | What::Copy | What::Delete | What::CopyPreset => Vec::new(),
        }
    }

    /// What a row has now.
    fn now(open: &Open, what: What) -> i32 {
        Self::get(&open.character, open.preset, what)
    }

    fn get(c: &Character, at: usize, what: What) -> i32 {
        let preset = &c.presets[at];
        match what {
            What::People => people_of(c.race) as i32,
            What::Gender => i32::from(c.race.is_female()),
            What::Voice => i32::from(c.voice),
            What::Height => (c.body / BUILDS) as i32,
            What::BodyType => (c.body % BUILDS) as i32,
            What::Part(part) => c.parts[part as usize],
            What::Color(i) => i32::from(c.colors[i]),
            What::Preset => at as i32,
            What::Clothes(ACCESSORIES) => preset.accessory.unwrap_or(NONE),
            What::Clothes(kind) => preset.clothes[kind],
            What::SuperSoul => preset.super_soul.map_or(NONE, i32::from),
            What::QqBang => i32::from(preset.qq_bang.is_some()),
            What::QqBangBonus(i) => preset.qq_bang.map_or(0, |bang| i32::from(bang.0[i])),
            What::ClothesColor(kind, i) => i32::from(preset.clothes_colors[kind][i]),
            What::Skill(slot) => i32::from(preset.skills[slot]),
            What::Points(i) => c.points[i],
            What::Name | What::Copy | What::Delete | What::CopyPreset => 0,
        }
    }

    fn set(&mut self, what: What, value: i32) {
        let catalog = self.catalog.clone();
        let Some(open) = &mut self.open else {
            return;
        };
        let c = &mut open.character;
        let race = c.race;
        let preset = &mut c.presets[open.preset];
        match what {
            What::People | What::Gender => {
                let (people, is_female) = match what {
                    What::People => (value as usize, race.is_female()),
                    _ => (people_of(race), value == 1),
                };
                let new = race_of(people, is_female);
                if new == race {
                    return;
                }
                let next = open.others.get(&new).cloned();
                let next = next.unwrap_or_else(|| catalog.fresh("", new));
                let old = std::mem::replace(c, next);
                c.name.clone_from(&old.name);
                c.voice = old.voice;
                c.points = old.points;
                c.level = old.level;
                open.others.insert(race, old);
            }
            What::Voice => c.voice = value as u8,
            What::Height => c.body = value as u32 * BUILDS + c.body % BUILDS,
            What::BodyType => c.body = c.body / BUILDS * BUILDS + value as u32,
            What::Part(part) => c.parts[part as usize] = value,
            What::Color(i) => c.colors[i] = value as u16,
            What::Preset => open.preset = value as usize,
            What::Clothes(ACCESSORIES) => preset.accessory = Some(value).filter(|id| *id >= 0),
            What::Clothes(kind) => {
                if preset.clothes[kind] != value {
                    catalog.wear(race, preset, kind, value);
                }
            }
            What::SuperSoul => preset.super_soul = u16::try_from(value).ok(),
            What::QqBang => {
                let old = preset.qq_bang.unwrap_or_default();
                preset.qq_bang = (value == 1).then_some(old);
            }
            What::QqBangBonus(i) => {
                let mut bang = preset.qq_bang.unwrap_or(QqBang([0; 6]));
                bang.0[i] = value as i8;
                preset.qq_bang = Some(bang);
            }
            What::ClothesColor(kind, i) => preset.clothes_colors[kind][i] = value as u16,
            What::Skill(slot) => {
                let id = value as i16;
                // A skill can be in one place only: they change places.
                let same = Self::slots_like(slot).find(|s| *s != slot && preset.skills[*s] == id);
                if let Some(other) = same.filter(|_| id >= 0) {
                    preset.skills[other] = preset.skills[slot];
                }
                preset.skills[slot] = id;
            }
            What::Points(i) => c.points[i] = value.clamp(0, MAX_POINTS),
            What::Name | What::Copy | What::Delete | What::CopyPreset => {}
        }
    }

    /// The slots that take the same skills as this one.
    fn slots_like(slot: usize) -> std::ops::Range<usize> {
        match slot {
            0..=3 => 0..4,
            4 | 5 => 4..6,
            _ => slot..slot + 1,
        }
    }

    fn value(&self, open: &Open, what: What) -> Value {
        let now = Self::now(open, what);
        match what {
            What::Name => match &open.typed {
                Some(typed) => Value::Text(format!("{typed}_")),
                None => Value::Text(open.character.name.clone()),
            },
            What::Copy | What::Delete | What::CopyPreset => Value::None,
            What::Color(_) | What::ClothesColor(..) => {
                let colors = self.colors(open, what);
                Value::Color(colors.get(now as usize).copied().unwrap_or_default())
            }
            _ => {
                let picks = self.picks(open, what);
                let label = picks.into_iter().find(|pick| pick.value == now);
                let label = label.map_or_else(|| self.other_name(what, now), |pick| pick.label);
                Value::Choice(label.into())
            }
        }
    }

    /// What an imported character has that could not be chosen here.
    fn other_name(&self, what: What, value: i32) -> String {
        match what {
            What::Clothes(kind) => self.catalog.clothes_name(kind, value),
            What::Part(_) => format!("Type No. {value}"),
            _ => format!("No. {value}"),
        }
    }

    fn page(&self) -> Options {
        let dialog = self.question.map(|(question, answer)| Dialog {
            text: question.text(),
            answer: Some(answer),
            is_waiting: false,
        });
        let base = Options {
            kind: Kind::List,
            title: Some(CREATE_CHARACTER),
            emblem: Some(Emblem::KanjiMartial),
            subtitle: "Created Characters".into(),
            tab: None,
            rows: Vec::new(),
            selected: self.selected,
            first: self.first,
            description: "".into(),
            hints: vec![Hint::Confirm, Hint::Return],
            pushed: self.pushed,
            dialog,
            chart: self.chart(),
        };
        let row = |label: String, value| Row {
            label,
            value,
            is_on: true,
        };
        let Some(open) = &self.open else {
            let names = self.all.iter().map(|saved| saved.character.name.clone());
            let names = names.map(|name| match name.is_empty() {
                true => NOTHING.to_owned(),
                false => name,
            });
            let rows = std::iter::once("Create New Character".to_owned()).chain(names);
            let description = match self.selected {
                0 => "Characters of the Save Editor (.excac) can be dropped on this window.",
                _ => "Select it to change the character.",
            };
            return Options {
                rows: rows.map(|name| row(name, Value::None)).collect(),
                description: self.problem.unwrap_or(description).into(),
                ..base
            };
        };
        if let Some(list) = &open.list {
            let colors = self.colors(open, list.what);
            let picked = &list.picks[list.selected];
            let info = match picked.info.is_empty() {
                true => Name::from(list.what.description()),
                false => picked.info.clone().into(),
            };
            let page = Options {
                subtitle: list.what.label().into(),
                selected: list.selected,
                first: list.first,
                description: info,
                ..base
            };
            if !colors.is_empty() {
                let color = |color| row(String::new(), Value::Color(color));
                return Options {
                    kind: Kind::Palette,
                    rows: colors.into_iter().map(color).collect(),
                    description: "The character shows the selected color.".into(),
                    ..page
                };
            }
            let before = Self::get(&list.before.0, list.before.1, list.what);
            let rows = list.picks.iter().map(|pick| {
                let is_worn = pick.value == before;
                row(pick.label.clone(), Value::Check(is_worn))
            });
            return Options {
                rows: rows.collect(),
                ..page
            };
        }
        let what = self.what(open);
        let rows = self.rows(open).into_iter();
        let mut hints = vec![Hint::Confirm];
        if !self.is_typing() {
            if self.default_of(open, what).is_some() {
                hints.push(Hint::Default);
            }
            hints.push(Hint::Return);
        }
        Options {
            kind: Kind::Creator,
            subtitle: match open.character.name.as_str() {
                "" => NOTHING.into(),
                name => name.to_owned().into(),
            },
            tab: Some(match TABS[open.tab] {
                Tab::Attributes => {
                    let left = points_left(&open.character);
                    format!("Attribute Points: {left}").into()
                }
                tab => tab.name().into(),
            }),
            rows: rows
                .map(|what| row(what.label(), self.value(open, what)))
                .collect(),
            selected: open.rows[open.tab].0,
            first: open.rows[open.tab].1,
            description: match self.is_typing() {
                true => TYPING.into(),
                false => match self.problem {
                    Some(problem) => problem.into(),
                    None => self.explain(open, what),
                },
            },
            hints,
            ..base
        }
    }

    /// The stats, while a page is open that changes them.
    fn chart(&self) -> Option<ChartValues> {
        let open = self.open.as_ref()?;
        let is_shown = matches!(TABS[open.tab], Tab::Attributes | Tab::Equipment);
        let preset = &open.character.presets[open.preset];
        is_shown.then(|| self.catalog.chart(&open.character, preset))?
    }

    /// The line under the page: what a skill or a Super Soul does, or what the
    /// row is for.
    fn explain(&self, open: &Open, what: What) -> Name {
        if matches!(what, What::Skill(_) | What::SuperSoul) {
            let now = Self::now(open, what);
            let picks = self.picks(open, what);
            let picked = picks.into_iter().find(|pick| pick.value == now);
            if let Some(pick) = picked.filter(|pick| !pick.info.is_empty()) {
                return pick.info.into();
            }
        }
        what.description().into()
    }

    pub fn view(&self) -> MenuPage {
        MenuPage::Options(self.page())
    }

    pub fn press_key(&mut self, code: KeyCode, repeat: bool, text: Option<&str>) {
        if self.is_typing() {
            let press = match code {
                KeyCode::ArrowUp => Press::Up,
                KeyCode::ArrowDown => Press::Down,
                KeyCode::ArrowLeft | KeyCode::Backspace => Press::Left,
                KeyCode::ArrowRight => Press::Right,
                KeyCode::Enter | KeyCode::NumpadEnter if !repeat => Press::Confirm,
                KeyCode::Escape if !repeat => Press::Back,
                _ => {
                    self.type_text(text.unwrap_or_default());
                    return;
                }
            };
            self.type_press(press);
            return;
        }
        match code {
            KeyCode::KeyQ | KeyCode::PageUp => self.turn_page(-1),
            KeyCode::KeyE | KeyCode::PageDown => self.turn_page(1),
            _ => {
                if let Some(press) = Press::of_key(code, repeat) {
                    self.press(press);
                }
            }
        }
    }

    pub fn press_pad(&mut self, input: PadInput) {
        for press in input.presses() {
            self.press(press);
        }
        for (button, by) in [(pad::LB, -1), (pad::RB, 1)] {
            if input.pressed & button != 0 {
                self.turn_page(by);
            }
        }
    }

    fn type_text(&mut self, text: &str) {
        let typed = self.open.as_mut().and_then(|open| open.typed.as_mut());
        if let Some(typed) = typed {
            let room = LONGEST_NAME.saturating_sub(typed.chars().count());
            typed.extend(text.chars().filter(|c| !c.is_control()).take(room));
        }
    }

    /// A press while the name is typed.
    fn type_press(&mut self, press: Press) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(typed) = &mut open.typed else {
            return;
        };
        let mut turn = |by: i32| {
            let all = PAD_LETTERS.len() as i32;
            let last = typed.pop().and_then(|c| PAD_LETTERS.find(c));
            let next = last.map_or(0, |at| (at as i32 + by).rem_euclid(all));
            typed.extend(PAD_LETTERS.chars().nth(next as usize));
        };
        match press {
            Press::Up => turn(1),
            Press::Down => turn(-1),
            Press::Left => {
                typed.pop();
            }
            Press::Right => self.type_text("A"),
            Press::Confirm => {
                let name = typed.trim().to_owned();
                open.typed = None;
                if !name.is_empty() {
                    open.character.name = name;
                }
                self.sounds.push(MenuSound::Confirm);
            }
            Press::Back => {
                open.typed = None;
                self.sounds.push(MenuSound::Cancel);
            }
            Press::Default | Press::Clear => {}
        }
    }

    pub fn press(&mut self, press: Press) {
        self.problem = None;
        if let Some((question, answer)) = self.question {
            self.press_answer(question, answer, press);
        } else if self.is_typing() {
            self.type_press(press);
        } else if self.open.as_ref().is_some_and(|open| open.list.is_some()) {
            self.press_in_list(press);
        } else if self.open.is_some() {
            self.press_in_page(press);
        } else {
            self.press_in_all(press);
        }
        self.show();
    }

    fn press_answer(&mut self, question: Question, answer: Answer, press: Press) {
        let other = match answer {
            Answer::Yes => Answer::No,
            Answer::No => Answer::Yes,
        };
        match press {
            Press::Up | Press::Down | Press::Left | Press::Right => {
                self.question = Some((question, other));
                self.sounds.push(MenuSound::Move);
            }
            Press::Back => {
                self.question = None;
                self.sounds.push(MenuSound::Cancel);
            }
            Press::Confirm => {
                self.question = None;
                self.sounds.push(MenuSound::Confirm);
                self.answer(question, answer == Answer::Yes);
            }
            Press::Default | Press::Clear => {}
        }
    }

    fn answer(&mut self, question: Question, is_yes: bool) {
        match question {
            Question::Save if is_yes => {
                if self.save() {
                    self.close();
                }
            }
            Question::Save => self.close(),
            Question::Delete if is_yes => {
                if let Some(path) = self.open.take().and_then(|open| open.path) {
                    self.folder.delete(&path);
                }
                self.reload(None);
            }
            Question::Delete => {}
        }
    }

    /// Back to the list of characters.
    fn close(&mut self) {
        let path = self.open.take().and_then(|open| open.path);
        self.reload(path.as_deref());
    }

    fn save(&mut self) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        match self.folder.save(open.path.as_deref(), &open.character) {
            Ok(path) => {
                open.path = Some(path);
                open.before = open.character.clone();
                true
            }
            Err(e) => {
                log::warn!("{e}");
                self.problem = Some(NOT_SAVED);
                false
            }
        }
    }

    /// Around the ends of a list of `count`.
    fn stepped(at: usize, by: i32, count: usize) -> usize {
        (at as i32 + by).rem_euclid(count.max(1) as i32) as usize
    }

    fn press_in_all(&mut self, press: Press) {
        let count = self.all.len() + 1;
        match press {
            Press::Up | Press::Down => {
                let by = if press == Press::Up { -1 } else { 1 };
                self.selected = Self::stepped(self.selected, by, count);
                self.first = Kind::List.first_shown(self.first, self.selected, count);
                self.sounds.push(MenuSound::Move);
            }
            Press::Confirm => {
                let saved = self.selected.checked_sub(1).map(|i| self.all[i].clone());
                let (path, character) = match saved {
                    Some(saved) => (Some(saved.path), saved.character),
                    None => (None, self.catalog.fresh(NEW_NAME, Race::HumanMale)),
                };
                self.open_character(path, character);
                self.sounds.push(MenuSound::Confirm);
            }
            Press::Back => {
                self.is_done = true;
                self.sounds.push(MenuSound::Cancel);
            }
            _ => {}
        }
    }

    fn open_character(&mut self, path: Option<PathBuf>, character: Character) {
        self.pushed = None;
        self.open = Some(Open {
            path,
            before: character.clone(),
            character,
            others: HashMap::new(),
            preset: 0,
            tab: 0,
            rows: Default::default(),
            typed: None,
            list: None,
        });
    }

    /// Goes to the page before or after the open one.
    fn turn_page(&mut self, by: i32) {
        if self.question.is_some() || self.is_typing() {
            return;
        }
        if let Some(open) = &mut self.open
            && open.list.is_none()
        {
            open.tab = Self::stepped(open.tab, by, TABS.len());
            self.pushed = None;
            self.problem = None;
            self.sounds.push(MenuSound::Move);
            self.keep_in_view();
        }
    }

    /// The rows of a page can become fewer or more.
    fn keep_in_view(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        let count = self.rows(open).len();
        if let Some(open) = &mut self.open {
            let (row, first) = &mut open.rows[open.tab];
            *row = (*row).min(count - 1);
            *first = Kind::Creator.first_shown(*first, *row, count);
        }
    }

    fn select_row(&mut self, row: usize) {
        if let Some(open) = &mut self.open {
            open.rows[open.tab].0 = row;
        }
        self.keep_in_view();
    }

    fn press_in_page(&mut self, press: Press) {
        let Some(open) = &self.open else {
            return;
        };
        let what = self.what(open);
        let (count, row) = (self.rows(open).len(), open.rows[open.tab].0);
        match press {
            Press::Up | Press::Down => {
                let by = if press == Press::Up { -1 } else { 1 };
                self.select_row(Self::stepped(row, by, count));
                self.sounds.push(MenuSound::Move);
            }
            Press::Left => self.change(what, -1),
            Press::Right => self.change(what, 1),
            Press::Confirm => self.confirm(what),
            Press::Back => match open.character == open.before && open.path.is_some() {
                true => {
                    self.sounds.push(MenuSound::Cancel);
                    self.close();
                }
                false => {
                    self.sounds.push(MenuSound::Confirm);
                    self.question = Some((Question::Save, Answer::Yes));
                }
            },
            Press::Default => {
                if let Some(value) = self.default_of(open, what) {
                    self.set(what, value);
                    self.sounds.push(MenuSound::Confirm);
                }
            }
            Press::Clear => {}
        }
        self.keep_in_view();
    }

    /// What the X button sets a row to.
    fn default_of(&self, open: &Open, what: What) -> Option<i32> {
        match what {
            What::ClothesColor(kind, i) => {
                let c = &open.character;
                let id = c.presets[open.preset].clothes[kind];
                let (own, _) = self.catalog.clothes_colors(c.race, kind, id);
                Some(i32::from(own[i]))
            }
            What::Points(_) | What::QqBangBonus(_) => Some(0),
            What::Clothes(ACCESSORIES) | What::SuperSoul | What::Skill(_) => Some(NONE),
            _ => None,
        }
    }

    /// The next value of a row, around the ends.
    fn change(&mut self, what: What, by: i32) {
        let Some(open) = &self.open else {
            return;
        };
        let picks = self.picks(open, what);
        if picks.is_empty() {
            return;
        }
        let now = Self::now(open, what);
        let row = open.rows[open.tab].0;
        let next = match picks.iter().position(|pick| pick.value == now) {
            // Holding the button should not go from none to all.
            Some(at) if matches!(what, What::Points(_)) => {
                at.saturating_add_signed(by as isize).min(picks.len() - 1)
            }
            Some(at) => Self::stepped(at, by, picks.len()),
            None => 0,
        };
        self.set(what, picks[next].value);
        self.pushed = Some(Pushed {
            row,
            is_after: by > 0,
            count: self.pushed.map_or(0, |last| last.count.wrapping_add(1)),
        });
        self.sounds.push(MenuSound::Move);
    }

    fn confirm(&mut self, what: What) {
        match what {
            What::Voice => {
                if let Some(open) = &self.open {
                    self.voice = Some((open.character.race, open.character.voice));
                }
                return;
            }
            What::Name => {
                if let Some(open) = &mut self.open {
                    let is_new = open.character.name == NEW_NAME;
                    let name = open.character.name.clone();
                    open.typed = Some(if is_new { String::new() } else { name });
                }
            }
            What::Copy => {
                if !self.save() {
                    return;
                }
                if let Some(open) = &mut self.open {
                    open.path = None;
                    // The same name twice would be hard to tell apart.
                    let name: String = open.character.name.chars().take(LONGEST_NAME - 2).collect();
                    open.character.name = format!("{name} 2");
                }
            }
            What::Delete => self.question = Some((Question::Delete, Answer::No)),
            What::CopyPreset => {
                if let Some(open) = &mut self.open {
                    let preset = open.character.presets[open.preset].clone();
                    open.character.presets = std::array::from_fn(|_| preset.clone());
                }
            }
            _ => self.open_list(what),
        }
        self.sounds.push(MenuSound::Confirm);
    }

    fn open_list(&mut self, what: What) {
        let Some(open) = &self.open else {
            return;
        };
        let picks = self.picks(open, what);
        let now = Self::now(open, what);
        let selected = picks.iter().position(|pick| pick.value == now).unwrap_or(0);
        let first = Kind::List.first_shown(0, selected, picks.len());
        let before = (Box::new(open.character.clone()), open.preset);
        if let Some(open) = &mut self.open {
            open.list = Some(List {
                what,
                picks,
                selected,
                first,
                before,
            });
        }
    }

    fn press_in_list(&mut self, press: Press) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(list) = &mut open.list else {
            return;
        };
        let is_palette = matches!(list.what, What::Color(_) | What::ClothesColor(..));
        let row = PALETTE_COLUMNS as i32;
        let by = match press {
            Press::Up if is_palette => -row,
            Press::Down if is_palette => row,
            Press::Up => -1,
            Press::Down => 1,
            Press::Left if is_palette => -1,
            Press::Right if is_palette => 1,
            // A page of the list at once.
            Press::Left => -(8.min(list.selected as i32)),
            Press::Right => 8.min((list.picks.len() - 1 - list.selected) as i32),
            Press::Confirm => {
                open.list = None;
                self.sounds.push(MenuSound::Confirm);
                return;
            }
            Press::Back => {
                if let Some(list) = open.list.take() {
                    (open.character, open.preset) = (*list.before.0, list.before.1);
                }
                self.sounds.push(MenuSound::Cancel);
                return;
            }
            Press::Default | Press::Clear => return,
        };
        let selected = Self::stepped(list.selected, by, list.picks.len());
        self.pick(selected);
    }

    /// Selects a row of the open list, and shows it on the character.
    fn pick(&mut self, selected: usize) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(list) = &mut open.list else {
            return;
        };
        if list.selected == selected {
            return;
        }
        list.selected = selected;
        list.first = Kind::List.first_shown(list.first, selected, list.picks.len());
        let (what, value) = (list.what, list.picks[selected].value);
        // Skills that changed places go back first.
        open.character = (*list.before.0).clone();
        self.set(what, value);
        self.sounds.push(MenuSound::Move);
    }

    /// The mouse moved to this place of a screen of `size` pixels.
    pub fn point(&mut self, place: [f32; 2], size: (u32, u32)) {
        if !self.is_typing()
            && let Some(target) = self.page().target_at(place, size)
        {
            self.hover(target);
            self.show();
        }
    }

    fn hover(&mut self, target: Target) {
        match target {
            Target::Answer(new) => {
                if let Some((_, answer)) = &mut self.question
                    && *answer != new
                {
                    *answer = new;
                    self.sounds.push(MenuSound::Move);
                }
            }
            Target::Row(row) | Target::Before(row) | Target::After(row) => {
                let Some(open) = &self.open else {
                    if self.selected != row {
                        self.selected = row;
                        self.problem = None;
                        self.sounds.push(MenuSound::Move);
                    }
                    return;
                };
                if open.list.is_some() {
                    // The colour changes only with a click, so that the mouse can
                    // leave the palette without another one.
                    if self.page().kind != Kind::Palette {
                        self.pick(row);
                    }
                } else if open.rows[open.tab].0 != row {
                    self.select_row(row);
                    self.problem = None;
                    self.sounds.push(MenuSound::Move);
                }
            }
            Target::Parts(..) | Target::Tab { .. } => {}
        }
    }

    /// A mouse button went down at this place, or on a hint. Says whether it
    /// hit something.
    pub fn click_at(
        &mut self,
        button: MouseButton,
        place: [f32; 2],
        size: (u32, u32),
        hint: Option<Hint>,
    ) -> bool {
        match button {
            MouseButton::Left => {}
            MouseButton::Right => {
                self.press(Press::Back);
                return true;
            }
            _ => return false,
        }
        if let Some(hint) = hint {
            self.press(Press::of_hint(hint));
            return true;
        }
        let page = self.page();
        let Some(target) = page.target_at(place, size) else {
            return false;
        };
        if self.is_typing() {
            if target == Target::Row(page.selected) {
                return true;
            }
            self.type_press(Press::Confirm);
        }
        // One click makes one sound.
        let sounds = self.sounds.len();
        self.hover(target);
        self.sounds.truncate(sounds);
        match target {
            Target::Tab { is_after } => self.turn_page(if is_after { 1 } else { -1 }),
            Target::Before(_) => self.press(Press::Left),
            Target::After(_) => self.press(Press::Right),
            // The first click shows a colour, the second one takes it.
            Target::Row(row) if page.kind == Kind::Palette && row != page.selected => {
                self.pick(row);
            }
            _ => self.press(Press::Confirm),
        }
        self.show();
        true
    }

    /// The mouse wheel turned: moves the list by this many rows.
    pub fn scroll(&mut self, by: i32) {
        if self.question.is_some() || self.is_typing() {
            return;
        }
        let page = self.page();
        let last = page.kind.last_first(page.rows.len());
        let moved = |first: usize| first.saturating_add_signed(by as isize).min(last);
        let first = moved(page.first);
        // The selected row stays at its place on the screen.
        let selected = page.selected + first - page.first;
        if first == page.first {
            return;
        }
        match &mut self.open {
            None => (self.first, self.selected) = (first, selected),
            Some(open) if open.list.is_some() => {
                self.pick(selected);
                let list = self.open.as_mut().and_then(|open| open.list.as_mut());
                if let Some(list) = list {
                    list.first = first;
                }
                // The wheel makes no sound in the other lists either.
                self.sounds.pop();
            }
            Some(open) => open.rows[open.tab] = (selected, first),
        }
        self.show();
    }
}

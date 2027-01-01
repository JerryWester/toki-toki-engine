//! The menu in which characters are created: everything about one of them on
//! pages beside each other, with the character standing next to them.
//!
//! The game spreads this over its character creator, the lobby's menu and a
//! shop. The pages here use the panels of the options, with the game's words
//! where it has some.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use toki_audio::battle::MenuSound;
use toki_formats::avatar::{BUILDS, COLOR_GROUPS, HEIGHTS, Race, VOICE_COUNT};
use toki_formats::bcs::PartType;
use toki_formats::character_rules::ALL_POINTS;
use toki_formats::costume_item::ACCESSORIES;
use toki_formats::excac::{
    Character, MAX_POINTS, PRESET_COUNT, Preset, QqBang, code_of_color, color_of_code,
};
use toki_formats::ki_blast::KiBlast;
use toki_formats::skill::{AWOKEN_SLOT, BLAST_SLOT, SkillFacts};
use toki_render::color_mix::{HSV_ENDS, hsv_of_rgb, rgb_of_hsv};
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{
    Answer, CODE_ROW, Demonstration, Dialog, Emblem, Kind, Name, Options, PALETTE_COLUMNS, Palette,
    Pushed, Row, RowIcon, Search, SoulPanel, Target, Value,
};
use toki_render::stat_chart::ChartValues;
use toki_render::title::CREATE_CHARACTER;
use toki_sim::input::pad;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::catalog::{Catalog, Entry};
use crate::characters::{Characters, Saved};
use crate::demonstration::Wish;
use crate::pause::{PadInput, Press};
use crate::select::Fighter;

/// The most letters that can be typed.
const LONGEST_NAME: usize = 16;
/// What a pad goes through for each letter.
const PAD_LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 -_.'!";
const TYPING: &str =
    "Type the name. On a controller, up and down change a letter, right adds one, left removes it.";
/// The same for what is searched, and for the code of a colour.
const SEARCH_LETTERS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 -'";
const CODE_LETTERS: &str = "0123456789ABCDEF";
const LONGEST_SEARCH: usize = 30;
const CODE_LENGTH: usize = 6;
const TYPING_POINTS: &str =
    "Type a number. Up and down change it by 10, left and right by 1. There are 200 at most.";
const SEARCHING: &str = "Type a part of the name. Return clears the search.";
const NO_MATCH: &str = "Nothing in the list has that name.";
const PRESETS_INFO: &str = "Choose one of the game's colors, or go to Custom Color to mix one.";
const MIXER_INFO: &str = "Move the sliders, or select the code to type one, such as FF8800.";
const NEW_NAME: &str = "New Character";

const PEOPLES: [&str; 5] = ["Earthling", "Saiyan", "Namekian", "Frieza Race", "Majin"];
const GENDERS: [&str; 2] = ["Male", "Female"];

/// The pages of a character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Character,
    Appearance,
    Equipment,
    Colors,
    Skills,
    Attributes,
}

const TABS: [Tab; 6] = [
    Tab::Character,
    Tab::Appearance,
    Tab::Equipment,
    Tab::Colors,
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
            Self::Skills => "Skills",
            Self::Attributes => "Attributes",
        }
    }
}

/// Rows with up to four colours beside each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColorRow {
    Skin,
    Hair,
    Eyes,
    Makeup,
    Clothes(usize),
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
    Colors(ColorRow),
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
#[derive(Clone)]
struct Pick {
    value: i32,
    label: String,
    info: String,
    icon: Option<RowIcon>,
    facts: Option<SkillFacts>,
}

impl Pick {
    fn new(value: i32, label: impl Into<String>) -> Self {
        Self {
            value,
            label: label.into(),
            info: String::new(),
            icon: None,
            facts: None,
        }
    }
}

const NONE: i32 = -1;
const NOTHING: &str = "---";

fn with_nothing(entries: impl IntoIterator<Item = Entry>) -> Vec<Pick> {
    let entries = entries.into_iter().map(|entry| {
        let skill = entry.skill.map(|facts| RowIcon::Skill(facts.skill_type));
        let soul = entry.soul.map(|facts| RowIcon::Soul { stars: facts.stars });
        Pick {
            value: entry.id,
            label: entry.name,
            info: entry.info,
            icon: skill.or(soul),
            facts: entry.skill,
        }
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
            Self::Colors(ColorRow::Skin) | Self::Color(0..=3) => "Skin Tone",
            Self::Colors(ColorRow::Hair) | Self::Color(4) => "Hair Color",
            Self::Colors(ColorRow::Eyes) | Self::Color(5) => "Eye Color",
            Self::Colors(ColorRow::Makeup) | Self::Color(_) => "Makeup Color",
            Self::Preset => "Preset",
            Self::CopyPreset => "Copy to All Presets",
            Self::Clothes(kind)
            | Self::ClothesColor(kind, _)
            | Self::Colors(ColorRow::Clothes(kind)) => {
                ["Upper Body", "Lower Body", "Hands", "Feet", "Accessory"][kind]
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
            Self::Colors(ColorRow::Clothes(_)) | Self::ClothesColor(..) => {
                "Press X for the color that the piece comes with."
            }
            Self::Colors(_) | Self::Color(_) => "Select it to see all colors.",
            Self::Preset => "A character has eight sets of equipment and skills.",
            Self::CopyPreset => "Give all presets the equipment, colors and skills of this one.",
            Self::Clothes(ACCESSORIES) => "Only changes the look.",
            Self::Clothes(_) => "Changes the stats, unless a QQ Bang is equipped.",
            Self::SuperSoul => "Has an effect of its own in battle.",
            Self::QqBang => "Its bonuses take the place of those of the clothes.",
            Self::QqBangBonus(_) => "From -5 to +5.",
            Self::Skill(_) => "Select it to see all skills that this race can learn.",
            Self::Points(i) => POINTS_INFO[i],
        }
    }

    /// Whether the camera goes near the face.
    fn is_on_face(self) -> bool {
        use ColorRow::{Eyes, Hair, Makeup};
        matches!(
            self,
            Self::Part(_) | Self::Color(4..=8) | Self::Colors(Hair | Eyes | Makeup)
        )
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
    /// The selected one of a row with colours.
    cell: usize,
    typed: Option<Typed>,
    /// The open list of what a row can have.
    list: Option<List>,
}

/// A name or a number while it is typed.
struct Typed {
    what: What,
    text: String,
    /// The number that was there, and the most that there can be.
    before: i32,
    most: i32,
}

/// Also the window with the colours.
struct List {
    what: What,
    all: Vec<Pick>,
    /// Those of them that the search leaves.
    found: Vec<usize>,
    /// Of those found.
    selected: usize,
    first: usize,
    /// What the player chose last. The search comes back to it.
    chosen: i32,
    /// The character without the choice, and the preset that was open.
    before: (Box<Character>, usize),
    /// What is searched for, in lists that are long enough.
    search: Option<String>,
    is_searching: bool,
    /// The sliders, while they are in the place of the game's colours.
    mixer: Option<Mixer>,
}

impl List {
    fn picked(&self) -> Option<&Pick> {
        self.all.get(*self.found.get(self.selected)?)
    }

    fn is_palette(&self) -> bool {
        matches!(self.what, What::Color(_) | What::ClothesColor(..))
    }

    /// Finds those with all words of the search in their names, and selects
    /// what the player chose, or else the first.
    fn find(&mut self) {
        let text = self.search.as_deref().unwrap_or_default().to_lowercase();
        let words: Vec<_> = text.split_whitespace().collect();
        let fits = |pick: &Pick| {
            let name = pick.label.to_lowercase();
            words.is_empty() || (pick.value != NONE && words.iter().all(|w| name.contains(w)))
        };
        self.found = (0..self.all.len())
            .filter(|i| fits(&self.all[*i]))
            .collect();
        let chosen = (self.found.iter()).position(|i| self.all[*i].value == self.chosen);
        self.selected = chosen.unwrap_or(0);
        self.first = Kind::List.first_shown(0, self.selected, self.found.len());
    }
}

/// A colour that is mixed with sliders.
struct Mixer {
    rgb: [u8; 3],
    hsv: [u16; 3],
    /// One of the sliders, or [`CODE_ROW`].
    selected: usize,
    /// The code while it is typed.
    typed: Option<String>,
}

impl Mixer {
    fn new(rgb: [u8; 3]) -> Self {
        Self {
            rgb,
            hsv: hsv_of_rgb(rgb, [0; 3]),
            selected: 0,
            typed: None,
        }
    }
}

/// How long a direction has been held.
struct Held {
    since: Instant,
    last: Instant,
    /// How far a number should go.
    steps: f32,
}

impl Held {
    /// Numbers go up one by one for so long, and then by so many in a second.
    const SPEEDS: [(Duration, f32); 2] = [
        (Duration::from_millis(1000), 50.0),
        (Duration::from_millis(2000), 120.0),
    ];
    /// Between two repeats. The first one takes longer to come.
    const LONGEST: f32 = 0.15;

    fn new(now: Instant) -> Self {
        Self {
            since: now,
            last: now,
            steps: 1.0,
        }
    }

    fn repeat(&mut self, now: Instant) {
        let mut speeds = Self::SPEEDS.into_iter().rev();
        let speed = speeds.find(|(after, _)| now - self.since >= *after);
        let seconds = (now - self.last).as_secs_f32().min(Self::LONGEST);
        self.steps = match speed {
            // What was left over from the last time counts too.
            Some((_, speed)) => self.steps.fract() + speed * seconds,
            None => 1.0,
        };
        self.last = now;
    }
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
    /// Whether the player wants to try the character in a battle.
    wants_battle: bool,
    /// Who stands beside the menu.
    shown: Option<Fighter>,
    is_done: bool,
    held: Option<Held>,
    /// The slider that the mouse holds.
    dragged: Option<usize>,
}

const NOT_SAVED: &str = "The file could not be written. The log says why.";
const NO_BATTLE: &str = "The battle could not be loaded. The log says why.";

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
            wants_battle: false,
            shown: None,
            is_done: false,
            held: None,
            dragged: None,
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

    /// Who the player wants to try in a battle: the character as it is now,
    /// saved or not, with everything that the open preset has.
    pub fn take_battle(&mut self) -> Option<Fighter> {
        let is_wanted = std::mem::take(&mut self.wants_battle);
        let open = self.open.as_ref().filter(|_| is_wanted)?;
        let character = Arc::new(open.character.clone());
        Some(Fighter::created(character, open.preset))
    }

    /// That battle could not be read.
    pub fn note_no_battle(&mut self) {
        self.problem = Some(NO_BATTLE);
    }

    /// Whether letters are written somewhere.
    pub fn is_typing(&self) -> bool {
        self.is_searching() || self.is_filling_in()
    }

    fn list(&self) -> Option<&List> {
        self.open.as_ref()?.list.as_ref()
    }

    fn is_searching(&self) -> bool {
        self.list().is_some_and(|list| list.is_searching)
    }

    /// Whether a name, a number or a code is typed, which has to end before
    /// something else can be done.
    fn is_filling_in(&self) -> bool {
        let mixer = self.list().and_then(|list| list.mixer.as_ref());
        self.open.as_ref().is_some_and(|open| open.typed.is_some())
            || mixer.is_some_and(|mixer| mixer.typed.is_some())
    }

    /// Takes note of a press of a direction, for how far it changes a number.
    fn hold(&mut self, is_repeat: bool) {
        let now = Instant::now();
        match &mut self.held {
            Some(held) if is_repeat => held.repeat(now),
            held => *held = Some(Held::new(now)),
        }
    }

    fn steps(&self) -> i32 {
        self.held
            .as_ref()
            .map_or(1, |held| held.steps as i32)
            .max(1)
    }

    /// Whether the player went back from the first page.
    pub fn is_done(&self) -> bool {
        self.is_done
    }

    /// Who stands beside the menu.
    pub fn fighter(&self) -> Option<&Fighter> {
        self.shown.as_ref()
    }

    /// The skill to demonstrate: the one that is selected on the open page or
    /// in the open list.
    pub fn demonstrated(&self) -> Option<Wish> {
        let (slot, _) = self.skill()?;
        let open = self.open.as_ref()?;
        let skill = Self::now(open, What::Skill(slot));
        Some(Wish {
            user: self.shown.clone()?,
            slot,
            skill: skill as i16,
        })
    }

    /// Its slot, name and description.
    fn skill(&self) -> Option<(usize, Demonstration)> {
        let open = self.open.as_ref()?;
        let (what, pick) = match &open.list {
            Some(list) => (list.what, list.picked()?.clone()),
            None => {
                let what = self.what(open);
                let now = Self::now(open, what);
                let picks = matches!(what, What::Skill(_)).then(|| self.picks(open, what));
                (what, picks?.into_iter().find(|pick| pick.value == now)?)
            }
        };
        let What::Skill(slot) = what else {
            return None;
        };
        let demonstration = Demonstration {
            name: pick.label,
            facts: pick.facts,
            description: pick.info,
        };
        (pick.value != NONE).then_some((slot, demonstration))
    }

    /// The Super Soul that is selected, in the list or on the page.
    fn soul(&self) -> Option<SoulPanel> {
        let open = self.open.as_ref()?;
        // In the list, the character is as it was before.
        let (what, id, (character, preset)) = match &open.list {
            Some(list) => {
                let (character, preset) = &list.before;
                (list.what, list.picked()?.value, (&**character, *preset))
            }
            None => {
                let (what, now) = (self.what(open), (&open.character, open.preset));
                (what, Self::now(open, what), now)
            }
        };
        if what != What::SuperSoul || id == NONE {
            return None;
        }
        let facts = self.catalog.soul(id)?;
        let own = KiBlast::of_skill(character.presets[preset].skills[BLAST_SLOT]);
        let own = own.unwrap_or(KiBlast::of_race(character.race));
        Some(SoulPanel {
            ki_blast: facts.ki_blast.map(|own| own.name().into()),
            own_ki_blast: own.name().into(),
            description: self.catalog.describe_soul(id),
            limit_burst: self.catalog.limit_burst(facts.limit_burst),
        })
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
                let clothes = (0..ACCESSORIES).map(ColorRow::Clothes);
                let body = [
                    ColorRow::Skin,
                    ColorRow::Hair,
                    ColorRow::Eyes,
                    ColorRow::Makeup,
                ];
                let has = |row: &ColorRow| !self.cells(open, *row).is_empty();
                (body.into_iter().filter(has).map(What::Colors))
                    .chain([What::Preset])
                    .chain(clothes.filter(has).map(What::Colors))
                    .collect()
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
            Tab::Skills => {
                let mut rows = vec![What::Preset];
                rows.extend((0..=6).chain([AWOKEN_SLOT]).map(What::Skill));
                rows
            }
            Tab::Attributes => POINTS_ORDER.map(What::Points).to_vec(),
        }
    }

    /// The selected row.
    fn what(&self, open: &Open) -> What {
        let rows = self.rows(open);
        rows[open.rows[open.tab].0.min(rows.len() - 1)]
    }

    /// What the selected row changes: of its colours, the selected one.
    fn aim(&self, open: &Open) -> What {
        let what = self.what(open);
        let What::Colors(row) = what else {
            return what;
        };
        let cells = self.cells(open, row);
        let cell = open.cell.min(cells.len().saturating_sub(1));
        cells.get(cell).copied().unwrap_or(what)
    }

    /// The colours of a row.
    fn cells(&self, open: &Open, row: ColorRow) -> Vec<What> {
        let race = open.character.race;
        let has = |i: &usize| !self.catalog.colors(race, COLOR_GROUPS[*i]).is_empty();
        let own = |range: std::ops::Range<usize>| range.filter(has).map(What::Color).collect();
        match row {
            ColorRow::Skin => own(0..race.skin_colors()),
            ColorRow::Hair if race.has_hair_color() => own(4..5),
            ColorRow::Hair => Vec::new(),
            ColorRow::Eyes => own(5..6),
            ColorRow::Makeup => own(6..9),
            ColorRow::Clothes(kind) => {
                let id = open.character.presets[open.preset].clothes[kind];
                let (_, has) = self.catalog.clothes_colors(race, kind, id);
                let has = (0..4).filter(|i| has[*i]);
                has.map(|i| What::ClothesColor(kind, i)).collect()
            }
        }
    }

    /// The colour that one of them has now.
    fn color(&self, open: &Open, what: What) -> [u8; 3] {
        let c = &open.character;
        let mixed = match what {
            What::Color(i) => c.mixed[i],
            What::ClothesColor(kind, i) => c.presets[open.preset].clothes_mixed[kind][i],
            _ => None,
        };
        let now = Self::now(open, what) as usize;
        let preset = || self.colors(open, what).get(now).copied();
        mixed.or_else(preset).unwrap_or_default()
    }

    /// The most points that an attribute can have now.
    fn most_points(open: &Open, i: usize) -> i32 {
        (open.character.points[i] + points_left(&open.character)).min(MAX_POINTS)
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
            What::Name
            | What::Copy
            | What::Delete
            | What::CopyPreset
            | What::Points(_)
            | What::Colors(_) => Vec::new(),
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
            What::Name | What::Copy | What::Delete | What::CopyPreset | What::Colors(_) => 0,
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
            What::Color(i) => (c.colors[i], c.mixed[i]) = (value as u16, None),
            What::Preset => open.preset = value as usize,
            What::Clothes(ACCESSORIES) => preset.accessory = Some(value).filter(|id| *id >= 0),
            What::Clothes(kind) => {
                if preset.clothes[kind] != value {
                    catalog.wear(race, preset, kind, value);
                }
            }
            What::SuperSoul => {
                preset.super_soul = u16::try_from(value).ok();
                let ki_blast = catalog.soul(value).and_then(|soul| soul.ki_blast);
                let ki_blast = ki_blast.unwrap_or(KiBlast::of_race(race));
                preset.skills[BLAST_SLOT] = ki_blast.skill();
            }
            What::QqBang => {
                let old = preset.qq_bang.unwrap_or_default();
                preset.qq_bang = (value == 1).then_some(old);
            }
            What::QqBangBonus(i) => {
                let mut bang = preset.qq_bang.unwrap_or(QqBang([0; 6]));
                bang.0[i] = value as i8;
                preset.qq_bang = Some(bang);
            }
            What::ClothesColor(kind, i) => {
                preset.clothes_colors[kind][i] = value as u16;
                preset.clothes_mixed[kind][i] = None;
            }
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
            What::Name | What::Copy | What::Delete | What::CopyPreset | What::Colors(_) => {}
        }
    }

    /// Gives a colour that is none of the game's. The nearest one of those goes
    /// with it, for the game itself.
    fn mix(&mut self, what: What, rgb: [u8; 3]) {
        let Some(open) = &self.open else {
            return;
        };
        let far = |color: &[u8; 3]| -> i32 {
            let parts = color.iter().zip(rgb);
            parts
                .map(|(a, b)| (i32::from(*a) - i32::from(b)).pow(2))
                .sum()
        };
        let colors = self.colors(open, what).into_iter().enumerate();
        let nearest = colors.min_by_key(|(_, color)| far(color));
        self.set(what, nearest.map_or(0, |(i, _)| i as i32));
        if let Some(open) = &mut self.open {
            let c = &mut open.character;
            match what {
                What::Color(i) => c.mixed[i] = Some(rgb),
                What::ClothesColor(kind, i) => {
                    c.presets[open.preset].clothes_mixed[kind][i] = Some(rgb);
                }
                _ => {}
            }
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
            _ if open.typed.as_ref().is_some_and(|typed| typed.what == what) => {
                let typed = open.typed.as_ref().map(|typed| typed.text.as_str());
                Value::Text(format!("{}_", typed.unwrap_or_default()))
            }
            What::Name => Value::Text(open.character.name.clone()),
            What::Points(_) => Value::Choice(now.to_string().into()),
            What::Copy | What::Delete | What::CopyPreset => Value::None,
            What::Colors(row) => {
                let cells = self.cells(open, row);
                let colors = cells.iter().map(|cell| self.color(open, *cell));
                let selected = open.cell.min(cells.len().saturating_sub(1));
                Value::Colors(colors.collect(), selected)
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
            palette: None,
            search: None,
            demonstration: self.skill().map(|(_, demonstration)| demonstration),
            soul: self.soul(),
            teams: None,
            quests: None,
            online: None,
        };
        let row = |label: String, value| Row {
            label,
            icon: None,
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
        if let Some(list) = open.list.as_ref().filter(|list| !list.is_palette()) {
            let info: Name = match list.picked() {
                _ if list.is_searching && !list.found.is_empty() => SEARCHING.into(),
                None => NO_MATCH.into(),
                // The panel beside the list says what a skill or a Super Soul
                // does.
                Some(_) => list.what.description().into(),
            };
            let before = Self::get(&list.before.0, list.before.1, list.what);
            let rows = list.found.iter().map(|i| {
                let pick = &list.all[*i];
                let is_worn = pick.value == before;
                Row {
                    icon: pick.icon,
                    ..row(pick.label.clone(), Value::Check(is_worn))
                }
            });
            let mut hints = vec![Hint::Confirm];
            hints.extend(list.search.as_ref().map(|_| Hint::Search));
            hints.push(Hint::Return);
            return Options {
                subtitle: list.what.label().into(),
                rows: rows.collect(),
                selected: list.selected,
                first: list.first,
                description: info,
                hints,
                search: list.search.as_ref().map(|text| Search {
                    text: text.clone(),
                    is_active: list.is_searching,
                }),
                ..base
            };
        }
        let what = self.aim(open);
        let rows = self.rows(open).into_iter();
        let palette = open.list.as_ref().map(|list| self.palette(open, list));
        let mut hints = vec![Hint::Confirm];
        if !self.is_typing() {
            if self.default_of(open, what).is_some() {
                hints.push(Hint::Default);
            }
            if self.can_battle() {
                hints.push(Hint::Battle);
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
            description: match (&palette, &open.typed, self.problem) {
                (Some(Palette::Presets { .. }), ..) => PRESETS_INFO.into(),
                (Some(Palette::Mixer { .. }), ..) => MIXER_INFO.into(),
                (_, Some(typed), _) if typed.what == What::Name => TYPING.into(),
                (_, Some(_), _) => TYPING_POINTS.into(),
                (.., Some(problem)) => problem.into(),
                _ => what.description().into(),
            },
            hints,
            palette,
            ..base
        }
    }

    /// The window with the colours.
    fn palette(&self, open: &Open, list: &List) -> Palette {
        match &list.mixer {
            Some(mixer) => Palette::Mixer {
                rgb: mixer.rgb,
                hsv: mixer.hsv,
                before: self.color_before(open, list),
                selected: mixer.selected,
                code: match &mixer.typed {
                    Some(typed) => format!("{typed}_"),
                    None => code_of_color(mixer.rgb),
                },
            },
            None => {
                let colors = self.colors(open, list.what);
                // None of them, if it was the player's own.
                let before = self.color_before(open, list);
                let index = Self::get(&list.before.0, list.before.1, list.what) as usize;
                Palette::Presets {
                    current: (colors.get(index) == Some(&before)).then_some(index),
                    colors,
                    selected: list.selected,
                }
            }
        }
    }

    fn color_before(&self, open: &Open, list: &List) -> [u8; 3] {
        let (character, preset) = &list.before;
        let mixed = match list.what {
            What::Color(i) => character.mixed[i],
            What::ClothesColor(kind, i) => character.presets[*preset].clothes_mixed[kind][i],
            _ => None,
        };
        let index = Self::get(character, *preset, list.what) as usize;
        let own = || self.colors(open, list.what).get(index).copied();
        mixed.or_else(own).unwrap_or_default()
    }

    /// The stats, while a page is open that changes them.
    fn chart(&self) -> Option<ChartValues> {
        let open = self.open.as_ref()?;
        let is_shown = matches!(TABS[open.tab], Tab::Attributes | Tab::Equipment);
        let preset = &open.character.presets[open.preset];
        is_shown.then(|| self.catalog.chart(&open.character, preset))?
    }

    pub fn view(&self) -> MenuPage {
        MenuPage::Options(Box::new(self.page()))
    }

    pub fn press_key(&mut self, code: KeyCode, repeat: bool, text: Option<&str>) {
        self.hold(repeat);
        let text = text.unwrap_or_default();
        if self.is_typing() {
            self.press_typing(code, repeat, text);
            self.show();
            return;
        }
        let can_type = self.can_type_points();
        match code {
            KeyCode::KeyF | KeyCode::Slash | KeyCode::Tab if self.can_search() => {
                if !repeat {
                    self.start_search();
                }
            }
            // The same key as for the other hint of this button.
            KeyCode::KeyF if self.can_battle() => {
                if !repeat {
                    self.press(Press::Clear);
                }
            }
            KeyCode::KeyQ | KeyCode::PageUp => self.turn_page(-1),
            KeyCode::KeyE | KeyCode::PageDown => self.turn_page(1),
            _ if can_type && !repeat && text.starts_with(|c: char| c.is_ascii_digit()) => {
                self.press(Press::Confirm);
                self.type_text(text);
                self.show();
            }
            _ => {
                if let Some(press) = Press::of_key(code, repeat) {
                    self.press(press);
                }
            }
        }
    }

    /// A key while something is typed.
    fn press_typing(&mut self, code: KeyCode, repeat: bool, text: &str) {
        let press = match code {
            KeyCode::ArrowUp => Press::Up,
            KeyCode::ArrowDown => Press::Down,
            KeyCode::ArrowLeft => Press::Left,
            KeyCode::ArrowRight => Press::Right,
            KeyCode::Enter | KeyCode::NumpadEnter if !repeat => Press::Confirm,
            KeyCode::Escape if !repeat => Press::Back,
            KeyCode::Backspace => return self.erase(),
            KeyCode::Paste => return self.paste(text),
            _ => return self.type_text(text),
        };
        // With a keyboard, the list still moves while its search is typed.
        match press {
            Press::Up | Press::Down | Press::Confirm if self.is_searching() => {
                self.press_in_list(press);
            }
            Press::Left | Press::Right if self.is_searching() => {}
            _ => self.press(press),
        }
    }

    pub fn press_pad(&mut self, input: PadInput) {
        if input.direction.is_some() {
            self.hold(input.is_repeat);
        }
        for press in input.presses() {
            self.press(press);
        }
        for (button, by) in [(pad::LB, -1), (pad::RB, 1)] {
            if input.pressed & button != 0 {
                self.turn_page(by);
            }
        }
    }

    /// Whether the selected row takes a number that is typed.
    fn can_type_points(&self) -> bool {
        self.question.is_none()
            && (self.open.as_ref()).is_some_and(|open| matches!(self.what(open), What::Points(_)))
    }

    fn can_search(&self) -> bool {
        self.list().is_some_and(|list| list.search.is_some())
    }

    /// Whether the character can be tried in a battle from here: on the page
    /// with the skills, while nothing is over it.
    fn can_battle(&self) -> bool {
        self.question.is_none()
            && (self.open.as_ref())
                .is_some_and(|open| TABS[open.tab] == Tab::Skills && open.list.is_none())
    }

    fn start_search(&mut self) {
        let list = self.open.as_mut().and_then(|open| open.list.as_mut());
        if let Some(list) = list.filter(|list| list.search.is_some() && !list.is_searching) {
            list.is_searching = true;
            self.sounds.push(MenuSound::Confirm);
        }
    }

    /// Changes what is searched, and shows what is found first.
    fn search(&mut self, change: impl FnOnce(&mut String)) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(list) = &mut open.list else {
            return;
        };
        let Some(search) = &mut list.search else {
            return;
        };
        let before = search.clone();
        change(search);
        if *search == before {
            return;
        }
        list.find();
        self.show_picked();
    }

    /// Puts what is selected in the open list on the character.
    fn show_picked(&mut self) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(list) = &open.list else {
            return;
        };
        let picked = list.picked().map(|pick| pick.value);
        let what = list.what;
        // Skills that changed places go back first.
        open.character = (*list.before.0).clone();
        if let Some(value) = picked {
            self.set(what, value);
        }
    }

    /// Takes the last letter away.
    fn erase(&mut self) {
        if self.is_searching() {
            self.search(|text| {
                text.pop();
            });
        } else if let Some(typed) = self.typed_mut() {
            typed.pop();
            self.take_typed();
        }
    }

    /// The name, number or code that is typed.
    fn typed_mut(&mut self) -> Option<&mut String> {
        let open = self.open.as_mut()?;
        if let Some(typed) = &mut open.typed {
            return Some(&mut typed.text);
        }
        open.list.as_mut()?.mixer.as_mut()?.typed.as_mut()
    }

    /// Numbers and codes count as soon as they are typed.
    fn take_typed(&mut self) {
        let Some(open) = &mut self.open else {
            return;
        };
        if let Some(typed) = &mut open.typed {
            if let What::Points(_) = typed.what {
                let number: Option<i32> = typed.text.parse().ok();
                let number = number.map(|number| number.min(typed.most));
                if let Some(number) = number {
                    typed.text = number.to_string();
                }
                let (what, before) = (typed.what, typed.before);
                self.set(what, number.unwrap_or(before));
            }
            return;
        }
        let Some(list) = &mut open.list else {
            return;
        };
        let what = list.what;
        if let Some(mixer) = &mut list.mixer
            && let Some(rgb) = mixer.typed.as_deref().and_then(color_of_code)
        {
            (mixer.rgb, mixer.hsv) = (rgb, hsv_of_rgb(rgb, mixer.hsv));
            self.mix(what, rgb);
        }
    }

    fn type_text(&mut self, text: &str) {
        let add = |typed: &mut String, longest: usize, is_right: fn(&char) -> bool| {
            let room = longest.saturating_sub(typed.chars().count());
            typed.extend(text.chars().filter(is_right).take(room));
        };
        if self.is_searching() {
            self.search(|typed| add(typed, LONGEST_SEARCH, |c| !c.is_control()));
            return;
        }
        let typed = self.open.as_ref().and_then(|open| open.typed.as_ref());
        let what = typed.map(|typed| typed.what);
        let Some(typed) = self.typed_mut() else {
            return;
        };
        match what {
            Some(What::Name) => add(typed, LONGEST_NAME, |c| !c.is_control()),
            // The highest is taken for all numbers past it.
            Some(_) => add(typed, 4, char::is_ascii_digit),
            None => {
                add(typed, CODE_LENGTH, char::is_ascii_hexdigit);
                typed.make_ascii_uppercase();
            }
        }
        self.take_typed();
    }

    /// A whole colour code replaces what was typed, anything else is added.
    fn paste(&mut self, text: &str) {
        let text = text.trim();
        let list = self.open.as_mut().and_then(|open| open.list.as_mut());
        let mixer = list.and_then(|list| list.mixer.as_mut());
        if let Some(typed) = mixer.and_then(|mixer| mixer.typed.as_mut())
            && color_of_code(text.trim_start_matches('#')).is_some()
        {
            typed.clear();
        }
        self.type_text(text);
    }

    /// Another letter in the place of the last one, as on a pad.
    fn turn_letter(typed: &mut String, by: i32, letters: &str) {
        let all = letters.len() as i32;
        let last = typed.pop();
        let last = last.and_then(|c| letters.find(c.to_ascii_uppercase()).or(letters.find(c)));
        let next = last.map_or(0, |at| (at as i32 + by).rem_euclid(all));
        typed.extend(letters.chars().nth(next as usize));
    }

    /// A press while a name, a number or a code is typed.
    fn type_press(&mut self, press: Press) {
        let typed = self.open.as_ref().and_then(|open| open.typed.as_ref());
        match typed.map(|typed| typed.what) {
            Some(What::Name) => self.type_name(press),
            Some(_) => self.type_points(press),
            None => self.type_code(press),
        }
    }

    fn type_name(&mut self, press: Press) {
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(Typed { text: typed, .. }) = &mut open.typed else {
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

    fn type_points(&mut self, press: Press) {
        let steps = self.steps();
        let Some(open) = &mut self.open else {
            return;
        };
        let Some(typed) = &mut open.typed else {
            return;
        };
        let by = match press {
            Press::Up => 10,
            Press::Down => -10,
            Press::Left => -steps,
            Press::Right => steps,
            Press::Default => i32::MIN,
            Press::Clear => return,
            Press::Confirm => {
                open.typed = None;
                self.sounds.push(MenuSound::Confirm);
                return;
            }
            Press::Back => {
                let (what, before) = (typed.what, typed.before);
                open.typed = None;
                self.set(what, before);
                self.sounds.push(MenuSound::Cancel);
                return;
            }
        };
        let now = Self::get(&open.character, open.preset, typed.what);
        typed.text = now.saturating_add(by).clamp(0, typed.most).to_string();
        self.take_typed();
        self.sounds.push(MenuSound::Move);
    }

    fn type_code(&mut self, press: Press) {
        let Some(typed) = self.typed_mut() else {
            return;
        };
        match press {
            Press::Up => Self::turn_letter(typed, 1, CODE_LETTERS),
            Press::Down => Self::turn_letter(typed, -1, CODE_LETTERS),
            Press::Left => return self.erase(),
            Press::Right => return self.type_text("0"),
            Press::Confirm | Press::Back => {
                let list = self.open.as_mut().and_then(|open| open.list.as_mut());
                if let Some(mixer) = list.and_then(|list| list.mixer.as_mut()) {
                    mixer.typed = None;
                }
                self.sounds.push(match press {
                    Press::Confirm => MenuSound::Confirm,
                    _ => MenuSound::Cancel,
                });
            }
            Press::Default | Press::Clear => {}
        }
        self.take_typed();
    }

    /// A press while the search is typed, as on a pad.
    fn type_search(&mut self, press: Press) {
        match press {
            Press::Up => self.search(|text| Self::turn_letter(text, 1, SEARCH_LETTERS)),
            Press::Down => self.search(|text| Self::turn_letter(text, -1, SEARCH_LETTERS)),
            Press::Left => self.erase(),
            Press::Right => self.type_text("A"),
            Press::Confirm | Press::Clear => self.end_search(),
            Press::Back => {
                self.search(String::clear);
                self.end_search();
                self.sounds.push(MenuSound::Cancel);
            }
            Press::Default => {}
        }
    }

    /// The list has the controls again.
    fn end_search(&mut self) {
        if let Some(list) = self.open.as_mut().and_then(|open| open.list.as_mut()) {
            list.is_searching = false;
        }
    }

    pub fn press(&mut self, press: Press) {
        self.problem = None;
        if let Some((question, answer)) = self.question {
            self.press_answer(question, answer, press);
        } else if self.is_searching() {
            self.type_search(press);
        } else if self.is_filling_in() {
            self.type_press(press);
        } else if self.list().is_some_and(|list| list.mixer.is_some()) {
            self.press_in_mixer(press);
        } else if self.list().is_some() {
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
            cell: 0,
            typed: None,
            list: None,
        });
    }

    /// Goes to the page before or after the open one.
    fn turn_page(&mut self, by: i32) {
        if self.question.is_some() || self.is_typing() {
            return;
        }
        if self.list().is_some_and(List::is_palette) {
            self.turn_palette();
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

    /// Goes from the game's colours to the sliders, and back.
    fn turn_palette(&mut self) {
        let Some(open) = &self.open else {
            return;
        };
        let Some(list) = &open.list else {
            return;
        };
        let (rgb, now) = (self.color(open, list.what), Self::now(open, list.what));
        if let Some(list) = self.open.as_mut().and_then(|open| open.list.as_mut()) {
            list.mixer = match list.mixer {
                Some(_) => None,
                None => Some(Mixer::new(rgb)),
            };
            list.selected = (now.max(0) as usize).min(list.found.len().saturating_sub(1));
        }
        self.sounds.push(MenuSound::Move);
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
        let what = self.aim(open);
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
            Press::Clear => {
                if self.can_battle() {
                    self.wants_battle = true;
                    self.sounds.push(MenuSound::Confirm);
                }
            }
        }
        self.keep_in_view();
    }

    /// What the X button sets a row to.
    fn default_of(&self, open: &Open, what: What) -> Option<i32> {
        match what {
            What::Color(i) => {
                let first = Catalog::first_colors(open.character.race);
                Some(i32::from(first[i]))
            }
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

    /// The next value of a row, around the ends, or the next of its colours.
    fn change(&mut self, what: What, by: i32) {
        let steps = by * self.steps();
        let Some(open) = &self.open else {
            return;
        };
        let row = open.rows[open.tab].0;
        if let What::Colors(colors) = self.what(open) {
            let count = self.cells(open, colors).len();
            if count < 2 {
                return;
            }
            let cell = Self::stepped(open.cell.min(count - 1), by, count);
            if let Some(open) = &mut self.open {
                open.cell = cell;
            }
        } else if let What::Points(i) = what {
            // Holding the button should not go from none to all.
            let most = Self::most_points(open, i);
            let next = (Self::now(open, what) + steps).clamp(0, most);
            self.set(what, next);
        } else {
            let picks = self.picks(open, what);
            if picks.is_empty() {
                return;
            }
            let now = Self::now(open, what);
            let next = match picks.iter().position(|pick| pick.value == now) {
                Some(at) => Self::stepped(at, by, picks.len()),
                None => 0,
            };
            self.set(what, picks[next].value);
        }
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
                    open.typed = Some(Typed {
                        what,
                        text: if is_new { String::new() } else { name },
                        before: 0,
                        most: 0,
                    });
                }
            }
            What::Points(i) => {
                if let Some(open) = &mut self.open {
                    open.typed = Some(Typed {
                        what,
                        text: String::new(),
                        before: Self::now(open, what),
                        most: Self::most_points(open, i),
                    });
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
        let all = self.picks(open, what);
        let has_search = matches!(what, What::Clothes(_) | What::SuperSoul | What::Skill(_));
        let color = self.color(open, what);
        let mut list = List {
            what,
            all,
            found: Vec::new(),
            selected: 0,
            first: 0,
            chosen: Self::now(open, what),
            before: (Box::new(open.character.clone()), open.preset),
            search: has_search.then(String::new),
            is_searching: false,
            mixer: None,
        };
        list.find();
        // A colour of the player's own is none of the others.
        let is_mixed =
            list.is_palette() && self.colors(open, what).get(list.selected) != Some(&color);
        list.mixer = is_mixed.then(|| Mixer::new(color));
        if let Some(open) = &mut self.open {
            open.list = Some(list);
        }
    }

    /// Closes the open list with what is selected.
    fn take(&mut self) {
        let Some(list) = self.list() else {
            return;
        };
        // Nothing was found.
        let Some(picked) = list.picked() else {
            return;
        };
        let (what, value) = (list.what, picked.value);
        let is_own = list.mixer.is_some();
        if list.is_palette() && !is_own {
            // It may still have a colour of the player's own.
            self.set(what, value);
        }
        if let Some(open) = &mut self.open {
            open.list = None;
        }
        self.sounds.push(MenuSound::Confirm);
    }

    /// Closes the open list as if it had not been opened.
    fn leave_list(&mut self) {
        if let Some(open) = &mut self.open
            && let Some(list) = open.list.take()
        {
            (open.character, open.preset) = (*list.before.0, list.before.1);
        }
        self.sounds.push(MenuSound::Cancel);
    }

    fn press_in_list(&mut self, press: Press) {
        let Some(list) = self.list() else {
            return;
        };
        let is_palette = list.is_palette();
        let row = PALETTE_COLUMNS as i32;
        let after = list.found.len().saturating_sub(1 + list.selected);
        let by = match press {
            Press::Up if is_palette => -row,
            Press::Down if is_palette => row,
            Press::Up => -1,
            Press::Down => 1,
            Press::Left if is_palette => -1,
            Press::Right if is_palette => 1,
            // A page of the list at once.
            Press::Left => -(8.min(list.selected as i32)),
            Press::Right => 8.min(after as i32),
            Press::Confirm => return self.take(),
            Press::Back => return self.leave_list(),
            Press::Default if is_palette => return self.pick_default(),
            Press::Clear => return self.start_search(),
            Press::Default => return,
        };
        let selected = Self::stepped(list.selected, by, list.found.len());
        self.pick(selected);
    }

    /// The colour that the race or the piece of clothing comes with.
    fn pick_default(&mut self) {
        let Some((open, list)) = (self.open.as_ref()).and_then(|o| Some((o, o.list.as_ref()?)))
        else {
            return;
        };
        let what = list.what;
        let Some(value) = self.default_of(open, what) else {
            return;
        };
        self.set(what, value);
        let color = self.open.as_ref().map(|open| self.color(open, what));
        if let Some(list) = self.open.as_mut().and_then(|open| open.list.as_mut()) {
            list.selected = (value as usize).min(list.found.len().saturating_sub(1));
            if let (Some(mixer), Some(color)) = (&mut list.mixer, color) {
                (mixer.rgb, mixer.hsv) = (color, hsv_of_rgb(color, mixer.hsv));
            }
        }
        self.sounds.push(MenuSound::Confirm);
    }

    fn press_in_mixer(&mut self, press: Press) {
        let steps = self.steps();
        let list = self.open.as_mut().and_then(|open| open.list.as_mut());
        let Some(mixer) = list.and_then(|list| list.mixer.as_mut()) else {
            return;
        };
        let row = mixer.selected;
        let by = match press {
            Press::Up | Press::Down => {
                let by = if press == Press::Up { -1 } else { 1 };
                mixer.selected = Self::stepped(row, by, CODE_ROW + 1);
                self.sounds.push(MenuSound::Move);
                return;
            }
            Press::Left => -steps,
            Press::Right => steps,
            Press::Confirm if row == CODE_ROW => {
                mixer.typed = Some(String::new());
                self.sounds.push(MenuSound::Confirm);
                return;
            }
            Press::Confirm => return self.take(),
            Press::Back => return self.leave_list(),
            Press::Default => return self.pick_default(),
            Press::Clear => return,
        };
        if row == CODE_ROW {
            return;
        }
        let end = i32::from(HSV_ENDS[row]);
        let next = i32::from(mixer.hsv[row]) + by;
        // The hues go around in a circle.
        let next = if row == 0 {
            next.rem_euclid(end)
        } else {
            next.clamp(0, end)
        };
        self.slide(row, next as u16);
        self.sounds.push(MenuSound::Move);
    }

    /// Moves a slider of the open mixer.
    fn slide(&mut self, slider: usize, value: u16) {
        let Some(list) = self.open.as_mut().and_then(|open| open.list.as_mut()) else {
            return;
        };
        let what = list.what;
        let Some(mixer) = &mut list.mixer else {
            return;
        };
        mixer.selected = slider;
        if mixer.hsv[slider] == value {
            return;
        }
        mixer.hsv[slider] = value;
        mixer.rgb = rgb_of_hsv(mixer.hsv);
        let rgb = mixer.rgb;
        self.mix(what, rgb);
    }

    /// Selects a row of the open list, and shows it on the character.
    fn pick(&mut self, selected: usize) {
        let list = self.open.as_mut().and_then(|open| open.list.as_mut());
        let Some(list) = list.filter(|list| list.selected != selected) else {
            return;
        };
        if selected >= list.found.len() {
            return;
        }
        list.selected = selected;
        list.first = Kind::List.first_shown(list.first, selected, list.found.len());
        if let Some(value) = list.picked().map(|pick| pick.value) {
            list.chosen = value;
        }
        self.show_picked();
        self.sounds.push(MenuSound::Move);
    }

    /// The mouse moved to this place of a screen of `size` pixels.
    pub fn point(&mut self, place: [f32; 2], size: (u32, u32)) {
        if let Some(slider) = self.dragged {
            let value = self.page().slider_at(slider, place[0], size);
            self.slide(slider, value);
            self.show();
        } else if !self.is_filling_in()
            && let Some(target) = self.page().target_at(place, size)
        {
            self.hover(target);
            self.show();
        }
    }

    /// The left mouse button was let go.
    pub fn release(&mut self) {
        self.dragged = None;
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
                    self.pick(row);
                } else if open.rows[open.tab].0 != row {
                    self.select_row(row);
                    self.problem = None;
                    self.sounds.push(MenuSound::Move);
                }
            }
            Target::Color(row, cell) => {
                let is_there = self.open.as_ref().is_some_and(|open| open.cell == cell);
                let sounds = self.sounds.len();
                self.hover(Target::Row(row));
                if let Some(open) = self.open.as_mut().filter(|_| !is_there) {
                    open.cell = cell;
                    if self.sounds.len() == sounds {
                        self.sounds.push(MenuSound::Move);
                    }
                }
            }
            Target::Preset(index) => self.pick(index),
            Target::Slider(row, _) => self.select_slider(row),
            Target::Code => self.select_slider(CODE_ROW),
            Target::Parts(..) | Target::Tab { .. } | Target::Search => {}
        }
    }

    fn select_slider(&mut self, row: usize) {
        let list = self.open.as_mut().and_then(|open| open.list.as_mut());
        if let Some(mixer) = list.and_then(|list| list.mixer.as_mut())
            && mixer.selected != row
        {
            mixer.selected = row;
            self.sounds.push(MenuSound::Move);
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
        self.held = None;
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
        if self.is_filling_in() {
            let is_code = self.list().is_some();
            let same = if is_code {
                Target::Code
            } else {
                Target::Row(page.selected)
            };
            if target == same {
                return true;
            }
            self.type_press(Press::Confirm);
        }
        if target == Target::Search {
            self.start_search();
            return true;
        }
        self.end_search();
        // One click makes one sound.
        let sounds = self.sounds.len();
        self.hover(target);
        self.sounds.truncate(sounds);
        match target {
            Target::Tab { is_after } => self.turn_page(if is_after { 1 } else { -1 }),
            Target::Before(_) => self.press(Press::Left),
            Target::After(_) => self.press(Press::Right),
            Target::Slider(row, value) => {
                self.slide(row, value);
                self.dragged = Some(row);
            }
            _ => self.press(Press::Confirm),
        }
        self.show();
        true
    }

    /// The mouse wheel turned: moves the list by this many rows.
    pub fn scroll(&mut self, by: i32) {
        let is_palette = self.list().is_some_and(List::is_palette);
        if self.question.is_some() || self.is_filling_in() || is_palette {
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

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1280, 720);

    /// The menu with a new character that is on this page.
    fn creator(tab: Tab) -> Creator {
        let folder = std::env::temp_dir().join("toki-no-characters");
        let mut creator = Creator::new(Arc::new(Catalog::of_test()), Characters::at(folder));
        creator.press(Press::Confirm);
        while TABS[creator.open.as_ref().unwrap().tab] != tab {
            creator.turn_page(1);
        }
        creator
    }

    fn character(creator: &Creator) -> &Character {
        &creator.open.as_ref().unwrap().character
    }

    /// Letters and digits, or `<` and `>` for backspace and enter.
    fn write(creator: &mut Creator, text: &str) {
        for letter in text.chars() {
            let code = match letter {
                '<' => KeyCode::Backspace,
                '>' => KeyCode::Enter,
                _ => KeyCode::F24,
            };
            creator.press_key(code, false, Some(&letter.to_string()));
        }
    }

    fn press(creator: &mut Creator, presses: &[Press]) {
        for one in presses {
            creator.press(*one);
        }
    }

    fn click(creator: &mut Creator, place: [f32; 2]) {
        creator.click_at(MouseButton::Left, place, SIZE, None);
        creator.release();
    }

    #[test]
    fn the_selected_skill_is_demonstrated() {
        let mut c = creator(Tab::Skills);
        let wish = |c: &Creator| c.demonstrated().map(|wish| (wish.slot, wish.skill));
        press(&mut c, &[Press::Down]);
        // The first super is empty.
        assert_eq!(wish(&c), None);
        // Whatever is selected in the list, before it is chosen.
        press(&mut c, &[Press::Confirm, Press::Down]);
        assert_eq!(wish(&c), Some((0, 3)));
        press(&mut c, &[Press::Down]);
        assert_eq!(wish(&c), Some((0, 8)));
        press(&mut c, &[Press::Confirm]);
        assert_eq!(wish(&c), Some((0, 8)));
        press(&mut c, &[Press::Down]);
        assert_eq!(wish(&c), None);
    }

    #[test]
    fn the_preset_is_tried_in_a_battle() {
        let mut c = creator(Tab::Equipment);
        let has_hint = |c: &Creator| c.page().hints.contains(&Hint::Battle);
        // Only from the page with the skills.
        press(&mut c, &[Press::Clear]);
        assert_eq!((has_hint(&c), c.take_battle()), (false, None));

        let mut c = creator(Tab::Skills);
        press(&mut c, &[Press::Right, Press::Down]);
        press(&mut c, &[Press::Confirm, Press::Down]);
        // In the list, the same button searches.
        assert!(!has_hint(&c));
        press(&mut c, &[Press::Confirm]);
        assert!(has_hint(&c));
        assert_eq!(c.take_battle(), None);
        for start in [
            |c: &mut Creator| c.press(Press::Clear),
            |c: &mut Creator| c.press_key(KeyCode::KeyF, false, Some("f")),
            |c: &mut Creator| {
                c.click_at(MouseButton::Left, [0.0; 2], SIZE, Some(Hint::Battle));
            },
        ] {
            start(&mut c);
            let fighter = c.take_battle().unwrap();
            // It was never saved.
            assert_eq!(fighter.created.as_deref(), Some(character(&c)));
            let preset = fighter.preset as usize;
            assert_eq!((preset, character(&c).presets[preset].skills[0]), (1, 3));
            assert_eq!(c.take_battle(), None);
        }
    }

    #[test]
    fn attribute_points_are_typed() {
        let mut c = creator(Tab::Attributes);
        // A digit starts at once.
        write(&mut c, "15");
        assert_eq!(character(&c).points[0], 15);
        assert!(c.is_typing());
        write(&mut c, "0>");
        assert_eq!((character(&c).points[0], c.is_typing()), (150, false));
        // No more than 200.
        press(&mut c, &[Press::Confirm]);
        write(&mut c, "999>");
        assert_eq!(character(&c).points[0], 200);
        // Letters do nothing, and what was there comes back.
        press(&mut c, &[Press::Confirm]);
        write(&mut c, "x4<");
        assert_eq!(character(&c).points[0], 200);
        write(&mut c, "7");
        c.press_key(KeyCode::Escape, false, None);
        assert_eq!(character(&c).points[0], 200);
        // With a pad.
        press(&mut c, &[Press::Confirm, Press::Down, Press::Down]);
        press(&mut c, &[Press::Right, Press::Confirm]);
        assert_eq!(character(&c).points[0], 181);
    }

    #[test]
    fn no_more_points_than_there_are() {
        let mut c = creator(Tab::Attributes);
        for _ in 0..3 {
            write(&mut c, "190>");
            press(&mut c, &[Press::Down]);
        }
        write(&mut c, "200>");
        assert_eq!(character(&c).points.iter().sum::<i32>(), ALL_POINTS);
        press(&mut c, &[Press::Right]);
        assert_eq!(character(&c).points.iter().sum::<i32>(), ALL_POINTS);
    }

    #[test]
    fn numbers_go_faster_while_held() {
        // As a keyboard repeats, and a pad.
        for (every, wait) in [(33, 500), (100, 400)] {
            let start = Instant::now();
            let mut held = Held::new(start);
            let (mut number, mut seconds) = (1, Vec::new());
            for i in 0.. {
                let at = wait + i * every;
                held.repeat(start + Duration::from_millis(at));
                let before = number;
                number += (held.steps as i32).max(1);
                if before / 50 != number / 50 {
                    seconds.push(at as f32 / 1000.0);
                }
                if number >= 200 {
                    break;
                }
            }
            assert!(seconds[0] > 1.0, "{seconds:?}");
            assert!((2.0..4.0).contains(&seconds[3]), "{seconds:?}");
        }
    }

    fn found(creator: &Creator) -> Vec<String> {
        let rows = creator.page().rows.into_iter();
        rows.map(|row| row.label).collect()
    }

    fn soul(creator: &Creator) -> Option<u16> {
        character(creator).presets[0].super_soul
    }

    fn souls() -> Creator {
        let mut c = creator(Tab::Equipment);
        let open = c.open.as_ref().unwrap();
        let rows = c.rows(open);
        let row = rows.iter().position(|w| *w == What::SuperSoul).unwrap();
        c.select_row(row);
        c.press(Press::Confirm);
        c
    }

    #[test]
    fn the_highlighted_super_soul_is_described() {
        let mut c = souls();
        // "---" is selected at first.
        assert_eq!(c.page().soul, None);
        assert_eq!(c.page().rows[0].icon, None);
        c.press_key(KeyCode::ArrowDown, false, None);
        let soul = c.page().soul.unwrap();
        assert_eq!(soul.ki_blast, None);
        c.press_key(KeyCode::ArrowDown, false, None);
        let icon = Some(RowIcon::Soul { stars: 4 });
        assert_eq!(c.page().rows[2].icon, icon);
        let soul = c.page().soul.unwrap();
        let description = "Somebody's Super Soul\n[Always]\nBoosts normal attacks. (5%)";
        assert_eq!(soul.description, description);
        assert_eq!(soul.ki_blast.as_deref(), Some("Bomb Ki Blast"));
        // Still what the race has.
        let race = KiBlast::of_race(character(&c).race);
        assert_eq!(soul.own_ki_blast, race.name());
        assert_ne!(race.name(), "Bomb Ki Blast");
        c.press_key(KeyCode::ArrowDown, false, None);
        assert_ne!(c.page().soul.unwrap().description, description);
        // Also for the row on the page, now with the new ki blasts.
        c.press_key(KeyCode::ArrowUp, false, None);
        c.press(Press::Confirm);
        assert!(c.list().is_none());
        let soul = c.page().soul.unwrap();
        assert_eq!(soul.description, description);
        assert_eq!(soul.own_ki_blast, "Bomb Ki Blast");
        c.turn_page(1);
        assert_eq!(c.page().soul, None);
        // Without a Super Soul, the race's own come back.
        c.set(What::SuperSoul, NONE);
        assert_eq!(character(&c).presets[0].skills[BLAST_SLOT], race.skill());
    }

    #[test]
    fn a_list_shrinks_with_every_letter() {
        let mut c = souls();
        assert_eq!(found(&c).len(), 5);
        // Letters of the arrow keys only count while searching.
        c.press_key(KeyCode::KeyF, false, Some("f"));
        write(&mut c, "b");
        assert_eq!(found(&c), ["Big Bang", "Bang Again"]);
        assert_eq!(soul(&c), Some(0));
        write(&mut c, "ang ag");
        assert_eq!(found(&c), ["Bang Again"]);
        assert_eq!(soul(&c), Some(1));
        write(&mut c, "x");
        assert!(found(&c).is_empty());
        assert_eq!(soul(&c), None);
        // There is nothing to take.
        write(&mut c, ">");
        assert!(c.list().is_some());
        write(&mut c, "<<<<<<<<<");
        assert_eq!((found(&c).len(), soul(&c)), (5, None));
        write(&mut c, "NEVER");
        assert_eq!(found(&c), ["I'll Never Lose!", "Never Mind"]);
        c.press_key(KeyCode::ArrowDown, false, None);
        write(&mut c, ">");
        assert!(c.list().is_none() && !c.is_typing());
        assert_eq!(soul(&c), Some(3));
    }

    #[test]
    fn a_pad_can_search_too() {
        let mut c = souls();
        press(&mut c, &[Press::Clear, Press::Right, Press::Up, Press::Up]);
        assert_eq!(c.list().unwrap().search.as_deref(), Some("C"));
        press(&mut c, &[Press::Down, Press::Confirm]);
        assert!(!c.is_typing());
        assert_eq!(found(&c).len(), 2);
        press(&mut c, &[Press::Down, Press::Confirm]);
        assert_eq!(soul(&c), Some(1));

        let mut c = souls();
        press(&mut c, &[Press::Clear, Press::Right, Press::Back]);
        assert_eq!((found(&c).len(), c.is_typing()), (5, false));
        press(&mut c, &[Press::Back]);
        assert!(c.list().is_none());
    }

    #[test]
    fn the_games_colors_are_chosen_from_a_palette() {
        let mut c = creator(Tab::Colors);
        press(&mut c, &[Press::Down, Press::Confirm]);
        assert_eq!(character(&c).colors[4], 10);
        press(&mut c, &[Press::Left]);
        assert_eq!(character(&c).colors[4], 9);
        press(&mut c, &[Press::Up]);
        assert_eq!(character(&c).colors[4], 2);
        press(&mut c, &[Press::Back]);
        assert_eq!(character(&c).colors[4], 10);
        // The mouse shows a colour, and a click takes it.
        press(&mut c, &[Press::Confirm]);
        c.point([480.0, 217.0], SIZE);
        assert_eq!(character(&c).colors[4], 1);
        click(&mut c, [530.0, 217.0]);
        assert_eq!(character(&c).colors[4], 2);
        assert!(c.list().is_none());
        press(&mut c, &[Press::Default]);
        assert_eq!(character(&c).colors[4], 10);
    }

    #[test]
    fn a_color_can_be_mixed() {
        let mut c = creator(Tab::Colors);
        press(&mut c, &[Press::Down, Press::Confirm]);
        c.press_key(KeyCode::KeyE, false, None);
        assert_eq!(character(&c).mixed[4], None);
        press(&mut c, &[Press::Up, Press::Confirm]);
        write(&mut c, "#29356");
        assert_eq!(character(&c).mixed[4], None);
        write(&mut c, "6>");
        // The nearest of the game's: 40, 51, 102.
        assert_eq!(character(&c).mixed[4], Some([0x29, 0x35, 0x66]));
        assert_eq!(character(&c).colors[4], 2);
        // It opens with the sliders again.
        press(&mut c, &[Press::Down, Press::Confirm, Press::Confirm]);
        assert!(c.list().unwrap().mixer.is_some());
        // Dragging goes on beside the slider.
        c.click_at(MouseButton::Left, [420.0, 257.0], SIZE, None);
        c.point([552.0, 600.0], SIZE);
        assert_eq!(c.list().unwrap().mixer.as_ref().unwrap().hsv[0], 180);
        c.release();
        c.point([420.0, 257.0], SIZE);
        assert_eq!(c.list().unwrap().mixer.as_ref().unwrap().hsv[0], 180);
        press(&mut c, &[Press::Back]);
        assert_eq!(character(&c).mixed[4], Some([0x29, 0x35, 0x66]));
        // One of the game's takes its place.
        press(&mut c, &[Press::Confirm]);
        c.press_key(KeyCode::KeyQ, false, None);
        press(&mut c, &[Press::Confirm]);
        assert_eq!((character(&c).mixed[4], character(&c).colors[4]), (None, 2));
    }

    #[test]
    fn names_codes_and_searches_can_be_pasted() {
        let paste = |c: &mut Creator, text| c.press_key(KeyCode::Paste, false, Some(text));
        let mut c = creator(Tab::Colors);
        press(&mut c, &[Press::Down, Press::Confirm]);
        c.press_key(KeyCode::KeyE, false, None);
        press(&mut c, &[Press::Up, Press::Confirm]);
        paste(&mut c, "#112233");
        assert_eq!(character(&c).mixed[4], Some([0x11, 0x22, 0x33]));
        paste(&mut c, " #293566\n");
        assert_eq!(character(&c).mixed[4], Some([0x29, 0x35, 0x66]));

        let mut c = souls();
        c.press_key(KeyCode::KeyF, false, Some("f"));
        paste(&mut c, "Big Bang\r\n");
        assert_eq!(found(&c), ["Big Bang"]);

        let mut c = creator(Tab::Character);
        c.press(Press::Confirm);
        for _ in 0..LONGEST_NAME {
            write(&mut c, "<");
        }
        paste(&mut c, "Zo\u{eb} and a longer name");
        write(&mut c, ">");
        assert_eq!(character(&c).name, "Zo\u{eb} and a longer");
    }

    #[test]
    fn new_characters_start_as_in_the_game() {
        let catalog = Catalog::of_test();
        let new = catalog.fresh("", Race::SaiyanMale);
        assert_eq!(new.body, 11);
        assert_eq!(new.colors, [108, 0, 0, 0, 14, 14, 0, 65, 13]);
        assert_eq!(new.presets[0].skills, [-1; 9]);
    }
}

//! Choosing the characters and the stage before a battle: what is chosen, and
//! how keys, mouse and pads change it. [`toki_render::select`] draws it.
//!
//! The rules are those of the game's scripts (`CharaSele`, `StageSele`):
//! moving past an edge goes on in the next row or column.

use std::sync::Arc;

use toki_audio::battle::MenuSound;
use toki_formats::avatar::AvatarLook;
use toki_formats::chara_select::{SelectCostume, SelectTable};
use toki_formats::costume_item::Wardrobe;
use toki_formats::excac::{Character, PRESET_COUNT, Preset};
use toki_formats::msg::MsgFile;
use toki_formats::music_list::Song;
use toki_formats::skill::{OtherSkills, SLOT_COUNT};
use toki_render::menu::{Hint, Page};
use toki_render::options::{self, Kind, Options, Row, Value};
use toki_render::select::{
    CHARACTER_COLUMNS, CharacterView, Face, READY_BOXES, ROWS, STAGE_COLUMNS, SelectView,
    StageView, TO_CAST, TO_CUSTOM, Target,
};
use toki_render::stat_chart::ChartValues;
use toki_sim::input::pad;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::pause::PadInput;

/// What keys and buttons do on the two screens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    /// Shows or hides the skills.
    Skill,
    Random,
    /// The costume before or after.
    Costume(i32),
    /// Opens the list of music.
    Music,
}

/// What the place that switches between the lists of characters is called.
const CUSTOM_CHARACTERS: &str = "Custom Characters";
const CAST_CHARACTERS: &str = "Cast Characters";

/// The title of the list of music.
const SONGS_TITLE: &str = "Battle Music";

const BUTTONS: [(u32, Press); 7] = [
    (pad::SOUTH, Press::Confirm),
    (pad::EAST, Press::Back),
    (pad::WEST, Press::Skill),
    (pad::NORTH, Press::Random),
    (pad::LB, Press::Costume(-1)),
    (pad::RB, Press::Costume(1)),
    (pad::SELECT, Press::Music),
];

impl Press {
    fn of_key(code: KeyCode, repeat: bool) -> Option<Self> {
        Some(match code {
            KeyCode::KeyW | KeyCode::ArrowUp => Self::Up,
            KeyCode::KeyS | KeyCode::ArrowDown => Self::Down,
            KeyCode::KeyA | KeyCode::ArrowLeft => Self::Left,
            KeyCode::KeyD | KeyCode::ArrowRight => Self::Right,
            KeyCode::KeyQ => Self::Costume(-1),
            KeyCode::KeyE => Self::Costume(1),
            // Held since the last screen.
            _ if repeat => return None,
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => Self::Confirm,
            KeyCode::Backspace => Self::Back,
            KeyCode::KeyX => Self::Skill,
            KeyCode::KeyR => Self::Random,
            KeyCode::KeyM => Self::Music,
            _ => return None,
        })
    }

    fn of_hint(hint: Hint) -> Option<Self> {
        Some(match hint {
            Hint::Confirm => Self::Confirm,
            Hint::Leave | Hint::Return => Self::Back,
            Hint::Skill => Self::Skill,
            Hint::Random => Self::Random,
            Hint::Music => Self::Music,
            _ => return None,
        })
    }
}

/// A fighter to load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fighter {
    pub code: String,
    pub costume: u32,
    /// Which of the skill sets for this costume it was chosen with.
    pub preset: u32,
    /// Its skills. Without them it has those of the set. A character from the
    /// select screen has them all, so that nothing else depends on the set.
    pub others: OtherSkills,
    /// The number of its Super Soul. Without one it has that of its costume, or
    /// of its outfit.
    pub super_soul: Option<u16>,
    /// A created character. Then `preset` says what it wears, and `costume` is
    /// its body.
    pub created: Option<Arc<Character>>,
    /// The part sets that a quest puts on it.
    pub quest_forms: Vec<u32>,
}

impl Fighter {
    pub fn new(code: &str, costume: u32) -> Self {
        Self {
            code: code.to_owned(),
            costume,
            preset: 0,
            others: OtherSkills::NONE,
            super_soul: None,
            created: None,
            quest_forms: Vec::new(),
        }
    }

    /// A created character in the clothes of a preset.
    pub fn created(character: Arc<Character>, preset: usize) -> Self {
        Self {
            preset: preset.min(PRESET_COUNT - 1) as u32,
            created: Some(character.clone()),
            ..Self::new(character.race.code(), character.body)
        }
    }

    /// What a created character wears and can do.
    pub fn outfit(&self) -> Option<&Preset> {
        self.created.as_ref()?.presets.get(self.preset as usize)
    }

    /// What a created character looks like.
    pub fn look(&self, wardrobe: &Wardrobe) -> Option<AvatarLook> {
        Some(wardrobe.look(self.created.as_ref()?, self.outfit()?))
    }
}

/// A battle to load: the player, then the allies and the opponents that were
/// chosen, and the stage. A quest brings its own opponents and stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    pub fighters: Vec<Fighter>,
    /// How many of them are in each team, the player's first.
    pub teams: Vec<usize>,
    pub stage: String,
    /// The cue of the music, if it is not that of the stage.
    pub music: Option<u32>,
}

/// The texts of both screens, in English.
#[derive(Debug, Default)]
pub struct SelectNames {
    files: [Option<MsgFile>; 5],
}

impl SelectNames {
    /// In `data1.cpk`: characters, their costumes, stages, Super
    /// Souls and music.
    pub const PATHS: [&str; 5] = [
        "data/msg/proper_noun_character_name_en.msg",
        "data/msg/proper_noun_variation_name_en.msg",
        "data/msg/proper_noun_stage_name_en.msg",
        "data/msg/proper_noun_talisman_name_en.msg",
        "data/msg/option_text_en.msg",
    ];

    pub fn new(files: [Option<MsgFile>; 5]) -> Self {
        Self { files }
    }

    fn get(&self, file: usize, name: &str) -> Option<String> {
        self.files[file].as_ref()?.get(name).map(str::to_owned)
    }

    pub fn character(&self, code: &str, costume: u32) -> String {
        self.get(0, &format!("chara_{code}_{costume:03}"))
            .or_else(|| self.get(0, &format!("chara_{code}_000")))
            .unwrap_or_else(|| code.to_owned())
    }

    /// `number` counts from 1, for costumes without a name.
    pub fn costume(&self, costume: &SelectCostume, number: usize) -> String {
        let SelectCostume { code, preset, .. } = costume;
        let name = format!("variation_{code}_{:03}_{preset:03}", costume.costume);
        self.get(1, &name).unwrap_or_else(|| {
            let default = self.get(1, "variation_default_000_000");
            let default = default.unwrap_or_else(|| "Costume %d".to_owned());
            default.replace("%d", &number.to_string())
        })
    }

    pub fn super_soul(&self, number: u16) -> Option<String> {
        self.get(3, &format!("talisman_{number:03}"))
    }

    pub fn song(&self, song: Song) -> String {
        let text = self.get(4, &format!("OPT_BGM_{:03}", song.name));
        text.unwrap_or_else(|| format!("Battle Music {}", song.name + 1))
    }

    fn stage(&self, code: &str) -> String {
        self.get(2, &format!("stage_{code}"))
            .or_else(|| toki_formats::stage_list::stage_name(code).map(str::to_owned))
            .unwrap_or_else(|| code.to_owned())
    }
}

/// A costume of the character screen with its texts.
#[derive(Debug, Clone)]
struct Costume {
    fighter: Fighter,
    name: String,
    costume_name: String,
    /// Cues, of which one is heard when it is confirmed.
    voices: Vec<u32>,
    details: Details,
}

/// More to show of a costume.
#[derive(Debug, Clone, Default)]
pub struct Details {
    /// The names of the skills and of the Super Soul, in the order of the
    /// screen.
    pub skills: Vec<String>,
    pub chart: Option<ChartValues>,
    /// For [`OtherSkills::ids`] and [`Fighter::super_soul`].
    pub skill_ids: Option<[i16; SLOT_COUNT]>,
    pub super_soul: Option<u16>,
}

/// The characters of one list: each has a place, with its costumes.
#[derive(Debug, Default)]
struct Slots {
    slots: Vec<Vec<Costume>>,
    faces: Arc<Vec<Face>>,
    /// With the place that leads to the other list before them.
    faces_after_switch: Arc<Vec<Face>>,
}

impl Slots {
    fn new(slots: Vec<Vec<Costume>>, switch: &str) -> Self {
        let faces = slots.iter().filter_map(|slot| slot.first());
        let faces: Vec<_> = faces.map(|c| face(&c.fighter)).collect();
        let switch = (switch.to_owned(), 0);
        Self {
            slots,
            faces_after_switch: Arc::new([vec![switch], faces.clone()].concat()),
            faces: Arc::new(faces),
        }
    }
}

/// The created characters, with a costume for each preset that differs from
/// the ones before it.
#[derive(Debug)]
pub struct CustomRoster(Slots);

impl CustomRoster {
    /// `details` is asked for each preset.
    pub fn new(
        characters: impl IntoIterator<Item = Arc<Character>>,
        details: impl Fn(&Character, &Preset) -> Details,
    ) -> Self {
        let slot = |character: Arc<Character>| {
            let presets = character.presets.iter().enumerate();
            let presets = presets.filter(|(i, preset)| !character.presets[..*i].contains(preset));
            let costume = |(i, preset): (usize, &Preset)| Costume {
                fighter: Fighter::created(character.clone(), i),
                name: character.name.clone(),
                costume_name: format!("Preset {}", i + 1),
                voices: Vec::new(),
                details: details(&character, preset),
            };
            presets.map(costume).collect()
        };
        Self(Slots::new(
            characters.into_iter().map(slot).collect(),
            TO_CAST,
        ))
    }
}

/// Everything there is to choose from.
#[derive(Debug)]
pub struct Roster {
    cast: Slots,
    stages: Arc<Vec<(&'static str, usize)>>,
    stage_names: Vec<String>,
    /// Cues and names.
    songs: Vec<(u32, String)>,
}

impl Roster {
    /// `None` if there is nothing to choose from.
    pub fn new(
        table: &SelectTable,
        stages: Vec<(&'static str, usize)>,
        names: &SelectNames,
        details: impl Fn(&SelectCostume) -> Details,
    ) -> Option<Self> {
        let costume = |(i, c): (usize, &SelectCostume)| {
            let details = details(c);
            Costume {
                fighter: Fighter {
                    preset: c.preset,
                    others: OtherSkills {
                        ids: details.skill_ids,
                        ..OtherSkills::NONE
                    },
                    super_soul: details.super_soul,
                    ..Fighter::new(&c.code, c.costume)
                },
                name: names.character(&c.code, c.costume),
                costume_name: names.costume(c, i + 1),
                voices: c.voices.clone(),
                details,
            }
        };
        let slots: Vec<Vec<_>> = (table.slots.iter())
            .map(|slot| slot.costumes.iter().enumerate().map(costume).collect())
            .collect();
        if slots.is_empty() || stages.is_empty() {
            return None;
        }
        Some(Self {
            cast: Slots::new(slots, TO_CUSTOM),
            stage_names: stages.iter().map(|(code, _)| names.stage(code)).collect(),
            stages: Arc::new(stages),
            songs: Vec::new(),
        })
    }

    /// All costumes of the cast.
    #[cfg(test)]
    pub fn cast_fighters(&self) -> impl Iterator<Item = &Fighter> {
        self.cast.slots.iter().flatten().map(|c| &c.fighter)
    }

    /// With this music to choose from.
    pub fn with_songs(self, songs: Vec<(u32, String)>) -> Self {
        Self { songs, ..self }
    }
}

fn face(fighter: &Fighter) -> Face {
    (fighter.code.clone(), fighter.costume)
}

/// A choice in a list with three rows, filled column by column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Grid {
    count: usize,
    /// Columns that are seen at once.
    seen: usize,
    selected: usize,
    first_column: usize,
}

impl Grid {
    fn new(count: usize, seen: usize) -> Self {
        Self {
            count,
            seen,
            ..Self::default()
        }
    }

    fn columns(&self) -> usize {
        self.count.div_ceil(ROWS)
    }

    /// Moves by a row or a column. Past the last row comes the next column,
    /// past the last column the next row.
    fn step(&mut self, by_row: i32, by_column: i32) {
        let columns = self.columns() as i32;
        let rows = ROWS as i32;
        let mut row = (self.selected % ROWS) as i32;
        let mut column = (self.selected / ROWS) as i32;
        loop {
            row += by_row;
            column += by_column;
            if by_row != 0 && !(0..rows).contains(&row) {
                column += by_row;
            }
            if by_column != 0 && !(0..columns).contains(&column) {
                row += by_column;
            }
            row = row.rem_euclid(rows);
            column = column.rem_euclid(columns);
            let index = (column * rows + row) as usize;
            if index < self.count {
                self.select(index);
                return;
            }
        }
    }

    /// Selects a place and brings its column into view.
    fn select(&mut self, index: usize) {
        self.selected = index;
        let column = index / ROWS;
        let first = (column + 1).saturating_sub(self.seen);
        self.first_column = self.first_column.clamp(first, column);
    }

    /// Moves the view, and the choice only if it would leave it. Says whether
    /// there was more to see.
    fn scroll(&mut self, by: i32) -> bool {
        let last = self.columns().saturating_sub(self.seen);
        let first = self.first_column.saturating_add_signed(by as isize);
        let first = first.min(last);
        if first == self.first_column {
            return false;
        }
        self.first_column = first;
        let column = (self.selected / ROWS).clamp(first, first + self.seen - 1);
        let index = column * ROWS + self.selected % ROWS;
        self.selected = index.min(self.count - 1);
        true
    }
}

/// What one side has chosen.
#[derive(Debug, Clone, Copy)]
struct Side {
    /// Whether the created characters are shown, instead of the cast.
    is_custom: bool,
    /// The places of the cast, and of the created characters.
    grids: [Grid; 2],
    costume: usize,
}

impl Side {
    fn grid(&self) -> &Grid {
        &self.grids[usize::from(self.is_custom)]
    }

    fn grid_mut(&mut self) -> &mut Grid {
        &mut self.grids[usize::from(self.is_custom)]
    }
}

/// Who chooses, or that the stage is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Fighter(usize),
    Stage,
}

/// The list of music while it is open over the stages.
#[derive(Debug, Clone, Copy)]
struct SongList {
    /// The selected row, and the first one in view.
    selected: usize,
    first: usize,
}

/// The two screens while they are open.
#[derive(Debug, Clone)]
pub struct SelectMenu {
    roster: Arc<Roster>,
    /// The created characters. With them, the first place of the characters
    /// switches between them and the cast.
    custom: Option<Arc<CustomRoster>>,
    step: Step,
    /// How many fighters the player chooses for each team.
    teams: Vec<usize>,
    /// Whether the player chooses the stage too.
    has_stages: bool,
    /// The choices of the player, then of the allies, then of the opponents.
    /// Those of a larger battle stay for the next one.
    fighters: Vec<Side>,
    stage: Grid,
    shows_skills: bool,
    /// The row of the chosen music: 0 is that of the stage, then come the songs.
    song: usize,
    song_list: Option<SongList>,
    /// Counts up, for random choices.
    seed: u32,
    sounds: Vec<MenuSound>,
    voice: Option<u32>,
    /// The player went back from the first choice.
    is_left: bool,
}

impl SelectMenu {
    pub fn new(roster: Arc<Roster>) -> Self {
        let fighter = Side {
            is_custom: false,
            grids: [
                Grid::new(roster.cast.slots.len(), CHARACTER_COLUMNS),
                Grid::new(0, CHARACTER_COLUMNS),
            ],
            costume: 0,
        };
        Self {
            custom: None,
            step: Step::Fighter(0),
            teams: vec![1, 1],
            has_stages: true,
            fighters: vec![fighter; READY_BOXES],
            stage: Grid::new(roster.stages.len(), STAGE_COLUMNS),
            shows_skills: false,
            song: 0,
            song_list: None,
            seed: web_time::SystemTime::now()
                .duration_since(web_time::UNIX_EPOCH)
                .map_or(1, |t| t.subsec_nanos()),
            sounds: Vec::new(),
            voice: None,
            is_left: false,
            roster,
        }
    }

    /// Opens the screens again, with the last choices, for teams with this
    /// many fighters. Online it is the player alone.
    pub fn reopen(&mut self, teams: &[usize]) {
        self.teams = teams.to_vec();
        debug_assert!((1..=self.fighters.len()).contains(&self.count()));
        self.has_stages = true;
        self.step = Step::Fighter(0);
        self.shows_skills = false;
        self.song_list = None;
        self.is_left = false;
    }

    /// Opens only the characters, for one player: quests have their own stages,
    /// and in a room, the stage can be up to the host.
    pub fn reopen_without_stages(&mut self) {
        self.reopen(&[1]);
        self.has_stages = false;
    }

    fn count(&self) -> usize {
        self.teams.iter().sum()
    }

    /// Shows these created characters from now on.
    pub fn set_custom(&mut self, custom: CustomRoster) {
        let had_switch = self.has_switch();
        self.custom = Some(Arc::new(custom));
        self.fit_grids(had_switch);
    }

    /// Whether the first place of the characters is the one that switches
    /// between the cast and the created ones.
    fn has_switch(&self) -> bool {
        self.custom.is_some()
    }

    /// Makes the lists as long as what is in them.
    fn fit_grids(&mut self, had_switch: bool) {
        let switch = usize::from(self.has_switch());
        let custom = self
            .custom
            .as_ref()
            .map_or(0, |custom| custom.0.slots.len());
        let counts = [self.roster.cast.slots.len(), custom].map(|count| count + switch);
        for side in &mut self.fighters {
            side.is_custom &= switch == 1;
            for (is_custom, (grid, count)) in [false, true]
                .into_iter()
                .zip(side.grids.iter_mut().zip(counts))
            {
                let place = (grid.selected + switch).saturating_sub(usize::from(had_switch));
                let place = place.min(count.saturating_sub(1));
                if is_custom == side.is_custom && (place, count) != (grid.selected, grid.count) {
                    side.costume = 0;
                }
                grid.count = count;
                grid.select(place);
            }
        }
        // The presets of a created character can have become fewer.
        for side in 0..self.fighters.len() {
            if self.fighters[side].costume >= self.costumes(side).len() {
                self.fighters[side].costume = 0;
            }
        }
    }

    /// The sounds since the last call.
    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    /// What the character says that was confirmed since the last call.
    pub fn take_voice(&mut self) -> Option<u32> {
        self.voice.take()
    }

    /// Whether the player went back from the first choice since the last call.
    pub fn take_leave(&mut self) -> bool {
        std::mem::take(&mut self.is_left)
    }

    fn slots(&self, side: usize) -> &Slots {
        match &self.custom {
            Some(custom) if self.fighters[side].is_custom => &custom.0,
            _ => &self.roster.cast,
        }
    }

    /// None on the place that switches between the lists.
    fn costumes(&self, side: usize) -> &[Costume] {
        let place = self.fighters[side].grid().selected;
        let slot = place.checked_sub(usize::from(self.has_switch()));
        let slot = slot.and_then(|slot| self.slots(side).slots.get(slot));
        slot.map_or(&[], Vec::as_slice)
    }

    fn chosen(&self, side: usize) -> Option<&Costume> {
        self.costumes(side).get(self.fighters[side].costume)
    }

    /// The fighter that is being chosen, if one is.
    pub fn fighter(&self) -> Option<&Fighter> {
        match self.step {
            Step::Fighter(side) => Some(&self.chosen(side)?.fighter),
            Step::Stage => None,
        }
    }

    /// Whether the place is selected that switches between the cast and the
    /// created characters.
    pub fn is_on_switch(&self) -> bool {
        matches!(self.step, Step::Fighter(side) if self.chosen(side).is_none())
    }

    /// What to draw.
    pub fn view(&self) -> SelectView {
        let Step::Fighter(side) = self.step else {
            return SelectView::Stages(StageView {
                stages: self.roster.stages.clone(),
                first_column: self.stage.first_column,
                selected: self.stage.selected,
                name: self.roster.stage_names[self.stage.selected].clone(),
                list: self.song_list.map(|_| SONGS_TITLE),
            });
        };
        let Side {
            is_custom, costume, ..
        } = self.fighters[side];
        let grid = self.fighters[side].grid();
        let chosen = self.chosen(side);
        let name = match (chosen, is_custom) {
            (Some(chosen), _) => &chosen.name,
            (None, false) => CUSTOM_CHARACTERS,
            (None, true) => CAST_CHARACTERS,
        };
        let slots = self.slots(side);
        let is_done = |other: usize| {
            let chosen = (other < side).then(|| self.chosen(other)).flatten();
            chosen.map(|chosen| face(&chosen.fighter))
        };
        let skills = || chosen.map_or(Vec::new(), |chosen| chosen.details.skills.clone());
        SelectView::Characters(CharacterView {
            faces: match self.has_switch() {
                true => slots.faces_after_switch.clone(),
                false => slots.faces.clone(),
            },
            first_column: grid.first_column,
            selected: grid.selected,
            name: name.to_owned(),
            costume_name: chosen.map_or(String::new(), |chosen| chosen.costume_name.clone()),
            costumes: self.costumes(side).len(),
            costume,
            side,
            chosen: (0..self.count()).map(is_done).collect(),
            teams: self.teams.clone(),
            skills: self.shows_skills.then(skills),
            chart: chosen.and_then(|chosen| chosen.details.chart),
        })
    }

    /// The list of music over the screen, if it is open.
    pub fn page(&self) -> Option<Page> {
        self.song_page().map(|page| Page::Options(Box::new(page)))
    }

    fn song_page(&self) -> Option<Options> {
        let list = self.song_list?;
        let songs = self.roster.songs.iter().map(|(_, name)| name.as_str());
        let row = |(row, label): (usize, &str)| Row {
            label: label.to_owned(),
            icon: None,
            value: Value::Check(row == self.song),
            is_on: true,
        };
        Some(Options {
            kind: Kind::Choices,
            title: None,
            emblem: None,
            subtitle: SONGS_TITLE.into(),
            tab: None,
            rows: ["Default"]
                .into_iter()
                .chain(songs)
                .enumerate()
                .map(row)
                .collect(),
            selected: list.selected,
            first: list.first,
            description: "Change the background music for battles.".into(),
            hints: vec![Hint::Confirm, Hint::Return],
            pushed: None,
            dialog: None,
            chart: None,
            palette: None,
            search: None,
            demonstration: None,
            soul: None,
            teams: None,
            quests: None,
            online: None,
        })
    }

    pub fn is_list_open(&self) -> bool {
        self.song_list.is_some()
    }

    /// The row of the open list at this place of a screen of `size` pixels.
    pub fn row_at(&self, place: [f32; 2], size: (u32, u32)) -> Option<usize> {
        match self.song_page()?.target_at(place, size)? {
            options::Target::Row(row) => Some(row),
            _ => None,
        }
    }

    fn open_songs(&mut self) {
        // Without a sound, as in the game.
        let count = self.roster.songs.len() + 1;
        self.song_list = Some(SongList {
            selected: self.song,
            first: Kind::Choices.first_shown(0, self.song, count),
        });
    }

    fn select_song(&mut self, row: usize) {
        let count = self.roster.songs.len() + 1;
        if let Some(list) = &mut self.song_list
            && list.selected != row
        {
            list.selected = row;
            list.first = Kind::Choices.first_shown(list.first, row, count);
            self.sounds.push(MenuSound::Move);
        }
    }

    fn press_in_songs(&mut self, press: Press, SongList { selected, .. }: SongList) {
        let count = self.roster.songs.len() + 1;
        match press {
            Press::Up => self.select_song((selected + count - 1) % count),
            Press::Down => self.select_song((selected + 1) % count),
            Press::Confirm => {
                self.song = selected;
                self.song_list = None;
                self.sounds.push(MenuSound::Confirm);
            }
            Press::Back => {
                self.song_list = None;
                self.sounds.push(MenuSound::Cancel);
            }
            _ => {}
        }
    }

    /// The mouse moved to this row of the open list.
    pub fn point_at_row(&mut self, row: Option<usize>) {
        if let Some(row) = row {
            self.select_song(row);
        }
    }

    /// A mouse button went down on this row of the open list, or on a hint.
    pub fn click_row(&mut self, button: MouseButton, row: Option<usize>, hint: Option<Hint>) {
        let press = match button {
            MouseButton::Right => Some(Press::Back),
            MouseButton::Left => hint.and_then(Press::of_hint).or_else(|| {
                let list = self.song_list.as_mut()?;
                list.selected = row?;
                Some(Press::Confirm)
            }),
            _ => None,
        };
        if let Some(press) = press {
            self.press(press);
        }
    }

    fn grid(&mut self) -> &mut Grid {
        match self.step {
            Step::Fighter(side) => self.fighters[side].grid_mut(),
            Step::Stage => &mut self.stage,
        }
    }

    /// Changes the place, and with it goes back to the first costume.
    fn change(&mut self, how: impl FnOnce(&mut Grid)) {
        let grid = self.grid();
        let before = *grid;
        how(grid);
        let after = *grid;
        if after.selected != before.selected
            && let Step::Fighter(side) = self.step
        {
            self.fighters[side].costume = 0;
        }
        if after != before {
            self.sounds.push(MenuSound::Move);
        }
    }

    fn set_costume(&mut self, costume: usize) {
        if let Step::Fighter(side) = self.step
            && costume != self.fighters[side].costume
        {
            self.fighters[side].costume = costume;
            self.sounds.push(MenuSound::Move);
        }
    }

    /// A key went down, or `repeat`s because it is held.
    pub fn press_key(&mut self, code: KeyCode, repeat: bool) -> Option<Match> {
        self.press(Press::of_key(code, repeat)?)
    }

    /// What a pad did in one frame.
    pub fn press_pad(&mut self, input: PadInput) -> Option<Match> {
        let direction = input.direction.and_then(|direction| {
            Some(match direction {
                crate::pause::Press::Up => Press::Up,
                crate::pause::Press::Down => Press::Down,
                crate::pause::Press::Left => Press::Left,
                crate::pause::Press::Right => Press::Right,
                _ => return None,
            })
        });
        let pressed = BUTTONS.iter().filter(|(b, _)| input.pressed & b != 0);
        let presses = direction
            .into_iter()
            .chain(pressed.map(|(_, press)| *press));
        presses
            .collect::<Vec<_>>()
            .into_iter()
            .find_map(|press| self.press(press))
    }

    pub fn press(&mut self, press: Press) -> Option<Match> {
        if let Some(list) = self.song_list {
            self.press_in_songs(press, list);
            return None;
        }
        match press {
            Press::Music => {
                if self.step == Step::Stage && !self.roster.songs.is_empty() {
                    self.open_songs();
                }
            }
            Press::Up => self.change(|grid| grid.step(-1, 0)),
            Press::Down => self.change(|grid| grid.step(1, 0)),
            Press::Left => self.change(|grid| grid.step(0, -1)),
            Press::Right => self.change(|grid| grid.step(0, 1)),
            Press::Random => self.pick_any(),
            Press::Confirm => return self.confirm(),
            Press::Back => self.go_back(),
            Press::Skill => {
                if self.step != Step::Stage {
                    // Without a sound, in the game too.
                    self.shows_skills = !self.shows_skills;
                }
            }
            Press::Costume(by) => {
                if let Step::Fighter(side) = self.step
                    && !self.is_on_switch()
                {
                    let count = self.costumes(side).len() as i32;
                    let costume = self.fighters[side].costume as i32 + by;
                    self.set_costume(costume.rem_euclid(count) as usize);
                }
            }
        }
        None
    }

    fn random(&mut self) -> usize {
        // Steps of a full cycle of numbers (Numerical Recipes).
        self.seed = self
            .seed
            .wrapping_mul(1_664_525)
            .wrapping_add(1_013_904_223);
        (self.seed >> 8) as usize
    }

    fn pick_any(&mut self) {
        let random = self.random();
        // Not the place that switches between the lists.
        let first = usize::from(self.step != Step::Stage && self.has_switch());
        self.change(|grid| {
            let count = grid.count - first;
            let place = match grid.selected.checked_sub(first) {
                // Another one than now.
                Some(now) if count > 1 => (now + 1 + random % (count - 1)) % count,
                None if count > 0 => random % count,
                _ => return,
            };
            grid.select(first + place);
        });
    }

    fn confirm(&mut self) -> Option<Match> {
        self.sounds.push(MenuSound::Confirm);
        if let Step::Fighter(side) = self.step {
            let random = self.random();
            let Some(chosen) = self.chosen(side) else {
                // Its place in the other list is the first one too.
                let side = &mut self.fighters[side];
                side.is_custom = !side.is_custom;
                side.grid_mut().select(0);
                return None;
            };
            let voices = &chosen.voices;
            self.voice = voices.get(random % voices.len().max(1)).copied();
        }
        match self.step {
            Step::Fighter(side) if side + 1 < self.count() => self.step = Step::Fighter(side + 1),
            Step::Fighter(_) if self.has_stages => {
                self.shows_skills = false;
                self.step = Step::Stage;
            }
            Step::Fighter(_) | Step::Stage => return Some(self.chosen_match()),
        }
        None
    }

    fn chosen_match(&self) -> Match {
        let fighters = (0..self.count()).filter_map(|side| self.chosen(side));
        let song = self.song.checked_sub(1).filter(|_| self.has_stages);
        Match {
            teams: self.teams.clone(),
            fighters: fighters.map(|chosen| chosen.fighter.clone()).collect(),
            stage: self.roster.stages[self.stage.selected].0.to_owned(),
            music: song.map(|song| self.roster.songs[song].0),
        }
    }

    fn go_back(&mut self) {
        match self.step {
            // The game goes back to the lobby.
            Step::Fighter(0) => self.is_left = true,
            Step::Fighter(side) => self.step = Step::Fighter(side - 1),
            Step::Stage => self.step = Step::Fighter(self.count() - 1),
        }
        self.sounds.push(MenuSound::Cancel);
    }

    /// The mouse moved to this.
    pub fn point(&mut self, target: Option<Target>) {
        if let Some(Target::Tile(index)) = target {
            self.change(|grid| grid.select(index));
        }
    }

    /// A mouse button went down on this, or on a hint.
    pub fn click(
        &mut self,
        button: MouseButton,
        target: Option<Target>,
        hint: Option<Hint>,
    ) -> Option<Match> {
        match button {
            MouseButton::Left => {}
            MouseButton::Right => return self.press(Press::Back),
            _ => return None,
        }
        if let Some(press) = hint.and_then(Press::of_hint) {
            return self.press(press);
        }
        match target? {
            Target::Tile(index) => {
                let sounds = self.sounds.len();
                self.change(|grid| grid.select(index));
                // One click makes one sound.
                self.sounds.truncate(sounds);
                return self.confirm();
            }
            Target::Costume(costume) => self.set_costume(costume),
            Target::Arrow(by) => self.scroll(by),
            Target::CostumeStep(by) => return self.press(Press::Costume(by)),
        }
        None
    }

    /// The mouse wheel turned while Shift is held: goes through the costumes of
    /// the character. Without a character it moves the list.
    pub fn scroll_costumes(&mut self, by: i32) {
        match self.step {
            Step::Fighter(_) => {
                self.press(Press::Costume(by));
            }
            Step::Stage => self.scroll(by),
        }
    }

    /// The mouse wheel turned, or an arrow was clicked: moves the list by this
    /// many columns.
    pub fn scroll(&mut self, by: i32) {
        if let Some(list) = &mut self.song_list {
            // The selected row stays at its place on the screen.
            let last = Kind::Choices.last_first(self.roster.songs.len() + 1);
            let first = list.first.saturating_add_signed(by as isize).min(last);
            list.selected = list.selected + first - list.first;
            list.first = first;
            return;
        }
        self.change(|grid| {
            grid.scroll(by);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::chara_select::SelectSlot;

    fn menu(characters: usize) -> SelectMenu {
        let costume = |i: usize, costume: u32| SelectCostume {
            code: format!("C{i:02}"),
            costume,
            preset: 0,
            voices: vec![2 * i as u32, 2 * i as u32 + 1],
            keys: 1,
            is_hidden: false,
            is_festival: false,
        };
        let slots = (0..characters).map(|i| SelectSlot {
            costumes: (0..3).map(|c| costume(i, c)).collect(),
        });
        let table = SelectTable {
            slots: slots.collect(),
        };
        let stages = vec![("BFten", 23), ("BFsei", 15), ("BFkoh", 12), ("BFpln", 1)];
        let roster = Roster::new(&table, stages, &SelectNames::default(), |c| Details {
            skill_ids: Some([c.costume as i16; SLOT_COUNT]),
            super_soul: Some(30),
            ..Details::default()
        });
        SelectMenu::new(Arc::new(roster.unwrap()))
    }

    /// A fighter of [`menu`]'s cast, with all its skills.
    fn cast(code: &str, costume: u32) -> Fighter {
        Fighter {
            others: OtherSkills {
                ids: Some([costume as i16; SLOT_COUNT]),
                ..OtherSkills::NONE
            },
            super_soul: Some(30),
            ..Fighter::new(code, costume)
        }
    }

    #[test]
    fn a_confirmed_character_says_one_of_its_lines() {
        let mut heard = std::collections::BTreeSet::new();
        for seed in 0..40 {
            let mut menu = menu(9);
            menu.seed = seed;
            menu.press(Press::Down);
            assert_eq!(menu.take_voice(), None);
            menu.press(Press::Confirm);
            heard.extend(menu.take_voice());
            assert_eq!(menu.take_voice(), None);
        }
        assert_eq!(heard.into_iter().collect::<Vec<_>>(), [2, 3]);
    }

    fn selected(menu: &SelectMenu) -> (usize, usize) {
        let mut menu = menu.clone();
        (menu.grid().selected, menu.grid().first_column)
    }

    #[test]
    fn moves_around_the_edges() {
        // Nine columns; the last one has one place.
        let mut menu = menu(25);
        let mut go = |press| {
            menu.press(press);
            selected(&menu)
        };
        assert_eq!(go(Press::Down), (1, 0));
        assert_eq!(go(Press::Down), (2, 0));
        assert_eq!(go(Press::Down), (3, 0));
        assert_eq!(go(Press::Up), (2, 0));
        // Row 2 ends at column 7, and goes on in row 0.
        for _ in 0..6 {
            go(Press::Right);
        }
        assert_eq!(go(Press::Right), (23, 1));
        assert_eq!(go(Press::Right), (0, 0));
        // The first place's neighbour on the left is the last row's end.
        assert_eq!(go(Press::Left), (23, 1));
        assert_eq!(go(Press::Down), (24, 2));
        assert_eq!(go(Press::Down), (0, 0));
    }

    #[test]
    fn costumes_go_around_and_start_over() {
        let mut menu = menu(4);
        menu.press(Press::Costume(-1));
        assert_eq!(menu.fighters[0].costume, 2);
        menu.press(Press::Costume(1));
        assert_eq!(menu.fighters[0].costume, 0);
        menu.click(MouseButton::Left, Some(Target::Costume(1)), None);
        menu.press(Press::Down);
        assert_eq!(menu.fighters[0].costume, 0);
    }

    #[test]
    fn two_characters_and_a_stage_make_a_match() {
        let mut menu = menu(4);
        menu.press(Press::Costume(1));
        assert_eq!(menu.press(Press::Confirm), None);
        menu.press(Press::Right);
        assert_eq!(menu.press(Press::Confirm), None);
        // Back to the opponent, whose choice is still there, and on again.
        menu.press(Press::Back);
        assert_eq!(menu.step, Step::Fighter(1));
        menu.press(Press::Confirm);
        assert!(matches!(menu.view(), SelectView::Stages(_)));
        let result = menu.click(MouseButton::Left, Some(Target::Tile(2)), None);
        let result = result.unwrap();
        assert_eq!(result.fighters, [cast("C00", 1), cast("C03", 0)]);
        assert_eq!(result.stage, "BFkoh");
        let sounds = menu.take_sounds();
        assert_eq!(sounds.last(), Some(&MenuSound::Confirm));
        menu.reopen(&[1, 1]);
        assert_eq!(menu.fighters[0].costume, 1);
    }

    #[test]
    fn a_team_battle_needs_everyone() {
        for teams in [&[2, 2][..], &[3, 3], &[1, 4], &[1, 2, 1, 1]] {
            let count = teams.iter().sum();
            let mut menu = menu(4);
            menu.reopen(teams);
            for side in 0..count {
                assert_eq!(menu.step, Step::Fighter(side));
                let SelectView::Characters(view) = menu.view() else {
                    panic!("characters");
                };
                assert_eq!(view.chosen.len(), count);
                assert_eq!(view.teams, teams);
                assert_eq!(view.chosen.iter().flatten().count(), side);
                for _ in 0..side % 4 {
                    menu.press(Press::Down);
                }
                assert_eq!(menu.press(Press::Confirm), None);
            }
            // One step back at a time.
            menu.press(Press::Back);
            menu.press(Press::Back);
            assert_eq!(menu.step, Step::Fighter(count - 2));
            menu.press(Press::Confirm);
            menu.press(Press::Confirm);
            let result = menu.press(Press::Confirm).unwrap();
            assert_eq!(result.teams, teams);
            let codes = result.fighters.iter().map(|f| f.code.as_str());
            let wanted = ["C00", "C01", "C02", "C03", "C00", "C01"];
            assert_eq!(codes.collect::<Vec<_>>(), wanted[..count]);
        }
    }

    fn custom(names: &[&str]) -> CustomRoster {
        let character = |name: &&str| {
            let mut character = Character::new(name, toki_formats::avatar::Race::Namekian);
            character.presets[3].skills[0] = 7;
            Arc::new(character)
        };
        CustomRoster::new(names.iter().map(character), |_, _| Details::default())
    }

    fn name(menu: &SelectMenu) -> String {
        match menu.view() {
            SelectView::Characters(view) => view.name,
            SelectView::Stages(view) => view.name,
        }
    }

    #[test]
    fn the_first_place_switches_to_the_created_characters_and_back() {
        let mut menu = menu(4);
        menu.press(Press::Down);
        menu.set_custom(custom(&["Ann", "Ben"]));
        // The choice stays the same, one place further on.
        assert_eq!(name(&menu), "C01");
        assert_eq!(selected(&menu).0, 2);
        menu.press(Press::Up);
        menu.press(Press::Up);
        assert!(menu.is_on_switch());
        assert_eq!(
            (name(&menu), menu.fighter()),
            (CUSTOM_CHARACTERS.into(), None)
        );
        assert_eq!(menu.press(Press::Costume(1)), None);

        assert_eq!(menu.press(Press::Confirm), None);
        assert_eq!(menu.step, Step::Fighter(0));
        assert_eq!(name(&menu), CAST_CHARACTERS);
        menu.press(Press::Down);
        assert_eq!(name(&menu), "Ann");
        // Of its eight presets only one differs from the first.
        menu.press(Press::Costume(-1));
        assert_eq!(menu.fighter().unwrap().preset, 3);
        for _ in 0..20 {
            menu.press(Press::Random);
            assert!(!menu.is_on_switch());
        }

        // The opponent has a choice of its own.
        menu.press(Press::Confirm);
        assert_eq!(name(&menu), "C00");
        menu.press(Press::Confirm);
        let result = menu.press(Press::Confirm).unwrap();
        assert!(result.fighters[0].created.is_some());
        assert_eq!(result.fighters[1], cast("C00", 0));

        // One of them was deleted meanwhile.
        menu.reopen(&[1, 1]);
        menu.set_custom(custom(&[]));
        assert!(menu.is_on_switch());
        menu.press(Press::Random);
        menu.press(Press::Down);
        assert!(menu.is_on_switch());
        menu.press(Press::Confirm);
        assert_eq!(name(&menu), CUSTOM_CHARACTERS);
    }

    #[test]
    fn online_there_are_created_characters_too() {
        let mut menu = menu(4);
        menu.set_custom(custom(&["Ann"]));
        menu.press(Press::Up);
        menu.press(Press::Confirm);
        menu.press(Press::Down);
        assert_eq!(name(&menu), "Ann");
        menu.reopen(&[1]);
        assert_eq!(name(&menu), "Ann");
        menu.press(Press::Confirm);
        let result = menu.press(Press::Confirm).unwrap();
        assert_eq!(result.fighters.len(), 1);
        assert_eq!(result.fighters[0].created.as_ref().unwrap().name, "Ann");
    }

    #[test]
    fn online_everybody_chooses_only_for_themselves() {
        let mut menu = menu(4);
        menu.reopen(&[1]);
        menu.press(Press::Down);
        assert_eq!(menu.press(Press::Confirm), None);
        assert_eq!(menu.step, Step::Stage);
        menu.press(Press::Back);
        assert_eq!(menu.step, Step::Fighter(0));
        menu.press(Press::Confirm);
        let result = menu.press(Press::Confirm).unwrap();
        assert_eq!(result.fighters, [cast("C01", 0)]);
        // The search can be cancelled, and the stage is still being chosen.
        assert_eq!(menu.step, Step::Stage);
    }

    #[test]
    fn a_quest_begins_after_the_character() {
        let mut menu = menu(4);
        menu.reopen_without_stages();
        menu.press(Press::Down);
        let result = menu.press(Press::Confirm).unwrap();
        assert_eq!(result.fighters, [cast("C01", 0)]);
        menu.reopen(&[1]);
        assert_eq!(menu.press(Press::Confirm), None);
        assert_eq!(menu.step, Step::Stage);
    }

    #[test]
    fn the_wheel_moves_the_list() {
        let mut menu = menu(25);
        menu.scroll(-1);
        assert!(menu.take_sounds().is_empty());
        menu.scroll(5);
        assert_eq!(selected(&menu), (6, 2));
        assert_eq!(menu.take_sounds(), [MenuSound::Move]);
    }

    #[test]
    fn music_is_chosen_from_its_list() {
        let mut menu = menu(4);
        menu.press(Press::Confirm);
        menu.press(Press::Confirm);
        // Without music there is no list.
        menu.press(Press::Music);
        assert!(!menu.is_list_open());

        let songs = (30..50).map(|cue| (cue, format!("Song {cue}")));
        let roster = Arc::into_inner(menu.roster).unwrap();
        menu.roster = Arc::new(roster.with_songs(songs.collect()));
        menu.take_sounds();
        menu.press(Press::Music);
        assert_eq!(menu.take_sounds(), []);
        // Up from the first row goes to the last, which is brought into view.
        menu.press(Press::Up);
        let page = menu.song_page().unwrap();
        assert_eq!((page.rows.len(), page.selected, page.first), (21, 20, 13));
        menu.scroll(-3);
        assert_eq!(menu.song_page().unwrap().selected, 17);
        assert_eq!(menu.press(Press::Confirm), None);
        assert!(!menu.is_list_open());

        // Going back keeps the choice.
        menu.press(Press::Music);
        menu.press(Press::Down);
        menu.press(Press::Back);
        assert_eq!(menu.press(Press::Confirm).unwrap().music, Some(46));
    }

    #[test]
    fn random_never_stays() {
        let mut menu = menu(5);
        for _ in 0..50 {
            let before = selected(&menu).0;
            menu.press(Press::Random);
            assert_ne!(selected(&menu).0, before);
        }
    }
}

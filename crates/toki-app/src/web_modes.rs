//! The mode select of the browser version. It is there before any of the
//! game's files: the player opens them from its first row, and the modes that
//! need them are grey until then. Otherwise it is like `modes.rs`.

use toki_audio::battle::MenuSound;
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{Emblem, Kind, Options, Row, Target, Value};
use toki_render::title::MODE_SELECT;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::pause::{PadInput, Press};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Modes,
    Battle,
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Open(Page),
    Files,
    /// The same with the plain file window.
    PlainFiles,
    Training,
    /// With this many fighters on each side.
    Battle(usize),
    Options,
    /// Only the desktop version has it.
    Missing,
}

struct Line {
    label: &'static str,
    description: &'static str,
    action: Action,
}

const fn line(label: &'static str, description: &'static str, action: Action) -> Line {
    Line {
        label,
        description,
        action,
    }
}

const NOT_YET: &str = "The browser version can't do this yet.";
const NEEDS_FILES: &str = "Choose Open Data Files first. This needs the files of your own game.";

const PLAIN_FILES: Line = line(
    "Open Without Remembering",
    "For folders that the browser protects, such as Program Files. You pick the files again next time.",
    Action::PlainFiles,
);

const MODES: [Line; 6] = [
    line("Open Data Files", "", Action::Files),
    line(
        "Training",
        "Practice on any stage, against an opponent of your choice.",
        Action::Training,
    ),
    line(
        "Battle",
        "Fight a match, until one side is down.",
        Action::Open(Page::Battle),
    ),
    line("Quests", NOT_YET, Action::Missing),
    line("Create Character", NOT_YET, Action::Missing),
    line(
        "Options",
        "Change the controls, the camera and the volume.",
        Action::Options,
    ),
];

const BATTLE: [Line; 2] = [
    line(
        "Offline",
        "Fight computer opponents on any stage, alone or with allies.",
        Action::Open(Page::Offline),
    ),
    line("Online", NOT_YET, Action::Missing),
];

const OFFLINE: [Line; 4] = [
    line(
        "1 vs 1",
        "Choose two characters: yours and your opponent.",
        Action::Battle(1),
    ),
    line(
        "2 vs 2",
        "Choose four characters: yours, your ally and two opponents.",
        Action::Battle(2),
    ),
    line(
        "3 vs 3",
        "Choose six characters: yours, two allies and three opponents.",
        Action::Battle(3),
    ),
    line("Custom Teams", NOT_YET, Action::Missing),
];

impl Page {
    fn lines(self) -> &'static [Line] {
        match self {
            Self::Modes => &MODES,
            Self::Battle => &BATTLE,
            Self::Offline => &OFFLINE,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Modes => "Choose a mode",
            Self::Battle => "Battle",
            Self::Offline => "Offline",
        }
    }
}

/// How far the game's files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Files {
    /// Nothing was picked yet.
    None,
    /// Those of an earlier visit are known, but the browser wants to ask.
    Remembered,
    Reading,
    /// With what there is to say about them.
    Ready(String),
    /// What is missing or went wrong.
    Problem(String),
}

/// What the player chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// On to the file window. The browser only opens it at once, while the
    /// press counts.
    OpenFiles {
        is_plain: bool,
    },
    /// On to the character select.
    Training,
    /// The same, for a match of teams with this many fighters.
    Battle(Vec<usize>),
    Options,
}

/// The mode select, with the last choices.
#[derive(Debug, Clone)]
pub struct ModeMenu {
    page: Page,
    selected: usize,
    /// The pages before this one, and what was selected there.
    before: Vec<(Page, usize)>,
    files: Files,
    /// Whether the plain file window is offered too.
    has_plain: bool,
    sounds: Vec<MenuSound>,
}

impl ModeMenu {
    pub fn new() -> Self {
        Self {
            page: Page::Modes,
            selected: 0,
            before: Vec::new(),
            files: Files::None,
            has_plain: false,
            sounds: Vec::new(),
        }
    }

    pub fn set_files(&mut self, files: Files) {
        self.files = files;
    }

    /// From then on the plain file window is in the menu. The browser may have
    /// refused the folder in the other one.
    pub fn offer_plain_files(&mut self) {
        if !self.has_plain {
            self.has_plain = true;
            // It comes second.
            if self.page == Page::Modes && self.selected > 0 {
                self.selected += 1;
            }
            if let Some((_, selected)) = self.before.first_mut() {
                *selected += 1;
            }
        }
    }

    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    fn lines(&self) -> impl Iterator<Item = &'static Line> {
        let is_plain = self.page == Page::Modes && self.has_plain;
        let (first, rest) = self.page.lines().split_at(1);
        let plain = is_plain.then_some(&PLAIN_FILES);
        first.iter().chain(plain).chain(rest)
    }

    fn line(&self) -> &'static Line {
        self.lines().nth(self.selected).expect("a selected row")
    }

    fn is_on(&self, action: Action) -> bool {
        match action {
            Action::Options => true,
            Action::Files | Action::PlainFiles => self.files != Files::Reading,
            Action::Missing => false,
            _ => matches!(self.files, Files::Ready(_)),
        }
    }

    fn description(&self) -> String {
        let line = self.line();
        match (line.action, &self.files) {
            (Action::Files | Action::PlainFiles, Files::Reading) => {
                "Reading the files. This can take a while.".into()
            }
            (Action::Files | Action::PlainFiles, Files::Problem(problem)) => problem.clone(),
            (Action::Files, Files::None) => {
                "Select data.cpk and data1.cpk, plus data0.cpk for voices and Steam's .json for DLC."
                    .into()
            }
            (Action::Files, Files::Remembered) => {
                "Use the files of your last visit again. The browser asks for your permission."
                    .into()
            }
            (Action::Files, Files::Ready(about)) => about.clone(),
            (Action::Missing | Action::Options | Action::PlainFiles, _) => line.description.into(),
            _ if !self.is_on(line.action) => NEEDS_FILES.into(),
            _ => line.description.into(),
        }
    }

    fn emblem(&self) -> Emblem {
        match (self.page, self.line().label) {
            (Page::Modes, "Training") => Emblem::MeditatingFighter,
            (Page::Modes, "Quests") => Emblem::Scroll,
            (Page::Modes, "Create Character") => Emblem::KanjiMartial,
            (Page::Modes, "Options") => Emblem::VoteBox,
            (Page::Modes, "Battle") | (Page::Battle | Page::Offline, _) => Emblem::Versus,
            _ => Emblem::Folder,
        }
    }

    fn options(&self) -> Options {
        let row = |line: &Line| Row {
            label: line.label.to_owned(),
            icon: None,
            value: Value::None,
            is_on: self.is_on(line.action),
        };
        let mut hints = vec![Hint::Confirm];
        if self.page != Page::Modes {
            hints.push(Hint::Return);
        }
        Options {
            kind: Kind::Pages,
            title: Some(MODE_SELECT),
            emblem: Some(self.emblem()),
            subtitle: self.page.name().into(),
            tab: None,
            rows: self.lines().map(row).collect(),
            selected: self.selected,
            first: 0,
            description: self.description().into(),
            hints,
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
        }
    }

    /// What to draw.
    pub fn view(&self) -> MenuPage {
        MenuPage::Options(Box::new(self.options()))
    }

    pub fn press_key(&mut self, code: KeyCode, repeat: bool) -> Option<Choice> {
        self.press(Press::of_key(code, repeat)?)
    }

    pub fn press_pad(&mut self, input: PadInput) -> Option<Choice> {
        input.presses().find_map(|press| self.press(press))
    }

    pub fn press(&mut self, press: Press) -> Option<Choice> {
        match press {
            Press::Up => self.step(-1),
            Press::Down => self.step(1),
            Press::Confirm => return self.confirm(),
            Press::Back => {
                if let Some(before) = self.before.pop() {
                    (self.page, self.selected) = before;
                    self.sounds.push(MenuSound::Cancel);
                }
            }
            Press::Left | Press::Right | Press::Default | Press::Clear => {}
        }
        None
    }

    /// The mouse moved to this place of a screen of `size` pixels.
    pub fn point(&mut self, place: [f32; 2], size: (u32, u32)) {
        if let Some(Target::Row(row)) = self.options().target_at(place, size)
            && row != self.selected
        {
            self.selected = row;
            self.sounds.push(MenuSound::Move);
        }
    }

    /// A mouse button went down at this place, or on a hint.
    pub fn click_at(
        &mut self,
        button: MouseButton,
        place: [f32; 2],
        size: (u32, u32),
        hint: Option<Hint>,
    ) -> Option<Choice> {
        match (button, hint) {
            (MouseButton::Left, Some(hint)) => self.press(Press::of_hint(hint)),
            (MouseButton::Left, None) => {
                let Target::Row(row) = self.options().target_at(place, size)? else {
                    return None;
                };
                self.selected = row;
                self.confirm()
            }
            (MouseButton::Right, _) => self.press(Press::Back),
            _ => None,
        }
    }

    /// Moves the selection, around the ends.
    fn step(&mut self, by: i32) {
        let count = self.lines().count() as i32;
        self.selected = (self.selected as i32 + by).rem_euclid(count) as usize;
        self.sounds.push(MenuSound::Move);
    }

    fn confirm(&mut self) -> Option<Choice> {
        let action = self.line().action;
        if !self.is_on(action) {
            return None;
        }
        self.sounds.push(MenuSound::Confirm);
        Some(match action {
            Action::Open(page) => {
                self.before.push((self.page, self.selected));
                (self.page, self.selected) = (page, 0);
                return None;
            }
            Action::Files => Choice::OpenFiles { is_plain: false },
            Action::PlainFiles => Choice::OpenFiles { is_plain: true },
            Action::Training => Choice::Training,
            Action::Battle(size) => Choice::Battle(vec![size; 2]),
            Action::Options => Choice::Options,
            Action::Missing => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(menu: &ModeMenu) -> Vec<(String, bool)> {
        let rows = menu.options().rows.into_iter();
        rows.map(|row| (row.label, row.is_on)).collect()
    }

    fn labels_on(menu: &ModeMenu) -> Vec<String> {
        let rows = rows(menu).into_iter();
        rows.filter(|(_, is_on)| *is_on).map(|(l, _)| l).collect()
    }

    #[test]
    fn nothing_can_be_played_without_the_files() {
        let mut menu = ModeMenu::new();
        assert_eq!(labels_on(&menu), ["Open Data Files", "Options"]);
        let open = Some(Choice::OpenFiles { is_plain: false });
        assert_eq!(menu.press(Press::Confirm), open);
        for _ in 0..4 {
            menu.press(Press::Down);
            assert_eq!(menu.press(Press::Confirm), None);
            assert_eq!(menu.page, Page::Modes);
            assert!(!menu.options().description.is_empty());
        }
        menu.press(Press::Down);
        assert_eq!(menu.press(Press::Confirm), Some(Choice::Options));
        menu.set_files(Files::Reading);
        assert_eq!(labels_on(&menu), ["Options"]);
    }

    #[test]
    fn the_files_open_training_and_battles() {
        let mut menu = ModeMenu::new();
        menu.set_files(Files::Ready("They are open.".into()));
        assert_eq!(
            labels_on(&menu),
            ["Open Data Files", "Training", "Battle", "Options"]
        );
        menu.press(Press::Down);
        assert_eq!(menu.press(Press::Confirm), Some(Choice::Training));
        menu.press(Press::Down);
        for _ in 0..2 {
            assert_eq!(menu.press(Press::Confirm), None);
        }
        menu.press(Press::Down);
        assert_eq!(menu.press(Press::Confirm), Some(Choice::Battle(vec![2, 2])));
        menu.press(Press::Back);
        menu.press(Press::Back);
        assert_eq!((menu.page, menu.line().label), (Page::Modes, "Battle"));
    }

    #[test]
    fn the_plain_file_window_comes_second_and_keeps_the_selection() {
        let mut menu = ModeMenu::new();
        menu.press(Press::Down);
        menu.offer_plain_files();
        menu.offer_plain_files();
        assert_eq!(menu.line().label, "Training");
        menu.press(Press::Up);
        let open = Some(Choice::OpenFiles { is_plain: true });
        assert_eq!(menu.press(Press::Confirm), open);
        assert_eq!(rows(&menu).len(), MODES.len() + 1);
    }

    /// Only the files are added, and a page can't close the game.
    #[test]
    fn the_rows_are_those_of_the_desktop_version() {
        let labels = |lines: &[Line]| lines.iter().map(|line| line.label).collect::<Vec<_>>();
        let [mut modes, battle, offline] = crate::modes::names();
        assert_eq!(modes.pop(), Some("Close Game"));
        assert_eq!(labels(&MODES[1..]), modes);
        assert_eq!(labels(&BATTLE), battle);
        assert_eq!(labels(&OFFLINE), offline);
    }

    #[test]
    fn a_click_confirms_a_row() {
        let size = (1280, 720);
        let mut menu = ModeMenu::new();
        let place = (0..720).map(|y| [340.0, y as f32]).find(|&place| {
            let target = menu.options().target_at(place, size);
            target == Some(Target::Row(MODES.len() - 1))
        });
        let place = place.unwrap();
        menu.point(place, size);
        assert_eq!(menu.line().label, "Options");
        let chosen = menu.click_at(MouseButton::Left, place, size, None);
        assert_eq!(chosen, Some(Choice::Options));
    }
}

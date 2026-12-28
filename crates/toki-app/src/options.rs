//! The options of the pause menu: what is on their pages, and what a press or
//! a click does there. [`toki_render::options`] draws them.
//!
//! The pages, rows and texts are those of the game's options in training. What the
//! engine has nothing for is left out, except for the buttons of the controls.

use toki_audio::battle::MenuSound;
use toki_audio::mixer::Volumes;
use toki_render::menu::Hint;
use toki_render::options::{Kind, Options, Pushed, Row, Target, Value};
use toki_sim::input::pad;
use toki_sim::{ButtonMap, CameraOptions};
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::controls::{ControlSettings, Key, PAD_NAMES};
use crate::pause::Press;

/// Steps of a volume and of the camera's speed.
pub const VOLUME_STEPS: u8 = 5;
const SPEED_STEPS: u8 = 10;
/// What the options change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub camera: CameraOptions,
    /// Volumes in fifths.
    pub music: u8,
    pub effects: u8,
    pub voices: u8,
}

impl Settings {
    pub fn new(camera: CameraOptions, volumes: Volumes) -> Self {
        let steps = |volume: f32| (volume * f32::from(VOLUME_STEPS)).round() as u8;
        Self {
            camera,
            music: steps(volumes.music),
            effects: steps(volumes.effects),
            voices: steps(volumes.voices),
        }
    }

    /// These settings on top of the volumes from before.
    pub fn volumes(&self, before: Volumes) -> Volumes {
        let volume = |steps| f32::from(steps) / f32::from(VOLUME_STEPS);
        Volumes {
            music: volume(self.music),
            effects: volume(self.effects),
            voices: volume(self.voices),
            ..before
        }
    }

    /// What differs from `before`, by the names it is saved under.
    pub fn changes_since(&self, before: &Self) -> Vec<(&'static str, String)> {
        let yes_no = |yes| if yes { "yes" } else { "no" }.to_owned();
        let all = |s: &Self| {
            [
                ("camera_speed", s.camera.speed.to_string()),
                ("camera_invert_x", yes_no(s.camera.invert_x)),
                ("camera_invert_y", yes_no(s.camera.invert_y)),
                ("music_volume", s.music.to_string()),
                ("sfx_volume", s.effects.to_string()),
                ("voice_volume", s.voices.to_string()),
            ]
        };
        let changed = all(self).into_iter().zip(all(before));
        changed
            .filter(|(now, old)| now != old)
            .map(|(now, _)| now)
            .collect()
    }

    pub fn has_same_volumes(&self, other: &Self) -> bool {
        let volumes = |s: &Self| (s.music, s.effects, s.voices);
        volumes(self) == volumes(other)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            camera: CameraOptions::default(),
            music: VOLUME_STEPS,
            effects: VOLUME_STEPS,
            voices: VOLUME_STEPS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Pages,
    Controls,
    Camera,
    Game,
}

/// The pages in the order of the first one, with their labels and texts.
const PAGES: [(Page, &str, &str); 3] = [
    (Page::Controls, "Control Settings", "Select Input Settings."),
    (
        Page::Camera,
        "Camera Settings",
        "Select camera operation settings.",
    ),
    (Page::Game, "Game Settings", "Adjust in-game settings."),
];

impl Page {
    fn kind(self) -> Kind {
        match self {
            Self::Pages => Kind::Pages,
            Self::Controls => Kind::Buttons,
            Self::Camera | Self::Game => Kind::Values,
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Pages => "Options",
            Self::Controls => "Control Settings",
            Self::Camera => "Camera Settings",
            Self::Game => "Game Settings",
        }
    }

    fn hints(self) -> Vec<Hint> {
        match self {
            Self::Pages => vec![Hint::Confirm, Hint::Return],
            Self::Controls => vec![Hint::Rebind, Hint::Return, Hint::Default],
            Self::Camera | Self::Game => vec![Hint::Return, Hint::Default],
        }
    }
}

/// What a row with a value changes.
enum Setting {
    /// One of two: the names of off and on.
    Switch(fn(&mut Settings) -> &mut bool, [&'static str; 2]),
    /// A bar from the first number to the second.
    Level(fn(&mut Settings) -> &mut u8, u8, u8),
}

struct Line {
    label: &'static str,
    description: &'static str,
    setting: Setting,
}

const fn line(label: &'static str, description: &'static str, setting: Setting) -> Line {
    Line {
        label,
        description,
        setting,
    }
}

const DIRECTIONS: [&str; 2] = ["Default", "Inverted"];

const CAMERA: [Line; 3] = [
    line(
        "Camera Vertical Control",
        "Set input direction to use when rotating camera vertically.",
        Setting::Switch(|s| &mut s.camera.invert_y, DIRECTIONS),
    ),
    line(
        "Camera Horizontal Control",
        "Set input direction to use when rotating camera horizontally.",
        Setting::Switch(|s| &mut s.camera.invert_x, DIRECTIONS),
    ),
    line(
        "Camera Speed Setting",
        "Set camera rotation speed.",
        Setting::Level(|s| &mut s.camera.speed, 1, SPEED_STEPS),
    ),
];

const GAME: [Line; 3] = [
    line(
        "Music Volume",
        "Adjust the volume of the background music that plays during the game.",
        Setting::Level(|s| &mut s.music, 0, VOLUME_STEPS),
    ),
    line(
        "SFX Volume",
        "Adjust the volume of the sound effects that play during the game.",
        Setting::Level(|s| &mut s.effects, 0, VOLUME_STEPS),
    ),
    line(
        "Voice Volume",
        "Adjust the volume of character voices heard during the game.",
        Setting::Level(|s| &mut s.voices, 0, VOLUME_STEPS),
    ),
];

/// What a function is on.
enum Bound {
    /// The engine has it: what of the pad stands for it.
    To(fn(&ButtonMap) -> u32),
    /// Only the game has it: the number of the picture there, and its name.
    InGame(u16, &'static str),
}

struct Control {
    label: &'static str,
    description: &'static str,
    bound: Bound,
}

const fn control(label: &'static str, description: &'static str, bound: Bound) -> Control {
    Control {
        label,
        description,
        bound,
    }
}

const KEYBOARD: [Control; 18] = [
    control("Weak Attack", "Use weak attack", Bound::To(|b| b.light)),
    control("Strong Attack", "Use strong attack", Bound::To(|b| b.heavy)),
    control("Ki Blast", "Use Ki Blast", Bound::To(|b| b.ki_blast)),
    control("Jump", "Perform a jump", Bound::To(|b| b.jump)),
    control("Descend", "Decrease altitude", Bound::To(|b| b.descend)),
    control(
        "Boost/Step",
        "Fly faster in battles",
        Bound::To(|b| b.boost),
    ),
    control("Guard", "Block incoming attacks", Bound::To(|b| b.guard)),
    control("Lock On", "Lock on target", Bound::To(|b| b.lock_on)),
    control(
        "Cycle Target",
        "Change locked on target",
        Bound::InGame(7, "Wheel"),
    ),
    control(
        "Dragon Radar",
        "Zoom in/out Dragon Radar",
        Bound::InGame(90, "Z"),
    ),
    control(
        "Skill Display",
        "Open Skill menu in combat",
        Bound::To(|b| b.skill_menu),
    ),
    control(
        "Ultimate Attack",
        "Open Ultimate Skill menu in combat",
        Bound::To(|b| b.ultimate_menu),
    ),
    control("Scouter", "Scouter view", Bound::To(|b| b.scouter)),
    control(
        "Quest Info",
        "Display quest information",
        Bound::InGame(50, "2"),
    ),
    control(
        "Battle Item",
        "Open/close Battle Item menu",
        Bound::InGame(9, "Tab"),
    ),
    control("Chat", "Open/close Chat menu", Bound::InGame(162, "Ctrl")),
    control(
        "Chat Log/Voice Chat List",
        "Open Voice Chat List during multiplayer games",
        Bound::InGame(67, "C"),
    ),
    control(
        "Use Photo Mode",
        "Use Photo Mode in Conton City",
        Bound::InGame(163, "Ctrl"),
    ),
];

const CONTROLLER: [Control; 15] = [
    control("Weak Attack", "Use weak attack", Bound::To(|b| b.light)),
    control("Strong Attack", "Use strong attack", Bound::To(|b| b.heavy)),
    control("Ki Blast", "Use Ki Blast", Bound::To(|b| b.ki_blast)),
    control("Jump", "Perform a jump", Bound::To(|b| b.jump)),
    control("Descend", "Decrease altitude", Bound::To(|b| b.descend)),
    control(
        "Boost/Step (Ultimate Attack)",
        "Fly faster in battles. Press together with Skill Display to open Ultimate Attack menu",
        Bound::To(|b| b.boost_step),
    ),
    control("Guard", "Block incoming attacks", Bound::To(|b| b.guard)),
    control("Lock On", "Lock on target", Bound::To(|b| b.lock_on)),
    control(
        "Dragon Radar",
        "Zoom in/out Dragon Radar",
        Bound::InGame(409, "RS"),
    ),
    control(
        "Skill Display (Ultimate Attack)",
        "Open Skill menu in combat. Press together with Boost/Step to open Ultimate Attack menu",
        Bound::To(|b| b.skill_menu),
    ),
    control("Scouter", "Scouter view", Bound::To(|b| b.scouter)),
    control(
        "Quest Info",
        "Display quest information",
        Bound::InGame(384, "Up"),
    ),
    control(
        "Battle Item",
        "Open/close Battle Item menu",
        Bound::InGame(387, "Right"),
    ),
    control("Chat", "Open/close Chat menu", Bound::InGame(385, "Down")),
    control("Pause", "Open Pause menu", Bound::InGame(407, "Start")),
];

const DEVICES: [&str; 2] = ["Keyboard", "Controller"];

/// The number of a key's picture (Windows' key codes, and 1 to 6 for the
/// mouse), or 0.
fn key_picture(key: Key) -> u16 {
    use KeyCode::*;
    let code = match key {
        Key::Mouse(MouseButton::Left) => return 1,
        Key::Mouse(MouseButton::Right) => return 2,
        Key::Mouse(MouseButton::Middle) => return 4,
        Key::Mouse(MouseButton::Back) => return 5,
        Key::Mouse(MouseButton::Forward) => return 6,
        Key::Mouse(MouseButton::Other(_)) => return 0,
        Key::Board(code) => code,
    };
    match code {
        Backspace => 8,
        Enter => 13,
        CapsLock => 20,
        Space => 32,
        ArrowLeft => 37,
        ArrowUp => 38,
        ArrowRight => 39,
        ArrowDown => 40,
        ShiftLeft => 160,
        ShiftRight => 161,
        ControlLeft => 162,
        ControlRight => 163,
        AltLeft => 164,
        AltRight => 165,
        Semicolon => 186,
        Comma => 188,
        Period => 190,
        Slash => 191,
        BracketLeft => 219,
        BracketRight => 221,
        Quote => 222,
        // Letters and digits have their own codes.
        _ => match key_name(key).as_bytes() {
            &[c] if c.is_ascii_uppercase() || c.is_ascii_digit() => u16::from(c),
            _ => 0,
        },
    }
}

fn key_name(key: Key) -> String {
    let name = match key {
        Key::Mouse(button) => format!("{button:?} mouse"),
        Key::Board(code) => format!("{code:?}"),
    };
    let short = (name.strip_prefix("Key")).or_else(|| name.strip_prefix("Digit"));
    short.map(str::to_owned).unwrap_or(name)
}

/// The number of the picture of a button of the Xbox pad, or 0.
fn pad_picture(button: u32) -> u16 {
    const PICTURES: [(u32, u16); 16] = [
        (pad::DPAD_UP, 384),
        (pad::DPAD_DOWN, 385),
        (pad::DPAD_LEFT, 386),
        (pad::DPAD_RIGHT, 387),
        (pad::SOUTH, 400),
        (pad::EAST, 401),
        (pad::WEST, 402),
        (pad::NORTH, 403),
        (pad::LB, 404),
        (pad::RB, 405),
        (pad::SELECT, 406),
        (pad::START, 407),
        (pad::LS, 408),
        (pad::RS, 409),
        (pad::LT, 410),
        (pad::RT, 411),
    ];
    let picture = PICTURES.iter().find(|(b, _)| *b == button);
    picture.map_or(0, |&(_, number)| number)
}

/// The rows of a device: the pictures and names of what its functions are on.
fn control_rows(controls: &[Control], settings: &ControlSettings, is_pad: bool) -> Vec<Row> {
    let bound_to = |button: u32| {
        if button == 0 {
            return Value::Button(0, "-".to_owned());
        }
        if is_pad {
            // The last name is the Xbox pad's.
            let name = PAD_NAMES.iter().rfind(|(_, b)| *b == button);
            let name = name.map_or("-".to_owned(), |(name, _)| name.to_uppercase());
            return Value::Button(pad_picture(button), name);
        }
        let key = (settings.keys.iter()).find(|(_, buttons)| buttons & button != 0);
        key.map_or(Value::Button(0, "-".to_owned()), |&(key, _)| {
            Value::Button(key_picture(key), key_name(key))
        })
    };
    let row = |control: &Control| Row {
        label: control.label.to_owned(),
        value: match control.bound {
            Bound::To(button) => bound_to(button(&settings.buttons)),
            Bound::InGame(number, name) => Value::Button(number, name.to_owned()),
        },
        is_on: true,
    };
    controls.iter().map(row).collect()
}

/// The open options.
#[derive(Debug, Clone)]
pub struct OptionsMenu {
    page: Page,
    /// The selected page while another than the first is open.
    came_from: usize,
    /// The arrow beside a value that was pushed last.
    pushed: Option<Pushed>,
    selected: usize,
    first: usize,
    /// Keyboard or controller, in the list of controls.
    device: usize,
    /// The rows of both devices.
    controls: [Vec<Row>; 2],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Open,
    /// Back to the pause menu.
    Closed,
}

impl OptionsMenu {
    pub fn new(controls: &ControlSettings) -> Self {
        Self {
            page: Page::Pages,
            came_from: 0,
            pushed: None,
            selected: 0,
            first: 0,
            device: 0,
            controls: [
                control_rows(&KEYBOARD, controls, false),
                control_rows(&CONTROLLER, controls, true),
            ],
        }
    }

    fn lines(&self) -> &'static [Line] {
        match self.page {
            Page::Camera => &CAMERA,
            Page::Game => &GAME,
            _ => &[],
        }
    }

    fn rows(&self, settings: &Settings) -> Vec<Row> {
        let row = |label: &str, value| Row {
            label: label.to_owned(),
            value,
            is_on: true,
        };
        match self.page {
            Page::Pages => (PAGES.iter())
                .map(|(_, label, _)| row(label, Value::None))
                .collect(),
            Page::Controls => {
                let device = row("", Value::Choice(DEVICES[self.device]));
                let rows = self.controls[self.device].iter().cloned();
                [device].into_iter().chain(rows).collect()
            }
            Page::Camera | Page::Game => {
                // The rows only know how to reach what they change.
                let mut settings = settings.clone();
                let mut line_row = |line: &Line| {
                    let value = match line.setting {
                        Setting::Switch(of, names) => {
                            Value::Choice(names[usize::from(*of(&mut settings))])
                        }
                        Setting::Level(of, _, most) => Value::Bar(*of(&mut settings), most),
                    };
                    row(line.label, value)
                };
                self.lines().iter().map(&mut line_row).collect()
            }
        }
    }

    fn description(&self) -> &'static str {
        match self.page {
            Page::Pages => PAGES[self.selected].2,
            Page::Controls => {
                let controls = [&KEYBOARD[..], &CONTROLLER][self.device];
                match self.selected.checked_sub(1) {
                    Some(row) => controls[row].description,
                    None => "Switch device type.",
                }
            }
            Page::Camera | Page::Game => self.lines()[self.selected].description,
        }
    }

    /// What to draw.
    pub fn view(&self, settings: &Settings) -> Options {
        Options {
            kind: self.page.kind(),
            subtitle: self.page.subtitle(),
            rows: self.rows(settings),
            selected: self.selected,
            first: self.first,
            description: self.description(),
            hints: self.page.hints(),
            pushed: self.pushed,
        }
    }

    /// Says what becomes of the menu, and what the press sounds like.
    pub fn press(&mut self, press: Press, settings: &mut Settings) -> (Outcome, Option<MenuSound>) {
        let sound = match press {
            Press::Up => self.step(-1, settings),
            Press::Down => self.step(1, settings),
            Press::Left => self.change(-1, settings),
            Press::Right => self.change(1, settings),
            Press::Confirm => self.confirm(settings),
            Press::Back if self.page == Page::Pages => {
                return (Outcome::Closed, Some(MenuSound::Cancel));
            }
            Press::Back => {
                self.page = Page::Pages;
                (self.selected, self.first) = (self.came_from, 0);
                self.pushed = None;
                Some(MenuSound::Cancel)
            }
            Press::Default if self.page.hints().contains(&Hint::Default) => {
                let default = Settings::default();
                for line in self.lines() {
                    match line.setting {
                        Setting::Switch(of, _) => *of(settings) = *of(&mut default.clone()),
                        Setting::Level(of, ..) => *of(settings) = *of(&mut default.clone()),
                    }
                }
                Some(MenuSound::Confirm)
            }
            Press::Default => None,
        };
        (Outcome::Open, sound)
    }

    /// The mouse is over this.
    pub fn hover(&mut self, target: Target) -> Option<MenuSound> {
        let before = self.selected;
        self.selected = match target {
            Target::Row(row) | Target::Before(row) | Target::After(row) | Target::Parts(row, _) => {
                row
            }
        };
        (self.selected != before).then_some(MenuSound::Move)
    }

    /// The left mouse button went down on this.
    pub fn click(&mut self, target: Target, settings: &mut Settings) -> Option<MenuSound> {
        self.hover(target);
        match target {
            Target::Row(_) => self.confirm(settings),
            Target::Before(_) => self.change(-1, settings),
            Target::After(_) => self.change(1, settings),
            Target::Parts(row, parts) => {
                let Setting::Level(of, least, _) = self.lines().get(row)?.setting else {
                    return None;
                };
                let before = std::mem::replace(of(settings), parts.max(least));
                (*of(settings) != before).then_some(MenuSound::Move)
            }
        }
    }

    /// The mouse wheel turned: moves the list by this many rows.
    pub fn scroll(&mut self, by: i32, settings: &Settings) {
        let count = self.rows(settings).len();
        let last = self.page.kind().last_first(count);
        let first = self.first.saturating_add_signed(by as isize).min(last);
        // The selected row stays at its place on the screen.
        let above = usize::from(self.page == Page::Controls);
        if self.selected >= above {
            self.selected = self.selected + first - self.first;
        }
        self.first = first;
    }

    /// Moves the selection, around the ends.
    fn step(&mut self, by: i32, settings: &Settings) -> Option<MenuSound> {
        let count = self.rows(settings).len();
        let next = self.selected as i32 + by;
        self.selected = next.rem_euclid(count as i32) as usize;
        self.first = (self.page.kind()).first_shown(self.first, self.selected, count);
        Some(MenuSound::Move)
    }

    /// Changes the value of the selected row.
    fn change(&mut self, by: i32, settings: &mut Settings) -> Option<MenuSound> {
        if self.page == Page::Controls {
            if self.selected > 0 {
                return None;
            }
            self.device = 1 - self.device;
            self.first = 0;
        } else {
            match self.lines().get(self.selected)?.setting {
                Setting::Switch(of, _) => {
                    let value = of(settings);
                    *value = !*value;
                }
                Setting::Level(of, least, most) => {
                    let value = of(settings);
                    let before = *value;
                    *value = value.saturating_add_signed(by as i8).clamp(least, most);
                    // A bar has no arrows to push.
                    return (*value != before).then_some(MenuSound::Move);
                }
            }
        }
        self.pushed = Some(Pushed {
            row: self.selected,
            is_after: by > 0,
            count: self.pushed.map_or(0, |last| last.count.wrapping_add(1)),
        });
        Some(MenuSound::Move)
    }

    fn confirm(&mut self, settings: &mut Settings) -> Option<MenuSound> {
        match self.page {
            Page::Pages => {
                self.came_from = self.selected;
                self.page = PAGES[self.selected].0;
                (self.selected, self.first) = (0, 0);
            }
            // Buttons can't be changed here yet.
            Page::Controls if self.selected > 0 => return None,
            Page::Controls => return self.change(1, settings),
            Page::Camera | Page::Game => {
                return match self.lines().get(self.selected)?.setting {
                    Setting::Switch(..) => self.change(1, settings),
                    Setting::Level(..) => None,
                };
            }
        }
        Some(MenuSound::Confirm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(page: Page) -> (OptionsMenu, Settings) {
        let mut menu = OptionsMenu::new(&ControlSettings::default());
        let mut settings = Settings::default();
        let index = PAGES.iter().position(|(p, ..)| *p == page).unwrap();
        for _ in 0..index {
            menu.press(Press::Down, &mut settings);
        }
        menu.press(Press::Confirm, &mut settings);
        assert_eq!(menu.page, page);
        (menu, settings)
    }

    #[test]
    fn every_page_opens_and_goes_back_to_its_row() {
        for (index, (page, ..)) in PAGES.into_iter().enumerate() {
            let (mut menu, mut settings) = open(page);
            let view = menu.view(&settings);
            for selected in 0..view.rows.len() {
                menu.selected = selected;
                assert!(!menu.view(&settings).description.is_empty());
            }
            assert_eq!(menu.press(Press::Back, &mut settings).0, Outcome::Open);
            assert_eq!((menu.page, menu.selected), (Page::Pages, index));
            assert_eq!(menu.press(Press::Back, &mut settings).0, Outcome::Closed);
        }
    }

    #[test]
    fn the_camera_can_be_changed_and_reset() {
        let (mut menu, mut settings) = open(Page::Camera);
        menu.press(Press::Right, &mut settings);
        assert!(settings.camera.invert_y && !settings.camera.invert_x);
        menu.press(Press::Down, &mut settings);
        menu.press(Press::Left, &mut settings);
        assert!(settings.camera.invert_x);
        menu.press(Press::Down, &mut settings);
        for _ in 0..12 {
            menu.press(Press::Left, &mut settings);
        }
        assert_eq!(settings.camera.speed, 1);
        menu.click(Target::Parts(2, 0), &mut settings);
        assert_eq!(settings.camera.speed, 1);
        menu.click(Target::Parts(2, 8), &mut settings);
        assert_eq!(settings.camera.speed, 8);
        menu.press(Press::Default, &mut settings);
        assert_eq!(settings.camera, CameraOptions::default());
    }

    #[test]
    fn volumes_go_from_silent_to_full() {
        let (mut menu, mut settings) = open(Page::Game);
        for _ in 0..4 {
            menu.press(Press::Left, &mut settings);
        }
        let all = Volumes {
            all: 0.5,
            ..Volumes::default()
        };
        let volumes = settings.volumes(all);
        assert_eq!(
            (volumes.all, volumes.music, volumes.effects),
            (0.5, 0.2, 1.0)
        );
        assert_eq!(Settings::new(settings.camera, volumes).music, 1);
        menu.press(Press::Left, &mut settings);
        menu.press(Press::Left, &mut settings);
        assert_eq!(settings.volumes(all).music, 0.0);
    }

    #[test]
    fn long_lists_scroll() {
        let (mut menu, mut settings) = open(Page::Controls);
        let last = KEYBOARD.len();
        menu.press(Press::Up, &mut settings);
        assert_eq!((menu.first, menu.selected), (last - 10, last));

        menu.scroll(-100, &settings);
        assert_eq!((menu.first, menu.selected), (0, 10));
        menu.scroll(3, &settings);
        assert_eq!((menu.first, menu.selected), (3, 13));
    }

    #[test]
    fn controls_show_what_the_buttons_are() {
        let (mut menu, mut settings) = open(Page::Controls);
        let value = |menu: &OptionsMenu, row: usize| menu.view(&settings).rows[row].value.clone();
        assert_eq!(value(&menu, 0), Value::Choice("Keyboard"));
        assert_eq!(value(&menu, 1), Value::Button(1, "Left mouse".into()));
        assert_eq!(value(&menu, 3), Value::Button(81, "Q".into()));
        assert_eq!(value(&menu, 6), Value::Button(160, "ShiftLeft".into()));
        let mut later = settings.clone();
        menu.press(Press::Right, &mut later);
        assert_eq!(value(&menu, 0), Value::Choice("Controller"));
        assert_eq!(value(&menu, 1), Value::Button(402, "X".into()));
        assert_eq!(value(&menu, 6), Value::Button(410, "LT".into()));
        // Every function has a button by default.
        for device in &menu.controls {
            for row in device {
                assert!(
                    !matches!(row.value, Value::Button(0, _)),
                    "{} has no picture",
                    row.label
                );
            }
        }
        menu.press(Press::Default, &mut settings);
    }
}

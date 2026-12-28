//! The pause menu: what is in it, and how keys, mouse and pads work it and the
//! options behind it. [`toki_render::menu`] draws it.

use toki_audio::battle::MenuSound;
use toki_render::menu::{self, Hint, Menu, MenuItem, Page};
use toki_sim::input::pad;
use winit::keyboard::KeyCode;

use crate::controls::{ControlSettings, DeviceState};
use crate::options::{OptionsMenu, Outcome, Settings};

/// How far a stick has to tilt to move the selection.
const TILT: f32 = 0.5;
/// Seconds that a direction is held before the selection moves on by itself,
/// and from then on between two items.
const FIRST_REPEAT: f32 = 0.4;
const REPEAT: f32 = 0.1;

/// The button of the pad that opens and closes the menu.
const TOGGLE: u32 = pad::START;
/// What the other buttons do in it.
const PRESSES: [(u32, Press); 4] = [
    (pad::SOUTH, Press::Confirm),
    (pad::EAST, Press::Back),
    (pad::WEST, Press::Default),
    (pad::NORTH, Press::Replay),
];

/// What keys and buttons do in a menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    Up,
    Down,
    Left,
    Right,
    Confirm,
    Back,
    /// Sets the values of a page back.
    Default,
    /// Plays the selected music.
    Replay,
}

impl Press {
    fn of_key(code: KeyCode, repeat: bool) -> Option<Self> {
        Some(match code {
            KeyCode::KeyW | KeyCode::ArrowUp => Self::Up,
            KeyCode::KeyS | KeyCode::ArrowDown => Self::Down,
            KeyCode::KeyA | KeyCode::ArrowLeft => Self::Left,
            KeyCode::KeyD | KeyCode::ArrowRight => Self::Right,
            // Held since before the menu opened, or from the last item.
            _ if repeat => return None,
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => Self::Confirm,
            KeyCode::Escape | KeyCode::Backspace => Self::Back,
            // As the hints call them.
            KeyCode::KeyX => Self::Default,
            KeyCode::KeyY => Self::Replay,
            _ => return None,
        })
    }

    fn of_hint(hint: Hint) -> Self {
        match hint {
            Hint::Confirm | Hint::Rebind => Self::Confirm,
            Hint::Return => Self::Back,
            Hint::Default => Self::Default,
            Hint::Replay => Self::Replay,
        }
    }
}

/// What an item, or closing the menu, asks of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Resume,
    Restart,
    Options,
    CloseGame,
}

/// The open menu.
#[derive(Debug, Clone)]
pub struct PauseMenu {
    items: Vec<(Choice, MenuItem)>,
    selected: usize,
    controls: ControlSettings,
    /// What the options change.
    pub settings: Settings,
    options: Option<OptionsMenu>,
    /// What the last presses sound like.
    sounds: Vec<MenuSound>,
}

impl PauseMenu {
    /// `can_restart` says whether there is a battle that can start over.
    pub fn new(can_restart: bool, controls: &ControlSettings, settings: &Settings) -> Self {
        let item = |choice, label, is_on| (choice, MenuItem { label, is_on });
        let mut items = vec![
            item(Choice::Resume, "Resume", true),
            item(Choice::Restart, "Restart", can_restart),
            item(Choice::Options, "Options", true),
        ];
        // A page can't close its own tab.
        if cfg!(not(target_arch = "wasm32")) {
            items.push(item(Choice::CloseGame, "Close Game", true));
        }
        Self {
            items,
            selected: 0,
            controls: controls.clone(),
            settings: settings.clone(),
            options: None,
            sounds: vec![MenuSound::Confirm],
        }
    }

    /// The sounds since the last call.
    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn set_can_restart(&mut self, can_restart: bool) {
        for (choice, item) in &mut self.items {
            if *choice == Choice::Restart {
                item.is_on = can_restart;
            }
        }
    }

    /// What to draw.
    pub fn view(&self) -> Page {
        if let Some(options) = &self.options {
            return Page::Options(options.view(&self.settings));
        }
        Page::Menu(Menu {
            items: self.items.iter().map(|(_, item)| item.clone()).collect(),
            selected: self.selected,
            hints: vec![Hint::Confirm, Hint::Return],
        })
    }

    /// A key went down, or `repeat`s because it is held.
    pub fn press_key(&mut self, code: KeyCode, repeat: bool) -> Option<Choice> {
        self.press(Press::of_key(code, repeat)?)
    }

    pub fn press(&mut self, press: Press) -> Option<Choice> {
        if let Some(options) = &mut self.options {
            let voices = self.settings.voices;
            let (outcome, sound) = options.press(press, &mut self.settings);
            self.sounds.extend(sound);
            if press != Press::Default && self.settings.voices != voices {
                self.sounds.push(MenuSound::Voice);
            }
            if outcome == Outcome::Closed {
                self.options = None;
            }
            return None;
        }
        match press {
            Press::Up => self.step(-1),
            Press::Down => self.step(1),
            Press::Confirm => return self.confirm(),
            Press::Back => return Some(self.resume()),
            Press::Left | Press::Right | Press::Default | Press::Replay => {}
        }
        None
    }

    /// The mouse moved to this place of a screen of `size` pixels.
    pub fn point(&mut self, place: [f32; 2], size: (u32, u32)) {
        if let Some(options) = &mut self.options {
            if let Some(target) = options.view(&self.settings).target_at(place, size) {
                self.sounds.extend(options.hover(target));
            }
        } else {
            self.hover(menu::item_at(self.items.len(), place, size));
        }
    }

    /// The left mouse button went down at this place, or on a hint.
    pub fn click_at(
        &mut self,
        place: [f32; 2],
        size: (u32, u32),
        hint: Option<Hint>,
    ) -> Option<Choice> {
        if let Some(hint) = hint {
            return self.press(Press::of_hint(hint));
        }
        if let Some(options) = &mut self.options {
            if let Some(target) = options.view(&self.settings).target_at(place, size) {
                let voices = self.settings.voices;
                let sound = options.click(target, &mut self.settings);
                self.sounds.extend(sound);
                if self.settings.voices != voices {
                    self.sounds.push(MenuSound::Voice);
                }
            }
            return None;
        }
        self.click(menu::item_at(self.items.len(), place, size))
    }

    /// The mouse wheel turned: moves a long list by this many rows.
    pub fn scroll(&mut self, by: i32) {
        if let Some(options) = &mut self.options {
            options.scroll(by, &self.settings);
        }
    }

    /// The mouse is on an item, or beside all of them.
    pub fn hover(&mut self, item: Option<usize>) {
        if let Some(item) = item
            && item != self.selected
        {
            self.selected = item;
            self.sounds.push(MenuSound::Move);
        }
    }

    fn click(&mut self, item: Option<usize>) -> Option<Choice> {
        // One click makes one sound.
        self.selected = item?;
        self.confirm()
    }

    fn resume(&mut self) -> Choice {
        self.sounds.push(MenuSound::Cancel);
        Choice::Resume
    }

    fn press_pad(&mut self, input: PadInput) -> Option<Choice> {
        if input.pressed & TOGGLE != 0 {
            return Some(self.resume());
        }
        let pressed = PRESSES.iter().filter(|(b, _)| input.pressed & b != 0);
        let presses = input.direction.into_iter();
        let presses: Vec<_> = presses.chain(pressed.map(|(_, press)| *press)).collect();
        presses.into_iter().find_map(|press| self.press(press))
    }

    /// Moves the selection, around the ends and past what is off.
    fn step(&mut self, by: i32) {
        let count = self.items.len() as i32;
        for _ in 0..count {
            self.selected = (self.selected as i32 + by).rem_euclid(count) as usize;
            if self.items[self.selected].1.is_on {
                break;
            }
        }
        self.sounds.push(MenuSound::Move);
    }

    fn confirm(&mut self) -> Option<Choice> {
        let (choice, item) = &self.items[self.selected];
        self.sounds.push(match item.is_on {
            true => MenuSound::Confirm,
            false => MenuSound::Refuse,
        });
        if *choice == Choice::Options {
            self.options = Some(OptionsMenu::new(&self.controls));
            return None;
        }
        item.is_on.then_some(*choice)
    }
}

/// What a pad does to a menu in one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PadInput {
    /// Buttons that went down.
    pressed: u32,
    /// Where the D-pad or the stick moves the selection.
    direction: Option<Press>,
}

/// Turns the state of a pad into presses, once per frame.
#[derive(Debug, Default)]
pub struct PadWatch {
    buttons: u32,
    direction: Option<Press>,
    /// Seconds until a held direction counts again.
    wait: f32,
}

impl PadWatch {
    fn update(&mut self, pad: &DeviceState, seconds: f32) -> PadInput {
        let pressed = pad.buttons & !self.buttons;
        self.buttons = pad.buttons;
        let (x, y) = pad.stick;
        let held = [
            (Press::Up, pad::DPAD_UP, y),
            (Press::Down, pad::DPAD_DOWN, -y),
            (Press::Left, pad::DPAD_LEFT, -x),
            (Press::Right, pad::DPAD_RIGHT, x),
        ];
        // Of a slanted stick, the direction that it is tilted to the most.
        let held = (held.into_iter())
            .map(|(press, button, tilt)| match pad.buttons & button {
                0 => (press, tilt),
                _ => (press, f32::MAX),
            })
            .filter(|&(_, tilt)| tilt > TILT)
            .max_by(|(_, a), (_, b)| a.total_cmp(b))
            .map(|(press, _)| press);
        let mut direction = None;
        if held != self.direction {
            (direction, self.wait) = (held, FIRST_REPEAT);
        } else if held.is_some() {
            self.wait -= seconds;
            if self.wait <= 0.0 {
                (direction, self.wait) = (held, REPEAT);
            }
        }
        self.direction = held;
        PadInput { pressed, direction }
    }

    /// Takes in the pad for a frame that lasts `seconds`. Says whether it
    /// opens the menu, or what it chose in the open one.
    pub fn work(
        &mut self,
        pad: &DeviceState,
        seconds: f32,
        menu: Option<&mut PauseMenu>,
    ) -> PadResult {
        let input = self.update(pad, seconds);
        match menu {
            Some(menu) => menu
                .press_pad(input)
                .map_or(PadResult::Nothing, PadResult::Chose),
            None if input.pressed & TOGGLE != 0 => PadResult::Open,
            None => PadResult::Nothing,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadResult {
    Nothing,
    Open,
    Chose(Choice),
}

/// Keeps the button that closed the menu from the fighter until it is let go.
#[derive(Debug, Default)]
pub struct HeldBack(u32);

impl HeldBack {
    /// The menu closed: whatever is down now stays with it.
    pub fn start(&mut self) {
        self.0 = pad::ALL;
    }

    /// The buttons that the fighter gets.
    pub fn filter(&mut self, buttons: u32) -> u32 {
        self.0 &= buttons;
        buttons & !self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pause_menu(can_restart: bool) -> PauseMenu {
        PauseMenu::new(
            can_restart,
            &ControlSettings::default(),
            &Settings::default(),
        )
    }

    fn tap(menu: &mut PauseMenu, code: KeyCode) -> Option<Choice> {
        menu.press_key(code, false)
    }

    fn holding(buttons: u32) -> DeviceState {
        DeviceState {
            buttons,
            ..Default::default()
        }
    }

    #[test]
    fn letters_and_arrows_move_through_the_items() {
        for (up, down) in [
            (KeyCode::KeyW, KeyCode::KeyS),
            (KeyCode::ArrowUp, KeyCode::ArrowDown),
        ] {
            let mut menu = pause_menu(true);
            assert_eq!(tap(&mut menu, down), None);
            assert_eq!(tap(&mut menu, KeyCode::Enter), Some(Choice::Restart));
            tap(&mut menu, down);
            tap(&mut menu, down);
            assert_eq!(tap(&mut menu, KeyCode::Space), Some(Choice::CloseGame));
            // Around the end and back.
            tap(&mut menu, down);
            assert_eq!(menu.selected, 0);
            tap(&mut menu, up);
            assert_eq!(menu.selected, 3);
            assert_eq!(tap(&mut menu, KeyCode::Escape), Some(Choice::Resume));
        }
    }

    #[test]
    fn a_held_key_only_moves() {
        let mut menu = pause_menu(true);
        for code in [KeyCode::Escape, KeyCode::Enter, KeyCode::Space] {
            assert_eq!(menu.press_key(code, true), None);
        }
        menu.press_key(KeyCode::KeyS, true);
        assert_eq!(menu.selected, 1);
    }

    #[test]
    fn the_mouse_selects_and_clicks() {
        let mut menu = pause_menu(true);
        menu.hover(Some(2));
        menu.hover(None);
        assert_eq!(menu.selected, 2);
        assert_eq!(menu.click(None), None);
        assert_eq!(menu.click(Some(1)), Some(Choice::Restart));
    }

    #[test]
    fn restart_can_be_off() {
        let mut menu = pause_menu(false);
        assert_eq!(menu.click(Some(1)), None);
        menu.hover(Some(0));
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(menu.selected, 2);
        menu.set_can_restart(true);
        tap(&mut menu, KeyCode::KeyW);
        assert_eq!(menu.selected, 1);
    }

    #[test]
    fn a_pad_opens_works_and_closes_the_menu() {
        let mut watch = PadWatch::default();
        let mut menu = pause_menu(true);
        let idle = holding(0);
        let start = holding(pad::START);
        assert_eq!(watch.work(&start, 0.016, None), PadResult::Open);
        // Still held.
        assert_eq!(
            watch.work(&start, 0.016, Some(&mut menu)),
            PadResult::Nothing
        );
        watch.work(&idle, 0.016, Some(&mut menu));
        watch.work(&holding(pad::DPAD_DOWN), 0.016, Some(&mut menu));
        assert_eq!(menu.selected, 1);
        assert_eq!(
            watch.work(&holding(pad::SOUTH), 0.016, Some(&mut menu)),
            PadResult::Chose(Choice::Restart)
        );
        for close in [pad::START, pad::EAST] {
            watch.work(&idle, 0.016, Some(&mut menu));
            assert_eq!(
                watch.work(&holding(close), 0.016, Some(&mut menu)),
                PadResult::Chose(Choice::Resume)
            );
        }
    }

    #[test]
    fn the_options_open_and_change_the_settings() {
        let mut menu = pause_menu(true);
        menu.hover(Some(2));
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert!(matches!(menu.view(), Page::Options(_)));
        // Camera, vertical.
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::KeyD);
        assert!(menu.settings.camera.invert_y);
        tap(&mut menu, KeyCode::KeyX);
        assert_eq!(menu.settings, Settings::default());

        let size = (1280, 720);
        let Page::Options(page) = menu.view() else {
            panic!("closed");
        };
        let place = page.cursor_place(size);
        menu.click_at(place, size, None);
        assert!(menu.settings.camera.invert_y);
        assert_eq!(menu.click_at(place, size, Some(Hint::Return)), None);
        assert_eq!(tap(&mut menu, KeyCode::Escape), None);
        assert!(matches!(menu.view(), Page::Menu(_)));
        assert_eq!(tap(&mut menu, KeyCode::Escape), Some(Choice::Resume));
    }

    #[test]
    fn every_press_has_its_sound() {
        use MenuSound::*;
        let mut menu = pause_menu(false);
        assert_eq!(menu.take_sounds(), [Confirm]);
        menu.click(Some(1));
        assert_eq!(menu.take_sounds(), [Refuse]);
        menu.hover(Some(1));
        assert_eq!(menu.take_sounds(), []);
        menu.hover(Some(2));
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(menu.take_sounds(), [Move, Confirm]);
        // Camera, vertical: to both sides, back to the default, and out.
        let keys = [
            (KeyCode::KeyS, Some(Move)),
            (KeyCode::KeyA, None),
            (KeyCode::Enter, Some(Confirm)),
            (KeyCode::KeyD, Some(Move)),
            (KeyCode::KeyA, Some(Move)),
            (KeyCode::KeyX, Some(Confirm)),
            (KeyCode::Escape, Some(Cancel)),
            (KeyCode::Escape, Some(Cancel)),
            (KeyCode::Escape, Some(Cancel)),
        ];
        for (key, sound) in keys {
            tap(&mut menu, key);
            assert_eq!(menu.take_sounds(), Vec::from_iter(sound), "{key:?}");
        }
    }

    #[test]
    fn a_voice_tells_how_loud_the_voices_are() {
        use MenuSound::*;
        let mut menu = pause_menu(true);
        // Options, game settings, third row.
        for key in [KeyCode::KeyS, KeyCode::KeyS, KeyCode::Enter] {
            tap(&mut menu, key);
        }
        for key in [KeyCode::KeyS, KeyCode::KeyS, KeyCode::Enter] {
            tap(&mut menu, key);
        }
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::KeyS);
        menu.take_sounds();
        tap(&mut menu, KeyCode::KeyA);
        assert_eq!(menu.take_sounds(), [Move, Voice]);
        tap(&mut menu, KeyCode::KeyX);
        assert_eq!(menu.take_sounds(), [Confirm]);
        // It is full already.
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.take_sounds(), []);
    }

    #[test]
    fn start_closes_the_options_too() {
        let mut watch = PadWatch::default();
        let mut menu = pause_menu(true);
        menu.hover(Some(2));
        watch.work(&holding(pad::SOUTH), 0.016, Some(&mut menu));
        assert!(matches!(menu.view(), Page::Options(_)));
        assert_eq!(
            watch.work(&holding(pad::START), 0.016, Some(&mut menu)),
            PadResult::Chose(Choice::Resume)
        );
    }

    #[test]
    fn a_held_stick_moves_on_after_a_while() {
        let mut watch = PadWatch::default();
        let down = DeviceState {
            stick: (0.0, -1.0),
            ..Default::default()
        };
        let mut steps = |frames: usize| -> usize {
            (0..frames)
                .filter(|_| watch.update(&down, 1.0 / 60.0).direction == Some(Press::Down))
                .count()
        };
        assert_eq!(steps(20), 1);
        assert_eq!(steps(10), 1);
        assert!((3..=5).contains(&steps(30)));
    }

    #[test]
    fn the_closing_button_does_not_reach_the_fighter() {
        let mut held = HeldBack::default();
        assert_eq!(held.filter(pad::SOUTH), pad::SOUTH);
        held.start();
        assert_eq!(held.filter(pad::SOUTH), 0);
        assert_eq!(held.filter(pad::SOUTH | pad::WEST), pad::WEST);
        assert_eq!(held.filter(0), 0);
        assert_eq!(held.filter(pad::SOUTH), pad::SOUTH);
    }
}

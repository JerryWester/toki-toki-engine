//! The pause menu: what is in it, and how keys, mouse and pads work it and the
//! options behind it. [`toki_render::menu`] draws it.

use toki_audio::battle::MenuSound;
use toki_render::menu::{self, Hint, Menu, MenuItem, Page};
use toki_sim::TrainingSettings;
use toki_sim::input::pad;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::controls::{DeviceState, Input, Key};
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
    (pad::NORTH, Press::Clear),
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
    /// Takes the key or button from a function.
    Clear,
}

impl Press {
    pub fn of_key(code: KeyCode, repeat: bool) -> Option<Self> {
        Some(match code {
            KeyCode::KeyW | KeyCode::ArrowUp => Self::Up,
            KeyCode::KeyS | KeyCode::ArrowDown => Self::Down,
            KeyCode::KeyA | KeyCode::ArrowLeft => Self::Left,
            KeyCode::KeyD | KeyCode::ArrowRight => Self::Right,
            // Held since before the menu opened, or from the last item.
            _ if repeat => return None,
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => Self::Confirm,
            KeyCode::Escape | KeyCode::Backspace => Self::Back,
            // As the hint calls it.
            KeyCode::KeyX => Self::Default,
            KeyCode::Delete => Self::Clear,
            _ => return None,
        })
    }

    pub fn of_hint(hint: Hint) -> Self {
        match hint {
            Hint::Confirm | Hint::Rebind | Hint::Next => Self::Confirm,
            Hint::Return | Hint::Cancel | Hint::Leave => Self::Back,
            Hint::Default | Hint::Skill => Self::Default,
            Hint::Clear | Hint::Random | Hint::Music | Hint::Search | Hint::Battle => Self::Clear,
        }
    }
}

/// What an item, or closing the menu, asks of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Resume,
    Restart,
    /// Another match against the same player, if they want it too.
    Rematch,
    Training,
    Options,
    /// Back to choosing characters and a stage.
    Select,
    /// Back to choosing a mode.
    Modes,
    CloseGame,
}

/// What the menu can do for the battle behind it.
#[derive(Debug, Clone, Copy, Default)]
pub struct Offer {
    /// The battle can start over.
    pub can_restart: bool,
    /// Whether there is another player, and if so, whether they are still there
    /// for a rematch.
    pub rematch: Option<bool>,
    /// The two met in a room, and go back there instead.
    pub is_room: bool,
    /// It has training settings.
    pub is_training: bool,
    /// One can go back to the character select, and to the mode select.
    pub can_select: bool,
    pub can_change_mode: bool,
}

/// The open menu.
#[derive(Debug, Clone)]
pub struct PauseMenu {
    items: Vec<(Choice, MenuItem)>,
    selected: usize,
    /// What the options change.
    pub settings: Settings,
    options: Option<OptionsMenu>,
    /// It belongs to a battle that is over, which can't go on.
    is_after_battle: bool,
    /// There are only the options, without the menu around them.
    has_only_options: bool,
    /// The training settings were closed, and the battle has yet to get them.
    is_training_set: bool,
    /// What the last presses sound like.
    sounds: Vec<MenuSound>,
}

impl PauseMenu {
    pub fn new(offer: Offer, settings: &Settings) -> Self {
        let item = |choice, label, is_on| (choice, MenuItem { label, is_on });
        let mut items = vec![
            item(Choice::Resume, "Resume", true),
            item(Choice::Restart, "Restart", offer.can_restart),
        ];
        if offer.is_training {
            let label = "Training Settings";
            items.push(item(Choice::Training, label, offer.can_restart));
        }
        items.push(item(Choice::Options, "Options", true));
        if offer.can_select {
            items.push(item(Choice::Select, "Back to Character Select", true));
        }
        if offer.can_change_mode {
            items.push(item(Choice::Modes, "Back to Mode Select", true));
        }
        // A page can't close its own tab.
        if cfg!(not(target_arch = "wasm32")) {
            items.push(item(Choice::CloseGame, "Close Game", true));
        }
        Self {
            items,
            selected: 0,
            settings: settings.clone(),
            options: None,
            is_after_battle: false,
            has_only_options: false,
            is_training_set: false,
            sounds: vec![MenuSound::Confirm],
        }
    }

    /// What to do after a battle: the same, but there is nothing to go back to.
    pub fn after_battle(offer: Offer, settings: &Settings) -> Self {
        let mut menu = Self::new(offer, settings);
        if let Some(is_on) = offer.rematch {
            let label = match offer.is_room {
                true => "Back to Room",
                false => "Rematch",
            };
            menu.items
                .insert(0, (Choice::Rematch, MenuItem { label, is_on }));
            menu.selected = usize::from(!is_on);
        }
        menu.items.retain(|(choice, _)| match choice {
            Choice::Resume => false,
            Choice::Restart => offer.can_restart,
            _ => true,
        });
        menu.is_after_battle = true;
        menu
    }

    /// Whether one can go back to the battle.
    pub fn can_close(&self) -> bool {
        !self.is_after_battle
    }

    /// Only the options. Closing them closes the menu.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn only_options(settings: &Settings) -> Self {
        Self {
            options: Some(OptionsMenu::new()),
            has_only_options: true,
            // What opened them makes the sound.
            sounds: Vec::new(),
            ..Self::new(Offer::default(), settings)
        }
    }

    /// The sounds since the last call.
    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    /// The training settings, once after their page was closed.
    pub fn take_training(&mut self) -> Option<TrainingSettings> {
        std::mem::take(&mut self.is_training_set).then_some(self.settings.training)
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Takes over what changed behind the open menu.
    pub fn set_offer(&mut self, offer: Offer) {
        for (choice, item) in &mut self.items {
            match choice {
                Choice::Restart | Choice::Training => item.is_on = offer.can_restart,
                Choice::Rematch => item.is_on = offer.rematch == Some(true),
                _ => {}
            }
        }
    }

    /// What to draw.
    pub fn view(&self) -> Page {
        if let Some(options) = &self.options {
            return Page::Options(Box::new(options.view(&self.settings)));
        }
        Page::Menu(Menu {
            items: self.items.iter().map(|(_, item)| item.clone()).collect(),
            selected: self.selected,
            hints: match self.can_close() {
                true => vec![Hint::Confirm, Hint::Return],
                false => vec![Hint::Confirm],
            },
        })
    }

    /// Whether keys write an address.
    pub fn is_typing(&self) -> bool {
        self.options.as_ref().is_some_and(OptionsMenu::is_typing)
    }

    /// A key went down, or `repeat`s because it is held. `text` is what it
    /// types.
    pub fn press_key(&mut self, code: KeyCode, repeat: bool, text: Option<&str>) -> Option<Choice> {
        if let Some(options) = &mut self.options
            && options.is_typing()
        {
            let press = options.type_key(code, repeat, text)?;
            return self.press(press);
        }
        if let Some(options) = &mut self.options
            && options.waits_for_key()
            && code != KeyCode::Escape
        {
            if !repeat {
                let key = Input::Key(Key::Board(code));
                (self.sounds).extend(options.take(key, &mut self.settings));
            }
            return None;
        }
        self.press(Press::of_key(code, repeat)?)
    }

    /// A button of the mouse went down while the menu waits for a key. Says
    /// whether it did.
    pub fn take_mouse(&mut self, button: MouseButton) -> bool {
        let Some(options) = &mut self.options else {
            return false;
        };
        let is_waiting = options.waits_for_key();
        if is_waiting {
            let key = Input::Key(Key::Mouse(button));
            (self.sounds).extend(options.take(key, &mut self.settings));
        }
        is_waiting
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
                self.close_options();
                return self.has_only_options.then_some(Choice::Resume);
            }
            return None;
        }
        match press {
            Press::Up => self.step(-1),
            Press::Down => self.step(1),
            Press::Confirm => return self.confirm(),
            Press::Back if self.can_close() => return Some(self.resume()),
            Press::Left | Press::Right | Press::Back | Press::Default | Press::Clear => {}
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
            && self.items[item].1.is_on
        {
            self.selected = item;
            self.sounds.push(MenuSound::Move);
        }
    }

    fn click(&mut self, item: Option<usize>) -> Option<Choice> {
        let item = item.filter(|&item| self.items[item].1.is_on)?;
        // One click makes one sound.
        self.selected = item;
        self.confirm()
    }

    /// As in the game, the training settings count once their page closes.
    fn close_options(&mut self) {
        if let Some(options) = self.options.take() {
            self.is_training_set |= options.is_training();
        }
    }

    fn resume(&mut self) -> Choice {
        self.close_options();
        self.sounds.push(MenuSound::Cancel);
        Choice::Resume
    }

    /// As if the button of a pad that does this went down and up.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn tap_pad(&mut self, press: Press) -> Option<Choice> {
        let (pressed, direction) = match press {
            Press::Up => (pad::DPAD_UP, Some(press)),
            Press::Down => (pad::DPAD_DOWN, Some(press)),
            Press::Left => (pad::DPAD_LEFT, Some(press)),
            Press::Right => (pad::DPAD_RIGHT, Some(press)),
            _ => {
                let button = PRESSES.iter().find(|(_, p)| *p == press);
                (button.map_or(0, |(button, _)| *button), None)
            }
        };
        self.press_pad(PadInput {
            pressed,
            direction,
            is_repeat: false,
        })
    }

    fn press_pad(&mut self, input: PadInput) -> Option<Choice> {
        if let Some(options) = &mut self.options
            && options.waits_for_button()
        {
            if input.pressed & TOGGLE != 0 {
                self.sounds.push(options.cancel());
            } else if input.pressed != 0 {
                // Of two at once, one.
                let button = Input::Pad(1 << input.pressed.trailing_zeros());
                (self.sounds).extend(options.take(button, &mut self.settings));
            }
            return None;
        }
        if input.pressed & TOGGLE != 0 && self.can_close() {
            return Some(self.resume());
        }
        input.presses().find_map(|press| self.press(press))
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
        // It can turn off while it is selected.
        if !item.is_on {
            return None;
        }
        self.sounds.push(MenuSound::Confirm);
        self.options = match choice {
            Choice::Options => Some(OptionsMenu::new()),
            Choice::Training => Some(OptionsMenu::training()),
            _ => return Some(*choice),
        };
        None
    }
}

/// What a pad does to a menu in one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadInput {
    /// Buttons that went down.
    pub pressed: u32,
    /// Where the D-pad or the stick moves the selection.
    pub direction: Option<Press>,
    /// It has been held there for a while.
    pub is_repeat: bool,
}

impl PadInput {
    pub fn presses(self) -> impl Iterator<Item = Press> {
        let pressed = (PRESSES.iter()).filter(move |(b, _)| self.pressed & b != 0);
        let pressed = pressed.map(|(_, press)| *press);
        self.direction.into_iter().chain(pressed)
    }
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
    /// Takes in the pad for a frame that lasts `seconds`.
    pub fn update(&mut self, pad: &DeviceState, seconds: f32) -> PadInput {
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
        let is_repeat = held == self.direction;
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
        PadInput {
            pressed,
            direction,
            is_repeat,
        }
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
            None => PadResult::Pressed(input),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadResult {
    Nothing,
    /// What it did without a menu.
    Pressed(PadInput),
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
        let offer = Offer {
            can_restart,
            is_training: true,
            ..Default::default()
        };
        PauseMenu::new(offer, &Settings::default())
    }

    fn tap(menu: &mut PauseMenu, code: KeyCode) -> Option<Choice> {
        menu.press_key(code, false, None)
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
            for _ in 0..3 {
                tap(&mut menu, down);
            }
            assert_eq!(tap(&mut menu, KeyCode::Space), Some(Choice::CloseGame));
            // Around the end and back.
            tap(&mut menu, down);
            assert_eq!(menu.selected, 0);
            tap(&mut menu, up);
            assert_eq!(menu.selected, 4);
            assert_eq!(tap(&mut menu, KeyCode::Escape), Some(Choice::Resume));
        }
    }

    #[test]
    fn a_battle_that_is_over_only_starts_over() {
        let mut offer = Offer {
            can_restart: true,
            ..Default::default()
        };
        let mut menu = PauseMenu::after_battle(offer, &Settings::default());
        assert_eq!(tap(&mut menu, KeyCode::Escape), None);
        let start = PadInput {
            is_repeat: false,
            pressed: pad::START,
            direction: None,
        };
        assert_eq!(menu.press_pad(start), None);
        assert_eq!(tap(&mut menu, KeyCode::Enter), Some(Choice::Restart));

        // Online there is no second try.
        offer.can_restart = false;
        let menu = PauseMenu::after_battle(offer, &Settings::default());
        assert_eq!(menu.items[0].0, Choice::Options);
    }

    #[test]
    fn a_held_key_only_moves() {
        let mut menu = pause_menu(true);
        for code in [KeyCode::Escape, KeyCode::Enter, KeyCode::Space] {
            assert_eq!(menu.press_key(code, true, None), None);
        }
        menu.press_key(KeyCode::KeyS, true, None);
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
        assert_eq!(menu.selected, 3);
        menu.set_offer(Offer {
            can_restart: true,
            ..Default::default()
        });
        for selected in [2, 1] {
            tap(&mut menu, KeyCode::KeyW);
            assert_eq!(menu.selected, selected);
        }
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
        menu.hover(Some(3));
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
    fn the_training_settings_count_once_their_page_closes() {
        use toki_render::training_hud::TrainingDisplay;
        use toki_sim::{AiStrength, CpuStatus, HealthRule};
        let mut menu = pause_menu(true);
        menu.hover(Some(2));
        tap(&mut menu, KeyCode::Enter);
        menu.take_sounds();
        // Health: from Auto-Recovery to Danger. The values go around.
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.take_sounds(), [MenuSound::Page]);
        assert_eq!(menu.settings.training.health, HealthRule::Danger);
        for _ in 0..3 {
            tap(&mut menu, KeyCode::KeyS);
        }
        tap(&mut menu, KeyCode::KeyA);
        assert_eq!(
            menu.settings.training.cpu,
            CpuStatus::Ai(AiStrength::Festival)
        );
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::KeyD);
        assert!(!menu.settings.training.cpu_recovery);
        // There is no such button here.
        tap(&mut menu, KeyCode::KeyX);
        assert!(!menu.settings.training.cpu_recovery);
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(menu.settings.training_display, TrainingDisplay::All);
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.settings.training_display, TrainingDisplay::Count);
        tap(&mut menu, KeyCode::KeyA);
        tap(&mut menu, KeyCode::KeyA);
        assert_eq!(menu.settings.training_display, TrainingDisplay::Hidden);
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::KeyD);
        assert!(menu.settings.frame_data);

        assert_eq!(menu.take_training(), None);
        assert_eq!(tap(&mut menu, KeyCode::Escape), None);
        assert!(matches!(menu.view(), Page::Menu(_)) && menu.selected == 2);
        let settings = menu.settings.training;
        assert_eq!(menu.take_training(), Some(settings));
        assert_eq!(menu.take_training(), None);
        // Start closes both at once.
        tap(&mut menu, KeyCode::Enter);
        let start = PadInput {
            is_repeat: false,
            pressed: pad::START,
            direction: None,
        };
        assert_eq!(menu.press_pad(start), Some(Choice::Resume));
        assert_eq!(menu.take_training(), Some(settings));
    }

    #[test]
    fn every_press_has_its_sound() {
        use MenuSound::*;
        let mut menu = pause_menu(false);
        assert_eq!(menu.take_sounds(), [Confirm]);
        // Grey, so it is passed over.
        menu.click(Some(1));
        menu.hover(Some(1));
        assert_eq!((menu.selected, menu.take_sounds()), (0, vec![]));
        menu.hover(Some(3));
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
        menu.hover(Some(3));
        tap(&mut menu, KeyCode::Enter);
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
        for _ in 0..5 {
            tap(&mut menu, KeyCode::KeyD);
            assert_eq!(menu.take_sounds(), [Move, Voice]);
        }
        // It is full already.
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.take_sounds(), []);
    }

    #[test]
    fn start_closes_the_options_too() {
        let mut watch = PadWatch::default();
        let mut menu = pause_menu(true);
        menu.hover(Some(3));
        watch.work(&holding(pad::SOUTH), 0.016, Some(&mut menu));
        assert!(matches!(menu.view(), Page::Options(_)));
        assert_eq!(
            watch.work(&holding(pad::START), 0.016, Some(&mut menu)),
            PadResult::Chose(Choice::Resume)
        );
    }

    /// The menu waits for a jump on this device.
    fn waiting(is_pad: bool) -> PauseMenu {
        let mut menu = pause_menu(true);
        menu.hover(Some(3));
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::Enter);
        if is_pad {
            tap(&mut menu, KeyCode::KeyD);
        }
        for _ in 0..4 {
            tap(&mut menu, KeyCode::KeyS);
        }
        tap(&mut menu, KeyCode::Enter);
        menu.take_sounds();
        menu
    }

    fn is_asking(menu: &PauseMenu) -> bool {
        matches!(menu.view(), Page::Options(page) if page.dialog.is_some())
    }

    #[test]
    fn a_waiting_menu_takes_keys_and_the_mouse() {
        use crate::controls::Function;
        let mut menu = waiting(false);
        // Still held from the row, and a pad has no say.
        menu.press_key(KeyCode::Enter, true, None);
        let mut watch = PadWatch::default();
        watch.work(&holding(pad::WEST), 0.016, Some(&mut menu));
        assert!(is_asking(&menu) && menu.take_sounds().is_empty());
        tap(&mut menu, KeyCode::KeyX);
        assert!(!is_asking(&menu));
        let jump = |menu: &PauseMenu| menu.settings.bindings.key(Function::Jump);
        assert_eq!(jump(&menu), Some(Key::Board(KeyCode::KeyX)));
        assert!(!menu.take_mouse(MouseButton::Back));

        tap(&mut menu, KeyCode::Enter);
        assert!(menu.take_mouse(MouseButton::Back));
        assert_eq!(jump(&menu), Some(Key::Mouse(MouseButton::Back)));
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::Escape);
        assert!(!is_asking(&menu) && menu.options.is_some());
        tap(&mut menu, KeyCode::Delete);
        assert_eq!(jump(&menu), None);
    }

    #[test]
    fn a_waiting_menu_takes_buttons_but_start() {
        use crate::controls::Function;
        let mut menu = waiting(true);
        let mut watch = PadWatch::default();
        let mut press = |menu: &mut PauseMenu, button| {
            watch.work(&holding(0), 0.016, Some(menu));
            watch.work(&holding(button), 0.016, Some(menu))
        };
        assert_eq!(press(&mut menu, pad::START), PadResult::Nothing);
        assert!(!is_asking(&menu));
        press(&mut menu, pad::SOUTH);
        press(&mut menu, pad::DPAD_DOWN);
        assert!(!is_asking(&menu));
        let jump = menu.settings.bindings.button(Function::Jump);
        assert_eq!(jump, Some(pad::DPAD_DOWN));
        // B is on the ki blast, and then says no.
        press(&mut menu, pad::SOUTH);
        press(&mut menu, pad::EAST);
        assert!(is_asking(&menu));
        press(&mut menu, pad::EAST);
        assert!(!is_asking(&menu));
        press(&mut menu, pad::NORTH);
        assert_eq!(menu.settings.bindings.button(Function::Jump), None);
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

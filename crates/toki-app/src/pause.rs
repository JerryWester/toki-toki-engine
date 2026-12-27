//! The pause menu: what is in it, and how keys, mouse and pads work it.
//! [`toki_render::menu`] draws it.

use toki_render::menu::{Menu, MenuItem};
use toki_sim::input::pad;
use winit::keyboard::KeyCode;

use crate::controls::DeviceState;

/// How far a stick has to tilt to move the selection.
const TILT: f32 = 0.5;
/// Seconds that a direction is held before the selection moves on by itself,
/// and from then on between two items.
const FIRST_REPEAT: f32 = 0.4;
const REPEAT: f32 = 0.1;

/// Buttons of the pad that open the menu, close it, and use an item.
const TOGGLE: u32 = pad::START;
const BACK: u32 = pad::EAST;
const CONFIRM: u32 = pad::SOUTH;

/// What an item, or closing the menu, asks of the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Resume,
    Restart,
    CloseGame,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    Keyboard,
    Pad,
}

/// The open menu.
#[derive(Debug, Clone)]
pub struct PauseMenu {
    items: Vec<(Choice, MenuItem)>,
    selected: usize,
    /// The device used last, whose buttons the hint names.
    device: Device,
}

impl PauseMenu {
    /// `can_restart` says whether there is a battle that can start over.
    pub fn new(can_restart: bool) -> Self {
        let item = |choice, label, is_on| (choice, MenuItem { label, is_on });
        let mut items = vec![
            item(Choice::Resume, "Resume", true),
            item(Choice::Restart, "Restart", can_restart),
        ];
        // A page can't close its own tab.
        if cfg!(not(target_arch = "wasm32")) {
            items.push(item(Choice::CloseGame, "Close Game", true));
        }
        Self {
            items,
            selected: 0,
            device: Device::Keyboard,
        }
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
    pub fn view(&self) -> Menu {
        Menu {
            items: self.items.iter().map(|(_, item)| item.clone()).collect(),
            selected: self.selected,
            hint: match self.device {
                Device::Keyboard => "Enter: Confirm    Esc: Return",
                Device::Pad => "A: Confirm    B: Return",
            },
        }
    }

    /// A key went down, or `repeat`s because it is held.
    pub fn press_key(&mut self, code: KeyCode, repeat: bool) -> Option<Choice> {
        self.device = Device::Keyboard;
        match code {
            KeyCode::KeyW | KeyCode::ArrowUp => self.step(-1),
            KeyCode::KeyS | KeyCode::ArrowDown => self.step(1),
            // Held since before the menu opened, or from the last item.
            _ if repeat => {}
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => return self.confirm(),
            KeyCode::Escape | KeyCode::Backspace => return Some(Choice::Resume),
            _ => {}
        }
        None
    }

    /// The mouse moved onto an item, or off all of them.
    pub fn hover(&mut self, item: Option<usize>) {
        self.device = Device::Keyboard;
        if let Some(item) = item {
            self.selected = item;
        }
    }

    /// The left mouse button went down on an item, or beside all of them.
    pub fn click(&mut self, item: Option<usize>) -> Option<Choice> {
        self.hover(item);
        item.and_then(|_| self.confirm())
    }

    fn press_pad(&mut self, input: PadInput) -> Option<Choice> {
        if input == PadInput::default() {
            return None;
        }
        self.device = Device::Pad;
        self.step(input.steps);
        if input.pressed & (TOGGLE | BACK) != 0 {
            Some(Choice::Resume)
        } else if input.pressed & CONFIRM != 0 {
            self.confirm()
        } else {
            None
        }
    }

    /// Moves the selection, around the ends and past what is off.
    fn step(&mut self, by: i32) {
        let count = self.items.len() as i32;
        for _ in 0..if by == 0 { 0 } else { count } {
            self.selected = (self.selected as i32 + by).rem_euclid(count) as usize;
            if self.items[self.selected].1.is_on {
                break;
            }
        }
    }

    fn confirm(&self) -> Option<Choice> {
        let (choice, item) = &self.items[self.selected];
        item.is_on.then_some(*choice)
    }
}

/// What a pad does to a menu in one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct PadInput {
    /// Buttons that went down.
    pressed: u32,
    /// -1 up, 1 down.
    steps: i32,
}

/// Turns the state of a pad into presses, once per frame.
#[derive(Debug, Default)]
pub struct PadWatch {
    buttons: u32,
    direction: i32,
    /// Seconds until a held direction counts again.
    wait: f32,
}

impl PadWatch {
    fn update(&mut self, pad: &DeviceState, seconds: f32) -> PadInput {
        let pressed = pad.buttons & !self.buttons;
        self.buttons = pad.buttons;
        let is_down = |button, tilt: bool| i32::from(pad.buttons & button != 0 || tilt);
        let direction = is_down(pad::DPAD_DOWN, pad.stick.1 < -TILT)
            - is_down(pad::DPAD_UP, pad.stick.1 > TILT);
        let mut steps = 0;
        if direction != self.direction {
            (steps, self.wait) = (direction, FIRST_REPEAT);
        } else if direction != 0 {
            self.wait -= seconds;
            if self.wait <= 0.0 {
                (steps, self.wait) = (direction, REPEAT);
            }
        }
        self.direction = direction;
        PadInput { pressed, steps }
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
            let mut menu = PauseMenu::new(true);
            assert_eq!(tap(&mut menu, down), None);
            assert_eq!(tap(&mut menu, KeyCode::Enter), Some(Choice::Restart));
            tap(&mut menu, down);
            assert_eq!(tap(&mut menu, KeyCode::Space), Some(Choice::CloseGame));
            // Around the end and back.
            tap(&mut menu, down);
            assert_eq!(menu.selected, 0);
            tap(&mut menu, up);
            assert_eq!(menu.selected, 2);
            assert_eq!(tap(&mut menu, KeyCode::Escape), Some(Choice::Resume));
        }
    }

    #[test]
    fn a_held_key_only_moves() {
        let mut menu = PauseMenu::new(true);
        for code in [KeyCode::Escape, KeyCode::Enter, KeyCode::Space] {
            assert_eq!(menu.press_key(code, true), None);
        }
        menu.press_key(KeyCode::KeyS, true);
        assert_eq!(menu.selected, 1);
    }

    #[test]
    fn the_mouse_selects_and_clicks() {
        let mut menu = PauseMenu::new(true);
        menu.hover(Some(2));
        menu.hover(None);
        assert_eq!(menu.selected, 2);
        assert_eq!(menu.click(None), None);
        assert_eq!(menu.click(Some(1)), Some(Choice::Restart));
    }

    #[test]
    fn restart_can_be_off() {
        let mut menu = PauseMenu::new(false);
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
        let mut menu = PauseMenu::new(true);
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
    fn a_held_stick_moves_on_after_a_while() {
        let mut watch = PadWatch::default();
        let down = DeviceState {
            stick: (0.0, -1.0),
            ..Default::default()
        };
        let mut steps = |frames: usize| -> i32 {
            (0..frames)
                .map(|_| watch.update(&down, 1.0 / 60.0).steps)
                .sum()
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

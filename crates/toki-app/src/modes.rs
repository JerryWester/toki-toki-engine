//! The mode select, which comes before the character select. It uses the panels
//! of the options and lies over the loading screen.
//!
//! The game has no such menu: there, one walks to a counter in the lobby. Only
//! modes that work are in it (`docs/PLANNING.md`, 3G).

use toki_audio::battle::MenuSound;
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{Kind, Options, Pushed, Row, Target, Value};
use toki_render::title::MODE_SELECT;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::online::OnlineSettings;
use crate::pause::{PadInput, Press};
use crate::quick_match::server_address;

/// The matchmaking server, unless the player names another one.
pub const DEFAULT_SERVER: &str = "127.0.0.1:7777";

/// Longer than any address with a port.
const LONGEST_ADDRESS: usize = 48;
/// What a pad goes through for each character of an address.
const PAD_CHARACTERS: &str = "0123456789.:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Modes,
    Battle,
    Online,
    Direct,
}

/// What a row does when it is confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Open(Page),
    Training,
    Battle,
    Options,
    CloseGame,
    Player,
    Address,
    Connect,
    QuickMatch,
    Server,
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

const MODES: [Line; 4] = [
    line(
        "Training",
        "Practice on any stage, against an opponent of your choice.",
        Action::Training,
    ),
    line(
        "Battle",
        "Fight a match, until one of you is down.",
        Action::Open(Page::Battle),
    ),
    line(
        "Options",
        "Change the controls, the camera and the volume.",
        Action::Options,
    ),
    line("Close Game", "Return to the desktop.", Action::CloseGame),
];

const BATTLE: [Line; 2] = [
    line(
        "Offline",
        "Fight a computer opponent on any stage.",
        Action::Battle,
    ),
    line(
        "Online",
        "Fight over the internet or the local network.",
        Action::Open(Page::Online),
    ),
];

const ONLINE: [Line; 3] = [
    line(
        "Quick Match",
        "Choose a character and a stage, then fight whoever else is looking for a match.",
        Action::QuickMatch,
    ),
    line(
        "Direct Connection",
        "Fight a player whose IP address you know, as Goku against Vegeta.",
        Action::Open(Page::Direct),
    ),
    line(
        "Matchmaking Server",
        "The server that finds opponents for a quick match.",
        Action::Server,
    ),
];

const DIRECT: [Line; 3] = [
    line(
        "Player",
        "Player 1 is Goku and player 2 is Vegeta. Each of you picks a different one.",
        Action::Player,
    ),
    line(
        "Other Player's Address",
        "An IP address. Leave it empty to play against a second window on this computer.",
        Action::Address,
    ),
    line(
        "Connect",
        "Others reach player 1 through UDP port 7001, and player 2 through port 7002.",
        Action::Connect,
    ),
];

const TYPING: &str = "Type the address. On a controller, up and down change a digit, right adds one, left removes it.";
const BAD_ADDRESS: &str = "That is not an IP address. One looks like 192.168.1.5.";
const BAD_SERVER: &str = "That is no address of a server. One looks like 127.0.0.1:7777.";
const PORT_TAKEN: &str =
    "Another program uses this player's port. Is the game open twice as the same player?";

impl Page {
    fn lines(self) -> &'static [Line] {
        match self {
            Self::Modes => &MODES,
            Self::Battle => &BATTLE,
            Self::Online => &ONLINE,
            Self::Direct => &DIRECT,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Modes => "Choose a mode",
            Self::Battle => "Battle",
            Self::Online => "Online",
            Self::Direct => "Direct Connection",
        }
    }
}

/// What the player chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// On to the character select.
    Training,
    /// The same, for a match.
    Battle,
    Online(OnlineSettings),
    /// The same as for training, but with the matchmaking server at this address.
    QuickMatch(String),
    Options,
    CloseGame,
}

/// The mode select, with the last choices.
#[derive(Debug, Clone)]
pub struct ModeMenu {
    page: Page,
    selected: usize,
    /// The pages before this one, and what was selected there.
    before: Vec<(Page, usize)>,
    /// 0 or 1.
    player: usize,
    address: String,
    /// The matchmaking server.
    server: String,
    /// It has yet to be saved.
    is_server_new: bool,
    is_typing: bool,
    /// The arrow beside a value that was pushed last.
    pushed: Option<Pushed>,
    /// Why it can't connect, until the next press.
    problem: Option<&'static str>,
    /// What the last presses sound like.
    sounds: Vec<MenuSound>,
}

impl ModeMenu {
    /// `server` is the address of the matchmaking server.
    pub fn new(server: String) -> Self {
        Self {
            page: Page::Modes,
            selected: 0,
            before: Vec::new(),
            player: 0,
            address: String::new(),
            server,
            is_server_new: false,
            is_typing: false,
            pushed: None,
            problem: None,
            sounds: Vec::new(),
        }
    }

    /// The sounds since the last call.
    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    /// The address of the matchmaking server, once after it was changed.
    pub fn take_server(&mut self) -> Option<String> {
        std::mem::take(&mut self.is_server_new).then(|| self.server.clone())
    }

    fn line(&self) -> &'static Line {
        &self.page.lines()[self.selected]
    }

    fn value(&self, action: Action) -> Value {
        match action {
            Action::Player => Value::Choice(["1", "2"][self.player]),
            Action::Address | Action::Server if self.is_typing && action == self.line().action => {
                Value::Text(format!("{}_", self.text()))
            }
            Action::Server => Value::Text(self.server.clone()),
            Action::Address if self.address.is_empty() => Value::Text("This Computer".to_owned()),
            Action::Address => Value::Text(self.address.clone()),
            _ => Value::None,
        }
    }

    fn options(&self) -> Options {
        let row = |line: &Line| Row {
            label: line.label.to_owned(),
            value: self.value(line.action),
            is_on: true,
        };
        let description = match self.is_typing {
            true => TYPING,
            false => self.problem.unwrap_or(self.line().description),
        };
        let mut hints = vec![Hint::Confirm];
        if self.page != Page::Modes && !self.is_typing {
            hints.push(Hint::Return);
        }
        Options {
            kind: match self.page {
                Page::Online | Page::Direct => Kind::Values,
                _ => Kind::Pages,
            },
            title: Some(MODE_SELECT),
            subtitle: self.page.name(),
            rows: self.page.lines().iter().map(row).collect(),
            selected: self.selected,
            first: 0,
            description,
            hints,
            pushed: self.pushed,
            dialog: None,
        }
    }

    /// What to draw.
    pub fn view(&self) -> MenuPage {
        MenuPage::Options(self.options())
    }

    /// A key went down, or `repeat`s because it is held. `text` is what it
    /// types.
    pub fn press_key(&mut self, code: KeyCode, repeat: bool, text: Option<&str>) -> Option<Choice> {
        if self.is_typing {
            match code {
                KeyCode::Backspace => self.remove_character(),
                KeyCode::ArrowUp => self.press(Press::Up),
                KeyCode::ArrowDown => self.press(Press::Down),
                KeyCode::ArrowLeft => self.press(Press::Left),
                KeyCode::ArrowRight => self.press(Press::Right),
                KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Escape if !repeat => {
                    self.press(Press::Confirm)
                }
                _ => {
                    self.type_text(text.unwrap_or_default());
                    None
                }
            }
        } else {
            self.press(Press::of_key(code, repeat)?)
        }
    }

    pub fn press_pad(&mut self, input: PadInput) -> Option<Choice> {
        input.presses().find_map(|press| self.press(press))
    }

    pub fn press(&mut self, press: Press) -> Option<Choice> {
        self.problem = None;
        if self.is_typing {
            return match press {
                Press::Up => self.turn_character(1),
                Press::Down => self.turn_character(-1),
                Press::Left => self.remove_character(),
                Press::Right => {
                    self.type_text("0");
                    None
                }
                Press::Confirm | Press::Back => {
                    self.stop_typing();
                    self.sounds.push(MenuSound::Confirm);
                    None
                }
                Press::Default | Press::Clear => None,
            };
        }
        match press {
            Press::Up => self.step(-1),
            Press::Down => self.step(1),
            Press::Left => self.change(-1),
            Press::Right => self.change(1),
            Press::Confirm => return self.confirm(),
            Press::Back => {
                if let Some((page, selected)) = self.before.pop() {
                    (self.page, self.selected) = (page, selected);
                    self.pushed = None;
                    self.sounds.push(MenuSound::Cancel);
                }
            }
            Press::Default | Press::Clear => {}
        }
        None
    }

    /// The mouse moved to this place of a screen of `size` pixels.
    pub fn point(&mut self, place: [f32; 2], size: (u32, u32)) {
        if !self.is_typing
            && let Some(target) = self.options().target_at(place, size)
        {
            self.hover(target);
        }
    }

    fn hover(&mut self, target: Target) {
        let (Target::Row(row) | Target::Before(row) | Target::After(row)) = target else {
            return;
        };
        if row != self.selected {
            self.selected = row;
            self.problem = None;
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
        match button {
            MouseButton::Left => {}
            MouseButton::Right => return self.press(Press::Back),
            _ => return None,
        }
        if let Some(hint) = hint {
            return self.press(Press::of_hint(hint));
        }
        let target = self.options().target_at(place, size)?;
        if self.is_typing && target == Target::Row(self.selected) {
            return None;
        }
        self.stop_typing();
        // One click makes one sound.
        let sounds = self.sounds.len();
        self.hover(target);
        self.sounds.truncate(sounds);
        self.press(match target {
            Target::Before(_) => Press::Left,
            Target::After(_) => Press::Right,
            _ => Press::Confirm,
        })
    }

    /// Moves the selection, around the ends.
    fn step(&mut self, by: i32) {
        let count = self.page.lines().len() as i32;
        if count > 1 {
            self.selected = (self.selected as i32 + by).rem_euclid(count) as usize;
            self.sounds.push(MenuSound::Move);
        }
    }

    /// Changes the value of the selected row.
    fn change(&mut self, by: i32) {
        if self.line().action != Action::Player {
            return;
        }
        self.player = 1 - self.player;
        self.pushed = Some(Pushed {
            row: self.selected,
            is_after: by > 0,
            count: self.pushed.map_or(0, |last| last.count.wrapping_add(1)),
        });
        self.sounds.push(MenuSound::Move);
    }

    fn confirm(&mut self) -> Option<Choice> {
        let choice = match self.line().action {
            Action::Open(page) => {
                self.before.push((self.page, self.selected));
                (self.page, self.selected) = (page, 0);
                None
            }
            Action::Player => {
                self.change(1);
                return None;
            }
            Action::Address | Action::Server => {
                self.is_typing = true;
                None
            }
            Action::Connect => Some(Choice::Online(self.connect()?)),
            Action::QuickMatch => {
                let Some(server) = server_address(&self.server) else {
                    self.problem = Some(BAD_SERVER);
                    return None;
                };
                Some(Choice::QuickMatch(server))
            }
            Action::Training => Some(Choice::Training),
            Action::Battle => Some(Choice::Battle),
            Action::Options => Some(Choice::Options),
            Action::CloseGame => Some(Choice::CloseGame),
        };
        self.sounds.push(MenuSound::Confirm);
        choice
    }

    /// The connection, or None with the problem noted.
    fn connect(&mut self) -> Option<OnlineSettings> {
        let Some(settings) = OnlineSettings::direct(self.player, &self.address) else {
            self.problem = Some(BAD_ADDRESS);
            return None;
        };
        if !settings.is_port_free() {
            self.problem = Some(PORT_TAKEN);
            return None;
        }
        Some(settings)
    }

    /// What the selected row lets one type.
    fn text(&self) -> &str {
        match self.line().action {
            Action::Server => &self.server,
            _ => &self.address,
        }
    }

    fn text_mut(&mut self) -> &mut String {
        match self.line().action {
            Action::Server => &mut self.server,
            _ => &mut self.address,
        }
    }

    fn stop_typing(&mut self) {
        if std::mem::take(&mut self.is_typing) && self.line().action == Action::Server {
            if self.server.is_empty() {
                self.server = DEFAULT_SERVER.to_owned();
            }
            self.is_server_new = true;
        }
    }

    fn type_text(&mut self, text: &str) {
        // A server can have a name.
        let is_server = self.line().action == Action::Server;
        let is_wanted = |c: &char| match is_server {
            true => c.is_ascii_alphanumeric() || ".:[]-_".contains(*c),
            false => c.is_ascii_hexdigit() || ".:[]".contains(*c),
        };
        let address = self.text_mut();
        let room = LONGEST_ADDRESS.saturating_sub(address.len());
        address.extend(text.chars().filter(is_wanted).take(room));
    }

    fn remove_character(&mut self) -> Option<Choice> {
        self.text_mut().pop();
        None
    }

    /// Changes the last character to the next one that a pad can choose.
    fn turn_character(&mut self, by: i32) -> Option<Choice> {
        let all = PAD_CHARACTERS.len() as i32;
        let address = self.text_mut();
        let last = address.pop().and_then(|c| PAD_CHARACTERS.find(c));
        let next = last.map_or(0, |at| (at as i32 + by).rem_euclid(all));
        address.extend(PAD_CHARACTERS.chars().nth(next as usize));
        None
    }
}

#[cfg(test)]
mod tests {
    use toki_sim::input::pad;

    use super::*;

    const SIZE: (u32, u32) = (1280, 720);

    fn tap(menu: &mut ModeMenu, code: KeyCode) -> Option<Choice> {
        menu.press_key(code, false, None)
    }

    fn type_all(menu: &mut ModeMenu, text: &str) {
        for c in text.chars() {
            // Letters and signs come from different keys in each country.
            menu.press_key(KeyCode::KeyW, false, Some(&c.to_string()));
        }
    }

    /// The page of the direct connection.
    fn direct() -> ModeMenu {
        let mut menu = ModeMenu::new(DEFAULT_SERVER.to_owned());
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert_eq!(menu.page, Page::Direct);
        menu
    }

    #[test]
    fn every_mode_can_be_chosen() {
        let mut menu = ModeMenu::new(DEFAULT_SERVER.to_owned());
        let mut chosen = Vec::new();
        for _ in 0..MODES.len() {
            chosen.push(tap(&mut menu, KeyCode::Enter));
            if menu.page != Page::Modes {
                tap(&mut menu, KeyCode::Escape);
            }
            tap(&mut menu, KeyCode::ArrowDown);
        }
        let wanted = [
            Some(Choice::Training),
            None,
            Some(Choice::Options),
            Some(Choice::CloseGame),
        ];
        assert_eq!(chosen, wanted);
        assert_eq!(menu.selected, 0);
    }

    #[test]
    fn a_match_can_be_offline() {
        let mut menu = ModeMenu::new(DEFAULT_SERVER.to_owned());
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert_eq!(tap(&mut menu, KeyCode::Enter), Some(Choice::Battle));
    }

    #[test]
    fn pages_go_back_to_where_they_were_opened() {
        let mut menu = direct();
        menu.take_sounds();
        for (page, selected) in [(Page::Online, 1), (Page::Battle, 1), (Page::Modes, 1)] {
            tap(&mut menu, KeyCode::Escape);
            assert_eq!((menu.page, menu.selected), (page, selected));
            assert_eq!(menu.take_sounds(), [MenuSound::Cancel]);
        }
        // There is nothing before the first page.
        assert_eq!(tap(&mut menu, KeyCode::Escape), None);
        assert_eq!(menu.page, Page::Modes);
        assert!(menu.take_sounds().is_empty());
    }

    #[test]
    fn an_address_can_be_typed() {
        let mut menu = direct();
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.options().rows[0].value, Value::Choice("2"));
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::Enter);
        type_all(&mut menu, "192.16 x8.1.57");
        tap(&mut menu, KeyCode::Backspace);
        let typed = Value::Text("192.168.1.5_".to_owned());
        assert_eq!(menu.options().rows[1].value, typed);
        assert_eq!(menu.selected, 1);
        tap(&mut menu, KeyCode::Enter);
        assert!(!menu.is_typing);

        let settings = OnlineSettings::direct(1, "192.168.1.5").unwrap();
        assert_eq!(settings.player, 1);
        assert_eq!(
            OnlineSettings::direct(menu.player, &menu.address),
            Some(settings)
        );
    }

    #[test]
    fn the_server_can_be_changed() {
        let mut menu = direct();
        tap(&mut menu, KeyCode::Escape);
        tap(&mut menu, KeyCode::KeyW);
        let choice = tap(&mut menu, KeyCode::Enter);
        assert_eq!(choice, Some(Choice::QuickMatch(DEFAULT_SERVER.to_owned())));
        tap(&mut menu, KeyCode::KeyW);
        tap(&mut menu, KeyCode::Enter);
        for _ in 0..DEFAULT_SERVER.len() {
            tap(&mut menu, KeyCode::Backspace);
        }
        type_all(&mut menu, "my-server.org");
        assert_eq!(menu.take_server(), None);
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(menu.take_server(), Some("my-server.org".to_owned()));
        assert_eq!(menu.take_server(), None);
        tap(&mut menu, KeyCode::KeyS);
        let wanted = Choice::QuickMatch("my-server.org:7777".to_owned());
        assert_eq!(tap(&mut menu, KeyCode::Enter), Some(wanted));
        // Nothing at all means the default.
        menu.selected = 2;
        menu.server = "x".to_owned();
        for key in [KeyCode::Enter, KeyCode::Backspace, KeyCode::Enter] {
            tap(&mut menu, key);
        }
        assert_eq!(menu.server, DEFAULT_SERVER);
    }

    #[test]
    fn a_bad_address_is_explained() {
        let mut menu = direct();
        menu.address = "192.168".to_owned();
        tap(&mut menu, KeyCode::KeyW);
        menu.take_sounds();
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert_eq!(menu.options().description, BAD_ADDRESS);
        assert!(menu.take_sounds().is_empty());
        tap(&mut menu, KeyCode::KeyW);
        assert_ne!(menu.options().description, BAD_ADDRESS);
    }

    #[test]
    fn a_pad_can_write_an_address() {
        let mut menu = direct();
        let press = |menu: &mut ModeMenu, pressed, direction| {
            menu.press_pad(PadInput { pressed, direction })
        };
        press(&mut menu, 0, Some(Press::Down));
        press(&mut menu, pad::SOUTH, None);
        for direction in [Press::Right, Press::Up, Press::Right, Press::Down] {
            press(&mut menu, 0, Some(direction));
        }
        assert_eq!(menu.address, "1:");
        press(&mut menu, 0, Some(Press::Left));
        press(&mut menu, 0, Some(Press::Left));
        press(&mut menu, 0, Some(Press::Left));
        assert_eq!(menu.address, "");
        press(&mut menu, 0, Some(Press::Down));
        assert_eq!(menu.address, "0");
        press(&mut menu, pad::EAST, None);
        assert!(!menu.is_typing && menu.page == Page::Direct);
    }

    #[test]
    fn the_mouse_works_every_row() {
        let mut menu = ModeMenu::new(DEFAULT_SERVER.to_owned());
        let at = |menu: &ModeMenu, row| {
            let mut options = menu.options();
            options.selected = row;
            options.cursor_place(SIZE)
        };
        let place = at(&menu, 1);
        menu.point(place, SIZE);
        assert_eq!(
            (menu.selected, menu.take_sounds()),
            (1, vec![MenuSound::Move])
        );
        let place = at(&menu, 0);
        let choice = menu.click_at(MouseButton::Left, place, SIZE, None);
        assert_eq!(choice, Some(Choice::Training));
        assert_eq!(menu.take_sounds(), [MenuSound::Confirm]);
        menu.click_at(MouseButton::Right, place, SIZE, None);
        assert_eq!(menu.page, Page::Modes);

        // A click on another row ends the typing.
        let mut menu = direct();
        let place = at(&menu, 1);
        menu.click_at(MouseButton::Left, place, SIZE, None);
        assert!(menu.is_typing);
        menu.click_at(MouseButton::Left, place, SIZE, None);
        assert!(menu.is_typing);
        let place = at(&menu, 0);
        menu.point(place, SIZE);
        assert_eq!(menu.selected, 1);
        menu.click_at(MouseButton::Left, place, SIZE, None);
        assert!(!menu.is_typing && menu.selected == 0);
        menu.click_at(MouseButton::Left, place, SIZE, Some(Hint::Return));
        assert_eq!(menu.page, Page::Online);
    }

    #[test]
    fn a_page_has_its_own_name_and_every_row_a_description() {
        let pages = [Page::Modes, Page::Battle, Page::Online, Page::Direct];
        for (i, page) in pages.into_iter().enumerate() {
            // Pages with the same name would not move out of each other's way.
            assert!(pages[..i].iter().all(|other| other.name() != page.name()));
            for line in page.lines() {
                // More does not fit on the screen.
                assert!(
                    (1..=100).contains(&line.description.len()),
                    "{}",
                    line.label
                );
            }
        }
        for text in [TYPING, BAD_ADDRESS, BAD_SERVER, PORT_TAKEN] {
            assert!(text.len() <= 100, "{text}");
        }
    }
}

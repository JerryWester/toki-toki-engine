//! The rooms of the online battles: what a player sets for one, the list that a
//! search shows, and the page of the room that a player is in. The battle and
//! the way to it are in [`crate::quick_match`]. See `docs/MATCHMAKING.md`.

use toki_audio::battle::MenuSound;
use toki_net::{Filter, ListedRoom, ROOMS_PER_PAGE, RoomList, RoomSearch, RoomSettings, Status};
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{Emblem, Kind, OnlineRoom, Options, Row, Target, Value};
use toki_render::room_list::RoomLine;
use toki_render::team_panel::Member;
use toki_render::title::MODE_SELECT;
use toki_sim::checksum::StateHasher;
use winit::event::MouseButton;

use crate::pause::Press;

/// What is fought, by [`RoomSettings::rules`].
const RULES: [&str; 1] = ["1 vs 1"];
/// Whom a host would like to meet, by [`RoomSettings::policy`]. These are the
/// game's (`menu_matching_text`).
pub const POLICIES: [&str; 7] = [
    "Everyone Welcome",
    "Casual Fighting",
    "Beginners Only",
    "Advanced Players Only",
    "Consecutive Battles",
    "Seeking Friends",
    "Playing For Fun",
];
/// A room of a newer game can have others.
const UNKNOWN: &str = "---";
/// The note on a room that is not played by the game's rules only.
const HOMEBREW: &str = "Homebrew";

fn policy(settings: RoomSettings) -> &'static str {
    let name = POLICIES.get(usize::from(settings.policy));
    name.copied().unwrap_or(UNKNOWN)
}

pub fn rules(settings: RoomSettings) -> &'static str {
    let name = RULES.get(usize::from(settings.rules));
    name.copied().unwrap_or(UNKNOWN)
}

/// What the server gets instead of a password. It keeps others out of a room,
/// but is no secret that anything else should hang on.
fn key(password: &str) -> u64 {
    if password.is_empty() {
        return 0;
    }
    let mut hash = StateHasher::default();
    hash.write(password.as_bytes());
    hash.finish().max(1)
}

/// What a player sets for a room of their own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub settings: RoomSettings,
    pub password: String,
}

impl Plan {
    pub fn key(&self) -> u64 {
        key(&self.password)
    }
}

/// What a player searches for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conditions {
    /// The place in [`POLICIES`].
    pub policy: Option<u8>,
    pub is_homebrew: Option<bool>,
    pub password: String,
}

impl Conditions {
    fn filter(&self) -> Filter {
        Filter {
            rules: None,
            policy: self.policy,
            is_homebrew: self.is_homebrew,
            key: key(&self.password),
        }
    }

    /// Whether they are why somebody finds nothing.
    fn are_strict(&self) -> bool {
        *self != Self::default()
    }

    fn text(&self) -> String {
        let wanted = |i: u8| {
            policy(RoomSettings {
                policy: i,
                ..RoomSettings::default()
            })
        };
        let mut parts = vec![self.policy.map_or("All", wanted)];
        parts.extend(self.is_homebrew.map(|is_on| match is_on {
            true => HOMEBREW,
            false => "No Homebrew",
        }));
        parts.extend((!self.password.is_empty()).then_some("Password"));
        parts.join(" / ")
    }
}

/// How the search goes, if there is nothing to show.
fn list_message(status: Status, is_strict: bool) -> &'static str {
    match status {
        Status::NoServer => {
            "The matchmaking server does not answer.\nIt may be off, or too old to have rooms. Still trying."
        }
        Status::BadAddress => {
            "The matchmaking server can't be found.\nIts address is in the options, under Online Settings."
        }
        Status::Outdated => "The matchmaking server has another version than this game.",
        Status::OnlyOtherBuilds => {
            "No rooms found.\nThere are some, but only of another version\nof the engine or the game."
        }
        Status::Waiting if is_strict => "No room that matched your conditions was found.",
        Status::Waiting => "No rooms found.",
        _ => "Searching for room.",
    }
}

fn options(kind: Kind, subtitle: &'static str) -> Options {
    Options {
        kind,
        title: Some(MODE_SELECT),
        emblem: Some(Emblem::Versus),
        subtitle: subtitle.into(),
        tab: None,
        rows: Vec::new(),
        selected: 0,
        first: 0,
        description: "".into(),
        hints: Vec::new(),
        pushed: None,
        dialog: None,
        chart: None,
        palette: None,
        search: None,
        demonstration: None,
        teams: None,
        online: None,
    }
}

fn row(label: &str, is_on: bool) -> Row {
    Row {
        label: label.to_owned(),
        skill: None,
        value: Value::None,
        is_on,
    }
}

/// The page with what a search found.
pub fn list_page(
    conditions: &Conditions,
    found: Option<&RoomList>,
    status: Status,
    selected: usize,
) -> Options {
    let rooms = found.map_or(&[][..], |found| &found.rooms);
    let line = |room: &ListedRoom| RoomLine {
        host: room.name.clone(),
        rules: rules(room.settings).to_owned(),
        policy: policy(room.settings).to_owned(),
        note: match room.settings.is_homebrew {
            true => HOMEBREW.to_owned(),
            false => String::new(),
        },
        members: format!("{}/{}", room.members, room.places),
    };
    let mut hints = vec![Hint::Return];
    if !rooms.is_empty() {
        hints.insert(0, Hint::Confirm);
    }
    Options {
        rows: rooms.iter().map(|room| row(&room.name, true)).collect(),
        selected,
        description: match rooms.get(selected) {
            None => "The list looks for new rooms by itself.".into(),
            Some(room) if room.settings.is_homebrew => {
                "Enter this room. Both players keep their homebrew settings in it.".into()
            }
            Some(_) => "Enter this room. Battles in it are by the rules of the game.".into(),
        },
        hints,
        online: Some(OnlineRoom::List {
            title: "Search Results".to_owned(),
            conditions: conditions.text(),
            rooms: rooms.iter().map(line).collect(),
            first: found.map_or(0, |found| found.first.into()),
            total: found.map_or(0, |found| found.total.into()),
            message: match rooms.is_empty() {
                true => list_message(status, conditions.are_strict()).into(),
                false => "".into(),
            },
        }),
        ..options(Kind::Rooms, "Search Rooms")
    }
}

/// What the player did in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListChoice {
    /// Into this room, which has this [`toki_net::Room::key`].
    Join(ListedRoom, u64),
    Back,
}

/// The list of rooms, which stays up to date.
pub struct RoomBrowser {
    server: String,
    build: u64,
    conditions: Conditions,
    search: RoomSearch,
    /// Among those on the page.
    selected: usize,
    /// What will be selected on the page that is about to come, if it is not
    /// the same row.
    next_row: Option<usize>,
    sounds: Vec<MenuSound>,
}

impl RoomBrowser {
    /// Fails if this machine can't open a socket.
    pub fn new(server: String, build: u64, conditions: Conditions) -> std::io::Result<Self> {
        Ok(Self {
            search: RoomSearch::new(&server, build, conditions.filter())?,
            server,
            build,
            conditions,
            selected: 0,
            next_row: None,
            sounds: Vec::new(),
        })
    }

    /// Begins again with the first room, after a battle or a room.
    pub fn restart(&mut self) {
        match RoomSearch::new(&self.server, self.build, self.conditions.filter()) {
            Ok(search) => self.search = search,
            Err(e) => log::error!("rooms: {e}"),
        }
        self.selected = 0;
    }

    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    /// Call every frame while the list is shown.
    pub fn update(&mut self) {
        let chosen = self.room().map(|room| room.id);
        self.search.update();
        let Some(found) = self.search.rooms() else {
            return;
        };
        // Rooms before the selected one can go.
        let same = found.rooms.iter().position(|room| Some(room.id) == chosen);
        let last = found.rooms.len().saturating_sub(1);
        let is_new = chosen.is_some() && same.is_none();
        self.selected = match same {
            Some(at) => at,
            None if is_new => self.next_row.take().unwrap_or(self.selected).min(last),
            None => self.selected.min(last),
        };
        // So can all that were on this page.
        if found.rooms.is_empty() && found.first > 0 {
            let last = found.total.saturating_sub(1) / PER_PAGE * PER_PAGE;
            self.search.turn_to(last);
        }
    }

    fn room(&self) -> Option<&ListedRoom> {
        self.search.rooms()?.rooms.get(self.selected)
    }

    fn options(&self) -> Options {
        let status = self.search.status();
        list_page(&self.conditions, self.search.rooms(), status, self.selected)
    }

    pub fn view(&self) -> MenuPage {
        MenuPage::Options(Box::new(self.options()))
    }

    pub fn press(&mut self, press: Press) -> Option<ListChoice> {
        match press {
            Press::Up => self.step(-1),
            Press::Down => self.step(1),
            Press::Left => self.turn(-1),
            Press::Right => self.turn(1),
            Press::Confirm => {
                let room = self.room()?.clone();
                self.sounds.push(MenuSound::Confirm);
                return Some(ListChoice::Join(room, self.conditions.filter().key));
            }
            Press::Back => {
                self.sounds.push(MenuSound::Cancel);
                return Some(ListChoice::Back);
            }
            Press::Default | Press::Clear => {}
        }
        None
    }

    /// The wheel turned by this many rows.
    pub fn scroll(&mut self, by: i32) {
        self.step(by.signum());
    }

    fn step(&mut self, by: i32) {
        let Some(found) = self.search.rooms() else {
            return;
        };
        match self.selected.checked_add_signed(by as isize) {
            Some(next) if next < found.rooms.len() => {
                self.selected = next;
                self.sounds.push(MenuSound::Move);
            }
            _ => {
                self.turn(by);
                self.next_row = Some(if by < 0 { usize::MAX } else { 0 });
            }
        }
    }

    /// Goes on to the next page or the one before, if there is one.
    fn turn(&mut self, by: i32) {
        let Some(found) = self.search.rooms() else {
            return;
        };
        let next = found.first.checked_add_signed(by as i16 * PER_PAGE as i16);
        if let Some(first) = next.filter(|first| *first < found.total) {
            self.next_row = None;
            self.search.turn_to(first);
            self.sounds.push(MenuSound::Page);
        }
    }

    pub fn point(&mut self, place: [f32; 2], size: (u32, u32)) {
        if let Some(Target::Row(row)) = self.options().target_at(place, size)
            && row != self.selected
        {
            self.selected = row;
            self.sounds.push(MenuSound::Move);
        }
    }

    pub fn click_at(
        &mut self,
        button: MouseButton,
        place: [f32; 2],
        size: (u32, u32),
        hint: Option<Hint>,
    ) -> Option<ListChoice> {
        if let Some(press) = pressed_with(button, hint)? {
            return self.press(press);
        }
        let Target::Row(row) = self.options().target_at(place, size)? else {
            return None;
        };
        self.selected = row;
        self.press(Press::Confirm)
    }
}

const PER_PAGE: u16 = ROOMS_PER_PAGE as u16;
const _: () = assert!(ROOMS_PER_PAGE == toki_render::room_list::ROWS);

/// What a mouse button stands for wherever it was pressed: `Some(None)` if that
/// depends on the place, and `None` if it does nothing.
fn pressed_with(button: MouseButton, hint: Option<Hint>) -> Option<Option<Press>> {
    match (button, hint) {
        (MouseButton::Left, hint) => Some(hint.map(Press::of_hint)),
        (MouseButton::Right, _) => Some(Some(Press::Back)),
        _ => None,
    }
}

/// How it stands in the room that the player is in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomState {
    pub settings: RoomSettings,
    pub has_password: bool,
    /// This player first.
    pub members: Vec<Member>,
    /// How the server answers while there is nobody else.
    pub status: Status,
}

impl RoomState {
    fn description(&self) -> &'static str {
        if self.members.len() > 1 {
            return match (self.members[0].is_ready, self.members[1].is_ready) {
                (false, true) => "The other player is ready. The battle begins once you are too.",
                (true, _) => "Waiting for the other player to be ready.",
                _ => "Go on to the character select. Both players have to be ready.",
            };
        }
        match self.status {
            Status::Asking => "Creating room...",
            Status::Connecting => "Somebody is coming in.",
            Status::NoServer => {
                "The matchmaking server does not answer, or is too old to have rooms. Still trying."
            }
            Status::BadAddress => {
                "The matchmaking server can't be found. Its address is under Online Settings."
            }
            Status::Outdated => "The matchmaking server has another version than this game.",
            _ if self.has_password => {
                "Waiting for an opponent. Only who searches with the password finds this room."
            }
            _ => "Waiting for an opponent to come in.",
        }
    }
}

/// The rows of the page.
const READY: usize = 0;
const LEAVE: usize = 1;

/// The page of the room, with the game's list of its members.
pub fn room_page(state: &RoomState, selected: usize) -> Options {
    let is_ready = state.members.first().is_some_and(|m| m.is_ready);
    let ready = if is_ready { "Not Ready" } else { "READY!" };
    let mut rules = rules(state.settings).to_owned();
    if state.settings.is_homebrew {
        rules += " / ";
        rules += HOMEBREW;
    }
    Options {
        rows: vec![row(ready, state.members.len() > 1), row("Leave Room", true)],
        selected,
        description: match selected {
            LEAVE => "Go back. The other player has to look for another room then.".into(),
            _ => state.description().into(),
        },
        hints: vec![Hint::Confirm, Hint::Return],
        online: Some(OnlineRoom::Members {
            title: policy(state.settings).to_owned(),
            rules,
            members: state.members.clone(),
            places: 2,
        }),
        ..options(Kind::Teams, "Room")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomChoice {
    /// The player is ready, or not any more.
    Ready,
    Leave,
}

/// What is selected on that page.
#[derive(Debug, Default)]
pub struct RoomMenu {
    selected: usize,
    sounds: Vec<MenuSound>,
}

impl RoomMenu {
    pub fn view(&self, state: &RoomState) -> MenuPage {
        MenuPage::Options(Box::new(room_page(state, self.selected)))
    }

    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    /// Something happened that the player should hear.
    pub fn play(&mut self, sound: MenuSound) {
        self.sounds.push(sound);
    }

    pub fn press(&mut self, press: Press, state: &RoomState) -> Option<RoomChoice> {
        match press {
            Press::Up | Press::Down => {
                self.selected = READY + LEAVE - self.selected;
                self.sounds.push(MenuSound::Move);
            }
            Press::Confirm if self.selected == LEAVE => {
                self.sounds.push(MenuSound::Cancel);
                return Some(RoomChoice::Leave);
            }
            Press::Confirm if state.members.len() > 1 => {
                self.sounds.push(MenuSound::Confirm);
                return Some(RoomChoice::Ready);
            }
            // Leaving takes two presses, so nobody does it by accident.
            Press::Back => {
                self.selected = LEAVE;
                self.sounds.push(MenuSound::Move);
            }
            _ => {}
        }
        None
    }

    pub fn point(&mut self, place: [f32; 2], size: (u32, u32), state: &RoomState) {
        let page = room_page(state, self.selected);
        if let Some(Target::Row(row)) = page.target_at(place, size)
            && row != self.selected
        {
            self.selected = row;
            self.sounds.push(MenuSound::Move);
        }
    }

    pub fn click_at(
        &mut self,
        button: MouseButton,
        place: [f32; 2],
        size: (u32, u32),
        hint: Option<Hint>,
        state: &RoomState,
    ) -> Option<RoomChoice> {
        if let Some(press) = pressed_with(button, hint)? {
            return self.press(press, state);
        }
        let page = room_page(state, self.selected);
        let Target::Row(row) = page.target_at(place, size)? else {
            return None;
        };
        self.selected = row;
        self.press(Press::Confirm, state)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use toki_net::{Room, Search};

    use super::*;

    const SIZE: (u32, u32) = (1280, 720);

    fn server() -> String {
        let socket = toki_matchmaker::socket::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = socket.local_addr().unwrap().to_string();
        std::thread::spawn(move || toki_matchmaker::serve(&[socket]));
        address
    }

    /// Goes on until it is as wanted.
    fn wait(
        browser: &mut RoomBrowser,
        hosts: &mut [Search],
        wanted: impl Fn(&RoomBrowser) -> bool,
    ) {
        let start = Instant::now();
        while !wanted(browser) {
            browser.update();
            for host in &mut *hosts {
                assert!(host.update().is_none());
            }
            assert!(start.elapsed() < Duration::from_secs(20), "it got stuck");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_list_can_be_looked_through() {
        let server = server();
        let mut hosts: Vec<_> = (0..8)
            .map(|i| {
                let room = Room {
                    name: format!("Host {i}"),
                    settings: RoomSettings::default(),
                    key: 0,
                };
                Search::host(&server, 1, room).unwrap()
            })
            .collect();
        let mut browser = RoomBrowser::new(server, 1, Conditions::default()).unwrap();
        assert_eq!(browser.press(Press::Confirm), None);
        let has = |total: u16, first: u16| {
            move |browser: &RoomBrowser| {
                (browser.search.rooms()).is_some_and(|r| (r.total, r.first) == (total, first))
            }
        };
        wait(&mut browser, &mut hosts, has(8, 0));
        assert_eq!(browser.options().rows.len(), 6);
        // Over the end of the page to the next one, and back.
        browser.press(Press::Up);
        assert_eq!((browser.selected, browser.take_sounds()), (0, vec![]));
        for _ in 0..6 {
            browser.press(Press::Down);
        }
        let sounds = browser.take_sounds();
        assert_eq!(sounds[4..], [MenuSound::Move, MenuSound::Page]);
        wait(&mut browser, &mut hosts, has(8, 6));
        browser.update();
        assert_eq!(browser.options().rows.len(), 2);
        browser.selected = 0;
        browser.press(Press::Up);
        wait(&mut browser, &mut hosts, has(8, 0));
        browser.update();
        assert_eq!(browser.selected, 5);

        // The selected room stays so when one before it goes.
        let chosen = browser.room().unwrap().clone();
        let first = browser.search.rooms().unwrap().rooms[0].name.clone();
        let at = hosts.len() - 1;
        let gone = (0..=at).find(|i| format!("Host {i}") == first).unwrap();
        drop(hosts.remove(gone));
        wait(&mut browser, &mut hosts, has(7, 0));
        assert_eq!(browser.selected, 4);
        assert_eq!(
            browser.press(Press::Confirm),
            Some(ListChoice::Join(chosen, 0))
        );

        // The mouse.
        let mut page = browser.options();
        page.selected = 2;
        let place = page.cursor_place(SIZE);
        browser.point(place, SIZE);
        assert_eq!(browser.selected, 2);
        let choice = browser.click_at(MouseButton::Left, place, SIZE, None);
        assert!(matches!(choice, Some(ListChoice::Join(..))));
        let choice = browser.click_at(MouseButton::Right, place, SIZE, None);
        assert_eq!(choice, Some(ListChoice::Back));
        // The other page has one room left. It goes too.
        browser.press(Press::Right);
        wait(&mut browser, &mut hosts, has(7, 6));
        let last = browser.room().unwrap().name.clone();
        let named = |i: &usize| format!("Host {}", i + usize::from(*i >= gone)) == last;
        let at = (0..hosts.len()).find(named).unwrap();
        drop(hosts.remove(at));
        wait(&mut browser, &mut hosts, has(6, 0));
    }

    fn state(ready: &[bool]) -> RoomState {
        let member = |(i, &is_ready): (usize, &bool)| Member {
            name: format!("Player {i}"),
            is_host: i == 0,
            is_ready,
        };
        RoomState {
            settings: RoomSettings::default(),
            has_password: false,
            members: ready.iter().enumerate().map(member).collect(),
            status: Status::Waiting,
        }
    }

    #[test]
    fn one_is_ready_only_with_somebody_else() {
        let mut menu = RoomMenu::default();
        assert!(!room_page(&state(&[false]), 0).rows[READY].is_on);
        assert_eq!(menu.press(Press::Confirm, &state(&[false])), None);
        assert!(menu.take_sounds().is_empty());
        let both = state(&[false, true]);
        assert!(room_page(&both, 0).rows[READY].is_on);
        let choice = menu.press(Press::Confirm, &both);
        assert_eq!(choice, Some(RoomChoice::Ready));
        // Back asks for a second press.
        assert_eq!(menu.press(Press::Back, &both), None);
        let choice = menu.press(Press::Confirm, &both);
        assert_eq!(choice, Some(RoomChoice::Leave));
        let place = room_page(&both, READY).cursor_place(SIZE);
        let choice = menu.click_at(MouseButton::Left, place, SIZE, None, &both);
        assert_eq!(choice, Some(RoomChoice::Ready));
    }

    #[test]
    fn everything_that_is_said_fits() {
        let statuses = [
            Status::Asking,
            Status::Waiting,
            Status::OnlyOtherBuilds,
            Status::Connecting,
            Status::NoServer,
            Status::BadAddress,
            Status::Outdated,
        ];
        for status in statuses {
            for is_strict in [false, true] {
                let message = list_message(status, is_strict);
                assert!(message.lines().all(|line| line.len() <= 65), "{message}");
            }
            for ready in [&[false][..], &[false, false], &[false, true], &[true; 2]] {
                for has_password in [false, true] {
                    let state = RoomState {
                        status,
                        has_password,
                        ..state(ready)
                    };
                    assert!(state.description().len() <= 100);
                }
            }
        }
    }

    #[test]
    fn a_password_is_not_sent_as_it_is() {
        assert_eq!(key(""), 0);
        assert_ne!(key("goku"), 0);
        assert_ne!(key("goku"), key("Goku"));
        let conditions = Conditions {
            policy: Some(1),
            is_homebrew: Some(true),
            password: "goku".to_owned(),
        };
        assert_eq!(conditions.text(), "Casual Fighting / Homebrew / Password");
        assert_eq!(Conditions::default().text(), "All");
    }
}

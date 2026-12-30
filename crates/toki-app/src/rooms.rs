//! The rooms of the online battles: what a player sets for one, the list that a
//! search shows, and the page of the room that a player is in. The battle and
//! the way to it are in [`crate::room_visit`]. See `docs/MATCHMAKING.md`.

use toki_audio::battle::MenuSound;
use toki_net::{
    Filter, ListedRoom, PartyState, Pass, ROOMS_PER_PAGE, Room, RoomList, RoomSearch, RoomSettings,
    Rules, Sought, StageSelection, Status,
};
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{Emblem, Kind, OnlineRoom, Options, Row, Target, Value};
use toki_render::room_list::RoomLine;
use toki_render::team_panel::Member;
use toki_render::title::MODE_SELECT;
use toki_sim::checksum::StateHasher;
use winit::event::MouseButton;

use crate::address::{CODE_LENGTH, CODE_LETTERS};
use crate::pause::Press;
use crate::quest_list::full_title;
use crate::quick_match::random_number;

/// The game's names for what is fought. All else is said by the sizes of the
/// teams.
pub const RULES: [(Rules, &str); 4] = [
    (Rules::Single, "1 vs 1"),
    (Rules::Double, "2 vs 2"),
    (Rules::Triple, "3 vs 3"),
    (Rules::Custom, "Custom Teams"),
];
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
/// The note on a room whose created characters can have what only the cast has.
const UNRESTRICTED: &str = "Unrestricted";
pub const UNINTERRUPTED: &str = "Uninterrupted";

/// Any code but 0, which stands for none.
fn new_code() -> u32 {
    (random_number() >> (32 - 5 * CODE_LENGTH as u32)).max(1)
}

pub fn code_text(code: u32) -> String {
    let letters = CODE_LETTERS.as_bytes();
    let places = (0..CODE_LENGTH as u32).rev();
    places
        .map(|i| char::from(letters[(code >> (5 * i)) as usize % letters.len()]))
        .collect()
}

/// Reads [`code_text`].
pub fn read_code(text: &str) -> Option<u32> {
    if text.len() != CODE_LENGTH {
        return None;
    }
    let mut digits = text.chars().map(|c| CODE_LETTERS.find(c));
    let code = digits.try_fold(0, |code, digit| Some(code << 5 | digit? as u32))?;
    (code != 0).then_some(code)
}

fn policy(settings: RoomSettings) -> &'static str {
    let name = POLICIES.get(usize::from(settings.policy));
    name.copied().unwrap_or(UNKNOWN)
}

/// Such as "2 vs 1 vs 1".
pub fn teams_text(sizes: impl IntoIterator<Item = usize>) -> String {
    let sizes: Vec<_> = sizes.into_iter().map(|size| size.to_string()).collect();
    sizes.join(" vs ")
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
    /// The room to open, with an invite code of its own.
    pub fn room(&self, name: &str) -> Room {
        let random = || u128::from(random_number());
        Room {
            secret: random() << 96 | random() << 64 | random() << 32 | random(),
            name: name.to_owned(),
            settings: self.settings,
            key: key(&self.password),
            code: new_code(),
            members: 1,
            open: self.settings.places() as u8 - 1 - self.settings.reserved,
            reserved: self.settings.reserved,
            is_busy: false,
        }
    }
}

/// What a player searches for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Conditions {
    pub sought: Sought,
    pub rules: Option<Rules>,
    /// The place in [`POLICIES`].
    pub policy: Option<u8>,
    pub is_unrestricted: Option<bool>,
    pub password: String,
    /// The room with this invite code, and no other one.
    pub code: String,
}

impl Conditions {
    fn filter(&self) -> Filter {
        Filter {
            sought: self.sought,
            rules: self.rules,
            policy: self.policy,
            is_unrestricted: self.is_unrestricted,
            pass: Pass {
                key: key(&self.password),
                code: read_code(&self.code).unwrap_or(0),
            },
        }
    }

    /// Whether they are why somebody finds nothing.
    fn are_strict(&self) -> bool {
        let sought = match self.sought {
            Sought::Battles => Sought::Battles,
            _ => Sought::AnyQuest,
        };
        let all = Self {
            sought,
            ..Self::default()
        };
        *self != all
    }

    fn text(&self) -> String {
        if !self.code.is_empty() {
            return format!("Invite Code {}", self.code);
        }
        let wanted = |i: u8| {
            policy(RoomSettings {
                policy: i,
                ..RoomSettings::default()
            })
        };
        let mut parts = Vec::new();
        let quest = match self.sought {
            Sought::Quest(number) => full_title(number),
            _ => String::new(),
        };
        parts.extend((!quest.is_empty()).then_some(&*quest));
        let rules = RULES.iter().find(|(rules, _)| Some(*rules) == self.rules);
        parts.extend(rules.map(|(_, name)| *name));
        parts.extend(self.policy.map(wanted));
        parts.extend(self.is_unrestricted.map(|is_on| match is_on {
            true => UNRESTRICTED,
            false => "Restricted",
        }));
        parts.extend((!self.password.is_empty()).then_some("Password"));
        if parts.is_empty() {
            parts.push("All");
        }
        parts.join(" / ")
    }
}

/// How the search goes, if there is nothing to show.
fn list_message(status: Status, conditions: &Conditions) -> &'static str {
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
        Status::Waiting if !conditions.code.is_empty() => match conditions.sought {
            Sought::Battles => {
                "No room with this invite code was found.\nIf it is for a quest, search under Quests."
            }
            _ => {
                "No quest room with this invite code was found.\nIf it is for a battle, search under Battle."
            }
        },
        Status::Waiting if conditions.are_strict() => {
            "No room that matched your conditions was found."
        }
        Status::Waiting => "No rooms found.",
        _ => "Searching for room.",
    }
}

fn options(kind: Kind, subtitle: &'static str, is_quest: bool) -> Options {
    Options {
        kind,
        title: Some(MODE_SELECT),
        emblem: Some(match is_quest {
            true => Emblem::Scroll,
            false => Emblem::Versus,
        }),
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
        details: None,
        teams: None,
        quests: None,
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
        // The title of a quest is too long for its place, so it is said below.
        rules: match room.settings.quest {
            Some(number) => format!("PQ{number}"),
            None => teams_text(room.settings.sizes()),
        },
        is_quest: room.settings.quest.is_some(),
        policy: policy(room.settings).to_owned(),
        note: match room.settings.is_unrestricted {
            true => UNRESTRICTED.to_owned(),
            false => String::new(),
        },
        members: format!("{}/{}", room.members, room.settings.places()),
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
            Some(room) if room.settings.quest.is_some() => {
                let mut parts: Vec<_> = room.settings.quest.map(full_title).into_iter().collect();
                parts.extend(quest_notes(&room.settings).map(str::to_owned));
                parts.join(" / ").into()
            }
            Some(room) if room.settings.is_unrestricted => {
                "Enter this room. Created characters in it can have any skill and Super Soul."
                    .into()
            }
            Some(_) => "Enter this room.".into(),
        },
        hints,
        online: Some(OnlineRoom::List {
            title: "Search Results".to_owned(),
            conditions: conditions.text(),
            rooms: rooms.iter().map(line).collect(),
            first: found.map_or(0, |found| found.first.into()),
            total: found.map_or(0, |found| found.total.into()),
            message: match rooms.is_empty() {
                true => list_message(status, conditions).into(),
                false => "".into(),
            },
        }),
        ..options(
            Kind::Rooms,
            "Search Rooms",
            conditions.sought.is_for_quests(),
        )
    }
}

/// What the player did in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListChoice {
    /// Into this room, with what it was searched with.
    Join(ListedRoom, Pass),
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
                return Some(ListChoice::Join(room, self.conditions.filter().pass));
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
    /// For the host: the code that lets others in.
    pub code: Option<u32>,
    pub has_password: bool,
    /// `None` on the way into it.
    pub room: Option<PartyState>,
    /// This player's place in it.
    pub place: usize,
    /// As this player wants it. The host hears of it a little later.
    pub is_ready: bool,
    /// How the server answers a host.
    pub status: Status,
}

impl RoomState {
    fn count(&self) -> usize {
        self.room.as_ref().map_or(1, PartyState::count)
    }

    /// The next team after the player's own that has a place.
    fn next_team(&self) -> Option<u8> {
        let room = self.room.as_ref()?;
        let own = room.members.get(self.place)?.as_ref()?.team;
        let count = self.settings.sizes().count() as u8;
        let others = (1..count).map(|by| (own + by) % count);
        others.into_iter().find(|&team| room.has_place(team))
    }

    /// Whether there is anybody to play against, or with in a quest.
    fn has_others(&self) -> bool {
        (self.room.as_ref()).is_some_and(PartyState::has_others)
    }

    fn is_quest(&self) -> bool {
        self.settings.quest.is_some()
    }

    fn description(&self) -> &'static str {
        let is_host = self.code.is_some();
        match self.status {
            Status::NoServer if is_host => {
                return "The matchmaking server does not answer, or is too old to have rooms. Still trying.";
            }
            Status::BadAddress if is_host => {
                return "The matchmaking server can't be found. Its address is under Online Settings.";
            }
            Status::Outdated if is_host => {
                return "The matchmaking server has another version than this game.";
            }
            Status::Asking if is_host && self.count() == 1 => return "Creating room...",
            Status::Connecting if is_host => return "Somebody is coming in.",
            _ => {}
        }
        if self.count() == 1 {
            return match self.has_password {
                _ if self.is_quest() && self.has_password => {
                    "Waiting for others to join. They need the password or the invite code."
                }
                _ if self.is_quest() => "Waiting for others to join the quest.",
                true => "Waiting for opponents. They need the password or the invite code.",
                false => "Waiting for opponents to come in.",
            };
        }
        match (self.has_others(), self.is_ready) {
            (false, _) => "Everybody is in the same team. Somebody has to change to another one.",
            (true, true) => "Waiting for the other players to be ready.",
            (true, false) if self.is_quest() => {
                "The quest begins once all are ready. Nobody takes the empty places."
            }
            (true, false) if self.count() < self.settings.places() => {
                "The battle begins once all are ready. Places that nobody took stay empty."
            }
            (true, false) => "The battle begins once all are ready.",
        }
    }

    /// The entries of the page, in their order.
    fn rows(&self) -> Vec<RoomRow> {
        let code = self.code.map(RoomRow::Code);
        // In a quest, all are on the same side.
        let team = (!self.is_quest()).then_some(RoomRow::Team);
        let rows = [RoomRow::Ready].into_iter().chain(team);
        rows.chain(code).chain([RoomRow::Leave]).collect()
    }

    /// Everybody in the order of the plates, which is that of the teams.
    fn plates(&self) -> Vec<Option<Member>> {
        let Some(room) = &self.room else {
            return Vec::new();
        };
        let teams = 0..self.settings.sizes().count() as u8;
        let of_team = |team| {
            let members = room.team(team).map(|(place, member)| {
                Some(Member {
                    name: member.name.clone(),
                    is_host: place == 0,
                    is_ready: match place == self.place {
                        true => self.is_ready,
                        false => member.is_ready,
                    },
                    is_you: place == self.place,
                })
            });
            members
                .chain(std::iter::repeat(None))
                .take(room.size(team))
                .collect::<Vec<_>>()
        };
        teams.flat_map(of_team).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoomRow {
    Ready,
    Team,
    /// The host's invite code.
    Code(u32),
    Leave,
}

/// What the host set about the quest, if it is not as in the game.
fn quest_notes(settings: &RoomSettings) -> impl Iterator<Item = &'static str> {
    let notes = [
        settings.is_uninterrupted.then_some(UNINTERRUPTED),
        settings.is_level_synced.then_some("Enemy Level Sync"),
    ];
    let is_quest = settings.quest.is_some();
    notes.into_iter().flatten().filter(move |_| is_quest)
}

/// The window with the members of a room, or with its places before it is there.
pub fn members(settings: RoomSettings, members: Vec<Option<Member>>) -> OnlineRoom {
    let stage = match settings.stage {
        StageSelection::HostPick => "Host Pick",
        StageSelection::Random => "Random Stage",
    };
    let notes = quest_notes(&settings).collect::<Vec<_>>();
    let mut rules = match settings.quest {
        // Not everything fits.
        Some(number) if !notes.is_empty() => format!("PQ{number} / {}", notes.join(" / ")),
        Some(number) => full_title(number),
        None => format!("{} / {stage}", teams_text(settings.sizes())),
    };
    if settings.is_unrestricted {
        rules += " / ";
        rules += UNRESTRICTED;
    }
    OnlineRoom::Members {
        title: policy(settings).to_owned(),
        rules,
        teams: settings.sizes().collect(),
        members,
    }
}

/// The page of the room, with the game's list of its members.
pub fn room_page(state: &RoomState, selected: usize) -> Options {
    let rows = state.rows();
    let shown = |entry: &RoomRow| match *entry {
        RoomRow::Ready if state.is_ready => row("Not Ready", true),
        RoomRow::Ready => row("READY!", state.has_others()),
        RoomRow::Team => row("Change Team", state.next_team().is_some()),
        RoomRow::Code(code) => Row {
            value: Value::Text(code_text(code)),
            ..row("Invite Code", true)
        },
        RoomRow::Leave => row("Leave Room", true),
    };
    Options {
        rows: rows.iter().map(shown).collect(),
        selected,
        description: match rows.get(selected) {
            Some(RoomRow::Leave) if state.code.is_some() => {
                "Go back. Without you, the room is closed for everybody.".into()
            }
            Some(RoomRow::Leave) => "Go back to the list of rooms.".into(),
            Some(RoomRow::Code(_)) if state.is_quest() => {
                "Tell it to friends: with it, Search Rooms under Quests finds this one.".into()
            }
            Some(RoomRow::Code(_)) if state.settings.reserved > 0 => {
                "Tell it to friends: Search Rooms finds this one with it. Some places are only for them."
                    .into()
            }
            Some(RoomRow::Code(_)) => {
                "Tell it to friends: Search Rooms finds this one with it, whatever its password.".into()
            }
            Some(RoomRow::Team) => "Go to the next team that has a place left.".into(),
            _ => state.description().into(),
        },
        hints: vec![Hint::Confirm, Hint::Return],
        online: Some(members(state.settings, state.plates())),
        ..options(Kind::Teams, "Room", state.is_quest())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomChoice {
    /// The player is ready, or not any more.
    Ready,
    /// To this team.
    Team(u8),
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
                let count = state.rows().len();
                let by = if press == Press::Up { count - 1 } else { 1 };
                self.selected = (self.selected + by) % count;
                self.sounds.push(MenuSound::Move);
            }
            Press::Confirm => {
                let choice = match *state.rows().get(self.selected)? {
                    RoomRow::Ready if state.is_ready || state.has_others() => RoomChoice::Ready,
                    RoomRow::Team => RoomChoice::Team(state.next_team()?),
                    RoomRow::Leave => {
                        self.sounds.push(MenuSound::Cancel);
                        return Some(RoomChoice::Leave);
                    }
                    RoomRow::Ready | RoomRow::Code(_) => return None,
                };
                self.sounds.push(MenuSound::Confirm);
                return Some(choice);
            }
            // Leaving takes two presses, so nobody does it by accident.
            Press::Back => {
                self.selected = state.rows().len() - 1;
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

    use toki_net::Search;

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
                let room = Plan::default().room(&format!("Host {i}"));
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
            Some(ListChoice::Join(chosen, Pass::default()))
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

    /// A room of two teams of two, with members by their teams and whether they
    /// are ready. The player is the first one.
    fn state(members: &[(u8, bool)]) -> RoomState {
        let settings = RoomSettings {
            teams: [2, 2, 0, 0, 0, 0],
            ..RoomSettings::default()
        };
        let member = |(i, &(team, is_ready)): (usize, &(u8, bool))| {
            Some(toki_net::Member {
                name: format!("Player {i}"),
                team,
                is_ready,
                has_chosen: false,
            })
        };
        let members: Vec<_> = members.iter().enumerate().map(member).collect();
        RoomState {
            settings,
            code: Some(1),
            has_password: false,
            is_ready: members[0].as_ref().unwrap().is_ready,
            room: Some(PartyState::new(settings, members)),
            place: 0,
            status: Status::Waiting,
        }
    }

    #[test]
    fn one_is_ready_only_with_opponents() {
        let mut menu = RoomMenu::default();
        for alone in [&[(0, false)][..], &[(0, false), (0, true)]] {
            assert!(!room_page(&state(alone), 0).rows[0].is_on);
            assert_eq!(menu.press(Press::Confirm, &state(alone)), None);
        }
        assert!(menu.take_sounds().is_empty());
        let both = state(&[(0, false), (1, true)]);
        assert!(room_page(&both, 0).rows[0].is_on);
        let choice = menu.press(Press::Confirm, &both);
        assert_eq!(choice, Some(RoomChoice::Ready));
        // Back asks for a second press.
        assert_eq!(menu.press(Press::Back, &both), None);
        let choice = menu.press(Press::Confirm, &both);
        assert_eq!(choice, Some(RoomChoice::Leave));
        let place = room_page(&both, 0).cursor_place(SIZE);
        let choice = menu.click_at(MouseButton::Left, place, SIZE, None, &both);
        assert_eq!(choice, Some(RoomChoice::Ready));
    }

    #[test]
    fn a_quest_has_one_side_and_begins_with_two() {
        let of_quest = |members: &[(u8, bool)]| {
            let mut state = state(members);
            state.settings.quest = Some(184);
            state.settings.teams = [3, 0, 0, 0, 0, 0];
            state.room.as_mut().unwrap().settings = state.settings;
            state
        };
        let alone = room_page(&of_quest(&[(0, false)]), 0);
        assert!(!alone.rows[0].is_on);
        let both = room_page(&of_quest(&[(0, false), (0, true)]), 0);
        assert!(both.rows[0].is_on);
        let labels: Vec<_> = both.rows.iter().map(|row| &*row.label).collect();
        assert_eq!(labels, ["READY!", "Invite Code", "Leave Room"]);
        let Some(OnlineRoom::Members { rules, teams, .. }) = both.online else {
            panic!("no members");
        };
        assert_eq!(teams, [3]);
        assert_eq!(rules, "PQ184. The Invincible Duo");
        let conditions = Conditions {
            sought: Sought::Quest(184),
            ..Conditions::default()
        };
        assert_eq!(conditions.text(), "PQ184. The Invincible Duo");
        assert!(conditions.are_strict());
        let any = Conditions {
            sought: Sought::AnyQuest,
            ..Conditions::default()
        };
        assert_eq!((any.are_strict(), &*any.text()), (false, "All"));
    }

    #[test]
    fn players_change_to_teams_with_a_place() {
        let mut menu = RoomMenu::default();
        let some = state(&[(0, false), (1, false)]);
        menu.press(Press::Down, &some);
        let choice = menu.press(Press::Confirm, &some);
        assert_eq!(choice, Some(RoomChoice::Team(1)));
        let full = state(&[(0, false), (1, false), (1, false)]);
        assert!(!room_page(&full, 0).rows[1].is_on);
        assert_eq!(menu.press(Press::Confirm, &full), None);
        // The plates are in the order of the teams, with gaps.
        let state = state(&[(1, false), (0, true), (1, false)]);
        let plates = state.plates();
        let names: Vec<_> = plates
            .iter()
            .map(|p| p.as_ref().map(|m| (&*m.name, m.is_you, m.is_host)))
            .collect();
        assert_eq!(
            names,
            [
                Some(("Player 1", false, false)),
                None,
                Some(("Player 0", true, true)),
                Some(("Player 2", false, false)),
            ]
        );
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
        let code = Conditions {
            code: "K7M2QX".to_owned(),
            ..Conditions::default()
        };
        let policy = Conditions {
            policy: Some(1),
            ..Conditions::default()
        };
        let quest = Conditions {
            sought: Sought::Quest(3),
            code: "K7M2QX".to_owned(),
            ..Conditions::default()
        };
        for status in statuses {
            for conditions in [&Conditions::default(), &code, &policy, &quest] {
                let message = list_message(status, conditions);
                assert!(message.lines().all(|line| line.len() <= 65), "{message}");
            }
            let rooms = [
                &[(0, false)][..],
                &[(0, false), (0, false)],
                &[(0, false), (1, false)],
                &[(0, true), (1, false)],
                &[(0, false), (1, false), (0, false), (1, false)],
            ];
            for members in rooms {
                for (code, reserved) in [(None, 0), (Some(1), 0), (Some(1), 1)] {
                    let mut state = RoomState {
                        status,
                        code,
                        has_password: reserved > 0,
                        ..state(members)
                    };
                    state.settings.reserved = reserved;
                    for quest in [None, Some(3)] {
                        state.settings.quest = quest;
                        for row in 0..state.rows().len() {
                            let text = room_page(&state, row).description;
                            assert!((1..=100).contains(&text.len()), "{text}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_code_can_be_told_and_typed() {
        for code in [1, 31, 32, (1 << 30) - 1, new_code()] {
            let text = code_text(code);
            assert_eq!(text.len(), CODE_LENGTH);
            assert_eq!(read_code(&text), Some(code), "{text}");
        }
        for wrong in ["", "222222", "K7M2Q", "K7M2QXY", "K7M2Q1"] {
            assert_eq!(read_code(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_password_is_not_sent_as_it_is() {
        assert_eq!(key(""), 0);
        assert_ne!(key("goku"), 0);
        assert_ne!(key("goku"), key("Goku"));
        let conditions = Conditions {
            policy: Some(1),
            is_unrestricted: Some(true),
            password: "goku".to_owned(),
            rules: Some(Rules::Double),
            ..Conditions::default()
        };
        assert_eq!(
            conditions.text(),
            "2 vs 2 / Casual Fighting / Unrestricted / Password"
        );
        assert_eq!(Conditions::default().text(), "All");
    }
}

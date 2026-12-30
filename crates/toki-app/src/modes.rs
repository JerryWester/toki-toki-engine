//! The mode select, which comes before the character select. It uses the panels
//! of the options and lies over the loading screen.
//!
//! The game has no such menu: there, one walks to a counter in the lobby. Only
//! modes that work are in it (`docs/PLANNING.md`, 3G).

use toki_audio::battle::MenuSound;
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{Emblem, Kind, Options, Pushed, Row, Target, Value};
use toki_render::team_panel::PLACES;
use toki_render::title::MODE_SELECT;
use toki_sim::fighter::Team;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::address::{self, Of};
use crate::online::OnlineSettings;
use crate::pause::{PadInput, Press};
use crate::rooms::{Conditions, POLICIES, Plan, rules};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Modes,
    Battle,
    Offline,
    Teams,
    Online,
    Direct,
    CreateRoom,
    SearchRooms,
}

/// What a row does when it is confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Open(Page),
    Training,
    /// With this many fighters on each side.
    Battle(usize),
    TeamCount,
    /// The size of this team.
    TeamSize(usize),
    /// A battle of the teams that were set.
    TeamBattle,
    Create,
    Options,
    CloseGame,
    Player,
    Address,
    Connect,
    QuickMatch,
    /// What a room of the player's own is like.
    Rules,
    Policy,
    Homebrew,
    Password,
    CreateRoom,
    /// What rooms are searched for.
    WantedPolicy,
    WantedHomebrew,
    WantedPassword,
    SearchRooms,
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

const MODES: [Line; 5] = [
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
    line(
        "Create Character",
        "Make fighters of your own, change them, or bring them in from the game.",
        Action::Create,
    ),
    line(
        "Options",
        "Change the controls, the camera, the volume and the matchmaking server.",
        Action::Options,
    ),
    line("Close Game", "Return to the desktop.", Action::CloseGame),
];

const BATTLE: [Line; 2] = [
    line(
        "Offline",
        "Fight computer opponents on any stage, alone or with allies.",
        Action::Open(Page::Offline),
    ),
    line(
        "Online",
        "Fight over the internet or the local network.",
        Action::Open(Page::Online),
    ),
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
    line(
        "Custom Teams",
        "Choose how many teams there are, and how many fighters each one has.",
        Action::Open(Page::Teams),
    ),
];

/// Those of teams that are not there are left out.
const TEAMS: [Line; 8] = [
    line(
        "Number of Teams",
        "Every team fights all others. Six fighters have room, so up to six teams do.",
        Action::TeamCount,
    ),
    line(
        "Your Team",
        "You and your allies. There can be six fighters in all teams together.",
        Action::TeamSize(0),
    ),
    line("Team 2", TEAM_SIZE, Action::TeamSize(1)),
    line("Team 3", TEAM_SIZE, Action::TeamSize(2)),
    line("Team 4", TEAM_SIZE, Action::TeamSize(3)),
    line("Team 5", TEAM_SIZE, Action::TeamSize(4)),
    line("Team 6", TEAM_SIZE, Action::TeamSize(5)),
    line(
        "Choose Characters",
        "Go on with these teams: first your team, then the others in their order.",
        Action::TeamBattle,
    ),
];
const TEAM_SIZE: &str =
    "Opponents that fight as one team. There can be six fighters in all teams together.";
/// There are places for this many teams, with one fighter each.
const MOST_TEAMS: usize = PLACES;
const _: () = assert!(MOST_TEAMS <= Team::ALL.len());

const ONLINE: [Line; 4] = [
    line(
        "Quick Match",
        "Choose a character and a stage, then fight whoever else is looking for a match.",
        Action::QuickMatch,
    ),
    line(
        "Create Room",
        "Create a room and wait for an opponent to come in.",
        Action::Open(Page::CreateRoom),
    ),
    line(
        "Search Rooms",
        "Specify conditions and find a room with a battle opponent.",
        Action::Open(Page::SearchRooms),
    ),
    line(
        "Direct Connection",
        "Choose a character and a stage, then fight a player whose IP address you know.",
        Action::Open(Page::Direct),
    ),
];

const CREATE_ROOM: [Line; 5] = [
    line(
        "Match Rules",
        "One player against another. Online battles are for two so far.",
        Action::Rules,
    ),
    line(
        "Gameplay Policy",
        "Tells others what kind of opponent you would like to meet.",
        Action::Policy,
    ),
    line(
        "Homebrew Settings",
        "ON lets both players keep their homebrew settings. OFF is by the rules of the game.",
        Action::Homebrew,
    ),
    line(
        "Password",
        "Only those who search with the same password find the room. Leave it empty for everybody.",
        Action::Password,
    ),
    line(
        "Create Room",
        "Open the room. Your name in it is under Online Settings, in the options.",
        Action::CreateRoom,
    ),
];

const SEARCH_ROOMS: [Line; 4] = [
    line(
        "Gameplay Policy",
        "Only list rooms with this policy.",
        Action::WantedPolicy,
    ),
    line(
        "Homebrew Settings",
        "Only list rooms that allow homebrew settings, or only those that do not.",
        Action::WantedHomebrew,
    ),
    line(
        "Password",
        "Finds rooms with this password. Leave it empty for rooms that are open to everybody.",
        Action::WantedPassword,
    ),
    line(
        "Search",
        "Show the rooms that match your conditions.",
        Action::SearchRooms,
    ),
];

const DIRECT: [Line; 3] = [
    line(
        "Player",
        "One of you has to be player 1, and the other one player 2.",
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

const BAD_ADDRESS: &str = "That is not an IP address. One looks like 192.168.1.5.";
const PORT_TAKEN: &str =
    "Another program uses this player's port. Is the game open twice as the same player?";

impl Page {
    fn lines(self) -> &'static [Line] {
        match self {
            Self::Modes => &MODES,
            Self::Battle => &BATTLE,
            Self::Offline => &OFFLINE,
            Self::Teams => &TEAMS,
            Self::Online => &ONLINE,
            Self::Direct => &DIRECT,
            Self::CreateRoom => &CREATE_ROOM,
            Self::SearchRooms => &SEARCH_ROOMS,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Modes => "Choose a mode",
            Self::Battle => "Battle",
            Self::Offline => "Offline",
            Self::Teams => "Custom Teams",
            Self::Online => "Online",
            Self::Direct => "Direct Connection",
            Self::CreateRoom => "Create Room",
            Self::SearchRooms => "Search Conditions",
        }
    }
}

/// What the player chose.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// On to the character select.
    Training,
    /// The same, for a match of teams with this many fighters. The first one is
    /// the player's.
    Battle(Vec<usize>),
    /// On to the character select, and then to the player at that address.
    Online(OnlineSettings),
    /// The same, and then the search for an opponent.
    QuickMatch,
    /// Into a room like this, which others can enter.
    CreateRoom(Plan),
    /// On to the list of the rooms like this.
    SearchRooms(Conditions),
    /// On to the menu for created characters.
    Create,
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
    /// How many fight in each team of the player's own setting.
    teams: Vec<usize>,
    /// 0 or 1.
    player: usize,
    address: String,
    is_typing: bool,
    /// The player's own room, and what other rooms are searched for.
    plan: Plan,
    conditions: Conditions,
    /// The arrow beside a value that was pushed last.
    pushed: Option<Pushed>,
    /// Why it can't connect, until the next press.
    problem: Option<&'static str>,
    /// What the last presses sound like.
    sounds: Vec<MenuSound>,
}

impl ModeMenu {
    pub fn new() -> Self {
        Self {
            page: Page::Modes,
            selected: 0,
            before: Vec::new(),
            teams: vec![2, 2],
            player: 0,
            address: String::new(),
            is_typing: false,
            plan: Plan::default(),
            conditions: Conditions::default(),
            pushed: None,
            problem: None,
            sounds: Vec::new(),
        }
    }

    /// The sounds since the last call.
    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    /// Whether keys write an address or a password.
    pub fn is_typing(&self) -> bool {
        self.is_typing
    }

    /// The rows of the page.
    fn lines(&self) -> impl Iterator<Item = &'static Line> {
        let teams = self.teams.len();
        let lines = self.page.lines().iter();
        lines.filter(move |line| !matches!(line.action, Action::TeamSize(team) if team >= teams))
    }

    fn line(&self) -> &'static Line {
        let mut lines = self.lines();
        lines.nth(self.selected).expect("a selected row")
    }

    /// What the selected row takes, if it is typed.
    fn typed(&mut self) -> Option<(&mut String, Of)> {
        match self.line().action {
            Action::Address => Some((&mut self.address, Of::Player)),
            Action::Password => Some((&mut self.plan.password, Of::Name)),
            Action::WantedPassword => Some((&mut self.conditions.password, Of::Name)),
            _ => None,
        }
    }

    fn value(&self, action: Action) -> Value {
        let settings = &self.plan.settings;
        let on_off = |is_on: bool| if is_on { "ON" } else { "OFF" };
        let password = |password: &str| match password {
            _ if self.is_typing && self.line().action == action => format!("{password}_"),
            "" => "None".to_owned(),
            password => password.to_owned(),
        };
        match action {
            Action::Rules => Value::Text(rules(*settings).to_owned()),
            Action::Policy => Value::Choice(POLICIES[usize::from(settings.policy)].into()),
            Action::Homebrew => Value::Choice(on_off(settings.is_homebrew).into()),
            Action::Password => Value::Text(password(&self.plan.password)),
            Action::WantedPolicy => {
                let wanted = self.conditions.policy;
                Value::Choice(wanted.map_or("All", |i| POLICIES[usize::from(i)]).into())
            }
            Action::WantedHomebrew => {
                Value::Choice(self.conditions.is_homebrew.map_or("All", on_off).into())
            }
            Action::WantedPassword => Value::Text(password(&self.conditions.password)),
            Action::Player => Value::Choice(["1", "2"][self.player].into()),
            Action::TeamCount => Value::Choice(self.teams.len().to_string().into()),
            Action::TeamSize(team) => Value::Choice(self.teams[team].to_string().into()),
            Action::Address if self.is_typing => Value::Text(format!("{}_", self.address)),
            Action::Address if self.address.is_empty() => Value::Text("This Computer".to_owned()),
            Action::Address => Value::Text(self.address.clone()),
            _ => Value::None,
        }
    }

    /// Jerry chose them. Quests, once there are some, get [`Emblem::Scroll`].
    fn emblem(&self) -> Emblem {
        match (self.page, self.line().action) {
            (Page::Modes, Action::Training) => Emblem::MeditatingFighter,
            (Page::Modes, Action::Create) => Emblem::KanjiMartial,
            (Page::Modes, Action::Options) => Emblem::VoteBox,
            (Page::Modes, Action::CloseGame) => Emblem::TeleportArrow,
            // Battle, and the pages behind it.
            _ => Emblem::Versus,
        }
    }

    fn options(&self) -> Options {
        let row = |line: &Line| Row {
            label: line.label.to_owned(),
            skill: None,
            value: self.value(line.action),
            is_on: true,
        };
        let description = match self.is_typing {
            true => match self.line().action {
                Action::Address => Of::Player.hint(),
                _ => Of::Name.hint(),
            },
            false => self.problem.unwrap_or(self.line().description),
        };
        let mut hints = vec![Hint::Confirm];
        if self.page != Page::Modes && !self.is_typing {
            hints.push(Hint::Return);
        }
        Options {
            kind: match self.page {
                Page::Direct | Page::CreateRoom | Page::SearchRooms => Kind::Values,
                Page::Teams => Kind::Teams,
                _ => Kind::Pages,
            },
            title: Some(MODE_SELECT),
            emblem: Some(self.emblem()),
            subtitle: self.page.name().into(),
            tab: None,
            rows: self.lines().map(row).collect(),
            selected: self.selected,
            first: 0,
            description: description.into(),
            hints,
            pushed: self.pushed,
            dialog: None,
            chart: None,
            palette: None,
            search: None,
            demonstration: None,
            teams: (self.page == Page::Teams).then(|| self.teams.clone()),
            online: None,
        }
    }

    /// What to draw.
    pub fn view(&self) -> MenuPage {
        MenuPage::Options(Box::new(self.options()))
    }

    /// A key went down, or `repeat`s because it is held. `text` is what it
    /// types.
    pub fn press_key(&mut self, code: KeyCode, repeat: bool, text: Option<&str>) -> Option<Choice> {
        let is_typing = self.is_typing;
        let press = match self.typed().filter(|_| is_typing) {
            Some((typed, of)) => address::press_key(typed, of, code, repeat, text),
            None => Press::of_key(code, repeat),
        };
        self.press(press?)
    }

    pub fn press_pad(&mut self, input: PadInput) -> Option<Choice> {
        input.presses().find_map(|press| self.press(press))
    }

    pub fn press(&mut self, press: Press) -> Option<Choice> {
        self.problem = None;
        if self.is_typing {
            if self
                .typed()
                .is_none_or(|(typed, of)| address::press(typed, of, press))
            {
                self.is_typing = false;
                self.sounds.push(MenuSound::Confirm);
            }
            return None;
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
        self.is_typing = false;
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
        let count = self.lines().count() as i32;
        if count > 1 {
            self.selected = (self.selected as i32 + by).rem_euclid(count) as usize;
            self.sounds.push(MenuSound::Move);
        }
    }

    /// Changes the value of the selected row.
    fn change(&mut self, by: i32) {
        let is_changed = match self.line().action {
            Action::Player => {
                self.player = 1 - self.player;
                true
            }
            Action::TeamCount => self.change_count(by),
            Action::TeamSize(team) => self.change_size(team, by),
            Action::Policy => {
                let policy = i32::from(self.plan.settings.policy) + by;
                self.plan.settings.policy = policy.rem_euclid(POLICIES.len() as i32) as u8;
                true
            }
            Action::Homebrew => {
                self.plan.settings.is_homebrew ^= true;
                true
            }
            Action::WantedPolicy => {
                // The first one is for all.
                let count = POLICIES.len() as i32 + 1;
                let policy = self.conditions.policy.map_or(0, |i| i32::from(i) + 1) + by;
                self.conditions.policy = match policy.rem_euclid(count) {
                    0 => None,
                    i => Some(i as u8 - 1),
                };
                true
            }
            Action::WantedHomebrew => {
                const ALL: [Option<bool>; 3] = [None, Some(false), Some(true)];
                let at = ALL.iter().position(|v| *v == self.conditions.is_homebrew);
                let next = (at.unwrap_or(0) as i32 + by).rem_euclid(ALL.len() as i32);
                self.conditions.is_homebrew = ALL[next as usize];
                true
            }
            _ => false,
        };
        if !is_changed {
            return;
        }
        self.pushed = Some(Pushed {
            row: self.selected,
            is_after: by > 0,
            count: self.pushed.map_or(0, |last| last.count.wrapping_add(1)),
        });
        self.sounds.push(MenuSound::Move);
    }

    /// Adds a team with one fighter or takes the last one away, if it can.
    fn change_count(&mut self, by: i32) -> bool {
        let count = self.teams.len();
        if by > 0 && count < MOST_TEAMS {
            if self.teams.iter().sum::<usize>() == PLACES {
                // Its fighter comes from the largest team.
                let largest = (0..count).max_by_key(|&team| self.teams[team]);
                self.teams[largest.unwrap_or(0)] -= 1;
            }
            self.teams.push(1);
        } else if by < 0 && count > 2 {
            self.teams.pop();
        }
        self.teams.len() != count
    }

    fn change_size(&mut self, team: usize, by: i32) -> bool {
        let count: usize = self.teams.iter().sum();
        let size = &mut self.teams[team];
        match by > 0 {
            true if count < PLACES => *size += 1,
            false if *size > 1 => *size -= 1,
            _ => return false,
        }
        true
    }

    fn confirm(&mut self) -> Option<Choice> {
        let choice = match self.line().action {
            Action::Open(page) => {
                self.before.push((self.page, self.selected));
                (self.page, self.selected) = (page, 0);
                None
            }
            Action::Player
            | Action::TeamCount
            | Action::TeamSize(_)
            | Action::Rules
            | Action::Policy
            | Action::Homebrew
            | Action::WantedPolicy
            | Action::WantedHomebrew => {
                self.change(1);
                return None;
            }
            Action::CreateRoom => Some(Choice::CreateRoom(self.plan.clone())),
            Action::SearchRooms => Some(Choice::SearchRooms(self.conditions.clone())),
            Action::Address | Action::Password | Action::WantedPassword => {
                self.is_typing = true;
                None
            }
            Action::Connect => Some(Choice::Online(self.connect()?)),
            Action::QuickMatch => Some(Choice::QuickMatch),
            Action::Training => Some(Choice::Training),
            Action::Battle(size) => Some(Choice::Battle(vec![size; 2])),
            Action::TeamBattle => Some(Choice::Battle(self.teams.clone())),
            Action::Create => Some(Choice::Create),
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
        let mut menu = ModeMenu::new();
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        tap(&mut menu, KeyCode::KeyW);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert_eq!(menu.page, Page::Direct);
        menu
    }

    #[test]
    fn every_mode_can_be_chosen() {
        let mut menu = ModeMenu::new();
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
            Some(Choice::Create),
            Some(Choice::Options),
            Some(Choice::CloseGame),
        ];
        assert_eq!(chosen, wanted);
        assert_eq!(menu.selected, 0);
    }

    #[test]
    fn the_emblem_follows_the_selected_mode() {
        let mut menu = ModeMenu::new();
        let mut emblems = Vec::new();
        for _ in 0..MODES.len() {
            emblems.push(menu.options().emblem);
            tap(&mut menu, KeyCode::ArrowDown);
        }
        let wanted = [
            Emblem::MeditatingFighter,
            Emblem::Versus,
            Emblem::KanjiMartial,
            Emblem::VoteBox,
            Emblem::TeleportArrow,
        ];
        assert_eq!(emblems, wanted.map(Some));
        // The pages behind Battle keep its emblem.
        assert_eq!(direct().options().emblem, Some(Emblem::Versus));
    }

    #[test]
    fn a_match_can_be_offline() {
        let mut menu = ModeMenu::new();
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        for size in 1..=3 {
            let choice = tap(&mut menu, KeyCode::Enter);
            assert_eq!(choice, Some(Choice::Battle(vec![size; 2])));
            tap(&mut menu, KeyCode::KeyS);
        }
    }

    /// The page with the player's own teams.
    fn teams() -> ModeMenu {
        let mut menu = ModeMenu::new();
        for key in [
            KeyCode::KeyS,
            KeyCode::Enter,
            KeyCode::Enter,
            KeyCode::KeyW,
            KeyCode::Enter,
        ] {
            assert_eq!(tap(&mut menu, key), None);
        }
        assert_eq!(menu.page, Page::Teams);
        menu
    }

    #[test]
    fn teams_can_have_any_size_with_room_for_six() {
        let mut menu = teams();
        let labels = |menu: &ModeMenu| {
            let rows = menu.options().rows;
            rows.into_iter().map(|row| row.label).collect::<Vec<_>>()
        };
        assert_eq!(
            labels(&menu),
            [
                "Number of Teams",
                "Your Team",
                "Team 2",
                "Choose Characters"
            ]
        );
        // One against five.
        menu.take_sounds();
        tap(&mut menu, KeyCode::KeyS);
        for _ in 0..3 {
            tap(&mut menu, KeyCode::KeyA);
        }
        assert_eq!(menu.teams, [1, 2]);
        let sounds = menu.take_sounds();
        assert_eq!(sounds, [MenuSound::Move; 2], "one fighter has to stay");
        tap(&mut menu, KeyCode::KeyS);
        for _ in 0..9 {
            tap(&mut menu, KeyCode::KeyD);
        }
        assert_eq!(menu.teams, [1, 5]);
        tap(&mut menu, KeyCode::KeyS);
        let choice = tap(&mut menu, KeyCode::Enter);
        assert_eq!(choice, Some(Choice::Battle(vec![1, 5])));

        // Every new team takes a fighter from the largest.
        tap(&mut menu, KeyCode::KeyS);
        for wanted in [&[1, 4, 1][..], &[1, 3, 1, 1], &[1, 2, 1, 1, 1], &[1; 6]] {
            tap(&mut menu, KeyCode::KeyD);
            assert_eq!(menu.teams, wanted);
            assert_eq!(menu.options().teams.as_deref(), Some(wanted));
            assert_eq!(labels(&menu).len(), wanted.len() + 2);
        }
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.teams.len(), MOST_TEAMS);
        for _ in 0..9 {
            tap(&mut menu, KeyCode::KeyA);
        }
        assert_eq!(menu.teams, [1, 1]);
        // They are still there after a look at another page.
        tap(&mut menu, KeyCode::Escape);
        assert_eq!(menu.options().teams, None);
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(menu.teams, [1, 1]);
    }

    #[test]
    fn pages_go_back_to_where_they_were_opened() {
        let mut menu = direct();
        menu.take_sounds();
        for (page, selected) in [(Page::Online, 3), (Page::Battle, 1), (Page::Modes, 1)] {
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
        assert_eq!(menu.options().rows[0].value, Value::Choice("2".into()));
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
    fn a_quick_match_can_be_chosen() {
        let mut menu = direct();
        tap(&mut menu, KeyCode::Escape);
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), Some(Choice::QuickMatch));
    }

    #[test]
    fn a_room_can_be_planned_and_searched_for() {
        let mut menu = direct();
        for key in [
            KeyCode::Escape,
            KeyCode::KeyW,
            KeyCode::KeyW,
            KeyCode::Enter,
        ] {
            tap(&mut menu, key);
        }
        assert_eq!(menu.page, Page::CreateRoom);
        // There is nothing to change about the rules yet.
        menu.take_sounds();
        tap(&mut menu, KeyCode::KeyD);
        assert!(menu.take_sounds().is_empty());
        for key in [
            KeyCode::KeyS,
            KeyCode::KeyA,
            KeyCode::KeyA,
            KeyCode::KeyS,
            KeyCode::KeyD,
            KeyCode::KeyS,
            KeyCode::Enter,
        ] {
            tap(&mut menu, key);
        }
        assert!(menu.is_typing());
        assert_eq!(menu.options().description, address::TYPING_NAME);
        type_all(&mut menu, "Capsule 1");
        assert_eq!(
            menu.options().rows[3].value,
            Value::Text("Capsule 1_".into())
        );
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::KeyS);
        let Some(Choice::CreateRoom(plan)) = tap(&mut menu, KeyCode::Enter) else {
            panic!("no room");
        };
        assert_eq!(POLICIES[usize::from(plan.settings.policy)], POLICIES[5]);
        assert!(plan.settings.is_homebrew);
        assert_eq!(plan.password, "Capsule 1");

        // The search has its own choices.
        tap(&mut menu, KeyCode::Escape);
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(menu.page, Page::SearchRooms);
        tap(&mut menu, KeyCode::KeyW);
        let choice = tap(&mut menu, KeyCode::Enter);
        assert_eq!(choice, Some(Choice::SearchRooms(Conditions::default())));
        tap(&mut menu, KeyCode::KeyS);
        for _ in 0..POLICIES.len() {
            tap(&mut menu, KeyCode::KeyD);
        }
        assert_eq!(menu.conditions.policy, Some(6));
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.conditions.policy, None);
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.conditions.is_homebrew, Some(false));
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
            menu.press_pad(PadInput {
                pressed,
                direction,
                is_repeat: false,
            })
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
        let mut menu = ModeMenu::new();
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
        let pages = [
            Page::Modes,
            Page::Battle,
            Page::Offline,
            Page::Teams,
            Page::Online,
            Page::Direct,
            Page::CreateRoom,
            Page::SearchRooms,
        ];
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
        for text in [
            address::TYPING,
            address::TYPING_NAME,
            BAD_ADDRESS,
            PORT_TAKEN,
        ] {
            assert!(text.len() <= 100, "{text}");
        }
    }
}

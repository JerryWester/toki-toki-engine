//! The mode select, which comes before the character select. It uses the panels
//! of the options and lies over the loading screen.
//!
//! The game has no such menu: there, one walks to a counter in the lobby. Only
//! modes that work are in it (`docs/PLANNING.md`, 3G).

use std::sync::Arc;

use toki_audio::battle::MenuSound;
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{Emblem, Kind, Options, Pushed, Row, Target, Value};
use toki_render::quest_menu::{PAGES, QuestCard, QuestPage};
use toki_render::team_panel::PLACES;
use toki_render::title::{MODE_SELECT, PARALLEL_QUESTS as QUEST_TITLE};
use toki_sim::fighter::Team;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::address::{self, Of, TYPING};
use crate::online::OnlineSettings;
use crate::pause::{PadInput, Press};
use crate::quest_list::BestRanks;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Modes,
    Battle,
    Offline,
    Teams,
    Online,
    Direct,
    Quests,
    QuestsOffline,
    ParallelQuests,
}

/// What a row does when it is confirmed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Open(Page),
    Training,
    /// With this many fighters on each side.
    Battle(usize),
    /// By the name of its files.
    Quest(&'static str),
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

const MODES: [Line; 6] = [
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
        "Quests",
        "Take on the missions of the Time Patrol.",
        Action::Open(Page::Quests),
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

const ONLINE: [Line; 2] = [
    line(
        "Quick Match",
        "Choose a character and a stage, then fight whoever else is looking for a match.",
        Action::QuickMatch,
    ),
    line(
        "Direct Connection",
        "Choose a character and a stage, then fight a player whose IP address you know.",
        Action::Open(Page::Direct),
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

const QUESTS: [Line; 1] = [line(
    "Offline",
    "Play quests on your own.",
    Action::Open(Page::QuestsOffline),
)];

const QUESTS_OFFLINE: [Line; 1] = [line(
    "Parallel Quests",
    "Battles that never took place in the original history.",
    Action::Open(Page::ParallelQuests),
)];

const PARALLEL_QUESTS: [Line; 2] = [
    line(
        "PQ3. World Tournament Tag Team",
        "Defeat Yamcha, Tien and Krillin at the World Martial Arts Tournament.",
        Action::Quest("TMQ_0101"),
    ),
    line(
        "PQ184. The Invincible Duo",
        "Defeat one pair of powerful fighters after another.",
        Action::Quest("TMQ_4502"),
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
            Self::Quests => &QUESTS,
            Self::QuestsOffline => &QUESTS_OFFLINE,
            Self::ParallelQuests => &PARALLEL_QUESTS,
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
            Self::Quests => "Quests",
            Self::QuestsOffline => "Offline",
            Self::ParallelQuests => "Parallel Quests",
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
    /// The same, for the quest with this name.
    Quest(&'static str),
    /// On to the character select, and then to the player at that address.
    Online(OnlineSettings),
    /// The same, and then the search for an opponent.
    QuickMatch,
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
    /// What there is to say about each of [`PARALLEL_QUESTS`]. Empty without
    /// the files.
    quests: Arc<Vec<QuestCard>>,
    /// The best rank in each.
    ranks: Vec<Option<usize>>,
    /// The page of the window beside them.
    quest_page: usize,
    /// 0 or 1.
    player: usize,
    address: String,
    is_typing: bool,
    /// The arrow beside a value that was pushed last.
    pushed: Option<Pushed>,
    /// Why it can't connect, until the next press.
    problem: Option<&'static str>,
    /// What the last presses sound like.
    sounds: Vec<MenuSound>,
}

impl ModeMenu {
    pub fn new(quests: Vec<QuestCard>) -> Self {
        Self {
            page: Page::Modes,
            selected: 0,
            before: Vec::new(),
            teams: vec![2, 2],
            ranks: vec![None; quests.len()],
            quests: Arc::new(quests),
            quest_page: 0,
            player: 0,
            address: String::new(),
            is_typing: false,
            pushed: None,
            problem: None,
            sounds: Vec::new(),
        }
    }

    pub fn set_ranks(&mut self, ranks: &BestRanks) {
        let ranks = self.quests.iter().map(|quest| ranks.get(&quest.name));
        self.ranks = ranks.collect();
    }

    /// Whether the game's list of quests is open.
    fn has_quest_list(&self) -> bool {
        self.page == Page::ParallelQuests && self.quests.len() == PARALLEL_QUESTS.len()
    }

    fn quest_page(&self) -> QuestPage {
        QuestPage {
            cards: self.quests.clone(),
            ranks: self.ranks.clone(),
            selected: self.selected,
            page: self.quest_page,
            pushed: self.pushed,
        }
    }

    /// The sounds since the last call.
    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        std::mem::take(&mut self.sounds)
    }

    /// Whether keys write an address.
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

    fn value(&self, action: Action) -> Value {
        match action {
            Action::Player => Value::Choice(["1", "2"][self.player].into()),
            Action::TeamCount => Value::Choice(self.teams.len().to_string().into()),
            Action::TeamSize(team) => Value::Choice(self.teams[team].to_string().into()),
            Action::Address if self.is_typing => Value::Text(format!("{}_", self.address)),
            Action::Address if self.address.is_empty() => Value::Text("This Computer".to_owned()),
            Action::Address => Value::Text(self.address.clone()),
            _ => Value::None,
        }
    }

    /// Jerry chose them.
    fn emblem(&self) -> Emblem {
        match (self.page, self.line().action) {
            _ if self.has_quest_list() => Emblem::SpacePod,
            (Page::Modes, Action::Training) => Emblem::MeditatingFighter,
            (Page::Modes, Action::Create) => Emblem::KanjiMartial,
            (Page::Modes, Action::Options) => Emblem::VoteBox,
            (Page::Modes, Action::CloseGame) => Emblem::TeleportArrow,
            (Page::Modes, Action::Open(Page::Quests))
            | (Page::Quests | Page::QuestsOffline | Page::ParallelQuests, _) => Emblem::Scroll,
            // Battle, and the pages behind it.
            _ => Emblem::Versus,
        }
    }

    fn options(&self) -> Options {
        let has_quests = self.has_quest_list();
        let row = |line: &Line| Row {
            label: line.label.to_owned(),
            skill: None,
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
                _ if has_quests => Kind::Quests,
                // The names of quests need the longer rows.
                Page::Direct | Page::ParallelQuests => Kind::Values,
                Page::Teams => Kind::Teams,
                _ => Kind::Pages,
            },
            title: Some(if has_quests { QUEST_TITLE } else { MODE_SELECT }),
            emblem: Some(self.emblem()),
            subtitle: match has_quests {
                // As in the game.
                true => "Parallel Quest".into(),
                false => self.page.name().into(),
            },
            tab: None,
            rows: match has_quests {
                true => Vec::new(),
                false => self.lines().map(row).collect(),
            },
            selected: self.selected,
            first: 0,
            description: match has_quests {
                true => "".into(),
                false => description.into(),
            },
            hints,
            pushed: self.pushed,
            dialog: None,
            chart: None,
            palette: None,
            search: None,
            demonstration: None,
            teams: (self.page == Page::Teams).then(|| self.teams.clone()),
            quests: has_quests.then(|| self.quest_page()),
        }
    }

    /// What to draw.
    pub fn view(&self) -> MenuPage {
        MenuPage::Options(Box::new(self.options()))
    }

    /// A key went down, or `repeat`s because it is held. `text` is what it
    /// types.
    pub fn press_key(&mut self, code: KeyCode, repeat: bool, text: Option<&str>) -> Option<Choice> {
        let press = match self.is_typing {
            true => address::press_key(&mut self.address, Of::Player, code, repeat, text),
            false => Press::of_key(code, repeat),
        };
        self.press(press?)
    }

    pub fn press_pad(&mut self, input: PadInput) -> Option<Choice> {
        input.presses().find_map(|press| self.press(press))
    }

    pub fn press(&mut self, press: Press) -> Option<Choice> {
        self.problem = None;
        if self.is_typing {
            if address::press(&mut self.address, press) {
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
            Action::Quest(_) if self.has_quest_list() => {
                let page = self.quest_page as i32 + by;
                self.quest_page = page.rem_euclid(PAGES as i32) as usize;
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
            Action::Player | Action::TeamCount | Action::TeamSize(_) => {
                self.change(1);
                return None;
            }
            Action::Address => {
                self.is_typing = true;
                None
            }
            Action::Connect => Some(Choice::Online(self.connect()?)),
            Action::QuickMatch => Some(Choice::QuickMatch),
            Action::Training => Some(Choice::Training),
            Action::Battle(size) => Some(Choice::Battle(vec![size; 2])),
            Action::TeamBattle => Some(Choice::Battle(self.teams.clone())),
            Action::Quest(name) => Some(Choice::Quest(name)),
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
        let mut menu = ModeMenu::new(Vec::new());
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
        let mut menu = ModeMenu::new(Vec::new());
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
        let mut menu = ModeMenu::new(Vec::new());
        let mut emblems = Vec::new();
        for _ in 0..MODES.len() {
            emblems.push(menu.options().emblem);
            tap(&mut menu, KeyCode::ArrowDown);
        }
        let wanted = [
            Emblem::MeditatingFighter,
            Emblem::Versus,
            Emblem::Scroll,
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
        let mut menu = ModeMenu::new(Vec::new());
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
        let mut menu = ModeMenu::new(Vec::new());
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
    fn the_list_of_quests_has_two_pages() {
        let card = |line: &Line| QuestCard {
            name: match line.action {
                Action::Quest(name) => name.to_owned(),
                _ => panic!("{} is no quest", line.label),
            },
            ..Default::default()
        };
        let mut menu = ModeMenu::new(PARALLEL_QUESTS.iter().map(card).collect());
        for (page, selected) in [
            (Page::Modes, 2),
            (Page::Quests, 0),
            (Page::QuestsOffline, 0),
        ] {
            assert_eq!(menu.page, page);
            assert!(menu.options().quests.is_none());
            menu.selected = selected;
            tap(&mut menu, KeyCode::Enter);
        }
        let shown = |menu: &ModeMenu| menu.options().quests.expect("the list");
        assert_eq!((shown(&menu).selected, shown(&menu).page), (0, 0));
        menu.take_sounds();
        for page in [1, 0] {
            tap(&mut menu, KeyCode::KeyD);
            assert_eq!(shown(&menu).page, page);
        }
        tap(&mut menu, KeyCode::KeyA);
        assert_eq!(menu.take_sounds(), [MenuSound::Move; 3]);
        // The page stays with another quest.
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!((shown(&menu).selected, shown(&menu).page), (1, 1));
        let quest = Some(Choice::Quest("TMQ_4502"));
        assert_eq!(tap(&mut menu, KeyCode::Enter), quest);

        // The mouse turns pages too.
        let arrow = [961.0, 107.0];
        menu.click_at(MouseButton::Left, arrow, SIZE, None);
        assert_eq!((shown(&menu).selected, shown(&menu).page), (1, 0));
        let place = menu.options().cursor_place(SIZE);
        assert_eq!(menu.click_at(MouseButton::Left, place, SIZE, None), quest);
    }

    #[test]
    fn the_quests_are_those_with_cards() {
        let names = PARALLEL_QUESTS.iter().map(|line| line.action);
        let wanted = crate::quest_list::QUESTS.map(|(_, name)| Action::Quest(name));
        assert!(names.eq(wanted));
    }

    #[test]
    fn a_parallel_quest_is_behind_three_pages() {
        let mut menu = ModeMenu::new(Vec::new());
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::KeyS);
        for page in [Page::Quests, Page::QuestsOffline, Page::ParallelQuests] {
            assert_eq!(tap(&mut menu, KeyCode::Enter), None);
            assert_eq!(
                (menu.page, menu.options().emblem),
                (page, Some(Emblem::Scroll))
            );
        }
        let quest = Some(Choice::Quest("TMQ_0101"));
        assert_eq!(tap(&mut menu, KeyCode::Enter), quest);
        for page in [Page::QuestsOffline, Page::Quests, Page::Modes] {
            tap(&mut menu, KeyCode::Escape);
            assert_eq!(menu.page, page);
        }
    }

    #[test]
    fn a_quick_match_can_be_chosen() {
        let mut menu = direct();
        tap(&mut menu, KeyCode::Escape);
        tap(&mut menu, KeyCode::KeyW);
        assert_eq!(tap(&mut menu, KeyCode::Enter), Some(Choice::QuickMatch));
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
        let mut menu = ModeMenu::new(Vec::new());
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
        for text in [TYPING, BAD_ADDRESS, PORT_TAKEN] {
            assert!(text.len() <= 100, "{text}");
        }
    }
}

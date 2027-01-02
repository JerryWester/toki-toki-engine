//! The mode select, which comes before the character select. It uses the panels
//! of the options and lies over the loading screen.
//!
//! The game has no such menu: there, one walks to a counter in the lobby. Only
//! modes that work are in it (`docs/PLANNING.md`, 3G).

use std::sync::Arc;

use toki_audio::battle::MenuSound;
use toki_net::{Leavers, RoomSettings, Sought, StageSelection};
use toki_render::menu::{Hint, Page as MenuPage};
use toki_render::options::{Emblem, Kind, Options, Pushed, Row, Target, Value};
use toki_render::quest_menu::{PAGES, QuestCard, QuestPage};
use toki_render::team_panel::{Member, PLACES};
use toki_render::title::{MODE_SELECT, PARALLEL_QUESTS as QUEST_TITLE};
use toki_sim::fighter::Team;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::address::{self, Of};
use crate::online::OnlineSettings;
use crate::pause::{PadInput, Press};
use crate::quest::{ChosenQuest, QuestOptions};
use crate::quest_list::{self, BestRanks, MOST_PLAYERS, SEATS};
use crate::rooms::{self, Conditions, POLICIES, Plan, RULES, UNINTERRUPTED, read_code, teams_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Modes,
    Battle,
    Offline,
    Teams,
    Online,
    Direct,
    CreateRoom,
    /// The teams of a room.
    RoomTeams,
    SearchRooms,
    Quests,
    QuestsOffline,
    ParallelQuests,
    /// How the chosen one is played.
    QuestSettings,
    QuestsOnline,
    /// The same list, for a room.
    RoomQuest,
    CreateQuestRoom,
    SearchQuestRooms,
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
    /// The one that [`Page::QuestSettings`] is about.
    StartQuest,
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
    /// Sets all teams to those of [`PRESETS`] that it shows.
    Preset,
    /// Back from [`Page::RoomTeams`].
    TeamsDone,
    Stage,
    Policy,
    Unrestricted,
    Leavers,
    QuestScenes,
    LevelSync,
    Reserved,
    Password,
    /// The quest of a room, and how many can take it on.
    RoomQuest,
    Players,
    CreateRoom,
    /// What rooms are searched for.
    WantedQuest,
    WantedRules,
    WantedPolicy,
    WantedUnrestricted,
    WantedPassword,
    Code,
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

/// What the modes are called, with those of a battle and of one offline.
#[cfg(test)]
pub fn names() -> [Vec<&'static str>; 3] {
    [&MODES[..], &BATTLE, &OFFLINE].map(|lines| lines.iter().map(|line| line.label).collect())
}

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
        "Create a room for up to six players, with teams and settings of your choice.",
        Action::Open(Page::CreateRoom),
    ),
    line(
        "Search Rooms",
        "Specify conditions and find a room, or enter the one that you have an invite code for.",
        Action::Open(Page::SearchRooms),
    ),
    line(
        "Direct Connection",
        "Choose a character and a stage, then fight a player whose IP address you know.",
        Action::Open(Page::Direct),
    ),
];

const CREATE_ROOM: [Line; 8] = [
    line(
        "Team Setup",
        "Set how many teams there are and how large they are. Players choose their own in the room.",
        Action::Open(Page::RoomTeams),
    ),
    line(
        "Stage Selection",
        "Host Pick: you choose the stage. Random: everybody does, and a lot decides whose it is.",
        Action::Stage,
    ),
    line(
        "Gameplay Policy",
        "Tells others what kind of opponent you would like to meet.",
        Action::Policy,
    ),
    line(
        "Created Characters",
        "Unrestricted ones keep skills and Super Souls that the game gives only to the cast.",
        Action::Unrestricted,
    ),
    line(
        "Disconnected Fighters",
        "If a player leaves during a battle, the fighter goes too, or a CPU takes over.",
        Action::Leavers,
    ),
    line(
        "Invite-Only Places",
        "Kept for players with your invite code. The room shows it once it is open.",
        Action::Reserved,
    ),
    line(
        "Password",
        "Only who has it, or your invite code, finds the room. Leave it empty for everybody.",
        Action::Password,
    ),
    line(
        "Create Room",
        "Open the room. Your name in it is under Online Settings, in the options.",
        Action::CreateRoom,
    ),
];

/// Those of teams that are not there are left out.
const ROOM_TEAMS: [Line; 9] = [
    line(
        "Preset",
        "The room has these teams now. Press left or right to see other presets.",
        Action::Preset,
    ),
    line(
        "Number of Teams",
        "Every team fights all others. A room has places for up to six players.",
        Action::TeamCount,
    ),
    line("Team 1", ROOM_TEAM_SIZE, Action::TeamSize(0)),
    line("Team 2", ROOM_TEAM_SIZE, Action::TeamSize(1)),
    line("Team 3", ROOM_TEAM_SIZE, Action::TeamSize(2)),
    line("Team 4", ROOM_TEAM_SIZE, Action::TeamSize(3)),
    line("Team 5", ROOM_TEAM_SIZE, Action::TeamSize(4)),
    line("Team 6", ROOM_TEAM_SIZE, Action::TeamSize(5)),
    line(
        "Use These Teams",
        "Go back to the other settings of the room.",
        Action::TeamsDone,
    ),
];
/// How many each of the two teams of a preset has.
const PRESETS: [usize; 3] = [1, 2, 3];
const ROOM_TEAM_SIZE: &str =
    "Places in this team. Players choose their team in the room. All teams have six together.";

const SEARCH_ROOMS: [Line; 6] = [
    line(
        "Match Rules",
        "Only list rooms with these teams.",
        Action::WantedRules,
    ),
    line(
        "Gameplay Policy",
        "Only list rooms with this policy.",
        Action::WantedPolicy,
    ),
    line(
        "Created Characters",
        "Only list rooms where they can have everything, or only those where they can't.",
        Action::WantedUnrestricted,
    ),
    line(
        "Password",
        "Finds rooms with this password. Leave it empty for rooms that are open to everybody.",
        Action::WantedPassword,
    ),
    line(
        "Invite Code",
        "Finds the room of whoever gave you this code, and no other one.",
        Action::Code,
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

const QUESTS: [Line; 2] = [
    line(
        "Offline",
        "Play quests on your own.",
        Action::Open(Page::QuestsOffline),
    ),
    line(
        "Online",
        "Play quests together with others, over the internet or the local network.",
        Action::Open(Page::QuestsOnline),
    ),
];

const QUESTS_ONLINE: [Line; 2] = [
    line(
        "Create Room",
        "Choose a parallel quest, and create a room for up to six players.",
        Action::Open(Page::RoomQuest),
    ),
    line(
        "Search Rooms",
        "Find a room for a quest, or enter the one that you have an invite code for.",
        Action::Open(Page::SearchQuestRooms),
    ),
];

const QUEST_SCENES: Line = line(
    "Quest Scenes",
    "Uninterrupted leaves out cutscenes, and nothing waits for the end of a dialogue.",
    Action::QuestScenes,
);
const LEVEL_SYNC: Line = line(
    "Enemy Level Sync",
    "On raises all enemies to the players' level. Off keeps the levels of the quest.",
    Action::LevelSync,
);

/// The last one is selected at first, so that two presses start a quest.
const QUEST_SETTINGS: [Line; 3] = [
    QUEST_SCENES,
    LEVEL_SYNC,
    line(
        "Start Quest",
        "Choose your character, and take on the quest with these settings.",
        Action::StartQuest,
    ),
];

const CREATE_QUEST_ROOM: [Line; 10] = [
    line("Quest", "What you take on together.", Action::RoomQuest),
    line(
        "Players",
        "How many can take part, with you. The quests are made for three. Empty places stay empty.",
        Action::Players,
    ),
    QUEST_SCENES,
    LEVEL_SYNC,
    line(
        "Gameplay Policy",
        "Tells others what kind of players you would like to meet.",
        Action::Policy,
    ),
    line(
        "Created Characters",
        "Unrestricted ones keep skills and Super Souls that the game gives only to the cast.",
        Action::Unrestricted,
    ),
    line(
        "Disconnected Fighters",
        "If a player leaves during the quest, the fighter goes too, or a CPU takes over.",
        Action::Leavers,
    ),
    line(
        "Invite-Only Places",
        "Kept for players with your invite code. The room shows it once it is open.",
        Action::Reserved,
    ),
    line(
        "Password",
        "Only who has it, or your invite code, finds the room. Leave it empty for everybody.",
        Action::Password,
    ),
    line(
        "Create Room",
        "Open the room. Your name in it is under Online Settings, in the options.",
        Action::CreateRoom,
    ),
];

const SEARCH_QUEST_ROOMS: [Line; 6] = [
    line(
        "Quest",
        "Only list rooms for one quest, or for all of them.",
        Action::WantedQuest,
    ),
    line(
        "Gameplay Policy",
        "Only list rooms with this policy.",
        Action::WantedPolicy,
    ),
    line(
        "Created Characters",
        "Only list rooms where they can have everything, or only those where they can't.",
        Action::WantedUnrestricted,
    ),
    line(
        "Password",
        "Finds rooms with this password. Leave it empty for rooms that are open to everybody.",
        Action::WantedPassword,
    ),
    line(
        "Invite Code",
        "Finds the room of whoever gave you this code, and no other one.",
        Action::Code,
    ),
    line(
        "Search",
        "Show the rooms that match your conditions.",
        Action::SearchRooms,
    ),
];

const QUESTS_OFFLINE: [Line; 1] = [line(
    "Parallel Quests",
    "Battles that never took place in the original history.",
    Action::Open(Page::ParallelQuests),
)];

const PARALLEL_QUESTS: [Line; 10] = [
    line(
        "PQ2. A Deal?! The Saiyan Brothers",
        "Defeat Goku and Piccolo, and then Raditz.",
        Action::Quest("TMQ_1401"),
    ),
    line(
        "PQ3. World Tournament Tag Team",
        "Defeat Yamcha, Tien and Krillin at the World Martial Arts Tournament.",
        Action::Quest("TMQ_0101"),
    ),
    line(
        "PQ26. Clash of Kin!",
        "Defeat Frieza and Cooler, and then Goku.",
        Action::Quest("TMQ_1800"),
    ),
    line(
        "PQ43. Change the Future",
        "Defeat the androids. Future Gohan has to survive.",
        Action::Quest("TMQ_2000"),
    ),
    line(
        "PQ48. 2nd World Tournament Tag Team",
        "Defeat Goten, Trunks and Android 18 at the World Martial Arts Tournament.",
        Action::Quest("TMQ_0101_Z"),
    ),
    line(
        "PQ82. Ultimate Brotherly Battle",
        "Defeat one pair of siblings after another.",
        Action::Quest("TMQ_2401"),
    ),
    line(
        "PQ100. The Ultimate Rivalry",
        "Fight Goku and Vegeta in all their forms and fusions.",
        Action::Quest("TMQ_2502"),
    ),
    line(
        "PQ166. Escape from West City",
        "Defeat the androids of the future.",
        Action::Quest("TMQ_4203"),
    ),
    line(
        "PQ181. The Greatest Training Ever",
        "Defeat one group of powerful fighters after another.",
        Action::Quest("TMQ_4402"),
    ),
    line(
        "PQ184. The Invincible Duo",
        "Defeat one pair of powerful fighters after another.",
        Action::Quest("TMQ_4502"),
    ),
];

const BAD_ADDRESS: &str = "That is not an IP address. One looks like 192.168.1.5.";
const BAD_CODE: &str = "An invite code has 6 letters and digits. Leave it empty to see all rooms.";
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
            Self::RoomTeams => &ROOM_TEAMS,
            Self::SearchRooms => &SEARCH_ROOMS,
            Self::Quests => &QUESTS,
            Self::QuestsOffline => &QUESTS_OFFLINE,
            Self::ParallelQuests | Self::RoomQuest => &PARALLEL_QUESTS,
            Self::QuestSettings => &QUEST_SETTINGS,
            Self::QuestsOnline => &QUESTS_ONLINE,
            Self::CreateQuestRoom => &CREATE_QUEST_ROOM,
            Self::SearchQuestRooms => &SEARCH_QUEST_ROOMS,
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
            Self::RoomTeams => "Team Setup",
            Self::SearchRooms => "Search Conditions",
            Self::Quests => "Quests",
            Self::QuestsOffline => "Offline",
            Self::ParallelQuests | Self::RoomQuest => "Parallel Quests",
            Self::QuestSettings => "Quest Settings",
            Self::QuestsOnline => "Online",
            Self::CreateQuestRoom => "Create Quest Room",
            Self::SearchQuestRooms => "Search Quest Rooms",
        }
    }

    fn is_of_quests(self) -> bool {
        matches!(
            self,
            Self::Quests
                | Self::QuestsOffline
                | Self::ParallelQuests
                | Self::QuestSettings
                | Self::QuestsOnline
                | Self::RoomQuest
                | Self::CreateQuestRoom
                | Self::SearchQuestRooms
        )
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
    /// The same, for a quest.
    Quest(ChosenQuest),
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

/// How many can come into a room like this.
fn guests(settings: &RoomSettings) -> u8 {
    settings.places() as u8 - 1
}

/// The value so many places after this one, around the ends.
fn next_of<T: Copy + PartialEq>(all: &[T], now: T, by: i32) -> T {
    let at = all.iter().position(|value| *value == now).unwrap_or(0);
    all[(at as i32 + by).rem_euclid(all.len() as i32) as usize]
}

/// A room for a quest, with as many places as in the game.
fn quest_plan() -> Plan {
    Plan {
        settings: RoomSettings {
            quest: Some(quest_list::QUESTS[0].0),
            teams: [SEATS as u8, 0, 0, 0, 0, 0],
            ..RoomSettings::default()
        },
        ..Plan::default()
    }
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
    /// The player's own room for battles and for quests. The third one is no
    /// room, but holds the settings of a quest offline.
    plans: [Plan; 3],
    /// The teams of the room for battles.
    room_teams: Vec<usize>,
    /// The place in [`PRESETS`] of the one on show, which is not always in use.
    preset: usize,
    /// What other rooms are searched for, for battles and for quests.
    conditions: [Conditions; 2],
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
            plans: [Plan::default(), quest_plan(), quest_plan()],
            room_teams: vec![PRESETS[0]; 2],
            preset: 0,
            conditions: [Sought::Battles, Sought::AnyQuest].map(|sought| Conditions {
                sought,
                ..Conditions::default()
            }),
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
        matches!(self.page, Page::ParallelQuests | Page::RoomQuest)
            && self.quests.len() == PARALLEL_QUESTS.len()
    }

    /// The place in [`Self::plans`] of what the page is about.
    fn plan_index(&self) -> usize {
        match self.page {
            Page::QuestSettings => 2,
            page => usize::from(page.is_of_quests()),
        }
    }

    fn plan(&self) -> &Plan {
        &self.plans[self.plan_index()]
    }

    fn plan_mut(&mut self) -> &mut Plan {
        &mut self.plans[self.plan_index()]
    }

    fn conditions(&self) -> &Conditions {
        &self.conditions[usize::from(self.page.is_of_quests())]
    }

    fn conditions_mut(&mut self) -> &mut Conditions {
        &mut self.conditions[usize::from(self.page.is_of_quests())]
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

    /// Whether the page is one of those for playing online.
    pub fn is_online(&self) -> bool {
        let is_online = |page| matches!(page, Page::Online | Page::QuestsOnline);
        is_online(self.page) || self.before.iter().any(|(page, _)| is_online(*page))
    }

    /// Whether keys write an address or a password.
    pub fn is_typing(&self) -> bool {
        self.is_typing
    }

    /// The rows of the page.
    fn lines(&self) -> impl Iterator<Item = &'static Line> {
        let teams = self.sizes().len();
        let lines = self.page.lines().iter();
        lines.filter(move |line| !matches!(line.action, Action::TeamSize(team) if team >= teams))
    }

    /// The teams that the page is about.
    fn sizes(&self) -> &Vec<usize> {
        match self.page {
            Page::RoomTeams => &self.room_teams,
            _ => &self.teams,
        }
    }

    fn sizes_mut(&mut self) -> &mut Vec<usize> {
        match self.page {
            Page::RoomTeams => &mut self.room_teams,
            _ => &mut self.teams,
        }
    }

    /// Gives the room the teams that were set for it, and no more places for invited
    /// players than there are for guests.
    fn note_room_teams(&mut self) {
        let settings = &mut self.plans[0].settings;
        settings.teams = Default::default();
        for (team, &size) in settings.teams.iter_mut().zip(&self.room_teams) {
            *team = size as u8;
        }
        for plan in &mut self.plans {
            let settings = &mut plan.settings;
            settings.reserved = settings.reserved.min(guests(settings));
        }
    }

    /// Whether the selected row shows a preset that the teams don't follow.
    fn has_new_preset(&self) -> bool {
        self.line().action == Action::Preset && self.room_teams != [PRESETS[self.preset]; 2]
    }

    fn line(&self) -> &'static Line {
        let mut lines = self.lines();
        lines.nth(self.selected).expect("a selected row")
    }

    /// What the selected row takes, if it is typed.
    fn typed(&mut self) -> Option<(&mut String, Of)> {
        match self.line().action {
            Action::Address => Some((&mut self.address, Of::Player)),
            Action::Password => Some((&mut self.plan_mut().password, Of::Name)),
            Action::WantedPassword => Some((&mut self.conditions_mut().password, Of::Name)),
            Action::Code => Some((&mut self.conditions_mut().code, Of::Code)),
            _ => None,
        }
    }

    fn value(&self, action: Action) -> Value {
        let settings = &self.plan().settings;
        let unrestricted = |is_on: bool| match is_on {
            true => "Unrestricted",
            false => "Restricted",
        };
        let typed = |text: &str| match text {
            _ if self.is_typing && self.line().action == action => format!("{text}_"),
            "" => "None".to_owned(),
            text => text.to_owned(),
        };
        match action {
            Action::Open(Page::RoomTeams) => {
                Value::Text(teams_text(self.room_teams.iter().copied()))
            }
            Action::Preset => Value::Choice(teams_text([PRESETS[self.preset]; 2]).into()),
            Action::Stage => Value::Choice(match settings.stage {
                StageSelection::HostPick => "Host Pick".into(),
                StageSelection::Random => "Random".into(),
            }),
            Action::Policy => Value::Choice(POLICIES[usize::from(settings.policy)].into()),
            Action::Unrestricted => Value::Choice(unrestricted(settings.is_unrestricted).into()),
            Action::Leavers => Value::Choice(match settings.leavers {
                Leavers::Remove => "Removed".into(),
                Leavers::Cpu => "CPU".into(),
            }),
            Action::QuestScenes => Value::Choice(match settings.is_uninterrupted {
                true => UNINTERRUPTED.into(),
                false => "Original".into(),
            }),
            Action::LevelSync => Value::Choice(match settings.is_level_synced {
                true => "On".into(),
                false => "Off".into(),
            }),
            Action::Reserved => Value::Choice(settings.reserved.to_string().into()),
            Action::Password => Value::Text(typed(&self.plan().password)),
            // The titles are too long for the row, so the description has them.
            Action::RoomQuest => Value::Choice(match settings.quest {
                Some(number) => format!("PQ{number}").into(),
                None => "".into(),
            }),
            Action::Players => Value::Choice(settings.places().to_string().into()),
            Action::WantedQuest => Value::Choice(match self.conditions().sought {
                Sought::Quest(number) => format!("PQ{number}").into(),
                _ => "All".into(),
            }),
            Action::WantedRules => {
                let name = |rules| RULES.iter().find(|(r, _)| *r == rules).map(|r| r.1);
                Value::Choice(
                    self.conditions()
                        .rules
                        .and_then(name)
                        .unwrap_or("All")
                        .into(),
                )
            }
            Action::WantedPolicy => {
                let wanted = self.conditions().policy;
                Value::Choice(wanted.map_or("All", |i| POLICIES[usize::from(i)]).into())
            }
            Action::WantedUnrestricted => {
                let wanted = self.conditions().is_unrestricted;
                Value::Choice(wanted.map_or("All", unrestricted).into())
            }
            Action::Code => Value::Text(typed(&self.conditions().code)),
            Action::WantedPassword => Value::Text(typed(&self.conditions().password)),
            Action::Player => Value::Choice(["1", "2"][self.player].into()),
            Action::TeamCount => Value::Choice(self.sizes().len().to_string().into()),
            Action::TeamSize(team) => Value::Choice(self.sizes()[team].to_string().into()),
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
            (Page::Modes, Action::Open(Page::Quests)) => Emblem::Scroll,
            (page, _) if page.is_of_quests() => Emblem::Scroll,
            // Battle, and the pages behind it.
            _ => Emblem::Versus,
        }
    }

    fn options(&self) -> Options {
        let has_quests = self.has_quest_list();
        let row = |line: &Line| Row {
            label: line.label.to_owned(),
            icon: None,
            value: self.value(line.action),
            is_on: true,
        };
        let quest = match self.line().action {
            Action::RoomQuest => self.plan().settings.quest,
            Action::WantedQuest => match self.conditions().sought {
                Sought::Quest(number) => Some(number),
                _ => None,
            },
            _ => None,
        };
        let description = match self.is_typing {
            true => match self.line().action {
                Action::Address => Of::Player.hint(),
                Action::Code => Of::Code.hint(),
                _ => Of::Name.hint(),
            }
            .into(),
            false => match (self.problem, quest) {
                (None, Some(number)) => format!("{}.", quest_list::full_title(number)).into(),
                (None, None) if self.has_new_preset() => {
                    let preset = teams_text([PRESETS[self.preset]; 2]);
                    format!("Confirm to set the teams to {preset}.").into()
                }
                (problem, _) => problem.unwrap_or(self.line().description).into(),
            },
        };
        let mut hints = vec![Hint::Confirm];
        if self.page != Page::Modes && !self.is_typing {
            hints.push(Hint::Return);
        }
        Options {
            kind: match self.page {
                _ if has_quests => Kind::Quests,
                // The names of quests need the longer rows.
                Page::Direct
                | Page::CreateRoom
                | Page::SearchRooms
                | Page::ParallelQuests
                | Page::QuestSettings
                | Page::RoomQuest
                | Page::CreateQuestRoom
                | Page::SearchQuestRooms => Kind::Values,
                Page::Teams | Page::RoomTeams => Kind::Teams,
                _ => Kind::Pages,
            },
            title: Some(if has_quests { QUEST_TITLE } else { MODE_SELECT }),
            emblem: Some(self.emblem()),
            subtitle: match has_quests {
                // As in the game.
                true => "Parallel Quest".into(),
                false => match (self.page, self.plan().settings.quest) {
                    (Page::QuestSettings, Some(number)) => quest_list::full_title(number).into(),
                    _ => self.page.name().into(),
                },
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
                false => description,
            },
            hints,
            pushed: self.pushed,
            dialog: None,
            chart: None,
            palette: None,
            search: None,
            demonstration: None,
            soul: None,
            teams: (self.page == Page::Teams).then(|| self.teams.clone()),
            quests: has_quests.then(|| self.quest_page()),
            online: (self.page == Page::RoomTeams).then(|| {
                let you = Member {
                    name: "Player 1".to_owned(),
                    is_host: true,
                    is_ready: false,
                    is_you: true,
                };
                rooms::members(self.plan().settings, vec![Some(you)])
            }),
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
            Action::Quest(_) if self.has_quest_list() => {
                let page = self.quest_page as i32 + by;
                self.quest_page = page.rem_euclid(PAGES as i32) as usize;
                true
            }
            Action::Policy => {
                let settings = &mut self.plan_mut().settings;
                let policy = i32::from(settings.policy) + by;
                settings.policy = policy.rem_euclid(POLICIES.len() as i32) as u8;
                true
            }
            // Only confirming it changes the teams.
            Action::Preset => {
                let next = self.preset as i32 + by;
                self.preset = next.rem_euclid(PRESETS.len() as i32) as usize;
                true
            }
            Action::Stage => {
                let stage = &mut self.plan_mut().settings.stage;
                *stage = match stage {
                    StageSelection::HostPick => StageSelection::Random,
                    StageSelection::Random => StageSelection::HostPick,
                };
                true
            }
            Action::Unrestricted => {
                self.plan_mut().settings.is_unrestricted ^= true;
                true
            }
            Action::QuestScenes => {
                self.plan_mut().settings.is_uninterrupted ^= true;
                true
            }
            Action::LevelSync => {
                self.plan_mut().settings.is_level_synced ^= true;
                true
            }
            Action::Leavers => {
                let leavers = &mut self.plan_mut().settings.leavers;
                *leavers = match leavers {
                    Leavers::Remove => Leavers::Cpu,
                    Leavers::Cpu => Leavers::Remove,
                };
                true
            }
            Action::Reserved => {
                let settings = &mut self.plan_mut().settings;
                let next = i32::from(settings.reserved) + by;
                settings.reserved = next.rem_euclid(i32::from(guests(settings)) + 1) as u8;
                true
            }
            Action::RoomQuest => {
                let all = quest_list::QUESTS.map(|quest| Some(quest.0));
                let settings = &mut self.plan_mut().settings;
                settings.quest = next_of(&all, settings.quest, by);
                true
            }
            Action::Players => {
                // Nobody opens a room to stay alone.
                let all: Vec<_> = (2..=MOST_PLAYERS as u8).collect();
                let settings = &mut self.plan_mut().settings;
                settings.teams[0] = next_of(&all, settings.teams[0], by);
                true
            }
            Action::WantedQuest => {
                let all = quest_list::QUESTS.map(|quest| Sought::Quest(quest.0));
                let all = [&[Sought::AnyQuest][..], &all].concat();
                let conditions = self.conditions_mut();
                conditions.sought = next_of(&all, conditions.sought, by);
                true
            }
            Action::WantedRules => {
                let all = RULES.map(|(rules, _)| Some(rules));
                let all = [&[None][..], &all].concat();
                let conditions = self.conditions_mut();
                conditions.rules = next_of(&all, conditions.rules, by);
                true
            }
            Action::WantedPolicy => {
                // The first one is for all.
                let count = POLICIES.len() as i32 + 1;
                let conditions = self.conditions_mut();
                let policy = conditions.policy.map_or(0, |i| i32::from(i) + 1) + by;
                conditions.policy = match policy.rem_euclid(count) {
                    0 => None,
                    i => Some(i as u8 - 1),
                };
                true
            }
            Action::WantedUnrestricted => {
                let all = [None, Some(false), Some(true)];
                let conditions = self.conditions_mut();
                conditions.is_unrestricted = next_of(&all, conditions.is_unrestricted, by);
                true
            }
            _ => false,
        };
        if !is_changed {
            return;
        }
        self.note_room_teams();
        self.pushed = Some(Pushed {
            row: self.selected,
            is_after: by > 0,
            count: self.pushed.map_or(0, |last| last.count.wrapping_add(1)),
        });
        self.sounds.push(MenuSound::Move);
    }

    /// Adds a team with one fighter or takes the last one away, if it can.
    fn change_count(&mut self, by: i32) -> bool {
        let teams = self.sizes_mut();
        let count = teams.len();
        if by > 0 && count < MOST_TEAMS {
            if teams.iter().sum::<usize>() == PLACES {
                // Its fighter comes from the largest team.
                let largest = (0..count).max_by_key(|&team| teams[team]);
                teams[largest.unwrap_or(0)] -= 1;
            }
            teams.push(1);
        } else if by < 0 && count > 2 {
            teams.pop();
        }
        teams.len() != count
    }

    fn change_size(&mut self, team: usize, by: i32) -> bool {
        let teams = self.sizes_mut();
        let count: usize = teams.iter().sum();
        let size = &mut teams[team];
        match by > 0 {
            true if count < PLACES => *size += 1,
            false if *size > 1 => *size -= 1,
            _ => return false,
        }
        true
    }

    fn confirm(&mut self) -> Option<Choice> {
        let choice = match self.line().action {
            Action::Preset => {
                self.room_teams = vec![PRESETS[self.preset]; 2];
                self.note_room_teams();
                None
            }
            Action::TeamsDone => {
                (self.page, self.selected) = self.before.pop()?;
                self.pushed = None;
                None
            }
            Action::Open(page) => {
                self.before.push((self.page, self.selected));
                (self.page, self.selected) = (page, 0);
                // It begins with the one in use, if there is one.
                let now = PRESETS
                    .iter()
                    .position(|&size| self.room_teams == [size; 2]);
                self.preset = now.unwrap_or(self.preset);
                None
            }
            Action::Player
            | Action::TeamCount
            | Action::TeamSize(_)
            | Action::Stage
            | Action::Policy
            | Action::Unrestricted
            | Action::Leavers
            | Action::QuestScenes
            | Action::LevelSync
            | Action::Reserved
            | Action::RoomQuest
            | Action::Players
            | Action::WantedQuest
            | Action::WantedRules
            | Action::WantedPolicy
            | Action::WantedUnrestricted => {
                self.change(1);
                return None;
            }
            Action::CreateRoom => Some(Choice::CreateRoom(self.plan().clone())),
            Action::SearchRooms if !self.has_good_code() => {
                self.problem = Some(BAD_CODE);
                return None;
            }
            Action::SearchRooms => Some(Choice::SearchRooms(self.conditions().clone())),
            Action::Address | Action::Password | Action::WantedPassword | Action::Code => {
                self.is_typing = true;
                None
            }
            Action::Connect => Some(Choice::Online(self.connect()?)),
            Action::QuickMatch => Some(Choice::QuickMatch),
            Action::Training => Some(Choice::Training),
            Action::Battle(size) => Some(Choice::Battle(vec![size; 2])),
            Action::TeamBattle => Some(Choice::Battle(self.teams.clone())),
            Action::Quest(_) => {
                let number = quest_list::QUESTS.get(self.selected).map(|quest| quest.0);
                let next = match self.page {
                    Page::RoomQuest => (Page::CreateQuestRoom, 0),
                    _ => (Page::QuestSettings, QUEST_SETTINGS.len() - 1),
                };
                self.before.push((self.page, self.selected));
                (self.page, self.selected) = next;
                self.plan_mut().settings.quest = number;
                self.pushed = None;
                None
            }
            Action::StartQuest => {
                let settings = &self.plan().settings;
                Some(Choice::Quest(ChosenQuest {
                    name: settings.quest.and_then(quest_list::file_name)?.to_owned(),
                    options: QuestOptions::from(settings),
                }))
            }
            Action::Create => Some(Choice::Create),
            Action::Options => Some(Choice::Options),
            Action::CloseGame => Some(Choice::CloseGame),
        };
        self.sounds.push(MenuSound::Confirm);
        choice
    }

    /// Whether the invite code is empty or can be one.
    fn has_good_code(&self) -> bool {
        let code = &self.conditions().code;
        code.is_empty() || read_code(code).is_some()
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
    use toki_net::Rules;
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
        tap(&mut menu, KeyCode::KeyW);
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
        let quest = Some(Choice::Quest(ChosenQuest {
            name: "TMQ_0101".to_owned(),
            options: QuestOptions::default(),
        }));
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert!(menu.options().quests.is_none());
        assert_eq!(tap(&mut menu, KeyCode::Enter), quest);
        tap(&mut menu, KeyCode::Escape);

        // The mouse turns pages too.
        let arrow = [961.0, 107.0];
        menu.click_at(MouseButton::Left, arrow, SIZE, None);
        assert_eq!((shown(&menu).selected, shown(&menu).page), (1, 0));
        let place = menu.options().cursor_place(SIZE);
        assert_eq!(menu.click_at(MouseButton::Left, place, SIZE, None), None);
        let place = menu.options().cursor_place(SIZE);
        assert_eq!(menu.click_at(MouseButton::Left, place, SIZE, None), quest);
    }

    #[test]
    fn the_quests_are_those_with_cards() {
        let names = PARALLEL_QUESTS.iter().map(|line| line.action);
        let wanted = crate::quest_list::QUESTS.map(|(_, name, _)| Action::Quest(name));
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
        // Two presses start it, without a look at the settings.
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert_eq!(menu.page, Page::QuestSettings);
        let quest = |is_level_synced, is_uninterrupted| {
            Some(Choice::Quest(ChosenQuest {
                name: "TMQ_1401".to_owned(),
                options: QuestOptions {
                    is_level_synced,
                    is_uninterrupted,
                },
            }))
        };
        assert_eq!(tap(&mut menu, KeyCode::Enter), quest(false, false));
        assert_eq!(menu.options().subtitle, "PQ2. A Deal?! The Saiyan Brothers");
        tap(&mut menu, KeyCode::KeyW);
        tap(&mut menu, KeyCode::KeyD);
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), quest(true, false));
        menu.selected = 0;
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        // The next quest begins with these, and a room keeps its own.
        tap(&mut menu, KeyCode::Escape);
        assert_eq!(menu.page, Page::ParallelQuests);
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(tap(&mut menu, KeyCode::Enter), quest(true, true));
        assert_eq!(menu.plans[1], quest_plan());
        for page in [
            Page::ParallelQuests,
            Page::QuestsOffline,
            Page::Quests,
            Page::Modes,
        ] {
            tap(&mut menu, KeyCode::Escape);
            assert_eq!(menu.page, page);
        }
    }

    #[test]
    fn a_quick_match_can_be_chosen() {
        let mut menu = direct();
        tap(&mut menu, KeyCode::Escape);
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), Some(Choice::QuickMatch));
    }

    #[test]
    fn only_the_online_pages_have_music() {
        assert!(!ModeMenu::new(Vec::new()).is_online());
        assert!(!teams().is_online());
        // Leaves the direct connection, the online battles and all battles.
        let mut menu = direct();
        for is_online in [true, true, false, false] {
            assert_eq!(menu.is_online(), is_online, "{:?}", menu.page);
            tap(&mut menu, KeyCode::Escape);
        }
        let mut menu = quests_online();
        assert!(menu.is_online());
        tap(&mut menu, KeyCode::Enter);
        assert!(menu.is_online());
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
        let value = |menu: &ModeMenu, row: usize| menu.options().rows[row].value.clone();
        assert_eq!(value(&menu, 0), Value::Text("1 vs 1".into()));
        // The teams have their own page.
        for key in [KeyCode::KeyD, KeyCode::Enter] {
            assert_eq!(tap(&mut menu, key), None);
        }
        assert_eq!(menu.page, Page::RoomTeams);
        assert_eq!(menu.room_teams, [1, 1]);
        // Three fighters in the first one, then a third team.
        for key in [
            KeyCode::KeyS,
            KeyCode::KeyS,
            KeyCode::KeyD,
            KeyCode::KeyD,
            KeyCode::KeyW,
            KeyCode::KeyD,
        ] {
            assert_eq!(tap(&mut menu, key), None);
        }
        assert_eq!(menu.room_teams, [3, 1, 1]);
        assert_eq!(menu.teams, [2, 2], "those of offline battles are others");
        tap(&mut menu, KeyCode::KeyW);
        tap(&mut menu, KeyCode::KeyW);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert_eq!((menu.page, menu.selected), (Page::CreateRoom, 0));
        assert_eq!(value(&menu, 0), Value::Text("3 vs 1 vs 1".into()));
        for key in [
            // A random stage.
            KeyCode::KeyS,
            KeyCode::KeyD,
            // The last but one policy.
            KeyCode::KeyS,
            KeyCode::KeyA,
            KeyCode::KeyA,
            // Unrestricted characters.
            KeyCode::KeyS,
            KeyCode::KeyD,
            // The computer takes over.
            KeyCode::KeyS,
            KeyCode::KeyD,
            // As many places as there can be for invited players.
            KeyCode::KeyS,
            KeyCode::KeyA,
            KeyCode::KeyS,
            KeyCode::Enter,
        ] {
            tap(&mut menu, key);
        }
        assert!(menu.is_typing());
        assert_eq!(menu.options().description, address::TYPING_NAME);
        type_all(&mut menu, "Capsule 1");
        assert_eq!(value(&menu, 6), Value::Text("Capsule 1_".into()));
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::KeyS);
        let Some(Choice::CreateRoom(plan)) = tap(&mut menu, KeyCode::Enter) else {
            panic!("no room");
        };
        let wanted = RoomSettings {
            teams: [3, 1, 1, 0, 0, 0],
            policy: 5,
            stage: StageSelection::Random,
            is_unrestricted: true,
            leavers: Leavers::Cpu,
            reserved: 4,
            quest: None,
            ..RoomSettings::default()
        };
        assert_eq!((plan.settings, &*plan.password), (wanted, "Capsule 1"));
        // A smaller room has fewer places to keep.
        menu.selected = 0;
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(value(&menu, 0), Value::Choice("1 vs 1".into()));
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(menu.plans[0].settings.sizes().collect::<Vec<_>>(), [1, 1]);
        assert_eq!(menu.plans[0].settings.reserved, 1);
        tap(&mut menu, KeyCode::Escape);

        // The search has its own choices.
        tap(&mut menu, KeyCode::Escape);
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(menu.page, Page::SearchRooms);
        tap(&mut menu, KeyCode::KeyW);
        let choice = tap(&mut menu, KeyCode::Enter);
        assert_eq!(choice, Some(Choice::SearchRooms(Conditions::default())));
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::KeyA);
        assert_eq!(menu.conditions[0].rules, Some(Rules::Custom));
        tap(&mut menu, KeyCode::KeyS);
        for _ in 0..POLICIES.len() {
            tap(&mut menu, KeyCode::KeyD);
        }
        assert_eq!(menu.conditions[0].policy, Some(6));
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.conditions[0].policy, None);
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::KeyD);
        assert_eq!(menu.conditions[0].is_unrestricted, Some(false));

        // A code that was not typed to its end is explained.
        for key in [KeyCode::KeyS, KeyCode::KeyS, KeyCode::Enter] {
            tap(&mut menu, key);
        }
        type_all(&mut menu, "k7m2");
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::KeyS);
        assert_eq!(tap(&mut menu, KeyCode::Enter), None);
        assert_eq!(menu.options().description, BAD_CODE);
        tap(&mut menu, KeyCode::KeyW);
        tap(&mut menu, KeyCode::Enter);
        type_all(&mut menu, "qx");
        tap(&mut menu, KeyCode::Enter);
        tap(&mut menu, KeyCode::KeyS);
        let Some(Choice::SearchRooms(conditions)) = tap(&mut menu, KeyCode::Enter) else {
            panic!("no search");
        };
        assert_eq!(conditions.code, "K7M2QX");
    }

    /// Quests, Online.
    fn quests_online() -> ModeMenu {
        let mut menu = ModeMenu::new(Vec::new());
        for key in [
            KeyCode::KeyS,
            KeyCode::KeyS,
            KeyCode::Enter,
            KeyCode::KeyS,
            KeyCode::Enter,
        ] {
            assert_eq!(tap(&mut menu, key), None);
        }
        assert_eq!(menu.page, Page::QuestsOnline);
        menu
    }

    #[test]
    fn a_quest_room_begins_with_the_list_of_quests() {
        let mut menu = quests_online();
        for key in [KeyCode::Enter, KeyCode::KeyS, KeyCode::Enter] {
            assert_eq!(tap(&mut menu, key), None);
        }
        assert_eq!(menu.page, Page::CreateQuestRoom);
        let value = |menu: &ModeMenu, row: usize| menu.options().rows[row].value.clone();
        assert_eq!(value(&menu, 0), Value::Choice("PQ3".into()));
        menu.selected = 0;
        assert_eq!(
            menu.options().description,
            "PQ3. World Tournament Tag Team."
        );
        assert_eq!(value(&menu, 1), Value::Choice("3".into()));
        for (row, values) in [(2, ["Original", UNINTERRUPTED]), (3, ["Off", "On"])] {
            menu.selected = row;
            assert_eq!(value(&menu, row), Value::Choice(values[0].into()));
            tap(&mut menu, KeyCode::KeyD);
            assert_eq!(value(&menu, row), Value::Choice(values[1].into()));
        }
        // As many as in the game at first, and up to six.
        menu.selected = 1;
        for places in ["4", "5", "6", "2", "3"] {
            tap(&mut menu, KeyCode::KeyD);
            assert_eq!(value(&menu, 1), Value::Choice(places.into()));
        }
        // Two places are kept at first, but a room for two has only one.
        menu.selected = 7;
        tap(&mut menu, KeyCode::KeyA);
        assert_eq!(value(&menu, 7), Value::Choice("2".into()));
        menu.selected = 1;
        tap(&mut menu, KeyCode::KeyA);
        assert_eq!(value(&menu, 1), Value::Choice("2".into()));
        assert_eq!(value(&menu, 7), Value::Choice("1".into()));
        menu.selected = 9;
        let Some(Choice::CreateRoom(plan)) = tap(&mut menu, KeyCode::Enter) else {
            panic!("no room");
        };
        let wanted = RoomSettings {
            quest: Some(3),
            teams: [2, 0, 0, 0, 0, 0],
            reserved: 1,
            is_level_synced: true,
            is_uninterrupted: true,
            ..RoomSettings::default()
        };
        assert_eq!(plan.settings, wanted);
        assert!(plan.settings.is_sound());
        // The room for battles stays what it was.
        assert_eq!(menu.plans[0], Plan::default());
    }

    #[test]
    fn a_search_finds_either_quests_or_battles() {
        let mut menu = quests_online();
        tap(&mut menu, KeyCode::KeyS);
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(menu.page, Page::SearchQuestRooms);
        let quests = quest_list::QUESTS.map(|quest| Sought::Quest(quest.0));
        for sought in [Sought::AnyQuest].into_iter().chain(quests) {
            menu.selected = 5;
            let Some(Choice::SearchRooms(conditions)) = tap(&mut menu, KeyCode::Enter) else {
                panic!("no search");
            };
            assert_eq!(conditions.sought, sought);
            menu.selected = 0;
            tap(&mut menu, KeyCode::KeyD);
        }
        assert_eq!(menu.conditions[1].sought, Sought::AnyQuest);
        // What was typed for a battle is not for a quest.
        menu.conditions[0].code = "K7M2QX".to_owned();
        assert_eq!(menu.conditions().code, "");
    }

    #[test]
    fn a_preset_sets_the_teams_once_it_is_confirmed() {
        let mut menu = ModeMenu::new(Vec::new());
        menu.page = Page::CreateRoom;
        tap(&mut menu, KeyCode::Enter);
        let description = |menu: &ModeMenu| menu.options().description.to_string();
        assert_eq!(description(&menu), ROOM_TEAMS[0].description);
        let sizes = |menu: &ModeMenu| menu.plans[0].settings.sizes().collect::<Vec<_>>();
        for (preset, before) in [([2, 2], [1, 1]), ([3, 3], [2, 2]), ([1, 1], [3, 3])] {
            tap(&mut menu, KeyCode::KeyD);
            let text = teams_text(preset);
            assert_eq!(
                menu.value(Action::Preset),
                Value::Choice(text.clone().into())
            );
            assert_eq!(sizes(&menu), before);
            assert!(description(&menu).contains(&text));
            tap(&mut menu, KeyCode::Enter);
            assert_eq!((menu.page, menu.selected), (Page::RoomTeams, 0));
            assert_eq!(sizes(&menu), preset);
            assert_eq!(description(&menu), ROOM_TEAMS[0].description);
        }
        // One that was set by hand is on show when the page opens.
        menu.room_teams = vec![2, 2];
        tap(&mut menu, KeyCode::Escape);
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(description(&menu), ROOM_TEAMS[0].description);
        // The same one again, after a change by hand.
        menu.room_teams = vec![1, 4, 1];
        assert!(description(&menu).contains("2 vs 2"));
        tap(&mut menu, KeyCode::Enter);
        assert_eq!(sizes(&menu), [2, 2]);
    }

    #[test]
    fn rooms_take_pasted_codes_and_passwords() {
        for (page, action, pasted, shown) in [
            (
                Page::CreateRoom,
                Action::Password,
                "Capsule 1\n",
                "Capsule 1_",
            ),
            (
                Page::SearchRooms,
                Action::WantedPassword,
                "Capsule 1",
                "Capsule 1_",
            ),
            (Page::SearchRooms, Action::Code, " k7m2qx\r\n", "K7M2QX_"),
            (Page::SearchQuestRooms, Action::Code, "k7m2qx", "K7M2QX_"),
        ] {
            let mut menu = ModeMenu::new(Vec::new());
            menu.page = page;
            let row = menu.lines().position(|l| l.action == action).unwrap();
            menu.selected = row;
            tap(&mut menu, KeyCode::Enter);
            assert!(menu.is_typing());
            menu.press_key(KeyCode::Paste, false, Some(pasted));
            assert_eq!(menu.value(action), Value::Text(shown.into()));
        }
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
            Page::CreateRoom,
            Page::RoomTeams,
            Page::SearchRooms,
            Page::Quests,
            Page::ParallelQuests,
            Page::CreateQuestRoom,
            Page::SearchQuestRooms,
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
            address::TYPING_CODE,
            BAD_ADDRESS,
            BAD_CODE,
            PORT_TAKEN,
        ] {
            assert!(text.len() <= 100, "{text}");
        }
    }
}

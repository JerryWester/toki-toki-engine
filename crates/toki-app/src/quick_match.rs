//! The quick match, from the search for an opponent to the rematch, besides the
//! battle itself. The player chooses a character and a stage first; then the
//! server finds somebody. See `docs/MATCHMAKING.md`.
//!
//! The direct connection is the same without a server: its opponent is whoever
//! comes from the address that the player typed.
//!
//! The battles of rooms are in [`crate::room_visit`]. For the rest of the app,
//! both are an [`OnlineGame`].

use std::sync::Arc;
use std::time::{Duration, Instant};

use toki_formats::character_rules::{Breach, CharacterRules};
use toki_formats::excac::Character;
use toki_formats::skill::OtherSkills;
use toki_net::{
    Agreed, Chosen, Connection, ConnectionTransport, Found, MatchSetup, Mismatch, Search,
    SessionConfig, Status,
};
use toki_render::menu::{Hint, Page, Window};
use toki_render::options::Dialog;
use toki_sim::Homebrew;

use crate::controls::ControlSettings;
use crate::online::{Online, OnlineSettings};
use crate::room_visit::RoomVisit;
use crate::select::{Fighter, Match};

/// How long a player waits for the other one to want a rematch too (Jerry).
const REMATCH_WITHIN: Duration = Duration::from_secs(15);

pub const NOT_OPENED: &str = "This computer can't open a network connection.";
const LEFT: &str = "The other player left.";
pub const NOT_LOADED: &str = "The battle could not be loaded.";
const NO_REMATCH: &str = "The other player does not want a rematch.";
const NO_ANSWER: &str = "The other player did not answer.";
pub const THEIRS_NOT_ALLOWED: &str =
    "The other player's character has something\nthat the game does not allow.";

/// Why a player can't go online with a character.
pub fn not_allowed(breach: Breach) -> &'static str {
    match breach {
        Breach::Points => {
            "This character has more attribute points\nthan the game allows. Change them to play online."
        }
        Breach::Body => {
            "This character has a body or a voice\nthat the game does not offer. Change it to play online."
        }
        Breach::Item => {
            "This character has clothes or a Super Soul\nthat it can't have. Change them to play online."
        }
        Breach::Skill => {
            "This character has a skill that it can't have,\nor one skill twice. Change it to play online."
        }
    }
}

/// What the app has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Load the battle that all agreed on. The fighters are in the order of the
    /// players, and this player has the one with this number.
    Start(Match, usize),
    /// Back to the character select.
    Select,
    /// The match can't go on, because the other player left. Repeated until
    /// [`OnlineGame::leave`].
    Left,
    /// To the room, or back to where the player came from if there is none any
    /// more ([`OnlineGame::is_closed`]).
    Lobby,
}

enum Phase {
    /// On the select screens. After a match with a rematch, the opponent is
    /// there already.
    Choosing(Option<Connection>),
    Searching(Box<Search>, Match),
    /// Connected, but the other player is still choosing.
    Agreeing(Connection, Match),
    Playing(Connection, Agreed),
    /// This player wants a rematch, since then.
    Rematch(Connection, Instant),
    /// The other player left during the match.
    Alone,
}

/// How to come to an opponent.
enum Way {
    /// Through the matchmaking server at this address.
    Server(String),
    Direct(OnlineSettings),
}

pub struct QuickMatch {
    way: Way,
    /// For created characters. Without them, only the cast can fight.
    rules: Option<Arc<CharacterRules>>,
    /// Only the same can play together.
    build: u64,
    phase: Phase,
    /// What went wrong, until the player has read it.
    notice: Option<&'static str>,
}

pub fn random_number() -> u32 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(Instant::now()) as u32
}

pub fn chosen(battle: &Match) -> Chosen {
    let fighter = &battle.fighters[0];
    Chosen {
        character: fighter.code.clone(),
        costume: fighter.costume,
        preset: fighter.preset,
        skills: fighter.others.ids,
        super_soul: fighter.super_soul,
        created: (fighter.created.as_ref())
            .and_then(|character| character.to_packet(fighter.preset as usize)),
        stage: battle.stage.clone(),
        seed_share: random_number(),
    }
}

/// The fighters of all players, in their order. Every machine makes all of what
/// was sent, also its own, so they get the same. `None` if one of them is
/// a created character that nobody can have, or has skills or a Super Soul that
/// its costume does not come with.
///
/// With `is_unrestricted`, created characters can have those of the cast.
pub fn fighters(
    all: &[Chosen],
    rules: Option<&CharacterRules>,
    is_unrestricted: bool,
) -> Vec<Option<Fighter>> {
    let fighter = |chosen: &Chosen| {
        let Some(packet) = &chosen.created else {
            let fighter = Fighter {
                preset: chosen.preset,
                others: OtherSkills {
                    ids: chosen.skills,
                    ..OtherSkills::NONE
                },
                super_soul: chosen.super_soul,
                ..Fighter::new(&chosen.character, chosen.costume)
            };
            let is_allowed = rules.is_none_or(|rules| {
                let (set, soul) = (fighter.others.ids, fighter.super_soul);
                rules.allows_cast(&fighter.code, fighter.costume, set, soul)
            });
            if !is_allowed {
                log::warn!("a character is not the game's: {fighter:?}");
            }
            return is_allowed.then_some(fighter);
        };
        let preset = chosen.preset as usize;
        let character = Character::from_packet(packet, preset);
        let checked = character.map(|c| {
            (
                rules.map(|rules| rules.check(&c, preset, is_unrestricted)),
                c,
            )
        });
        match checked {
            Some((Some(Ok(())), character)) => Some(Fighter::created(Arc::new(character), preset)),
            refused => {
                let why = refused.map(|(why, _)| why);
                log::warn!("a character is not allowed: {why:?}");
                None
            }
        }
    };
    all.iter().map(fighter).collect()
}

pub fn waiting_text(status: Status) -> &'static str {
    match status {
        Status::Asking => "Contacting the matchmaking server.",
        Status::Waiting => "Searching for an opponent.",
        Status::OnlyOtherBuilds => {
            "Searching for an opponent.\nThe others have another version of the engine or the game."
        }
        Status::Connecting => "Found an opponent.\nConnecting.",
        Status::NoServer => "The matchmaking server does not answer.\nStill trying.",
        Status::BadAddress => {
            "The matchmaking server can't be found.\nIts address is in the options, under Online Settings."
        }
        Status::Outdated => "The matchmaking server has another version than this game.",
        // A quick match knows no rooms.
        Status::RoomGone | Status::RoomFull | Status::RoomBusy | Status::HostUnreachable => {
            NO_ANSWER
        }
    }
}

/// Stands for this version of the engine and, with `data`, the game files. Only
/// the same can play together.
pub fn build(data: u64) -> u64 {
    let source = env!("TOKI_SOURCE_CHECKSUM").parse().unwrap_or(0);
    toki_net::build_number(&[source, data])
}

/// While a player waits for somebody whose address is known.
fn agreeing_text(connection: &Connection) -> &'static str {
    match connection.mismatch() {
        Some(Mismatch::OtherBuild) => {
            "The other player has another version\nof the engine or the game."
        }
        Some(Mismatch::SamePlayer) => {
            "You both chose the same player.\nOne of you has to be player 1, and the other player 2."
        }
        None if connection.is_met() => "Connected.\nWaiting for the other player to choose.",
        None => "Waiting for the other player to connect.",
    }
}

/// A window that the player has to read.
pub fn notice(text: &'static str) -> Page {
    Page::Window(Window {
        dialog: Dialog {
            text,
            answer: None,
            is_waiting: false,
        },
        hints: vec![Hint::Confirm],
    })
}

/// A window that waits, which the player can close with `hint`.
pub fn waiting(text: &'static str, hint: Option<Hint>) -> Page {
    Page::Window(Window {
        dialog: Dialog {
            text,
            answer: None,
            is_waiting: true,
        },
        hints: hint.into_iter().collect(),
    })
}

impl QuickMatch {
    /// `data` stands for the game files.
    pub fn new(server: String, data: u64, rules: Option<Arc<CharacterRules>>) -> Self {
        Self::over(Way::Server(server), data, rules)
    }

    /// Matches against the player at a known address.
    pub fn direct(settings: OnlineSettings, data: u64, rules: Option<Arc<CharacterRules>>) -> Self {
        Self::over(Way::Direct(settings), data, rules)
    }

    fn over(way: Way, data: u64, rules: Option<Arc<CharacterRules>>) -> Self {
        Self {
            way,
            rules,
            build: build(data),
            phase: Phase::Choosing(None),
            notice: None,
        }
    }

    /// The next search asks the server at this address.
    pub fn set_server(&mut self, server: &str) {
        if let Way::Server(own) = &mut self.way {
            server.clone_into(own);
        }
    }

    /// The online half of the match that is on, once it has loaded.
    fn online(&self, controls: &ControlSettings) -> Option<Online> {
        let (agreed, player, transport) = self.current()?;
        let mut controls = controls.for_match();
        if !matches!(self.way, Way::Direct(_)) {
            // Among strangers, everybody plays by the rules of the game.
            controls.homebrew = Homebrew::default();
        }
        let setup = MatchSetup {
            player,
            stage: agreed.stage().to_owned(),
            controls,
            seed_share: agreed.chosen[player].seed_share,
        };
        let delay = SessionConfig::default().input_delay;
        Some(Online::over(transport, setup, delay))
    }

    /// What keeps this player's own character out. The other side would refuse
    /// it as well.
    fn own_breach(&self, battle: &Match) -> Option<Breach> {
        let fighter = battle.fighters.first()?;
        let character = fighter.created.as_ref()?;
        let rules = self.rules.as_ref()?;
        rules.check(character, fighter.preset as usize, false).err()
    }

    /// The player chose a character and a stage.
    pub fn choose(&mut self, battle: Match) {
        if let Some(breach) = self.own_breach(&battle) {
            self.notice = Some(not_allowed(breach));
            return;
        }
        self.phase = match std::mem::replace(&mut self.phase, Phase::Choosing(None)) {
            Phase::Choosing(Some(mut connection)) => {
                connection.choose(chosen(&battle));
                Phase::Agreeing(connection, battle)
            }
            _ => self.search(battle),
        };
    }

    fn search(&mut self, battle: Match) -> Phase {
        let phase = match &self.way {
            Way::Server(server) => {
                log::info!("quick match: asking {server}");
                Search::new(server, self.build)
                    .map(|search| Phase::Searching(Box::new(search), battle))
            }
            Way::Direct(settings) => settings.connect(self.build).map(|mut connection| {
                connection.choose(chosen(&battle));
                Phase::Agreeing(connection, battle)
            }),
        };
        match phase {
            Ok(phase) => phase,
            Err(e) => {
                log::error!("quick match: {e}");
                self.notice = Some(NOT_OPENED);
                Phase::Choosing(None)
            }
        }
    }

    /// Call every frame.
    pub fn update(&mut self) -> Option<Event> {
        let (phase, event) = match std::mem::replace(&mut self.phase, Phase::Choosing(None)) {
            Phase::Choosing(Some(mut connection)) => match connection.update() {
                true => (Phase::Choosing(Some(connection)), None),
                false => {
                    self.notice = Some(LEFT);
                    (Phase::Choosing(None), None)
                }
            },
            Phase::Searching(mut search, battle) => match search.update().map(Found::connect) {
                Some(mut connection) => {
                    connection.choose(chosen(&battle));
                    (Phase::Agreeing(connection, battle), None)
                }
                None => (Phase::Searching(search, battle), None),
            },
            Phase::Agreeing(mut connection, battle) => {
                let is_there = connection.update();
                let agreed = connection.agreed();
                let agreed = agreed.map(|a| {
                    let all = fighters(&a.chosen, self.rules.as_deref(), false);
                    (all.into_iter().collect::<Option<Vec<_>>>(), a)
                });
                match agreed {
                    // Whoever finds that out first leaves, so this comes first.
                    Some((None, _)) => {
                        self.notice = Some(THEIRS_NOT_ALLOWED);
                        (Phase::Choosing(None), None)
                    }
                    Some((Some(fighters), agreed)) if is_there => {
                        let battle = Match {
                            teams: vec![1; fighters.len()],
                            fighters,
                            stage: agreed.stage().to_owned(),
                            music: None,
                        };
                        let event = Event::Start(battle, connection.player());
                        (Phase::Playing(connection, agreed), Some(event))
                    }
                    _ if is_there => (Phase::Agreeing(connection, battle), None),
                    _ => {
                        // The choice still stands, so somebody else will do. A
                        // known player can come back, on the same port.
                        drop(connection);
                        (self.search(battle), None)
                    }
                }
            }
            Phase::Playing(mut connection, agreed) => match connection.update() {
                true => (Phase::Playing(connection, agreed), None),
                false => (Phase::Alone, Some(Event::Left)),
            },
            Phase::Rematch(mut connection, since) => {
                let is_there = connection.update();
                if is_there && connection.begin_rematch() {
                    (Phase::Choosing(Some(connection)), Some(Event::Select))
                } else if !is_there || since.elapsed() >= REMATCH_WITHIN {
                    self.notice = Some(if is_there { NO_ANSWER } else { NO_REMATCH });
                    (Phase::Choosing(None), Some(Event::Select))
                } else {
                    (Phase::Rematch(connection, since), None)
                }
            }
            Phase::Alone => (Phase::Alone, Some(Event::Left)),
            phase @ Phase::Choosing(None) => (phase, None),
        };
        self.phase = phase;
        event
    }

    /// The match that is on, this player's place in it, and the way for its
    /// packets.
    pub fn current(&self) -> Option<(&Agreed, usize, ConnectionTransport)> {
        match &self.phase {
            Phase::Playing(connection, agreed) => {
                Some((agreed, connection.player(), connection.transport()))
            }
            _ => None,
        }
    }

    /// Whether there is somebody for a rematch.
    pub fn can_rematch(&self) -> bool {
        matches!(self.phase, Phase::Playing(..))
    }

    /// The player wants to fight the same opponent again.
    pub fn ask_for_rematch(&mut self) {
        self.phase = match std::mem::replace(&mut self.phase, Phase::Choosing(None)) {
            Phase::Playing(mut connection, _) => {
                connection.ask_for_rematch();
                Phase::Rematch(connection, Instant::now())
            }
            phase => phase,
        };
    }

    /// Ends the connection, if there is one. The next match needs the server
    /// again.
    pub fn leave(&mut self) {
        self.phase = Phase::Choosing(None);
    }

    /// The session noticed that nothing comes from the other player any more.
    pub fn note_silence(&mut self) {
        self.phase = match std::mem::replace(&mut self.phase, Phase::Choosing(None)) {
            Phase::Playing(..) => Phase::Alone,
            phase => phase,
        };
    }

    /// The match ended early, and the player is to know why.
    pub fn leave_because_alone(&mut self) -> Event {
        self.leave();
        self.notice = Some(LEFT);
        Event::Select
    }

    pub fn leave_because_not_loaded(&mut self) -> Event {
        self.leave();
        self.notice = Some(NOT_LOADED);
        Event::Select
    }

    /// The window over everything else, which has the controls then.
    pub fn window(&self) -> Option<Page> {
        if let Some(text) = self.notice {
            return Some(notice(text));
        }
        let text = match &self.phase {
            Phase::Searching(search, _) => waiting_text(search.status()),
            Phase::Agreeing(connection, _) => agreeing_text(connection),
            Phase::Rematch(..) => "Waiting for the other player.",
            _ => return None,
        };
        Some(waiting(text, Some(Hint::Leave)))
    }

    /// Whether `window` is only there to be read.
    pub fn is_notice(&self) -> bool {
        self.notice.is_some()
    }

    /// Closes the window. Giving up on the other player ends the connection.
    pub fn close_window(&mut self) -> Option<Event> {
        if self.notice.take().is_some() {
            return None;
        }
        let was_over = matches!(self.phase, Phase::Rematch(..));
        self.leave();
        was_over.then_some(Event::Select)
    }
}

/// What the player is in online: a quick match or a direct connection, or a room.
pub enum OnlineGame {
    Quick(Box<QuickMatch>),
    Room(Box<RoomVisit>),
}

/// The same for both.
macro_rules! with_game {
    ($game:expr, $g:ident => $do:expr) => {
        match $game {
            OnlineGame::Quick($g) => $do,
            OnlineGame::Room($g) => $do,
        }
    };
}

impl OnlineGame {
    pub fn room(&self) -> Option<&RoomVisit> {
        match self {
            Self::Room(room) => Some(room),
            Self::Quick(_) => None,
        }
    }

    pub fn room_mut(&mut self) -> Option<&mut RoomVisit> {
        match self {
            Self::Room(room) => Some(room),
            Self::Quick(_) => None,
        }
    }

    /// Whether this is over, and the player knows why.
    pub fn is_closed(&self) -> bool {
        self.room().is_some_and(RoomVisit::is_closed)
    }

    /// The next search asks the server at this address.
    pub fn set_server(&mut self, server: &str) {
        if let Self::Quick(quick) = self {
            quick.set_server(server);
        }
    }

    /// The online half of the battle that was agreed on, once it has loaded.
    pub fn online(&self, controls: &ControlSettings) -> Option<Online> {
        with_game!(self, game => game.online(controls))
    }

    /// The player chose a character, and a stage if there was a choice.
    pub fn choose(&mut self, battle: Match) {
        with_game!(self, game => game.choose(battle));
    }

    /// Call every frame, with the battle if one is on.
    pub fn update(&mut self, online: Option<&mut Online>) -> Option<Event> {
        match self {
            Self::Quick(quick) => {
                if online.is_some_and(|online| online.is_alone()) {
                    quick.note_silence();
                }
                quick.update()
            }
            Self::Room(room) => room.update(online),
        }
    }

    /// Whether there is somebody for a rematch, or a room to go back to.
    pub fn can_rematch(&self) -> bool {
        match self {
            Self::Quick(quick) => quick.can_rematch(),
            Self::Room(_) => true,
        }
    }

    /// The player wants another battle. In a room, they go back there first.
    pub fn ask_for_rematch(&mut self) -> Option<Event> {
        match self {
            Self::Quick(quick) => {
                quick.ask_for_rematch();
                None
            }
            Self::Room(room) => Some(room.go_back()),
        }
    }

    /// Leaves the others, and the room.
    pub fn leave(&mut self) {
        with_game!(self, game => game.leave());
    }

    /// The match ended early, and the player is to know why.
    pub fn leave_because_alone(&mut self) -> Event {
        with_game!(self, game => game.leave_because_alone())
    }

    pub fn leave_because_not_loaded(&mut self) -> Event {
        with_game!(self, game => game.leave_because_not_loaded())
    }

    /// The window over everything else, which has the controls then.
    pub fn window(&self) -> Option<Page> {
        with_game!(self, game => game.window())
    }

    /// Whether that window is only there to be read.
    pub fn is_notice(&self) -> bool {
        with_game!(self, game => game.is_notice())
    }

    /// Closes the window. Giving up on the others ends the connection.
    pub fn close_window(&mut self) -> Option<Event> {
        with_game!(self, game => game.close_window())
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::avatar::Race;

    use super::*;

    fn battle(code: &str, stage: &str) -> Match {
        Match {
            teams: vec![1],
            fighters: vec![Fighter::new(code, 1)],
            stage: stage.to_owned(),
            music: None,
        }
    }

    /// Runs both until `done` has something, and returns it.
    fn run<T>(
        games: &mut [QuickMatch; 2],
        mut done: impl FnMut(&mut [QuickMatch; 2], [Option<Event>; 2]) -> Option<T>,
    ) -> T {
        let start = Instant::now();
        loop {
            let events = games.each_mut().map(QuickMatch::update);
            if let Some(done) = done(games, events) {
                return done;
            }
            assert!(start.elapsed() < Duration::from_secs(60), "it got stuck");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Waits until both begin a match, and returns it.
    fn start(games: &mut [QuickMatch; 2]) -> (String, Vec<Fighter>) {
        let mut agreed = [None, None];
        run(games, |_, events| {
            for (agreed, event) in agreed.iter_mut().zip(events) {
                match event {
                    Some(Event::Start(battle, _)) => {
                        *agreed = Some((battle.stage, battle.fighters));
                    }
                    None => {}
                    other => panic!("{other:?}"),
                }
            }
            agreed.iter().all(Option::is_some).then_some(())
        });
        assert_eq!(agreed[0], agreed[1]);
        agreed[0].take().unwrap()
    }

    #[test]
    fn a_match_a_rematch_and_a_goodbye() {
        let socket = toki_matchmaker::socket::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let server = socket.local_addr().unwrap().to_string();
        std::thread::spawn(move || toki_matchmaker::serve(&[socket]));
        let mut games = [(); 2].map(|()| QuickMatch::new(server.clone(), 1, None));
        assert_eq!(games[0].window(), None);
        games[0].choose(battle("GOK", "BFten"));
        assert!(games[0].window().is_some());
        games[1].choose(battle("VGT", "BFkoh"));
        let (stage, fighters) = start(&mut games);
        let codes: Vec<_> = fighters.into_iter().map(|f| f.code).collect();
        assert!(codes == ["GOK", "VGT"] || codes == ["VGT", "GOK"]);
        assert!(["BFten", "BFkoh"].contains(&&*stage));
        assert!(games.iter().all(|game| game.current().is_some()));

        for game in &mut games {
            assert!(game.can_rematch() && game.window().is_none());
            game.ask_for_rematch();
            assert!(!game.can_rematch() && game.window().is_some());
        }
        let mut selecting = [false; 2];
        run(&mut games, |_, events| {
            for (selecting, event) in selecting.iter_mut().zip(events) {
                *selecting |= event == Some(Event::Select);
            }
            (selecting == [true; 2]).then_some(())
        });
        // Without the server, and with other characters.
        for game in &mut games {
            assert_eq!(game.window(), None);
            game.set_server("127.0.0.1:9");
            game.choose(battle("PIC", "BFten"));
        }
        assert_eq!(start(&mut games).1[0].code, "PIC");

        // One wants another, the other one leaves.
        games[0].ask_for_rematch();
        games[1].leave();
        run(&mut games, |_, [event, _]| {
            (event == Some(Event::Select)).then_some(())
        });
        assert!(games[0].is_notice());
        assert_eq!(games[0].close_window(), None);
        assert_eq!(games[0].window(), None);
    }

    /// Two games on one machine with the real game files, but without windows.
    /// Run it with `TOKI_CPK` and `--ignored`. `TOKI_PAIR` can name other
    /// characters and the stage, such as `GHM,FRZ,BFten`. A file with a created
    /// character is one too: `Cindy.excac,VGT,BFten`.
    #[test]
    #[ignore = "needs the game files"]
    fn a_match_with_the_real_files() {
        use crate::controls::ControlMode;
        use crate::replay::{ReplayMode, View};
        use crate::{set_up_battle, stage_loader};
        use std::path::Path;
        use toki_net::Controls;
        use toki_sim::scenario::ScriptedInputs;
        use toki_sim::{BattleWorld, CameraSystem, Simulation};

        let pair = std::env::var("TOKI_PAIR").unwrap_or_else(|_| "PIC,VGT,BFkoh".to_owned());
        let names: Vec<_> = pair.split(',').collect();
        let socket = toki_matchmaker::socket::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let server = socket.local_addr().unwrap().to_string();
        std::thread::spawn(move || toki_matchmaker::serve(&[socket]));
        let cpk = std::env::var("TOKI_CPK").expect("TOKI_CPK names data.cpk");
        let cpk = Path::new(&cpk);
        let select = stage_loader::load_select_from_cpk(cpk).unwrap();
        let roster = select.roster;
        // Whoever is on the select screen may fight, and no one else's skills.
        let (mut count, mut soulless) = (0, 0);
        let rules = &select.catalog.as_ref().unwrap().rules;
        for fighter in roster.cast_fighters() {
            let (ids, soul) = (fighter.others.ids, fighter.super_soul);
            assert!(ids.is_some(), "{fighter:?}");
            // Some costumes come without one.
            soulless += usize::from(soul.is_none());
            let allows = |ids| rules.allows_cast(&fighter.code, fighter.costume, ids, soul);
            assert!(allows(ids), "{fighter:?}");
            let mut others = ids.unwrap();
            others[0] = 0;
            others[4] = -1;
            assert!(!allows(Some(others)), "{fighter:?}");
            count += 1;
        }
        println!("{count} of the cast are allowed, {soulless} without a Super Soul");
        let catalog = select.catalog.expect("the files for created characters");
        let mut games =
            [(); 2].map(|()| QuickMatch::new(server.clone(), 1, Some(catalog.rules.clone())));
        for (game, name) in games.iter_mut().zip(&names) {
            let mut battle = battle(name, names[2]);
            battle.fighters[0] = (roster.cast_fighters().find(|f| f.code == *name).cloned())
                .unwrap_or(Fighter::new(name, 0));
            if name.ends_with(".excac") {
                let character = Character::parse(&std::fs::read(name).unwrap()).unwrap();
                let character = Arc::new(catalog.allowed(&character, false));
                battle.fighters[0] = Fighter::created(character, 0);
            }
            game.choose(battle);
            assert!(!game.is_notice(), "{:?}", game.notice);
        }
        let (_, fighters) = start(&mut games);

        let load = |stage: &str, fighters: &[Fighter], player: usize| {
            let bundle =
                stage_loader::load_battle_from_cpk(cpk, stage, fighters, vec![1, 1], None, None)
                    .unwrap();
            let mut world = BattleWorld::new_training_arena();
            set_up_battle(&mut world, &bundle, player);
            // Each machine has its own until they agree.
            world.reseed(player as u32);
            // So that it comes to a KO.
            for fighter in &mut world.fighters {
                fighter.health = fighter.max_health * 0.02;
            }
            world
        };
        let mut sides = games.each_ref().map(|game| {
            let (agreed, player, transport) = game.current().unwrap();
            // Each reads the battle for itself, as on two computers.
            let world = load(agreed.stage(), &fighters, player);
            let setup = MatchSetup {
                player,
                stage: agreed.stage().to_owned(),
                controls: Controls::default(),
                seed_share: agreed.chosen[player].seed_share,
            };
            (Online::over(transport, setup, 2), world, player, 0)
        });
        let file = std::env::temp_dir().join(format!("toki-real-{}.replay", std::process::id()));
        let open = || ReplayMode::from_env(|_| Some(file.to_str()?.to_owned()));
        let mut recording = open().unwrap().unwrap();
        const TICKS: usize = 3000;
        let mut script = ScriptedInputs::new(1, 2);
        let script: Vec<_> = (0..TICKS - 60).map(|_| script.next_tick()).collect();
        run(&mut games, |_, events| {
            assert_eq!(events, [None, None]);
            for (online, world, player, ticks) in &mut sides {
                for _ in 0..200 {
                    if *ticks < TICKS {
                        let input = script.get(*ticks).map(|t| t[*player]).unwrap_or_default();
                        let stepped = online.advance(world, input);
                        *ticks += usize::from(stepped);
                        if let Some(finals) = online.finals().filter(|_| *player == 0) {
                            let look = stepped.then(Default::default);
                            recording.record_online(finals, &fighters, world, look);
                        }
                    }
                }
            }
            sides.iter().all(|side| side.3 == TICKS).then_some(())
        });
        let [a, b] = &sides;
        assert_eq!(a.1.checksum(), b.1.checksum());
        for fighter in &a.1.fighters {
            println!(
                "{}: {} of {}",
                fighter.name, fighter.health, fighter.max_health
            );
        }
        assert!(a.1.is_over() && b.1.is_over());

        // The replay knows the fighters by itself, and goes the same way.
        drop(recording);
        let mut replay = open().unwrap().unwrap();
        let recorded = replay.fighters().unwrap();
        assert_eq!(recorded, fighters);
        let mut world = load(replay.stage().unwrap(), &recorded, 0);
        replay.begin("", &[], &Default::default(), &mut world);
        let ReplayMode::Playing(playback) = &mut replay else {
            panic!("the file is there");
        };
        let view = || View {
            cameras: CameraSystem::new(Default::default()),
            mode: ControlMode::Fighter,
            shot_effects: Default::default(),
        };
        let mut played = 0;
        while playback.advance(&mut world, view).is_some() {
            played += 1;
        }
        println!("replay: {} of {played} ticks", playback.len());
        assert!(!playback.is_empty());
        assert_eq!(playback.differs_at(), None);
        std::fs::remove_file(&file).unwrap();
    }

    /// Two games that know each other's address.
    fn direct(first_port: u16, rules: &Arc<CharacterRules>) -> [QuickMatch; 2] {
        [0, 1].map(|player| {
            let vars = [
                ("TOKI_PLAYER", (player + 1).to_string()),
                ("TOKI_PORT", (first_port + player).to_string()),
                (
                    "TOKI_PEER",
                    format!("127.0.0.1:{}", first_port + 1 - player),
                ),
            ];
            let get = |name: &str| Some(vars.iter().find(|(n, _)| *n == name)?.1.clone());
            let settings = OnlineSettings::from_env(get).unwrap().unwrap();
            QuickMatch::direct(settings, 1, Some(rules.clone()))
        })
    }

    fn created(points: i32) -> Match {
        let mut character = Character::new("Ann", Race::Namekian);
        character.points[1] = points;
        character.presets[3].clothes = [7; 4];
        character.presets[3].skills[0] = 52;
        Match {
            teams: vec![1],
            fighters: vec![Fighter::created(Arc::new(character), 3)],
            ..battle("", "BFten")
        }
    }

    #[test]
    fn created_characters_meet_without_a_server() {
        let rules = CharacterRules::of_test(Race::Namekian, 7, &[(0, 52)]);
        let mut games = direct(7981, &Arc::new(rules));
        let ann = created(200);
        games[0].choose(ann.clone());
        assert_eq!(games[0].update(), None);
        assert_eq!(
            games[0].window(),
            Some(waiting(
                "Waiting for the other player to connect.",
                Some(Hint::Leave)
            ))
        );
        // With skills of its own, whatever its set says.
        let mut vegeta = battle("VGT", "BFten");
        vegeta.fighters[0].others.ids = Some([1, 2, 3, 4, 5000, -1, 10000, 21000, -1]);
        vegeta.fighters[0].super_soul = Some(30);
        games[1].choose(vegeta.clone());
        let (_, fighters) = start(&mut games);
        // `start` has seen that both have the same.
        assert_eq!(fighters[0], ann.fighters[0]);
        assert_eq!(fighters[1], vegeta.fighters[0]);

        // The next one is against somebody who starts the game again.
        games[1].leave();
        run(&mut games, |_, [event, _]| {
            (event == Some(Event::Left)).then_some(())
        });
        games[0].leave_because_alone();
        assert_eq!(games[0].close_window(), None);
        games[1].choose(ann.clone());
        games[0].choose(ann);
        assert!(start(&mut games).1.iter().all(|f| f.created.is_some()));
    }

    #[test]
    fn nobody_can_fight_with_what_the_game_does_not_allow() {
        let rules = Arc::new(CharacterRules::of_test(Race::Namekian, 7, &[(0, 52)]));
        let mut games = direct(7983, &rules);
        games[0].choose(created(201));
        assert_eq!(games[0].notice, Some(not_allowed(Breach::Points)));
        assert_eq!(games[0].close_window(), None);
        assert_eq!(games[0].window(), None);

        // A changed game sends it all the same.
        games[1].rules = None;
        games[1].choose(created(201));
        games[0].choose(created(200));
        run(&mut games, |games, events| {
            assert_eq!(events, [None, None]);
            games.iter().all(QuickMatch::is_notice).then_some(())
        });
        assert_eq!(games[0].notice, Some(THEIRS_NOT_ALLOWED));
    }

    #[test]
    fn a_search_can_be_cancelled() {
        let mut game = QuickMatch::new("127.0.0.1:9".to_owned(), 1, None);
        game.choose(battle("GOK", "BFten"));
        assert_eq!(game.update(), None);
        assert!(!game.is_notice());
        assert_eq!(game.close_window(), None);
        assert_eq!((game.window(), game.update()), (None, None));
    }
}

//! The quick match, from the search for an opponent to the rematch, besides the
//! battle itself. The player chooses a character and a stage first; then the
//! server finds somebody. See `docs/MATCHMAKING.md`.

use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use toki_matchmaker::DEFAULT_PORT;
use toki_net::{Agreed, Chosen, Connection, ConnectionTransport, Search, Status};
use toki_render::menu::{Hint, Page, Window};
use toki_render::options::Dialog;

use crate::select::{Fighter, Match};

/// How long a player waits for the other one to want a rematch too (Jerry).
const REMATCH_WITHIN: Duration = Duration::from_secs(15);

const NOT_OPENED: &str = "This computer can't open a network connection.";
const LEFT: &str = "The other player left.";
const NOT_LOADED: &str = "The battle could not be loaded.";
const NO_REMATCH: &str = "The other player does not want a rematch.";
const NO_ANSWER: &str = "The other player did not answer.";

/// What the app has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Load the battle that both agreed on.
    Start(Agreed),
    /// Back to the character select.
    Select,
    /// The other player left in the middle of a match. Repeated until
    /// [`QuickMatch::leave`].
    Left,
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

pub struct QuickMatch {
    server: String,
    /// Only the same can play together.
    build: u64,
    phase: Phase,
    /// What went wrong, until the player has read it.
    notice: Option<&'static str>,
}

/// The address of a matchmaking server from what somebody typed: a name or an
/// IP address, with a port or without. None if it can't be one.
pub fn server_address(text: &str) -> Option<String> {
    let text = text.trim();
    if text.parse::<SocketAddr>().is_ok() {
        return Some(text.to_owned());
    }
    if let Ok(ip) = text.trim_matches(['[', ']']).parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, DEFAULT_PORT).to_string());
    }
    let (name, port) = match text.split_once(':') {
        Some((name, port)) => (name, port.parse().ok()?),
        None => (text, DEFAULT_PORT),
    };
    let is_name = |c: char| c.is_ascii_alphanumeric() || ".-_".contains(c);
    let is_number = name.chars().all(|c| c.is_ascii_digit() || c == '.');
    (!is_number && name.chars().all(is_name)).then(|| format!("{name}:{port}"))
}

fn random_number() -> u32 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(Instant::now()) as u32
}

fn chosen(battle: &Match) -> Chosen {
    let fighter = &battle.fighters[0];
    Chosen {
        character: fighter.code.clone(),
        costume: fighter.costume,
        preset: fighter.preset,
        stage: battle.stage.clone(),
        seed_share: random_number(),
    }
}

/// The fighters of both players, in their order.
pub fn fighters(agreed: &Agreed) -> Vec<Fighter> {
    let fighter = |chosen: &Chosen| Fighter {
        preset: chosen.preset,
        ..Fighter::new(&chosen.character, chosen.costume)
    };
    agreed.chosen.iter().map(fighter).collect()
}

fn waiting_text(status: Status) -> &'static str {
    match status {
        Status::Asking => "Contacting the matchmaking server.",
        Status::Waiting => "Searching for an opponent.",
        Status::OnlyOtherBuilds => {
            "Searching for an opponent.\nThe others have another version of the engine or the game."
        }
        Status::Connecting => "Found an opponent.\nConnecting.",
        Status::NoServer => "The matchmaking server does not answer.\nStill trying.",
        Status::BadAddress => {
            "The matchmaking server can't be found.\nIts address is on the page with the online modes."
        }
        Status::Outdated => "The matchmaking server has another version than this game.",
    }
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
    pub fn new(server: String, data: u64) -> Self {
        let source = env!("TOKI_SOURCE_CHECKSUM").parse().unwrap_or(0);
        Self {
            server,
            build: toki_net::build_number(&[source, data]),
            phase: Phase::Choosing(None),
            notice: None,
        }
    }

    /// The player chose a character and a stage.
    pub fn choose(&mut self, battle: Match) {
        self.phase = match std::mem::replace(&mut self.phase, Phase::Choosing(None)) {
            Phase::Choosing(Some(mut connection)) => {
                connection.choose(chosen(&battle));
                Phase::Agreeing(connection, battle)
            }
            _ => self.search(battle),
        };
    }

    fn search(&mut self, battle: Match) -> Phase {
        log::info!("quick match: asking {}", self.server);
        match Search::new(&self.server, self.build) {
            Ok(search) => Phase::Searching(Box::new(search), battle),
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
            Phase::Searching(mut search, battle) => match search.update() {
                Some(mut connection) => {
                    connection.choose(chosen(&battle));
                    (Phase::Agreeing(connection, battle), None)
                }
                None => (Phase::Searching(search, battle), None),
            },
            Phase::Agreeing(mut connection, battle) => {
                if !connection.update() {
                    // The choice still stands, so somebody else will do.
                    (self.search(battle), None)
                } else if let Some(agreed) = connection.agreed() {
                    let event = Event::Start(agreed.clone());
                    (Phase::Playing(connection, agreed), Some(event))
                } else {
                    (Phase::Agreeing(connection, battle), None)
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
        if matches!(self.phase, Phase::Playing(..)) {
            self.phase = Phase::Alone;
        }
    }

    /// The match ended early, and the player is to know why.
    pub fn leave_because_alone(&mut self) {
        self.leave();
        self.notice = Some(LEFT);
    }

    pub fn leave_because_not_loaded(&mut self) {
        self.leave();
        self.notice = Some(NOT_LOADED);
    }

    /// The window over everything else, which has the controls then.
    pub fn window(&self) -> Option<Page> {
        if let Some(text) = self.notice {
            return Some(Page::Window(Window {
                dialog: Dialog {
                    text,
                    answer: None,
                    is_waiting: false,
                },
                hints: vec![Hint::Confirm],
            }));
        }
        let text = match &self.phase {
            Phase::Searching(search, _) => waiting_text(search.status()),
            Phase::Agreeing(..) => "Connected.\nWaiting for the other player to choose.",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_may_leave_out_the_port() {
        let read = |text| server_address(text).unwrap_or_default();
        assert_eq!(read(" 127.0.0.1 "), "127.0.0.1:7777");
        assert_eq!(read("127.0.0.1:9"), "127.0.0.1:9");
        assert_eq!(read("2001:db8::1"), "[2001:db8::1]:7777");
        assert_eq!(read("[2001:db8::1]:9"), "[2001:db8::1]:9");
        assert_eq!(read("toki.example.org"), "toki.example.org:7777");
        assert_eq!(read("localhost:9"), "localhost:9");
        for wrong in ["", "192.168", "300.1.1.1", "a b", "name:port", "name:70000"] {
            assert_eq!(server_address(wrong), None, "{wrong}");
        }
    }

    fn battle(code: &str, stage: &str) -> Match {
        Match {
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
    fn start(games: &mut [QuickMatch; 2]) -> Agreed {
        let mut agreed = [None, None];
        run(games, |_, events| {
            for (agreed, event) in agreed.iter_mut().zip(events) {
                match event {
                    Some(Event::Start(now)) => *agreed = Some(now),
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
        let mut games = [(); 2].map(|()| QuickMatch::new(server.clone(), 1));
        assert_eq!(games[0].window(), None);
        games[0].choose(battle("GOK", "BFten"));
        assert!(games[0].window().is_some());
        games[1].choose(battle("VGT", "BFkoh"));
        let agreed = start(&mut games);
        let codes: Vec<_> = fighters(&agreed).into_iter().map(|f| f.code).collect();
        assert!(codes == ["GOK", "VGT"] || codes == ["VGT", "GOK"]);
        assert!(["BFten", "BFkoh"].contains(&agreed.stage()));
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
            game.server = "127.0.0.1:9".to_owned();
            game.choose(battle("PIC", "BFten"));
        }
        assert_eq!(start(&mut games).chosen[0].character, "PIC");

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
    /// characters and the stage, such as `GHM,FRZ,BFten`.
    #[test]
    #[ignore = "needs the game files"]
    fn a_match_with_the_real_files() {
        use crate::online::Online;
        use crate::{set_up_battle, stage_loader};
        use toki_net::{Controls, MatchSetup};
        use toki_sim::scenario::ScriptedInputs;
        use toki_sim::{BattleWorld, Simulation};

        let pair = std::env::var("TOKI_PAIR").unwrap_or_else(|_| "PIC,VGT,BFkoh".to_owned());
        let names: Vec<_> = pair.split(',').collect();
        let socket = toki_matchmaker::socket::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let server = socket.local_addr().unwrap().to_string();
        std::thread::spawn(move || toki_matchmaker::serve(&[socket]));
        let mut games = [(); 2].map(|()| QuickMatch::new(server.clone(), 1));
        for (game, name) in games.iter_mut().zip(&names) {
            let mut battle = battle(name, names[2]);
            battle.fighters[0].costume = 0;
            game.choose(battle);
        }
        let agreed = start(&mut games);
        let cpk = std::env::var("TOKI_CPK").expect("TOKI_CPK names data.cpk");
        let fighters = fighters(&agreed);
        let bundle =
            stage_loader::load_battle_from_cpk(cpk.as_ref(), agreed.stage(), &fighters, None);
        let bundle = bundle.unwrap();

        let mut sides = games.each_ref().map(|game| {
            let (agreed, player, transport) = game.current().unwrap();
            let mut world = BattleWorld::new_training_arena();
            set_up_battle(&mut world, &bundle, player);
            // Each machine has its own until they agree.
            world.reseed(player as u32);
            // So that it comes to a KO.
            for fighter in &mut world.fighters {
                fighter.health = fighter.max_health * 0.1;
            }
            let setup = MatchSetup {
                player,
                stage: agreed.stage().to_owned(),
                controls: Controls::default(),
                seed_share: agreed.chosen[player].seed_share,
            };
            (Online::over(transport, setup, 2), world, player, 0)
        });
        const TICKS: usize = 3000;
        let mut script = ScriptedInputs::new(1, 2);
        let script: Vec<_> = (0..TICKS - 60).map(|_| script.next_tick()).collect();
        run(&mut games, |_, events| {
            assert_eq!(events, [None, None]);
            for (online, world, player, ticks) in &mut sides {
                for _ in 0..200 {
                    if *ticks < TICKS {
                        let input = script.get(*ticks).map(|t| t[*player]).unwrap_or_default();
                        *ticks += usize::from(online.advance(world, input));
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
    }

    #[test]
    fn a_search_can_be_cancelled() {
        let mut game = QuickMatch::new("127.0.0.1:9".to_owned(), 1);
        game.choose(battle("GOK", "BFten"));
        assert_eq!(game.update(), None);
        assert!(!game.is_notice());
        assert_eq!(game.close_window(), None);
        assert_eq!((game.window(), game.update()), (None, None));
    }
}

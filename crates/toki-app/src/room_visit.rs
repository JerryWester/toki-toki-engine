//! A player's stay in a room: from the way in to the character select, the
//! battle and back. Who is in the room, and in which team, is the business of
//! [`toki_net::Party`]; the page of the room is in [`crate::rooms`].

use std::sync::Arc;

use toki_audio::battle::MenuSound;
use toki_formats::character_rules::CharacterRules;
use toki_net::{ListedRoom, MatchSetup, Party, Pass, Room, RoomSettings, Selected, Stage, Status};
use toki_render::menu::{Hint, Page};
use winit::event::MouseButton;

use crate::controls::ControlSettings;
use crate::online::Online;
use crate::pause::Press;
use crate::quest::{ChosenQuest, QuestOptions};
use crate::quest_list::{self, MOST_PLAYERS};
use crate::quick_match::{
    Event, NOT_LOADED, NOT_OPENED, THEIRS_NOT_ALLOWED, build, chosen, fighters, not_allowed,
    notice, waiting, waiting_text,
};
use crate::rooms::{RoomChoice, RoomMenu, RoomState};
use crate::select::Match;

/// The game's words for a guest.
const HOST_LEFT: &str = "Room closed because the host left.";
const MATCH_LOST: &str = "The connection was lost during the battle.";
const CALLED_OFF: &str = "Somebody left before the battle began.";

/// On the way into a room.
fn entering_text(status: Status) -> &'static str {
    match status {
        Status::NoServer | Status::BadAddress | Status::Outdated => waiting_text(status),
        // These two are the game's.
        Status::RoomFull => "The room you selected is already full.",
        Status::RoomGone => "Selected room has already been disbanded.",
        Status::RoomBusy => "A battle is going on in this room.\nTry again once it is over.",
        Status::HostUnreachable => {
            "Couldn't join the room.\nNo way through to the host's network was found."
        }
        _ => "Entering the room.",
    }
}

enum Phase {
    /// In the room, or on the way there.
    Room,
    /// On the select screens. Only some players choose a stage.
    Choosing {
        picks_stage: bool,
    },
    Playing(Box<Selected>),
    /// The player left, or the room is gone.
    Closed,
}

pub struct RoomVisit {
    /// `None` once it is over.
    party: Option<Party>,
    settings: RoomSettings,
    /// The host's own invite code, and whether there is a password.
    code: Option<u32>,
    has_password: bool,
    /// For created characters. Without them, only the cast can fight.
    rules: Option<Arc<CharacterRules>>,
    phase: Phase,
    /// The room is gone, but the battle may go on.
    is_gone: bool,
    /// How many were in it, for the sound when somebody comes.
    count: usize,
    /// What went wrong, until the player has read it.
    notice: Option<&'static str>,
    menu: RoomMenu,
}

impl RoomVisit {
    /// Opens a room, which has the name of its host. `data` stands for the game
    /// files.
    pub fn host(server: &str, data: u64, rules: Option<Arc<CharacterRules>>, room: Room) -> Self {
        let (settings, code, has_password) = (room.settings, room.code, room.key != 0);
        Self {
            code: Some(code),
            has_password,
            ..Self::new(Party::host(server, build(data), room), settings, rules)
        }
    }

    /// Goes into a room from the list. `name` is that of this player.
    pub fn join(
        server: &str,
        data: u64,
        rules: Option<Arc<CharacterRules>>,
        (room, pass): (&ListedRoom, Pass),
        name: &str,
    ) -> Self {
        let party = Party::join(server, build(data), room.id, pass, name);
        Self::new(party, room.settings, rules)
    }

    fn new(
        party: std::io::Result<Party>,
        settings: RoomSettings,
        rules: Option<Arc<CharacterRules>>,
    ) -> Self {
        let party = party.inspect_err(|e| log::error!("room: {e}")).ok();
        Self {
            settings,
            code: None,
            has_password: false,
            rules,
            phase: match party {
                Some(_) => Phase::Room,
                None => Phase::Closed,
            },
            is_gone: false,
            count: 0,
            notice: party.is_none().then_some(NOT_OPENED),
            menu: RoomMenu::default(),
            party,
        }
    }

    /// Whether the page of the room is to be seen.
    pub fn is_in_room(&self) -> bool {
        let is_in = |party: &Party| party.state().is_some();
        matches!(self.phase, Phase::Room) && self.party.as_ref().is_some_and(is_in)
    }

    /// Whether this is over, and the player knows why.
    pub fn is_closed(&self) -> bool {
        matches!(self.phase, Phase::Closed) && self.notice.is_none()
    }

    /// Whether created characters may have what only the cast has.
    pub fn is_unrestricted(&self) -> bool {
        self.settings.is_unrestricted
    }

    /// The quest of the room, if there is one that this game knows.
    pub fn quest(&self) -> Option<ChosenQuest> {
        let name = self.settings.quest.and_then(quest_list::file_name)?;
        Some(ChosenQuest {
            name: name.to_owned(),
            options: QuestOptions {
                is_level_synced: self.settings.is_level_synced,
                is_uninterrupted: self.settings.is_uninterrupted,
            },
        })
    }

    /// Whether the character select asks for a stage too.
    pub fn picks_stage(&self) -> bool {
        matches!(self.phase, Phase::Choosing { picks_stage: true })
    }

    fn state(&self) -> RoomState {
        let party = self.party.as_ref();
        RoomState {
            settings: self.settings,
            code: self.code,
            has_password: self.has_password,
            room: party.and_then(Party::state),
            place: party.map_or(0, Party::place),
            is_ready: party.is_some_and(Party::is_ready),
            status: party.map_or(Status::RoomGone, Party::status),
        }
    }

    /// The page of the room.
    pub fn view(&self) -> Page {
        self.menu.view(&self.state())
    }

    pub fn take_sounds(&mut self) -> Vec<MenuSound> {
        self.menu.take_sounds()
    }

    pub fn press(&mut self, press: Press) -> Option<Event> {
        let choice = self.menu.press(press, &self.state());
        self.note(choice)
    }

    pub fn point(&mut self, place: [f32; 2], size: (u32, u32)) {
        self.menu.point(place, size, &self.state());
    }

    pub fn click(
        &mut self,
        button: MouseButton,
        place: [f32; 2],
        size: (u32, u32),
        hint: Option<Hint>,
    ) -> Option<Event> {
        let state = self.state();
        let choice = (self.menu).click_at(button, place, size, hint, &state);
        self.note(choice)
    }

    fn note(&mut self, choice: Option<RoomChoice>) -> Option<Event> {
        let choice = choice?;
        let party = self.party.as_mut()?;
        match choice {
            RoomChoice::Leave => {
                self.leave();
                return Some(Event::Lobby);
            }
            RoomChoice::Ready => party.set_ready(!party.is_ready()),
            RoomChoice::Team(team) => party.choose_team(team),
        }
        None
    }

    /// The online half of the battle that is on, once it has loaded. Everybody
    /// keeps their homebrew settings, which only count for their own fighter.
    pub fn online(&self, controls: &ControlSettings) -> Option<Online> {
        let (Phase::Playing(selected), Some(party)) = (&self.phase, &self.party) else {
            return None;
        };
        let setup = MatchSetup {
            player: selected.player,
            stage: selected.stage().to_owned(),
            controls: controls.for_match(),
            seed_share: selected.chosen[selected.player].seed_share,
        };
        Some(Online::in_room(party.transport(), setup, selected.room))
    }

    /// The player chose a character, and maybe a stage.
    pub fn choose(&mut self, battle: Match) {
        let Some(fighter) = battle.fighters.first() else {
            return;
        };
        if let (Some(character), Some(rules)) = (&fighter.created, &self.rules)
            && let Err(breach) =
                rules.check(character, fighter.preset as usize, self.is_unrestricted())
        {
            self.notice = Some(not_allowed(breach));
            return;
        }
        if let (Phase::Choosing { .. }, Some(party)) = (&self.phase, &mut self.party) {
            party.choose(chosen(&battle));
        }
    }

    /// Call every frame, with the battle if one is on.
    pub fn update(&mut self, online: Option<&mut Online>) -> Option<Event> {
        let was_in = self.is_in_room();
        let party = self.party.as_mut()?;
        self.is_gone = !party.update();
        let state = party.state();
        if let Some(state) = &state {
            self.settings = state.settings;
            if state.count() > self.count && matches!(self.phase, Phase::Room) {
                self.menu.play(MenuSound::Open);
            }
            self.count = state.count();
        }
        if let Phase::Playing(_) = self.phase {
            return self.follow_battle(online);
        }
        if self.is_gone {
            let why = match state {
                Some(_) => HOST_LEFT,
                None => entering_text(party.status()),
            };
            return self.close(why);
        }
        if party.catch_up() && matches!(self.phase, Phase::Choosing { .. }) {
            self.phase = Phase::Room;
            self.notice = Some(CALLED_OFF);
            return Some(Event::Lobby);
        }
        match party.stage() {
            Stage::Room if matches!(self.phase, Phase::Choosing { .. }) => {
                self.phase = Phase::Room;
                self.notice = Some(CALLED_OFF);
                Some(Event::Lobby)
            }
            Stage::Room => (!was_in && self.is_in_room()).then_some(Event::Lobby),
            Stage::Select { picks_stage } if matches!(self.phase, Phase::Room) => {
                self.phase = Phase::Choosing { picks_stage };
                Some(Event::Select)
            }
            Stage::Select { .. } => None,
            Stage::Fight(selected) => Some(self.begin(selected)),
        }
    }

    fn begin(&mut self, selected: Box<Selected>) -> Event {
        let rules = self.rules.as_deref();
        let all = fighters(&selected.chosen, rules, self.is_unrestricted());
        if self.settings.quest.is_some() && (self.quest().is_none() || all.len() > MOST_PLAYERS) {
            return self.leave_because_not_loaded();
        }
        let is_out = |fighter: &Option<_>| fighter.is_none();
        if let Some(player) = all.iter().position(is_out) {
            self.notice = Some(THEIRS_NOT_ALLOWED);
            if let Some(party) = self.party.as_mut().filter(|party| party.is_host()) {
                party.send_away(player);
            }
            return self.go_back();
        }
        let battle = Match {
            fighters: all.into_iter().flatten().collect(),
            teams: selected.teams.clone(),
            stage: selected.stage().to_owned(),
            music: None,
        };
        let player = selected.player;
        self.phase = Phase::Playing(selected);
        Event::Start(battle, player)
    }

    /// The battle goes on without whoever leaves it, unless everybody else is
    /// gone with the host.
    fn follow_battle(&mut self, online: Option<&mut Online>) -> Option<Event> {
        let (Phase::Playing(selected), Some(party)) = (&self.phase, &self.party) else {
            return None;
        };
        let has_host = !self.is_gone && !party.is_behind();
        let Some(online) = online else {
            // Still loading.
            return (!has_host).then_some(Event::Left);
        };
        if party.is_host() {
            for player in party.missing() {
                online.drop_player(player);
            }
        }
        if !has_host {
            online.drop_player(selected.room.host);
        }
        let is_over = online.is_alone() || !has_host && online.is_waiting();
        is_over.then_some(Event::Left)
    }

    /// The room is gone.
    fn close(&mut self, why: &'static str) -> Option<Event> {
        let was_in = self.is_in_room() || matches!(self.phase, Phase::Choosing { .. });
        self.leave();
        self.notice = Some(why);
        was_in.then_some(Event::Lobby)
    }

    /// Back to the room after a battle, if it is still there.
    pub fn go_back(&mut self) -> Event {
        match &mut self.party {
            Some(party) if !self.is_gone => {
                party.go_back();
                self.phase = Phase::Room;
            }
            _ => {
                self.leave();
                self.notice = Some(HOST_LEFT);
            }
        }
        Event::Lobby
    }

    /// Leaves the room.
    pub fn leave(&mut self) {
        self.party = None;
        self.phase = Phase::Closed;
    }

    /// The match ended early, and the player is to know why.
    pub fn leave_because_alone(&mut self) -> Event {
        let event = self.go_back();
        self.notice.get_or_insert(MATCH_LOST);
        event
    }

    pub fn leave_because_not_loaded(&mut self) -> Event {
        let event = self.go_back();
        self.notice = Some(NOT_LOADED);
        event
    }

    /// The window over everything else, which has the controls then.
    pub fn window(&self) -> Option<Page> {
        if let Some(text) = self.notice {
            return Some(notice(text));
        }
        let party = self.party.as_ref()?;
        let text = match self.phase {
            Phase::Room if party.state().is_none() => entering_text(party.status()),
            Phase::Choosing { .. } if party.has_chosen() => {
                "Waiting for the other players to choose."
            }
            _ => return None,
        };
        Some(waiting(text, Some(Hint::Leave)))
    }

    /// Whether `window` is only there to be read.
    pub fn is_notice(&self) -> bool {
        self.notice.is_some()
    }

    /// Closes the window. Giving up on the others leaves the room.
    pub fn close_window(&mut self) -> Option<Event> {
        if self.notice.take().is_none() {
            self.leave();
        }
        self.is_closed().then_some(Event::Lobby)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use std::cell::RefCell;
    use std::rc::Rc;

    use toki_net::{Filter, Leavers, RoomSearch, RoomTransport, Sought, StageSelection};
    use toki_sim::demo::INTRO_TICKS;
    use toki_sim::scenario::ScriptedInputs;
    use toki_sim::{BattleWorld, EmRandom, Simulation};

    use super::*;
    use crate::rooms::Plan;
    use crate::select::Fighter;

    /// One of the games on this machine, with the battle it shows.
    struct Game {
        visit: RoomVisit,
        online: Option<Online>,
        world: BattleWorld,
        player: usize,
        ticks: usize,
        events: Vec<Event>,
    }

    impl Game {
        fn new(visit: RoomVisit) -> Self {
            Self {
                visit,
                online: None,
                world: BattleWorld::new_battle(&crate::teams_of(&[1, 1])),
                player: 0,
                ticks: 0,
                events: Vec::new(),
            }
        }

        /// A frame. The battle loads at once.
        fn update(&mut self, inputs: &mut ScriptedInputs, until: usize) {
            let event = self.visit.update(self.online.as_mut());
            match &event {
                Some(Event::Start(battle, player)) => {
                    self.world = BattleWorld::new_battle(&crate::teams_of(&battle.teams));
                    self.player = *player;
                    self.ticks = 0;
                    self.online = self.visit.online(&ControlSettings::default());
                    assert!(self.online.is_some());
                }
                Some(Event::Lobby) => self.online = None,
                _ => {}
            }
            self.events.extend(event);
            if let Some(online) = &mut self.online
                && self.ticks < until
            {
                let input = inputs.next_tick()[0];
                self.ticks += usize::from(online.advance(&mut self.world, input));
            }
        }

        fn go_back(&mut self) {
            self.online = None;
            assert_eq!(self.visit.go_back(), Event::Lobby);
        }
    }

    struct Games(Vec<Option<Game>>, ScriptedInputs, usize);

    impl Games {
        fn run(&mut self, done: impl Fn(&[&Game]) -> bool) {
            let start = Instant::now();
            loop {
                for game in self.0.iter_mut().flatten() {
                    game.update(&mut self.1, self.2);
                }
                let games: Vec<_> = self.0.iter().flatten().collect();
                if done(&games) {
                    return;
                }
                if start.elapsed() > Duration::from_secs(40) {
                    for game in games {
                        let notice = game.visit.notice;
                        println!("{:?} {notice:?} {}", game.events, game.ticks);
                    }
                    panic!("it got stuck");
                }
                std::thread::sleep(Duration::from_micros(500));
            }
        }

        fn each(&mut self, mut act: impl FnMut(&mut Game)) {
            self.0.iter_mut().flatten().for_each(&mut act);
        }

        /// From the room into a battle. Says who picked a stage.
        fn fight(&mut self) -> Vec<bool> {
            self.each(|game| {
                game.events.clear();
                assert_eq!(game.visit.press(Press::Up), None);
                let row = game.visit.state();
                assert!(row.room.is_some());
                game.visit.menu = RoomMenu::default();
                assert_eq!(game.visit.press(Press::Confirm), None);
            });
            self.run(|games| games.iter().all(|g| g.events.contains(&Event::Select)));
            let mut picked = Vec::new();
            for (i, game) in self.0.iter_mut().flatten().enumerate() {
                picked.push(game.visit.picks_stage());
                assert!(game.visit.window().is_none());
                game.visit.choose(Match {
                    fighters: vec![Fighter::new(["GOK", "VGT", "PIC"][i % 3], 0)],
                    teams: vec![1],
                    stage: ["BFten", "BFkoh", "BFcel"][i % 3].to_owned(),
                    music: None,
                });
                assert!(game.visit.window().is_some());
            }
            self.run(|games| games.iter().all(|g| g.online.is_some()));
            picked
        }

        fn battle(&self, at: usize) -> &Match {
            let game = self.0[at].as_ref().unwrap();
            let start = game.events.iter().find_map(|event| match event {
                Event::Start(battle, _) => Some(battle),
                _ => None,
            });
            start.expect("a battle began")
        }
    }

    fn server() -> String {
        let socket = toki_matchmaker::socket::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = socket.local_addr().unwrap().to_string();
        std::thread::spawn(move || toki_matchmaker::serve(&[socket]));
        address
    }

    /// A room that two others have come into with its invite code.
    fn three(settings: RoomSettings) -> Games {
        with_guests(settings, &["Goten", "Pan"])
    }

    fn with_guests(settings: RoomSettings, guests: &[&str]) -> Games {
        let server = server();
        let plan = Plan {
            settings,
            password: "goku".to_owned(),
        };
        let host = RoomVisit::host(&server, 1, None, plan.room("Trunks"));
        let pass = Pass {
            key: 0,
            code: host.code.unwrap(),
        };
        let sought = match settings.quest {
            Some(_) => Sought::AnyQuest,
            None => Sought::Battles,
        };
        let filter = Filter {
            sought,
            pass,
            ..Filter::default()
        };
        let mut games = Games(vec![Some(Game::new(host))], ScriptedInputs::new(1, 1), 0);
        for (i, &name) in guests.iter().enumerate() {
            let mut search = RoomSearch::new(&server, build(1), filter).unwrap();
            let start = Instant::now();
            let found = loop {
                search.update();
                games.each(|game| game.update(&mut ScriptedInputs::new(1, 1), 0));
                if let Some(room) = search.rooms().and_then(|list| list.rooms.first()) {
                    break room.clone();
                }
                assert!(start.elapsed() < Duration::from_secs(30), "no room");
                std::thread::sleep(Duration::from_millis(1));
            };
            let visit = RoomVisit::join(&server, 1, None, (&found, pass), name);
            assert!(!visit.is_in_room() && visit.window().is_some());
            games.0.push(Some(Game::new(visit)));
            games.run(|games| {
                let counts = games
                    .iter()
                    .map(|g| g.visit.state().room.map(|r| r.count()));
                counts.into_iter().all(|count| count == Some(i + 2))
            });
        }
        games
    }

    #[test]
    fn three_choose_teams_and_two_fight_on_without_the_third() {
        let mut games = three(RoomSettings {
            teams: [2, 1, 1, 0, 0, 0],
            ..RoomSettings::default()
        });
        // Each new one went to an empty team. The last one joins the host.
        assert_eq!(games.0[2].as_mut().unwrap().visit.press(Press::Down), None);
        assert_eq!(
            games.0[2].as_mut().unwrap().visit.press(Press::Confirm),
            None
        );
        games.run(|games| {
            let rooms = games.iter().filter_map(|g| g.visit.state().room);
            rooms.filter(|room| room.team(0).count() == 2).count() == 3
        });
        // Only the host picks the stage.
        assert_eq!(games.fight(), [true, false, false]);
        for i in 0..3 {
            let battle = games.battle(i);
            assert_eq!((&*battle.stage, &battle.teams), ("BFten", &vec![2, 1]));
            let codes: Vec<_> = battle.fighters.iter().map(|f| &*f.code).collect();
            assert_eq!(codes, ["GOK", "PIC", "VGT"]);
        }
        let players = games.0.iter().flatten().map(|g| g.player);
        assert_eq!(players.collect::<Vec<_>>(), [0, 2, 1]);

        // The ally's game is closed. The battle is still one of two teams.
        games.2 = INTRO_TICKS + 60;
        games.run(|games| games.iter().all(|g| g.ticks == INTRO_TICKS + 60));
        games.0[2] = None;
        games.2 += 200;
        games.run(|games| games.iter().all(|g| g.ticks == INTRO_TICKS + 260));
        let worlds: Vec<_> = games.0.iter().flatten().map(|g| &g.world).collect();
        assert!(worlds.iter().all(|w| w.fighters[1].is_away()));
        assert_eq!(worlds[0].checksum(), worlds[1].checksum());
        assert!(!worlds[0].is_over());

        // Back to the room, one after the other, and once more.
        games.0[1].as_mut().unwrap().go_back();
        games.run(|games| games[1].visit.is_in_room());
        games.0[0].as_mut().unwrap().go_back();
        assert_eq!(games.fight(), [true, false]);
        assert_eq!(games.battle(1).teams, [1, 1]);

        // Without the host, the last one wins, and has no room any more.
        games.2 = INTRO_TICKS + 60;
        games.run(|games| games.iter().all(|g| g.ticks == INTRO_TICKS + 60));
        games.0[0] = None;
        games.2 += 100;
        games.run(|games| games[0].ticks == INTRO_TICKS + 160);
        let guest = games.0[1].as_mut().unwrap();
        assert!(guest.world.fighters[0].is_away());
        assert!(!guest.events.contains(&Event::Left));
        guest.go_back();
        assert_eq!(guest.visit.notice, Some(HOST_LEFT));
        assert!(!guest.visit.is_closed());
        assert_eq!(guest.visit.close_window(), Some(Event::Lobby));
        assert!(guest.visit.is_closed());
    }

    /// The enemies come from the quest's files, which this test does without.
    #[test]
    fn three_take_on_a_quest_together() {
        let mut games = three(RoomSettings {
            quest: Some(3),
            is_uninterrupted: true,
            teams: [3, 0, 0, 0, 0, 0],
            ..RoomSettings::default()
        });
        for game in games.0.iter().flatten() {
            let quest = game.visit.quest().unwrap();
            assert_eq!(quest.name, "TMQ_0101");
            assert!(quest.options.is_uninterrupted && !quest.options.is_level_synced);
        }
        // It has a stage of its own.
        assert_eq!(games.fight(), [false; 3]);
        for i in 0..3 {
            let battle = games.battle(i);
            assert_eq!((battle.teams.len(), battle.fighters.len()), (1, 3));
        }
        let players = games.0.iter().flatten().map(|g| g.player);
        assert_eq!(players.collect::<Vec<_>>(), [0, 1, 2]);
        games.2 = 60;
        games.run(|games| games.iter().all(|g| g.ticks == 60));
        // All go back, and take it on once more without the third.
        games.each(Game::go_back);
        games.run(|games| games.iter().all(|g| g.visit.is_in_room()));
        games.0[2] = None;
        games.run(|games| {
            let rooms = games.iter().filter_map(|g| g.visit.state().room);
            rooms.filter(|room| room.count() == 2).count() == 2
        });
        assert_eq!(games.fight(), [false; 2]);
        assert_eq!(games.battle(1).teams, [2]);
    }

    #[test]
    fn six_take_on_a_quest_together() {
        let settings = RoomSettings {
            quest: Some(3),
            teams: [6, 0, 0, 0, 0, 0],
            ..RoomSettings::default()
        };
        let mut games = with_guests(settings, &["Goten", "Pan", "Bra", "Marron", "Uub"]);
        assert_eq!(games.fight(), [false; 6]);
        for i in 0..6 {
            let battle = games.battle(i);
            assert_eq!((&battle.teams[..], battle.fighters.len()), (&[6][..], 6));
        }
        games.2 = 60;
        games.run(|games| games.iter().all(|g| g.ticks == 60));
    }

    #[test]
    fn with_a_random_stage_everybody_picks_one() {
        let mut games = three(RoomSettings {
            teams: [1, 1, 1, 0, 0, 0],
            stage: StageSelection::Random,
            leavers: Leavers::Cpu,
            reserved: 1,
            ..RoomSettings::default()
        });
        // Somebody leaves while the others choose, so all go back to the room.
        games.each(|game| assert_eq!(game.visit.press(Press::Confirm), None));
        games.run(|games| games.iter().all(|g| g.events.contains(&Event::Select)));
        games.0[2] = None;
        games.run(|games| games.iter().all(|g| g.visit.is_in_room()));
        games.each(|game| {
            assert_eq!(game.visit.notice, Some(CALLED_OFF));
            assert_eq!(game.visit.close_window(), None);
        });
        assert_eq!(games.fight(), [true, true]);
        let stages = [0, 1].map(|i| games.battle(i).stage.clone());
        assert_eq!(stages[0], stages[1]);
        assert!(["BFten", "BFkoh"].contains(&&*stages[0]));

        // The host goes back in the middle of it. The guest can fight on
        // against the computer, and then finds the room still there.
        games.2 = INTRO_TICKS + 60;
        games.run(|games| games.iter().all(|g| g.ticks == INTRO_TICKS + 60));
        games.0[0].as_mut().unwrap().go_back();
        games.2 += 100;
        games.run(|games| games[1].ticks == INTRO_TICKS + 160);
        games.0[1].as_mut().unwrap().go_back();
        assert_eq!(games.fight(), [true, true]);
    }

    #[test]
    fn a_room_that_is_not_there_is_explained() {
        let room = ListedRoom {
            id: 5,
            name: "Trunks".into(),
            settings: RoomSettings::default(),
            members: 1,
        };
        let visit = RoomVisit::join(&server(), 1, None, (&room, Pass::default()), "Pan");
        let mut games = Games(vec![Some(Game::new(visit))], ScriptedInputs::new(1, 1), 0);
        games.run(|games| games[0].visit.is_notice());
        let visit = &mut games.0[0].as_mut().unwrap().visit;
        assert_eq!(visit.notice, Some(entering_text(Status::RoomGone)));
        assert_eq!(visit.close_window(), Some(Event::Lobby));
        assert!(visit.is_closed() && visit.window().is_none());
    }

    type Packets = Vec<(u32, usize, usize, Vec<u8>)>;

    /// One end of a line that loses every sixth packet and delays the others.
    struct Lossy {
        own: usize,
        air: Rc<RefCell<Packets>>,
        rng: EmRandom,
    }

    impl RoomTransport for Lossy {
        fn send(&mut self, to: usize, packet: &[u8]) {
            if !self.rng.next_u32().is_multiple_of(6) {
                let late = 1 + self.rng.next_u32() % 4;
                let packet = (late, self.own, to, packet.to_vec());
                self.air.borrow_mut().push(packet);
            }
        }

        fn receive(&mut self) -> Vec<(usize, Vec<u8>)> {
            let mut arrived = Vec::new();
            self.air
                .borrow_mut()
                .retain_mut(|(late, from, to, packet)| {
                    if *to != self.own {
                        return true;
                    }
                    *late -= 1;
                    if *late == 0 {
                        arrived.push((*from, std::mem::take(packet)));
                    }
                    *late > 0
                });
            arrived
        }
    }

    /// Three machines play a quest with the real game files and see the same,
    /// although packets get lost and one of the players leaves. Run it with
    /// `TOKI_CPK` and `--ignored`. `TOKI_QUEST` can name another quest,
    /// `TOKI_TICKS` say how long it goes, and `TOKI_HEALTH` which share of
    /// their health the enemies begin with. With `TOKI_SYNC` they are at the
    /// players' level, and with `TOKI_ON` nothing interrupts the quest.
    /// `TOKI_PLAYERS` says how many play, three if it is not there.
    #[test]
    #[ignore = "needs the game files"]
    fn a_quest_is_the_same_for_all_with_the_real_files() {
        use crate::{set_up_battle, stage_loader};
        use toki_net::{Event, Progress, RoomLobby, RoomMatch, SessionConfig};
        use toki_sim::Departure;

        let env = |name: &str| std::env::var(name).ok();
        let cpk = env("TOKI_CPK").expect("TOKI_CPK names data.cpk");
        let quest = ChosenQuest {
            name: env("TOKI_QUEST").unwrap_or_else(|| "TMQ_0101".to_owned()),
            options: QuestOptions {
                is_level_synced: env("TOKI_SYNC").is_some(),
                is_uninterrupted: env("TOKI_ON").is_some(),
            },
        };
        let ticks: usize = env("TOKI_TICKS").map_or(2400, |t| t.parse().unwrap());
        let health: f32 = env("TOKI_HEALTH").map_or(1.0, |h| h.parse().unwrap());
        let count: usize = env("TOKI_PLAYERS").map_or(3, |p| p.parse().unwrap());
        let codes = ["GOK", "VGT", "PIC", "KLL", "TSH", "GHS"];
        let fighters: Vec<_> = (codes[..count].iter())
            .map(|code| Fighter::new(code, 0))
            .collect();
        let bundle = stage_loader::load_battle_from_cpk(
            cpk.as_ref(),
            "BFten",
            &fighters,
            vec![count],
            None,
            Some(&quest),
        )
        .unwrap();
        let load = |player: usize| {
            let mut world = BattleWorld::new_battle(&bundle.sides());
            set_up_battle(&mut world, &bundle, player);
            // Each machine has its own at first.
            world.reseed(player as u32);
            let files = bundle.quest.as_ref().unwrap();
            let voices = bundle.sounds.quest.as_deref();
            files.begin(&mut world, &bundle.stage, bundle.player_count(), voices);
            let team = world.fighters[0].team;
            for enemy in world.fighters.iter_mut().filter(|f| f.team != team) {
                enemy.max_health *= health;
                enemy.health = enemy.max_health;
            }
            world
        };
        let air = Rc::new(RefCell::new(Packets::new()));
        let lobby = |player: usize| {
            let transport = Lossy {
                own: player,
                air: air.clone(),
                rng: EmRandom::new(player as u32),
            };
            let setup = MatchSetup {
                player,
                stage: bundle.stage.code.clone(),
                controls: ControlSettings::default().for_match(),
                seed_share: 5 + player as u32,
            };
            let room = RoomMatch {
                players: count,
                host: 0,
                departure: Departure::Cpu,
            };
            RoomLobby::new(transport, setup, room)
        };
        let mut lobbies: Vec<_> = (0..count).map(|p| Some(lobby(p))).collect();
        let mut sides: Vec<Option<_>> = lobbies.iter().map(|_| None).collect();
        let mut finals = vec![Vec::new(); count];
        let mut used = vec![0; count];
        let mut script = ScriptedInputs::new(3, count);
        let script: Vec<_> = (0..ticks).map(|_| script.next_tick()).collect();
        // Before they meet, as they don't wait long for an answer.
        let mut worlds: Vec<_> = (0..count).map(|p| Some(load(p))).collect();
        let start = Instant::now();
        loop {
            // The last one leaves in the middle of it.
            let players = match used[0] < ticks / 2 {
                true => count,
                false => count - 1,
            };
            if players < count {
                sides[players] = None;
            }
            for p in 0..players {
                let Some((session, world)) = &mut sides[p] else {
                    if lobbies[p].as_mut().unwrap().poll().unwrap() {
                        let mut world = worlds[p].take().unwrap();
                        let lobby = lobbies[p].take().unwrap();
                        let session = lobby.start(&mut world, SessionConfig::default());
                        sides[p] = Some((session, world));
                    }
                    continue;
                };
                let input = script.get(used[p]).map_or_else(Default::default, |t| t[p]);
                let stepped = session.advance(world, input) == Progress::Stepped;
                used[p] += usize::from(stepped);
                finals[p].extend(session.take_final_ticks().iter().map(|t| t.checksum));
                for event in session.take_events() {
                    assert!(!matches!(event, Event::Desync { .. }), "{event:?}");
                    println!("player {p}, tick {}: {event:?}", used[p]);
                }
            }
            if used[..count - 1].iter().all(|&used| used >= ticks) {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(160), "{used:?}");
        }
        let (of_last, others) = finals.split_last().unwrap();
        let same = others.iter().map(Vec::len).min().unwrap();
        assert!(same + 60 > ticks);
        for other in others {
            assert_eq!(finals[0][..same], other[..same]);
        }
        assert_eq!(finals[0][..of_last.len()], of_last[..]);
        let (session, world) = sides[0].as_ref().unwrap();
        let state = world.quest.as_ref().unwrap();
        println!(
            "{same} ticks are the same, {} for the last; {:?}, {} s left, {:?}",
            of_last.len(),
            session.stats(),
            state.seconds_left(),
            state.outcome(),
        );
        for fighter in &world.fighters {
            let away = if fighter.is_away() { ", away" } else { "" };
            println!("{}: {} health{away}", fighter.name, fighter.health);
        }
    }

    /// A created character with the skills and Super Souls of the cast, with the
    /// real game files. Run it with `TOKI_CPK`, `TOKI_CREATED` (an `.excac` file)
    /// and `--ignored`. `TOKI_CAST` can name others, such as `VGT,BRL`.
    #[test]
    #[ignore = "needs the game files"]
    fn unrestricted_characters_fight_with_the_real_files() {
        use crate::{set_up_battle, stage_loader};
        use std::path::Path;
        use toki_formats::excac::Character;

        let env = |name: &str| std::env::var(name);
        let cpk = env("TOKI_CPK").expect("TOKI_CPK names data.cpk");
        let cpk = Path::new(&cpk);
        let select = stage_loader::load_select_from_cpk(cpk).unwrap();
        let catalog = select.catalog.expect("the files for created characters");
        let file = env("TOKI_CREATED").expect("TOKI_CREATED names a file");
        let own = Character::parse(&std::fs::read(file).unwrap()).unwrap();
        let cast = env("TOKI_CAST").unwrap_or_else(|_| "GOK,VGT,BRL,FRZ".to_owned());
        for code in cast.split(',') {
            let mut fighters = select.roster.cast_fighters();
            let model = fighters
                .find(|f| f.code == code)
                .expect("on the select screen");
            let mut character = own.clone();
            character.presets[0].skills = model.others.ids.unwrap();
            // The ki blast of a created character is its own.
            character.presets[0].skills[7] = own.presets[0].skills[7];
            character.presets[0].super_soul = model.super_soul;
            let kept = catalog.allowed(&character, true);
            assert_eq!(kept.presets[0].skills, character.presets[0].skills);
            assert_eq!(kept.presets[0].super_soul, model.super_soul);
            assert_eq!(catalog.rules.check(&kept, 0, true), Ok(()), "{code}");
            // Some of them only have what others can have too.
            let restricted = catalog.rules.check(&kept, 0, false);

            let pair = [Fighter::created(Arc::new(kept), 0), model.clone()];
            let teams = vec![1, 1];
            let bundle =
                stage_loader::load_battle_from_cpk(cpk, "BFten", &pair, teams, None, None).unwrap();
            let mut world = BattleWorld::new_training_arena();
            set_up_battle(&mut world, &bundle, 0);
            let mut script = ScriptedInputs::new(1, 2);
            for _ in 0..1200 {
                world.fighters[0].ki = world.fighters[0].max_ki;
                world.advance(&script.next_tick());
            }
            let fighter = &world.fighters[1];
            println!(
                "{code}: {} of {} left; with restrictions {restricted:?}",
                fighter.health, fighter.max_health
            );
        }
    }
}

//! Battles of more than two players, over a link that loses packets, and rooms
//! with a matchmaking server and real UDP on this machine.
#![cfg(not(target_arch = "wasm32"))]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use toki_matchmaker::socket;
use toki_net::{
    Chosen, Controls, Event, Filter, FinalTick, Leavers, ListedRoom, MatchSetup, Party, Pass,
    Phase, Progress, Room, RoomLobby, RoomMatch, RoomSearch, RoomSession, RoomSettings,
    RoomTransport, SessionConfig, Stage, StageSelection, Status,
};
use toki_sim::scenario::{ScriptedInputs, demo_world};
use toki_sim::{BattleWorld, Departure, EmRandom, PlayerInput, Simulation, Team};

/// All packets on their way: how long, from whom and to whom.
#[derive(Default)]
struct Air {
    packets: Vec<(u32, usize, usize, Vec<u8>)>,
    /// Whose cable is cut.
    is_cut: [bool; 6],
    /// From whom to whom nothing gets through.
    blocked: Vec<(usize, usize)>,
    /// Which guests have direct ways to each other.
    direct: Vec<(usize, usize)>,
    /// How much longer packets take from and to this player.
    far: Option<(usize, u32)>,
}

/// One end of a link that delays, reorders and loses packets.
struct Lossy {
    own: usize,
    host: usize,
    air: Rc<RefCell<Air>>,
    rng: EmRandom,
}

impl RoomTransport for Lossy {
    fn send(&mut self, to: usize, packet: &[u8]) {
        assert!(packet.len() < 1190, "{} bytes", packet.len());
        let air = &mut *self.air.borrow_mut();
        assert!(self.own == self.host || to == self.host || air.reaches(self.own, to));
        let is_blocked = air.is_cut[self.own] || air.blocked.contains(&(self.own, to));
        if !self.rng.next_u32().is_multiple_of(6) && !is_blocked {
            let mut late = 1 + self.rng.next_u32() % 4;
            if let Some((_, by)) = air.far.filter(|(p, _)| [self.own, to].contains(p)) {
                late += by;
            }
            air.packets.push((late, self.own, to, packet.to_vec()));
        }
    }

    fn receive(&mut self) -> Vec<(usize, Vec<u8>)> {
        let air = &mut *self.air.borrow_mut();
        let is_cut = air.is_cut[self.own];
        let mut arrived = Vec::new();
        air.packets.retain_mut(|(late, from, to, packet)| {
            if *to != self.own {
                return true;
            }
            *late -= 1;
            if *late == 0 && !is_cut {
                arrived.push((*from, std::mem::take(packet)));
            }
            *late > 0
        });
        arrived
    }

    fn reaches(&self, to: usize) -> bool {
        self.own != self.host && self.air.borrow().reaches(self.own, to)
    }
}

impl Air {
    fn reaches(&self, a: usize, b: usize) -> bool {
        self.direct.contains(&(a.min(b), a.max(b)))
    }
}

struct Side {
    session: RoomSession,
    world: BattleWorld,
    used: usize,
    finals: Vec<FinalTick>,
    events: Vec<Event>,
}

const HOST: usize = 2;
const TEAMS: [Team; 4] = [Team::Alpha, Team::Alpha, Team::Beta, Team::Gamma];

fn world() -> BattleWorld {
    let mut world = BattleWorld::new_battle(&TEAMS);
    world.arena_radius = 60.0;
    world
}

fn begin(departure: Departure) -> (Vec<Side>, Rc<RefCell<Air>>) {
    begin_in(world, TEAMS.len(), HOST, departure)
}

fn begin_in(
    world: fn() -> BattleWorld,
    players: usize,
    host: usize,
    departure: Departure,
) -> (Vec<Side>, Rc<RefCell<Air>>) {
    let air = Rc::new(RefCell::new(Air::default()));
    let lobby = |player: usize| {
        let setup = MatchSetup {
            player,
            stage: "BFten".to_owned(),
            controls: Controls::default(),
            seed_share: 10 + player as u32,
        };
        let transport = Lossy {
            own: player,
            host,
            air: air.clone(),
            rng: EmRandom::new(player as u32),
        };
        let room = RoomMatch {
            players,
            host,
            departure,
        };
        RoomLobby::new(transport, setup, room)
    };
    let mut lobbies: Vec<_> = (0..players).map(|p| Some(lobby(p))).collect();
    let mut sides: Vec<Option<Side>> = lobbies.iter().map(|_| None).collect();
    let config = SessionConfig {
        disconnect_after: Duration::from_millis(300),
        ..SessionConfig::default()
    };
    let start = Instant::now();
    while sides.iter().any(Option::is_none) {
        for (lobby, side) in lobbies.iter_mut().zip(&mut sides) {
            if let Some(side) = side {
                side.go_on(usize::MAX, |_| PlayerInput::default());
            } else if lobby.as_mut().unwrap().poll().unwrap() {
                let mut world = world();
                let session = lobby.take().unwrap().start(&mut world, config);
                *side = Some(Side {
                    session,
                    world,
                    used: 0,
                    finals: Vec::new(),
                    events: Vec::new(),
                });
            }
        }
        assert!(start.elapsed() < Duration::from_secs(20), "they never met");
        std::thread::sleep(Duration::from_millis(1));
    }
    let sides = sides.into_iter().map(Option::unwrap).collect();
    (sides, air)
}

impl Side {
    /// Tries once to go on, up to this many ticks.
    fn go_on(&mut self, until: usize, input: impl Fn(usize) -> PlayerInput) {
        if self.used < until {
            let stepped = self.session.advance(&mut self.world, input(self.used));
            self.used += usize::from(stepped == Progress::Stepped);
        }
        self.finals.extend(self.session.take_final_ticks());
        self.events.extend(self.session.take_events());
    }
}

/// Whoever is done first plays on without pressing anything. Without their
/// packets, the others would take them for gone.
fn scripted(script: &[Vec<PlayerInput>], tick: usize, player: usize) -> PlayerInput {
    script
        .get(tick)
        .map_or_else(PlayerInput::default, |inputs| inputs[player])
}

/// Plays until everybody in `who` is this far.
fn play(sides: &mut [Side], who: &[usize], until: usize) {
    let mut script = ScriptedInputs::new(3, TEAMS.len());
    let script: Vec<_> = (0..until).map(|_| script.next_tick()).collect();
    let start = Instant::now();
    while who.iter().any(|&p| sides[p].used < until) {
        for &p in who {
            sides[p].go_on(usize::MAX, |tick| scripted(&script, tick, p));
        }
        assert!(start.elapsed() < Duration::from_secs(30), "it got stuck");
        std::thread::sleep(Duration::from_micros(300));
    }
}

/// Every machine has seen the same, and what a recording holds leads there too.
fn assert_same(sides: &[Side], who: &[usize], at_least: usize) {
    assert_same_in(world, sides, who, at_least);
}

fn assert_same_in(world: fn() -> BattleWorld, sides: &[Side], who: &[usize], at_least: usize) {
    let first = &sides[who[0]].finals;
    for &p in who {
        let finals = &sides[p].finals;
        let count = finals.len().min(first.len());
        assert!(count >= at_least, "player {p}: {count} ticks");
        let differs = (0..count).find(|&i| finals[i] != first[i]);
        if let Some(i) = differs {
            panic!("player {p}: {:?} and {:?} at {i}", finals[i], first[i]);
        }
        let is_desync = |e: &Event| matches!(e, Event::Desync { .. });
        assert!(!sides[p].events.iter().any(is_desync));
    }
    let mut again = world();
    sides[who[0]].session.setup().apply(&mut again);
    for (i, tick) in first.iter().enumerate() {
        again.advance(&tick.inputs);
        assert_eq!(again.checksum(), tick.checksum, "tick {i}");
    }
}

#[test]
fn four_players_see_the_same_battle() {
    let (mut sides, _) = begin(Departure::Remove);
    play(&mut sides, &[0, 1, 2, 3], 900);
    assert_same(&sides, &[0, 1, 2, 3], 850);
    for side in &sides {
        let stats = side.session.stats();
        assert!(stats.rollbacks > 20 && stats.deepest <= 8, "{stats:?}");
        assert!(side.session.ping().is_some());
        assert_eq!(side.events, []);
    }
}

/// Between the guests of [`begin`].
const ALL_WAYS: [(usize, usize); 3] = [(0, 1), (0, 3), (1, 3)];

#[test]
fn direct_ways_change_nothing_but_the_time() {
    let guests_replayed = |direct: &[(usize, usize)]| {
        let (mut sides, air) = begin(Departure::Remove);
        air.borrow_mut().direct = direct.to_vec();
        // Packets of the guests take twice as long through this host.
        air.borrow_mut().far = Some((HOST, 2));
        let mut script = ScriptedInputs::new(3, TEAMS.len());
        let script: Vec<_> = (0..600).map(|_| script.next_tick()).collect();
        let start = Instant::now();
        while sides.iter().any(|s| s.used < script.len()) {
            for (p, side) in sides.iter_mut().enumerate() {
                // The host stands still, so only the guests are guessed wrong.
                side.go_on(usize::MAX, |tick| match p {
                    HOST => PlayerInput::default(),
                    _ => scripted(&script, tick, p),
                });
            }
            // Some ways fail in the middle, and come back.
            if direct.len() == 2 {
                let is_up = sides[0].used / 100 % 2 == 0;
                air.borrow_mut().direct = direct[..1 + usize::from(is_up)].to_vec();
            }
            assert!(start.elapsed() < Duration::from_secs(30), "it got stuck");
            std::thread::sleep(Duration::from_micros(300));
        }
        // Before the comparison, which would only show what came of it.
        for (p, side) in sides.iter().enumerate() {
            assert_eq!(side.events, [], "player {p}, {} ticks", side.used);
        }
        assert_same(&sides, &[0, 1, 2, 3], 550);
        let guests = [0, 1, 3].map(|p| sides[p].session.stats().resimulated);
        guests.iter().sum::<u64>()
    };
    let star = guests_replayed(&[]);
    let some = guests_replayed(&ALL_WAYS[..2]);
    let mesh = guests_replayed(&ALL_WAYS);
    println!("ticks played again: {star}, {some}, {mesh}");
    assert!(mesh * 4 < star * 3, "{star} {mesh}");
    assert!(some < star, "{star} {some}");
}

/// The guests have inputs of the one who leaves that the host never got.
#[test]
fn the_host_decides_when_somebody_left() {
    let (mut sides, air) = begin(Departure::Remove);
    air.borrow_mut().direct = ALL_WAYS.to_vec();
    play(&mut sides, &[0, 1, 2, 3], 300);
    air.borrow_mut().blocked = vec![(1, HOST)];
    let start = Instant::now();
    while !sides[HOST].events.contains(&Event::PlayerLeft(1)) {
        for side in &mut sides {
            side.go_on(usize::MAX, |_| PlayerInput::default());
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
    let used = [0, 2, 3].map(|p| sides[p].used).into_iter().max();
    play(&mut sides, &[0, 2, 3], used.unwrap().max(600) + 200);
    assert_same(&sides, &[0, 2, 3], 700);
    for p in [0, 3] {
        assert!(sides[p].world.fighters[1].is_away());
        // Further than any wrong guess goes, because they took back inputs.
        let stats = sides[p].session.stats();
        assert!(stats.deepest > 8, "{stats:?}");
    }
}

#[test]
fn the_others_go_on_when_somebody_drops_out() {
    for goes_quietly in [true, false] {
        let left = 1;
        // Only to stand in the place of the one who left.
        let other = begin(Departure::Remove).0.remove(left);
        let (mut sides, air) = begin(Departure::Remove);
        play(&mut sides, &[0, 1, 2, 3], 400);
        if goes_quietly {
            // The last packets reach some and others not.
            air.borrow_mut().is_cut[left] = true;
        } else {
            drop(std::mem::replace(&mut sides[left], other));
        }
        play(&mut sides, &[0, 2, 3], 900);
        assert_same(&sides, &[0, 2, 3], 850);
        for p in [0, 2, 3] {
            let side = &sides[p];
            assert!(side.world.fighters[left].is_away());
            assert!(!side.world.is_over());
            let has_left = |e: &Event| *e == Event::PlayerLeft(left);
            assert!(side.events.iter().any(has_left), "{:?}", side.events);
        }
        if goes_quietly {
            // Back again, they learn that it is too late.
            air.borrow_mut().is_cut[left] = false;
            let start = Instant::now();
            while !sides[left].events.contains(&Event::Disconnected) {
                sides
                    .iter_mut()
                    .for_each(|s| s.go_on(usize::MAX, |_| PlayerInput::default()));
                assert!(start.elapsed() < Duration::from_secs(5));
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

#[test]
fn without_the_host_the_way_to_the_others_is_gone() {
    let (mut sides, _) = begin(Departure::Remove);
    play(&mut sides, &[0, 1, 2, 3], 200);
    drop(sides.remove(HOST));
    let start = Instant::now();
    while sides
        .iter()
        .any(|s| !s.events.contains(&Event::Disconnected))
    {
        sides
            .iter_mut()
            .for_each(|s| s.go_on(usize::MAX, |_| PlayerInput::default()));
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn whoever_leaves_before_the_battle_is_not_waited_for() {
    let air = Rc::new(RefCell::new(Air::default()));
    let mut lobbies: Vec<_> = (0..3)
        .map(|player| {
            let setup = MatchSetup {
                player,
                stage: "BFten".to_owned(),
                controls: Controls::default(),
                seed_share: 1,
            };
            let transport = Lossy {
                own: player,
                host: 0,
                air: air.clone(),
                rng: EmRandom::new(player as u32),
            };
            let room = RoomMatch {
                players: 3,
                host: 0,
                departure: Departure::Remove,
            };
            RoomLobby::new(transport, setup, room)
        })
        .collect();
    drop(lobbies.pop());
    for _ in 0..50 {
        assert!(lobbies.iter_mut().all(|l| !l.poll().unwrap()));
        std::thread::sleep(Duration::from_millis(1));
    }
    lobbies[0].drop_player(2);
    let mut worlds = [(); 2].map(|()| demo_world(false));
    let start = Instant::now();
    while !lobbies[0].poll().unwrap() {
        assert!(start.elapsed() < Duration::from_secs(5));
        lobbies[1].poll().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut host = lobbies
        .remove(0)
        .start(&mut worlds[0], SessionConfig::default());
    while !lobbies[0].poll().unwrap() {
        host.advance(&mut worlds[0], PlayerInput::default());
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(1));
    }
    let mut guest = lobbies
        .remove(0)
        .start(&mut worlds[1], SessionConfig::default());
    let mut ticks = [0; 2];
    while ticks.iter().any(|&t| t < 100) {
        for (i, session) in [&mut host, &mut guest].into_iter().enumerate() {
            let stepped = session.advance(&mut worlds[i], PlayerInput::default());
            ticks[i] += usize::from(stepped == Progress::Stepped);
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn server() -> String {
    let socket = socket::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let place = socket.local_addr().unwrap().to_string();
    std::thread::spawn(move || toki_matchmaker::serve(&[socket]));
    place
}

fn wait<T>(parties: &mut [Party], mut done: impl FnMut(&mut [Party]) -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        for party in &mut *parties {
            assert!(party.update(), "{:?}", party.status());
        }
        if let Some(done) = done(parties) {
            return done;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "it got stuck");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn room(settings: RoomSettings) -> Room {
    Room {
        secret: 1,
        name: "Ann".to_owned(),
        settings,
        key: 9,
        code: 77,
        members: 1,
        open: 0,
        reserved: 0,
        is_busy: false,
    }
}

const BUILD: u64 = 5;

/// The room, as somebody with this pass finds it.
fn find(server: &str, parties: &mut [Party], pass: Pass) -> ListedRoom {
    let filter = Filter {
        pass,
        ..Filter::default()
    };
    let mut list = RoomSearch::new(server, BUILD, filter).unwrap();
    wait(parties, |_| {
        list.update();
        list.rooms()?.rooms.first().cloned()
    })
}

fn names(party: &Party) -> Vec<(String, u8)> {
    let state = party.state();
    let members = state.iter().flat_map(|s| s.members.iter().flatten());
    members.map(|m| (m.name.clone(), m.team)).collect()
}

fn chosen(character: &str, stage: &str) -> Chosen {
    Chosen {
        character: character.to_owned(),
        costume: 1,
        preset: 2,
        skills: Some([1000; 9]),
        super_soul: Some(30),
        created: Some(vec![9; 580]),
        stage: stage.to_owned(),
        seed_share: 4,
    }
}

/// A battle over the ways of the room.
fn fight(all: &mut [Party], fights: &[toki_net::Selected]) {
    let world = || BattleWorld::new_battle(&[Team::Alpha, Team::Alpha, Team::Beta]);
    let mut lobbies: Vec<_> = (all.iter().zip(fights))
        .map(|(party, fight)| {
            let setup = MatchSetup {
                player: fight.player,
                stage: fight.stage().to_owned(),
                controls: Controls::default(),
                seed_share: fight.seed,
            };
            Some(RoomLobby::new(party.transport(), setup, fight.room))
        })
        .collect();
    let mut sides: Vec<Option<Side>> = lobbies.iter().map(|_| None).collect();
    let mut script = ScriptedInputs::new(5, 3);
    let script: Vec<_> = (0..300).map(|_| script.next_tick()).collect();
    wait(all, |_| {
        for (p, side) in sides.iter_mut().enumerate() {
            if let Some(side) = side {
                side.go_on(usize::MAX, |tick| scripted(&script, tick, p));
            } else if lobbies[p].as_mut().unwrap().poll().unwrap() {
                let mut world = world();
                let lobby = lobbies[p].take().unwrap();
                *side = Some(Side {
                    session: lobby.start(&mut world, SessionConfig::default()),
                    world,
                    used: 0,
                    finals: Vec::new(),
                    events: Vec::new(),
                });
            }
        }
        let is_done = |s: &Option<Side>| s.as_ref().is_some_and(|s| s.finals.len() >= 290);
        sides.iter().all(is_done).then_some(())
    });
    let sides: Vec<_> = sides.into_iter().flatten().collect();
    assert_same_in(world, &sides, &[0, 1, 2], 290);
}

const INVITED: Pass = Pass { key: 0, code: 77 };
const PASSWORD: Pass = Pass { key: 9, code: 0 };

#[test]
fn a_room_fills_plays_and_goes_on() {
    let server = server();
    let settings = RoomSettings {
        teams: [2, 1, 1, 0, 0, 0],
        reserved: 1,
        leavers: Leavers::Cpu,
        ..RoomSettings::default()
    };
    let mut all = vec![Party::host(&server, BUILD, room(settings)).unwrap()];
    let found = find(&server, &mut all, INVITED);
    assert_eq!((found.members, found.settings), (1, settings));
    let enter = |all: &mut Vec<Party>, pass, name: &str| {
        let guest = Party::join(&server, BUILD, found.id, pass, name).unwrap();
        all.push(guest);
        let count = all.len();
        wait(all, |all| {
            (all.iter().all(|p| names(p).len() == count)).then_some(())
        });
    };
    // The one who was invited takes the place that is kept, so two others fit.
    enter(&mut all, INVITED, "Ben");
    enter(&mut all, PASSWORD, "Cem");
    // The smallest team first.
    let expected = [("Ann", 0), ("Ben", 1), ("Cem", 2)].map(|(n, t)| (n.to_owned(), t));
    assert!(all.iter().all(|p| names(p) == expected));
    assert_eq!(all.iter().map(Party::place).collect::<Vec<_>>(), [0, 1, 2]);

    // Everybody chooses their team. There is one place left, in the first.
    all[2].choose_team(1);
    for _ in 0..200 {
        wait(&mut all, |_| Some(()));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(names(&all[2])[2].1, 2, "the team is full");
    all[1].choose_team(0);
    wait(&mut all, |all| (names(&all[2])[1].1 == 0).then_some(()));

    // All three have to be ready.
    all[0].set_ready(true);
    all[2].set_ready(true);
    wait(&mut all, |all| {
        let state = all[1].state()?;
        let ready: Vec<_> = state.members.iter().flatten().map(|m| m.is_ready).collect();
        (ready == [true, false, true]).then_some(())
    });
    assert!(all.iter().all(|p| p.stage() == Stage::Room));
    all[1].set_ready(true);
    wait(&mut all, |all| {
        let is_on = |p: &Party| matches!(p.stage(), Stage::Select { .. });
        all.iter().all(is_on).then_some(())
    });
    // Only the host's stage counts.
    let picks = all
        .iter()
        .map(|p| p.stage() == Stage::Select { picks_stage: true });
    assert_eq!(picks.collect::<Vec<_>>(), [true, false, false]);
    // Nobody comes in now.
    let mut late = Party::join(&server, BUILD, found.id, INVITED, "Dan").unwrap();
    wait(&mut all, |_| (!late.update()).then_some(()));
    assert_eq!(late.status(), Status::RoomBusy);

    let codes = ["GOK", "VGT", "PIC"];
    for (party, code) in all.iter_mut().zip(codes) {
        party.choose(chosen(code, "BFten"));
    }
    let fights = wait(&mut all, |all| {
        let fights = all.iter().map(|p| match p.stage() {
            Stage::Fight(selected) => Some(*selected),
            _ => None,
        });
        fights.collect::<Option<Vec<_>>>()
    });
    for (player, fight) in fights.iter().enumerate() {
        // Without the empty place.
        assert_eq!((fight.player, &fight.teams[..]), (player, &[2, 1][..]));
        assert_eq!(
            (&fight.chosen, fight.seed),
            (&fights[0].chosen, fights[0].seed)
        );
        assert_eq!((fight.stage(), fight.room.host), ("BFten", 0));
        assert_eq!(fight.room.departure, Departure::Cpu);
    }
    assert_eq!(fights[0].chosen[2].character, "PIC");

    // The packets go through the host.
    let mut ways: Vec<_> = all.iter().map(Party::transport).collect();
    ways[1].send(0, b"to the host");
    ways[0].send(2, b"to a guest");
    let mut got = Vec::new();
    wait(&mut all, |_| {
        got.extend(ways[0].receive());
        got.extend(ways[2].receive());
        (got.len() == 2).then_some(())
    });
    got.sort();
    assert_eq!(
        got,
        [(0, b"to a guest".to_vec()), (1, b"to the host".to_vec())]
    );
    // The host has introduced the guests to each other.
    wait(&mut all, |_| {
        (ways[1].reaches(2) && ways[2].reaches(1)).then_some(())
    });
    assert!(!ways[0].reaches(1) && !ways[1].reaches(0));
    ways[1].send(2, b"directly");
    let got = wait(&mut all, |_| {
        assert_eq!(ways[0].receive(), []);
        ways[2].receive().pop()
    });
    assert_eq!(got, (1, b"directly".to_vec()));
    fight(&mut all, &fights);

    // One leaves, and the others know who.
    drop(all.pop());
    let missing = wait(&mut all, |all| {
        let missing = all[0].missing();
        (!missing.is_empty()).then_some(missing)
    });
    assert_eq!(missing, [2]);
    // The guest is back first.
    all[1].go_back();
    all[1].set_ready(true);
    wait(&mut all, |all| {
        assert!(
            !all[0].state().unwrap().members[1]
                .as_ref()
                .unwrap()
                .is_ready
        );
        matches!(all[1].state()?.phase, Phase::Fighting(_)).then_some(())
    });
    all[0].go_back();
    wait(&mut all, |all| {
        let state = all[1].state()?;
        (state.phase == Phase::Gathering && state.members[1].as_ref()?.is_ready).then_some(())
    });
    // The two are in one team, so there is nothing to fight about.
    all[0].set_ready(true);
    all[1].choose_team(1);
    wait(&mut all, |all| {
        matches!(all[1].stage(), Stage::Select { .. }).then_some(())
    });
    // There is room for another one again, once they are back.
    let mut both = all;
    both[1].go_back();
    drop(both.pop());
    wait(&mut both, |all| {
        (all[0].stage() == Stage::Room).then_some(())
    });
    assert!(both[0].catch_up() || !both[0].is_ready());
}

#[test]
fn kept_places_are_only_for_who_was_invited() {
    let server = server();
    let settings = RoomSettings {
        reserved: 1,
        stage: StageSelection::Random,
        ..RoomSettings::default()
    };
    let mut host = [Party::host(&server, BUILD, room(settings)).unwrap()];
    let id = find(&server, &mut host, INVITED).id;
    let mut other = Party::join(&server, BUILD, id, PASSWORD, "Ben").unwrap();
    wait(&mut host, |_| (!other.update()).then_some(()));
    assert_eq!(other.status(), Status::RoomFull);
    let mut both: Vec<_> = host.into();
    both.push(Party::join(&server, BUILD, id, INVITED, "Cem").unwrap());
    wait(&mut both, |all| {
        all.iter().all(|p| names(p).len() == 2).then_some(())
    });
    // The host sends somebody away, and then closes the room.
    for party in &mut both {
        party.set_ready(true);
    }
    wait(&mut both, |all| {
        let picks = Stage::Select { picks_stage: true };
        all.iter().all(|p| p.stage() == picks).then_some(())
    });
    both[0].send_away(1);
    let mut guest = both.pop().unwrap();
    wait(&mut both, |_| (!guest.update()).then_some(()));
    assert_eq!(guest.status(), Status::RoomGone);
    assert_eq!(both[0].stage(), Stage::Room);
}

/// Three players against one enemy that a computer would play. Two more join
/// with a scene. The quest is over when nobody of the players stands any more.
fn quest_world() -> BattleWorld {
    use toki_formats::event_motions::EventScene;
    use toki_formats::quest::{Args, Command, EndRule, Event, Script, cast_kind, side};
    use toki_sim::SpawnTransform;

    use toki_sim::quest::{PlannedCast, QuestPlan};

    let command = |kind, args: &[i32]| Command {
        kind,
        args: Args(args.iter().map(|v| *v as u32).collect()),
    };
    let after = |seconds: f32| command(4, &[seconds.to_bits() as i32]);
    let event = |id, conditions, actions| Event {
        id,
        conditions,
        actions,
    };
    let mut script = Script::default();
    let begin = vec![command(20, &[]), command(21, &[]), command(23, &[1])];
    script
        .states
        .insert(0, vec![event(0, vec![after(0.5)], begin)]);
    let join = vec![command(44, &[8, 6, 4, -1, 24, 1])];
    script
        .states
        .insert(1, vec![event(0, vec![after(2.0)], join)]);
    let cast = |id, fighter, side, is_on| PlannedCast {
        id,
        fighter,
        kind: match side {
            side::ALLIES => cast_kind::PLAYER,
            _ => cast_kind::CPU,
        },
        side,
        is_on,
        leaves_after: 60,
        is_strong: false,
        level: 5,
    };
    let point = SpawnTransform {
        position: glam::Vec3::new(0.0, 0.0, -5.0),
        forward: glam::Vec3::Z,
    };
    let scene = EventScene {
        frames: 125,
        ..Default::default()
    };
    let plan = QuestPlan {
        scripts: vec![script],
        casts: vec![
            cast(0, Some(0), side::ALLIES, true),
            cast(1, Some(1), side::ALLIES, true),
            cast(2, Some(2), side::ALLIES, true),
            cast(3, Some(3), side::ENEMIES, true),
            cast(6, Some(4), side::ENEMIES, false),
            cast(8, Some(5), side::ENEMIES, false),
        ],
        lose: vec![EndRule {
            kind: 1,
            compare: 3,
            cast: 0,
        }],
        time_limit: 60 * 900,
        attackers: 1,
        points: [(4, point)].into(),
        talks: Vec::new(),
        scenes: [(14, scene)].into(),
        is_level_synced: false,
        is_uninterrupted: false,
    };
    use Team::{Alpha, Beta};
    let mut world = BattleWorld::new_battle(&[Alpha, Alpha, Alpha, Beta, Beta, Beta]);
    world.arena_radius = 60.0;
    world.begin_quest(std::sync::Arc::new(plan));
    world
}

/// The computer's fighters come after those of the players, who know nothing
/// of them.
#[test]
fn players_go_through_a_quest_together() {
    let (mut sides, _) = begin_in(quest_world, 3, 0, Departure::Remove);
    play(&mut sides, &[0, 1, 2], 900);
    assert_same_in(quest_world, &sides, &[0, 1, 2], 850);
    for side in &sides {
        let world = &side.world;
        assert!(world.demo.is_none() && !world.is_decided());
        assert!((0..6).all(|i| !world.fighters[i].is_away()));
        let stats = side.session.stats();
        assert!(stats.rollbacks > 5, "{stats:?}");
        assert!(!side.events.contains(&Event::Disconnected));
    }
    // The guests leave one by one, and the host goes on, with the same enemies.
    drop(sides.pop());
    play(&mut sides, &[0, 1], 1100);
    assert_same_in(quest_world, &sides, &[0, 1], 1050);
    drop(sides.pop());
    play(&mut sides, &[0], 1300);
    let world = &sides[0].world;
    assert!(world.fighters[1].is_away() && world.fighters[2].is_away());
    assert!(!world.is_decided());
    assert_same_in(quest_world, &sides, &[0], 1200);
    // Without that one, it is lost.
    let mut world = world.clone();
    for _ in 0..200 {
        world.advance(&[PlayerInput::departed(Departure::Remove)]);
    }
    assert!(world.is_over());
}

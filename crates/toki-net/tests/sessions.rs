//! Two sessions in one process, over a link that delays and drops packets.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use toki_net::{
    Controls, Event, FinalTick, Lobby, MatchSetup, Progress, Session, SessionConfig, SetupError,
    Transport, UdpTransport,
};
use toki_sim::demo::{Ending, Step};
use toki_sim::math::radians_to_bam16;
use toki_sim::pad::{Action, Binding, ButtonMap, PadLayout};
use toki_sim::scenario::{ScriptedInputs, demo_brawl, demo_world};
use toki_sim::{
    BattleWorld, EmRandom, FlickAssist, Homebrew, PlayerInput, Simulation, pad_buttons,
};

/// Packets on their way in one direction, with the poll they arrive on.
type Wire = Rc<RefCell<VecDeque<(u32, Vec<u8>)>>>;

/// One end of an in-memory link. Time is counted in this end's polls, about
/// one per tick, so a run does not depend on the machine's speed.
struct Lossy {
    out: Wire,
    inbox: Wire,
    /// Polls a packet takes, plus up to `jitter` more (which reorders them).
    latency: u32,
    jitter: u32,
    loss_percent: u32,
    rng: EmRandom,
    cut: Rc<RefCell<bool>>,
}

impl Transport for Lossy {
    fn send(&mut self, packet: &[u8]) {
        if *self.cut.borrow() || self.rng.next_u32() % 100 < self.loss_percent {
            return;
        }
        let late = self.rng.next_u32() % (self.jitter + 1);
        self.out
            .borrow_mut()
            .push_back((self.latency + late, packet.to_vec()));
    }

    fn receive(&mut self) -> Vec<Vec<u8>> {
        let mut arrived = Vec::new();
        self.inbox.borrow_mut().retain_mut(|(left, packet)| {
            if *left == 0 {
                arrived.push(std::mem::take(packet));
                return false;
            }
            *left -= 1;
            true
        });
        arrived
    }
}

struct Net {
    latency: u32,
    jitter: u32,
    loss_percent: u32,
}

const PERFECT: Net = Net {
    latency: 0,
    jitter: 0,
    loss_percent: 0,
};

/// Both ends, and the switch that cuts the cable.
fn link(net: Net) -> ([Lossy; 2], Rc<RefCell<bool>>) {
    let wires = [Wire::default(), Wire::default()];
    let cut = Rc::new(RefCell::new(false));
    let end = |i: usize| Lossy {
        out: Rc::clone(&wires[i]),
        inbox: Rc::clone(&wires[1 - i]),
        latency: net.latency,
        jitter: net.jitter,
        loss_percent: net.loss_percent,
        rng: EmRandom::new(100 + i as u32),
        cut: Rc::clone(&cut),
    };
    ([end(0), end(1)], cut)
}

fn setup(player: usize) -> MatchSetup {
    MatchSetup {
        player,
        stage: "BFcel".to_owned(),
        controls: Controls::default(),
        seed_share: 0x1234 + player as u32,
    }
}

/// Polls both lobbies until they agree, and starts both sessions.
fn meet(
    mut lobbies: [Lobby; 2],
    worlds: &mut [BattleWorld; 2],
    config: SessionConfig,
) -> [Session; 2] {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        // Not short-circuited: both must keep polling.
        let ready = lobbies.each_mut().map(|l| l.poll().expect("setups agree"));
        if ready == [true, true] {
            break;
        }
        assert!(Instant::now() < deadline, "the lobbies never met");
        std::thread::sleep(Duration::from_millis(1));
    }
    let [a, b] = lobbies;
    let [wa, wb] = worlds;
    [
        a.start(wa, config).expect("session starts"),
        b.start(wb, config).expect("session starts"),
    ]
}

/// Plays until both have used `frames` of their scripted inputs, then lets go
/// of everything until the last prediction is settled. Returns the inputs each
/// session took, in order.
fn play(
    sessions: &mut [Session; 2],
    worlds: &mut [BattleWorld; 2],
    scripts: &[Vec<PlayerInput>; 2],
) -> [Vec<PlayerInput>; 2] {
    play_and_record(sessions, worlds, scripts).0
}

/// [`play`], and the final ticks each session gave.
fn play_and_record(
    sessions: &mut [Session; 2],
    worlds: &mut [BattleWorld; 2],
    scripts: &[Vec<PlayerInput>; 2],
) -> ([Vec<PlayerInput>; 2], [Vec<FinalTick>; 2]) {
    let frames = scripts[0].len();
    // Longer than the input delay plus the deepest rollback.
    let total = frames + 60;
    let mut used = [Vec::new(), Vec::new()];
    let mut finals = [Vec::new(), Vec::new()];
    let deadline = Instant::now() + Duration::from_secs(60);
    while used.iter().any(|u| u.len() < total) {
        assert!(Instant::now() < deadline, "the match got stuck");
        for p in 0..2 {
            if used[p].len() == total {
                // Stay on the line, so the other side gets its last inputs.
                // Its ticks are neutral, so stopping here changes nothing.
                continue;
            }
            let input = scripts[p].get(used[p].len()).copied().unwrap_or_default();
            if sessions[p].advance(&mut worlds[p], input) == Progress::Stepped {
                used[p].push(input);
            }
            finals[p].extend(sessions[p].take_final_ticks());
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    (used, finals)
}

/// What a battle comes to when nobody is ever late: every input lands
/// `delay` ticks after it was given.
fn offline(mut world: BattleWorld, used: &[Vec<PlayerInput>; 2], delay: usize) -> BattleWorld {
    for tick in 0..used[0].len() {
        let inputs = [0, 1].map(|p| match tick.checked_sub(delay) {
            Some(t) => {
                let mut input = used[p][t];
                if (input.stick_x, input.stick_y) == (0, 0) {
                    input.camera_yaw = 0;
                }
                input
            }
            None => PlayerInput::default(),
        });
        world.advance(&inputs);
    }
    world
}

fn scripts(seed: u32, frames: usize) -> [Vec<PlayerInput>; 2] {
    let mut inputs = ScriptedInputs::new(seed, 2);
    let mut out = [Vec::new(), Vec::new()];
    for _ in 0..frames {
        let tick = inputs.next_tick();
        out[0].push(tick[0]);
        out[1].push(tick[1]);
    }
    out
}

/// The world both sides start from, as [`Lobby::start`] leaves it.
fn agreed_world(world: &BattleWorld) -> BattleWorld {
    let mut worlds = [world.clone(), world.clone()];
    let ([a, b], _) = link(PERFECT);
    meet(
        [Lobby::new(a, setup(0)), Lobby::new(b, setup(1))],
        &mut worlds,
        SessionConfig::default(),
    );
    let [world, _] = worlds;
    world
}

fn assert_plays_like_offline(world: BattleWorld, net: Net, delay: usize, seed: u32) {
    let config = SessionConfig {
        input_delay: delay,
        ..Default::default()
    };
    let start = agreed_world(&world);
    let mut worlds = [world.clone(), world];
    let ([a, b], _) = link(net);
    let mut sessions = meet(
        [Lobby::new(a, setup(0)), Lobby::new(b, setup(1))],
        &mut worlds,
        config,
    );
    let (used, finals) = play_and_record(&mut sessions, &mut worlds, &scripts(seed, 900));
    let expected = offline(start.clone(), &used, delay);
    for (p, world) in worlds.iter().enumerate() {
        assert_eq!(world.tick, expected.tick, "player {}", p + 1);
        assert_eq!(world.checksum(), expected.checksum(), "player {}", p + 1);
        // What a recording gets is the whole match but for the last ticks.
        assert_eq!(finals[p].len(), used[p].len() - config.max_rollback);
        let mut again = start.clone();
        for (i, tick) in finals[p].iter().enumerate() {
            again.advance(&tick.inputs);
            assert_eq!(again.checksum(), tick.checksum, "tick {i}");
        }
        assert_eq!(sessions[p].setup().player, p);
        let stats = sessions[p].stats();
        assert!(stats.deepest <= config.max_rollback as u64, "{stats:?}");
        let events = sessions[p].take_events();
        assert!(
            !events.iter().any(|e| matches!(e, Event::Desync { .. })),
            "{events:?}"
        );
    }
    // Together: a player who starts a few ticks behind hardly ever has to
    // guess, and the one ahead takes nearly all the rollbacks.
    let rollbacks: u64 = sessions.iter().map(|s| s.stats().rollbacks).sum();
    assert!(rollbacks > 20, "hardly tested: {rollbacks} rollbacks");
}

#[test]
fn late_inputs_change_nothing() {
    let net = Net {
        latency: 5,
        ..PERFECT
    };
    assert_plays_like_offline(demo_world(true), net, 2, 1);
}

#[test]
fn a_bad_connection_changes_nothing() {
    let net = Net {
        latency: 3,
        jitter: 4,
        loss_percent: 20,
    };
    assert_plays_like_offline(demo_brawl(), net, 1, 2);
}

/// The clock of the battle stands still at times after a KO, but the match goes
/// on, and late inputs still take it back.
#[test]
fn a_match_ends_the_same_way_on_both_sides() {
    let mut world = demo_brawl();
    for fighter in &mut world.fighters {
        fighter.health = fighter.max_health * 0.01;
    }
    let mut alone = world.clone();
    alone.begin_demo(Ending::Online);
    let mut inputs = ScriptedInputs::new(2, 2);
    for _ in 0..900 {
        alone.advance(&inputs.next_tick());
    }
    assert!(alone.demo.as_ref().unwrap().step() > Step::Ko);
    let net = Net {
        latency: 3,
        jitter: 4,
        loss_percent: 20,
    };
    assert_plays_like_offline(world, net, 1, 2);
}

/// A state difference too small to see is reported, by both sides.
#[test]
fn desync_is_detected() {
    let mut worlds = [demo_world(false), demo_world(false)];
    let x = &mut worlds[1].fighters[0].position.x;
    *x = f32::from_bits(x.to_bits() + 1);
    let ([a, b], _) = link(PERFECT);
    let mut sessions = meet(
        [Lobby::new(a, setup(0)), Lobby::new(b, setup(1))],
        &mut worlds,
        SessionConfig::default(),
    );
    play(&mut sessions, &mut worlds, &scripts(3, 60));
    for s in &mut sessions {
        let desyncs = s
            .take_events()
            .into_iter()
            .filter(|e| matches!(e, Event::Desync { .. }))
            .count();
        assert_eq!(desyncs, 1);
    }
}

/// Each player's own layout and assists reach the other machine's sim.
#[test]
fn both_players_keep_their_own_controls() {
    let ([a, b], _) = link(PERFECT);
    let mut theirs = setup(1);
    // Light attack on a button that does nothing by default.
    theirs.controls = Controls {
        layout: PadLayout::new([Binding::held(Action::Light, pad_buttons::EXTRA4)]),
        flick_assist: FlickAssist::Lenient,
        homebrew: Homebrew {
            no_turn_around: true,
            keep_strafing: false,
        },
    };
    let mut worlds = [demo_world(false), demo_world(false)];
    // What player 2's machine set up before the match must not stay on
    // player 1's fighter.
    worlds[1].fighters[0].homebrew.keep_strafing = true;
    let mut sessions = meet(
        [Lobby::new(a, setup(0)), Lobby::new(b, theirs)],
        &mut worlds,
        SessionConfig::default(),
    );
    for w in &worlds {
        assert_eq!(w.fighters[0].homebrew, Homebrew::default());
        assert!(w.fighters[1].homebrew.no_turn_around);
    }
    assert_eq!(worlds[0].checksum(), worlds[1].checksum());
    let press = PlayerInput {
        buttons: pad_buttons::EXTRA4,
        ..Default::default()
    };
    let mut attacked = [false; 2];
    for _ in 0..2000 {
        for p in 0..2 {
            let input = if p == 1 {
                press
            } else {
                PlayerInput::default()
            };
            sessions[p].advance(&mut worlds[p], input);
            attacked[p] |= worlds[p].fighters[1].mob_action.action_id() == 10;
        }
        if attacked == [true, true] {
            return;
        }
        std::thread::sleep(Duration::from_micros(500));
    }
    panic!("player 2's light attack: {attacked:?}");
}

/// Both players flick forward with a heavy attack and then hold the modifier
/// for one. Only player 1's flick is a stamina break.
#[test]
fn players_with_different_stamina_break_options_stay_in_sync() {
    const STAMINA_BREAK: i32 = 30;
    let ([a, b], _) = link(Net {
        latency: 3,
        jitter: 2,
        loss_percent: 10,
    });
    let map = ButtonMap {
        stamina_break_modifier: pad_buttons::RS,
        ..Default::default()
    };
    let setups = [FlickAssist::Original, FlickAssist::Off].map(|flick_assist| Controls {
        layout: map.layout(),
        flick_assist,
        homebrew: Homebrew::default(),
    });
    let [first, second] = setups;
    let mut worlds = [demo_world(false), demo_world(false)];
    let lobbies = [(a, 0, first), (b, 1, second)].map(|(link, player, controls)| {
        Lobby::new(
            link,
            MatchSetup {
                controls,
                ..setup(player)
            },
        )
    });
    let mut sessions = meet(lobbies, &mut worlds, SessionConfig::default());

    // Forward on the stick is toward the opponent.
    let scripts = [0, 1].map(|player| {
        let facing = worlds[0].fighters[player].facing;
        let input = |buttons, stick_y| PlayerInput {
            buttons,
            stick_y,
            camera_yaw: radians_to_bam16(facing.x.atan2(facing.z)),
            ..Default::default()
        };
        let script = (0..400).map(|tick| match tick {
            60..64 => input(pad_buttons::NORTH, 127),
            250..300 => input(pad_buttons::RS, 0),
            300..304 => input(pad_buttons::RS | pad_buttons::NORTH, 0),
            _ => input(0, 0),
        });
        script.collect::<Vec<PlayerInput>>()
    });
    // Whether each player's first and second attack is a stamina break.
    let breaks = |flicks: [FlickAssist; 2]| {
        let mut world = demo_world(false);
        for (fighter, flick) in world.fighters.iter_mut().zip(flicks) {
            fighter.set_controls(Arc::new(map.layout()), flick);
        }
        let mut breaks = [[false; 2]; 2];
        for tick in 0..400 {
            world.advance(&[scripts[0][tick], scripts[1][tick]]);
            for (fighter, breaks) in world.fighters.iter().zip(&mut breaks) {
                breaks[usize::from(tick >= 250)] |= fighter.mob_action.action_id() == STAMINA_BREAK;
            }
        }
        breaks
    };
    assert_eq!(breaks([FlickAssist::Original; 2]), [[true, true]; 2]);
    assert_eq!(
        breaks([FlickAssist::Original, FlickAssist::Off]),
        [[true, true], [false, true]]
    );

    play(&mut sessions, &mut worlds, &scripts);
    assert_eq!(worlds[0].checksum(), worlds[1].checksum());
    for s in &mut sessions {
        let events = s.take_events();
        assert!(!events.iter().any(|e| matches!(e, Event::Desync { .. })));
    }
}

#[test]
fn mismatched_setups_are_refused_on_both_sides() {
    let refusals = |a: MatchSetup, b: MatchSetup| {
        let ([la, lb], _) = link(PERFECT);
        let mut lobbies = [Lobby::new(la, a), Lobby::new(lb, b)];
        let mut errors = [None, None];
        for _ in 0..10 {
            for (lobby, error) in lobbies.iter_mut().zip(&mut errors) {
                match lobby.poll() {
                    Ok(ready) => assert!(!ready),
                    Err(e) => *error = Some(e),
                }
            }
        }
        errors.map(|e| e.expect("both sides hear about it"))
    };
    assert_eq!(
        refusals(setup(0), setup(0)),
        [SetupError::SamePlayer(0), SetupError::SamePlayer(0)]
    );
    let mut other_stage = setup(1);
    other_stage.stage = "BFnmc".to_owned();
    assert!(
        refusals(setup(0), other_stage)
            .iter()
            .all(|e| matches!(e, SetupError::Stage { .. }))
    );
}

#[test]
fn a_player_who_leaves_is_reported() {
    let ([a, b], cut) = link(PERFECT);
    let mut worlds = [demo_world(false), demo_world(false)];
    let mut sessions = meet(
        [Lobby::new(a, setup(0)), Lobby::new(b, setup(1))],
        &mut worlds,
        SessionConfig {
            disconnect_after: Duration::from_millis(500),
            ..Default::default()
        },
    );
    play(&mut sessions, &mut worlds, &scripts(4, 60));
    *cut.borrow_mut() = true;

    let mut events = Vec::new();
    let mut waited = false;
    let start = Instant::now();
    while !events.contains(&Event::Disconnected) {
        assert!(start.elapsed() < Duration::from_secs(5), "{events:?}");
        waited |= sessions[0].advance(&mut worlds[0], PlayerInput::default()) == Progress::Waiting;
        events.extend(sessions[0].take_events());
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(waited, "ran on without the other player");
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Interrupted { .. })),
        "{events:?}"
    );
    // The battle goes on against a fighter who stands still.
    let tick = worlds[0].tick;
    for _ in 0..60 {
        let progress = sessions[0].advance(&mut worlds[0], PlayerInput::default());
        assert_eq!(progress, Progress::Stepped);
    }
    assert!(worlds[0].tick >= tick + 60);
}

/// The real transport, over the loopback device. One side starts late.
#[test]
fn udp_match_on_one_machine() {
    let any = "127.0.0.1:9".parse().unwrap();
    let free_port = || {
        let probe = UdpTransport::new(0, any).expect("a free port");
        probe.local_addr().unwrap().port()
    };
    let ports = [free_port(), free_port()];
    let udp = |p: usize| {
        let peer = ([127, 0, 0, 1], ports[1 - p]).into();
        UdpTransport::new(ports[p], peer).expect("the port is free")
    };
    let mut first = Lobby::new(udp(0), setup(0));
    for _ in 0..5 {
        assert_eq!(first.poll(), Ok(false));
        std::thread::sleep(Duration::from_millis(30));
    }
    let start = agreed_world(&demo_world(false));
    let mut worlds = [demo_world(false), demo_world(false)];
    let config = SessionConfig::default();
    let mut sessions = meet([first, Lobby::new(udp(1), setup(1))], &mut worlds, config);
    let used = play(&mut sessions, &mut worlds, &scripts(5, 300));
    let expected = offline(start, &used, config.input_delay);
    assert_eq!(worlds[0].checksum(), expected.checksum());
    assert_eq!(worlds[1].checksum(), expected.checksum());
}

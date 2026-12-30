//! Two games, a matchmaking server and real UDP on this machine.
#![cfg(not(target_arch = "wasm32"))]

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use toki_matchmaker::socket;
use toki_net::{
    Chosen, Connection, Controls, Filter, Lobby, MatchSetup, Mismatch, Progress, Room, RoomSearch,
    RoomSettings, Search, SessionConfig, Status,
};
use toki_sim::scenario::{ScriptedInputs, demo_world};
use toki_sim::{BattleWorld, Simulation};

/// Starts a server on a free port.
fn server(address: &str) -> std::io::Result<SocketAddr> {
    let socket = socket::bind(address.parse().unwrap())?;
    let place = socket.local_addr()?;
    std::thread::spawn(move || toki_matchmaker::serve(&[socket]));
    Ok(place)
}

fn wait<T>(seconds: u64, mut step: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(done) = step() {
            return done;
        }
        assert!(start.elapsed().as_secs() < seconds, "nothing happened");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Lets two players find each other. Player 1 comes first.
fn meet(server: SocketAddr) -> [Connection; 2] {
    let search = || Search::new(&server.to_string(), 5).unwrap();
    let mut searches = [search(), search()];
    let mut found = [None, None];
    wait(20, || {
        for (search, found) in searches.iter_mut().zip(&mut found) {
            if found.is_none() {
                *found = search.update();
            } else if let Some(connection) = found {
                connection.update();
            }
        }
        found.iter().all(Option::is_some).then_some(())
    });
    let mut found = found.map(Option::unwrap);
    found.sort_by_key(Connection::player);
    assert_eq!(found.each_ref().map(Connection::player), [0, 1]);
    found
}

fn chosen(character: &str, stage: &str, seed_share: u32) -> Chosen {
    Chosen {
        character: character.to_owned(),
        costume: 1,
        preset: 2,
        skills: Some([1000; 9]),
        super_soul: Some(30),
        created: (character == "GOK").then(|| vec![9; 400]),
        stage: stage.to_owned(),
        seed_share,
    }
}

/// Plays a short match over the connections.
fn fight(connections: &mut [Connection; 2]) {
    let stages = ["BFten", "BFkoh"];
    for (p, connection) in connections.iter_mut().enumerate() {
        assert_eq!(connection.agreed(), None);
        connection.choose(chosen(["GOK", "VGT"][p], stages[p], 77 + p as u32));
    }
    let agreed = wait(5, || {
        let all = connections.each_mut().map(|c| {
            assert!(c.update());
            c.agreed()
        });
        let [Some(a), Some(b)] = all else { return None };
        Some([a, b])
    });
    assert_eq!(agreed[0], agreed[1]);
    assert_eq!(agreed[0].chosen[1].character, "VGT");
    let created = agreed[0].chosen.each_ref().map(|c| c.created.clone());
    assert_eq!(created, [Some(vec![9; 400]), None]);
    assert_eq!(agreed[0].stage(), stages[agreed[0].stage_of]);

    let mut worlds: [BattleWorld; 2] = [demo_world(false), demo_world(false)];
    let lobby = |p: usize| {
        let setup = MatchSetup {
            player: p,
            stage: agreed[p].stage().to_owned(),
            controls: Controls::default(),
            seed_share: agreed[p].chosen[p].seed_share,
        };
        Lobby::new(connections[p].transport(), setup)
    };
    let mut lobbies = [lobby(0), lobby(1)];
    let ready = |lobbies: &mut [Lobby; 2]| {
        let all = lobbies.each_mut().map(|l| l.poll().unwrap());
        (all == [true; 2]).then_some(())
    };
    wait(5, || ready(&mut lobbies));
    let [a, b] = lobbies;
    let mut sessions = [
        a.start(&mut worlds[0], SessionConfig::default()).unwrap(),
        b.start(&mut worlds[1], SessionConfig::default()).unwrap(),
    ];
    let mut script = ScriptedInputs::new(1, 2);
    let script: Vec<_> = (0..400).map(|_| script.next_tick()).collect();
    let mut ticks = [0; 2];
    wait(30, || {
        for p in 0..2 {
            connections[p].update();
            // At the end, nobody presses anything, until all is settled.
            if ticks[p] < 450 {
                let input = script.get(ticks[p]).map(|t| t[p]).unwrap_or_default();
                let progress = sessions[p].advance(&mut worlds[p], input);
                ticks[p] += usize::from(progress == Progress::Stepped);
            }
        }
        (ticks == [450; 2]).then_some(())
    });
    assert_eq!(worlds[0].checksum(), worlds[1].checksum());
}

#[test]
fn two_players_meet_fight_and_fight_again() {
    let mut players = meet(server("127.0.0.1:0").unwrap());
    fight(&mut players);
    // One alone gets no rematch.
    players[0].ask_for_rematch();
    for _ in 0..200 {
        for player in &mut players {
            assert!(player.update());
            assert!(!player.begin_rematch());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    players[1].ask_for_rematch();
    let mut has_begun = [false; 2];
    wait(5, || {
        for (player, has_begun) in players.iter_mut().zip(&mut has_begun) {
            player.update();
            *has_begun |= player.begin_rematch();
        }
        has_begun.iter().all(|b| *b).then_some(())
    });
    fight(&mut players);

    let [mut stays, leaves] = players;
    drop(leaves);
    wait(5, || (!stays.update()).then_some(()));
}

/// Two games on this machine that know each other's port.
fn direct(ports: [u16; 2], players: [usize; 2], builds: [u64; 2]) -> [Connection; 2] {
    std::array::from_fn(|i| {
        let peer = SocketAddr::from(([127, 0, 0, 1], ports[1 - i]));
        Connection::direct(ports[i], peer, players[i], builds[i]).unwrap()
    })
}

#[test]
fn two_players_who_know_each_other_need_no_server() {
    let mut players = direct([7961, 7962], [0, 1], [5, 5]);
    fight(&mut players);
    for player in &mut players {
        player.ask_for_rematch();
    }
    let mut has_begun = [false; 2];
    wait(5, || {
        for (player, has_begun) in players.iter_mut().zip(&mut has_begun) {
            player.update();
            *has_begun |= player.begin_rematch();
        }
        (has_begun == [true; 2]).then_some(())
    });

    fight(&mut players);
}

#[test]
fn somebody_who_starts_again_is_somebody_new() {
    let [mut stays, leaves] = direct([7963, 7964], [0, 1], [5, 5]);
    assert!(stays.update() && stays.is_met());
    drop(leaves);
    wait(5, || (!stays.update()).then_some(()));
    // Nobody is told that this one is gone, or the two would never meet.
    let peer = stays.peer();
    drop(stays);
    let mut players = direct([7963, peer.port()], [0, 1], [5, 5]);
    fight(&mut players);
}

#[test]
fn whoever_does_not_fit_is_told_why() {
    let wrong = [
        ([7965, 7966], [0, 1], [5, 6], Mismatch::OtherBuild),
        ([7967, 7968], [1, 1], [5, 5], Mismatch::SamePlayer),
    ];
    for (ports, players, builds, mismatch) in wrong {
        let mut players = direct(ports, players, builds);
        for player in &mut players {
            assert_eq!(player.mismatch(), None);
            player.choose(chosen("VGT", "BFten", 1));
        }
        wait(5, || {
            let all = players.each_mut().map(|p| p.update().then(|| p.mismatch()));
            (all == [Some(Some(mismatch)); 2]).then_some(())
        });
        assert!(players.iter().all(|p| p.agreed().is_none()));
    }
}

#[test]
fn ipv6_is_preferred() {
    let Ok(server) = server("[::1]:0") else {
        eprintln!("no IPv6 on this machine");
        return;
    };
    let players = meet(server);
    assert!(players.iter().all(|p| p.peer().is_ipv6()));
}

#[test]
fn a_search_says_how_it_goes() {
    let place = server("127.0.0.1:0").unwrap().to_string();
    let mut one = Search::new(&place, 1).unwrap();
    assert_eq!(one.status(), Status::Asking);
    let mut until = |search: &mut Search, wanted| {
        wait(10, || {
            assert!(search.update().is_none());
            one.update();
            (search.status() == wanted).then_some(())
        });
    };
    let mut other = Search::new(&place, 2).unwrap();
    until(&mut other, Status::OnlyOtherBuilds);
    // Nobody listens there.
    let mut lost = Search::new("127.0.0.1:9", 1).unwrap();
    until(&mut lost, Status::NoServer);
    let mut typo = Search::new("not a server", 1).unwrap();
    until(&mut typo, Status::BadAddress);
}

#[test]
fn a_room_is_found_entered_and_left_for_a_match() {
    let place = server("127.0.0.1:0").unwrap().to_string();
    let room = Room {
        name: "Ann".to_owned(),
        settings: RoomSettings {
            policy: 2,
            ..RoomSettings::default()
        },
        key: 0,
    };
    let mut host = Search::host(&place, 5, room.clone()).unwrap();
    let mut list = RoomSearch::new(&place, 5, Filter::default()).unwrap();
    let listed = wait(10, || {
        assert!(host.update().is_none());
        list.update();
        list.rooms()?.rooms.first().cloned()
    });
    assert_eq!((&listed.name, listed.settings), (&room.name, room.settings));
    assert_eq!(list.status(), Status::Waiting);
    let mut other = RoomSearch::new(&place, 6, Filter::default()).unwrap();
    wait(10, || {
        host.update();
        other.update();
        (other.status() == Status::OnlyOtherBuilds).then_some(())
    });

    // With the wrong password there is no such room.
    let mut lost = Search::join(&place, 5, listed.id, 9).unwrap();
    wait(10, || {
        assert!(host.update().is_none() && lost.update().is_none());
        (lost.status() == Status::RoomGone).then_some(())
    });
    assert!(lost.status().is_over());

    let mut guest = Search::join(&place, 5, listed.id, 0).unwrap();
    let mut found = [None, None];
    wait(20, || {
        for (search, found) in [&mut host, &mut guest].into_iter().zip(&mut found) {
            match found {
                None => *found = search.update(),
                Some(connection) => assert!(Connection::update(connection)),
            }
        }
        found.iter().all(Option::is_some).then_some(())
    });
    let mut both = found.map(Option::unwrap);
    assert_eq!(both.each_ref().map(Connection::player), [0, 1]);
    both[0].set_name("Ann");
    both[1].set_name("a name that is much too long");
    both[1].set_ready(true);
    wait(5, || {
        assert!(both.each_mut().map(Connection::update) == [true; 2]);
        (both[0].are_ready() == [false, true]).then_some(())
    });
    assert_eq!(both[1].their_name().as_deref(), Some("Ann"));
    assert_eq!(both[0].their_name(), None);
    assert!(!both[0].begin_rematch());
    // Ready can be taken back, as long as nobody has gone on.
    both[1].set_ready(false);
    wait(5, || {
        let _ = both.each_mut().map(Connection::update);
        (both[0].are_ready() == [false; 2]).then_some(())
    });
    both[0].set_ready(true);
    wait(5, || {
        let _ = both.each_mut().map(Connection::update);
        both[1].are_ready()[1].then_some(())
    });
    both[1].set_ready(true);
    assert!(both[1].begin_rematch());
    both[0].set_ready(false);
    wait(5, || {
        let _ = both.each_mut().map(Connection::update);
        both[0].begin_rematch().then_some(())
    });
    assert_eq!(both[1].their_name().as_deref(), Some("Ann"));
    fight(&mut both);
}

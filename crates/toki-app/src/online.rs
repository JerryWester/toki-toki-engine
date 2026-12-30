//! Online battles for the app: settings, the wait for the other players, and
//! stepping the battle through a [`toki_net::Session`], or through a
//! [`toki_net::RoomSession`] in a room.
//!
//! The mode select starts it, or environment variables do.
//! See `docs/NETCODE.md`.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use toki_net::replay::ReplaySetup;
use toki_net::{
    Connection, Event, FinalTick, Lobby, MatchSetup, Progress, RoomLobby, RoomMatch, RoomSession,
    RoomTransport, Session, SessionConfig, SetupError, Transport, UdpTransport,
};
use toki_sim::{BattleWorld, PlayerInput};

use crate::controls::ControlSettings;

/// Player 1 listens on this port and player 2 on the next, unless told
/// otherwise.
const FIRST_PORT: u16 = 7001;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnlineSettings {
    /// 0 or 1.
    pub player: usize,
    port: u16,
    peer: SocketAddr,
    input_delay: usize,
}

impl OnlineSettings {
    /// Reads `TOKI_PLAYER` (1 or 2; turns online play on), `TOKI_PEER` (the
    /// other machine's `ip` or `ip:port`; default this machine), `TOKI_PORT`
    /// and `TOKI_INPUT_DELAY` through `get`.
    pub fn from_env(get: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let get = |name| get(name).filter(|v| !v.trim().is_empty());
        let player = match get("TOKI_PLAYER").as_deref().map(str::trim) {
            None => return Ok(None),
            Some("1") => 0,
            Some("2") => 1,
            Some(other) => return Err(format!("TOKI_PLAYER is 1 or 2, not `{other}`")),
        };
        let port = match get("TOKI_PORT") {
            None => default_port(player),
            Some(v) => v
                .trim()
                .parse()
                .map_err(|_| format!("TOKI_PORT is a port number, not `{v}`"))?,
        };
        let peer = match get("TOKI_PEER") {
            None => this_machine(player),
            Some(v) => peer_address(&v, player)
                .ok_or_else(|| format!("TOKI_PEER is `ip` or `ip:port`, not `{v}`"))?,
        };
        let input_delay = match get("TOKI_INPUT_DELAY") {
            None => SessionConfig::default().input_delay,
            Some(v) => v
                .trim()
                .parse()
                .ok()
                .filter(|d| *d <= 10)
                .ok_or_else(|| format!("TOKI_INPUT_DELAY is 0 to 10 frames, not `{v}`"))?,
        };
        Ok(Some(Self {
            player,
            port,
            peer,
            input_delay,
        }))
    }

    /// A connection to the other player's `ip` or `ip:port`, or to this machine
    /// if `address` is empty. None if it is neither.
    pub fn direct(player: usize, address: &str) -> Option<Self> {
        let peer = match address.trim() {
            "" => this_machine(player),
            address => peer_address(address, player)?,
        };
        Some(Self {
            player,
            port: default_port(player),
            peer,
            input_delay: SessionConfig::default().input_delay,
        })
    }

    /// The connection for characters and stages that the two choose, and for as
    /// many matches as they want.
    pub fn connect(&self, build: u64) -> std::io::Result<Connection> {
        Connection::direct(self.port, self.peer, self.player, build)
    }

    /// Whether this machine can listen on the port.
    pub fn is_port_free(&self) -> bool {
        UdpTransport::new(self.port, self.peer).is_ok()
    }
}

fn default_port(player: usize) -> u16 {
    FIRST_PORT + player as u16
}

/// Where the other player of `player` listens, if on the same machine.
fn this_machine(player: usize) -> SocketAddr {
    SocketAddr::new(Ipv4Addr::LOCALHOST.into(), default_port(1 - player))
}

/// Reads the address of the other player of `player`.
fn peer_address(text: &str, player: usize) -> Option<SocketAddr> {
    let text = text.trim();
    let only_ip = || {
        let ip = text.parse::<IpAddr>().ok()?;
        Some(SocketAddr::new(ip, default_port(1 - player)))
    };
    text.parse().ok().or_else(only_ip)
}

/// The wait for the others.
enum AnyLobby {
    Pair(Box<Lobby>),
    Room(Box<RoomLobby>),
}

enum AnySession {
    Pair(Box<Session>),
    Room(Box<RoomSession>),
}

/// The same for both kinds of sessions.
macro_rules! with_session {
    ($session:expr, $s:ident => $do:expr) => {
        match $session {
            AnySession::Pair($s) => $do,
            AnySession::Room($s) => $do,
        }
    };
}

enum Phase {
    /// Waiting, with the last complaint about another player's setup.
    Lobby(AnyLobby, Option<SetupError>),
    Match(AnySession),
    /// The session could not start.
    Failed,
}

/// The online half of a battle, from the moment the stage has loaded.
pub struct Online {
    player: usize,
    /// Who holds a room together, if this is a battle of one.
    host: Option<usize>,
    input_delay: usize,
    phase: Phase,
    is_alone: bool,
}

impl Online {
    pub fn new(
        settings: OnlineSettings,
        stage: &str,
        controls: &ControlSettings,
        seed_share: u32,
    ) -> std::io::Result<Self> {
        let transport = UdpTransport::new(settings.port, settings.peer)?;
        log::info!(
            "online: player {} on port {}, waiting for {}",
            settings.player + 1,
            settings.port,
            settings.peer
        );
        let setup = MatchSetup {
            player: settings.player,
            stage: stage.to_owned(),
            controls: controls.for_match(),
            seed_share,
        };
        Ok(Self::over(transport, setup, settings.input_delay))
    }

    /// A battle over a connection that is there already.
    pub fn over(
        transport: impl Transport + 'static,
        setup: MatchSetup,
        input_delay: usize,
    ) -> Self {
        Self {
            player: setup.player,
            host: None,
            input_delay,
            phase: Phase::Lobby(AnyLobby::Pair(Box::new(Lobby::new(transport, setup))), None),
            is_alone: false,
        }
    }

    /// The battle of a room.
    pub fn in_room(
        transport: impl RoomTransport + 'static,
        setup: MatchSetup,
        room: RoomMatch,
    ) -> Self {
        let player = setup.player;
        let lobby = RoomLobby::new(transport, setup, room);
        Self {
            player,
            host: Some(room.host),
            input_delay: SessionConfig::default().input_delay,
            phase: Phase::Lobby(AnyLobby::Room(Box::new(lobby)), None),
            is_alone: false,
        }
    }

    /// Whether the other player has yet to load the battle.
    pub fn is_waiting(&self) -> bool {
        matches!(self.phase, Phase::Lobby(..))
    }

    /// Whether the session lost the other player, or in a room everybody.
    pub fn is_alone(&self) -> bool {
        self.is_alone
    }

    /// Goes on without the other player, who left.
    pub fn drop_peer(&mut self) {
        if let Phase::Match(session) = &mut self.phase
            && !std::mem::replace(&mut self.is_alone, true)
        {
            match (session, self.host) {
                (AnySession::Pair(session), _) => session.drop_peer(),
                (AnySession::Room(session), Some(host)) => session.drop_player(host),
                (AnySession::Room(_), None) => {}
            }
        }
    }

    /// On the host's machine: this player has left the room.
    pub fn drop_player(&mut self, player: usize) {
        match &mut self.phase {
            Phase::Lobby(AnyLobby::Room(lobby), _) => lobby.drop_player(player),
            Phase::Match(AnySession::Room(session)) => session.drop_player(player),
            _ => {}
        }
    }

    /// Runs one tick, or as much of it as the other player allows. Returns
    /// whether the battle moved on.
    pub fn advance(&mut self, world: &mut BattleWorld, input: PlayerInput) -> bool {
        if let Phase::Lobby(lobby, last_error) = &mut self.phase {
            let polled = match lobby {
                AnyLobby::Pair(lobby) => lobby.poll(),
                AnyLobby::Room(lobby) => {
                    let polled = lobby.poll();
                    self.is_alone |= lobby.is_lost();
                    polled
                }
            };
            match polled {
                Ok(true) => self.start(world),
                Ok(false) => {}
                Err(e) => {
                    if last_error.as_ref() != Some(&e) {
                        log::error!("online: {e}");
                        *last_error = Some(e);
                    }
                }
            }
        }
        let Phase::Match(session) = &mut self.phase else {
            return false;
        };
        let progress = with_session!(session, s => s.advance(world, input));
        for event in with_session!(session, s => s.take_events()) {
            match event {
                Event::Connected => log::info!("online: connected, fight!"),
                Event::Interrupted { disconnect_in } => log::warn!(
                    "online: nothing from the other player; giving up in {:.1} s",
                    disconnect_in.as_secs_f32()
                ),
                Event::Resumed => log::info!("online: the other player is back"),
                Event::Disconnected => {
                    self.is_alone = true;
                    let stats = with_session!(session, s => s.stats());
                    log::warn!("online: the other player left; {stats:?}")
                }
                Event::PlayerLeft(player) => log::warn!("online: player {} left", player + 1),
                Event::Desync { tick, ours, theirs } => log::error!(
                    "online: DESYNC by tick {tick} ({ours:#018x} here, {theirs:#018x} there): \
                     the two players no longer see the same fight"
                ),
            }
        }
        progress == Progress::Stepped
    }

    fn start(&mut self, world: &mut BattleWorld) {
        let Phase::Lobby(lobby, _) = std::mem::replace(&mut self.phase, Phase::Failed) else {
            return;
        };
        let config = SessionConfig {
            input_delay: self.input_delay,
            ..Default::default()
        };
        let session = match lobby {
            AnyLobby::Pair(lobby) => match lobby.start(world, config) {
                Ok(session) => AnySession::Pair(Box::new(session)),
                Err(e) => {
                    log::error!("online: {e}");
                    return;
                }
            },
            AnyLobby::Room(lobby) => AnySession::Room(Box::new(lobby.start(world, config))),
        };
        self.phase = Phase::Match(session);
    }

    /// For a replay, once the match is on: how it began, and the ticks since the
    /// last call that no rollback can change any more.
    pub fn finals(&mut self) -> Option<(&ReplaySetup, Vec<FinalTick>)> {
        let Phase::Match(session) = &mut self.phase else {
            return None;
        };
        let ticks = with_session!(session, s => s.take_final_ticks());
        Some((with_session!(session, s => s.setup()), ticks))
    }

    /// How much longer than usual the next tick should take.
    pub fn tick_scale(&self) -> f32 {
        match &self.phase {
            Phase::Match(session) => with_session!(session, s => s.tick_scale()),
            _ => 1.0,
        }
    }

    /// One line for the debug overlay.
    pub fn status(&self) -> String {
        match &self.phase {
            Phase::Lobby(AnyLobby::Room(_), None) => "waiting for the others".to_owned(),
            Phase::Lobby(_, None) => format!("waiting for player {}", 2 - self.player),
            Phase::Lobby(_, Some(e)) => e.to_string(),
            Phase::Match(session) => match with_session!(session, s => s.ping()) {
                Some(ping) => format!("P{} ping {} ms", self.player + 1, ping.as_millis()),
                None => format!("P{}", self.player + 1),
            },
            Phase::Failed => "failed".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(vars: &[(&str, &str)]) -> Result<Option<OnlineSettings>, String> {
        OnlineSettings::from_env(|name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_owned())
        })
    }

    #[test]
    fn two_windows_on_one_machine_need_only_the_player() {
        let one = read(&[("TOKI_PLAYER", "1")]).unwrap().unwrap();
        let two = read(&[("TOKI_PLAYER", "2")]).unwrap().unwrap();
        assert_eq!((one.player, two.player), (0, 1));
        assert_eq!(one.peer.port(), two.port);
        assert_eq!(two.peer.port(), one.port);
        assert!(one.peer.ip().is_loopback());
    }

    /// Both windows' halves in one process, without the windows. Both record
    /// the match.
    #[test]
    fn two_windows_fight() {
        use crate::replay::{ReplayMode, Target};
        use toki_net::replay::{Playback, Replay};
        use toki_sim::Simulation;
        use toki_sim::demo::INTRO_TICKS;
        use toki_sim::scenario::{ScriptedInputs, demo_world};

        // Not the default ports, which a running game may hold.
        let mut sides = [
            ("1", "7951", "127.0.0.1:7952"),
            ("2", "7952", "127.0.0.1:7951"),
        ]
        .map(|(player, port, peer)| {
            let settings = read(&[
                ("TOKI_PLAYER", player),
                ("TOKI_PORT", port),
                ("TOKI_PEER", peer),
            ]);
            let controls = ControlSettings::default();
            let online = Online::new(settings.unwrap().unwrap(), "BFcel", &controls, 5);
            (online.expect("the port is free"), demo_world(false))
        });
        assert_eq!(sides[0].0.status(), "waiting for player 2");
        let dir = std::env::temp_dir().join(format!("toki-online-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let files = ["p1", "p2"].map(|name| dir.join(name));
        let mut recordings = files.clone().map(|f| ReplayMode::ToRecord(Target::File(f)));

        // Mash for 640 ticks, of which the entrance takes the first, then let go until every prediction is settled.
        let mut script = ScriptedInputs::new(1, 2);
        let mashing: Vec<_> = (0..640).map(|_| script.next_tick()).collect();
        let mut ticks = [0; 2];
        for _ in 0..20_000 {
            for (p, (online, world)) in sides.iter_mut().enumerate() {
                let input = mashing.get(ticks[p]).map(|t| t[p]).unwrap_or_default();
                if ticks[p] < 700 {
                    let stepped = online.advance(world, input);
                    ticks[p] += usize::from(stepped);
                    if let Some(finals) = online.finals() {
                        let look = stepped.then(Default::default);
                        recordings[p].record_online(finals, &[], world, look);
                    }
                }
            }
            if ticks == [700, 700] {
                break;
            }
            std::thread::sleep(std::time::Duration::from_micros(500));
        }
        assert_eq!(ticks, [700, 700], "the match got stuck");
        assert_eq!(sides[0].1.checksum(), sides[1].1.checksum());
        // Player 1's machine saw both of them move.
        for (now, start) in sides[0].1.fighters.iter().zip(demo_world(false).fighters) {
            assert_ne!(now.position, start.position, "{}", now.name);
        }

        drop(recordings);
        for (p, file) in files.iter().enumerate() {
            let replay = Replay::decode(&std::fs::read(file).unwrap()).unwrap();
            assert_eq!(replay.setup.player, p);
            // The entrance is left out, and the last ticks could still have
            // changed.
            assert_eq!(
                replay.ticks.len(),
                700 - INTRO_TICKS - SessionConfig::default().max_rollback
            );
            let mut world = demo_world(false);
            replay.setup.apply(&mut world);
            let mut playback = Playback::new(replay);
            while playback.advance(&mut world, || ()).is_some() {}
            assert_eq!(playback.differs_at(), None);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_remote_address_may_leave_out_the_port() {
        let s = read(&[("TOKI_PLAYER", "1"), ("TOKI_PEER", "192.168.1.5")]);
        assert_eq!(s.unwrap().unwrap().peer.to_string(), "192.168.1.5:7002");
        let s = read(&[("TOKI_PLAYER", "1"), ("TOKI_PEER", "192.168.1.5:9000")]);
        assert_eq!(s.unwrap().unwrap().peer.to_string(), "192.168.1.5:9000");
    }

    #[test]
    fn offline_by_default_and_typos_are_errors() {
        assert_eq!(read(&[]), Ok(None));
        assert_eq!(read(&[("TOKI_PEER", "10.0.0.1")]), Ok(None));
        for vars in [
            [("TOKI_PLAYER", "3"), ("TOKI_PORT", "")],
            [("TOKI_PLAYER", "1"), ("TOKI_PORT", "x")],
            [("TOKI_PLAYER", "1"), ("TOKI_PEER", "somewhere")],
            [("TOKI_PLAYER", "1"), ("TOKI_INPUT_DELAY", "99")],
        ] {
            assert!(read(&vars).is_err(), "{vars:?}");
        }
    }
}

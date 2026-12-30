//! Rollback sessions for online battles.
//!
//! [GGRS](https://docs.rs/ggrs) does the netcode: input delay, prediction of
//! the remote player's input, resending, time sync and checksum exchange.
//! This crate connects it to [`toki_sim::BattleWorld`]:
//!
//! 1. A [`Transport`] moves packets between the two players
//!    ([`UdpTransport`] on native builds).
//! 2. A [`Lobby`] swaps each player's [`MatchSetup`] over it, because the sim
//!    depends on things that are not in the inputs: both button layouts, the
//!    stage and the RNG seed.
//! 3. [`Lobby::start`] turns into a [`Session`], and [`Session::advance`]
//!    replaces `BattleWorld::step`. It saves, rolls back and re-simulates the
//!    world as late inputs come in.
//!
//! For a quick match, a [`Search`] asks the matchmaking server for another
//! player and connects to them. The [`Connection`] then lasts for as many
//! matches as both want, and is the transport of each one. Two players who know
//! each other's address can have a [`Connection`] without a search. A
//! [`RoomSearch`] lists the rooms that others opened, and a [`Search`] also gets
//! into one of them or waits in one.
//!
//! [`replay`] records battles and plays them back. It is here because a
//! replay needs the same setup as a match.
//!
//! Nothing here is rolled-back state, so wall clocks are fine in this crate.
//! See `docs/NETCODE.md`.
//!
//! The players of a room are a [`Party`], in which every guest is connected to
//! the host, and to the other guests where that works. Its battles are for two to six and go on when somebody leaves,
//! which GGRS can't do with more than two. So they have a [`RoomLobby`] and a
//! [`RoomSession`] of their own, which work like the others.

#[cfg(not(target_arch = "wasm32"))]
mod connection;
mod link;
mod lobby;
#[cfg(not(target_arch = "wasm32"))]
mod mesh;
#[cfg(not(target_arch = "wasm32"))]
mod party;
pub mod replay;
#[cfg(not(target_arch = "wasm32"))]
mod room_session;
#[cfg(not(target_arch = "wasm32"))]
mod rooms;
#[cfg(not(target_arch = "wasm32"))]
mod search;
mod session;
mod setup;
mod transport;

#[cfg(not(target_arch = "wasm32"))]
pub use connection::{Agreed, Chosen, Connection, ConnectionTransport, Mismatch};
pub use lobby::Lobby;
#[cfg(not(target_arch = "wasm32"))]
pub use party::{Lineup, Member, Party, PartyState, PartyTransport, Phase, Selected, Stage};
#[cfg(not(target_arch = "wasm32"))]
pub use room_session::{RoomLobby, RoomMatch, RoomSession, RoomTransport};
#[cfg(not(target_arch = "wasm32"))]
pub use rooms::RoomSearch;
#[cfg(not(target_arch = "wasm32"))]
pub use search::{Found, Search, Status, build_number};
pub use session::{Event, FinalTick, Progress, Session, SessionConfig, SessionError, Stats};
pub use setup::{Controls, MatchSetup, SetupError};
#[cfg(not(target_arch = "wasm32"))]
pub use toki_matchmaker::{
    Filter, LONGEST_NAME, Leavers, ListedRoom, MOST_PLACES, Pass, ROOMS_PER_PAGE, Refusal, Room,
    RoomList, RoomSettings, Rules, Sought, StageSelection, is_name,
};
pub use transport::Transport;
#[cfg(not(target_arch = "wasm32"))]
pub use transport::UdpTransport;

/// Those of a fighter, as in `toki_formats::skill::SLOT_COUNT`.
pub const SKILL_SLOTS: usize = 9;

/// Players in a match, and fighters their inputs drive.
pub const PLAYERS: usize = 2;

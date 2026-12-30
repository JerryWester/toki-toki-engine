//! The matchmaking server of the online quick match and the rooms, and the
//! messages between it and the game.
//!
//! The server only introduces two players to each other: it tells each one the
//! addresses of the other, and they connect directly. No battle goes through
//! it, and it knows nothing about the game.
//!
//! Everything is UDP, because the server has to see the address that a
//! player's router gives to the very socket that the battle will use. See
//! `docs/MATCHMAKING.md`.

mod message;
mod serve;
mod server;
pub mod socket;

pub use message::{
    Filter, Find, LONGEST_NAME, Leavers, ListedRoom, MAX_PACKET, MOST_PLACES, Matched, PROTOCOL,
    Pass, ROOMS_PER_PAGE, Refusal, Room, RoomList, RoomSettings, Rules, Sought, StageSelection,
    ToClient, ToServer, Tried, is_name,
};
pub use serve::serve;
pub use server::Server;

/// The UDP port that the server uses unless told otherwise.
pub const DEFAULT_PORT: u16 = 7777;

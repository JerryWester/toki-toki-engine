//! What the game and the server tell each other.

use std::net::{SocketAddr, SocketAddrV4, SocketAddrV6};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Bump when a message changes shape. [`ToClient::Outdated`] has to stay as it
/// is, so that older games can read it. New kinds of messages go to the end and
/// need no bump: a server that does not know one stays silent.
pub const PROTOCOL: u16 = 1;
const MAGIC: [u8; 4] = *b"TOKM";

/// No message is longer. This fits into one packet on every network.
pub const MAX_PACKET: usize = 1200;

/// Characters in a player's name.
pub const LONGEST_NAME: usize = 16;
/// Rooms in one [`RoomList`], as many as the game has on a page.
pub const ROOMS_PER_PAGE: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToServer {
    /// "Here I am", repeated once a second over IPv4 and over IPv6, from the
    /// sockets that the battle will use.
    Find(Find),
    /// The player gave up.
    Cancel { ticket: u128, cookie: u64 },
    /// Like [`Self::Find`], but the player opens a room and waits in it for
    /// whoever comes.
    Host { find: Find, room: Room },
    /// Like [`Self::Find`], but only the host of this room will do.
    Join {
        find: Find,
        /// [`ListedRoom::id`].
        room: u64,
        /// [`Room::key`].
        key: u64,
    },
    /// Which rooms there are.
    List {
        cookie: u64,
        build: u64,
        filter: Filter,
        /// How many to skip, of those that fit.
        first: u16,
    },
}

/// A room that a player opens. The server only passes the numbers on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    /// The host's name.
    pub name: String,
    pub settings: RoomSettings,
    /// Made of the password. Without it, nobody sees the room or gets in. 0 is
    /// for rooms that are open to all.
    pub key: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSettings {
    /// What is fought. There is only 1 vs 1 so far, which is 0.
    pub rules: u8,
    /// Whom the host would like to meet.
    pub policy: u8,
    /// Whether settings that the game does not have are allowed.
    pub is_homebrew: bool,
}

/// Which rooms to list. `None` stands for all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    pub rules: Option<u8>,
    pub policy: Option<u8>,
    pub is_homebrew: Option<bool>,
    /// [`Room::key`].
    pub key: u64,
}

impl Filter {
    pub fn fits(&self, room: &Room) -> bool {
        let settings = &room.settings;
        self.key == room.key
            && self.rules.is_none_or(|rules| rules == settings.rules)
            && self.policy.is_none_or(|policy| policy == settings.policy)
            && (self.is_homebrew).is_none_or(|wanted| wanted == settings.is_homebrew)
    }
}

/// Whether a player can have this name. A game may send anything.
pub fn is_name(name: &str) -> bool {
    (1..=LONGEST_NAME).contains(&name.chars().count()) && !name.chars().any(char::is_control)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Find {
    /// A random number that stands for this search. It connects what comes over
    /// IPv4 with what comes over IPv6.
    pub ticket: u128,
    /// From [`ToClient::Challenge`], or 0 before the first one.
    pub cookie: u64,
    /// Only games with the same number can play together.
    pub build: u64,
    /// Addresses of this machine on its own network. They help two players
    /// behind the same router, and those with IPv6 if the server has none.
    pub local_v4: Option<SocketAddrV4>,
    pub local_v6: Option<SocketAddrV6>,
    /// How many opponents of this search did not work out.
    pub attempt: u8,
    /// How the last one went, if there was one.
    pub tried: Option<Tried>,
}

/// Why two players do not play together although the server matched them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tried {
    /// No packet got through.
    Unreachable,
    /// The ping in milliseconds, which was more than [`Matched::max_ping`].
    TooSlow(u16),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToClient {
    /// The game speaks another [`PROTOCOL`] than the server.
    Outdated {
        protocol: u16,
    },
    /// Send the cookie back. This shows that the player really is at the
    /// address, and that nobody uses the server to send packets to others.
    Challenge {
        cookie: u64,
    },
    /// Nobody fits yet.
    Waiting {
        /// Whether only players with another build are searching.
        only_other_builds: bool,
    },
    Matched(Matched),
    Rooms(RoomList),
    /// The room that the player wants to join does not take anybody.
    NoRoom {
        /// Somebody else just got in. Otherwise the room is gone.
        is_full: bool,
    },
}

/// An open room, as others see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedRoom {
    pub id: u64,
    pub name: String,
    pub settings: RoomSettings,
    /// Who is in it, and how many there can be.
    pub members: u8,
    pub places: u8,
}

/// Some of the rooms that fit, the oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomList {
    /// How many come before these.
    pub first: u16,
    /// Of all that fit.
    pub total: u16,
    /// At most [`ROOMS_PER_PAGE`].
    pub rooms: Vec<ListedRoom>,
    /// Whether there are rooms, but only of other builds.
    pub only_other_builds: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Matched {
    /// Counts like [`Find::attempt`], to tell an old match from a new one.
    pub attempt: u8,
    /// Known only to these two players, who recognize each other by it.
    pub secret: u128,
    /// 0 or 1: the fighter this player drives.
    pub player: u8,
    /// The same for both. It decides whose stage they play on.
    pub seed: u32,
    /// Where the other player may be reached.
    pub addresses: Vec<SocketAddr>,
    /// In milliseconds. With a higher ping, they should look on.
    pub max_ping: u16,
}

fn encode(message: &impl Serialize) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend(PROTOCOL.to_le_bytes());
    out.extend(bincode::serialize(message).expect("messages always serialize"));
    out
}

/// The protocol of a message and what comes after it. `None` if it is something
/// else.
fn split(bytes: &[u8]) -> Option<(u16, &[u8])> {
    let (protocol, rest) = bytes.strip_prefix(&MAGIC)?.split_first_chunk()?;
    Some((u16::from_le_bytes(*protocol), rest))
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Option<T> {
    let (_, body) = split(bytes)?;
    bincode::deserialize(body).ok()
}

impl ToServer {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    /// `Err` with the protocol of a game that speaks another one, `None` if this
    /// is no message at all.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Result<Self, u16>> {
        match split(bytes)?.0 {
            PROTOCOL => decode(bytes).map(Ok),
            other => Some(Err(other)),
        }
    }
}

impl ToClient {
    pub fn encode(&self) -> Vec<u8> {
        encode(self)
    }

    /// `None` if this is not from a server.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let (protocol, _) = split(bytes)?;
        let message = decode(bytes);
        match (protocol, &message) {
            (PROTOCOL, _) | (_, Some(Self::Outdated { .. })) => message,
            _ => Some(Self::Outdated { protocol }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_wire() {
        let find = ToServer::Find(Find {
            ticket: u128::MAX - 5,
            cookie: 7,
            build: 9,
            local_v4: Some("192.168.1.5:4000".parse().unwrap()),
            local_v6: Some("[2001:db8::1]:4001".parse().unwrap()),
            attempt: 2,
            tried: Some(Tried::TooSlow(120)),
        });
        assert_eq!(ToServer::decode(&find.encode()), Some(Ok(find.clone())));
        let matched = ToClient::Matched(Matched {
            attempt: 1,
            secret: 3,
            player: 1,
            seed: 11,
            addresses: vec!["[2001:db8::1]:4001".parse().unwrap(); 4],
            max_ping: 100,
        });
        assert!(matched.encode().len() < MAX_PACKET);
        assert_eq!(ToClient::decode(&matched.encode()), Some(matched));
        let bytes = find.encode();
        for len in 0..bytes.len() {
            assert_eq!(ToServer::decode(&bytes[..len]), None, "cut to {len} bytes");
        }
    }

    #[test]
    fn a_page_of_rooms_fits_into_a_packet() {
        let room = ListedRoom {
            id: u64::MAX,
            name: "\u{1f409}".repeat(LONGEST_NAME),
            settings: RoomSettings::default(),
            members: 1,
            places: 2,
        };
        assert!(is_name(&room.name));
        let rooms = ToClient::Rooms(RoomList {
            rooms: vec![room; ROOMS_PER_PAGE],
            ..RoomList::default()
        });
        assert!(rooms.encode().len() < MAX_PACKET);
        assert_eq!(ToClient::decode(&rooms.encode()), Some(rooms));
        for wrong in ["", "a\nb", &"a".repeat(LONGEST_NAME + 1)] {
            assert!(!is_name(wrong));
        }
    }

    /// Quick matches go on between a new game and an old server, and the other
    /// way around.
    #[test]
    fn the_first_messages_keep_their_numbers() {
        let cancel = ToServer::Cancel {
            ticket: 1,
            cookie: 2,
        };
        assert_eq!(cancel.encode()[6..10], [1, 0, 0, 0]);
        let waiting = ToClient::Waiting {
            only_other_builds: true,
        };
        assert_eq!(waiting.encode()[6..], [2, 0, 0, 0, 1]);
        let gone = ToClient::NoRoom { is_full: false };
        assert_eq!(gone.encode()[6..], [5, 0, 0, 0, 0]);
    }

    #[test]
    fn other_protocols_are_told_apart() {
        let cancel = ToServer::Cancel {
            ticket: 1,
            cookie: 2,
        };
        let mut old = cancel.encode();
        old[4] = 0;
        assert_eq!(ToServer::decode(&old), Some(Err(0)));
        let mut newer = ToClient::Challenge { cookie: 1 }.encode();
        newer[4] = 99;
        let outdated = ToClient::Outdated { protocol: 99 };
        assert_eq!(ToClient::decode(&newer), Some(outdated));
    }
}

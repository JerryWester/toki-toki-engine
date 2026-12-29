//! What the game and the server tell each other.

use std::net::{SocketAddr, SocketAddrV4, SocketAddrV6};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Bump when a message changes shape. [`ToClient::Outdated`] has to stay as it
/// is, so that older games can read it.
pub const PROTOCOL: u16 = 1;
const MAGIC: [u8; 4] = *b"TOKM";

/// No message is longer. This fits into one packet on every network.
pub const MAX_PACKET: usize = 1200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ToServer {
    /// "Here I am", repeated once a second over IPv4 and over IPv6, from the
    /// sockets that the battle will use.
    Find(Find),
    /// The player gave up.
    Cancel { ticket: u128, cookie: u64 },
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

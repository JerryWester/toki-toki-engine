//! What the game and the server tell each other.

use std::net::{SocketAddr, SocketAddrV4, SocketAddrV6};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// Bump when a message changes shape. [`ToClient::Outdated`] has to stay as it
/// is, so that older games can read it. New kinds of messages go to the end and
/// need no bump: a server that does not know one stays silent. That way quick
/// matches go on with an old server, so messages about rooms that change shape
/// get a new place at the end instead.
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
    /// [`Self::Host`] from before there were quests.
    OldHost,
    /// Like [`Self::Find`], but only the host of this room will do.
    Join {
        find: Find,
        /// [`ListedRoom::id`].
        room: u64,
        pass: Pass,
    },
    /// [`Self::List`] from before there were quests.
    OldList,
    /// Like [`Self::Find`], but the player opens a room and waits in it for
    /// whoever comes. Also says how it stands there now.
    Host { find: Find, room: Room },
    /// Which rooms there are.
    List {
        cookie: u64,
        build: u64,
        filter: Filter,
        /// How many to skip, of those that fit.
        first: u16,
    },
}

/// Players in one room at most, and teams.
pub const MOST_PLACES: usize = 6;

/// A room that a player opens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Room {
    /// A random number that only the host knows. It stays the same for as long
    /// as the room is there, over many searches.
    pub secret: u128,
    /// The host's name.
    pub name: String,
    pub settings: RoomSettings,
    /// Made of the password. Without it, nobody sees the room or gets in. 0 is
    /// for rooms that are open to all.
    pub key: u64,
    /// Whoever has this one gets in without the password. 0 if there is none.
    pub code: u32,
    /// How many are in it, with the host.
    pub members: u8,
    /// Places that anybody can take, and those only for who has the code.
    pub open: u8,
    pub reserved: u8,
    /// A battle is on, so nobody can come in now.
    pub is_busy: bool,
}

impl Room {
    /// Whether this pass is for here.
    pub(crate) fn takes(&self, pass: Pass) -> bool {
        self.is_invited(pass) || self.key == pass.key
    }

    fn is_invited(&self, pass: Pass) -> bool {
        self.code != 0 && self.code == pass.code
    }

    /// Whether there is a place for somebody with this pass.
    pub(crate) fn has_place(&self, pass: Pass) -> bool {
        self.open > 0 || self.reserved > 0 && self.is_invited(pass)
    }

    pub(crate) fn is_sound(&self) -> bool {
        is_name(&self.name) && self.settings.is_sound()
    }
}

/// What gets a player into a room.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pass {
    /// [`Room::key`].
    pub key: u64,
    /// [`Room::code`].
    pub code: u32,
}

/// Whose choice of a stage counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageSelection {
    #[default]
    HostPick,
    /// That of a player drawn by lot.
    Random,
}

/// What becomes of the fighter of a player who leaves during a battle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Leavers {
    #[default]
    Remove,
    /// The computer plays on.
    Cpu,
}

/// What the host set for everybody.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomSettings {
    /// The number of the quest that the players take on together. All others
    /// are for battles against each other.
    pub quest: Option<u16>,
    /// Fighters in each team. After the last team come zeros. In a quest, there
    /// is one, with a place for each player.
    pub teams: [u8; MOST_PLACES],
    /// Whom the host would like to meet.
    pub policy: u8,
    pub stage: StageSelection,
    /// Whether created characters may have what the game does not allow.
    pub is_unrestricted: bool,
    pub leavers: Leavers,
    /// Places that are kept for those with the code.
    pub reserved: u8,
    /// In a quest: the enemies are at the level of the players, and not at
    /// their own.
    pub is_level_synced: bool,
    /// In a quest: no cutscene plays, and nothing waits for the end of a
    /// conversation.
    pub is_uninterrupted: bool,
}

impl Default for RoomSettings {
    fn default() -> Self {
        Self {
            quest: None,
            teams: [1, 1, 0, 0, 0, 0],
            policy: 0,
            stage: StageSelection::default(),
            is_unrestricted: false,
            leavers: Leavers::default(),
            reserved: 0,
            is_level_synced: false,
            is_uninterrupted: false,
        }
    }
}

impl RoomSettings {
    pub fn places(&self) -> usize {
        self.teams.iter().map(|&size| usize::from(size)).sum()
    }

    /// The sizes of the teams that there are.
    pub fn sizes(&self) -> impl Iterator<Item = usize> {
        let teams = self.teams.into_iter().map(usize::from);
        teams.take_while(|&size| size > 0)
    }

    pub fn is_sound(&self) -> bool {
        let teams = self.sizes().count();
        let has_teams = match self.quest {
            Some(_) => teams == 1,
            None => teams >= 2,
        };
        has_teams
            && self.places() >= 2
            && self.sizes().sum::<usize>() == self.places()
            && self.places() <= MOST_PLACES
            && usize::from(self.reserved) < self.places()
    }

    pub fn rules(&self) -> Rules {
        let sizes: Vec<_> = self.sizes().collect();
        match sizes[..] {
            [1, 1] => Rules::Single,
            [2, 2] => Rules::Double,
            [3, 3] => Rules::Triple,
            _ => Rules::Custom,
        }
    }
}

/// The game's kinds of battles, by the size of both teams, and all others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rules {
    Single,
    Double,
    Triple,
    Custom,
}

impl Rules {
    pub const ALL: [Self; 4] = [Self::Single, Self::Double, Self::Triple, Self::Custom];
}

/// What the rooms are for that a player looks for. Nobody sees both kinds at
/// once: who wants to play a quest has no use for a battle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sought {
    #[default]
    Battles,
    AnyQuest,
    /// The one with this number.
    Quest(u16),
}

impl Sought {
    pub fn is_for_quests(self) -> bool {
        self != Self::Battles
    }
}

/// Which rooms to list. `None` stands for all.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Filter {
    pub sought: Sought,
    pub rules: Option<Rules>,
    pub policy: Option<u8>,
    pub is_unrestricted: Option<bool>,
    /// With a code, only the room that has it is listed, whatever the rest
    /// says. It still has to be for a quest, or for battles.
    pub pass: Pass,
}

impl Filter {
    pub(crate) fn fits(&self, room: &Room) -> bool {
        let settings = &room.settings;
        if self.sought.is_for_quests() != settings.quest.is_some() {
            return false;
        }
        if self.pass.code != 0 {
            return room.is_invited(self.pass);
        }
        let is_sought = match self.sought {
            Sought::Quest(number) => settings.quest == Some(number),
            Sought::Battles | Sought::AnyQuest => true,
        };
        room.takes(self.pass)
            && room.has_place(self.pass)
            && !room.is_busy
            && is_sought
            && self.rules.is_none_or(|rules| rules == settings.rules())
            && self.policy.is_none_or(|policy| policy == settings.policy)
            && (self.is_unrestricted).is_none_or(|wanted| wanted == settings.is_unrestricted)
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
    /// [`Self::Rooms`] from before there were quests.
    OldRooms,
    /// The room that the player wants to join does not take them.
    NoRoom(Refusal),
    Rooms(RoomList),
}

/// Why a player can't come into a room.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// There is no such room any more.
    Gone,
    Full,
    /// A battle is on.
    Busy,
}

/// An open room, as others see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListedRoom {
    pub id: u64,
    pub name: String,
    pub settings: RoomSettings,
    /// How many are in it. [`RoomSettings::places`] says how many there can be.
    pub members: u8,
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
            settings: RoomSettings {
                quest: Some(u16::MAX),
                ..RoomSettings::default()
            },
            members: 1,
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
    /// way around. Neither takes the other's rooms for something else.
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
        let gone = ToClient::NoRoom(Refusal::Gone);
        assert_eq!(gone.encode()[6..], [5, 0, 0, 0, 0, 0, 0, 0]);
        let list = ToServer::List {
            cookie: 0,
            build: 0,
            filter: Filter::default(),
            first: 0,
        };
        assert_eq!(list.encode()[6..10], [6, 0, 0, 0]);
        let mut old = list.encode();
        old[6] = 4;
        assert_eq!(ToServer::decode(&old), Some(Ok(ToServer::OldList)));
        let rooms = ToClient::Rooms(RoomList::default());
        assert_eq!(rooms.encode()[6..10], [6, 0, 0, 0]);
    }

    #[test]
    fn a_room_has_two_teams_and_a_place_for_everybody() {
        let with = |teams, reserved| RoomSettings {
            teams,
            reserved,
            ..RoomSettings::default()
        };
        assert!(RoomSettings::default().is_sound());
        assert!(with([1, 2, 3, 0, 0, 0], 5).is_sound());
        assert_eq!(with([2, 1, 0, 0, 0, 0], 0).rules(), Rules::Custom);
        assert_eq!(with([3, 3, 0, 0, 0, 0], 0).rules(), Rules::Triple);
        for (teams, reserved) in [
            ([2, 0, 0, 0, 0, 0], 0),
            ([1, 0, 1, 0, 0, 0], 0),
            ([4, 3, 0, 0, 0, 0], 0),
            ([255; 6], 0),
            ([1, 1, 0, 0, 0, 0], 2),
        ] {
            assert!(!with(teams, reserved).is_sound(), "{teams:?} {reserved}");
        }
    }

    #[test]
    fn a_quest_has_one_team() {
        let with = |teams| RoomSettings {
            quest: Some(3),
            teams,
            ..RoomSettings::default()
        };
        assert!(with([3, 0, 0, 0, 0, 0]).is_sound());
        assert!(!with([1, 0, 0, 0, 0, 0]).is_sound());
        assert!(!with([1, 1, 0, 0, 0, 0]).is_sound());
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

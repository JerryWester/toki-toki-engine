//! The players of a room. The host is connected with every guest, and says how
//! it stands: who is in it, in which team, and when a battle begins. The room
//! lasts from battle to battle, until the host leaves.
//!
//! The host also introduces the guests to each other ([`crate::mesh`]). They only
//! send their inputs directly, and everything still goes to the host as well.
//!
//! As in a [`crate::Connection`], everybody sends what they know over and over,
//! so nothing has to be confirmed.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::net::{IpAddr, SocketAddr, SocketAddrV4, UdpSocket};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use toki_matchmaker::{
    MAX_PACKET, MOST_PLACES, Pass, Refusal, Room, RoomSettings, StageSelection, is_name, socket,
};
use toki_sim::Departure;

use crate::connection::{Chosen, GONE_AFTER, MOST_PACKETS, STATE_INTERVAL, tag};
use crate::mesh::{Introduction, Mesh};
use crate::room_session::{RoomMatch, RoomTransport};
use crate::search::{Found, MOST_WAYS, Search, Status, random};

/// The host is always in the first place.
const HOST: usize = 0;
/// How long somebody has to say who they are.
const HELLO_WITHIN: Duration = Duration::from_secs(10);

/// Somebody in the room.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub name: String,
    /// The place in [`RoomSettings::teams`].
    pub team: u8,
    /// Wants the next battle to begin.
    pub is_ready: bool,
    /// The host knows what they chose for this battle.
    pub has_chosen: bool,
}

/// Who fights in a battle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lineup {
    /// The members' places in the room, in the order of their fighters, which
    /// is that of the teams.
    pub places: Vec<u8>,
    /// How many of them are in each team.
    pub teams: Vec<u8>,
    pub seed: u32,
    /// Whose stage it is, by the order of the fighters.
    pub stage_of: u8,
}

impl Lineup {
    /// The fighter of the member in this place of the room.
    fn player(&self, place: usize) -> Option<usize> {
        self.places.iter().position(|&p| usize::from(p) == place)
    }

    fn is_sound(&self) -> bool {
        let count = self.places.len();
        (2..=MOST_PLACES).contains(&count)
            && self.places.iter().all(|&p| usize::from(p) < MOST_PLACES)
            && self.teams.iter().map(|&t| usize::from(t)).sum::<usize>() == count
            && usize::from(self.stage_of) < count
            && self.player(HOST).is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Phase {
    /// All are in the room, or on the way back to it.
    Gathering,
    /// These choose their characters.
    Choosing(Lineup),
    /// These fight.
    Fighting(Lineup),
}

/// How it stands in the room, as the host says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartyState {
    pub settings: RoomSettings,
    /// Counts the battles, also those that did not come about.
    round: u32,
    pub phase: Phase,
    /// By their places in the room. The first is the host.
    pub members: Vec<Option<Member>>,
}

impl PartyState {
    /// Before the first battle. The host is the first of the members.
    pub fn new(settings: RoomSettings, mut members: Vec<Option<Member>>) -> Self {
        members.resize(MOST_PLACES, None);
        Self {
            settings,
            round: 0,
            phase: Phase::Gathering,
            members,
        }
    }

    fn is_sound(&self) -> bool {
        let is_known = |member: &Member| is_name(&member.name) && self.size(member.team) > 0;
        self.settings.is_sound()
            && self.members.len() == MOST_PLACES
            && self.members[HOST].is_some()
            && self.members.iter().flatten().all(is_known)
            && match &self.phase {
                Phase::Gathering => true,
                Phase::Choosing(lineup) | Phase::Fighting(lineup) => lineup.is_sound(),
            }
    }

    /// The places of this team.
    pub fn size(&self, team: u8) -> usize {
        let size = self.settings.teams.get(usize::from(team));
        size.map_or(0, |&size| usize::from(size))
    }

    /// Those in this team, with their places in the room.
    pub fn team(&self, team: u8) -> impl Iterator<Item = (usize, &Member)> {
        let members = self.members.iter().enumerate();
        let members = members.filter_map(|(place, member)| Some((place, member.as_ref()?)));
        members.filter(move |(_, member)| member.team == team)
    }

    pub fn has_place(&self, team: u8) -> bool {
        self.team(team).count() < self.size(team)
    }

    pub fn count(&self) -> usize {
        self.members.iter().flatten().count()
    }

    fn teams(&self) -> impl Iterator<Item = u8> {
        0..self.settings.sizes().count() as u8
    }

    /// Whether there is anybody to fight against, or to take on the quest with.
    pub fn has_others(&self) -> bool {
        if self.settings.quest.is_some() {
            return self.count() >= 2;
        }
        self.teams().filter(|&t| self.team(t).count() > 0).count() >= 2
    }

    /// Where somebody new goes: to the team with the fewest.
    fn team_for_new(&self) -> Option<u8> {
        let open = self.teams().filter(|&team| self.has_place(team));
        open.min_by_key(|&team| self.team(team).count())
    }

    /// Those who are there, team by team. Places that nobody took stay out of
    /// the battle.
    fn lineup(&self) -> Lineup {
        let mut places = Vec::new();
        let mut teams = Vec::new();
        for team in self.teams() {
            let before = places.len();
            places.extend(self.team(team).map(|(place, _)| place as u8));
            if places.len() > before {
                teams.push((places.len() - before) as u8);
            }
        }
        let seed = random() as u32;
        let host = places.iter().position(|&p| usize::from(p) == HOST);
        let stage_of = match self.settings.stage {
            StageSelection::HostPick => host.unwrap_or(0),
            StageSelection::Random => random() as usize % places.len(),
        };
        Lineup {
            stage_of: stage_of as u8,
            places,
            teams,
            seed,
        }
    }
}

/// What a guest tells the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Hello {
    /// A random number that stands for this stay in the room.
    id: u64,
    name: String,
    /// [`Room::code`].
    code: u32,
    /// The team that the guest wants to be in, with a number that goes up with
    /// every wish.
    team: (u32, u8),
    is_ready: bool,
    /// The battle that the guest is in or ready for.
    round: u32,
    /// Whose choices for this battle have arrived, a bit for each fighter.
    known: u8,
    /// Where the guest is in its own network, for others in there.
    local_v4: Option<SocketAddrV4>,
}

/// What everybody chose for a battle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selected {
    /// In the order of the fighters.
    pub chosen: Vec<Chosen>,
    /// The sizes of the teams.
    pub teams: Vec<usize>,
    pub seed: u32,
    /// Whose stage it is.
    pub stage_of: usize,
    /// The fighter of this player.
    pub player: usize,
    pub room: RoomMatch,
}

impl Selected {
    pub fn stage(&self) -> &str {
        &self.chosen[self.stage_of].stage
    }
}

/// Where this player should be now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    Room,
    /// To choose a character. The stage is only asked for if it can count.
    Select {
        picks_stage: bool,
    },
    Fight(Box<Selected>),
}

/// The line to the host, or to a guest.
struct Link {
    socket: UdpSocket,
    peer: SocketAddr,
    /// All places where a guest may be reached.
    addresses: Vec<SocketAddr>,
    /// Where a guest is in the room, once it is known who they are.
    place: Option<usize>,
    hello: Option<Hello>,
    since: Instant,
    last_heard: Instant,
}

impl Link {
    fn new(found: Found) -> Self {
        Self {
            socket: found.socket,
            peer: found.peer,
            addresses: found.addresses,
            place: None,
            hello: None,
            since: Instant::now(),
            last_heard: Instant::now(),
        }
    }

    fn send(&self, parts: &[&[u8]]) {
        if let Err(e) = self.socket.send_to(&parts.concat(), self.peer) {
            // Same as a lost packet.
            log::debug!("UDP send to {}: {e}", self.peer);
        }
    }

    fn is_silent(&self) -> bool {
        self.last_heard.elapsed() >= GONE_AFTER
            || self.place.is_none() && self.since.elapsed() >= HELLO_WITHIN
    }
}

struct Shared {
    build: u64,
    /// This player's place in the room.
    place: usize,
    is_host: bool,
    /// What a guest says. The host uses only some of it.
    ours: Hello,
    links: Vec<Link>,
    /// `None` until a guest hears of it.
    room: Option<PartyState>,
    /// What everybody chose for the battle of [`Hello::round`], by fighter.
    choices: Vec<Option<Chosen>>,
    own_choice: Option<Chosen>,
    /// Packets for the match of this round, by fighter.
    packets: VecDeque<(usize, Vec<u8>)>,
    last_sent: Option<Instant>,
    /// Why there is no room any more for a guest.
    refused: Option<Refusal>,
    /// A guest's ways to the others.
    mesh: Option<Mesh>,
    /// The host's secrets for each two guests, by [`Hello::id`], and whose turn
    /// it is to be introduced.
    secrets: BTreeMap<(u64, u64), u128>,
    turn: usize,
}

/// Where `guest` can be reached by `other`.
fn addresses_for(guest: &Link, other: &Link) -> Vec<SocketAddr> {
    let local = guest.hello.as_ref().and_then(|h| h.local_v4);
    reachable(&guest.addresses, local, &other.addresses)
}

/// As the server does it: behind the same router, the way over the public
/// address often fails. Others have no use for the ones at home, and need not
/// know them.
fn reachable(
    guest: &[SocketAddr],
    local: Option<SocketAddrV4>,
    other: &[SocketAddr],
) -> Vec<SocketAddr> {
    let is_near = |address: &SocketAddr| match address.ip() {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(_) => false,
    };
    let public = |all: &[SocketAddr]| -> Vec<IpAddr> {
        let public = all.iter().filter(|a| a.is_ipv4() && !is_near(a));
        public.map(SocketAddr::ip).collect()
    };
    let (ours, theirs) = (public(guest), public(other));
    // Without a public one, they were seen from within a network.
    let is_same_network =
        ours.is_empty() || theirs.is_empty() || ours.iter().any(|ip| theirs.contains(ip));
    let known = guest.iter().copied();
    let mut found: Vec<_> = known.filter(|a| is_same_network || !is_near(a)).collect();
    if is_same_network
        && let Some(local) = local
        && local.ip().is_private()
        && local.port() != 0
        && !found.contains(&local.into())
    {
        found.truncate(MOST_WAYS - 1);
        found.push(local.into());
    }
    found
}

/// Only within its own `tag`.
fn body<T: Serialize>(message: &T) -> Vec<u8> {
    bincode::serialize(message).expect("messages always serialize")
}

impl Shared {
    fn lineup(&self) -> Option<&Lineup> {
        match &self.room.as_ref()?.phase {
            Phase::Choosing(lineup) | Phase::Fighting(lineup) => Some(lineup),
            Phase::Gathering => None,
        }
    }

    /// The battle that this player is in now, or will be.
    fn own_lineup(&self) -> Option<(&Lineup, usize)> {
        let room = self.room.as_ref()?;
        let lineup = self.lineup().filter(|_| room.round == self.ours.round)?;
        Some((lineup, lineup.player(self.place)?))
    }

    fn receive(&mut self) {
        if self.mesh.is_some() {
            self.receive_as_guest();
            return;
        }
        let mut buffer = [0; MAX_PACKET];
        for index in 0..self.links.len() {
            let mut packets = Vec::new();
            let link = &mut self.links[index];
            while let Some((from, packet)) = socket::receive(&link.socket, &mut buffer) {
                if from == link.peer {
                    link.last_heard = Instant::now();
                    packets.push(packet.to_vec());
                }
            }
            for packet in packets {
                if let Some((&tag, body)) = packet.split_first() {
                    self.take(index, tag, body);
                }
            }
        }
    }

    /// The host and the other guests send to the same sockets.
    fn receive_as_guest(&mut self) {
        let (Some(mesh), Some(host)) = (&mut self.mesh, self.links.first_mut()) else {
            return;
        };
        let mut buffer = [0; MAX_PACKET];
        let mut packets = Vec::new();
        for line in 0..mesh.lines().len() {
            while let Some((from, packet)) =
                socket::receive(&mesh.lines()[line].socket, &mut buffer)
            {
                if from == host.peer {
                    host.last_heard = Instant::now();
                    packets.push((HOST, packet.to_vec()));
                } else if let Some(place) = mesh.receive(line, from, packet) {
                    packets.push((place, packet.to_vec()));
                }
            }
        }
        for (place, packet) in packets {
            match packet.split_first() {
                Some((&tag, body)) if place == HOST => self.take(0, tag, body),
                Some((&tag::MATCH, body)) => self.take_match(place, body),
                _ => {}
            }
        }
    }

    /// A packet of a battle, from whoever is in this place.
    fn take_match(&mut self, place: usize, body: &[u8]) {
        if let Some((round, body)) = body.split_first_chunk()
            && u32::from_le_bytes(*round) == self.ours.round
            && let Some(player) = self.lineup().and_then(|l| l.player(place))
        {
            if self.packets.len() == MOST_PACKETS {
                self.packets.pop_front();
            }
            self.packets.push_back((player, body.to_vec()));
        }
    }

    fn take(&mut self, index: usize, tag: u8, body: &[u8]) {
        match tag {
            tag::GUEST if self.is_host => {
                if let Some(hello) = self.read(body) {
                    self.note_guest(index, hello);
                }
            }
            tag::ROOM if !self.is_host => {
                if let Some((place, room)) = self.read::<(u8, PartyState)>(body)
                    && room.is_sound()
                    && usize::from(place) < MOST_PLACES
                {
                    self.note_room(place.into(), room);
                }
            }
            tag::CHOICE => {
                let Some((round, player, chosen)) = self.read::<(u32, u8, Chosen)>(body) else {
                    return;
                };
                let player = usize::from(player);
                let from = self.links[index].place;
                let is_theirs =
                    |lineup: &Lineup| from == lineup.places.get(player).map(|&p| p.into());
                if round == self.ours.round
                    && chosen.is_sound()
                    && (!self.is_host || self.lineup().is_some_and(is_theirs))
                    && let Some(place) = self.choices.get_mut(player)
                {
                    place.get_or_insert(chosen);
                }
            }
            tag::MATCH => {
                let place = match self.is_host {
                    true => self.links[index].place,
                    false => Some(HOST),
                };
                if let Some(place) = place {
                    self.take_match(place, body);
                }
            }
            tag::INTRODUCE if !self.is_host => {
                if let Some(introduction) = self.read::<Introduction>(body) {
                    self.meet(introduction);
                }
            }
            tag::REFUSED if !self.is_host => {
                self.refused = Some(self.read(body).unwrap_or(Refusal::Gone));
            }
            tag::BYE if self.is_host => self.forget(index),
            tag::BYE => self.refused = Some(Refusal::Gone),
            _ => {}
        }
    }

    fn meet(&mut self, introduction: Introduction) {
        let place = usize::from(introduction.place);
        let is_there = |room: &PartyState| matches!(room.members.get(place), Some(Some(_)));
        if place != HOST
            && place != self.place
            && self.room.as_ref().is_some_and(is_there)
            && let Some(mesh) = &mut self.mesh
        {
            mesh.meet(introduction);
        }
    }

    /// Messages begin with the build, because others can have other ones.
    fn read<T: for<'a> Deserialize<'a>>(&self, body: &[u8]) -> Option<T> {
        let (build, body) = body.split_first_chunk()?;
        let is_same = u64::from_le_bytes(*build) == self.build;
        is_same.then(|| bincode::deserialize(body).ok())?
    }

    /// Takes a guest's place back. The link goes with the next update.
    fn forget(&mut self, index: usize) {
        let place = self.links[index].place.take();
        if let Some(hello) = self.links[index].hello.take() {
            (self.secrets).retain(|&(a, b), _| a != hello.id && b != hello.id);
        }
        self.links[index].last_heard = Instant::now();
        // It is old enough to be removed now.
        self.links[index].since = Instant::now()
            .checked_sub(HELLO_WITHIN)
            .unwrap_or(self.links[index].since);
        let (Some(place), Some(room)) = (place, &mut self.room) else {
            return;
        };
        room.members[place] = None;
        // A battle that has not begun does not come about without them.
        if let Phase::Choosing(lineup) = &room.phase
            && lineup.player(place).is_some()
        {
            self.end_round();
        }
    }

    /// Everybody goes back to the room.
    fn end_round(&mut self) {
        let Some(room) = &mut self.room else {
            return;
        };
        room.round += 1;
        room.phase = Phase::Gathering;
        for member in room.members.iter_mut().flatten() {
            (member.is_ready, member.has_chosen) = (false, false);
        }
        let round = room.round;
        self.go_on_to(round);
    }

    /// This player is done with everything before this round.
    fn go_on_to(&mut self, round: u32) {
        self.ours.round = round;
        self.ours.is_ready = false;
        self.ours.known = 0;
        self.own_choice = None;
        self.choices = vec![None; MOST_PLACES];
        self.packets.clear();
        self.last_sent = None;
    }

    fn note_guest(&mut self, index: usize, hello: Hello) {
        let Some(room) = &mut self.room else {
            return;
        };
        if !is_name(&hello.name) {
            return;
        }
        let link = &mut self.links[index];
        let old = link.hello.replace(hello.clone());
        if old.as_ref().is_some_and(|old| old.id != hello.id) {
            // Somebody else at the same address, which can't be.
            self.forget(index);
            return;
        }
        let Some(place) = link.place else {
            let is_invited = |link: &Link| {
                let code = link.hello.as_ref().map(|h| h.code);
                self.ours.code != 0 && code == Some(self.ours.code)
            };
            let guests = self.links.iter().filter(|link| link.place.is_some());
            let invited = guests.filter(|link| is_invited(link)).count();
            let (open, reserved) = free_places(room, invited);
            let is_welcome = open > 0 || reserved > 0 && is_invited(&self.links[index]);
            let place = room.members.iter().position(Option::is_none);
            let (true, Some(place), Some(team)) = (is_welcome, place, room.team_for_new()) else {
                self.refuse(index, Refusal::Full);
                return;
            };
            self.links[index].place = Some(place);
            room.members[place] = Some(Member {
                name: hello.name,
                team,
                is_ready: false,
                has_chosen: false,
            });
            self.last_sent = None;
            return;
        };
        let has_wish = old.is_none_or(|old| hello.team.0 > old.team.0);
        let is_gathering = room.phase == Phase::Gathering;
        let is_free = room.has_place(hello.team.1);
        if let Some(member) = &mut room.members[place] {
            if is_gathering && has_wish && is_free {
                member.team = hello.team.1;
            }
            let is_ready = is_gathering && hello.is_ready && hello.round == room.round;
            if (member.is_ready, &member.name) != (is_ready, &hello.name) {
                member.is_ready = is_ready;
                member.name = hello.name;
                self.last_sent = None;
            }
        }
    }

    fn refuse(&mut self, index: usize, refusal: Refusal) {
        for _ in 0..3 {
            self.tell(index, tag::REFUSED, &refusal);
        }
        self.forget(index);
    }

    fn note_room(&mut self, place: usize, room: PartyState) {
        // Packets can overtake each other, and rounds only go up.
        let is_old = (self.room.as_ref()).is_some_and(|known| known.round > room.round);
        if is_old {
            return;
        }
        if self.room.is_none() {
            // A battle that is on already is not for this one.
            let is_on = room.phase != Phase::Gathering;
            self.go_on_to(room.round + u32::from(is_on));
        }
        self.place = place;
        if let Some(mesh) = &mut self.mesh {
            mesh.keep(|other| other != place && room.members[other].is_some());
        }
        self.room = Some(room);
    }

    fn tell<T: Serialize>(&self, index: usize, tag: u8, message: &T) {
        self.links[index].send(&[&[tag], &self.build.to_le_bytes(), &body(message)]);
    }

    /// The host's part: who is still there, and whether it goes on.
    fn lead(&mut self) {
        for index in 0..self.links.len() {
            if self.links[index].is_silent() && self.links[index].place.is_some() {
                self.forget(index);
            }
        }
        self.links.retain(|link| !link.is_silent());
        let Some(room) = &mut self.room else {
            return;
        };
        match &room.phase {
            Phase::Gathering => {
                if let Some(own) = &mut room.members[HOST] {
                    own.is_ready = self.ours.is_ready;
                }
                if room.has_others() && room.members.iter().flatten().all(|m| m.is_ready) {
                    for member in room.members.iter_mut().flatten() {
                        member.is_ready = false;
                    }
                    room.phase = Phase::Choosing(room.lineup());
                    self.last_sent = None;
                }
            }
            Phase::Choosing(lineup) => {
                let lineup = lineup.clone();
                for (&place, choice) in lineup.places.iter().zip(&self.choices) {
                    if let Some(member) = &mut room.members[usize::from(place)]
                        && member.has_chosen != choice.is_some()
                    {
                        member.has_chosen = choice.is_some();
                        self.last_sent = None;
                    }
                }
                let mut choices = self.choices.iter().take(lineup.places.len());
                if choices.all(Option::is_some) {
                    room.phase = Phase::Fighting(lineup);
                    self.last_sent = None;
                }
            }
            Phase::Fighting(_) => {}
        }
    }

    fn update(&mut self) {
        self.receive();
        if let Some((_, player)) = self.own_lineup()
            && self.choices[player].is_none()
        {
            self.choices[player] = self.own_choice.clone();
        }
        if self.is_host {
            self.lead();
        } else if self
            .links
            .iter()
            .any(|l| l.last_heard.elapsed() >= GONE_AFTER)
            || self.room.is_none() && self.links.iter().any(|l| l.since.elapsed() >= HELLO_WITHIN)
        {
            self.refused.get_or_insert(Refusal::Gone);
        }
        if let Some(mesh) = &mut self.mesh {
            mesh.update();
        }
        if self.last_sent.is_none_or(|t| t.elapsed() >= STATE_INTERVAL) {
            self.last_sent = Some(Instant::now());
            self.send();
            if self.is_host {
                self.introduce();
            }
        }
    }

    /// Tells every guest where one of the others is, by turns.
    fn introduce(&mut self) {
        self.turn = self.turn.wrapping_add(1);
        let guests = self.links.iter().enumerate();
        let guests = guests.filter_map(|(index, link)| Some((index, link.place?)));
        let guests: Vec<_> = guests.collect();
        for &(to, _) in &guests {
            let others: Vec<_> = guests.iter().filter(|(index, _)| *index != to).collect();
            if others.is_empty() {
                continue;
            }
            let &(of, place) = others[self.turn % others.len()];
            let (guest, other) = (&self.links[of], &self.links[to]);
            let (Some(a), Some(b)) = (&guest.hello, &other.hello) else {
                continue;
            };
            let both = (a.id.min(b.id), a.id.max(b.id));
            let introduction = Introduction {
                place: place as u8,
                secret: *self.secrets.entry(both).or_insert_with(random),
                addresses: addresses_for(guest, other),
            };
            self.tell(to, tag::INTRODUCE, &introduction);
        }
    }

    fn send(&mut self) {
        if !self.is_host {
            let known = self.choices.iter().enumerate();
            let known = known.filter(|(_, choice)| choice.is_some());
            self.ours.known = known.map(|(player, _)| 1 << player).sum();
            for index in 0..self.links.len() {
                self.tell(index, tag::GUEST, &self.ours);
                let own = self
                    .room
                    .as_ref()
                    .and_then(|r| r.members[self.place].as_ref());
                if let Some((_, player)) = self.own_lineup()
                    && own.is_some_and(|m| !m.has_chosen)
                    && let Some(chosen) = &self.choices[player]
                {
                    let choice = (self.ours.round, player as u8, chosen);
                    self.tell(index, tag::CHOICE, &choice);
                }
            }
            return;
        }
        let Some(room) = &self.room else {
            return;
        };
        let is_on = matches!(room.phase, Phase::Fighting(_));
        for (index, link) in self.links.iter().enumerate() {
            let (Some(place), Some(hello)) = (link.place, &link.hello) else {
                continue;
            };
            self.tell(index, tag::ROOM, &(place as u8, room));
            let is_in_it = self.lineup().is_some_and(|l| l.player(place).is_some());
            if !is_on || !is_in_it || hello.round != room.round {
                continue;
            }
            for (player, chosen) in self.choices.iter().enumerate() {
                if let Some(chosen) = chosen
                    && hello.known & 1 << player == 0
                {
                    let choice = (room.round, player as u8, chosen);
                    self.tell(index, tag::CHOICE, &choice);
                }
            }
        }
    }
}

/// How many more can come in: anybody, and only who has the code. Whoever was
/// invited takes a place that is kept for them first.
fn free_places(room: &PartyState, invited: usize) -> (usize, usize) {
    let kept = usize::from(room.settings.reserved);
    let used = invited.min(kept);
    let others = room.count() - 1 - used;
    let open = room.settings.places() - 1 - kept;
    (open.saturating_sub(others), kept - used)
}

/// This player's end of a room. Says goodbye when it is dropped.
pub struct Party {
    shared: Rc<RefCell<Shared>>,
    server: String,
    /// The room as it is announced, for a host.
    announced: Option<Room>,
    /// For the next guest, or for a guest's way in.
    search: Option<Search>,
}

impl Party {
    /// Opens a room. `room` says what others see.
    pub fn host(server: &str, build: u64, room: Room) -> std::io::Result<Self> {
        let mut party = Self::new(server, build, &room.name, room.code);
        let own = Member {
            name: room.name.clone(),
            team: 0,
            is_ready: false,
            has_chosen: false,
        };
        {
            let shared = &mut *party.shared.borrow_mut();
            shared.is_host = true;
            shared.room = Some(PartyState::new(room.settings, vec![Some(own)]));
        }
        party.announced = Some(room);
        party.search = Some(Search::host(server, build, party.announcement())?);
        Ok(party)
    }

    /// Goes into the room with this id, which is from the list.
    pub fn join(
        server: &str,
        build: u64,
        room: u64,
        pass: Pass,
        name: &str,
    ) -> std::io::Result<Self> {
        let mut party = Self::new(server, build, name, pass.code);
        party.search = Some(Search::join(server, build, room, pass)?);
        Ok(party)
    }

    fn new(server: &str, build: u64, name: &str, code: u32) -> Self {
        let shared = Shared {
            build,
            place: HOST,
            is_host: false,
            ours: Hello {
                id: random() as u64,
                name: name.to_owned(),
                code,
                team: (0, 0),
                is_ready: false,
                round: 0,
                known: 0,
                local_v4: None,
            },
            links: Vec::new(),
            room: None,
            choices: vec![None; MOST_PLACES],
            own_choice: None,
            packets: VecDeque::new(),
            last_sent: None,
            refused: None,
            mesh: None,
            secrets: BTreeMap::new(),
            turn: 0,
        };
        Self {
            shared: Rc::new(RefCell::new(shared)),
            server: server.to_owned(),
            announced: None,
            search: None,
        }
    }

    /// What the server is to tell others about this room.
    fn announcement(&self) -> Room {
        let mut room = self.announced.clone().expect("only a host announces");
        let shared = self.shared.borrow();
        if let Some(state) = &shared.room {
            let guests = shared.links.iter().filter(|link| link.place.is_some());
            let codes = guests.filter_map(|link| Some(link.hello.as_ref()?.code));
            let invited = codes.filter(|&c| c != 0 && c == room.code).count();
            let (open, reserved) = free_places(state, invited);
            room.members = state.count() as u8;
            (room.open, room.reserved) = (open as u8, reserved as u8);
            room.is_busy = state.phase != Phase::Gathering;
        }
        room
    }

    /// Call every frame, also during a battle. Says whether the room is still
    /// there for this player.
    pub fn update(&mut self) -> bool {
        self.shared.borrow_mut().update();
        if self.announced.is_some() {
            let room = self.announcement();
            let build = self.shared.borrow().build;
            if let Some(search) = &mut self.search {
                search.set_room(room.clone());
            }
            if let Some(found) = self.search.as_mut().and_then(Search::update) {
                let link = Link::new(found);
                self.shared.borrow_mut().links.push(link);
                let next = Search::host(&self.server, build, room);
                self.search = next.inspect_err(|e| log::error!("room: {e}")).ok();
            }
            return true;
        }
        if let Some(search) = &mut self.search {
            if let Some(mut found) = search.update() {
                self.search = None;
                let shared = &mut *self.shared.borrow_mut();
                shared.mesh = Some(Mesh::new(std::mem::take(&mut found.lines)));
                shared.ours.local_v4 = found.local_v4;
                shared.links.push(Link::new(found));
            } else {
                return !search.status().is_over();
            }
        }
        self.shared.borrow().refused.is_none()
    }

    /// How it goes with the server: for a host, whether others can come, and
    /// for a guest, why they can't get in.
    pub fn status(&self) -> Status {
        match (self.shared.borrow().refused, &self.search) {
            (Some(Refusal::Full), _) => Status::RoomFull,
            (Some(Refusal::Busy), _) => Status::RoomBusy,
            (Some(Refusal::Gone), _) => Status::RoomGone,
            (None, Some(search)) => search.status(),
            (None, None) => Status::Connecting,
        }
    }

    pub fn is_host(&self) -> bool {
        self.announced.is_some()
    }

    /// How it stands. `None` until this player is in.
    pub fn state(&self) -> Option<PartyState> {
        self.shared.borrow().room.clone()
    }

    /// This player's place in the room.
    pub fn place(&self) -> usize {
        self.shared.borrow().place
    }

    pub fn is_ready(&self) -> bool {
        self.shared.borrow().ours.is_ready
    }

    pub fn set_ready(&mut self, is_ready: bool) {
        let shared = &mut *self.shared.borrow_mut();
        shared.ours.is_ready = is_ready;
        shared.last_sent = None;
    }

    /// Goes to another team, if there is a place when the host hears of it.
    pub fn choose_team(&mut self, team: u8) {
        let shared = &mut *self.shared.borrow_mut();
        shared.last_sent = None;
        shared.ours.team = (shared.ours.team.0 + 1, team);
        let (is_host, place) = (shared.is_host, shared.place);
        if let Some(room) = shared.room.as_mut().filter(|_| is_host)
            && room.phase == Phase::Gathering
            && room.has_place(team)
            && let Some(own) = &mut room.members[place]
        {
            own.team = team;
        }
    }

    /// Where this player should be. After a [`Stage::Fight`], it is over once
    /// [`Self::go_back`] says so.
    pub fn stage(&self) -> Stage {
        let shared = self.shared.borrow();
        let (Some(room), Some((lineup, player))) = (&shared.room, shared.own_lineup()) else {
            return Stage::Room;
        };
        let count = lineup.places.len();
        let chosen: Option<Vec<_>> = shared.choices.iter().take(count).cloned().collect();
        let host = lineup.player(HOST).unwrap_or(0);
        match (&room.phase, chosen) {
            (Phase::Fighting(_), Some(chosen)) => Stage::Fight(Box::new(Selected {
                chosen,
                teams: lineup.teams.iter().map(|&t| t.into()).collect(),
                seed: lineup.seed,
                stage_of: lineup.stage_of.into(),
                player,
                room: RoomMatch {
                    players: count,
                    host,
                    departure: match room.settings.leavers {
                        toki_matchmaker::Leavers::Remove => Departure::Remove,
                        toki_matchmaker::Leavers::Cpu => Departure::Cpu,
                    },
                },
            })),
            _ => Stage::Select {
                // A quest has its own. Who draws the lot is only told once it
                // matters.
                picks_stage: room.settings.quest.is_none()
                    && (room.settings.stage == StageSelection::Random || player == host),
            },
        }
    }

    /// Settles what this player wants in the battle.
    pub fn choose(&mut self, chosen: Chosen) {
        let shared = &mut *self.shared.borrow_mut();
        shared.own_choice = Some(chosen);
        shared.last_sent = None;
    }

    /// Whether this player has chosen for the battle.
    pub fn has_chosen(&self) -> bool {
        self.shared.borrow().own_choice.is_some()
    }

    /// This player is back in the room, after a battle or instead of it. For
    /// the host, that ends the battle for all others too.
    pub fn go_back(&mut self) {
        let shared = &mut *self.shared.borrow_mut();
        if shared.is_host {
            shared.end_round();
            return;
        }
        let next = shared.ours.round + 1;
        let round = shared.room.as_ref().map_or(next, |r| next.max(r.round));
        shared.go_on_to(round);
    }

    /// Whether the host is done with the battle that this player is in.
    pub fn is_behind(&self) -> bool {
        let shared = self.shared.borrow();
        let round = shared.room.as_ref().map_or(0, |r| r.round);
        round > shared.ours.round
    }

    /// Follows the others, if they are further. The host cancels a battle that
    /// somebody left before it began.
    pub fn catch_up(&mut self) -> bool {
        let shared = &mut *self.shared.borrow_mut();
        let round = shared.room.as_ref().map_or(0, |r| r.round);
        let is_behind = round > shared.ours.round;
        if is_behind {
            shared.go_on_to(round);
        }
        is_behind
    }

    /// The host sends away whoever plays this fighter.
    pub fn send_away(&mut self, player: usize) {
        let shared = &mut *self.shared.borrow_mut();
        let place = (shared.lineup()).and_then(|l| l.places.get(player).map(|&p| p.into()));
        let is_theirs = |link: &Link| link.place.is_some() && link.place == place;
        if let Some(index) = shared.links.iter().position(is_theirs) {
            shared.refuse(index, Refusal::Gone);
        }
    }

    /// Who of the battle is not in the room any more, by fighter.
    pub fn missing(&self) -> Vec<usize> {
        let shared = self.shared.borrow();
        let (Some(room), Some((lineup, _))) = (&shared.room, shared.own_lineup()) else {
            return Vec::new();
        };
        let places = lineup.places.iter().enumerate();
        let missing = places.filter(|&(_, &place)| room.members[usize::from(place)].is_none());
        missing.map(|(player, _)| player).collect()
    }

    /// The way for the packets of the battle that is on.
    pub fn transport(&self) -> PartyTransport {
        let shared = self.shared.borrow();
        let lineup = shared.own_lineup().map(|(lineup, _)| lineup.places.clone());
        PartyTransport {
            round: shared.ours.round,
            places: lineup.unwrap_or_default(),
            shared: self.shared.clone(),
        }
    }
}

impl Drop for Party {
    fn drop(&mut self) {
        let shared = &*self.shared.borrow();
        for link in &shared.links {
            for _ in 0..3 {
                link.send(&[&[tag::BYE]]);
            }
        }
    }
}

/// The packets of one battle in a [`Party`].
pub struct PartyTransport {
    shared: Rc<RefCell<Shared>>,
    round: u32,
    /// Those of the fighters in the room.
    places: Vec<u8>,
}

impl RoomTransport for PartyTransport {
    fn send(&mut self, to: usize, packet: &[u8]) {
        let shared = self.shared.borrow();
        let place = self.places.get(to).map(|&place| usize::from(place));
        let link = match shared.is_host {
            true => (shared.links.iter()).find(|l| l.place.is_some() && l.place == place),
            false => shared.links.first().filter(|_| place == Some(HOST)),
        };
        let parts = [&[tag::MATCH][..], &self.round.to_le_bytes(), packet];
        if let Some(link) = link {
            link.send(&parts);
        } else if let (Some(mesh), Some(place)) = (&shared.mesh, place) {
            mesh.send(place, &parts.concat());
        }
    }

    fn reaches(&self, to: usize) -> bool {
        let shared = self.shared.borrow();
        let (Some(mesh), Some(&place)) = (&shared.mesh, self.places.get(to)) else {
            return false;
        };
        mesh.reaches(place.into())
    }

    fn receive(&mut self) -> Vec<(usize, Vec<u8>)> {
        let shared = &mut *self.shared.borrow_mut();
        if shared.ours.round != self.round {
            return Vec::new();
        }
        shared.receive();
        shared.packets.drain(..).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_addresses_stay_at_home() {
        let all = |addresses: &[&str]| -> Vec<SocketAddr> {
            addresses.iter().map(|a| a.parse().unwrap()).collect()
        };
        let home = Some("192.168.1.5:9".parse().unwrap());
        let guest = all(&["[2001:db8::1]:1", "192.168.1.5:9", "203.0.113.1:1"]);
        let stranger = all(&["198.51.100.2:2"]);
        let known = all(&["[2001:db8::1]:1", "203.0.113.1:1"]);
        assert_eq!(reachable(&guest, home, &stranger), known);
        // Behind the same router.
        let neighbour = all(&["203.0.113.1:7"]);
        assert_eq!(reachable(&guest, home, &neighbour), guest);
        let seen = all(&["203.0.113.1:1"]);
        let with_home = all(&["203.0.113.1:1", "192.168.1.5:9"]);
        assert_eq!(reachable(&seen, home, &neighbour), with_home);
        // The server is in the same network as everybody.
        let near = all(&["192.168.1.5:9"]);
        assert_eq!(reachable(&near, home, &all(&["192.168.1.6:3"])), near);
    }
}

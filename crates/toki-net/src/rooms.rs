//! Looks up which rooms there are.

use std::time::{Duration, Instant};

use toki_matchmaker::{Filter, MAX_PACKET, RoomList, ToClient, ToServer, socket};

use crate::search::{Contact, FIRST_ASK, NO_SERVER_AFTER, Status};

/// How often the list is asked for again.
const REFRESH: Duration = Duration::from_secs(2);

/// A list of rooms that stays up to date.
pub struct RoomSearch {
    contact: Contact,
    build: u64,
    filter: Filter,
    first: u16,
    /// The last answer.
    rooms: Option<RoomList>,
    status: Status,
    started: Instant,
    last_ask: Option<Instant>,
    last_answer: Option<Instant>,
}

impl RoomSearch {
    /// Lists the rooms of players with this build that `filter` lets through.
    /// Fails if this machine can't open a socket at all.
    pub fn new(server: &str, build: u64, filter: Filter) -> std::io::Result<Self> {
        Ok(Self {
            contact: Contact::new(server)?,
            build,
            filter,
            first: 0,
            rooms: None,
            status: Status::Asking,
            started: Instant::now(),
            last_ask: None,
            last_answer: None,
        })
    }

    pub fn status(&self) -> Status {
        self.status
    }

    /// The rooms, once there is an answer.
    pub fn rooms(&self) -> Option<&RoomList> {
        self.rooms.as_ref()
    }

    /// Goes on to those from this one on. Until they are here, the last ones
    /// stay.
    pub fn turn_to(&mut self, first: u16) {
        self.first = first;
        self.refresh();
    }

    /// Asks again right away.
    pub fn refresh(&mut self) {
        self.last_ask = None;
    }

    /// Call every frame.
    pub fn update(&mut self) {
        if self.contact.note_server() {
            self.status = Status::BadAddress;
        }
        self.receive();
        // Faster as long as there is nothing to see.
        let interval = match &self.rooms {
            Some(rooms) if rooms.first == self.first => REFRESH,
            _ => FIRST_ASK,
        };
        if !self.contact.is_known()
            || self.status.is_over()
            || self.last_ask.is_some_and(|t| t.elapsed() < interval)
        {
            return;
        }
        self.last_ask = Some(Instant::now());
        if self.last_answer.unwrap_or(self.started).elapsed() >= NO_SERVER_AFTER {
            self.status = Status::NoServer;
            // They may be gone by now.
            self.rooms = None;
        }
        for index in 0..self.contact.families.len() {
            self.ask_over(index);
        }
    }

    fn ask_over(&self, index: usize) {
        let family = &self.contact.families[index];
        family.tell_server(&ToServer::List {
            cookie: family.cookie,
            build: self.build,
            filter: self.filter,
            first: self.first,
        });
    }

    fn receive(&mut self) {
        let mut buffer = [0; MAX_PACKET];
        for index in 0..self.contact.families.len() {
            while let Some((from, packet)) =
                socket::receive(&self.contact.families[index].socket, &mut buffer)
            {
                if self.contact.families[index].server != Some(from) {
                    continue;
                }
                match ToClient::decode(packet) {
                    Some(ToClient::Challenge { cookie }) => {
                        self.contact.families[index].cookie = cookie;
                        self.ask_over(index);
                    }
                    Some(ToClient::Rooms(rooms)) => {
                        self.last_answer = Some(Instant::now());
                        self.status = match rooms.only_other_builds {
                            true => Status::OnlyOtherBuilds,
                            false => Status::Waiting,
                        };
                        // Otherwise it is for a page that was left.
                        if rooms.first == self.first {
                            self.rooms = Some(rooms);
                        }
                    }
                    Some(ToClient::Outdated { .. }) => self.status = Status::Outdated,
                    _ => {}
                }
            }
        }
    }
}

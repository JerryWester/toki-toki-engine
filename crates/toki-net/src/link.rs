//! Shares one [`Transport`] between the lobby's handshake and GGRS.

use crate::transport::Transport;

/// First byte of every packet.
mod tag {
    /// A setup from a player who still needs ours.
    pub const HELLO: u8 = 1;
    /// A setup sent back for a `HELLO`. Never answered, or two players would
    /// answer each other forever.
    pub const HELLO_BACK: u8 = 2;
    /// A GGRS message.
    pub const GAME: u8 = 3;
}

/// The address GGRS knows the other player by. The link has only one end.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Peer;

pub(crate) struct Link {
    transport: Box<dyn Transport>,
    /// This side's encoded setup.
    hello: Vec<u8>,
    /// The other side's, once the match is on.
    accepted: Option<Vec<u8>>,
}

impl Link {
    pub fn new(transport: Box<dyn Transport>, hello: Vec<u8>) -> Self {
        Self {
            transport,
            hello,
            accepted: None,
        }
    }

    /// From here on, only the player who sent `hello` gets an answer. Someone
    /// who restarted their game has a new setup and cannot rejoin.
    pub fn accept(&mut self, hello: Vec<u8>) {
        self.accepted = Some(hello);
    }

    pub fn send_hello(&mut self) {
        self.send(tag::HELLO, &self.hello.clone());
    }

    fn send(&mut self, tag: u8, body: &[u8]) {
        let mut packet = Vec::with_capacity(1 + body.len());
        packet.push(tag);
        packet.extend_from_slice(body);
        self.transport.send(&packet);
    }

    /// Answers hellos, and returns the setups and GGRS messages that arrived.
    pub fn receive(&mut self) -> (Vec<Vec<u8>>, Vec<ggrs::Message>) {
        let mut hellos = Vec::new();
        let mut messages = Vec::new();
        for packet in self.transport.receive() {
            let Some((&tag, body)) = packet.split_first() else {
                continue;
            };
            match tag {
                tag::HELLO | tag::HELLO_BACK => {
                    let known = self.accepted.as_deref().is_none_or(|a| a == body);
                    if tag == tag::HELLO && known {
                        self.send(tag::HELLO_BACK, &self.hello.clone());
                    }
                    hellos.push(body.to_vec());
                }
                tag::GAME => messages.extend(bincode::deserialize::<ggrs::Message>(body)),
                _ => {}
            }
        }
        (hellos, messages)
    }
}

impl ggrs::NonBlockingSocket<Peer> for Link {
    fn send_to(&mut self, msg: &ggrs::Message, _: &Peer) {
        let body = bincode::serialize(msg).expect("GGRS messages always serialize");
        self.send(tag::GAME, &body);
    }

    fn receive_all_messages(&mut self) -> Vec<(Peer, ggrs::Message)> {
        // The other player asks again if our answer got lost, even once this
        // side is already in the match.
        let (_, messages) = self.receive();
        messages.into_iter().map(|m| (Peer, m)).collect()
    }
}

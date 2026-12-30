//! The handshake before a match.

use std::time::Duration;

use toki_sim::BattleWorld;
use web_time::Instant;

use crate::link::Link;
use crate::session::{Session, SessionConfig, SessionError};
use crate::setup::{MatchSetup, SetupError};
use crate::transport::Transport;

const HELLO_INTERVAL: Duration = Duration::from_millis(100);

/// Waits for the other player and compares setups. Either side can come
/// first, and there is no time limit.
pub struct Lobby {
    link: Link,
    ours: MatchSetup,
    /// The other player's setup, as received and decoded.
    theirs: Option<(Vec<u8>, MatchSetup)>,
    last_hello: Option<Instant>,
}

impl Lobby {
    pub fn new(transport: impl Transport + 'static, setup: MatchSetup) -> Self {
        assert!(setup.player < crate::PLAYERS, "player is 0 or 1");
        Self {
            link: Link::new(Box::new(transport), setup.encode()),
            ours: setup,
            theirs: None,
            last_hello: None,
        }
    }

    /// Call every frame. `Ok(true)` means [`Self::start`] can go ahead. After
    /// an error, keep polling: the other player may fix their side and
    /// restart, and they need our answers to see what is wrong.
    pub fn poll(&mut self) -> Result<bool, SetupError> {
        let mut result = Ok(());
        let (hellos, _) = self.link.receive();
        for bytes in hellos {
            let Some(decoded) = MatchSetup::decode(&bytes) else {
                continue;
            };
            if (decoded.as_ref()).is_ok_and(|s| s.player >= crate::PLAYERS) {
                continue;
            }
            match decoded.and_then(|s| self.ours.check(&s).map(|()| s)) {
                Ok(setup) => {
                    self.theirs = Some((bytes, setup));
                    result = Ok(());
                }
                Err(e) => {
                    self.theirs = None;
                    result = Err(e);
                }
            }
        }
        if self.theirs.is_none()
            && self
                .last_hello
                .is_none_or(|t| t.elapsed() >= HELLO_INTERVAL)
        {
            self.link.send_hello();
            self.last_hello = Some(Instant::now());
        }
        result.map(|()| self.theirs.is_some())
    }

    /// Applies both setups to `world`, a battle freshly loaded on the agreed
    /// stage, and starts the session. Fails if [`Self::poll`] has not
    /// returned `Ok(true)`.
    pub fn start(
        mut self,
        world: &mut BattleWorld,
        config: SessionConfig,
    ) -> Result<Session, SessionError> {
        let Some((bytes, theirs)) = self.theirs.take() else {
            return Err(SessionError::NoPeer);
        };
        let setup = self.ours.agree(&theirs);
        setup.apply(world);
        self.link.accept(bytes);
        Session::new(self.link, setup, config)
    }
}

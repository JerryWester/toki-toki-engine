//! What both players have to agree on before the first tick.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use toki_sim::pad::{Action, Binding, PadLayout, Press};
use toki_sim::scenario::{ScriptedInputs, demo_world};
use toki_sim::{Ending, Fighter, FlickAssist, Homebrew, Simulation};

use crate::replay::ReplaySetup;

/// Bump when the packets or the setup change shape.
pub(crate) const PROTOCOL: u16 = 10;
const MAGIC: [u8; 4] = *b"TOKI";
/// More never play together.
const MOST_PLAYERS: usize = 6;

/// One player's settings that the sim reads.
///
/// Every per-player option that changes how the sim behaves belongs here, or
/// the two machines simulate different fights.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Controls {
    pub layout: PadLayout,
    pub flick_assist: FlickAssist,
    /// Applies to this player's own fighter only.
    pub homebrew: Homebrew,
}

/// One player's half of the match setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MatchSetup {
    /// The fighter this player drives.
    pub player: usize,
    /// Stage code; both players must have loaded the same one.
    pub stage: String,
    pub controls: Controls,
    /// Any number that differs between matches. The battle seed comes from
    /// both players' numbers.
    pub seed_share: u32,
}

/// Why two players cannot play together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupError {
    Protocol {
        ours: u16,
        theirs: u16,
    },
    /// The two builds' sims give different results for the same inputs.
    DifferentSim,
    SamePlayer(usize),
    Stage {
        ours: String,
        theirs: String,
    },
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protocol { ours, theirs } => write!(
                f,
                "the other player's build speaks protocol {theirs}, this one {ours}"
            ),
            Self::DifferentSim => write!(
                f,
                "the other player's build simulates battles differently; use the same version"
            ),
            Self::SamePlayer(p) => write!(f, "both players are set to player {}", p + 1),
            Self::Stage { ours, theirs } => {
                write!(
                    f,
                    "the other player loaded stage {theirs}, this side {ours}"
                )
            }
        }
    }
}

impl std::error::Error for SetupError {}

#[derive(Serialize, Deserialize)]
struct WireSetup {
    sim: u64,
    player: u8,
    stage: String,
    seed_share: u32,
    controls: WireControls,
}

/// [`Controls`] as they are sent and saved.
#[derive(Serialize, Deserialize)]
pub(crate) struct WireControls {
    /// Index into [`FlickAssist::ALL`].
    flick_assist: u8,
    no_turn_around: bool,
    keep_strafing: bool,
    bindings: Vec<WireBinding>,
}

#[derive(Serialize, Deserialize)]
struct WireBinding {
    /// Index into [`Action::ALL`].
    action: u8,
    pad: u32,
    with: u32,
    without: u32,
    press: WirePress,
}

#[derive(Serialize, Deserialize)]
enum WirePress {
    Held,
    HeldFor(u16),
    Tap(u16),
}

impl Controls {
    pub(crate) fn to_wire(&self) -> WireControls {
        let Homebrew {
            no_turn_around,
            keep_strafing,
        } = self.homebrew;
        let bindings = self
            .layout
            .bindings()
            .iter()
            .map(|b| WireBinding {
                action: Action::ALL
                    .iter()
                    .position(|a| *a == b.action)
                    .expect("Action::ALL lists every action") as u8,
                pad: b.pad,
                with: b.with,
                without: b.without,
                press: match b.press {
                    Press::Held => WirePress::Held,
                    Press::HeldFor(n) => WirePress::HeldFor(n),
                    Press::Tap(n) => WirePress::Tap(n),
                },
            })
            .collect();
        WireControls {
            flick_assist: FlickAssist::ALL
                .iter()
                .position(|a| *a == self.flick_assist)
                .expect("FlickAssist::ALL lists every kind") as u8,
            no_turn_around,
            keep_strafing,
            bindings,
        }
    }

    /// `None` if an action or a kind of flick does not exist.
    pub(crate) fn from_wire(wire: &WireControls) -> Option<Self> {
        let bindings = wire
            .bindings
            .iter()
            .map(|b| {
                Some(Binding {
                    action: *Action::ALL.get(b.action as usize)?,
                    pad: b.pad,
                    with: b.with,
                    without: b.without,
                    press: match b.press {
                        WirePress::Held => Press::Held,
                        WirePress::HeldFor(n) => Press::HeldFor(n),
                        WirePress::Tap(n) => Press::Tap(n),
                    },
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            layout: PadLayout::new(bindings),
            flick_assist: *FlickAssist::ALL.get(usize::from(wire.flick_assist))?,
            homebrew: Homebrew {
                no_turn_around: wire.no_turn_around,
                keep_strafing: wire.keep_strafing,
            },
        })
    }

    pub(crate) fn apply(&self, fighter: &mut Fighter) {
        fighter.set_controls(Arc::new(self.layout.clone()), self.flick_assist);
        fighter.homebrew = self.homebrew;
    }
}

impl MatchSetup {
    pub(crate) fn encode(&self) -> Vec<u8> {
        let wire = WireSetup {
            sim: sim_fingerprint(),
            player: self.player as u8,
            stage: self.stage.clone(),
            seed_share: self.seed_share,
            controls: self.controls.to_wire(),
        };
        let mut out = MAGIC.to_vec();
        out.extend(PROTOCOL.to_le_bytes());
        out.extend(bincode::serialize(&wire).expect("a setup always serializes"));
        out
    }

    /// `None` if this is not a setup at all.
    pub(crate) fn decode(bytes: &[u8]) -> Option<Result<Self, SetupError>> {
        let rest = bytes.strip_prefix(&MAGIC)?;
        let (version, rest) = rest.split_first_chunk::<2>()?;
        let theirs = u16::from_le_bytes(*version);
        if theirs != PROTOCOL {
            return Some(Err(SetupError::Protocol {
                ours: PROTOCOL,
                theirs,
            }));
        }
        let wire: WireSetup = bincode::deserialize(rest).ok()?;
        if wire.sim != sim_fingerprint() {
            return Some(Err(SetupError::DifferentSim));
        }
        if usize::from(wire.player) >= MOST_PLAYERS {
            return None;
        }
        Some(Ok(Self {
            player: wire.player as usize,
            stage: wire.stage,
            controls: Controls::from_wire(&wire.controls)?,
            seed_share: wire.seed_share,
        }))
    }

    /// Checks the other player's setup against this one.
    pub(crate) fn check(&self, theirs: &Self) -> Result<(), SetupError> {
        if self.player == theirs.player {
            return Err(SetupError::SamePlayer(self.player));
        }
        if self.stage != theirs.stage {
            return Err(SetupError::Stage {
                ours: self.stage.clone(),
                theirs: theirs.stage.clone(),
            });
        }
        Ok(())
    }

    /// What the battle starts from, the same on both machines but for the
    /// player.
    pub(crate) fn agree(&self, theirs: &Self) -> ReplaySetup {
        let (first, second) = if self.player < theirs.player {
            (self, theirs)
        } else {
            (theirs, self)
        };
        ReplaySetup {
            stage: self.stage.clone(),
            seed: agreed_seed(&[first.seed_share, second.seed_share]),
            player: self.player,
            controls: vec![first.controls.clone(), second.controls.clone()],
            ending: Some(Ending::Online),
            ai: vec![None; crate::PLAYERS],
            fighters: None,
            teams: vec![1; crate::PLAYERS],
        }
    }
}

/// The seed that comes of all players' numbers, in the order of the players.
pub(crate) fn agreed_seed(shares: &[u32]) -> u32 {
    // Each one is turned by another number of bits.
    let turned = |(i, share): (u32, &u32)| share.rotate_left(16 * i + i / 2 * 5);
    (0..).zip(shares).map(turned).fold(0, |a, b| a ^ b)
}

/// A checksum of what this build's sim makes of two seconds of scripted
/// fighting. Builds that disagree here would desync.
pub(crate) fn sim_fingerprint() -> u64 {
    static FINGERPRINT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *FINGERPRINT.get_or_init(|| {
        let mut world = demo_world(true);
        let mut inputs = ScriptedInputs::new(1, crate::PLAYERS);
        for _ in 0..120 {
            world.advance(&inputs.next_tick());
        }
        world.checksum()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(player: usize) -> MatchSetup {
        MatchSetup {
            player,
            stage: "BFcel".to_owned(),
            controls: Controls::default(),
            seed_share: 7 + player as u32,
        }
    }

    #[test]
    fn setup_survives_the_wire() {
        let mut s = setup(1);
        s.controls.homebrew.keep_strafing = true;
        s.controls.layout = PadLayout::new([
            Binding::held(Action::Light, 1),
            Binding {
                with: 2,
                without: 4,
                press: Press::Tap(9),
                ..Binding::held(Action::FlickForward, 8)
            },
            Binding {
                press: Press::HeldFor(3),
                ..Binding::held(Action::UltMod, 16)
            },
        ]);
        for flick_assist in FlickAssist::ALL {
            s.controls.flick_assist = flick_assist;
            assert_eq!(MatchSetup::decode(&s.encode()), Some(Ok(s.clone())));
        }
    }

    #[test]
    fn garbage_is_not_a_setup() {
        let good = setup(0).encode();
        assert_eq!(MatchSetup::decode(b""), None);
        assert_eq!(MatchSetup::decode(b"hello there"), None);
        for len in 0..good.len() {
            assert_eq!(MatchSetup::decode(&good[..len]), None, "cut to {len} bytes");
        }
    }

    #[test]
    fn other_builds_are_turned_away() {
        let mut protocol = setup(0).encode();
        protocol[4] += 1;
        assert!(matches!(
            MatchSetup::decode(&protocol),
            Some(Err(SetupError::Protocol { .. }))
        ));
        let mut sim = setup(0).encode();
        sim[6] ^= 1;
        assert_eq!(
            MatchSetup::decode(&sim),
            Some(Err(SetupError::DifferentSim))
        );
    }

    #[test]
    fn both_sides_build_the_same_world() {
        let (mut a, b) = (setup(0), setup(1));
        a.controls.flick_assist = FlickAssist::Lenient;
        let mut worlds = [demo_world(false), demo_world(false)];
        a.agree(&b).apply(&mut worlds[0]);
        b.agree(&a).apply(&mut worlds[1]);
        assert_eq!(worlds[0].checksum(), worlds[1].checksum());
        assert_ne!(worlds[0].checksum(), demo_world(false).checksum());
    }
}

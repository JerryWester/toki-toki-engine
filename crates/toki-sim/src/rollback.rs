//! Rollback support: the [`Simulation`] contract and a [`SyncTest`] harness.
//!
//! Rollback netcode predicts a remote player's input, simulates ahead, and
//! when the real input arrives restores an older snapshot and re-simulates
//! the frames since. That only works if (1) a snapshot captures *all* state,
//! and (2) simulating the same frames from the same snapshot always gives
//! bit-identical results. [`SyncTest`] checks both on every frame, the same
//! way GGPO's and GGRS's sync-test sessions do, without any networking.

use std::collections::VecDeque;
use std::fmt;

/// A deterministic, snapshot-able simulation.
///
/// `Clone` is the snapshot: it must copy every piece of state that affects
/// later frames. Static data (stage collision, parsed character files) should
/// sit behind an `Arc` so that cloning stays cheap.
pub trait Simulation: Clone {
    type Input: Copy + PartialEq;

    /// Advances exactly one tick with one input per player slot.
    fn advance(&mut self, inputs: &[Self::Input]);

    /// Checksum over all rolled-back state (see [`crate::checksum`]).
    fn checksum(&self) -> u64;
}

/// A mismatch between the first simulation of a frame and its re-simulation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Desync {
    /// Frame (counted from 1 for the first advance) whose state differed.
    pub frame: u64,
    pub expected: u64,
    pub actual: u64,
}

impl fmt::Display for Desync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "desync at frame {}: first simulation checksum {:#018x}, re-simulation {:#018x}",
            self.frame, self.expected, self.actual
        )
    }
}

impl std::error::Error for Desync {}

struct Recorded<S: Simulation> {
    before: S,
    inputs: Vec<S::Input>,
    checksum_after: u64,
}

/// Rolls back `check_distance` frames after every advance and re-simulates
/// them, comparing each re-simulated frame's checksum with the original.
pub struct SyncTest<S: Simulation> {
    current: S,
    frame: u64,
    check_distance: usize,
    history: VecDeque<Recorded<S>>,
}

impl<S: Simulation> SyncTest<S> {
    /// `check_distance` is how many frames to roll back each tick. GGRS
    /// defaults to 2; 8 matches the deepest rollback we plan to allow online.
    pub fn new(initial: S, check_distance: usize) -> Self {
        assert!(check_distance > 0, "check_distance must be at least 1");
        Self {
            current: initial,
            frame: 0,
            check_distance,
            history: VecDeque::with_capacity(check_distance + 1),
        }
    }

    pub fn state(&self) -> &S {
        &self.current
    }

    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// Advances one frame, then re-simulates the last `check_distance` frames
    /// from their snapshot. Returns the new frame's checksum.
    pub fn advance(&mut self, inputs: &[S::Input]) -> Result<u64, Desync> {
        let before = self.current.clone();
        self.current.advance(inputs);
        self.frame += 1;
        let checksum_after = self.current.checksum();

        self.history.push_back(Recorded {
            before,
            inputs: inputs.to_vec(),
            checksum_after,
        });
        if self.history.len() > self.check_distance {
            self.history.pop_front();
        }

        // Restore the oldest snapshot and replay everything since.
        let first_frame = self.frame + 1 - self.history.len() as u64;
        let mut replay = self.history[0].before.clone();
        for (offset, rec) in self.history.iter().enumerate() {
            replay.advance(&rec.inputs);
            let actual = replay.checksum();
            if actual != rec.checksum_after {
                return Err(Desync {
                    frame: first_frame + offset as u64,
                    expected: rec.checksum_after,
                    actual,
                });
            }
        }
        Ok(checksum_after)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sim with hidden state that `Clone` does not capture, to prove the
    /// harness catches it.
    #[derive(Debug)]
    struct Leaky {
        value: u64,
        hidden: std::rc::Rc<std::cell::Cell<u64>>,
    }

    impl Clone for Leaky {
        fn clone(&self) -> Self {
            // Shares `hidden` instead of copying it: a broken snapshot.
            Self {
                value: self.value,
                hidden: self.hidden.clone(),
            }
        }
    }

    impl Simulation for Leaky {
        type Input = u8;
        fn advance(&mut self, inputs: &[u8]) {
            self.hidden.set(self.hidden.get() + 1);
            self.value = self.value.wrapping_mul(31) + inputs[0] as u64 + self.hidden.get();
        }
        fn checksum(&self) -> u64 {
            self.value
        }
    }

    #[test]
    fn detects_state_missing_from_snapshot() {
        let sim = Leaky {
            value: 1,
            hidden: Default::default(),
        };
        let mut t = SyncTest::new(sim, 2);
        let err = (0..10).find_map(|i| t.advance(&[i]).err());
        assert!(err.is_some(), "leaky snapshot should desync");
    }

    #[derive(Debug, Clone)]
    struct Counter(u64);

    impl Simulation for Counter {
        type Input = u8;
        fn advance(&mut self, inputs: &[u8]) {
            self.0 = self.0.wrapping_mul(31) + inputs[0] as u64;
        }
        fn checksum(&self) -> u64 {
            self.0
        }
    }

    #[test]
    fn passes_a_deterministic_sim() {
        let mut t = SyncTest::new(Counter(1), 8);
        for i in 0..100u8 {
            t.advance(&[i]).unwrap();
        }
        assert_eq!(t.frame(), 100);
    }
}

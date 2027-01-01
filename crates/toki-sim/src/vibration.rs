//! What makes a player's gamepad shake, how strongly and for how long.
//!
//! Ported from the decomp's `MobActionVibration` and `CVibration`
//! (`src/DBXV2/Game/Battle`, `Game/Common/Pad`) and, for the functions of
//! moves, from `DBXV2.exe` 0x1400fd2a2. Like the cameras it only watches the
//! battle and is not part of its state.
//!
//! Not ported: the vibration of cutscenes (0x1401877ca).

use std::sync::Arc;

use toki_formats::vibration::{VibrationEntry, VibrationTable};

use crate::camera_effects::kind;
use crate::mob_action::{Trigger, functions};
use crate::{BattleWorld, FIXED_DT, Fighter, MobStateId};

/// Rows of [`VibrationTable::levels`].
pub const STRONG: usize = 0;
pub const MIDDLE: usize = 1;
pub const WEAK: usize = 2;

/// No vibration is longer, in seconds.
const LONGEST: f32 = 5.0;
/// Entries of the table: hits count from here, by their kind of camera.
const FIRST_HIT: usize = 0x33;
const KO: usize = 0x42;
/// Hits with these kinds of camera shake the pad of whoever lands them, and
/// with these that of whoever takes them.
const LANDED: [u16; 6] = [
    kind::SHAKE_WEAK,
    kind::SHAKE_MIDDLE,
    kind::SHAKE_STRONG,
    kind::SHAKE_FAINT,
    kind::SHAKE_VIOLENT,
    kind::FIXED,
];
const TAKEN: [u16; 8] = [
    kind::SHAKE_WEAK,
    kind::SHAKE_MIDDLE,
    kind::SHAKE_STRONG,
    kind::SHAKE_FAINT,
    kind::SHAKE_VIOLENT,
    kind::HIT,
    kind::THROW,
    kind::BACK,
];

/// A vibration that is asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pulse {
    pub strength: usize,
    pub seconds: f32,
}

/// The vibration of one player's gamepad.
#[derive(Debug, Clone, Default)]
pub struct Vibration {
    table: Arc<VibrationTable>,
    /// What runs, and for how many seconds it has.
    running: Option<Pulse>,
    elapsed: f32,
    /// The entry that waits for its delay, and the seconds it has waited.
    waiting: Option<(VibrationEntry, f32)>,
    /// What was seen of the fighter last.
    state: usize,
    ko: bool,
    action: (u32, i32),
}

impl Vibration {
    pub fn set_table(&mut self, table: Arc<VibrationTable>) {
        self.table = table;
    }

    /// Ends everything. What `player` does already starts nothing.
    pub fn reset(&mut self, world: &BattleWorld, player: usize) {
        *self = Self {
            table: Arc::clone(&self.table),
            ..Self::default()
        };
        if let Some(fighter) = world.fighters.get(player) {
            self.state = state_entry(fighter);
            self.ko = fighter.stats.ko;
            self.action = action_of(fighter);
        }
    }

    /// How strong the large motor on the left and the small one on the right
    /// run now, from 0 to 1.
    pub fn levels(&self) -> (f32, f32) {
        let running = self.running.map(|pulse| self.table.levels(pulse.strength));
        running.unwrap_or_default()
    }

    /// Lets time pass (`CVibration`, 0x1402ef980). Not while the battle is
    /// paused, so that the rest comes afterwards.
    pub fn run(&mut self, seconds: f32) {
        let Some(pulse) = self.running else {
            return;
        };
        self.elapsed += seconds;
        if self.elapsed >= pulse.seconds.min(LONGEST) {
            self.running = None;
        }
    }

    /// The last one counts. As in the game it takes over the time of the one
    /// before, and so ends sooner if that still runs.
    fn start(&mut self, pulse: Pulse) {
        if self.running.replace(pulse).is_none() {
            self.elapsed = 0.0;
        }
    }

    /// Looks at the last tick of the battle. `shakes` are those of the camera,
    /// if it follows `player`.
    pub fn watch(&mut self, world: &BattleWorld, player: usize, shakes: &[Pulse]) {
        let Some(fighter) = world.fighters.get(player) else {
            return;
        };
        for pulse in shakes {
            self.start(*pulse);
        }
        self.watch_functions(fighter);

        // `MobActionVibration::Update`.
        if let Some((entry, waited)) = &mut self.waiting {
            *waited += FIXED_DT;
            if *waited > f32::from(entry.delay) * FIXED_DT {
                let pulse = Pulse {
                    strength: entry.strength,
                    seconds: f32::from(entry.duration) * FIXED_DT,
                };
                self.waiting = None;
                self.start(pulse);
            }
        }
        let state = state_entry(fighter);
        if std::mem::replace(&mut self.state, state) != state {
            self.wait_for(state);
        }

        for hit in &world.hits {
            let damage = world.hit_damage(hit);
            let Some(kind) = damage.and_then(|d| u16::try_from(d.camera_kind).ok()) else {
                continue;
            };
            if hit.attacker == player && LANDED.contains(&kind)
                || hit.victim == player && TAKEN.contains(&kind)
            {
                self.wait_for(FIRST_HIT + usize::from(kind));
            }
        }
        if !std::mem::replace(&mut self.ko, fighter.stats.ko) && self.ko {
            self.wait_for(KO);
        }
    }

    /// Takes the place of an entry that still waits.
    fn wait_for(&mut self, id: usize) {
        if let Some(entry) = self.table.entry(id) {
            self.waiting = Some((entry, 0.0));
        }
    }

    /// Type 0x0f functions of the fighter's move.
    fn watch_functions(&mut self, fighter: &Fighter) {
        let now = action_of(fighter);
        let before = std::mem::replace(&mut self.action, now);
        // Hitstop holds the frame.
        if now == before {
            return;
        }
        let action = &fighter.mob_action;
        let Some(entry) = action.entry() else {
            return;
        };
        let from = match now.0 == before.0 {
            true => action.prev_frame(),
            false => -1,
        };
        for item in entry.functions() {
            let strength = match item.func_type {
                functions::VIBRATE_WEAK => WEAK,
                functions::VIBRATE_MIDDLE => MIDDLE,
                functions::VIBRATE_STRONG => STRONG,
                _ => continue,
            };
            if action.trigger_from(from, now.1, &item.hdr) == Trigger::Enter {
                self.start(Pulse {
                    strength,
                    seconds: f32::from(item.hdr.duration as u16) * FIXED_DT,
                });
            }
        }
    }
}

fn action_of(fighter: &Fighter) -> (u32, i32) {
    let action = &fighter.mob_action;
    (action.starts(), action.raw_frame())
}

/// The table's entry for the state of a fighter
/// (`MobActionVibration::MapState`), 0 for none.
fn state_entry(fighter: &Fighter) -> usize {
    // Hard landings, which bounce.
    const BOUNCES: [i32; 2] = [0x4c, 0x4d];
    let state = fighter.state.id;
    if state == MobStateId::Bound && !BOUNCES.contains(&fighter.mob_action.action_id()) {
        return 0;
    }
    match state as usize {
        state @ 0x01..=0x06 => state,
        0x08 | 0x0b => 0x07,
        0x09 => 0x08,
        0x0c => 0x02,
        0x0d => 0x09,
        state @ 0x0e..=0x17 => state - 0x04,
        state @ 0x1f..=0x24 => state - 0x0b,
        state @ 0x26..=0x2a => state - 0x0c,
        0x2b..=0x2d => 0x1f,
        state @ 0x2e..=0x2f => state - 0x0e,
        state @ 0x33..=0x41 => state - 0x11,
        0x42 | 0x55 => 0x31,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::bac::{BacFunction, BacItemHeader, BacTypeItems};
    use toki_formats::bdm::{damage_type, state_index};

    use super::*;
    use crate::PlayerInput;
    use crate::damage::tests::{build_bdm, combat_world, write_sub};

    /// Strength n runs the left motor at n + 1 tenths. Every entry lasts ten
    /// frames, with a strength of its own.
    fn table(ids: &[usize]) -> Arc<VibrationTable> {
        let mut data = vec![0xff; 0x140];
        data[..4].copy_from_slice(b"#BCV");
        for strength in 1..=6 {
            data.extend((strength as f32 / 10.0).to_le_bytes());
            data.extend([0; 4]);
        }
        for (i, id) in ids.iter().enumerate() {
            data[0x20 + id * 4..][..4].fill(0);
            data.extend([0, 0, 0, 0, 10, 0, 0, 0, i as u8, 0, 0, 0]);
        }
        Arc::new(VibrationTable::parse(&data).unwrap())
    }

    fn watching(w: &BattleWorld, player: usize, ids: &[usize]) -> Vibration {
        let mut v = Vibration::default();
        v.set_table(table(ids));
        v.reset(w, player);
        v
    }

    /// The left motor over the next ticks.
    fn run(v: &mut Vibration, w: &mut BattleWorld, player: usize, ticks: usize) -> Vec<f32> {
        let mut levels = Vec::new();
        for _ in 0..ticks {
            v.run(FIXED_DT);
            w.step(&[PlayerInput::default(); 2]);
            v.watch(w, player, &[]);
            levels.push(v.levels().0);
        }
        levels
    }

    fn count(levels: &[f32], level: f32) -> usize {
        levels.iter().filter(|l| **l == level).count()
    }

    #[test]
    fn a_new_vibration_takes_over_the_time_of_the_last() {
        let w = BattleWorld::new_training_arena();
        let mut v = watching(&w, 0, &[]);
        let pulse = |strength, seconds| Pulse { strength, seconds };
        v.watch(&w, 0, &[pulse(STRONG, 1.0)]);
        v.run(0.5);
        assert_eq!(v.levels().0, 0.1);
        v.watch(&w, 0, &[pulse(WEAK, 0.75)]);
        assert_eq!(v.levels().0, 0.3);
        v.run(0.25);
        assert_eq!(v.levels(), (0.0, 0.0));
        // None goes on for more than five seconds.
        v.watch(&w, 0, &[pulse(MIDDLE, 60.0)]);
        v.run(4.5);
        assert_eq!(v.levels().0, 0.2);
        v.run(0.5);
        assert_eq!(v.levels().0, 0.0);
    }

    #[test]
    fn moves_vibrate_only_for_their_own_fighter() {
        let bdm = build_bdm(64, |_, _, _| {});
        let mut w = combat_world(bdm, |bac| {
            bac.entries[20]
                .types
                .push(BacTypeItems::Function(vec![BacFunction {
                    hdr: BacItemHeader {
                        start_time: 2,
                        duration: 6,
                        ..Default::default()
                    },
                    func_type: functions::VIBRATE_MIDDLE,
                    unk0a: 0,
                    params: [0.0; 5],
                }]));
        });
        let mut both = [watching(&w, 0, &[]), watching(&w, 1, &[])];
        w.fighters[0].enter_skill(20, &Default::default());
        for player in [0, 1] {
            let levels = run(&mut both[player], &mut w.clone(), player, 30);
            let count = count(&levels, 0.2);
            // Sixtieths do not add up to a tenth of a second exactly.
            let is_right = if player == 0 { 6..=7 } else { 0..=0 };
            assert!(is_right.contains(&count), "{player}: {count}");
        }
    }

    #[test]
    fn hits_states_and_knockouts_take_their_entries() {
        // A close view from behind: only for whoever takes the hit.
        let taken = FIRST_HIT + usize::from(kind::BACK);
        let violent = FIRST_HIT + usize::from(kind::SHAKE_VIOLENT);
        for (kind, both) in [(kind::BACK, false), (kind::SHAKE_VIOLENT, true)] {
            let bdm = build_bdm(64, |_, k, raw| {
                if k != state_index::GUARD {
                    let normal = damage_type::NORMAL;
                    write_sub(raw, normal, 50, 0, 0.2, 0.8, 3, 3, [0.0; 3], 0.0, 0x82);
                    raw[0x68] = kind as u8;
                }
            });
            let mut w = combat_world(bdm, |_| {});
            let ids = [taken, violent];
            let mut attacker = watching(&w, 0, &ids);
            let mut victim = watching(&w, 1, &ids);
            w.fighters[0].enter_skill(20, &Default::default());
            let level = if kind == kind::BACK { 0.1 } else { 0.2 };
            let landed = count(&run(&mut attacker, &mut w.clone(), 0, 40), level);
            let got = count(&run(&mut victim, &mut w, 1, 40), level);
            assert!((9..=11).contains(&got), "{got}");
            assert_eq!(landed, if both { got } else { 0 });
        }

        let mut w = BattleWorld::new_training_arena();
        let guard_break = 0x12;
        let mut v = watching(&w, 0, &[guard_break, KO]);
        w.fighters[0].change_state(MobStateId::GuardBreak);
        let levels = run(&mut v, &mut w, 0, 15);
        assert!((9..=11).contains(&count(&levels, 0.1)), "{levels:?}");
        w.fighters[0].knock_out();
        let levels = run(&mut v, &mut w, 0, 15);
        assert!((9..=11).contains(&count(&levels, 0.2)), "{levels:?}");
        // What was so already starts nothing.
        v.reset(&w, 0);
        assert_eq!(run(&mut v, &mut w, 0, 5), [0.0; 5]);
    }
}

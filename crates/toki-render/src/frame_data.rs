//! Frame data of the player's attacks, which training mode shows on request.
//! The game has nothing like it.
//!
//! All of it is counted from what happens in the battle, one tick after the
//! other, so that it is also right for moves that are sped up, that move on
//! when they hit, or that end early. Hit stops are not part of the frames of an
//! attack.

use toki_sim::BattleWorld;
use toki_sim::mob_state::MobStateId;

/// The frames of an attack.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frames {
    /// Before the first one that can hit.
    pub startup: u32,
    /// From the first one that can hit to the last, with any gaps between.
    pub active: u32,
    /// Until the fighter can move or guard. `None` if another attack came first.
    pub recovery: Option<u32>,
}

/// What a tick of the battle means for the frame data.
#[derive(Debug, Clone, Copy, Default)]
struct Tick {
    /// The player carries out an action of an attack or skill.
    acts: bool,
    /// It is the first tick of a new command.
    is_new: bool,
    in_hitstop: bool,
    /// A hitbox is out, or a shot is fired.
    can_hit: bool,
    /// The player hit the opponent, guarded or not.
    has_hit: bool,
    /// The player can move or guard in this tick.
    is_free: bool,
    opponent_is_free: bool,
}

/// The attack that the player carries out.
#[derive(Debug, Clone, Copy, Default)]
struct Attack {
    ticks: u32,
    /// The first and last tick that could hit, from 1.
    active: Option<(u32, u32)>,
    is_over: bool,
}

impl Attack {
    /// Nothing for what cannot hit, such as a step.
    fn frames(&self, is_free: bool) -> Option<Frames> {
        self.active.map(|(first, last)| Frames {
            startup: first - 1,
            active: last - first + 1,
            recovery: is_free.then(|| self.ticks - last),
        })
    }
}

/// The time since the last hit, and when either fighter was free again.
#[derive(Debug, Clone, Copy, Default)]
struct Hit {
    ticks: i32,
    own: Option<i32>,
    opponent: Option<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct FrameData {
    attack: Option<Attack>,
    hit: Option<Hit>,
    /// Of the last attack.
    pub frames: Option<Frames>,
    /// How much earlier than the opponent the player was free after the last
    /// hit. `None` until both are.
    pub advantage: Option<i32>,
    /// The newest shot of the battle when the attack started, and now.
    shots_before: u32,
    newest_shot: u32,
    /// The shots of the attack that could hit so far.
    fired: Vec<u32>,
    /// [`Fighter::can_act`](toki_sim::Fighter::can_act) of both, a tick ago.
    could_act: [bool; 2],
}

impl FrameData {
    pub fn note_tick(&mut self, world: &BattleWorld, player: usize, opponent: Option<usize>) {
        let own = &world.fighters[player];
        // Another button right after the first makes it another move. That is
        // still the same press.
        let window = own.command.multi_button_window();
        let is_joined = (self.attack)
            .is_some_and(|attack| attack.active.is_none() && (attack.ticks as i32) < window);
        // The later parts of a skill follow by themselves, without a button.
        let command = own.command.buffered_result().resolved;
        let has_button = command.is_some_and(|c| c.button_mask != 0);
        let is_new = own.command.is_new_command() && has_button && !is_joined;
        let acts = matches!(own.state.id, MobStateId::Skill | MobStateId::LockSkill);
        if acts && (is_new || self.attack.is_none()) {
            self.shots_before = self.newest_shot;
            self.fired.clear();
        }
        let newest = world.shots.iter().map(|shot| shot.id).max();
        self.newest_shot = self.newest_shot.max(newest.unwrap_or(0));
        // A ball counts when it is fired, a beam for as long as it is there.
        let shots = (world.shots.iter())
            .filter(|s| s.owner == player && s.id > self.shots_before && s.is_attacking());
        let mut fires = false;
        for shot in shots {
            let is_new = !self.fired.contains(&shot.id);
            if is_new {
                self.fired.push(shot.id);
            }
            fires |= is_new || shot.is_beam();
        }
        // Who could do something else in this tick, or does.
        let both = [Some(player), opponent].map(|i| world.fighters.get(i?));
        let could_act = both.map(|f| f.is_some_and(|f| f.can_act()));
        let could_act = std::mem::replace(&mut self.could_act, could_act);
        let is_free = |i: usize| {
            let is_neutral =
                both[i].is_some_and(|f| f.state.id.is_neutral() && !f.damage.in_hitstop);
            is_neutral || could_act[i]
        };
        let [is_free, opponent_is_free] = [0, 1].map(is_free);
        self.note(Tick {
            acts,
            is_new,
            in_hitstop: own.damage.in_hitstop,
            can_hit: own.has_hitbox_out() || fires,
            has_hit: (world.resolved_hits.iter())
                .any(|hit| hit.attacker == player && Some(hit.victim) == opponent),
            is_free,
            opponent_is_free,
        });
    }

    fn note(&mut self, tick: Tick) {
        self.note_advantage(tick);
        if tick.acts
            && (tick.is_new || self.attack.is_none())
            && let Some(last) = self.attack.replace(Attack::default())
            && !last.is_over
        {
            self.frames = last.frames(tick.is_free).or(self.frames);
        }
        let Some(attack) = &mut self.attack else {
            return;
        };
        if !tick.in_hitstop {
            if tick.is_free && !attack.is_over {
                attack.is_over = attack.active.is_some();
                self.frames = attack.frames(true).or(self.frames);
            }
            attack.ticks += 1;
            if tick.acts && tick.can_hit {
                let first = attack.active.map_or(attack.ticks, |(first, _)| first);
                attack.active = Some((first, attack.ticks));
                attack.is_over = false;
            }
        }
        // It ended, or the player was hit out of it.
        if !tick.acts {
            self.attack = None;
        }
    }

    fn note_advantage(&mut self, tick: Tick) {
        if tick.has_hit {
            (self.hit, self.advantage) = (Some(Hit::default()), None);
            return;
        }
        let Some(hit) = &mut self.hit else {
            return;
        };
        hit.ticks += 1;
        if tick.is_free {
            hit.own.get_or_insert(hit.ticks);
        }
        if tick.opponent_is_free {
            hit.opponent.get_or_insert(hit.ticks);
        }
        if let (Some(own), Some(opponent)) = (hit.own, hit.opponent) {
            self.advantage = Some(opponent - own);
            self.hit = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACTS: Tick = Tick {
        acts: true,
        is_new: false,
        in_hitstop: false,
        can_hit: false,
        has_hit: false,
        is_free: false,
        opponent_is_free: true,
    };
    const NEW: Tick = Tick {
        is_new: true,
        ..ACTS
    };
    const ACTIVE: Tick = Tick {
        can_hit: true,
        ..ACTS
    };
    const HIT: Tick = Tick {
        has_hit: true,
        ..ACTIVE
    };
    const STOPPED: Tick = Tick {
        in_hitstop: true,
        can_hit: true,
        opponent_is_free: false,
        ..ACTS
    };
    /// The opponent still reels.
    const STUNNED: Tick = Tick {
        opponent_is_free: false,
        ..ACTS
    };
    const FREE: Tick = Tick {
        acts: false,
        is_free: true,
        ..ACTS
    };

    fn after(ticks: &[Tick]) -> FrameData {
        let mut data = FrameData::default();
        ticks.iter().for_each(|tick| data.note(*tick));
        data
    }

    fn frames(startup: u32, active: u32, recovery: Option<u32>) -> Option<Frames> {
        Some(Frames {
            startup,
            active,
            recovery,
        })
    }

    #[test]
    fn a_miss_has_frames_and_no_advantage() {
        let data = after(&[NEW, ACTS, ACTS, ACTIVE, ACTIVE, ACTS, FREE, FREE]);
        assert_eq!(data.frames, frames(3, 2, Some(1)));
        assert_eq!(data.advantage, None);
    }

    #[test]
    fn hit_stops_are_left_out_of_the_frames() {
        let free = Tick {
            opponent_is_free: false,
            ..FREE
        };
        let ticks = [NEW, HIT, STOPPED, STOPPED, STUNNED, free, free, free, FREE];
        let data = after(&ticks);
        assert_eq!(data.frames, frames(1, 1, Some(1)));
        assert_eq!(data.advantage, Some(3));
        // The other way round, the player is the last one.
        let data = after(&[NEW, HIT, STUNNED, ACTS, ACTS, FREE]);
        assert_eq!(data.advantage, Some(-2));
    }

    #[test]
    fn gaps_between_hits_are_active() {
        let data = after(&[NEW, ACTIVE, ACTS, ACTS, ACTIVE, FREE]);
        assert_eq!(data.frames, frames(1, 4, Some(0)));
    }

    #[test]
    fn the_next_attack_of_a_string_cuts_the_recovery_off() {
        let mut data = after(&[NEW, ACTIVE, STUNNED, NEW]);
        assert_eq!(data.frames, frames(1, 1, None));
        [ACTS, ACTIVE, FREE]
            .into_iter()
            .for_each(|tick| data.note(tick));
        assert_eq!(data.frames, frames(2, 1, Some(0)));
    }

    #[test]
    fn steps_and_attacks_that_are_beaten_keep_the_last_numbers() {
        let mut data = after(&[NEW, ACTIVE, FREE]);
        let last = data.frames;
        [NEW, ACTS, FREE]
            .into_iter()
            .for_each(|tick| data.note(tick));
        assert_eq!(data.frames, last);
        let beaten = Tick {
            acts: false,
            ..ACTS
        };
        [NEW, ACTIVE, ACTS, beaten, FREE]
            .into_iter()
            .for_each(|tick| data.note(tick));
        assert_eq!(data.frames, last);
    }
}

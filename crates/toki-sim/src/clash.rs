//! What the battle does when two equally strong shots end each other.
//!
//! The game keeps the shots that lost in a list (`0x140171480`, called by
//! `BsaRunner::CheckEnd`) and looks through it once per update
//! (`0x140171540`). Both were read from the exe, since the decomp has no code
//! for them.

use glam::Vec3;
use toki_formats::bdm::{BDM_SUB_ENTRY_SIZE, BdmSubEntry, damage_type};

use crate::BattleWorld;
use crate::damage::damage_type_to_state;
use crate::shot::{ShotEffect, ShotEvent};

/// Weaker shots end each other without any of this.
pub(crate) const MIN_POWER: i16 = 100;
/// How close to each other two shots have to lose.
const NEAR: f32 = 0.5;
/// How far the blast reaches from where they met to the middle of a fighter.
const REACH: f32 = 7.5;
const DAMAGE: f32 = 50.0;
/// What is left of a fighter that has less than that.
const LEAST_HEALTH: f32 = 0.1;
/// Ticks until the effect can show again. The blast does not wait for it.
const EFFECT_PAUSE: u8 = 15;
/// In the first package of the common effects.
const EFFECT: i16 = 98;
/// Velocity that the blast throws with, per frame: to the side, up and away.
const LAUNCH: [f32; 3] = [0.0, 0.05, 0.2];

/// A shot that ended because it lost to another one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct LostShot {
    pub shot: u32,
    pub owner: usize,
    pub power: i16,
    /// Where it touched the other one.
    pub point: Vec3,
}

/// Shots that met in one place.
struct Clash {
    /// Owner of the first one.
    owner: usize,
    shot: u32,
    points: Vec<Vec3>,
}

impl Clash {
    fn new(lost: &LostShot) -> Self {
        Self {
            owner: lost.owner,
            shot: lost.shot,
            points: vec![lost.point],
        }
    }

    fn center(&self) -> Vec3 {
        self.points.iter().sum::<Vec3>() / self.points.len() as f32
    }
}

/// Puts together the shots that lost near one of another fighter. A shot that
/// is not near one also starts a clash of its own, as in the game. Shots of
/// different strengths in one tick make the game drop all of them.
fn clashes(lost: &[LostShot]) -> Vec<Clash> {
    let mut found: Vec<Clash> = Vec::new();
    if lost.iter().any(|l| l.power != lost[0].power) {
        return found;
    }
    for l in lost {
        let mut placed = false;
        for i in 0..found.len() {
            if found[i].owner == l.owner {
                continue;
            }
            placed = true;
            if found[i].points.iter().any(|p| p.distance(l.point) <= NEAR) {
                found[i].points.push(l.point);
            } else {
                found.push(Clash::new(l));
            }
        }
        if !placed {
            found.push(Clash::new(l));
        }
    }
    found.retain(|c| c.points.len() >= 2);
    found
}

/// The hit that the game makes up for the blast: every version of it is the
/// same, so a guard does not help.
fn blast() -> BdmSubEntry {
    BdmSubEntry {
        damage_type: damage_type::BLOW_DOWN,
        damage_amount: 0,
        damage_special: 0,
        push_speed: 0.0,
        push_decay: 0.0,
        remote_time: 0,
        launch: LAUNCH,
        launch_accel_y: 0.0,
        pull_time: 0,
        invincible_time: 0,
        status: 0,
        status_time: 0.0,
        mash: 0.0,
        flags: 0,
        hit_stop: 0,
        camera_kind: 0,
        camera_frames: 0,
        raw: [0; BDM_SUB_ENTRY_SIZE],
    }
}

impl BattleWorld {
    /// `0x140171540`: the effect and the blast of the shots that ended each
    /// other this tick. Comes after the hits, of which the blast is one.
    pub(crate) fn update_clashes(&mut self, lost: &[LostShot]) {
        self.clash_pause = self.clash_pause.saturating_sub(1);
        for clash in clashes(lost) {
            let center = clash.center();
            if self.clash_pause == 0 {
                self.clash_pause = EFFECT_PAUSE;
                self.shot_events.push(ShotEvent::Contact {
                    shot: clash.shot,
                    effect: ShotEffect {
                        bank: 0,
                        package_id: 0,
                        effect_id: EFFECT,
                        position: center,
                        direction: Vec3::Y,
                    },
                    surface: None,
                });
            }
            let mut hit = false;
            for victim in 0..self.fighters.len() {
                hit |= self.blast_fighter(victim, center);
            }
            // One that hits somebody is the last.
            if hit {
                break;
            }
        }
    }

    /// Whether the blast at `center` reaches this fighter.
    fn blast_fighter(&mut self, victim: usize, center: Vec3) -> bool {
        let f = &mut self.fighters[victim];
        let way = f.position - center;
        if f.stats.ko || way.length() > REACH {
            return false;
        }
        let armor = f.armor();
        let invincible = f.is_invincible();
        // `Mob::HasBadStatus` is any of the armours, which take the damage too.
        if !invincible && !matches!(armor, Some(1..=7 | 0x0F..=0x19)) {
            // `Mob::Damage`, with nothing to recover from earlier hits. The
            // share to recover is the fighter's defence against ki blast
            // supers: the game passes that value, whatever it was meant to be.
            let share = f.stats.defense_scale.ki_blast_super;
            f.stats.recoverable_hp = DAMAGE * share;
            f.stats.last_damage = DAMAGE;
            f.health -= DAMAGE;
            if f.health < 0.0 {
                f.stats.recoverable_hp = 0.0;
            }
            if f.health <= 0.0 {
                f.health = LEAST_HEALTH;
            }
        }
        let code = damage_type::BLOW_DOWN;
        // Of the hits of one tick, the first with the highest code counts.
        let outdone = self
            .resolved_hits
            .iter()
            .any(|r| r.victim == victim && f.damage.last_bdm_type >= code);
        if invincible || outdone || f.damage.ignores(code) || !f.reacts_to(code, 0) {
            return true;
        }
        f.damage.hit_dir = way.normalize_or_zero();
        f.damage.last_bdm_type = code;
        f.damage.last_bdm_flags = 0;
        f.damage.last_bdm_launch = Vec3::from(LAUNCH);
        f.damage.last_bdm_gravity = 0.0;
        f.damage.last_bdm_status_time = 0.0;
        f.damage.last_bdm_mash = 0.0;
        f.damage.last_bdm_flight_frames = 0.0;
        f.damage.last_bdm_steer_weight = 0.0;
        f.damage.knockback_delay = 0.0;
        f.damage.recovery_lock = 0.0;
        f.damage.down_lock = 0.0;
        f.damage.ground_bounce_lock = 0.0;
        f.damage.vanish_lock = 0.0;
        f.damage.invincible_frames = 0.0;
        // Nobody is the attacker.
        f.stats.last_attacker = None;
        f.stats.combo_count += 1;
        if let Some(state) = damage_type_to_state(code, f) {
            let facing = f.facing;
            f.enter_damage_state(state, &blast(), center, facing, None, &self.terrain);
        }
        true
    }
}

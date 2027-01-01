//! How the upper body turns to the target while the fighter attacks
//! (`Mob::vf41`, `Chara::vf92`, `Chara::LookWithBody`).
//!
//! Items of type 0x0E in the action ask for it. The chest turns up or down
//! to the target, or half way to it from side to side, and everything that
//! hangs on the chest goes with it: the arms, and what starts at the hands.
//!
//! Not modeled: the neck and the head (`Chara::LookWithHead`), and the parts
//! of a target that has several.

use std::f32::consts::{FRAC_PI_4, FRAC_PI_6};

use glam::{Quat, Vec3};
use toki_formats::bac::BacMobStatusFlags;

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::mob_action::Trigger;
use crate::shot::slerp;
use crate::{BattleWorld, math};

/// Bits of [`BacMobStatusFlags`], as `Mob +0x54` has them.
mod flags {
    /// The head follows the target.
    pub const HEAD: u16 = 0x1;
    /// The chest turns up or down to the target.
    pub const UP_DOWN: u16 = 0x2;
    /// The chest turns to the side.
    pub const SIDE: u16 = 0x4;
    /// The chest stays turned as it is.
    pub const HOLD: u16 = 0x10;
    pub const ON_GROUND: u16 = 0x1f;
    pub const IN_AIR: u16 = 0x1d;
}

/// 30 degrees down, 45 up.
const PITCH_LIMITS: (f32, f32) = (-FRAC_PI_6, FRAC_PI_4);
/// `g_chara_body_yaw_limit`.
const YAW_LIMIT: f32 = FRAC_PI_4;
/// Share of the way to the target that the aim goes per frame.
const EASE: f32 = 0.4;
/// Nearer than this the body turns more slowly.
const NEAR: f32 = 2.5;

/// What a fighter keeps about its aim.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Aim {
    flags: u16,
    /// Follows the target's chest (`Chara +0x6f0`).
    point: Option<Vec3>,
    /// How far the target is up or down (`Mob +0x22d8`), which shots add to
    /// their way, and to the side (`Chara +0x6e0`).
    pub pitch: f32,
    yaw: f32,
    /// The turn of the chest so far (`Chara +0x6d0`).
    turn: Quat,
}

impl Default for Aim {
    fn default() -> Self {
        Self {
            flags: 0,
            point: None,
            pitch: 0.0,
            yaw: 0.0,
            turn: Quat::IDENTITY,
        }
    }
}

impl Aim {
    /// What `MobPlayAction` clears.
    pub fn start_action(&mut self) {
        self.flags = 0;
    }
}

impl Checksum for Aim {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            flags,
            point,
            pitch,
            yaw,
            turn,
        } = self;
        flags.checksum(h);
        point.checksum(h);
        pitch.checksum(h);
        yaw.checksum(h);
        for v in turn.to_array() {
            v.checksum(h);
        }
    }
}

impl Fighter {
    /// BAC type 0x0E.
    pub(crate) fn run_status_flags(&mut self, item: &BacMobStatusFlags, trigger: Trigger) {
        match trigger {
            Trigger::Enter | Trigger::Stay => self.aim.flags |= item.flags as u16,
            _ => self.aim.flags &= !(item.flags as u16),
        }
    }

    /// Turns the chest to a target with its chest and feet at these places.
    fn update_aim(&mut self, target: Option<(Vec3, Vec3)>) {
        let mask = if self.in_air() {
            flags::IN_AIR
        } else {
            flags::ON_GROUND
        };
        let set = if target.is_some() {
            self.aim.flags & mask
        } else {
            0
        };
        let holds = set & flags::HOLD != 0;
        match target {
            None => self.aim.point = None,
            Some((chest, _)) if !holds => {
                let old = self.aim.point.unwrap_or(chest);
                self.aim.point = Some(chest * EASE + old * (1.0 - EASE));
            }
            _ => {}
        }

        let goal = self.aim_turn(set, holds);
        let mut rate = if set & flags::HEAD != 0 { 0.7 } else { 0.8 };
        if target.is_some_and(|(_, feet)| feet.distance_squared(self.feet()) < NEAR * NEAR) {
            rate *= 0.75;
        }
        if self.damage.in_hitstop {
            rate = 0.0;
        }
        self.aim.turn = slerp(self.aim.turn, goal, rate * 0.75);
        self.mob_action.chest_bend = if self.aim.turn.dot(Quat::IDENTITY) < 0.999_999_9 {
            self.aim.turn.normalize()
        } else {
            Quat::IDENTITY
        };
    }

    /// The turn of the chest, in its own axes, that points it at the target
    /// (`Chara::AddBodyPitch`, `Chara::AddBodyYaw`).
    fn aim_turn(&mut self, set: u16, holds: bool) -> Quat {
        let point = self.aim.point.unwrap_or_default();
        let chest = self.mob_action.chest_turn(self.body_pitch());
        let (whole, own) = chest.unwrap_or_default();
        let to_chest = whole.inverse();
        let mut turn = Quat::IDENTITY;

        if set & flags::UP_DOWN != 0 {
            if !holds {
                let way = (point - self.center()).normalize_or_zero();
                self.aim.pitch =
                    math::asin(way.y.clamp(-1.0, 1.0)).clamp(PITCH_LIMITS.0, PITCH_LIMITS.1);
            }
            turn = math::axis_angle(to_chest * Vec3::X, self.aim.pitch);
        } else if !holds {
            self.aim.pitch = 0.0;
        }

        if set & flags::SIDE != 0 {
            let axis = to_chest * Vec3::Y;
            if !holds {
                let yaw_of = |v: Vec3| math::atan2(-v.x, -v.z);
                let way = (point - self.feet()).normalize_or_zero();
                let half = self.facing + (way - self.facing) * 0.5;
                let to = yaw_of(half) - yaw_of(self.facing);
                // The clip's own turn counts towards the limit.
                let [x, y, z, w] = own.to_array();
                let clip = math::asin((2.0 * (w * y - x * z)).clamp(-1.0, 1.0));
                let front = math::axis_angle(axis, to) * Vec3::NEG_Z;
                self.aim.yaw = (yaw_of(front) + clip).clamp(-YAW_LIMIT, YAW_LIMIT) - clip;
            }
            // First up or down, then to the side.
            turn = math::axis_angle(axis, self.aim.yaw) * turn;
        } else if !holds {
            self.aim.yaw = 0.0;
        }
        turn
    }
}

impl BattleWorld {
    /// `MainSystem::JobAfterPose`: after all fighters have moved and before
    /// the shots, each one turns to its target.
    pub(crate) fn update_aims(&mut self) {
        let targets: Vec<_> = (0..self.fighters.len())
            .map(|i| {
                let target = &self.fighters[self.lock_target_of(i)?];
                Some((target.center(), target.feet()))
            })
            .collect();
        for (fighter, target) in self.fighters.iter_mut().zip(targets) {
            fighter.update_aim(target);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::esk::{Bone, BoneTransform, Esk};

    use super::*;
    use crate::mob_action::BacSet;
    use crate::pose::{Rig, SLOT_PELVIS};

    /// Body slot of the right hand.
    const HAND: u16 = 7;

    /// Two fighters in the air with a pelvis, a chest above it and a hand in
    /// front, `height` apart and facing each other.
    fn world(height: f32) -> BattleWorld {
        let bone = |name: &str, parent, position: [f32; 3]| Bone {
            name: name.to_owned(),
            parent,
            child: None,
            sibling: None,
            relative: BoneTransform {
                position: [position[0], position[1], position[2], 1.0],
                ..Default::default()
            },
            inv_bind: None,
        };
        let esk = Esk {
            bones: vec![
                bone("b_C_Base", None, [0.0; 3]),
                bone("b_C_Pelvis", Some(0), [0.0, 1.0, 0.0]),
                bone("b_C_Chest", Some(1), [0.0, 0.4, 0.0]),
                bone("b_R_Hand", Some(2), [0.0, 0.0, -0.5]),
            ],
            ..Default::default()
        };
        let bac = Arc::new(BacSet {
            rig: Some(Rig::from_esk(&esk)),
            ..Default::default()
        });
        let mut world = BattleWorld::new_training_arena();
        for (f, facing) in world.fighters.iter_mut().zip([Vec3::Z, Vec3::NEG_Z]) {
            f.set_bac(Arc::clone(&bac));
            f.airborne = true;
            f.facing = facing;
            f.position = Vec3::new(0.0, 20.0, 0.0);
        }
        world.fighters[1].position += Vec3::new(0.0, height, 10.0);
        world
    }

    #[test]
    fn a_tilted_body_goes_round_its_pelvis() {
        let mut w = world(0.0);
        let f = &mut w.fighters[0];
        let gap = |f: &Fighter, slot| f.slot_world(slot).0.distance(f.slot_world(SLOT_PELVIS).0);
        let (pelvis, reach) = (f.slot_world(SLOT_PELVIS).0, gap(f, HAND));
        f.pitch = -1.0;
        assert!(f.slot_world(SLOT_PELVIS).0.distance(pelvis) < 1e-5);
        assert!((gap(f, HAND) - reach).abs() < 1e-5);
        // The hand points along the fighter's way, down here.
        let (hand, chest) = (f.slot_world(HAND).0, f.center());
        assert!((hand - chest).normalize().distance(f.forward()) < 1e-5);
    }

    #[test]
    fn the_chest_turns_up_or_down_to_the_target_within_limits() {
        for (height, pitch) in [(3.0, math::atan2(3.0, 10.0)), (-15.0, PITCH_LIMITS.0)] {
            let mut w = world(height);
            for f in &mut w.fighters {
                f.airborne = false;
                f.aim.flags = flags::UP_DOWN;
            }
            for _ in 0..60 {
                w.update_aims();
            }
            let f = &w.fighters[0];
            assert!((f.aim.pitch - pitch).abs() < 1e-4, "{}", f.aim.pitch);
            let way = (f.slot_world(HAND).0 - f.center()).normalize();
            let want = Vec3::new(0.0, math::sin(pitch), math::cos(pitch));
            assert!(way.distance(want) < 1e-3, "{way} {want}");
        }
    }

    #[test]
    fn the_chest_turns_half_way_to_the_side_and_back() {
        let mut w = world(0.0);
        w.fighters[1].position.x = 10.0;
        w.fighters[0].aim.flags = flags::SIDE;
        for _ in 0..60 {
            w.update_aims();
        }
        let way = |w: &BattleWorld| {
            let f = &w.fighters[0];
            (f.slot_world(HAND).0 - f.center()).normalize()
        };
        let turned = way(&w);
        let want = (Vec3::new(1.0, 0.0, 1.0).normalize() + Vec3::Z).normalize();
        // The way goes from the feet to the chest, so it is not quite level.
        assert!(turned.distance(want) < 1e-2, "{turned} {want}");

        // Hitstop keeps the turn, the end of the item undoes it.
        w.fighters[0].aim.flags = 0;
        w.fighters[0].damage.in_hitstop = true;
        w.update_aims();
        assert!(way(&w).distance(turned) < 1e-5);
        w.fighters[0].damage.in_hitstop = false;
        for _ in 0..60 {
            w.update_aims();
        }
        assert!(way(&w).distance(Vec3::Z) < 1e-3);
    }
}

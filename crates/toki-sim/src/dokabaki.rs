//! The clash of two fighters that hit each other in the same tick
//! (`MobShareStateDokabaki`, state 0x41).
//!
//! Attacks that only touch each other do nothing: both must hit a body. The
//! damage of both hits counts, then the clash takes the place of the
//! reactions. Shots that meet are another thing: see `clash.rs`.

use glam::Vec3;

use crate::checksum::{Checksum, StateHasher};
use crate::damage::DamageState;
use crate::fighter::Fighter;
use crate::forms::Form;
use crate::mob_state::{MobStateId, cmn};
use crate::pose::SLOT_CHEST;
use crate::stage_mesh::GROUND_CONTACT;
use crate::terrain::Terrain;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT, HEAVY_PHYS_MASS};

/// `Mob::TryClash`: how far apart the two may be.
const REACH: f32 = 3.0;
/// `MobShareStateDokabaki::OnEnter`: how long both freeze, in frames.
const FREEZE_FRAMES: f32 = 18.0;
/// `Mob::Func0EA1B0`: how far from the middle each of them stands.
const STAND_OFF: f32 = 0.65;
/// The same: how much of the way to a wall they go.
const WALL_SHARE: f32 = 0.9;

/// What a fighter keeps while it clashes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clash {
    /// The index of the other one.
    pub(crate) opponent: usize,
    /// What it knows of the other one, from the start of the tick.
    other_ko: bool,
    other_chest: Vec3,
    /// Whether its team is the first of the two: they move differently.
    leads: bool,
    /// `m_started28`: the first action has begun.
    started: bool,
    /// `Mob +0x271c`: it stands where the clash wants it.
    placed: bool,
    /// How many sparks it has made, and where the last one is.
    pub sparks: u32,
    pub spark_at: Vec3,
}

impl Checksum for Clash {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            opponent,
            other_ko,
            other_chest,
            leads,
            started,
            placed,
            sparks,
            spark_at,
        } = self;
        opponent.checksum(h);
        other_ko.checksum(h);
        other_chest.checksum(h);
        leads.checksum(h);
        started.checksum(h);
        placed.checksum(h);
        sparks.checksum(h);
        spark_at.checksum(h);
    }
}

/// Where a fighter was at the start of a tick.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stance {
    feet: Vec3,
    chest: Vec3,
}

impl Fighter {
    /// The clash it is in.
    pub fn clash(&self) -> Option<&Clash> {
        self.clash.as_ref()
    }

    fn chest(&self) -> Vec3 {
        self.slot_world(SLOT_CHEST).0
    }

    /// `MobShareStateDokabaki::OnEnter` (0x140129110), with the spark halfway
    /// between the chests.
    fn start_clash(&mut self, opponent: usize, leads: bool, spark_at: Vec3) {
        // `Mob::ChangeState`: neither freeze nor slow motion of the hit goes on.
        self.damage.hitstop_frames = 0.0;
        self.change_state(MobStateId::Dokabaki);
        self.phys_mass = HEAVY_PHYS_MASS;
        self.damage.raise_hitstop(FREEZE_FRAMES);
        self.clash = Some(Clash {
            opponent,
            other_ko: false,
            other_chest: spark_at,
            leads,
            started: false,
            placed: false,
            sparks: 1,
            spark_at,
        });
    }

    /// `MobShareStateDokabaki::OnUpdate` (0x140129320). It runs once the
    /// freeze is over.
    pub(crate) fn dokabaki_update(&mut self) -> Option<MobStateId> {
        let Some(mut clash) = self.clash else {
            return Some(MobStateId::Fw);
        };
        if self.stats.ko || clash.other_ko {
            return Some(MobStateId::Fw);
        }
        if !clash.started {
            clash.started = true;
            self.clash = Some(clash);
            self.play_or_finish(match clash.leads {
                true => cmn::CLASH_ALPHA,
                false => cmn::CLASH_BETA,
            });
            // Only the item for it in an action would end the weight.
            self.phys_mass = HEAVY_PHYS_MASS;
        }
        if self.mob_action.is_current_anim_finished() {
            let action = self.cur_action();
            if action == cmn::CLASH_END || !self.has_share_action(cmn::CLASH_END) {
                return Some(MobStateId::Fw);
            }
            if action == cmn::CLASH_ALPHA {
                clash.sparks += 1;
                clash.spark_at = (self.chest() + clash.other_chest) * 0.5;
                self.clash = Some(clash);
            }
            self.play(cmn::CLASH_END);
        }
        None
    }

    /// Whether this fighter's last hit was a blow of `attacker`, no skill and
    /// no shot, and still has it reel.
    fn reels_from(&self, attacker: usize) -> bool {
        self.state.id.is_damage_state()
            && self.damage.last_was_blow
            && self.stats.last_attacker == Some(attacker)
    }

    /// What of `Mob::TryClash` is about one fighter.
    fn may_clash(&self) -> bool {
        !self.state.id.is_lock_skill()
            && self.state.id != MobStateId::Dokabaki
            && self.state.prev_id != MobStateId::LockSkillDamage
            && self.mob_action.active_skill_slot() < 0
            && self.form().is_none_or(Form::may_clash)
    }
}

impl DamageState {
    /// `Mob +0x2720`: whether a hit is one that can lead to a clash.
    pub(crate) fn note_blow(&mut self, skill_slot: i32, is_shot: bool) {
        self.last_was_blow = skill_slot == -1 && !is_shot;
    }
}

impl BattleWorld {
    fn stance(&self, index: usize) -> Stance {
        let f = &self.fighters[index];
        Stance {
            feet: f.feet(),
            chest: f.chest(),
        }
    }

    /// The fighters in a clash as they are before a tick moves them, with
    /// their lock-on target.
    pub(crate) fn begin_clashes(&mut self) -> Vec<Option<[Stance; 2]>> {
        if self.fighters.iter().all(|f| f.clash.is_none()) {
            return Vec::new();
        }
        for i in 0..self.fighters.len() {
            let Some(opponent) = self.fighters[i].clash.map(|c| c.opponent) else {
                continue;
            };
            let (ko, chest) = match self.fighters.get(opponent) {
                Some(other) => (other.stats.ko, other.chest()),
                None => (true, Vec3::ZERO),
            };
            if let Some(clash) = &mut self.fighters[i].clash {
                clash.other_ko = ko;
                clash.other_chest = chest;
            }
        }
        (0..self.fighters.len())
            .map(|i| {
                self.fighters[i].clash?;
                Some([self.stance(i), self.stance(self.lock_target_of(i)?)])
            })
            .collect()
    }

    /// `Mob::Func0EA1B0` (0x1400ea1b0): puts the fighters in a clash in front
    /// of each other when their first action begins, and keeps them turned to
    /// each other. The clip of the Beta side is made for a body that faces
    /// away.
    pub(crate) fn place_clashes(
        &mut self,
        stances: &[Option<[Stance; 2]>],
        from_positions: &[Vec3],
        terrain: &Terrain,
    ) {
        for (i, stances) in stances.iter().enumerate() {
            let Some([own, other]) = stances else {
                continue;
            };
            let Some(target) = self.lock_target_of(i) else {
                continue;
            };
            let target = self.fighters[target].position;
            let f = &mut self.fighters[i];
            // The clash may have ended in this tick.
            let Some(clash) = &mut f.clash else {
                continue;
            };
            if clash.started && !clash.placed {
                clash.placed = true;
                let way = own.feet - other.feet;
                let way = Vec3::new(way.x, 0.0, way.z).normalize_or_zero();
                let mut feet = (own.feet + other.feet) * 0.5 + way * STAND_OFF;
                feet.y = own.chest.y.max(other.chest.y);
                feet += own.feet - own.chest;
                let mut to = feet + Vec3::Y * FIGHTER_HALF_HEIGHT;
                let from = from_positions[i];
                if let Some(share) = terrain.cast_body(from, to, f.body) {
                    to = from.lerp(to, share * WALL_SHARE);
                }
                f.position = to;
                f.set_pitch(0.0, false);
                if f.altitude() > GROUND_CONTACT {
                    f.airborne = true;
                }
            }
            let way = target - f.position;
            let away = f.cur_action() == cmn::CLASH_BETA;
            f.face_dir(if away { -way } else { way }, true);
        }
    }

    /// The chests of all fighters when the hits of a tick are found, if a
    /// clash can come of them.
    pub(crate) fn chests_at_hits(&self) -> Vec<Vec3> {
        if self.hits.len() < 2 {
            return Vec::new();
        }
        self.fighters.iter().map(Fighter::chest).collect()
    }

    /// `Mob::TryClash` (0x1400dd130), after the hits of a tick.
    ///
    /// The game has a second way in, for attack boxes that touch. It never
    /// happens there: only hits on bodies reach that code.
    pub(crate) fn try_clashes(&mut self, chests: &[Vec3]) {
        for i in 0..chests.len() {
            let Some(other) = self.lock_target_of(i) else {
                continue;
            };
            let (a, b) = (&self.fighters[i], &self.fighters[other]);
            let clashes = other != i
                && self.lock_target_of(other) == Some(i)
                && a.may_clash()
                && b.may_clash()
                && a.position.distance_squared(b.position) <= REACH * REACH
                && a.reels_from(other)
                && b.reels_from(i);
            if !clashes {
                continue;
            }
            let spark_at = (chests[i] + chests[other]) * 0.5;
            let leads = self.fighters[i].team < self.fighters[other].team;
            self.fighters[i].start_clash(other, leads, spark_at);
            self.fighters[other].start_clash(i, !leads, spark_at);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::PlayerInput;
    use crate::rollback::SyncTest;
    use crate::scenario::demo_trade;

    /// Steps until the two clash, at most 30 ticks.
    fn until_clash(w: &mut BattleWorld) -> bool {
        (0..30).any(|_| {
            w.step(&[]);
            w.fighters[0].state.id == MobStateId::Dokabaki
        })
    }

    #[test]
    fn blows_that_hit_at_once_clash() {
        let mut w = demo_trade();
        let health = w.fighters[0].health;
        assert!(until_clash(&mut w));
        let entered = w.tick;
        for f in &w.fighters {
            assert_eq!(f.state.id, MobStateId::Dokabaki);
            assert!(f.health < health, "both hits count");
            assert_eq!(f.damage.hitstop_frames, FREEZE_FRAMES);
            assert_eq!(f.phys_mass, HEAVY_PHYS_MASS);
        }
        assert_eq!(
            w.fighters[0].clash().unwrap().spark_at,
            w.fighters[1].clash().unwrap().spark_at
        );
        let health = w.fighters[0].health;

        while w.fighters[0].cur_action() != cmn::CLASH_ALPHA {
            w.step(&[]);
            assert!(w.tick < entered + 30);
        }
        // The tick in which the clash begins does not count.
        assert_eq!(w.tick - entered, FREEZE_FRAMES as u64 + 2);
        let (a, b) = (&w.fighters[0], &w.fighters[1]);
        assert_eq!(b.cur_action(), cmn::CLASH_BETA);
        let way = b.position - a.position;
        assert!((way.length() - 2.0 * STAND_OFF).abs() < 1e-3, "{way}");
        assert!(a.facing.dot(way.normalize()) > 0.999);
        assert!(b.facing.dot(way.normalize()) > 0.999, "its clip faces back");
        assert_eq!(a.phys_mass, HEAVY_PHYS_MASS);

        while w.fighters[0].cur_action() != cmn::CLASH_END {
            w.step(&[]);
            assert!(w.tick < entered + 200);
        }
        let (a, b) = (&w.fighters[0], &w.fighters[1]);
        assert_eq!(b.cur_action(), cmn::CLASH_END);
        assert_eq!([a, b].map(|f| f.clash().unwrap().sparks), [2, 1]);
        assert_eq!(a.phys_mass, crate::DEFAULT_PHYS_MASS);
        assert!(b.facing.dot((a.position - b.position).normalize()) > 0.99);

        for _ in 0..60 {
            w.step(&[]);
        }
        for f in &w.fighters {
            assert!(f.state.id.is_idle(), "{:?}", f.state.id);
            assert!(f.clash().is_none());
            assert_eq!(f.health, health, "nothing hits in a clash");
        }
    }

    #[test]
    fn other_hits_do_not_clash() {
        // Only one of them swings.
        let mut w = demo_trade();
        w.fighters[1].change_state(MobStateId::Fw);
        assert!(!until_clash(&mut w));
        // One of them aims at nobody.
        let mut w = demo_trade();
        w.fighters[1].lock_on = None;
        w.fighters[1].is_played = true;
        assert!(!until_clash(&mut w));
        // One of the hits belongs to a skill, or to a shot.
        for (slot, is_shot) in [(0, false), (-1, true)] {
            let mut w = demo_trade();
            assert!(until_clash(&mut w));
            for f in &mut w.fighters {
                f.change_state(MobStateId::Damage);
            }
            let chests = [Vec3::ZERO; 2];
            let mut apart = w.clone();
            apart.fighters[1].position.z -= REACH;
            apart.try_clashes(&chests);
            assert!(apart.fighters[0].clash().is_none(), "too far apart");
            w.fighters[1].damage.note_blow(slot, is_shot);
            w.try_clashes(&chests);
            assert!(w.fighters[0].clash().is_none());
            w.fighters[1].damage.note_blow(-1, false);
            w.try_clashes(&chests);
            assert!(w.fighters[0].clash().is_some());
        }
    }

    #[test]
    fn a_fighter_without_health_left_goes_down_after_the_freeze() {
        let mut w = demo_trade();
        w.fighters[1].health = 1.0;
        assert!(until_clash(&mut w));
        assert!(w.fighters[1].stats.ko);
        for _ in 0..180 {
            w.step(&[]);
        }
        assert!(w.fighters[0].state.id.is_idle());
        assert_eq!(w.fighters[1].state.id, MobStateId::Dead);
        assert!(w.fighters[1].on_ground());
    }

    #[test]
    fn a_clash_survives_rollbacks() {
        let mut test = SyncTest::new(demo_trade(), 8);
        for _ in 0..240 {
            test.advance(&[PlayerInput::default(); 2]).unwrap();
        }
    }
}

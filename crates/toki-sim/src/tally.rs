//! What each fighter does in a quest, for the points at its end
//! (`Core::BtlStats` in the decomp). It only watches: every number follows
//! from what the fighters did in the tick.
//!
//! Differs from the game: a basic ki blast that hits counts once for the
//! accuracy, not twice, and picking up items and breaking things is left out.

use toki_formats::bac::BacProjectile;
use toki_formats::result::check;

use crate::checksum::{Checksum, StateHasher};
use crate::mob_state::MobStateId;
use crate::{BattleWorld, Fighter};

const KI_BLAST_SLOT: i32 = 7;
const EVASIVE_SLOT: i32 = 6;

/// `IsGuardEventBac`: actions in which a fighter vanishes to where its
/// opponent flies.
const VANISHES: [i32; 4] = [410, 415, 421, 426];
/// `IsUltimateEventBac`: throws, whether they catch someone or not.
const THROWS: [i32; 5] = [600, 605, 610, 620, 630];
/// Combos and other blows without a skill.
const BLOWS: std::ops::RangeInclusive<i32> = 300..=409;

fn is_super(slot: i32) -> bool {
    (0..=3).contains(&slot)
}

fn is_ultimate(slot: i32) -> bool {
    (4..=5).contains(&slot)
}

/// The numbers of one fighter (`BtlStatsRecord`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tally {
    /// Enemies beaten, and how many of them by supers and ultimates.
    pub defeated: u32,
    pub defeated_by_supers: u32,
    pub defeated_by_ultimates: u32,
    pub beat_strong: bool,
    pub was_hit: bool,
    pub ki_blasts: u32,
    pub repelled: u32,
    pub guard_breaks: u32,
    pub just_guards: u32,
    /// Attacks started, and attacks that hit.
    pub attacks: u32,
    pub landed: u32,
    pub throws: u32,
    pub supers_hit: u32,
    pub ultimates_hit: u32,
    pub from_behind: u32,
    pub vanishes: u32,
    pub evasives: u32,
    pub max_combo: u32,
}

/// Who beat the last enemy, and how (`MainSystem::ShowResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LastBlow {
    by: usize,
    slot: i32,
    transformed: bool,
}

/// What a fighter was like one tick ago.
#[derive(Debug, Clone, Default, PartialEq)]
struct Seen {
    starts: u32,
    slot: i32,
    health: f32,
    ko: bool,
    combo: u32,
    /// The fighters that the skill in use has hit already.
    hit: u32,
    /// Slot of the last hit that it took.
    slot_of_hit: i32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Tallies {
    fighters: Vec<Tally>,
    seen: Vec<Seen>,
    /// The youngest shot so far.
    last_shot: Option<u32>,
    last_blow: Option<LastBlow>,
}

impl Seen {
    fn new(f: &Fighter) -> Self {
        Self {
            starts: f.mob_action.starts(),
            slot: f.mob_action.active_skill_slot(),
            health: f.health,
            ko: f.stats.ko,
            combo: f.stats.combo_count,
            hit: 0,
            slot_of_hit: -1,
        }
    }
}

impl Tallies {
    pub fn new(world: &BattleWorld) -> Self {
        Self {
            fighters: vec![Tally::default(); world.fighters.len()],
            seen: world.fighters.iter().map(Seen::new).collect(),
            last_shot: world.shots.iter().map(|s| s.id).max(),
            last_blow: None,
        }
    }

    /// `is_strong` says which fighters the quest counts as strong.
    pub fn watch(&mut self, world: &BattleWorld, is_strong: impl Fn(usize) -> bool) {
        for (i, f) in world.fighters.iter().enumerate() {
            self.watch_actions(i, f);
        }
        self.watch_shots(world);
        self.watch_hits(world);
        for (i, f) in world.fighters.iter().enumerate() {
            let by = f.stats.last_attacker.filter(|by| *by != i);
            let seen = &mut self.seen[i];
            if f.stats.combo_count > seen.combo
                && let Some(by) = by
            {
                let combo = &mut self.fighters[by].max_combo;
                *combo = (*combo).max(f.stats.combo_count);
            }
            if f.stats.ko
                && !seen.ko
                && let Some(by) = by
            {
                let slot = seen.slot_of_hit;
                let tally = &mut self.fighters[by];
                tally.defeated += 1;
                tally.defeated_by_supers += u32::from(is_super(slot));
                tally.defeated_by_ultimates += u32::from(is_ultimate(slot));
                tally.beat_strong |= is_strong(i);
                self.last_blow = Some(LastBlow {
                    by,
                    slot,
                    transformed: world.fighters[by].form().is_some(),
                });
            }
            seen.combo = f.stats.combo_count;
            seen.ko = f.stats.ko;
            seen.health = f.health;
        }
    }

    /// What it starts to do (`MobShareStateSkill`).
    fn watch_actions(&mut self, i: usize, f: &Fighter) {
        let (tally, seen) = (&mut self.fighters[i], &mut self.seen[i]);
        let slot = f.mob_action.active_skill_slot();
        let starts = f.mob_action.starts();
        if starts != seen.starts && slot < 0 {
            let action = f.mob_action.action_id();
            tally.vanishes += u32::from(VANISHES.contains(&action));
            let is_attack = BLOWS.contains(&action) || THROWS.contains(&action);
            tally.attacks += u32::from(is_attack);
        }
        if slot != seen.slot {
            seen.hit = 0;
            let skills = &f.mob_action.bac().skill_info;
            let skill = usize::try_from(slot)
                .ok()
                .and_then(|s| skills.get(s)?.as_ref());
            tally.evasives += u32::from(slot == EVASIVE_SLOT);
            // Strikes and ki blasts.
            let is_attack = slot != KI_BLAST_SLOT && skill.is_some_and(|s| s.kind <= 1);
            tally.attacks += u32::from(is_attack);
        }
        seen.slot = slot;
        seen.starts = starts;
    }

    fn watch_shots(&mut self, world: &BattleWorld) {
        let last = self.last_shot;
        for shot in world.shots.iter().filter(|s| Some(s.id) > last) {
            let tally = &mut self.fighters[shot.owner];
            if shot.is_deflected() {
                tally.repelled += 1;
            } else if shot.bank.category == BacProjectile::COMMON {
                tally.attacks += 1;
            }
            self.last_shot = self.last_shot.max(Some(shot.id));
        }
    }

    fn watch_hits(&mut self, world: &BattleWorld) {
        for hit in &world.resolved_hits {
            if hit.attacker == hit.victim {
                continue;
            }
            if hit.just_guarded {
                self.fighters[hit.victim].just_guards += 1;
                continue;
            }
            self.fighters[hit.victim].was_hit |= hit.damage > 0.0;
            self.seen[hit.victim].slot_of_hit = hit.source.slot;
            let tally = &mut self.fighters[hit.attacker];
            tally.guard_breaks += u32::from(hit.guard_broken);
            if hit.guarded || hit.next_state.is_none() {
                continue;
            }
            tally.from_behind += u32::from(hit.source.from_behind);
            let slot = hit.source.slot;
            if slot == KI_BLAST_SLOT || (slot < 0 && hit.source.is_shot) {
                tally.ki_blasts += 1;
                tally.landed += 1;
            } else if slot < 0 {
                tally.throws += u32::from(hit.next_state == Some(MobStateId::LockSkillDamage));
                tally.landed += 1;
            } else {
                // A skill counts once for each fighter that it hits.
                let bit = 1 << (hit.victim as u32 % u32::BITS);
                let is_first = self.seen[hit.attacker].hit & bit == 0;
                self.seen[hit.attacker].hit |= bit;
                tally.landed += u32::from(is_first);
                tally.supers_hit += u32::from(is_first && is_super(slot));
                tally.ultimates_hit += u32::from(is_first && is_ultimate(slot));
            }
        }
        // The blows of a throw take health without a hit.
        for (i, f) in world.fighters.iter().enumerate() {
            let is_held = f.state.id == MobStateId::LockSkillDamage;
            if is_held && f.health < self.seen[i].health {
                self.fighters[i].was_hit = true;
                let by = f.stats.last_attacker;
                self.seen[i].slot_of_hit = by.map_or(-1, |by| self.seen[by].slot);
            }
        }
    }

    pub fn of(&self, fighter: usize) -> Option<&Tally> {
        self.fighters.get(fighter)
    }

    /// One of the numbers of [`check`] for a fighter, as far as it is counted
    /// here.
    pub fn number(&self, fighter: usize, code: i32) -> Option<i32> {
        let t = self.fighters.get(fighter)?;
        let last = self.last_blow.filter(|l| l.by == fighter);
        let last = |holds: fn(&LastBlow) -> bool| u32::from(last.is_some_and(|l| holds(&l)));
        let value = match code {
            check::DEFEATED => t.defeated,
            check::DEFEATED_BY_SUPERS => t.defeated_by_supers,
            check::DEFEATED_BY_ULTIMATES => t.defeated_by_ultimates,
            check::LAST_BLOW => last(|_| true),
            check::LAST_BLOW_BY_SUPER => last(|l| is_super(l.slot)),
            check::LAST_BLOW_BY_ULTIMATE => last(|l| is_ultimate(l.slot)),
            check::LAST_BLOW_TRANSFORMED => last(|l| l.transformed),
            check::NEVER_HIT => u32::from(!t.was_hit),
            check::KI_BLASTS => t.ki_blasts,
            check::REPELLED => t.repelled,
            check::GUARD_BREAKS => t.guard_breaks,
            check::ATTACKS => t.attacks,
            check::THROWS => t.throws,
            check::SUPERS_HIT => t.supers_hit,
            check::ULTIMATES_HIT => t.ultimates_hit,
            check::FROM_BEHIND => t.from_behind,
            check::JUST_GUARDS => t.just_guards,
            check::ACCURACY => (t.landed * 100).checked_div(t.attacks).unwrap_or(0),
            check::VANISHES => t.vanishes,
            check::EVASIVES => t.evasives,
            check::MAX_COMBO => t.max_combo,
            check::BEAT_STRONG => u32::from(t.beat_strong),
            _ => return None,
        };
        i32::try_from(value).ok()
    }
}

impl Checksum for Tally {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            defeated,
            defeated_by_supers,
            defeated_by_ultimates,
            beat_strong,
            was_hit,
            ki_blasts,
            repelled,
            guard_breaks,
            just_guards,
            attacks,
            landed,
            throws,
            supers_hit,
            ultimates_hit,
            from_behind,
            vanishes,
            evasives,
            max_combo,
        } = *self;
        beat_strong.checksum(h);
        was_hit.checksum(h);
        for number in [
            defeated,
            defeated_by_supers,
            defeated_by_ultimates,
            ki_blasts,
            repelled,
            guard_breaks,
            just_guards,
            attacks,
            landed,
            throws,
            supers_hit,
            ultimates_hit,
            from_behind,
            vanishes,
            evasives,
            max_combo,
        ] {
            number.checksum(h);
        }
    }
}

impl Checksum for Seen {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            starts,
            slot,
            health,
            ko,
            combo,
            hit,
            slot_of_hit,
        } = *self;
        starts.checksum(h);
        slot.checksum(h);
        health.checksum(h);
        ko.checksum(h);
        combo.checksum(h);
        hit.checksum(h);
        slot_of_hit.checksum(h);
    }
}

impl Checksum for LastBlow {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            by,
            slot,
            transformed,
        } = *self;
        by.checksum(h);
        slot.checksum(h);
        transformed.checksum(h);
    }
}

impl Checksum for Tallies {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            fighters,
            seen,
            last_shot,
            last_blow,
        } = self;
        fighters.checksum(h);
        seen.checksum(h);
        last_shot.checksum(h);
        last_blow.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::damage::HitSource;
    use crate::{ResolvedHit, Team};

    fn world() -> BattleWorld {
        BattleWorld::new_battle(&[Team::Alpha, Team::Beta, Team::Beta])
    }

    fn hit(victim: usize, slot: i32) -> ResolvedHit {
        ResolvedHit {
            attacker: 0,
            victim,
            hit_id: 1,
            bdm_entry_id: 0,
            damage: 10.0,
            guarded: false,
            just_guarded: false,
            guard_broken: false,
            super_armored: false,
            reflected: false,
            ko: false,
            next_state: Some(MobStateId::Damage),
            special: None,
            skill_slot: slot,
            source: HitSource {
                slot,
                is_shot: false,
                from_behind: slot < 0,
            },
        }
    }

    /// Lets the hits land in one tick.
    fn land(world: &mut BattleWorld, tallies: &mut Tallies, hits: Vec<ResolvedHit>) {
        for hit in &hits {
            world.fighters[hit.victim].stats.last_attacker = Some(hit.attacker);
        }
        world.resolved_hits = hits;
        tallies.watch(world, |i| i == 2);
        world.resolved_hits.clear();
    }

    #[test]
    fn a_skill_counts_once_for_each_victim() {
        let mut w = world();
        let mut t = Tallies::new(&w);
        for _ in 0..3 {
            land(&mut w, &mut t, vec![hit(1, 0), hit(2, 0)]);
        }
        land(&mut w, &mut t, vec![hit(1, -1)]);
        land(&mut w, &mut t, vec![hit(1, -1)]);
        let own = t.of(0).unwrap();
        assert_eq!((own.supers_hit, own.landed, own.from_behind), (2, 4, 2));
        assert_eq!(t.number(1, check::NEVER_HIT), Some(0));
        assert_eq!(t.number(0, check::NEVER_HIT), Some(1));
    }

    #[test]
    fn the_last_blow_says_what_beat_the_last_enemy() {
        let mut w = world();
        let mut t = Tallies::new(&w);
        w.fighters[1].stats.ko = true;
        land(&mut w, &mut t, vec![hit(1, 0)]);
        assert_eq!(t.number(0, check::LAST_BLOW_BY_SUPER), Some(1));
        assert_eq!(t.number(0, check::BEAT_STRONG), Some(0));
        w.fighters[2].stats.ko = true;
        land(&mut w, &mut t, vec![hit(2, 5)]);
        // Nobody is beaten twice.
        land(&mut w, &mut t, vec![]);
        let number = |code| t.number(0, code).unwrap();
        assert_eq!(number(check::DEFEATED), 2);
        assert_eq!(number(check::DEFEATED_BY_SUPERS), 1);
        assert_eq!(number(check::DEFEATED_BY_ULTIMATES), 1);
        assert_eq!(number(check::LAST_BLOW_BY_SUPER), 0);
        assert_eq!(number(check::LAST_BLOW_BY_ULTIMATE), 1);
        assert_eq!(number(check::BEAT_STRONG), 1);
        assert_eq!(t.number(1, check::LAST_BLOW), Some(0));
    }

    #[test]
    fn a_guarded_hit_does_not_count() {
        let mut w = world();
        let mut t = Tallies::new(&w);
        let guarded = ResolvedHit {
            guarded: true,
            damage: 0.0,
            ..hit(1, -1)
        };
        let just_guarded = ResolvedHit {
            just_guarded: true,
            ..guarded.clone()
        };
        land(&mut w, &mut t, vec![guarded, just_guarded]);
        assert_eq!(t.of(0), Some(&Tally::default()));
        assert_eq!(t.of(1).unwrap().just_guards, 1);
        assert!(!t.of(1).unwrap().was_hit);
    }
}

//! When a rule applies (`BattleAI::CheckRule`).

use glam::Vec3;
use toki_formats::ai::{AiCondition, AiRule};
use toki_formats::bcm::BcmEntry;

use super::{BattleAi, Body, VANISH, action_of};
use crate::command::BcmSlot;
use crate::fighter::Fighter;
use crate::mob_action::SkillInfo;
use crate::mob_state::{MobStateId, classify_relative_dir4};
use crate::mob_stats::GAUGE_BAR;

/// The level of every fighter (`CharaStats`).
const LEVEL: i32 = toki_formats::chara_stats::FIGHTER_LEVEL as i32;

/// The skill slots of the supers and the ultimates.
const SUPERS: std::ops::RangeInclusive<i32> = 0..=3;
const ULTIMATES: std::ops::RangeInclusive<i32> = 4..=5;

/// A throw that hit its target.
const THROWN: i32 = 419;

impl BattleAi {
    pub(super) fn applies(&mut self, rule: &AiRule, body: &mut Body) -> bool {
        // What a condition that says nothing goes by.
        let mut last = true;
        for condition in &rule.conditions {
            if condition.kind == -1 {
                continue;
            }
            let Some(who) = body.who(condition.who) else {
                return false;
            };
            if !matches!(condition.kind, 18 | 19) {
                last = self.holds(condition, who, body);
            }
            if !last {
                return false;
            }
        }
        // Order 22 follows a target that aims at someone else.
        rule.order != 22 || body.target().is_none_or(|t| t.lock_on != Some(body.me))
    }

    /// Whether a condition holds for the fighter `who`. False for those about
    /// things that the sim lacks.
    fn holds(&mut self, condition: &AiCondition, who: usize, body: &mut Body) -> bool {
        use MobStateId::*;
        let AiCondition { kind, value, .. } = *condition;
        let memory = &self.memory;
        let before = &self.watched[condition.who.clamp(0, 2) as usize];
        let is_named = (0..=2).contains(&condition.who);
        let f = &body.world.fighters[who];
        let state = f.state.id;
        let action = action_of(f);
        let is_doing = |actions: &[i32]| state == Skill && actions.contains(&action);
        let has_bars = |gauge: f32| gauge as i32 / GAUGE_BAR as i32 >= value;
        let share = value as f32 * 0.01;
        let range = if condition.who == 2 {
            memory.enemy_range
        } else {
            memory.range
        };
        let is_in_range = |wanted: i32| body.target.is_some() && range == wanted;
        let active = f.mob_action.active_skill_slot();
        let command_kind = || {
            let resolved = f.command.buffered_result().resolved;
            resolved.map_or(-1, |e| e.receiver_type)
        };
        match kind {
            0 => f.health / f.max_health >= share,
            1 => f.health / f.max_health < share,
            2..=5 => is_in_range(kind - 2),
            6..=9 => is_in_range(kind - 6),
            10 => {
                if who == body.me {
                    self.ends_on_hit = false;
                }
                state.is_damage_state()
            }
            11 => f.perks.free_ki || has_bars(f.ki),
            12 => !(f.perks.free_ki || has_bars(f.ki)),
            13 => body.random(100) <= value,
            14 | 15 => usize::try_from(value).is_ok_and(|i| {
                let other = body.world.fighters.get(i);
                let is_ally = |other: &Fighter| other.team == body.fighter().team;
                other.is_some_and(|o| !o.stats.ko && is_ally(o) == (kind == 14))
            }),
            16 => body.is_out_of_view(),
            17 => state.is_guard_state(),
            20 | 21 if f.stats.is_stamina_broken() => false,
            20 => f.perks.free_stamina || has_bars(f.stamina),
            21 => !(f.perks.free_stamina || has_bars(f.stamina)),
            22 => f.stats.is_stamina_broken(),
            23 => i32::from(classify_relative_dir4(memory.way, body.fighter().facing)) == value,
            24 | 68 => {
                // Against the fighter's own head.
                let above = memory.goal.y - body.own_feet().y - body.fighter().body.height;
                value
                    == match above {
                        a if a < 0.0 => 2,
                        a if a >= 0.5 => 0,
                        _ => 1,
                    }
            }
            32 => {
                let most = if value > 0 { value as f32 } else { 1.0 };
                let goal = if condition.who == 2 {
                    body.first_enemy()
                } else {
                    body.target
                };
                let up = goal.map_or(0.0, |i| body.feet(i).y - body.own_feet().y);
                // 1.7 times the size of the body, which is 1 for people.
                let is_level = up.abs() >= most || up.abs() < 1.7;
                let can_go = if up < 0.0 {
                    memory.can_go_down
                } else {
                    memory.can_go_up
                };
                !is_level && can_go
            }
            33 => {
                const SPECIAL: i32 = 220;
                ULTIMATES.contains(&active)
                    && body
                        .skill(who, active as usize)
                        .is_some_and(|skill| skill.number == SPECIAL || body.is_for_enemies(skill))
            }
            34 => is_named && before.state == Some(DownRecovery) && state != DownRecovery,
            35 => memory.stopwatch / 60.0 >= value as f32,
            36 => memory.stopwatch / 60.0 < value as f32,
            37..=44 => {
                let is_over = memory.timers[(kind - 37) as usize / 2].1 / 60.0 >= value as f32;
                is_over == (kind % 2 == 1)
            }
            45 => memory.hold.is_active && memory.hold.hold >= 0.0,
            46 => memory.hold.is_active && memory.hold.delay >= 0.0 && memory.hold.hold < 0.0,
            47 => {
                // A blow or skill has begun. A ki blast or a transformation
                // does not count.
                let running = usize::try_from(active).ok();
                let skill = running.and_then(|slot| body.skill(who, slot));
                action != before.action
                    && action >= 300
                    && state == Skill
                    && body.receiver(who) != VANISH
                    && !skill.is_some_and(|skill| matches!(skill.kind, 2 | 11))
            }
            48 => body.was_hit(who) && !(is_named && before.was_hit),
            49 => matches!(state, FloatDown | BlowDown | SpinDown),
            50 => matches!(state, Damage | DamageAir | YorokeDamage),
            51 => matches!(state, Bound | Down | Wakeup | DownRecovery),
            52 => {
                let skill = SUPERS
                    .contains(&active)
                    .then(|| body.skill(who, active as usize))
                    .flatten();
                skill.is_some_and(|skill| body.is_for_enemies(skill))
            }
            53 => {
                const SIDESTEP: i32 = 430;
                let has_vanished = body.receiver(who) != VANISH && before.receiver == VANISH;
                has_vanished || (action != SIDESTEP && before.action == SIDESTEP)
            }
            54 => {
                let up = f.position.y - body.fighter().position.y;
                who != body.me
                    && match value {
                        0 => up > 1.0,
                        1 => up.abs() < 1.0,
                        2 => up < -1.0,
                        _ => false,
                    }
            }
            // Who names the target means the strongest enemy.
            55 => (0..LEVEL).contains(&value),
            56 => value >= LEVEL,
            57 => state == Guard,
            58 => is_doing(&[600, 610, 620, 630, 640]),
            59 => is_doing(&[360]),
            60 => is_doing(&[460, 461]),
            61 => match value {
                0 => is_doing(&[440, 441]),
                1 => is_doing(&[445, 446]),
                2 => is_doing(&[440, 441, 445, 446]),
                _ => false,
            },
            62 => is_doing(&[THROWN]),
            64 => {
                ULTIMATES.contains(&active)
                    && (body.skill(who, active as usize))
                        .is_some_and(|skill| skill.number == value && body.is_for_enemies(skill))
            }
            67 => {
                let team = body.fighter().team;
                let enemies = body.world.fighters.iter().filter(|f| f.team != team);
                enemies
                    .filter(|f| f.in_air() && f.altitude() >= 0.5)
                    .count() as i32
                    > value
            }
            71 => {
                state == Skill
                    && command_kind() == 1
                    && match value {
                        1 => f.mob_action.is_current_anim_finished(),
                        2 => f.mob_action.current_clip().is_some(),
                        _ => true,
                    }
            }
            72 => memory.numbers.contains(&(value as i16)),
            73 => !memory.numbers.contains(&(value as i16)),
            74 => f.altitude() <= value as f32,
            // Nobody transforms.
            75 => value == 0,
            77 => state == DamageGuard,
            78 => {
                let slot = usize::try_from(active).ok();
                let Some(slot) = slot.filter(|_| SUPERS.contains(&active)) else {
                    return false;
                };
                let skill = body.skill(who, slot);
                skill.is_some_and(|skill| match value {
                    0 => matches!(skill.kind, 1 | 6 | 10),
                    1 => matches!(skill.kind, 0 | 5 | 9),
                    2 => goes_on_against_enemies(f, slot),
                    _ => false,
                })
            }
            80 => body.target().is_some_and(|t| {
                let way = body.fighter().position - t.position;
                let way = Vec3::new(way.x, 0.0, way.z).normalize_or_zero();
                let looks_here = way.dot(t.facing) > 1.216_796_4e-8;
                match value {
                    0 => looks_here,
                    1 => !looks_here,
                    _ => i32::from(classify_relative_dir4(way, t.facing)) == value,
                }
            }),
            81 => matches!(state, JustGuard | JustGuardDamage),
            83 => !memory.is_cooling(value),
            84 => memory.is_cooling(value),
            85 => f.ai_control.is_none(),
            86 => f.ai_control.is_some(),
            _ => false,
        }
    }
}

/// Whether the second command of a skill needs a target that was hit or is
/// near (bits `0x31000` of its conditions).
fn goes_on_against_enemies(f: &Fighter, slot: usize) -> bool {
    let Some(file) = f.command.bcm().file(BcmSlot::Skill(slot as u8)) else {
        return false;
    };
    let goes_on = |e: &BcmEntry| {
        let next = file.children_of(e.index).next();
        next.is_some_and(|e| e.cancel_flags & 0x3_1000 != 0)
    };
    file.children_of(0).any(goes_on)
}

impl Body<'_> {
    pub(super) fn skill(&self, index: usize, slot: usize) -> Option<&SkillInfo> {
        let bac = self.world.fighters[index].mob_action.bac();
        bac.skill_info.get(slot)?.as_ref()
    }

    /// 0x140086cd0 with ranges 15 and kind 0: an attack on enemies.
    fn is_for_enemies(&self, skill: &SkillInfo) -> bool {
        skill.ai_side != 1 && skill.ai_ranges & 0xf != 0 && skill.ai_kind == 0
    }

    /// 0x1400714a0: whether the skill reaches a target this far away
    /// (`Memory::range`) and could start now.
    pub(super) fn can_use(&self, slot: usize, range: i32) -> bool {
        let reaches = self.reaches(slot, range);
        reaches && self.fighter().meets_skill_conditions(slot)
    }

    /// 0x140086a50.
    pub(super) fn reaches(&self, slot: usize, range: i32) -> bool {
        self.target.is_none()
            || self
                .skill(self.me, slot)
                .is_some_and(|skill| skill.ai_side != 1 && skill.ai_ranges & (1 << range) != 0)
    }
}

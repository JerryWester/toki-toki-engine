use std::sync::Arc;

use glam::Vec3;
use toki_formats::chara_stats::{BattleSetting, CharaStats};
use toki_formats::collision::layer;
use toki_formats::combination::Price;

use crate::ai::{AiControl, AiData, BattleAi};
use crate::aim::Aim;
use crate::assist::{Assisted, Assisting};
use crate::buffs::Buffs;
use crate::chara_collision::DEFAULT_PHYS_MASS;
use crate::checksum::{Checksum, StateHasher};
use crate::command::{
    BcmSet, BcmSlot, Command, CommandMob, CommandResult, FlickAssist, SKILL_BAC_BASE,
};
use crate::damage::DamageState;
use crate::dokabaki::Clash;
use crate::dual::{self, DualPart, RECEIVER_JOIN, RECEIVER_START};
use crate::forms::{Form, FormChara, FormContext};
use crate::grab::GrabState;
use crate::imposed::Imposed;
use crate::input::{PlayerInput, buttons};
use crate::mob_action::{BacSet, MobAction, SkillInfo, skill_bank_slot};
use crate::mob_move::{HomingPath, LockTarget, TURN_RATE, rotate_y};
use crate::mob_state::{
    ActivatorContext, Homebrew, MobShareState, MobStateId, PendingState,
    activator_conditions_allow, activator_state_allows,
};
use crate::mob_stats::{
    DEFAULT_MAX_HEALTH, DEFAULT_MAX_KI, DEFAULT_MAX_STAMINA, DEFAULT_START_KI, MobStats,
};
use crate::pad::PadLayout;
use crate::scouter::{self, Scouter};
use crate::shot::Shooting;
use crate::skill_level::SkillLevels;
use crate::skill_seal::SkillSeals;
use crate::stage_mesh::{Body, GROUND_CONTACT};
use crate::status::{Statuses, forbidden, free};
use crate::sub_buffer::CharaSubBuffer;
use crate::super_soul::SoulState;
use crate::targeting::TargetWatch;
use crate::taunt::Taunts;
use crate::terrain::Terrain;
use crate::training::Perks;
use crate::{FIGHTER_HALF_HEIGHT, FIXED_DT, Presence};
use toki_formats::bcm::BcmEntry;
use toki_formats::body_shape::BodyShape;

/// A side of a battle. The game only has the first two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Team {
    Alpha,
    Beta,
    Gamma,
    Delta,
    Epsilon,
    Zeta,
}

impl Team {
    pub const ALL: [Self; 6] = [
        Self::Alpha,
        Self::Beta,
        Self::Gamma,
        Self::Delta,
        Self::Epsilon,
        Self::Zeta,
    ];

    /// The game's collision layers know two sides. All teams but the first are
    /// on the second one, and [`crate::hit`] tells them apart.
    pub(crate) fn is_rival(self) -> bool {
        self != Self::Alpha
    }
}

/// Core combatant state modeled after Xenoverse 2's battle parameters.
#[derive(Debug, Clone)]
pub struct Fighter {
    pub id: u32,
    pub name: Arc<str>,
    pub team: Team,
    pub position: Vec3,
    /// Size of the collision capsule (`Mob +0x300` / `+0x304`), with the
    /// factors of [`Self::shape`] in it.
    pub body: Body,
    /// How large its hitboxes and the parts of its body are.
    pub shape: BodyShape,
    /// `PhysChar` compound Part 0 (`Chara` layer, `0x0E`): fighter-vs-fighter
    /// solid collision. Toggled by `PhysChar::SetFirstPart` (`0x140140210`:
    /// grabs, Dual Ultimates, and BAC type `0x0F` functions `0x48` / `0x49`).
    /// Part 1 (`FieldOnly`) always keeps stage collision active.
    pub chara_collision: bool,
    /// `PhysChar::m_value88`: rigid-body mass (`70.0` default; `99999.0` while
    /// BAC type `0x0F` function `0x21` is active; restored on `start_action`).
    pub phys_mass: f32,
    /// Size the battle camera follows the fighter by (`.bcs` header `+0x34`).
    pub view_height: f32,
    /// How high above the feet its middle is (`.bcs` header `+0x38`): see [`Self::middle`].
    pub center_height: f32,
    /// The other size of the `.bcs` header (`+0x30`), which decides who leads
    /// in some grabs, and how much shared clips raise the body
    /// ([`Self::raise`]).
    pub reach: f32,
    /// Size class the battle camera frames the fighter as (`Mob::Func0C8360`,
    /// the `.cms` entry's `+0x10`): 0 smallest, 5 and 6 giants.
    pub size_class: usize,
    /// How large it is to moves that suit some targets only (the `.cms`
    /// entry's `+0x1B`): 4 for most, 8 for giants.
    pub build: u8,
    /// Race and gender of the `.bcs` header, for Super Souls.
    pub kin: Option<(u8, u8)>,
    /// Used a skill that gives a buff in this tick.
    pub(crate) powered_up: bool,
    pub velocity: Vec3,
    pub facing: Vec3,
    /// Current and maximum HP.
    pub health: f32,
    pub max_health: f32,
    /// Ki meter in hundredths of a bar (e.g., 500 = 5 bars).
    pub ki: f32,
    pub max_ki: f32,
    /// Stamina meter in hundredths of a bar (e.g., 500 = 5 bars).
    pub stamina: f32,
    pub max_stamina: f32,
    /// `MobStatsB0`: attack/defense multipliers, stamina break, regen, combo counters.
    pub stats: MobStats,
    /// Combat reaction state: hitstop, invincibility, knockback physics, guard timer.
    pub damage: DamageState,
    /// Grab / lock-skill state (`Mob::m_sub_a10`).
    pub grab: GrabState,
    /// Its part in a DUAL ultimate.
    pub dual: DualPart,
    /// Whether the current lock-on target is in an airborne damage state (`Mob::vf57` bit `0x100000`).
    pub(crate) target_air_damage: bool,
    /// The share of its health that the lock-on target has left.
    pub(crate) target_health: Option<f32>,
    /// Whether the lock-on target's awoken skill is sealed.
    pub(crate) target_sealed: bool,
    /// [`Self::build`] of the target.
    pub(crate) target_build: Option<u8>,
    /// The action lifts the seal of the lock-on target at the end of this tick's
    /// actions.
    pub(crate) lifts_seal: bool,
    /// The action gets the lock-on target up at the end of this tick.
    pub(crate) revives_target: bool,
    /// Whom it assists while it is out.
    pub(crate) assisting: Option<Assisting>,
    /// What its allies' assists do to it.
    pub(crate) assisted: Assisted,
    /// The skills used in this battle, by slot and number
    /// (`Core::BtlStatsRecord::GetSkills`).
    pub(crate) used_skills: Vec<(i32, i32)>,
    /// What skills have gained from others in this battle.
    pub skill_levels: SkillLevels,
    /// `Mob` state machine (`Mob +0x15c0` and the share states).
    pub state: MobShareState,
    /// `Mob +0x54 & 0x10`: in the air (flying) rather than on the ground.
    /// See [`Self::in_air`].
    pub airborne: bool,
    /// `Mob +0x54 & 0x20`: the action keeps the fighter in the air.
    pub air_lock: bool,
    /// `Mob +0x54 & 0x200`: moving relative to the lock-on target, which
    /// the body keeps facing.
    pub strafing: bool,
    /// Yaw still to turn, in radians, and the share of it done per frame
    /// (`Mob +0x1cb0`, `+0x1ce0`).
    pub turn: f32,
    pub turn_rate: f32,
    /// The body's pitch, up positive, and the one it eases toward.
    pub pitch: f32,
    pub pitch_to: f32,
    /// `Mob +0x1ce4`: the last movement item keeps the body upright whatever its pitch.
    pub(crate) level: bool,
    /// Where it last was while not right above or below its target (`MobAction +0x160`).
    pub(crate) tracked_from: Option<Vec3>,
    /// How far the body leans to its left into a turn (`Mob +0x1cc0`), in
    /// radians, and the most the playing action allows (`+0x1cc8`). Only
    /// the drawn body leans.
    pub lean: f32,
    pub(crate) max_lean: f32,
    /// `Mob +0x1a90`: velocity the states set in code, world units per frame.
    pub move_velocity: Vec3,
    /// This tick's stick in world space (camera yaw applied), for the
    /// share states' move direction.
    pub stick_world: Vec3,
    /// This tick's stick as the pad reports it.
    pub stick_raw: (i8, i8),
    /// `Mob +0x1bf0`: the homing path being followed.
    pub path: Option<HomingPath>,
    /// Where a warp this tick leaves the body, from the target.
    pub(crate) warp_offset: Option<Vec3>,
    /// A warp or a path put the body where it is this tick (`Mob::Teleport`), instead of
    /// moving it there.
    pub(crate) placed: bool,
    /// The action that just started moves the body one frame at once.
    pub(crate) preview_move: bool,
    /// The index of the fighter this one is locked on to (`Mob +0x2020`).
    pub lock_on: Option<usize>,
    pub(crate) target_watch: TargetWatch,
    /// Someone has touched this fighter's controls. Until then it stands in
    /// for a CPU opponent, which locks on by itself.
    pub is_played: bool,
    /// What it knows of the lock-on target this tick, if there is one.
    pub target: Option<LockTarget>,
    /// Floor height under the fighter, from the last [`Self::constrain`].
    pub floor: f32,
    /// Whether that floor is an invisible one or the ground around a ring,
    /// which nobody stands on: the
    /// fighter keeps hovering where it touches it.
    pub no_footing: bool,
    /// `PhysChar::m_ceilingHeightb4`: lowest ceiling above the fighter,
    /// refreshed each tick in [`Self::constrain`].
    pub ceiling_height: f32,
    /// Spawn / anchor point (used by idle AI behaviors).
    pub home: Vec3,
    /// Input ring and BCM evaluator (`Mob +0x4e8`).
    pub command: Command,
    /// BAC timeline runner (`Mob +0x11d0`): the action the last command
    /// started.
    pub mob_action: MobAction,
    /// How far the last action's clip had turned the body when this action
    /// took that turn over, in radians.
    pub(crate) root_turn: f32,
    /// The body took over such a turn before the action after it started.
    pub(crate) turned_early: bool,
    /// `Mob +0x2878`: the target was more than 105 degrees off the facing
    /// at the start of the tick. An action that starts in the tick and
    /// takes over a clip's turn does not change it.
    pub(crate) target_behind: bool,
    /// The state waiting for a turn-around to end.
    pub(crate) pending: Option<PendingState>,
    /// Options that change the game's rules.
    pub homebrew: Homebrew,
    /// What it keeps about its projectiles.
    pub(crate) shooting: Shooting,
    /// How the upper body follows the target.
    pub(crate) aim: Aim,
    /// How BAC type `0x17` has the body drawn.
    pub sub_buffer: CharaSubBuffer,
    /// Whether the fighter looks through the scouter.
    pub scouter: Scouter,
    /// What training mode gives it.
    pub(crate) perks: Perks,
    /// What skills such as fighting poses have changed for a while.
    pub(crate) buffs: Option<Box<Buffs>>,
    /// What a transformation has turned it into.
    pub(crate) form: Option<Box<Form>>,
    /// See [`crate::super_soul`].
    pub(crate) super_soul: Option<Box<SoulState>>,
    /// What the Super Souls of others do to it.
    pub(crate) imposed: Option<Box<Imposed>>,
    /// Poison and the like, and what a status effect's state counts.
    pub statuses: Statuses,
    /// Its skills that have to wait before they work again.
    pub skill_seals: SkillSeals,
    /// Who it forces to target it, and who does that to it.
    pub(crate) taunts: Taunts,
    /// The clash of two blows that it is in.
    pub(crate) clash: Option<Clash>,
    /// The other characters that its awoken skill can turn it into, by the
    /// stage. Static data, not part of the checksum.
    pub form_charas: Arc<Vec<(i16, FormChara)>>,
    /// The files that a computer plays the character by. Static data, not
    /// part of the checksum.
    pub ai_data: Option<Arc<AiData>>,
    /// The computer that plays it, if one does.
    pub ai: Option<Box<BattleAi>>,
    /// What that means for its commands.
    pub(crate) ai_control: Option<AiControl>,
    /// Whether it takes part, which only quests change.
    pub presence: Presence,
}

/// What `Mob::IsAirborne(entry)` (0x1400cf600) knows before it looks at the
/// entry.
#[derive(Clone, Copy)]
struct Heights {
    /// This fighter is at least 0.5 m up, or has nothing to stand on below.
    up: bool,
    /// Its target is in the air, at least 1 m up and not thrown there by a
    /// hit.
    target_up: bool,
}

impl Heights {
    /// `Mob::IsAirborne(entry)`: whether the ground or the air version of a
    /// move applies. `action` is the entry's ground action; one with status
    /// flag 2 ignores the target.
    ///
    /// Flying just off the floor counts as the ground here, unlike in
    /// [`Fighter::in_air`].
    fn acts_in_air(self, action: i32, actions: &MobAction) -> bool {
        self.up || (self.target_up && !actions.ignores_target_height(action))
    }
}

/// What the fighter tells its [`Command`].
pub(crate) struct FighterMobView<'a> {
    body_facing: Vec3,
    to_target: Option<Vec3>,
    airborne: bool,
    heights: Heights,
    touches_ground: bool,
    health: f32,
    max_health: f32,
    ki: f32,
    max_ki: f32,
    stamina: f32,
    stamina_broken: bool,
    stamina_cost_rate: f32,
    hit_landed: bool,
    hit_guarded: bool,
    hit_held_off: bool,
    blow_caught: bool,
    in_hitstop: bool,
    cancel_locked: bool,
    shot_just_guarded: bool,
    vanish_lock: f32,
    evasive_lock: Option<f32>,
    /// [`crate::DualPart::can_join`].
    can_join_dual: bool,
    is_bound_by_dual: bool,
    target_air_damage: bool,
    target_health: Option<f32>,
    target_sealed: bool,
    target_build: Option<u8>,
    used_skills: &'a [(i32, i32)],
    skill_levels: &'a SkillLevels,
    state: i32,
    /// The playing action as a share-state id (see `BacSet::share_base`).
    share_action: i32,
    action: &'a MobAction,
    shooting: &'a Shooting,
    form: Option<&'a Form>,
    /// Neither attacks nor skills nor boost dashes (`Mob +0x78`).
    is_barred: bool,
    is_swaying: bool,
    awoken_sealed: bool,
    skill_seals: SkillSeals,
    /// [`crate::BacSet::created`].
    created: Option<i32>,
    forbidden: u32,
    perks: Perks,
    ai_control: Option<AiControl>,
}

impl FighterMobView<'_> {
    fn skill_of(&self, slot: BcmSlot) -> Option<&SkillInfo> {
        let info = &self.action.bac().skill_info;
        info.get(slot.skill_index()?)?.as_ref()
    }
}

/// The stamina that a command costs at the rate of the fighter's buffs, which
/// that of evasive skills does not follow.
pub(crate) fn stamina_cost(entry: &BcmEntry, rate: f32) -> f32 {
    let is_evasive = entry.button_mask == buttons::EVASIVE;
    entry.stamina_cost as f32 * if is_evasive { 1.0 } else { rate }
}

/// The cancel window in which an action may answer a hit that it held off.
const COUNTER_WINDOW: u32 = 0x10;

impl FighterMobView<'_> {
    /// Whether one of the two blows of a DUAL ultimate is open to it, and it
    /// can pay for that.
    fn can_strike_dual_blow(&self, slot: BcmSlot, entry: &BcmEntry) -> bool {
        let bac = self.action.bac();
        let is_open = match entry.receiver_type {
            RECEIVER_START => {
                let info = slot.skill_index().and_then(|i| bac.skill_info[i].as_ref());
                entry.button_mask != 0 && info.is_some_and(|skill| skill.dual.is_some())
            }
            _ => self.can_join_dual,
        };
        is_open
            && dual::price(entry, bac).is_some_and(|price| match price {
                Price::Ki(ki) => self.has_free(free::KI) || self.ki >= f32::from(ki),
                Price::Health(health) => {
                    self.has_free(free::HEALTH) || self.health > f32::from(health)
                }
                Price::Stamina(stamina) => {
                    self.has_free(free::STAMINA)
                        || !self.stamina_broken
                            && self.stamina >= f32::from(stamina) * self.stamina_cost_rate
                }
            })
    }

    /// [`Fighter::is_free`].
    fn has_free(&self, what: u32) -> bool {
        self.perks.has_free(what) || self.forbidden & what != 0
    }
}

impl CommandMob for FighterMobView<'_> {
    fn is_skill_sealed(&self, slot: i32) -> bool {
        usize::try_from(slot).is_ok_and(|slot| self.skill_seals.is_sealed(slot))
    }

    /// `Mob::GetControlKind`: 0 a player, 1 a computer.
    fn training(&self) -> i32 {
        i32::from(self.ai_control.is_some())
    }
    fn status_hook_214(&self) -> i32 {
        i32::from(self.ai_control.is_some_and(|ai| ai.interrupts))
    }
    fn func_120030(&self) -> i32 {
        self.share_action
    }
    /// `Mob::IsOutOfKi`.
    fn hold_loop_end_0cffc0(&self) -> bool {
        self.ki <= 0.0
    }
    /// `Mob::GetStat304`: the ki bar is full.
    fn hold_loop_end_0cffd0(&self) -> bool {
        self.ki >= self.max_ki
    }
    fn action_id(&self) -> i32 {
        self.action.action_id()
    }
    fn flags_58(&self) -> u32 {
        self.forbidden
    }
    fn flags_78(&self) -> u32 {
        if self.is_barred { scouter::FLAGS_78 } else { 0 }
    }
    fn action_frame(&self) -> u32 {
        if self.action.is_active() {
            self.action.frame() as u32
        } else {
            0
        }
    }
    fn command_frame(&self) -> u32 {
        if self.action.is_active() {
            self.action.command_frame() as u32
        } else {
            0
        }
    }
    fn has_cancel_mask(&self, mask: u32) -> i32 {
        self.action.cancel_window_count(mask)
    }
    fn check_cancel_flag(&self, mask: u32, frame: i32) -> bool {
        self.action.is_active() && self.action.is_in_cancel_window(mask, frame)
    }
    fn has_lock_target(&self) -> bool {
        self.to_target.is_some()
    }
    fn check_bcm_resources(&self, slot: BcmSlot, resolved: &BcmEntry, _hold: bool) -> bool {
        // Entries for created characters (1), or those of one race.
        let is_right = match resolved.model {
            0 => true,
            1 => self.created.is_some(),
            model => self.created == Some(i32::from(model) + 0x64 - 2),
        };
        if !is_right {
            return false;
        }
        // `Mob::vf57`: a move for targets of one size, such as giants.
        let build = resolved.target_build;
        if build != 0 && self.target_build.is_some_and(|target| target != build) {
            return false;
        }
        // Commands without a button that follow a special just guard (0x10)
        // or need a quest's marker as the target (0x20). Neither exists here.
        // Only created characters have them, in their own list.
        if resolved.extra_flags & 0x30 != 0 {
            return false;
        }
        if resolved.receiver_type == 5 && self.is_swaying {
            return false;
        }
        // The two blows of a DUAL ultimate have prices of their own.
        let cheaper;
        let resolved = if matches!(resolved.receiver_type, RECEIVER_START | RECEIVER_JOIN) {
            if !self.can_strike_dual_blow(slot, resolved) {
                return false;
            }
            cheaper = dual::without_costs(resolved);
            &cheaper
        } else {
            resolved
        };
        // Ki cost & threshold (`Mob::vf57`, lines 13970..13995).
        let is_awoken = match slot.skill_index() {
            Some(index) => index == 8,
            None => resolved.button_mask & buttons::AWOKEN != 0,
        };
        if is_awoken && self.awoken_sealed {
            return false;
        }
        let pays_ki = !self.has_free(free::KI) || is_awoken;
        let ki_cost = resolved.ki_cost();
        if pays_ki && ki_cost != 0 && f32::from(ki_cost) > self.ki {
            return false;
        }
        if pays_ki && resolved.ki_limit != 0 {
            if resolved.ki_limit > 0 {
                if self.ki < f32::from(resolved.ki_limit) {
                    return false;
                }
            } else if self.ki > f32::from(-resolved.ki_limit) {
                return false;
            }
        }
        // Health cost & threshold (`Mob::vf57`, lines 14003..14027).
        let pays_health = !self.has_free(free::HEALTH);
        let health_cost = resolved.health_cost();
        if pays_health && health_cost != 0 && f32::from(health_cost) >= self.health {
            return false;
        }
        let health_limit = resolved.health_limit();
        let health_rate = resolved.health_rate();
        if !pays_health {
            // Neither counts.
        } else if health_limit != 0 {
            if health_limit > 0 {
                if f32::from(health_limit) > self.health {
                    return false;
                }
            } else if f32::from(-health_limit) < self.health {
                return false;
            }
        } else if health_rate != 0.0 && self.max_health > 0.0 {
            let rate = self.health / self.max_health;
            if health_rate > 0.0 {
                if rate < health_rate {
                    return false;
                }
            } else if rate > -health_rate {
                return false;
            }
        }
        // Stamina cost (`Mob::vf57`, lines 14030..14045).
        let stamina_cost = stamina_cost(resolved, self.stamina_cost_rate);
        if !self.has_free(free::STAMINA)
            && stamina_cost > 0.0
            && (stamina_cost > self.stamina || self.stamina_broken)
        {
            return false;
        }
        // Z-vanish lockout (`Mob::vf57`, line 14043: `Timer1e38(4) > 0`).
        if resolved.receiver_type == 7 && self.vanish_lock > 0.0 {
            return false;
        }
        // The same for the other commands of someone held by a throw.
        if self.state == MobStateId::LockSkillDamage as i32
            && resolved.receiver_type != 7
            && self.evasive_lock.is_some_and(|frames| frames > 0.0)
        {
            return false;
        }
        let skill_slot = slot.skill_index().map_or(-1, |i| i as i32);
        let skill = self.skill_of(slot);
        if !self.skill_levels.allow(resolved, skill) {
            return false;
        }
        // The next clock has another size than those that are set.
        let sets_clocks = resolved.special() == BcmEntry::SETS_CLOCKS;
        if resolved.cancel_flags & 0x100_0000 == 0
            && sets_clocks
            && self.shooting.has_clock_like(skill_slot, resolved.bac_id)
        {
            return false;
        }
        let params = self.action.bac().params();
        let ctx = ActivatorContext {
            airborne: self
                .heights
                .acts_in_air(resolved.bac_id as i32 + slot.action_base(), self.action),
            touches_ground: self.touches_ground,
            to_target: self.to_target,
            near: params.near,
            contact: params.contact,
            looping: resolved.loop_node.is_some(),
            hit_landed: self.hit_landed,
            hit_guarded: self.hit_guarded,
            target_air_damage: self.target_air_damage,
            target_health: self.target_health,
            target_sealed: self.target_sealed,
            is_used: skill
                .is_some_and(|skill| self.used_skills.contains(&(skill_slot, skill.number))),
            stamina_broken: self.stamina_broken,
            hit_by_skill: self.shooting.links.contains(&skill_slot),
            shot_near: self.shooting.near,
            shot_caught: self.shooting.caught,
            shot_met_ground: self.shooting.met_ground,
            blow_caught: self.blow_caught,
            can_answer: self.hit_held_off
                && self
                    .action
                    .is_in_cancel_window(COUNTER_WINDOW, self.action.command_frame() >> 16),
            shot_live: if sets_clocks {
                self.shooting.clocks_ready(skill_slot) >= self.skill_levels.clocks(skill)
            } else {
                self.shooting.has_live(skill_slot)
            },
            ki_blast_ready: self.shooting.ready,
            form: FormContext::new(self.form, resolved, skill),
        };
        activator_conditions_allow(resolved.cancel_flags, &ctx)
    }
    fn check_bcm_bac_entry(&self, states: u32, entry: &BcmEntry) -> bool {
        if self.is_bound_by_dual {
            return false;
        }
        // An action that lets the fighter move again counts as idle.
        let frame = self.action.command_frame() >> 16;
        let open = |mask| self.action.is_active() && self.action.is_in_cancel_window(mask, frame);
        let free = states & 1 != 0
            && (open(0x2) || (open(0x10_0000) && matches!(entry.receiver_type, 1 | 10)));
        // Damage (`Mob::IsBusy`, 0x10): being thrown counts once the throw
        // allows evasive skills.
        let thrown = states & 0x10 != 0
            && self.state == MobStateId::LockSkillDamage as i32
            && self.evasive_lock.is_some();
        free || thrown || activator_state_allows(states, self.state, self.share_action)
    }
    fn action_state(&self) -> i32 {
        self.state
    }
    fn flags_60(&self) -> u32 {
        if self.shot_just_guarded { 0x10_0000 } else { 0 }
    }
    fn flags_54(&self) -> u32 {
        let mut f = 0u32;
        if self.airborne {
            f |= 0x10;
        }
        if self.cancel_locked {
            f |= 0x100;
        }
        if self.in_hitstop {
            f |= 0x2000;
        }
        if self.hit_landed {
            f |= 0x10000;
        }
        if self.hit_guarded {
            f |= 0x20000;
        }
        f
    }
    fn facing(&self) -> Vec3 {
        self.body_facing
    }
}

/// Which marks of a beating a body shows with this share of its health: scuffs from half of
/// it down, and blood besides from 30% (`Mob::vf37`, `0x1400da910`).
pub fn battle_damage(health: f32) -> [bool; 2] {
    [health <= 0.5, health <= 0.3]
}

impl Fighter {
    /// See [`battle_damage`]. Recovered health takes the marks away again.
    pub fn battle_damage(&self) -> [bool; 2] {
        battle_damage(self.health / self.max_health)
    }

    /// Gives the fighter the stats of its character (`SpecParamSystem::SetupStats`),
    /// with full health and stamina and no ki. `SetupStats` fills the ki too, but
    /// battles in the game mostly start without any.
    pub fn set_stats(&mut self, stats: &CharaStats, setting: &BattleSetting) {
        self.max_health = stats.health;
        self.health = stats.health;
        self.max_ki = stats.ki;
        self.ki = 0.0;
        self.max_stamina = stats.stamina;
        self.stamina = stats.stamina;
        self.stats.set_chara(stats, setting);
        self.buffs = None;
        self.form = None;
        self.super_soul = None;
        self.imposed = None;
        self.statuses = Statuses::default();
        self.skill_seals = SkillSeals::default();
        self.taunts = Taunts::default();
    }

    pub fn new(id: u32, name: &str, team: Team, position: Vec3) -> Self {
        Self {
            id,
            name: name.into(),
            team,
            position,
            body: Body::default(),
            shape: BodyShape::USUAL,
            chara_collision: true,
            phys_mass: DEFAULT_PHYS_MASS,
            view_height: 1.0,
            center_height: FIGHTER_HALF_HEIGHT,
            level: false,
            tracked_from: None,
            reach: 1.0,
            size_class: 2,
            build: 4,
            kin: None,
            powered_up: false,
            velocity: Vec3::ZERO,
            facing: Vec3::NEG_Z,
            health: DEFAULT_MAX_HEALTH,
            max_health: DEFAULT_MAX_HEALTH,
            ki: DEFAULT_START_KI,
            max_ki: DEFAULT_MAX_KI,
            stamina: DEFAULT_MAX_STAMINA,
            max_stamina: DEFAULT_MAX_STAMINA,
            stats: MobStats::default(),
            damage: DamageState::new(id),
            grab: GrabState::default(),
            dual: DualPart::default(),
            target_air_damage: false,
            target_health: None,
            target_sealed: false,
            target_build: None,
            lifts_seal: false,
            revives_target: false,
            assisting: None,
            assisted: Assisted::default(),
            used_skills: Vec::new(),
            skill_levels: SkillLevels::default(),
            state: MobShareState::default(),
            airborne: false,
            air_lock: false,
            strafing: false,
            turn: 0.0,
            turn_rate: TURN_RATE,
            pitch: 0.0,
            pitch_to: 0.0,
            lean: 0.0,
            max_lean: 0.0,
            move_velocity: Vec3::ZERO,
            stick_world: Vec3::ZERO,
            stick_raw: (0, 0),
            path: None,
            warp_offset: None,
            placed: false,
            preview_move: false,
            lock_on: None,
            target_watch: TargetWatch::default(),
            is_played: false,
            target: None,
            floor: 0.0,
            no_footing: false,
            ceiling_height: 200.0,
            home: position,
            command: Self::default_command(),
            mob_action: MobAction::new(Arc::new(BacSet::default())),
            root_turn: 0.0,
            turned_early: false,
            target_behind: false,
            pending: None,
            homebrew: Homebrew::default(),
            shooting: Shooting::default(),
            aim: Aim::default(),
            sub_buffer: CharaSubBuffer::default(),
            scouter: Scouter::default(),
            perks: Perks::default(),
            buffs: None,
            form: None,
            super_soul: None,
            imposed: None,
            statuses: Statuses::default(),
            skill_seals: SkillSeals::default(),
            taunts: Taunts::default(),
            clash: None,
            form_charas: Arc::default(),
            ai_data: None,
            ai: None,
            ai_control: None,
            presence: Presence::Here,
        }
    }

    fn default_command() -> Command {
        let mut command = Command::new(Arc::new(BcmSet::default()));
        command.set_pad_layout(Arc::new(PadLayout::xv2_default()));
        command
    }

    /// Sets this player's button layout and flick assist. Part of match
    /// setup: online, both peers must apply the same settings.
    pub fn set_controls(&mut self, layout: Arc<PadLayout>, flick_assist: FlickAssist) {
        self.command.set_pad_layout(layout);
        self.command.set_flick_assist(flick_assist);
    }

    /// Installs the character's command trees and returns to the root.
    pub fn set_bcm(&mut self, bcm: Arc<BcmSet>) {
        self.command.set_bcm(bcm);
        self.mob_action.stop();
    }

    /// Installs the character's BAC files and stops the current action.
    pub fn set_bac(&mut self, bac: Arc<BacSet>) {
        self.mob_action.set_bac(bac);
    }

    /// While playing an attacker's borrowed animation in `LockSkillDamage`,
    /// returns the attacker's fighter `id` so the renderer can pose this
    /// character with the attacker's `.ean` bank.
    pub fn grab_anim_owner(&self) -> Option<u32> {
        (self.state.id == MobStateId::LockSkillDamage)
            .then_some(self.grab.attacker_id)
            .flatten()
    }

    /// Whose animations the playing clip is from, if not its own: as
    /// [`Self::grab_anim_owner`], and in a DUAL ultimate the one whose skill
    /// it is, but for the clips of the skill alone.
    pub fn anim_owner(&self, ean_type: i16) -> Option<u32> {
        if skill_bank_slot(ean_type).is_some() && self.dual_skill_owner().is_some() {
            return self.dual_skill_owner();
        }
        self.grab_anim_owner()
    }

    /// The fighter whose skill it plays in a DUAL ultimate, if not its own.
    pub fn dual_skill_owner(&self) -> Option<u32> {
        let borrows = self.state.id.is_dual() && self.mob_action.is_borrowing_bac();
        self.dual.owner_id.filter(|_| borrows)
    }

    /// The way the body is seen to face: [`Self::facing`] plus the turn of the
    /// playing clip, which the facing takes over only when the action ends.
    fn body_facing(&self) -> Vec3 {
        rotate_y(self.facing, self.mob_action.root_yaw())
    }

    /// Looking through the scouter and being candy leave a fighter only its
    /// own two feet.
    pub(crate) fn is_barred(&self) -> bool {
        self.scouter.is_open() || self.statuses.is_candy()
    }

    pub(crate) fn mob_view(&self) -> FighterMobView<'_> {
        FighterMobView {
            body_facing: self.body_facing(),
            to_target: self.to_target(),
            airborne: self.in_air(),
            heights: self.heights(),
            touches_ground: self.altitude() <= GROUND_CONTACT,
            health: self.health,
            max_health: self.max_health,
            ki: self.ki,
            max_ki: self.max_ki,
            stamina: self.stamina,
            stamina_broken: self.stats.is_stamina_broken(),
            stamina_cost_rate: self.stamina_cost_rate(),
            hit_landed: self.damage.hit_landed,
            hit_guarded: self.damage.hit_guarded,
            hit_held_off: self.damage.hit_held_off,
            blow_caught: self.damage.blow_caught,
            in_hitstop: self.damage.in_hitstop,
            cancel_locked: self.damage.cancel_locked,
            shot_just_guarded: self.damage.shot_just_guarded,
            vanish_lock: self.damage.vanish_lock,
            evasive_lock: self.grab.evasive_lock,
            can_join_dual: self.dual.can_join,
            is_bound_by_dual: self.is_bound_by_dual(),
            target_air_damage: self.target_air_damage,
            target_health: self.target_health,
            target_sealed: self.target_sealed,
            target_build: self.target_build,
            used_skills: &self.used_skills,
            skill_levels: &self.skill_levels,
            state: self.state.id as i32,
            share_action: self.mob_action.action_id() - self.mob_action.bac().share_base,
            action: &self.mob_action,
            shooting: &self.shooting,
            form: self.form.as_deref(),
            is_barred: self.is_barred(),
            is_swaying: self.is_swaying(),
            awoken_sealed: self.statuses.is_sealed(),
            skill_seals: self.skill_seals,
            created: self.mob_action.bac().created,
            forbidden: self.statuses.forbidden(),
            perks: self.perks,
            ai_control: self.ai_control,
        }
    }

    /// `Mob::CanUseSkill` (0x1400d04e0) for the skill in `slot` (0 to 8):
    /// whether it could start now, by the current action, its costs and its
    /// conditions. The HUD shows it.
    ///
    /// Left out, because the sim has none of it: skills that a mission or a
    /// transformation forbids, and those that need a partner.
    pub fn can_use_skill(&self, slot: usize) -> bool {
        let same_file = self.waits_for_skill(slot);
        let cancels = match slot {
            0..=3 => self.can_cancel_any(0x201) || (self.can_cancel_any(0x1_0000) && !same_file),
            4 | 5 => self.can_cancel_any(0x401) || (self.can_cancel_any(0x2_0000) && !same_file),
            6 => self.can_cancel_any(0x1401),
            7 => true,
            8 => self.can_cancel_any(0x20_0401),
            _ => false,
        };
        cancels && self.meets_skill_conditions(slot)
    }

    /// The same for the awoken skill while another skill plays.
    pub fn can_follow_with_awoken(&self) -> bool {
        self.can_cancel_any(0x20_0000) && self.meets_skill_conditions(8)
    }

    /// `MobStateUtil::IsPlainMove` (0x140120d90): whether it moves, guards or
    /// lies there, rather than acts or reels from a blow. Besides the states
    /// there are actions that count.
    pub(crate) fn is_plain_move(&self) -> bool {
        let action = self.mob_action.action_id() - self.mob_action.bac().share_base;
        self.state.id.is_plain_move()
            || matches!(
                action,
                166 | 167 | 185..=187 | 192 | 200 | 201 | 204 | 219 | 264..=268 | 273..=276
                    | 410 | 411 | 415 | 425 | 430 | 435 | 603 | 604 | 700..=708 | 710 | 711
                    | 713 | 714 | 716 | 717 | 750..=762
            )
    }

    /// Whether the current action belongs to a skill (`Mob::GetSkillType`).
    pub fn is_in_skill(&self) -> bool {
        self.mob_action.action_id() >= SKILL_BAC_BASE[0]
    }

    /// Whether the effect of a held ki blast button shows (`Mob +0x1a50`, set
    /// by the update of `Mob`): until the button is let go or a skill starts,
    /// the ki blast itself included. Only for ki blasts that ask for it.
    pub fn shows_ki_blast_hold(&self) -> bool {
        const KI_BLAST: usize = 7;
        let info = &self.mob_action.bac().skill_info[KI_BLAST];
        info.as_ref().is_some_and(|skill| skill.has_hold_effect)
            && self.command.is_ki_blast_held()
            && self.command.buffered_result().skill_slot().is_none()
    }

    /// Whether the last command came from the skill in `slot`.
    fn waits_for_skill(&self, slot: usize) -> bool {
        let last = self.command.buffered_result().node;
        last.is_some_and(|n| n.slot == BcmSlot::Skill(slot as u8))
    }

    /// Whether the current action can be cancelled into one of these categories.
    fn can_cancel_any(&self, mask: u32) -> bool {
        let mob = self.mob_view();
        let mut bits = (0..u32::BITS).map(|i| 1 << i).filter(|b| mask & b != 0);
        bits.any(|b| self.command.can_cancel_category(b, false, &mob))
    }

    /// Whether one of the skill's commands may start in this state, and the
    /// fighter can pay for it.
    pub(crate) fn meets_skill_conditions(&self, slot: usize) -> bool {
        if self.statuses.forbids(forbidden::skill(slot)) || self.skill_seals.is_sealed(slot) {
            return false;
        }
        let slot = BcmSlot::Skill(slot as u8);
        let mob = self.mob_view();
        self.command.bcm().file(slot).is_some_and(|file| {
            file.children_of(0).any(|e| {
                e.bac_id >= 0
                    && mob.check_bcm_bac_entry(e.bac_entry_id_1c, e)
                    && mob.check_bcm_resources(slot, e, false)
            })
        })
    }

    /// The command to change, with what the fighter tells it.
    pub(crate) fn command_and_view(&mut self) -> (&mut Command, FighterMobView<'_>) {
        let view = FighterMobView {
            body_facing: self.body_facing(),
            to_target: self.to_target(),
            airborne: self.in_air(),
            heights: self.heights(),
            touches_ground: self.altitude() <= GROUND_CONTACT,
            health: self.health,
            max_health: self.max_health,
            ki: self.ki,
            max_ki: self.max_ki,
            stamina: self.stamina,
            stamina_broken: self.stats.is_stamina_broken(),
            stamina_cost_rate: self.stamina_cost_rate(),
            hit_landed: self.damage.hit_landed,
            hit_guarded: self.damage.hit_guarded,
            hit_held_off: self.damage.hit_held_off,
            blow_caught: self.damage.blow_caught,
            in_hitstop: self.damage.in_hitstop,
            cancel_locked: self.damage.cancel_locked,
            shot_just_guarded: self.damage.shot_just_guarded,
            vanish_lock: self.damage.vanish_lock,
            evasive_lock: self.grab.evasive_lock,
            can_join_dual: self.dual.can_join,
            is_bound_by_dual: self.is_bound_by_dual(),
            target_air_damage: self.target_air_damage,
            target_health: self.target_health,
            target_sealed: self.target_sealed,
            target_build: self.target_build,
            used_skills: &self.used_skills,
            skill_levels: &self.skill_levels,
            state: self.state.id as i32,
            share_action: self.mob_action.action_id() - self.mob_action.bac().share_base,
            action: &self.mob_action,
            shooting: &self.shooting,
            form: self.form.as_deref(),
            is_barred: self.is_barred(),
            is_swaying: self.is_swaying(),
            awoken_sealed: self.statuses.is_sealed(),
            skill_seals: self.skill_seals,
            created: self.mob_action.bac().created,
            forbidden: self.statuses.forbidden(),
            perks: self.perks,
            ai_control: self.ai_control,
        };
        (&mut self.command, view)
    }

    /// `Mob +0x54 & 0x30`: in the air, whether flying or held there by the
    /// action.
    pub fn in_air(&self) -> bool {
        self.airborne || self.air_lock
    }

    /// `Mob::ResolveAction` (0x1400c1160): the action a committed command
    /// starts, after putting the fighter on the ground or in the air as the
    /// entry wants. An entry can name one action for the ground, one for the
    /// air and one for a locked-on target.
    ///
    /// All ids of the entry count from [`CommandResult::action_base`].
    fn resolve_action(&mut self, result: &CommandResult) -> Option<i32> {
        const CONDITION_GROUND: u32 = 0x1;
        const CONDITION_AIR: u32 = 0x2;
        let entry = result.resolved?;
        if let Some((_, action)) = dual::blow_of(&entry, result.skill_slot()) {
            return Some(action);
        }
        let base = result.action_base()?;
        let mut id = entry.bac_id as i32 + base;
        if let Some(air_id) = entry.air_bac_id() {
            self.airborne = self.heights().acts_in_air(id, &self.mob_action);
            if self.airborne {
                id = air_id as i32 + base;
            }
        } else if entry.cancel_flags & CONDITION_GROUND != 0 {
            self.airborne = false;
        } else if entry.cancel_flags & CONDITION_AIR != 0 {
            self.airborne = true;
        }
        if self.target.is_some()
            && let Some(target_id) = entry.target_bac_id()
        {
            id = target_id as i32 + base;
        }
        Some(id)
    }

    fn heights(&self) -> Heights {
        Heights {
            up: self.no_footing || self.altitude() >= 0.5,
            target_up: !self.target_air_damage
                && self.target.is_some_and(|t| t.airborne && t.altitude >= 1.0),
        }
    }

    /// One tick of `Mob`'s update: advances the current action, samples
    /// input into the command ring and evaluates the BCM tree. A matched
    /// command starts its action (the skill state); otherwise the current
    /// state runs. Then the action's items turn the body, warp it or start
    /// a homing path. `target` is the lock-on target.
    pub fn update_command(&mut self, input: &PlayerInput, target: Option<LockTarget>) {
        self.update_command_in(input, target, None);
    }

    /// [`Self::update_command`] with stage geometry for `Mob::StartPath`'s
    /// initial body raycast (`MobBodyCastRay`).
    pub(crate) fn update_command_in(
        &mut self,
        input: &PlayerInput,
        target: Option<LockTarget>,
        terrain: Option<&Terrain>,
    ) {
        self.target = target;
        self.stick_world = input.world_stick();
        self.stick_raw = (input.stick_x, input.stick_y);
        // `Mob::vf37`: whatever holds the body without a damage state, such as
        // armour, ends the combo. Being thrown does not.
        let is_hurt =
            self.state.id.is_damage_state() || self.state.id == MobStateId::LockSkillDamage;
        if !is_hurt {
            self.stats.combo_count = 0;
        }
        self.tick_stamina();
        self.shooting.count_ready(self.target.is_some());
        if self.tick_hitstop() {
            // Frozen in hitstop (`Mob::Func0EB1C0`): keep sampling the input
            // ring (which extends the buffer while `flags_54 & 0x2000` is set),
            // but freeze action playback and state transitions.
            let (command, view) = self.command_and_view();
            command.update_input(input, &view);
            return;
        }
        self.tick_combat_timers();
        if self.mob_action.is_active() {
            self.mob_action.set_in_air(self.in_air());
            if self.state.id.is_frozen() {
                self.mob_action.hold();
            } else {
                self.mob_action.advance_by(self.damage.speed());
            }
        }
        if self.state.id == MobStateId::Dead {
            if self.gets_up() {
                self.change_state(MobStateId::Wakeup);
            }
            // It can still change its target, and assist.
            let (command, view) = self.command_and_view();
            command.update_input(input, &view);
            return;
        }
        self.target_behind = self.is_target_behind();
        let (command, view) = self.command_and_view();
        command.update_input(input, &view);
        let result = command.update_command(&view);
        if result.is_valid()
            && let Some(id) = self.resolve_action(&result)
        {
            let was_turning = self.is_turning_around();
            self.begin_skill(id, &result);
            // `Mob::UpdateDelayedState` looks again after the commands, so
            // the attack goes by the way the last clip left the body. One
            // that cuts a turn-around short counts as facing the target for
            // its first tick.
            self.target_behind =
                self.is_target_behind() && (!was_turning || self.is_turning_around());
            // The game runs the new state in the same tick, where the buttons
            // still count as just pressed.
            if self.light_attack_is_flash_revive() {
                self.change_state(MobStateId::FlashRevive);
            }
        } else if !self.update_delayed_state() {
            self.update_hold_loop();
            self.update_charge();
            self.update_state(FIXED_DT);
        }
        self.mob_action.end_commands();
        self.run_body_items(terrain);
        if !self.state.id.is_frozen()
            && let Some(id) = self.shooting.action_after_shots(FIXED_DT)
        {
            self.start_action(id);
        }
        self.ease_facing();
    }

    /// Moves the body for this tick, if nobody else moves.
    #[cfg(test)]
    pub(crate) fn apply_input(&mut self, dt: f32) {
        let step = self.move_by_state();
        self.move_by_action(step, dt);
    }

    /// Moves the body by what its state set: a push, a throw, a jump. `Mob::vf37` does that for
    /// every fighter before any action moves one (`vf39`). Returns the step.
    pub(crate) fn move_by_state(&mut self) -> Vec3 {
        if self.stands_still() {
            return Vec3::ZERO;
        }
        let damage = &self.damage;
        let step = if damage.pull_active || damage.launch_active || damage.push_active {
            self.damage_physics_step()
        } else if self.state.id == MobStateId::WallDown {
            let act = self.mob_action.action_id() - self.mob_action.bac().share_base;
            if matches!(act, 0xac | 0xae) {
                self.wall_fall_step(self.state.timer)
            } else {
                Vec3::ZERO
            }
        } else {
            (self.move_velocity + self.jump_move()) * self.assisted.speed
        };
        self.position += step;
        step
    }

    /// Moves the body by this tick's action (BAC movement items, homing and animation root
    /// motion), after [`Self::move_by_state`] moved it by `step`.
    pub(crate) fn move_by_action(&mut self, step: Vec3, dt: f32) {
        self.placed = false;
        if self.stands_still() {
            self.velocity = Vec3::ZERO;
            return;
        }
        let warped = self.warp_offset.is_some();
        let is_thrown =
            self.damage.pull_active || self.damage.launch_active || self.damage.push_active;
        let mut delta = self.action_move();
        if !is_thrown && self.state.id != MobStateId::WallDown {
            delta *= self.assisted.speed;
        }
        // A warp is no speed: nothing should lead the target by it.
        self.velocity = if warped {
            Vec3::ZERO
        } else {
            (step + delta) / dt
        };
        self.position += delta;
    }

    /// Whether nothing moves the body in this tick.
    fn stands_still(&self) -> bool {
        self.damage.in_hitstop || self.state.id == MobStateId::Dead
    }

    /// Character space to world, with XV2's character axes: `-Z` forward,
    /// `+Y` up, and `+X` along `facing x Y` (the rotation that takes `-Z`
    /// to the facing; `Command` uses the same basis).
    pub fn local_to_world(&self, local: Vec3) -> Vec3 {
        Self::local_to_world_along(self.facing, local)
    }

    /// [`Self::local_to_world`] with `forward` in place of the facing.
    pub fn local_to_world_along(forward: Vec3, local: Vec3) -> Vec3 {
        let fwd = Vec3::new(forward.x, 0.0, forward.z).normalize_or(Vec3::Z);
        let right = fwd.cross(Vec3::Y);
        right * local.x + Vec3::Y * local.y - fwd * local.z
    }

    /// `BattleUtil::HitsCeiling` (`0x140279620`): whether the fighter's own
    /// velocity takes it into a ceiling less than `reach` away. The ray starts
    /// at the top of the body and aims at a point 200 along the velocity from
    /// the feet. The level `ceiling` counts as an invisible wall on stages
    /// without collision data.
    fn hits_ceiling(&self, terrain: &Terrain, ceiling: f32, reach: f32) -> bool {
        const RAY_LENGTH: f32 = 200.0;
        const CEILING_NORMAL_Y: f32 = -0.9;
        /// A body pressed against a ceiling must not start above it by
        /// rounding.
        const SLACK: f32 = 0.01;
        let Some(way) = self.move_velocity.try_normalize() else {
            return false;
        };
        let from = self.feet() + Vec3::Y * (self.body.height - SLACK);
        let to = self.feet() + way * RAY_LENGTH;
        match terrain {
            Terrain::Mesh(mesh) => mesh.cast_ray(from, to).is_some_and(|hit| {
                hit.point.distance(from) < reach
                    && hit.normal.y <= CEILING_NORMAL_Y
                    && layer::is_ceiling(hit.layer)
            }),
            Terrain::Heights(_) => {
                to.y > from.y && {
                    let share = ((ceiling - from.y) / (to.y - from.y)).max(0.0);
                    from.distance(to) * share < reach
                }
            }
        }
    }

    /// Moves the body from `from` to its current position as far as the
    /// stage allows, and keeps it below the ceiling and inside the arena.
    pub fn constrain(&mut self, from: Vec3, terrain: &Terrain, arena_radius: f32, ceiling: f32) {
        let to_feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
        let mut to = self.position;
        let on_path = self.path.is_some();
        let in_air = self.in_air() || on_path;
        if !in_air {
            // On foot the floor sets the height; an action's own vertical
            // motion does not lift the body off it.
            to.y = from.y;
        }
        let moved = terrain.move_body(from - to_feet, to - to_feet, self.body, in_air);
        self.floor = moved.floor;
        self.no_footing = moved.no_footing;
        self.position = moved.feet + to_feet;
        if on_path && !self.air_lock {
            // `UpdateGrounded` after a step along the path.
            self.airborne = self.altitude() > GROUND_CONTACT || self.is_on_pole();
        }
        self.keep_off_floor();
        if moved.feet.y <= moved.floor {
            self.velocity.y = self.velocity.y.max(0.0);
        }
        if self.position.y > ceiling {
            self.position.y = ceiling;
            self.velocity.y = self.velocity.y.min(0.0);
        }
        // `PhysChar::m_ceilingHeightb4` (`PhysChar.cpp:386..415`): ray from
        // mid-body up to `feet.y + 200.0`.
        let half = self.body.height * 0.5;
        self.ceiling_height = terrain.ceiling_above(
            self.feet() + Vec3::Y * half,
            (200.0 - half).max(0.0),
            ceiling,
        );
        // Ceiling & wall contact detection for airborne knockback states
        // (`BattleUtil::HitsCeiling(mob, 2.0)` and
        // `MobStateCheckWallCollision(0.5)`).
        self.damage.ceiling_hit = matches!(
            self.state.id,
            MobStateId::BlowDown
                | MobStateId::SpinDown
                | MobStateId::FloatDown
                | MobStateId::DualStarterDamage
        ) && self.hits_ceiling(terrain, ceiling, 2.0);
        self.damage.hit_wall_normal = None;
        if matches!(
            self.state.id,
            MobStateId::BlowDown | MobStateId::DualStarterDamage | MobStateId::DualTargetFlight
        ) {
            let horiz = Vec3::new(self.move_velocity.x, 0.0, self.move_velocity.z);
            if horiz.length_squared() > 1e-4 {
                let dir = horiz.normalize();
                // `Mob::FindWall` (`mob_decomp.cpp:15848`): steep head-on
                // impact against a splattable (non-invisible) wall.
                if let Some(hit) = terrain.cast_sphere(from, from + dir * 0.6, 0.5)
                    && hit.splattable
                    && hit.normal.y.abs() < 0.3
                    && hit.normal.dot(dir) < -0.5
                {
                    let n = Vec3::new(hit.normal.x, 0.0, hit.normal.z).normalize_or_zero();
                    if n != Vec3::ZERO {
                        self.damage.hit_wall_normal = Some(n);
                    }
                }
            }
        }
        let flat = Vec3::new(self.position.x, 0.0, self.position.z);
        let dist = flat.length();
        if dist > arena_radius {
            let pulled = flat * (arena_radius / dist);
            self.position.x = pulled.x;
            self.position.z = pulled.z;
        }
    }
}

impl Checksum for Team {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for Body {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { height, radius } = self;
        height.checksum(h);
        radius.checksum(h);
    }
}

impl Checksum for BodyShape {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            own_hits,
            skill_hits,
            shared_hits,
            head,
            pelvis,
            height,
            radius,
        } = self;
        for factor in [
            own_hits,
            skill_hits,
            shared_hits,
            head,
            pelvis,
            height,
            radius,
        ] {
            factor.checksum(h);
        }
    }
}

impl Checksum for Fighter {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            id,
            name,
            team,
            position,
            body,
            shape,
            chara_collision,
            phys_mass,
            view_height,
            center_height,
            level,
            tracked_from,
            reach,
            size_class,
            build,
            kin,
            powered_up: _, // false between ticks
            velocity,
            facing,
            health,
            max_health,
            ki,
            max_ki,
            stamina,
            max_stamina,
            stats,
            damage,
            grab,
            dual,
            target_air_damage,
            target_health,
            target_sealed,
            target_build,
            lifts_seal,
            revives_target,
            assisting,
            assisted,
            used_skills,
            skill_levels,
            state,
            airborne,
            air_lock,
            strafing,
            turn,
            turn_rate,
            pitch,
            pitch_to,
            lean,
            max_lean,
            move_velocity,
            stick_world,
            stick_raw,
            path,
            warp_offset,
            placed,
            preview_move,
            lock_on,
            target_watch,
            is_played,
            target,
            floor,
            no_footing,
            ceiling_height,
            home,
            command,
            mob_action,
            root_turn,
            turned_early,
            target_behind,
            pending,
            homebrew,
            shooting,
            aim,
            sub_buffer,
            scouter,
            perks,
            buffs,
            form,
            super_soul,
            imposed,
            statuses,
            skill_seals,
            taunts,
            clash,
            ai_data: _,
            form_charas: _, // static data
            ai,
            ai_control,
            presence,
        } = self;
        // Destructured so that adding a field without hashing it fails to compile.
        id.checksum(h);
        name.checksum(h);
        team.checksum(h);
        position.checksum(h);
        body.checksum(h);
        shape.checksum(h);
        chara_collision.checksum(h);
        phys_mass.checksum(h);
        view_height.checksum(h);
        center_height.checksum(h);
        level.checksum(h);
        tracked_from.checksum(h);
        reach.checksum(h);
        size_class.checksum(h);
        build.checksum(h);
        kin.map(|(race, gender)| u32::from(race) << 8 | u32::from(gender))
            .checksum(h);
        velocity.checksum(h);
        facing.checksum(h);
        health.checksum(h);
        max_health.checksum(h);
        ki.checksum(h);
        max_ki.checksum(h);
        stamina.checksum(h);
        max_stamina.checksum(h);
        stats.checksum(h);
        damage.checksum(h);
        grab.checksum(h);
        if *dual != DualPart::default() {
            dual.checksum(h);
        }
        target_air_damage.checksum(h);
        target_health.checksum(h);
        target_sealed.checksum(h);
        target_build.checksum(h);
        lifts_seal.checksum(h);
        if *revives_target {
            revives_target.checksum(h);
        }
        if let Some(assisting) = assisting {
            assisting.checksum(h);
        }
        if *assisted != Assisted::default() {
            assisted.checksum(h);
        }
        for (slot, number) in used_skills {
            slot.checksum(h);
            number.checksum(h);
        }
        skill_levels.checksum(h);
        state.checksum(h);
        airborne.checksum(h);
        air_lock.checksum(h);
        strafing.checksum(h);
        turn.checksum(h);
        turn_rate.checksum(h);
        pitch.checksum(h);
        pitch_to.checksum(h);
        lean.checksum(h);
        max_lean.checksum(h);
        move_velocity.checksum(h);
        stick_world.checksum(h);
        stick_raw.0.checksum(h);
        stick_raw.1.checksum(h);
        path.checksum(h);
        warp_offset.checksum(h);
        placed.checksum(h);
        preview_move.checksum(h);
        lock_on.checksum(h);
        if *target_watch != TargetWatch::default() {
            target_watch.checksum(h);
        }
        is_played.checksum(h);
        target.checksum(h);
        floor.checksum(h);
        no_footing.checksum(h);
        ceiling_height.checksum(h);
        home.checksum(h);
        command.checksum(h);
        mob_action.checksum(h);
        root_turn.checksum(h);
        turned_early.checksum(h);
        target_behind.checksum(h);
        pending.checksum(h);
        homebrew.checksum(h);
        sub_buffer.checksum(h);
        scouter.checksum(h);
        // Recordings made before training mode existed still match.
        if *perks != Perks::default() {
            perks.checksum(h);
        }
        // The same.
        if let Some(buffs) = buffs {
            buffs.checksum(h);
        }
        if let Some(form) = form {
            form.checksum(h);
        }
        if let Some(soul) = super_soul {
            soul.checksum(h);
        }
        if let Some(imposed) = imposed {
            imposed.checksum(h);
        }
        if *statuses != Statuses::default() {
            statuses.checksum(h);
        }
        if *skill_seals != SkillSeals::default() {
            skill_seals.checksum(h);
        }
        if *taunts != Taunts::default() {
            taunts.checksum(h);
        }
        if let Some(clash) = clash {
            clash.checksum(h);
        }
        if let Some(ai) = ai {
            ai.checksum(h);
            ai_control.checksum(h);
        }
        if *presence != Presence::Here {
            presence.checksum(h);
        }
        shooting.checksum(h);
        aim.checksum(h);
    }
}

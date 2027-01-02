//! The battle AI: it plays a fighter by pressing the buttons of its
//! [`Command`] and tilting its stick, as a player would.
//!
//! What it does comes from the game's rule files ([`toki_formats::ai`]). A rule
//! names an order, up to three conditions and a weight. Whenever the fighter is
//! free, one of the rules that apply is drawn by weight ([`choice`]), and a
//! behaviour then carries the order out over several ticks: [`attack`],
//! [`combo`], [`moves`] or [`skill`]. Some rules may also interrupt an order.
//!
//! Ported from the decomp's `BattleAI`, `IAiBehavior` and `AIBehavior*`. The
//! choice of orders is missing there and was read from `DBXV2.exe`
//! (0x140070dc0, 0x1400745d0, 0x140075720); addresses are given where that is
//! so. What the game calls seconds in the AI's memory are frames, 60 per
//! second, and so are the times here.
//!
//! Left out, because the sim has none of it: giants, transformations,
//! limit bursts, dragon balls and other quest goals.
//!
//! [`Command`]: crate::Command

use std::sync::Arc;

use glam::Vec3;
use toki_formats::ai::{AiModes, AiRules, AiSetting, AiSettings, COMMON_SECTION};

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::input::{PlayerInput, buttons};
use crate::mob_state::MobStateId;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT, Presence, math};

mod attack;
mod choice;
mod combo;
mod conditions;
mod memory;
mod moves;
mod route;
mod skill;

use choice::Behavior;
use memory::Memory;
use route::Route;

/// The files the AI of one character plays by. Static data, shared between
/// snapshots.
#[derive(Debug, Clone, Default)]
pub struct AiData {
    /// The character's own `.bai`.
    pub own: AiRules,
    /// `CMN.bai`.
    pub common: Arc<AiRules>,
    pub modes: Arc<AiModes>,
    pub settings: Arc<AiSettings>,
    /// The mode that plays this character's best, see [`festival_mode`].
    pub festival: i32,
}

/// How strong a computer opponent is, and how it fights.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AiChoice {
    /// An AI mode of `ai_table.ait`. Mode 0 is what battles outside of quests
    /// use: the character's own rules go by the enemy's level.
    Mode(i32),
    /// This section of the rules, whatever the mode says, with the default
    /// setting. Training mode has its strengths this way.
    Section(i32),
}

impl AiChoice {
    /// Both parts as one number, for the checksum and for recordings.
    pub fn to_bits(self) -> (u8, i32) {
        match self {
            Self::Mode(id) => (0, id),
            Self::Section(id) => (1, id),
        }
    }

    pub fn from_bits((kind, id): (u8, i32)) -> Option<Self> {
        match kind {
            0 => Some(Self::Mode(id)),
            1 => Some(Self::Section(id)),
            _ => None,
        }
    }
}

/// The mode that has a computer play the character's best in the 1-on-1
/// battles of the Festival of Universes.
pub fn festival_mode(code: &str) -> i32 {
    match code {
        "STN" => 666,
        "SIG" => 778,
        _ => 777,
    }
}

/// What a fighter's commands and states have to know about its computer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AiControl {
    /// An order has cut another one short, which lets it cancel nearly every
    /// action (`BattleAIQueue::m_unk1c`).
    pub interrupts: bool,
    /// It holds a charged blow (`Mob +0x78 & 0x4000`).
    is_charging: bool,
    order: i32,
}

impl AiControl {
    /// These press the jump button for something else (`CanEnterJumpHeld`).
    pub fn blocks_jump(self) -> bool {
        self.is_charging || matches!(self.order, 98 | 5 | 11)
    }

    /// `CanEnterGuard`.
    pub fn blocks_guard(self) -> bool {
        self.order == 4
    }
}

/// Buttons that the AI presses all at once when it has been in one skill for
/// too long
/// (0x14008d6b0).
const STRUGGLE: u32 = 0x7_003F;
/// 8 seconds (0x140f66f8c): `Common::GetFrameDelta` (0x1402a70b0), which is
/// added up here, is in seconds.
const STRUGGLE_TICKS: f32 = 8.0 * 60.0;

/// What a fighter was doing one tick ago (`BattleAI::Watched`).
#[derive(Debug, Clone, Copy, PartialEq)]
struct Watched {
    action: i32,
    /// `BcmEntry +0x4c` of its command, -1 for none.
    receiver: i32,
    was_hit: bool,
    state: Option<MobStateId>,
}

impl Default for Watched {
    fn default() -> Self {
        Self {
            action: -1,
            receiver: -1,
            was_hit: false,
            state: None,
        }
    }
}

/// `BattleAI`: the state of a computer player.
#[derive(Debug, Clone, PartialEq)]
pub struct BattleAi {
    choice: AiChoice,
    memory: Memory,
    behavior: Option<Behavior>,
    /// The behaviour has not run yet.
    is_new: bool,
    /// A hit ends the current order (`+0x2cc`).
    ends_on_hit: bool,
    /// The guard rolls that the current order won (`+0x2d0`, `+0x2d4`).
    guards: bool,
    just_guards: bool,
    /// The last rule came from the table for the time after a combo
    /// (`+0x2dc`).
    follows_combo: bool,
    /// The action that an order interrupted (`+0x364`).
    interrupted: u32,
    /// Hits taken, and at which of them it last rolled for a recovery
    /// (`Mob +0x2730`, `+0x2c8`).
    hits: u32,
    rolled_at: u32,
    /// Percent, instead of the setting's (`+0x328`).
    recovery: Option<i32>,
    /// The fighter itself, its target and the first enemy (`+0x2e4`).
    watched: [Watched; 3],
    struggle: f32,
    /// Frames until it looks for a target again.
    target_pause: u16,
    route: Route,
}

/// Frames between two looks for a target: rows 0, 11 and 10 of
/// `ai_target_table.ata`, for enemies, for allies that are down, and for whom a
/// fighter that is out assists.
const TARGET_PAUSE: u16 = 600;

/// The situations of an [`AiMode`](toki_formats::ai::AiMode) that the engine
/// knows: fighting, hanging back in a quest while others of the player's side
/// or of the enemies fight, helping up an ally, and being out itself.
const FIGHTS: i32 = 0;
const ALLY_WAITS: i32 = 1;
const ENEMY_WAITS: i32 = 2;
const HELPS: i32 = 3;
const OUT: i32 = 4;

/// The section for enemies that hang back while they outnumber the players
/// (0x14007e9d0): that of the weakest modes.
const PASSIVE_SECTION: i32 = 111;

/// Whose machine moves the casts of a quest (`Mob +0x27cc`): the first player.
const HOST: usize = 0;

impl BattleAi {
    pub fn new(choice: AiChoice) -> Self {
        Self {
            choice,
            memory: Memory::new(match choice {
                AiChoice::Mode(mode) => mode,
                // No mode of the table (0x140192ec0).
                AiChoice::Section(_) => 999,
            }),
            behavior: None,
            is_new: false,
            ends_on_hit: true,
            guards: false,
            just_guards: false,
            follows_combo: false,
            interrupted: u32::MAX,
            hits: 0,
            rolled_at: 0,
            recovery: None,
            watched: Default::default(),
            struggle: 0.0,
            target_pause: 0,
            route: Route::default(),
        }
    }

    pub fn choice(&self) -> AiChoice {
        self.choice
    }

    /// The mode it is in now. Mode 0 changes to another one at once.
    pub fn mode(&self) -> i32 {
        self.memory.mode
    }

    /// Whether it goes around scenery.
    pub fn has_route(&self) -> bool {
        self.route.is_active()
    }

    /// What it is doing (`BattleAIMemory::m_order`).
    pub fn order(&self) -> i32 {
        self.memory.order
    }

    /// Whether it always recovers from being knocked down, or never does.
    pub(crate) fn set_recovery(&mut self, recovers: bool) {
        self.recovery = Some(if recovers { 101 } else { 0 });
    }

    /// The section of the rules and the setting (0x14007fd30, 0x14007f310).
    fn section(&self, data: &AiData) -> (i32, i32) {
        if let AiChoice::Section(section) = self.choice {
            return (section, 0);
        }
        let situation = self.memory.situation.max(FIGHTS) as usize;
        let row = (data.modes.get(self.memory.mode)).map(|m| m.situations[situation]);
        let or_first = |index: i32| index.max(0);
        let (section, setting) = row.map_or((0, 0), |s| (or_first(s.section), or_first(s.setting)));
        if self.memory.is_passive {
            return (PASSIVE_SECTION, setting);
        }
        (section, setting)
    }

    fn setting<'a>(&self, data: &'a AiData) -> Option<&'a AiSetting> {
        data.settings.get(self.section(data).1)
    }

    fn rules<'a>(&self, data: &'a AiData) -> &'a [toki_formats::ai::AiRule] {
        let section = self.section(data).0;
        let rules = if section >= COMMON_SECTION {
            data.common.section(section - COMMON_SECTION)
        } else {
            data.own.section(section)
        };
        rules.unwrap_or_default()
    }

    /// `BattleAI::vf03`: what it knows, and buttons that do not depend on the
    /// order. False if nothing else happens on this tick.
    fn sense(&mut self, data: &AiData, body: &mut Body) -> bool {
        if body.fighter().stats.ko && !self.can_assist(data, body) {
            return false;
        }
        let memory = &mut self.memory;
        memory.can_go_up = body.can_go_up();
        memory.can_go_down = body.can_go_down();
        if body.was_hit(body.me) {
            self.hits += 1;
        }
        memory.tick();
        if let Some(held) = memory.hold.tick(body.state()) {
            body.press(held);
        }
        // Falls or flies on for long.
        if matches!(body.action(), 0x51..=0x54 | 200..=203) {
            let frame = body.action_frame();
            if frame >= 5 * 60 && frame % 10 == 0 {
                body.press(buttons::ASCEND);
                return false;
            }
        }
        if body.state() == MobStateId::Skill && body.receiver(body.me) != VANISH {
            self.struggle += 1.0;
            if self.struggle >= STRUGGLE_TICKS {
                self.struggle = 0.0;
                let of_skill = skill::buttons_of(self.memory.order);
                body.press(of_skill.unwrap_or(STRUGGLE));
            }
        } else {
            self.struggle = 0.0;
        }

        self.note_situation(data, body);
        self.look_for_target(body);
        let ranges = self
            .setting(data)
            .map_or([4.0, 10.0, 20.0], |setting| setting.ranges);
        let memory = &mut self.memory;
        memory.look(body, ranges);
        true
    }

    /// 0x14007f310: when things change, the order ends and another target is
    /// looked for.
    fn note_situation(&mut self, data: &AiData, body: &mut Body) {
        let now = if self.can_assist(data, body) {
            OUT
        } else if self.is_to_help(data, body) {
            HELPS
        } else {
            self.waiting(data, body).unwrap_or(FIGHTS)
        };
        let before = self.memory.situation;
        self.memory.is_passive = now == ENEMY_WAITS && body.world.outnumbers_players(body.me);
        if before == now {
            // Up again, or on its way there.
            let is_helped =
                now == HELPS && (body.target).is_some_and(|t| !body.world.fighters[t].needs_help());
            if is_helped {
                body.take_target(None);
            }
            return;
        }
        if matches!(before, HELPS | OUT) || now == HELPS {
            body.take_target(None);
        }
        let memory = &mut self.memory;
        memory.situation = now;
        memory.time = memory.limit;
        memory.stopwatch = 0.0;
    }

    /// The situation in which it leaves its target to others (0x14007fd30).
    /// Only in quests (0x140075227).
    fn waiting(&self, data: &AiData, body: &Body) -> Option<i32> {
        let AiChoice::Mode(_) = self.choice else {
            return None;
        };
        let most = body.world.quest.as_ref()?.plan().attackers;
        let situation = if body.world.is_ally(HOST, body.me) {
            ALLY_WAITS
        } else {
            ENEMY_WAITS
        };
        let row = data.modes.get(self.memory.mode)?.situations[situation as usize];
        let waits = row.section >= 0 && body.world.leaves_target(body.me, body.target?, most);
        waits.then_some(situation)
    }

    /// Whether it takes part in the fight (0x14007e7e4).
    fn is_fighting(&self) -> bool {
        // 6 and 12 are for transformed fighters and some kinds of targets.
        matches!(self.memory.situation, FIGHTS | 6 | 12)
    }

    /// Whether it is out and its mode has rules for that. Those of nearly all
    /// modes only hold the ki blast button (section 107 of `CMN.bai`), which
    /// assists the target.
    fn can_assist(&self, data: &AiData, body: &Body) -> bool {
        matches!(self.choice, AiChoice::Mode(_))
            && (data.modes.get(self.memory.mode))
                .is_some_and(|mode| mode.situations[OUT as usize].section >= 0)
            && body.world.is_out(body.me)
    }

    /// Whether it is this fighter's turn to help up an ally (0x14007f9f0):
    /// half of the team may, those that come first in the list. Allies that a
    /// player controls do not count.
    fn is_to_help(&self, data: &AiData, body: &Body) -> bool {
        let AiChoice::Mode(_) = self.choice else {
            return false;
        };
        let is_known = (data.modes.get(self.memory.mode))
            .is_some_and(|mode| mode.situations[HELPS as usize].section >= 0);
        if !is_known || body.world.nearest_fallen_ally(body.me).is_none() {
            return false;
        }
        if self.memory.situation == HELPS {
            return true;
        }
        let me = body.me;
        let (mut standing, mut helping, mut is_next) = (1, 0, true);
        for (i, ally) in body.world.fighters.iter().enumerate() {
            let Some(ai) = ally.ai.as_deref().filter(|_| i != me) else {
                continue;
            };
            if !body.world.is_ally(me, i) || ally.stats.ko {
                continue;
            }
            standing += 1;
            if ai.memory.situation == HELPS {
                helping += 1;
            } else if i < me {
                is_next = false;
            }
        }
        is_next && helping < (standing + 1) / 2
    }

    /// 0x140082660: looks for another target now and then, and at once when
    /// there is none.
    fn look_for_target(&mut self, body: &mut Body) {
        use MobStateId::{LockSkill, LockSkillDamage, Skill};
        let target = body.target.map(|t| &body.world.fighters[t]);
        let is_gone = self.memory.situation != HELPS && target.is_none_or(|t| t.stats.ko);
        if self.target_pause > 0 && !is_gone && target.is_some() {
            self.target_pause -= 1;
        } else if !matches!(body.state(), Skill | LockSkill | LockSkillDamage) {
            self.target_pause = TARGET_PAUSE;
            let me = body.me;
            if !body.world.fighters[me].is_taunted() {
                let next = match self.memory.situation {
                    HELPS => body.world.nearest_fallen_ally(me),
                    OUT => body.world.ally_to_assist(me),
                    _ => body.world.enemy_to_fight(me),
                };
                body.take_target(next);
            }
        }
    }

    /// `BattleAI::vf02`, after the choice of an order.
    fn watch(&mut self, body: &Body) {
        for who in 0..self.watched.len() {
            self.watched[who] = body.who(who as i32).map_or_else(Default::default, |i| {
                let f = &body.world.fighters[i];
                Watched {
                    action: action_of(f),
                    receiver: body.receiver(i),
                    was_hit: body.was_hit(i),
                    state: Some(f.state.id),
                }
            });
        }
    }
}

/// `BcmEntry +0x4c` of a Z-Vanish.
const VANISH: i32 = 7;

/// Actions from here on are blows, ki blasts and skills
/// (`MobStateUtil::IsSkillAction`).
const FIRST_ATTACK: i32 = 300;

/// `MobStateUtil::GetBacId`: the action as the share states count them.
fn action_of(f: &Fighter) -> i32 {
    f.mob_action.action_id() - f.mob_action.bac().share_base
}

/// The fighter that an AI plays, and what it can see.
struct Body<'a> {
    world: &'a mut BattleWorld,
    me: usize,
    /// The index of the lock-on target.
    target: Option<usize>,
    /// The stick, in the world.
    stick: Vec3,
    route: Route,
}

impl Body<'_> {
    fn fighter(&self) -> &Fighter {
        &self.world.fighters[self.me]
    }

    fn target(&self) -> Option<&Fighter> {
        self.world.fighters.get(self.target?)
    }

    fn take_target(&mut self, target: Option<usize>) {
        self.world.fighters[self.me].lock_on = target;
        self.target = target;
    }

    /// The index of whom a rule names (`BattleAI::GetWatched`).
    fn who(&self, who: i32) -> Option<usize> {
        match who {
            0 => Some(self.me),
            1 => self.target,
            2 => self.first_enemy(),
            _ => None,
        }
    }

    fn first_enemy(&self) -> Option<usize> {
        let team = self.fighter().team;
        (self.world.fighters.iter()).position(|f| f.team != team && !f.stats.ko)
    }

    /// `Command::vf38`.
    fn press(&mut self, buttons: u32) {
        self.press_toward(buttons, 0);
    }

    /// `Command::vf39`: with a direction of the stick.
    fn press_toward(&mut self, buttons: u32, dir: u32) {
        let command = &mut self.world.fighters[self.me].command;
        command.inject_input(buttons, dir);
    }

    /// `Command::vf40`: tilts the stick towards `way`, whose height does not
    /// count.
    fn tilt(&mut self, way: Vec3) {
        self.stick = Vec3::new(way.x, 0.0, way.z).clamp_length_max(1.0);
    }

    /// `EmRandom::GetInt() % n`.
    fn random(&mut self, n: i32) -> i32 {
        (self.world.rng.next_u32() % n.max(1) as u32) as i32
    }

    /// `EmRandom::GetFlt`.
    fn share(&mut self) -> f32 {
        self.world.rng.next_f32()
    }

    fn state(&self) -> MobStateId {
        self.fighter().state.id
    }

    /// `MobStateUtil::GetBacId`.
    fn action(&self) -> i32 {
        action_of(self.fighter())
    }

    /// Counts the actions, so that the same one again is another number.
    fn action_serial(&self) -> u32 {
        self.fighter().mob_action.starts()
    }

    fn action_frame(&self) -> i32 {
        self.fighter().mob_action.frame() >> 16
    }

    /// The kind of the command that a fighter carries out, -1 for none.
    fn receiver(&self, index: usize) -> i32 {
        let entry = self.world.fighters[index].command.current_entry();
        entry.map_or(-1, |e| e.receiver_type)
    }

    /// `Command::vf37` for any of these categories.
    fn can_cancel(&self, categories: &[u32]) -> bool {
        let f = self.fighter();
        let view = f.mob_view();
        (categories.iter()).any(|&c| f.command.can_cancel_category(c, false, &view))
    }

    /// 0x1400867c0: nothing plays that has to end first.
    fn is_free(&self) -> bool {
        self.fighter().mob_action.is_idle_clip()
    }

    /// Whether the player that it aims at has it out of view
    /// (`MobStateUtil::IsInSight`). The sim has no cameras, so this takes one
    /// that stands behind the player and looks at their own target.
    fn is_out_of_view(&self) -> bool {
        const BEHIND: f32 = 5.0;
        const COS_HALF_VIEW: f32 = 0.7;
        let Some(player) = self.target().filter(|t| t.ai_control.is_none()) else {
            return false;
        };
        let from = player.center();
        let way = match player.lock_on.and_then(|i| self.world.fighters.get(i)) {
            Some(aimed) => aimed.center() - from,
            None => player.facing,
        };
        let eye = from - way.normalize_or(Vec3::Z) * BEHIND;
        let own = self.fighter().center();
        let is_ahead = (own - eye).normalize_or_zero().dot(from - eye) >= COS_HALF_VIEW * BEHIND;
        !is_ahead || self.is_blocked(eye, own)
    }

    fn is_interrupting(&self) -> bool {
        self.fighter().ai_control.is_some_and(|ai| ai.interrupts)
    }

    fn set_interrupting(&mut self, interrupts: bool) {
        if let Some(ai) = &mut self.world.fighters[self.me].ai_control {
            ai.interrupts = interrupts;
        }
    }

    /// Whether the jump button makes it jump.
    fn set_jumps(&mut self, jumps: bool) {
        if let Some(ai) = &mut self.world.fighters[self.me].ai_control {
            ai.is_charging = !jumps;
        }
    }

    /// `Mob +0x1f30`: hit since the last tick.
    fn was_hit(&self, index: usize) -> bool {
        (self.world.resolved_hits.iter()).any(|hit| hit.victim == index)
    }

    /// The origin of a character in the game, between its feet.
    fn feet(&self, index: usize) -> Vec3 {
        self.world.fighters[index].position - Vec3::Y * FIGHTER_HALF_HEIGHT
    }

    fn own_feet(&self) -> Vec3 {
        self.feet(self.me)
    }

    /// Where to head for on the way to a place, or `None` if it is there.
    fn way_toward(&mut self, goal: Vec3, backward: bool) -> Option<Vec3> {
        let mut route = std::mem::take(&mut self.route);
        let next = route.toward(self, goal, backward);
        self.route = route;
        next
    }

    fn is_blocked(&self, from: Vec3, to: Vec3) -> bool {
        self.world.terrain.blocks_ray(from, to)
    }

    /// 0x140085e70: nothing is right above the head.
    fn can_go_up(&self) -> bool {
        let head = self.own_feet() + Vec3::Y * self.fighter().body.height;
        let above = head + Vec3::Y * 1.2;
        above.y < self.fighter().ceiling_height && !self.is_blocked(head, above)
    }

    /// 0x140085e40: in the air and not about to land.
    fn can_go_down(&self) -> bool {
        const LOW: f32 = 0.5;
        self.fighter().in_air() && self.fighter().altitude() >= LOW
    }

    /// Whether the last blow that `index` took came from this fighter.
    fn hit_last(&self, index: usize) -> bool {
        self.world.fighters[index].stats.last_attacker == Some(self.me)
    }
}

impl BattleWorld {
    /// Whom a computer turns to (row 0 of `ai_target_table.ata`, 0x140083a10):
    /// an enemy that aims at it and that nobody else fights, else the nearest.
    fn enemy_to_fight(&self, me: usize) -> Option<usize> {
        let is_free = |&enemy: &usize| {
            self.fighters[enemy].lock_on == Some(me)
                && !(self.fighters.iter()).any(|f| f.lock_on == Some(enemy))
        };
        let own = self.standing_enemies(me).find(is_free);
        own.or_else(|| self.nearest_enemy(me))
    }

    /// Whether a computer in a quest leaves its target to its allies
    /// (0x14007e600): never one that aims at it, and otherwise when `most` of
    /// them fight it already, or while the player on its side attacks it.
    fn leaves_target(&self, me: usize, target: usize, most: i32) -> bool {
        let host = &self.fighters[HOST];
        let host_attacks = HOST != me
            && self.is_ally(HOST, me)
            && host.lock_on == Some(target)
            && action_of(host) >= FIRST_ATTACK
            && (host.command.current_entry()).is_none_or(|e| e.receiver_type != VANISH);
        if host_attacks {
            return true;
        }
        if self.fighters[target].lock_on == Some(me) {
            return false;
        }
        let fights_it = |(i, f): &(usize, &Fighter)| {
            *i != me
                && self.is_ally(me, *i)
                && !f.stats.ko
                && f.presence == Presence::Here
                && f.lock_on == Some(target)
                && f.ai.as_ref().is_some_and(|ai| ai.is_fighting())
        };
        self.fighters.iter().enumerate().filter(fights_it).count() as i32 >= most
    }

    /// Whether the enemies of the players are more than the players
    /// (0x14007e9d0).
    fn outnumbers_players(&self, me: usize) -> bool {
        let (ours, theirs): (Vec<_>, Vec<_>) = (0..self.fighters.len())
            .filter(|&i| {
                let f = &self.fighters[i];
                !f.stats.ko && f.presence == Presence::Here
            })
            .partition(|&i| self.is_ally(me, i));
        !self.is_ally(HOST, me) && ours.len() > theirs.len()
    }

    /// Whom a computer that is out assists: the standing ally with the least
    /// health, wherever it is (row 10 of the table: 0x140085780, 0x140085bd0).
    fn ally_to_assist(&self, me: usize) -> Option<usize> {
        let health = |i: &usize| self.fighters[*i].health;
        (0..self.fighters.len())
            .filter(|&i| i != me && self.is_ally(me, i) && !self.fighters[i].stats.ko)
            .min_by(|a, b| health(a).total_cmp(&health(b)))
    }

    /// Lets the computer play the fighter `index`, which has to have
    /// [`Fighter::ai_data`]; `None` gives it back. Without the files it
    /// stays as it is.
    pub fn set_ai(&mut self, index: usize, choice: Option<AiChoice>) {
        let f = &mut self.fighters[index];
        f.command.clear_input_ring();
        f.is_played = false;
        let choice = choice.filter(|_| f.ai_data.is_some());
        f.ai = choice.map(|choice| Box::new(BattleAi::new(choice)));
        f.ai_control = f.ai.is_some().then(AiControl::default);
        f.perks.auto_guard = false;
        f.perks.auto_just_guard = false;
    }

    /// One tick of the computer players, before the fighters move. Returns
    /// everyone's input. Without `has_controls` they stand still.
    pub(crate) fn update_ai(
        &mut self,
        inputs: &[PlayerInput],
        has_controls: bool,
    ) -> Vec<PlayerInput> {
        let mut inputs = inputs.to_vec();
        inputs.resize(self.fighters.len(), PlayerInput::default());
        for (index, input) in inputs.iter_mut().enumerate() {
            if self.fighters[index].ai.is_some() {
                *input = if has_controls && self.answers_dual(index) {
                    PlayerInput::default()
                } else if has_controls {
                    self.update_ai_of(index)
                } else {
                    PlayerInput::default()
                };
            }
        }
        inputs
    }

    fn update_ai_of(&mut self, index: usize) -> PlayerInput {
        let f = &mut self.fighters[index];
        let (Some(data), Some(mut ai)) = (f.ai_data.clone(), f.ai.take()) else {
            return PlayerInput::default();
        };
        let mut body = Body {
            target: self.lock_target_of(index),
            world: self,
            me: index,
            stick: Vec3::ZERO,
            route: std::mem::take(&mut ai.route),
        };
        if ai.sense(&data, &mut body) {
            ai.choose(&data, &mut body);
            ai.watch(&body);
        }
        let stick = body.stick;
        ai.route = body.route;
        let f = &mut self.fighters[index];
        f.perks.auto_guard = ai.guards;
        f.perks.auto_just_guard = ai.just_guards;
        if let Some(control) = &mut f.ai_control {
            control.order = ai.memory.order;
        }
        f.ai = Some(ai);
        tilted(stick)
    }
}

/// The stick as far as this into this direction in the world.
fn tilted(way: Vec3) -> PlayerInput {
    PlayerInput {
        stick_y: (way.length() * 127.0 + 0.5) as i8,
        camera_yaw: math::radians_to_bam16(math::atan2(way.x, way.z)),
        ..PlayerInput::default()
    }
}

impl Checksum for Watched {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            action,
            receiver,
            was_hit,
            state,
        } = *self;
        action.checksum(h);
        receiver.checksum(h);
        was_hit.checksum(h);
        state.map(|s| s as u8).checksum(h);
    }
}

impl Checksum for AiControl {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            interrupts,
            is_charging,
            order,
        } = self;
        interrupts.checksum(h);
        is_charging.checksum(h);
        order.checksum(h);
    }
}

impl Checksum for BattleAi {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            choice,
            memory,
            behavior,
            is_new,
            ends_on_hit,
            guards,
            just_guards,
            follows_combo,
            interrupted,
            hits,
            rolled_at,
            recovery,
            watched,
            struggle,
            target_pause,
            route,
        } = self;
        let (kind, id) = choice.to_bits();
        kind.checksum(h);
        id.checksum(h);
        memory.checksum(h);
        behavior.checksum(h);
        is_new.checksum(h);
        ends_on_hit.checksum(h);
        guards.checksum(h);
        just_guards.checksum(h);
        follows_combo.checksum(h);
        interrupted.checksum(h);
        hits.checksum(h);
        rolled_at.checksum(h);
        recovery.checksum(h);
        watched[..].checksum(h);
        struggle.checksum(h);
        target_pause.checksum(h);
        route.checksum(h);
    }
}

#[cfg(test)]
mod tests;

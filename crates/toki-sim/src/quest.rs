//! A quest (`XG::Game::Quest`): scripts that decide who joins the battle, what
//! is said and when it ends.
//!
//! The runner is a port of `EventRuntimeData`, `EventTable` and
//! `EventTableEntry` in the decomp, and the commands are in `QuestCommands.cpp`.
//! Commands that no quest in the engine needs yet do nothing
//! ([`QuestPlan::unsupported`]).
//!
//! Everything here is part of the battle, so that both machines of an online
//! quest see the same.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::Vec3;
use toki_formats::event_motions;
use toki_formats::quest::{Command, EndRule, Event, Script, cast_kind, side};
use toki_formats::result::check;

use crate::checksum::{Checksum, StateHasher};
use crate::mob_state::MobStateId;
use crate::rng::EmRandom;
use crate::tally::{Tallies, Tally};
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT, Fighter, SpawnTransform};

const TICK_RATE: f32 = 60.0;

/// The commands that work here, by their numbers in `QuestCommands.h`.
mod condition {
    pub const NEVER: i16 = 0;
    pub const ALWAYS: i16 = 1;
    pub const CAST_OUT: i16 = 3;
    pub const EVENT_TIME: i16 = 4;
    pub const BATTLE_TIME: i16 = 8;
    pub const CHANCE: i16 = 12;
    pub const FLAG: i16 = 20;
    pub const DEFEATS: i16 = 28;
    /// For the visit of a mentor, which never comes here.
    pub const MENTOR_TIMER: i16 = 42;

    pub const ALL: [i16; 9] = [
        NEVER,
        ALWAYS,
        CAST_OUT,
        EVENT_TIME,
        BATTLE_TIME,
        CHANCE,
        FLAG,
        DEFEATS,
        MENTOR_TIMER,
    ];
}

mod action {
    /// Puts things on each new stage; there is only one.
    pub const FOLLOW_STAGES: i16 = 1;
    pub const END: i16 = 19;
    pub const SHOW_HUD: i16 = 20;
    pub const BEGIN: i16 = 21;
    pub const CHANGE_STATE: i16 = 23;
    pub const TALK: i16 = 26;
    pub const TITLE: i16 = 33;
    pub const SET_FLAG: i16 = 34;
    pub const START: i16 = 35;
    pub const JOIN_TWO: i16 = 44;
    /// Loads a cast's files, which are all there from the start.
    pub const PREPARE: i16 = 55;
    pub const WAIT: i16 = 57;
    /// Which files a cutscene needs (GUESS).
    pub const ADD_PAIR: i16 = 64;
    /// Which chats between casts do not come.
    pub const SKIP_CHATS: i16 = 70;
    pub const MENTOR_STAGE: i16 = 84;

    pub const ALL: [i16; 15] = [
        FOLLOW_STAGES,
        END,
        SHOW_HUD,
        BEGIN,
        CHANGE_STATE,
        TALK,
        TITLE,
        SET_FLAG,
        START,
        JOIN_TWO,
        PREPARE,
        WAIT,
        ADD_PAIR,
        SKIP_CHATS,
        MENTOR_STAGE,
    ];
}

/// Ticks for which a title stays (action 33).
pub const TITLE_TICKS: u32 = 96;
/// Ticks of the text of action 35.
pub const START_TICKS: u32 = 90;
/// Ticks of the cutscene in which two casts join.
pub const JOIN_TICKS: u32 = 125;
/// Ticks in which the box of a spoken line opens, and those in which it closes
/// (`QuestMsgWin`).
pub const LINE_OPENS: u32 = 10;
pub const LINE_CLOSES: u32 = 10;
/// Ticks between the end of a quest and its result.
pub const CLOSING_TICKS: u32 = 120;

/// Whether a fighter takes part.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Presence {
    #[default]
    Here,
    /// Out for good: it lies there until it goes, and nobody helps it up.
    Beaten,
    /// Not in the battle, or not yet.
    Away,
}

impl Fighter {
    /// Whether it takes no part in the battle at all, and does not show.
    pub fn is_away(&self) -> bool {
        self.presence == Presence::Away
    }

    fn leave(&mut self) {
        self.presence = Presence::Away;
        // Whoever looks for a standing fighter passes it by.
        self.stats.ko = true;
        self.lock_on = None;
        self.velocity = Vec3::ZERO;
        self.move_velocity = Vec3::ZERO;
    }

    /// Comes into the battle, unhurt.
    fn arrive(&mut self, position: Vec3, facing: Vec3) {
        self.change_state(MobStateId::Fw);
        self.presence = Presence::Here;
        self.stats.ko = false;
        self.health = self.max_health;
        self.position = position;
        self.home = position;
        self.facing = facing;
        self.airborne = false;
    }
}

/// A cast and what stands for it in the battle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedCast {
    pub id: i32,
    /// Its place in [`BattleWorld::fighters`]. A seat without a player and a
    /// cast that is left out have none.
    pub fighter: Option<usize>,
    pub kind: i32,
    pub side: i32,
    pub is_on: bool,
    /// Ticks that it lies there once beaten.
    pub leaves_after: u32,
    /// Beating it earns points ([`toki_formats::quest::QuestCharacter::is_strong`]).
    pub is_strong: bool,
}

/// What does not change during a quest. Both peers load it from the same files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuestPlan {
    pub scripts: Vec<Script>,
    pub casts: Vec<PlannedCast>,
    pub lose: Vec<EndRule>,
    /// In ticks.
    pub time_limit: u32,
    /// The objects `TRESPASS_n` of the stage, where casts join.
    pub points: BTreeMap<i32, SpawnTransform>,
    /// For each conversation, how many ticks the voice of each line takes. It
    /// has to be the same for all players, whatever language they listen to.
    pub talks: Vec<Vec<u32>>,
}

impl QuestPlan {
    /// The fighters who join in a scene.
    pub fn joiners(&self) -> Vec<usize> {
        let states = self.scripts.iter().flat_map(|s| s.states.values());
        let actions = states.flatten().flat_map(|event| &event.actions);
        let joins = actions.filter(|a| a.kind == action::JOIN_TWO);
        let casts = joins.flat_map(|a| [a.args.int(0), a.args.int(1)]);
        casts.filter_map(|id| self.cast(id)?.1.fighter).collect()
    }

    /// The conditions and actions of the scripts that do nothing yet.
    pub fn unsupported(&self) -> (Vec<i16>, Vec<i16>) {
        let events = || {
            self.scripts
                .iter()
                .flat_map(|s| s.states.values().flatten())
        };
        let missing = |commands: Vec<&Command>, known: &[i16]| {
            let kinds = commands.into_iter().map(|c| c.kind);
            let mut kinds: Vec<i16> = kinds.filter(|k| !known.contains(k)).collect();
            kinds.sort_unstable();
            kinds.dedup();
            kinds
        };
        (
            missing(
                events().flat_map(|e| &e.conditions).collect(),
                &condition::ALL,
            ),
            missing(events().flat_map(|e| &e.actions).collect(), &action::ALL),
        )
    }

    fn cast(&self, id: i32) -> Option<(usize, &PlannedCast)> {
        self.casts.iter().enumerate().find(|(_, c)| c.id == id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    /// With everything that the quest has.
    UltimateFinish,
    Failure,
}

/// A large text in the middle of the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Title {
    Success,
    UltimateFinish,
    Failure,
    /// The quest goes on (action 35).
    Start,
}

/// Something that began at a tick of the quest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Since<T> {
    pub what: T,
    pub ticks: u32,
}

/// A line of a conversation that is being said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpokenLine {
    pub talk: usize,
    pub line: usize,
    /// Since it began.
    pub ticks: u32,
    /// Since its box began to close.
    pub closes: Option<u32>,
}

/// The cutscene in which casts join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JoinScene {
    /// Places in [`BattleWorld::fighters`]. The first one speaks.
    pub fighters: [Option<usize>; 2],
    pub point: i32,
}

/// Where an event is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Progress {
    /// The conditions have held, so that they are not asked again.
    is_triggered: bool,
    /// Its clock, which condition 4 and action 57 share.
    ticks: u32,
}

/// The event whose actions run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Running {
    event: usize,
    action: usize,
    /// Ticks since the action began.
    ticks: u32,
}

/// One script. Its events are counted within their state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Runner {
    state: i16,
    /// The state that an action has asked for.
    wanted: Option<i16>,
    progress: BTreeMap<(i16, usize), Progress>,
    /// The event whose conditions held in the last tick.
    next: Option<usize>,
    running: Option<Running>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct CastProgress {
    /// Down, or gone.
    is_out: bool,
    defeats: u32,
    /// Ticks that it has been lying there.
    lies: u32,
}

/// A quest under way.
#[derive(Debug, Clone, PartialEq)]
pub struct Quest {
    plan: Arc<QuestPlan>,
    runners: Vec<Runner>,
    casts: Vec<CastProgress>,
    seed: u32,
    /// The 64 flags by which scripts tell each other things.
    flags: u64,
    /// Ticks since the quest was set up.
    ticks: u32,
    /// Ticks that count for the time limit.
    clock: u32,
    shows_hud: bool,
    has_begun: bool,
    /// What the main task, or everything, was solved.
    success: Option<Outcome>,
    title: Option<Since<Title>>,
    talk: Option<Since<i32>>,
    scene: Option<Since<JoinScene>>,
    outcome: Option<Since<Outcome>>,
    tallies: Tallies,
}

impl Quest {
    pub fn plan(&self) -> &QuestPlan {
        &self.plan
    }

    pub(crate) fn reseed(&mut self, seed: u32) {
        self.seed = seed;
    }

    /// Whether the gauges and all that show.
    pub fn shows_hud(&self) -> bool {
        self.shows_hud && self.scene.is_none() && self.outcome.is_none()
    }

    /// Whether the controls move the fighters.
    pub fn has_controls(&self) -> bool {
        self.has_begun && self.scene.is_none() && self.outcome.is_none()
    }

    /// Seconds until the time is up.
    pub fn seconds_left(&self) -> f32 {
        self.plan.time_limit.saturating_sub(self.clock) as f32 / TICK_RATE
    }

    pub fn time_limit(&self) -> f32 {
        self.plan.time_limit as f32 / TICK_RATE
    }

    /// What a fighter has done so far.
    pub fn tally(&self, fighter: usize) -> Option<&Tally> {
        self.tallies.of(fighter)
    }

    pub fn title(&self) -> Option<Since<Title>> {
        self.title
    }

    /// The conversation that was started last.
    pub fn talk(&self) -> Option<Since<i32>> {
        self.talk
    }

    /// What is being said now.
    pub fn spoken_line(&self) -> Option<SpokenLine> {
        let Since { what, mut ticks } = self.talk?;
        let talk = usize::try_from(what).ok()?;
        for (line, voice) in self.plan.talks.get(talk)?.iter().enumerate() {
            let open = (*voice).max(LINE_OPENS);
            if ticks < open + LINE_CLOSES {
                return Some(SpokenLine {
                    talk,
                    line,
                    ticks,
                    closes: ticks.checked_sub(open),
                });
            }
            ticks -= open + LINE_CLOSES;
        }
        None
    }

    pub fn scene(&self) -> Option<Since<JoinScene>> {
        self.scene
    }

    /// How it ended, once it has.
    pub fn outcome(&self) -> Option<Since<Outcome>> {
        self.outcome
    }

    /// Whether nobody has had the controls yet.
    pub fn is_intro(&self) -> bool {
        !self.has_begun && self.outcome.is_none()
    }

    pub fn is_over(&self) -> bool {
        self.outcome.is_some_and(|o| o.ticks >= CLOSING_TICKS)
    }

    /// What the bonuses look at for one fighter ([`toki_formats::result::check`]).
    pub fn number(&self, world: &BattleWorld, fighter: usize, code: i32) -> Option<i32> {
        let outcome = self.outcome.map(|o| o.what);
        let is = |what: Outcome| Some(i32::from(outcome == Some(what)));
        match code {
            check::SUCCESS => Some(i32::from(outcome.is_some_and(|o| o != Outcome::Failure))),
            check::GREAT_SUCCESS => is(Outcome::UltimateFinish),
            check::FAILURE => is(Outcome::Failure),
            check::HEALTH => {
                let f = world.fighters.get(fighter)?;
                Some((f.health / f.max_health * 100.0) as i32)
            }
            // GUESS for a player alone, who has nobody to be ahead of.
            check::PLAYERS => Some(1),
            check::LEVELS_ABOVE => Some(0),
            _ => self.tallies.number(fighter, code),
        }
    }

    fn flag(&self, flag: i32) -> bool {
        (0..64).contains(&flag) && self.flags & 1 << flag != 0
    }

    fn set_flag(&mut self, flag: i32, on: bool) {
        if (0..64).contains(&flag) {
            self.flags = self.flags & !(1 << flag) | u64::from(on) << flag;
        }
    }

    fn end(&mut self) {
        let what = self.success.unwrap_or(Outcome::Failure);
        self.outcome.get_or_insert(Since { what, ticks: 0 });
    }

    /// The game draws a few numbers for each command when it loads a script;
    /// here each chance has its own from the same seed.
    fn chance(&self, runner: usize, state: i16, event: usize) -> u32 {
        const DRAWS_SKIPPED: usize = 10;
        let place = (runner as u32) << 24 | (state as u32 & 0xff) << 16 | event as u32;
        let mut random = EmRandom::new(self.seed ^ place);
        (0..DRAWS_SKIPPED).for_each(|_| _ = random.next_u32());
        random.next_u32() % 100
    }

    /// Whether a condition holds now. `ticks` is the clock of its event.
    fn holds(&self, command: &Command, ticks: &mut u32, chance: impl Fn() -> u32) -> bool {
        let args = &command.args;
        let compare = |below: i32, now: f32, than: f32| {
            if below == 0 { now >= than } else { now <= than }
        };
        match command.kind {
            condition::ALWAYS => true,
            condition::CAST_OUT => {
                let cast = self.plan.cast(args.int(0));
                cast.is_some_and(|(i, _)| self.casts[i].is_out)
            }
            condition::EVENT_TIME => {
                *ticks += 1;
                *ticks as f32 / TICK_RATE >= args.float(0)
            }
            condition::BATTLE_TIME => {
                compare(args.int(0), self.clock as f32 / TICK_RATE, args.float(1))
            }
            condition::CHANCE => (chance() as i32) < args.int(0),
            condition::FLAG => self.flag(args.int(0)) == (args.int(1) != 0),
            condition::DEFEATS => {
                let counts = |c: &PlannedCast| match args.int(1) {
                    0 => true,
                    wanted => c.side == wanted,
                };
                let casts = self.plan.casts.iter().zip(&self.casts);
                let defeats = casts.filter(|(c, _)| counts(c)).map(|(_, c)| c.defeats);
                defeats.sum::<u32>() as i32 >= args.int(0)
            }
            _ => false,
        }
    }

    /// Asks the events of a state in order. The first one whose conditions all
    /// hold comes next.
    fn test_conditions(&self, index: usize, runner: &mut Runner, events: &[Event]) {
        for (i, event) in events.iter().enumerate() {
            let progress = runner.progress.entry((runner.state, i)).or_default();
            if progress.is_triggered {
                continue;
            }
            let chance = || self.chance(index, runner.state, i);
            let mut all = true;
            for condition in &event.conditions {
                // Each is asked, for its clock.
                all &= self.holds(condition, &mut progress.ticks, chance);
            }
            if all {
                progress.is_triggered = true;
                progress.ticks = 0;
                runner.next = Some(i);
                return;
            }
        }
    }
}

impl BattleWorld {
    /// Turns this battle into a quest. Call it once the fighters are in place
    /// and before the first tick. Its chances follow from the battle's seed.
    pub fn begin_quest(&mut self, plan: Arc<QuestPlan>) {
        for cast in &plan.casts {
            let Some(fighter) = cast.fighter.and_then(|i| self.fighters.get_mut(i)) else {
                continue;
            };
            fighter.lock_on = None;
            fighter.is_played |= cast.kind == cast_kind::PLAYER;
            if !cast.is_on {
                fighter.leave();
            }
        }
        self.demo = None;
        let tallies = Tallies::new(self);
        self.quest = Some(Box::new(Quest {
            runners: vec![Runner::default(); plan.scripts.len()],
            casts: vec![CastProgress::default(); plan.casts.len()],
            plan,
            seed: self.rng.seed(),
            flags: 0,
            ticks: 0,
            clock: 0,
            shows_hud: false,
            has_begun: false,
            success: None,
            title: None,
            talk: None,
            scene: None,
            outcome: None,
            tallies,
        }));
    }

    /// Whether a cutscene plays, in which nothing hits.
    pub(crate) fn is_in_scene(&self) -> bool {
        self.quest.as_ref().is_some_and(|q| q.scene.is_some())
    }

    /// One tick of the scripts, before the fighters move. Says whether the
    /// controls count.
    pub(crate) fn update_quest(&mut self) -> bool {
        let Some(mut quest) = self.quest.take() else {
            return true;
        };
        quest.ticks += 1;
        if let Some(talk) = &mut quest.talk {
            talk.ticks += 1;
        }
        if let Some(outcome) = &mut quest.outcome {
            outcome.ticks += 1;
        } else {
            for index in 0..quest.runners.len() {
                let mut runner = std::mem::take(&mut quest.runners[index]);
                self.run_script(&mut quest, index, &mut runner);
                quest.runners[index] = runner;
            }
        }
        let has_controls = quest.has_controls();
        if has_controls {
            quest.clock += 1;
        }
        self.quest = Some(quest);
        has_controls
    }

    fn run_script(&mut self, quest: &mut Quest, index: usize, runner: &mut Runner) {
        let plan = Arc::clone(&quest.plan);
        if let Some(state) = runner.wanted.take()
            && state != runner.state
        {
            // An event under way is left behind.
            (runner.next, runner.running) = (None, None);
            runner.state = state;
        }
        let Some(events) = plan.scripts[index].states.get(&runner.state) else {
            return;
        };
        if let Some(mut running) = runner.running {
            let actions = &events[running.event].actions;
            let progress = (runner.progress)
                .entry((runner.state, running.event))
                .or_default();
            let is_done = match actions.get(running.action) {
                Some(action) => {
                    let ticks = (running.ticks, &mut progress.ticks);
                    self.act(quest, &mut runner.wanted, action, ticks)
                }
                None => true,
            };
            running.ticks += 1;
            if is_done {
                (running.action, running.ticks) = (running.action + 1, 0);
            }
            runner.running = (running.action < actions.len()).then_some(running);
            return;
        }
        if let Some(event) = runner.next.take() {
            runner.running = Some(Running {
                event,
                action: 0,
                ticks: 0,
            });
            return;
        }
        quest.test_conditions(index, runner, events);
    }

    /// One tick of an action, with the ticks since it began and the clock of
    /// its event. Says whether it is done.
    fn act(
        &mut self,
        quest: &mut Quest,
        wanted: &mut Option<i16>,
        command: &Command,
        (ticks, clock): (u32, &mut u32),
    ) -> bool {
        let args = &command.args;
        match command.kind {
            action::END => quest.end(),
            action::SHOW_HUD => quest.shows_hud = true,
            action::BEGIN => (quest.shows_hud, quest.has_begun) = (true, true),
            action::CHANGE_STATE => *wanted = Some(args.int(0) as i16),
            action::TALK => {
                quest.talk = Some(Since {
                    what: args.int(0),
                    ticks: 0,
                });
            }
            action::TITLE => {
                let (what, outcome) = match args.int(0) {
                    0 => (Title::Success, Some(Outcome::Success)),
                    1 => (Title::UltimateFinish, Some(Outcome::UltimateFinish)),
                    2 => (Title::Failure, None),
                    _ => return true,
                };
                quest.success = outcome.or(quest.success);
                return quest.show(what, ticks, TITLE_TICKS);
            }
            action::SET_FLAG => quest.set_flag(args.int(0), args.int(1) != 0),
            action::START => return quest.show(Title::Start, ticks, START_TICKS),
            action::JOIN_TWO => {
                let casts = [args.int(0), args.int(1)];
                return self.join(quest, casts, args.int(2), args.int(3), ticks);
            }
            action::WAIT => {
                *clock += 1;
                return *clock as f32 / TICK_RATE >= args.float(0);
            }
            _ => {}
        }
        true
    }

    /// `AppearWithDemo`: casts come into the battle, one of them speaking.
    fn join(
        &mut self,
        quest: &mut Quest,
        casts: [i32; 2],
        point: i32,
        talk: i32,
        ticks: u32,
    ) -> bool {
        if ticks == 0 {
            let fighters = casts.map(|id| quest.plan.cast(id)?.1.fighter);
            self.place_at(&quest.plan, fighters, point, 0.0);
            for (fighter, action) in fighters.into_iter().zip(event_motions::JOIN_TWO) {
                if let Some(fighter) = fighter.and_then(|i| self.fighters.get_mut(i)) {
                    fighter.perform(action);
                }
            }
            quest.scene = Some(Since {
                what: JoinScene { fighters, point },
                ticks,
            });
            if talk >= 0 {
                quest.talk = Some(Since { what: talk, ticks });
            }
            return false;
        }
        if let Some(scene) = &mut quest.scene {
            scene.ticks = ticks;
        }
        let is_over = ticks >= JOIN_TICKS;
        if is_over && let Some(scene) = quest.scene.take() {
            /// How far two casts stand from the point.
            const APART: f32 = 1.0;
            self.place_at(&quest.plan, scene.what.fighters, point, APART);
        }
        is_over
    }

    /// Puts casts beside each other at a point of the stage, or in its middle
    /// if it has none.
    fn place_at(&mut self, plan: &QuestPlan, fighters: [Option<usize>; 2], point: i32, apart: f32) {
        let point = plan.points.get(&point).copied().unwrap_or(SpawnTransform {
            position: Vec3::ZERO,
            forward: Vec3::Z,
        });
        let facing = point.forward.normalize_or(Vec3::Z);
        let across = Vec3::new(facing.z, 0.0, -facing.x);
        for (fighter, side) in fighters.into_iter().zip([-apart, apart]) {
            let Some(fighter) = fighter.and_then(|i| self.fighters.get_mut(i)) else {
                continue;
            };
            let place = point.position + across * side;
            let feet = self.terrain.spawn_height(place, fighter.body);
            fighter.arrive(place.with_y(feet + FIGHTER_HALF_HEIGHT), facing);
        }
    }

    /// Notices who was beaten and whether the quest is lost, once the
    /// fighters have moved.
    pub(crate) fn watch_quest(&mut self) {
        let Some(mut quest) = self.quest.take() else {
            return;
        };
        let plan = Arc::clone(&quest.plan);
        if quest.outcome.is_none() {
            let is_strong = |i| {
                let mut casts = plan.casts.iter();
                casts.any(|c| c.is_strong && c.fighter == Some(i))
            };
            quest.tallies.watch(self, is_strong);
        }
        for (planned, cast) in plan.casts.iter().zip(&mut quest.casts) {
            let Some(fighter) = planned.fighter.and_then(|i| self.fighters.get_mut(i)) else {
                continue;
            };
            if fighter.is_away() {
                continue;
            }
            cast.defeats += u32::from(fighter.stats.ko && !cast.is_out);
            cast.is_out = fighter.stats.ko;
            if cast.is_out && planned.side == side::ENEMIES {
                fighter.presence = Presence::Beaten;
                cast.lies += u32::from(fighter.is_down());
                if cast.lies > planned.leaves_after {
                    fighter.leave();
                }
            }
        }
        if quest.outcome.is_none() && self.is_lost(&quest) {
            // What was solved before stays solved.
            quest.end();
        }
        self.quest = Some(quest);
    }

    /// 0x140809960: any of the ways to lose.
    fn is_lost(&self, quest: &Quest) -> bool {
        let fighter = |c: &PlannedCast| self.fighters.get(c.fighter?);
        quest.plan.lose.iter().any(|rule| match rule.kind {
            0 => quest.clock >= quest.plan.time_limit,
            1 => {
                let casts = quest.plan.casts.iter();
                let players = casts.filter(|c| c.kind == cast_kind::PLAYER);
                let mut players = players.filter_map(fighter).peekable();
                players.peek().is_some() && players.all(|f| f.stats.ko)
            }
            2 => {
                let cast = quest.plan.cast(rule.cast);
                cast.is_some_and(|(i, _)| quest.casts[i].is_out)
            }
            _ => false,
        })
    }
}

impl Quest {
    /// Shows a title for a while. Says whether that is over.
    fn show(&mut self, what: Title, ticks: u32, length: u32) -> bool {
        let is_over = ticks >= length;
        self.title = (!is_over).then_some(Since { what, ticks });
        is_over
    }
}

impl Checksum for Presence {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for Runner {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            state,
            wanted,
            progress,
            next,
            running,
        } = self;
        state.checksum(h);
        wanted.checksum(h);
        progress.len().checksum(h);
        for (&(state, event), progress) in progress {
            let Progress {
                is_triggered,
                ticks,
            } = *progress;
            state.checksum(h);
            event.checksum(h);
            is_triggered.checksum(h);
            ticks.checksum(h);
        }
        next.checksum(h);
        running.is_some().checksum(h);
        if let Some(Running {
            event,
            action,
            ticks,
        }) = *running
        {
            event.checksum(h);
            action.checksum(h);
            ticks.checksum(h);
        }
    }
}

impl Checksum for CastProgress {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            is_out,
            defeats,
            lies,
        } = *self;
        is_out.checksum(h);
        defeats.checksum(h);
        lies.checksum(h);
    }
}

impl Checksum for Outcome {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for Title {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for JoinScene {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { fighters, point } = *self;
        fighters.checksum(h);
        point.checksum(h);
    }
}

impl<T: Checksum> Checksum for Since<T> {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { what, ticks } = self;
        what.checksum(h);
        ticks.checksum(h);
    }
}

impl Checksum for Quest {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            // Both peers load it from the same files.
            plan: _,
            runners,
            casts,
            seed,
            flags,
            ticks,
            clock,
            shows_hud,
            has_begun,
            success,
            title,
            talk,
            scene,
            outcome,
            tallies,
        } = self;
        runners.checksum(h);
        casts.checksum(h);
        seed.checksum(h);
        flags.checksum(h);
        ticks.checksum(h);
        clock.checksum(h);
        shows_hud.checksum(h);
        has_begun.checksum(h);
        success.checksum(h);
        title.checksum(h);
        talk.checksum(h);
        scene.checksum(h);
        outcome.checksum(h);
        tallies.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checksum::checksum_of;
    use crate::{PlayerInput, Team, pad_buttons};
    use toki_formats::quest::Args;

    fn command(kind: i16, args: &[i32]) -> Command {
        Command {
            kind,
            args: Args(args.iter().map(|v| *v as u32).collect()),
        }
    }

    fn seconds(value: f32) -> i32 {
        value.to_bits() as i32
    }

    type Commands<'a> = &'a [(i16, &'a [i32])];

    fn script(events: &[(i16, Commands, Commands)]) -> Script {
        let mut script = Script::default();
        for (state, conditions, actions) in events {
            let list = |c: Commands| c.iter().map(|(k, a)| command(*k, a)).collect();
            let events = script.states.entry(*state).or_default();
            events.push(Event {
                id: events.len() as i16,
                conditions: list(conditions),
                actions: list(actions),
            });
        }
        script
    }

    /// The shape of PQ 3: beat the first enemy, and in time a second pair
    /// joins, which makes for an ultimate finish.
    fn plan() -> QuestPlan {
        let main = script(&[
            (0, &[(1, &[])], &[(55, &[6])]),
            (
                0,
                &[(4, &[seconds(1.0)])],
                &[(20, &[]), (21, &[]), (23, &[1])],
            ),
            (1, &[(1, &[])], &[(26, &[0, 100, 24])]),
            (1, &[(20, &[1, 1])], &[(23, &[2])]),
            (2, &[(1, &[])], &[(33, &[0])]),
            (2, &[(20, &[63, 0])], &[(19, &[])]),
            (2, &[(20, &[63, 1])], &[(35, &[]), (23, &[3])]),
            (3, &[(1, &[])], &[(44, &[8, 6, 4, 1, 24, 1])]),
            (3, &[(20, &[10, 1])], &[(33, &[1]), (19, &[])]),
        ]);
        let second = script(&[
            (0, &[(12, &[100])], &[(34, &[63, 1])]),
            (0, &[(3, &[3, 1])], &[(34, &[1, 1]), (23, &[1])]),
            (0, &[(8, &[0, seconds(20.0)])], &[(34, &[63, 0])]),
            (1, &[(3, &[6, 1]), (3, &[8, 1])], &[(34, &[10, 1])]),
        ]);
        let cast = |id, fighter, side, is_on| PlannedCast {
            id,
            fighter,
            kind: if side == side::ALLIES {
                cast_kind::PLAYER
            } else {
                cast_kind::CPU
            },
            side,
            is_on,
            leaves_after: 60,
            is_strong: id == 8,
        };
        let rule = |kind| EndRule {
            kind,
            compare: 3,
            cast: 0,
        };
        let point = SpawnTransform {
            position: Vec3::new(0.0, 0.0, -5.0),
            forward: Vec3::Z,
        };
        QuestPlan {
            scripts: vec![main, second],
            casts: vec![
                cast(0, Some(0), side::ALLIES, true),
                cast(1, None, side::ALLIES, true),
                cast(3, Some(1), side::ENEMIES, true),
                cast(6, Some(2), side::ENEMIES, false),
                cast(8, Some(3), side::ENEMIES, false),
            ],
            lose: vec![rule(0), rule(1)],
            time_limit: 60 * 60,
            points: BTreeMap::from([(4, point)]),
            talks: vec![vec![100, 50], vec![5]],
        }
    }

    fn world() -> BattleWorld {
        let teams = [Team::Alpha, Team::Beta, Team::Beta, Team::Beta];
        let mut world = BattleWorld::new_battle(&teams);
        world.reseed(7);
        world.begin_quest(Arc::new(plan()));
        world
    }

    fn quest(world: &BattleWorld) -> &Quest {
        world.quest.as_ref().unwrap()
    }

    /// Steps until something holds, and says after how many ticks.
    fn until(world: &mut BattleWorld, holds: impl Fn(&BattleWorld) -> bool) -> u32 {
        for tick in 0..3000 {
            if holds(world) {
                return tick;
            }
            world.step(&[]);
        }
        panic!("it never held");
    }

    #[test]
    fn all_of_its_commands_work() {
        assert_eq!(plan().unsupported(), (vec![], vec![]));
        let mut plan = plan();
        plan.scripts
            .push(script(&[(0, &[(47, &[])], &[(39, &[])])]));
        assert_eq!(plan.unsupported(), (vec![47], vec![39]));
    }

    #[test]
    fn controls_wait_for_the_script() {
        let mut world = world();
        let forward = PlayerInput {
            stick_y: 127,
            buttons: pad_buttons::LT,
            ..Default::default()
        };
        let start = world.fighters[0].position;
        for _ in 0..60 {
            world.step(&[forward]);
        }
        assert_eq!(world.fighters[0].position, start);
        assert!(!quest(&world).shows_hud());
        for _ in 0..30 {
            world.step(&[forward]);
        }
        assert_ne!(world.fighters[0].position, start);
        assert!(quest(&world).shows_hud());
        assert_eq!(quest(&world).talk().map(|t| t.what), Some(0));
    }

    #[test]
    fn those_who_wait_take_no_part() {
        let mut world = world();
        until(&mut world, |w| quest(w).has_controls());
        assert_eq!(world.targets_of(0), [1]);
        let place = world.fighters[2].position;
        world.fighters[0].position = place;
        world.step(&[]);
        assert_eq!(world.fighters[0].position.x, place.x, "nobody is there");
    }

    #[test]
    fn the_quest_goes_on_and_ends_with_an_ultimate_finish() {
        let mut world = world();
        until(&mut world, |w| quest(w).has_controls());
        world.fighters[1].knock_out();
        until(&mut world, |w| quest(w).title().is_some());
        assert_eq!(quest(&world).title().unwrap().what, Title::Success);
        until(&mut world, |w| {
            quest(w).title().is_some_and(|t| t.what == Title::Start)
        });
        until(&mut world, |w| quest(w).scene().is_some());
        let scene = quest(&world).scene().unwrap().what;
        assert_eq!(scene.fighters, [Some(3), Some(2)]);
        assert_eq!(quest(&world).talk().map(|t| t.what), Some(1));
        assert!(!quest(&world).has_controls());
        until(&mut world, |w| quest(w).has_controls());
        let mut targets = world.targets_of(0);
        targets.sort_unstable();
        assert_eq!(targets, [2, 3]);
        assert!(world.fighters[1].is_away(), "it has left");

        world.fighters[2].knock_out();
        until(&mut world, |w| w.fighters[2].presence == Presence::Beaten);
        world.fighters[3].knock_out();
        until(&mut world, |w| quest(w).is_over());
        let outcome = quest(&world).outcome().unwrap().what;
        assert_eq!(outcome, Outcome::UltimateFinish);
    }

    #[test]
    fn lines_are_said_one_after_the_other() {
        let mut world = world();
        until(&mut world, |w| quest(w).spoken_line().is_some());
        let line = quest(&world).spoken_line().unwrap();
        assert_eq!((line.talk, line.line, line.closes), (0, 0, None));
        let first = until(&mut world, |w| {
            quest(w).spoken_line().is_some_and(|l| l.line == 1)
        });
        assert!(first.abs_diff(100 + LINE_CLOSES) <= 1, "{first}");
        until(&mut world, |w| quest(w).spoken_line().is_none());
    }

    #[test]
    fn too_slow_is_still_a_success() {
        let mut world = world();
        until(&mut world, |w| quest(w).seconds_left() < 39.0);
        world.fighters[1].knock_out();
        until(&mut world, |w| quest(w).is_over());
        assert_eq!(quest(&world).outcome().unwrap().what, Outcome::Success);
        assert!(world.fighters[2].is_away());
    }

    #[test]
    fn is_lost_with_all_players_or_all_time() {
        let mut world = world();
        until(&mut world, |w| quest(w).has_controls());
        world.fighters[0].knock_out();
        world.step(&[]);
        assert_eq!(quest(&world).outcome().unwrap().what, Outcome::Failure);

        let mut world = self::world();
        world.quest.as_mut().unwrap().clock = 60 * 60 - 1;
        until(&mut world, |w| quest(w).outcome().is_some());
        assert_eq!(quest(&world).outcome().unwrap().what, Outcome::Failure);
    }

    #[test]
    fn enemies_are_not_helped_up() {
        let mut world = world();
        until(&mut world, |w| quest(w).has_controls());
        world.fighters[1].knock_out();
        world.step(&[]);
        assert!(!world.fighters[1].needs_help());
    }

    #[test]
    fn its_state_is_in_the_checksum() {
        let mut world = world();
        let before = checksum_of(&world);
        world.quest.as_mut().unwrap().set_flag(5, true);
        assert_ne!(checksum_of(&world), before);
        world.quest = None;
        world.fighters[2].presence = Presence::Here;
        let without = checksum_of(&world);
        world.fighters[2].presence = Presence::Away;
        assert_ne!(checksum_of(&world), without);
    }
}

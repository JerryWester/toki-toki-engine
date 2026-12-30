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

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::Vec3;
use toki_formats::event_motions::{self, EventScene};
use toki_formats::quest::{Command, EndRule, Event, Script, cast_kind, side};
use toki_formats::result::check;
use toki_formats::skill;

use crate::checksum::{Checksum, StateHasher};
use crate::mob_state::MobStateId;
use crate::rng::EmRandom;
use crate::tally::{Tallies, Tally};
use crate::{AiChoice, BattleWorld, FIGHTER_HALF_HEIGHT, Fighter, SpawnTransform};

const TICK_RATE: f32 = 60.0;

/// The commands that work here, by their numbers in `QuestCommands.h`.
pub(crate) mod condition {
    pub const NEVER: i16 = 0;
    pub const ALWAYS: i16 = 1;
    pub const CAST_OUT: i16 = 3;
    pub const EVENT_TIME: i16 = 4;
    pub const BATTLE_TIME: i16 = 8;
    pub const HEALTH: i16 = 9;
    pub const CHANCE: i16 = 12;
    pub const FLAG: i16 = 20;
    pub const TALK_OVER: i16 = 27;
    pub const DEFEATS: i16 = 28;
    pub const CAST_NOT_OUT: i16 = 32;
    pub const CAST_DOWN: i16 = 33;
    /// An event of any script has run to its end (0x1407fd880).
    pub const EVENT_RAN: i16 = 42;

    pub const ALL: [i16; 13] = [
        NEVER,
        ALWAYS,
        CAST_OUT,
        EVENT_TIME,
        BATTLE_TIME,
        HEALTH,
        CHANCE,
        FLAG,
        TALK_OVER,
        DEFEATS,
        CAST_NOT_OUT,
        CAST_DOWN,
        EVENT_RAN,
    ];
}

pub(crate) mod action {
    /// Puts things on each new stage; there is only one.
    pub const FOLLOW_STAGES: i16 = 1;
    pub const TAKE_OUT: i16 = 12;
    pub const END: i16 = 19;
    pub const SHOW_HUD: i16 = 20;
    pub const BEGIN: i16 = 21;
    pub const CHANGE_STATE: i16 = 23;
    pub const TALK: i16 = 26;
    pub const JOIN_ONE: i16 = 27;
    /// Another mode for its computer player (`SetSkin` in the decomp, which
    /// writes the place that the AI reads its mode from, 0x140070070).
    pub const SET_AI: i16 = 31;
    pub const TITLE: i16 = 33;
    pub const SET_FLAG: i16 = 34;
    pub const START: i16 = 35;
    /// The health of a cast stays above a share.
    pub const KEEP_HEALTH: i16 = 37;
    pub const STOP_TALK: i16 = 38;
    /// Missing in the decomp: 0x1407f3040.
    pub const SET_STAT: i16 = 39;
    /// Puts a cast into the battle or takes it out.
    pub const SET_ACTIVE: i16 = 43;
    pub const JOIN_TWO: i16 = 44;
    pub const JOIN_THREE: i16 = 45;
    pub const LEAVE: i16 = 46;
    pub const POWER_UP: i16 = 49;
    /// Loads a cast's files, which are all there from the start.
    pub const PREPARE: i16 = 55;
    /// Once beaten, it lies there until action 12.
    pub const STAY: i16 = 56;
    pub const WAIT: i16 = 57;
    /// What a cast says now and then. Nobody does here.
    pub const REMARKS: i16 = 61;
    pub const ALLOW_SKILL: i16 = 62;
    /// Which files a cutscene needs (GUESS).
    pub const ADD_PAIR: i16 = 64;
    /// Which chats between casts do not come.
    pub const SKIP_CHATS: i16 = 70;
    pub const MENTOR_STAGE: i16 = 84;

    pub const ALL: [i16; 28] = [
        FOLLOW_STAGES,
        TAKE_OUT,
        END,
        SHOW_HUD,
        BEGIN,
        CHANGE_STATE,
        TALK,
        JOIN_ONE,
        SET_AI,
        TITLE,
        SET_FLAG,
        START,
        KEEP_HEALTH,
        STOP_TALK,
        SET_STAT,
        SET_ACTIVE,
        JOIN_TWO,
        JOIN_THREE,
        LEAVE,
        POWER_UP,
        PREPARE,
        STAY,
        WAIT,
        REMARKS,
        ALLOW_SKILL,
        ADD_PAIR,
        SKIP_CHATS,
        MENTOR_STAGE,
    ];
}

/// Ticks for which a title stays (action 33).
pub const TITLE_TICKS: u32 = 96;
/// Ticks from a KO until the condition 3 with a second argument of 1 holds
/// (`EventCastMob::vf153`). The game waits for something of the HUD instead if
/// that is quicker, which is not ported.
pub const SETTLED_TICKS: u32 = 180;
/// Ticks of the text of action 35.
pub const START_TICKS: u32 = 90;
/// Ticks of each frame of a cutscene: scene 14 counts to 125, and in a
/// recording of the game it takes 250 pictures of 60 per second.
pub const TICKS_PER_SCENE_FRAME: u32 = 2;
/// The number of no row of the table of power-ups.
const NO_POWER_UP: i32 = -1;
/// The most casts in a cutscene.
const ACTORS: usize = 3;
/// Ticks in which the box of a spoken line opens, and those in which it closes
/// (`QuestMsgWin`).
pub const LINE_OPENS: u32 = 10;
pub const LINE_CLOSES: u32 = 10;
/// Ticks between the end of a quest and its result.
pub const CLOSING_TICKS: u32 = 120;
/// In a quest without interruptions, ticks from the power-up of one cast until
/// the scripts may take another conversation for over. In PQ 184, that is all
/// that keeps the power-ups of two enemies apart (Claude's choice).
pub const POWER_UP_PAUSE: u32 = 300;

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

    pub(crate) fn leave(&mut self) {
        self.presence = Presence::Away;
        // Whoever looks for a standing fighter passes it by.
        self.stats.ko = true;
        self.lock_on = None;
        self.velocity = Vec3::ZERO;
        self.move_velocity = Vec3::ZERO;
    }

    /// Sets one of the numbers that a quest can change (0x1407f3040): how hard
    /// the four kinds of attacks hit, and how much of them gets through to it.
    fn set_quest_stat(&mut self, stat: i32, value: f32) {
        let mut base = self.base_stats();
        let (rates, kind) = match stat {
            4..=7 => (&mut base.attack, stat - 4),
            8..=11 => (&mut base.defence, stat - 8),
            _ => return,
        };
        *match kind {
            0 => &mut rates.basic_melee,
            1 => &mut rates.basic_ki_blast,
            2 => &mut rates.strike_super,
            _ => &mut rates.ki_blast_super,
        } = value;
        self.set_base_stats(base);
        self.apply_bonuses(&base);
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
    pub level: i32,
}

/// What does not change during a quest. Both peers load it from the same files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuestPlan {
    pub scripts: Vec<Script>,
    pub casts: Vec<PlannedCast>,
    pub lose: Vec<EndRule>,
    /// In ticks.
    pub time_limit: u32,
    /// [`toki_formats::quest::QuestRecord::attackers`].
    pub attackers: i32,
    /// The objects `TRESPASS_n` of the stage, where casts join.
    pub points: BTreeMap<i32, SpawnTransform>,
    /// For each conversation, how many ticks the voice of each line takes. It
    /// has to be the same for all players, whatever language they listen to.
    pub talks: Vec<Vec<u32>>,
    /// The cutscenes that the scripts name, by number. One that is missing
    /// takes no time.
    pub scenes: BTreeMap<i32, EventScene>,
    /// The enemies are at the level of the players, and not at their own.
    pub is_level_synced: bool,
    /// No cutscene plays, and nothing waits for the end of a conversation. The
    /// game has no such thing.
    pub is_uninterrupted: bool,
}

impl QuestPlan {
    /// The mode that the computer player of a cast gets when the quest asks
    /// for `mode`.
    ///
    /// Jerry's choice: with everybody at the highest level, an enemy that would
    /// have the mode of a versus battle at a lower level goes by the level of
    /// its opponents, as in a battle (mode 0). Those of the hardest quests are
    /// above that and keep what they have.
    pub fn ai_mode(&self, cast: &PlannedCast, mode: i32) -> i32 {
        const HIGHEST: i32 = 90;
        let is_of_versus = matches!(mode, 130..=149 | 301..=335);
        if self.is_level_synced && cast.level < HIGHEST && is_of_versus {
            0
        } else {
            mode
        }
    }

    /// The level of a fighter by its place in the battle, if it is not that of
    /// the players.
    pub fn own_level(&self, fighter: usize) -> Option<i32> {
        let mut casts = self.casts.iter().filter(|c| c.kind == cast_kind::CPU);
        let cast = casts.find(|c| c.fighter == Some(fighter))?;
        (!self.is_level_synced).then_some(cast.level)
    }

    fn cues(&self) -> impl Iterator<Item = Cue> {
        let states = self.scripts.iter().flat_map(|s| s.states.values());
        let actions = states.flatten().flat_map(|event| &event.actions);
        actions.filter_map(Cue::of)
    }

    /// The fighters who move in a scene.
    pub fn actors(&self) -> Vec<usize> {
        let casts = self.cues().flat_map(|cue| cue.casts).flatten();
        casts.filter_map(|id| self.cast(id)?.1.fighter).collect()
    }

    /// Leaves out the scenes that no script names.
    pub fn keep_own_scenes(&mut self) {
        let own: BTreeSet<_> = self.cues().map(|cue| cue.scene).collect();
        self.scenes.retain(|number, _| own.contains(number));
    }

    /// What is done in the scenes, as actions of a fighter.
    pub fn motions(&self) -> Vec<i32> {
        let actions = self.scenes.values().flat_map(|s| s.actions.values());
        actions.copied().collect()
    }

    /// The part sets that fighters put on in the scenes.
    pub fn forms(&self) -> Vec<(usize, u32)> {
        let forms = |cue: Cue| {
            let scene = self.scenes.get(&cue.scene);
            let forms = scene.into_iter().flat_map(|s| &s.forms);
            let form = |(i, (_, set)): (&usize, &(u32, u32))| {
                let cast = (*cue.casts.get(*i)?)?;
                Some((self.cast(cast)?.1.fighter?, *set))
            };
            forms.filter_map(form).collect::<Vec<_>>()
        };
        self.cues().flat_map(forms).collect()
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

/// A cutscene. Its fighters are places in [`BattleWorld::fighters`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Scene {
    pub kind: SceneKind,
    pub fighters: [Option<usize>; ACTORS],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneKind {
    /// They join at this point of the stage.
    Join(i32),
    Leave,
    PowerUp,
}

/// An action with a cutscene.
struct Cue {
    kind: SceneKind,
    /// The first one speaks.
    casts: [Option<i32>; ACTORS],
    /// Below 0 there is none (-2 is a remark, which nobody makes here).
    talk: i32,
    scene: i32,
}

impl Cue {
    fn of(command: &Command) -> Option<Self> {
        let arg = |i| command.args.int(i);
        let joins = |count: usize, scene| Self {
            kind: SceneKind::Join(arg(count)),
            casts: std::array::from_fn(|i| (i < count).then(|| arg(i))),
            talk: arg(count + 1),
            scene,
        };
        let casts = [Some(arg(0)), None, None];
        Some(match command.kind {
            action::JOIN_ONE => joins(1, arg(3)),
            action::JOIN_TWO => joins(2, event_motions::JOIN_TWO),
            action::JOIN_THREE => joins(3, event_motions::JOIN_THREE),
            action::LEAVE => Self {
                kind: SceneKind::Leave,
                casts,
                talk: arg(2),
                scene: arg(3),
            },
            action::POWER_UP => Self {
                kind: SceneKind::PowerUp,
                casts,
                talk: arg(1),
                scene: arg(2),
            },
            _ => return None,
        })
    }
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
    /// Ticks since then.
    out_for: u32,
    /// Ticks that it has been lying there.
    lies: u32,
    /// It lies there until the script takes it out.
    stays: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WaitingTalk {
    talk: i32,
    priority: i32,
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
    /// The events that have run to their end: script, state and number.
    past_events: BTreeSet<(usize, i16, i16)>,
    has_failed: bool,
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
    /// Conversations that wait for the end of the last one.
    waiting_talks: Vec<WaitingTalk>,
    /// Those that are over, a bit for each.
    past_talks: u64,
    /// Ticks since the last cast powered up.
    powered_up: Option<u32>,
    scene: Option<Since<Scene>>,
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

    pub fn scene(&self) -> Option<Since<Scene>> {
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
            // GUESS: whoever left before the end does not count.
            check::PLAYERS => {
                let own = world.fighters.get(fighter)?.team;
                let is_ally = |f: &&Fighter| f.team == own && !f.is_away();
                Some(world.fighters.iter().filter(is_ally).count() as i32)
            }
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

    /// `QuestTalkManager::Request`: a conversation waits until the last one is
    /// over, and does not come at all behind a more important one.
    ///
    /// Without interruptions, the scripts are further on than the talk, so only
    /// the newest conversation waits.
    fn request_talk(&mut self, talk: i32, priority: i32) {
        if self.plan.is_uninterrupted {
            self.waiting_talks.clear();
            self.note_past(talk);
        }
        if self.waiting_talks.iter().all(|w| w.priority <= priority) {
            self.waiting_talks.push(WaitingTalk { talk, priority });
        }
        self.go_on_talking();
    }

    /// Starts the conversation of a cutscene at once.
    fn interrupt_talk(&mut self, talk: i32) {
        self.end_talk();
        self.talk = Some(Since {
            what: talk,
            ticks: 0,
        });
    }

    fn end_talk(&mut self) {
        if let Some(Since { what, .. }) = self.talk {
            self.note_past(what);
        }
    }

    fn note_past(&mut self, talk: i32) {
        if (0..64).contains(&talk) {
            self.past_talks |= 1 << talk;
        }
    }

    /// Notices the end of a conversation, and starts the next one.
    fn go_on_talking(&mut self) {
        if self.spoken_line().is_some() {
            return;
        }
        self.end_talk();
        if !self.waiting_talks.is_empty() {
            let what = self.waiting_talks.remove(0).talk;
            self.talk = Some(Since { what, ticks: 0 });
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
    fn holds(
        &self,
        fighters: &[Fighter],
        command: &Command,
        ticks: &mut u32,
        chance: impl Fn() -> u32,
    ) -> bool {
        let args = &command.args;
        let compare = |below: i32, now: f32, than: f32| {
            if below == 0 { now >= than } else { now <= than }
        };
        match command.kind {
            condition::ALWAYS => true,
            condition::CAST_OUT => {
                let cast = self.plan.cast(args.int(0));
                let is_settled = |c: &CastProgress| args.int(1) != 1 || c.out_for >= SETTLED_TICKS;
                cast.is_some_and(|(i, _)| self.casts[i].is_out && is_settled(&self.casts[i]))
            }
            condition::CAST_DOWN => {
                let cast = self.plan.cast(args.int(0));
                cast.is_some_and(|(i, _)| self.casts[i].is_out)
            }
            condition::EVENT_RAN => {
                let script = usize::try_from(args.int(0)).unwrap_or(usize::MAX);
                let event = (script, args.int(1) as i16, args.int(2) as i16);
                self.past_events.contains(&event)
            }
            condition::CAST_NOT_OUT => {
                let cast = self.plan.cast(args.int(0));
                cast.is_some_and(|(i, _)| !self.casts[i].is_out)
            }
            condition::HEALTH => {
                let cast = self.plan.cast(args.int(1));
                let fighter = cast.and_then(|(_, c)| fighters.get(c.fighter?));
                fighter.is_some_and(|f| {
                    let percent = (f.health / f.max_health * 100.0).trunc();
                    compare(args.int(0), percent, args.float(2).trunc())
                })
            }
            condition::TALK_OVER => {
                let talk = args.int(0);
                let is_over = (0..64).contains(&talk) && self.past_talks & 1 << talk != 0;
                is_over && self.powered_up.is_none_or(|ticks| ticks >= POWER_UP_PAUSE)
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
    fn test_conditions(
        &self,
        fighters: &[Fighter],
        index: usize,
        runner: &mut Runner,
        events: &[Event],
    ) {
        for (i, event) in events.iter().enumerate() {
            let progress = runner.progress.entry((runner.state, i)).or_default();
            if progress.is_triggered {
                continue;
            }
            let chance = || self.chance(index, runner.state, i);
            let mut all = true;
            for condition in &event.conditions {
                // Each is asked, for its clock.
                all &= self.holds(fighters, condition, &mut progress.ticks, chance);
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
            past_events: BTreeSet::new(),
            has_failed: false,
            ticks: 0,
            clock: 0,
            shows_hud: false,
            has_begun: false,
            success: None,
            title: None,
            talk: None,
            waiting_talks: Vec::new(),
            past_talks: 0,
            powered_up: None,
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
        if let Some(ticks) = &mut quest.powered_up {
            *ticks += 1;
        }
        quest.go_on_talking();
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
            if runner.running.is_none() {
                let event = events[running.event].id;
                quest.past_events.insert((index, runner.state, event));
            }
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
        quest.test_conditions(&self.fighters, index, runner, events);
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
            action::TALK => quest.request_talk(args.int(0), args.int(1)),
            action::TAKE_OUT => {
                if let Some(fighter) = self.cast_fighter(quest, args.int(0)) {
                    fighter.leave();
                }
            }
            action::STAY => {
                if let Some((i, _)) = quest.plan.cast(args.int(0)) {
                    quest.casts[i].stays = true;
                }
            }
            action::SET_AI => {
                if let Some((_, cast)) = quest.plan.cast(args.int(0))
                    && let Some(i) = cast.fighter
                {
                    self.set_ai(
                        i,
                        Some(AiChoice::Mode(quest.plan.ai_mode(cast, args.int(1)))),
                    );
                }
            }
            action::SET_STAT => {
                if let Some(fighter) = self.cast_fighter(quest, args.int(0)) {
                    fighter.set_quest_stat(args.int(1), args.int(2) as f32 / 100.0);
                }
            }
            action::ALLOW_SKILL => {
                // The skills count as in a fighter: 0-3 supers, 4-5 ultimates.
                if let Some(fighter) = self.cast_fighter(quest, args.int(0))
                    && let Ok(slot @ 0..=6) = usize::try_from(args.int(1))
                {
                    match args.int(2) {
                        0 => fighter.skill_seals.seal(slot, f32::INFINITY),
                        _ => fighter.skill_seals.release(slot),
                    }
                }
            }
            action::KEEP_HEALTH => {
                // 0x1400c7500 and `EventCast::vf30`.
                const LEAST: f32 = 0.1;
                if let Some(fighter) = self.cast_fighter(quest, args.int(1)) {
                    fighter.stats.kept_health = match args.int(0) {
                        1 => args.float(2).max(LEAST),
                        _ => 0.0,
                    };
                }
            }
            action::STOP_TALK => {
                quest.end_talk();
                quest.talk = None;
                quest.waiting_talks.clear();
            }
            action::SET_ACTIVE => {
                if let Some(fighter) = self.cast_fighter(quest, args.int(0)) {
                    match args.int(1) {
                        1 if fighter.is_away() => fighter.arrive(fighter.position, fighter.facing),
                        1 => {}
                        _ => fighter.leave(),
                    }
                }
            }
            action::JOIN_ONE
            | action::JOIN_TWO
            | action::JOIN_THREE
            | action::LEAVE
            | action::POWER_UP => {
                return Cue::of(command).is_none_or(|cue| self.play(quest, &cue, ticks));
            }
            action::TITLE => {
                let (what, outcome) = match args.int(0) {
                    0 => (Title::Success, Some(Outcome::Success)),
                    1 => (Title::UltimateFinish, Some(Outcome::UltimateFinish)),
                    2 => (Title::Failure, None),
                    _ => return true,
                };
                quest.success = outcome.or(quest.success);
                quest.has_failed |= what == Title::Failure;
                return quest.show(what, ticks, TITLE_TICKS);
            }
            action::SET_FLAG => quest.set_flag(args.int(0), args.int(1) != 0),
            action::START => return quest.show(Title::Start, ticks, START_TICKS),
            action::WAIT => {
                *clock += 1;
                return *clock as f32 / TICK_RATE >= args.float(0);
            }
            _ => {}
        }
        true
    }

    /// `AppearWithDemo`, `ExitWithDemo` and `PowerUpWithDemo`: casts come into
    /// the battle, leave it, or show their strength, with full stamina.
    fn play(&mut self, quest: &mut Quest, cue: &Cue, ticks: u32) -> bool {
        let plan = Arc::clone(&quest.plan);
        if ticks == 0 {
            let fighter = |id: Option<i32>| plan.cast(id?)?.1.fighter;
            let fighters = cue.casts.map(fighter);
            let what = Scene {
                kind: cue.kind,
                fighters,
            };
            if cue.kind == SceneKind::PowerUp {
                for f in fighters.into_iter().flatten() {
                    self.fighters[f].stamina = self.fighters[f].max_stamina;
                }
            }
            let scene = plan.scenes.get(&cue.scene);
            let Some(shown) = scene.filter(|_| !plan.is_uninterrupted) else {
                // Who powers up goes on with what it does, or what is done to it.
                match cue.kind {
                    SceneKind::PowerUp => {
                        quest.powered_up = plan.is_uninterrupted.then_some(0);
                        for (i, (_, set)) in scene.into_iter().flat_map(|s| &s.forms) {
                            self.take_form(fighters.get(*i).copied().flatten(), *set);
                        }
                    }
                    _ => self.end_scene(&plan, what),
                }
                if cue.talk >= 0 {
                    quest.request_talk(cue.talk, i32::MAX);
                }
                return true;
            };
            if let SceneKind::Join(point) = cue.kind {
                self.place_at(&plan, &fighters, point, 0.0);
            }
            for (i, fighter) in fighters.into_iter().enumerate() {
                let Some(fighter) = fighter.map(|i| &mut self.fighters[i]) else {
                    continue;
                };
                fighter.velocity = Vec3::ZERO;
                fighter.move_velocity = Vec3::ZERO;
                if let Some(action) = shown.actions.get(&i) {
                    fighter.perform(*action);
                }
            }
            quest.scene = Some(Since { what, ticks });
            if cue.talk >= 0 {
                quest.interrupt_talk(cue.talk);
            }
            return false;
        }
        if let Some(scene) = &mut quest.scene {
            scene.ticks = ticks;
        }
        let scene = plan.scenes.get(&cue.scene);
        if let Some((what, scene)) = quest.scene.map(|s| s.what).zip(scene) {
            let now = |frame: &u32| frame * TICKS_PER_SCENE_FRAME == ticks;
            for (i, fighter) in what.fighters.into_iter().enumerate() {
                if let Some((_, set)) = scene.forms.get(&i).filter(|(frame, _)| now(frame)) {
                    self.take_form(fighter, *set);
                }
                if let Some(fighter) = fighter.filter(|_| scene.gone.get(&i).is_some_and(now)) {
                    self.fighters[fighter].leave();
                }
            }
        }
        let frames = scene.map_or(0, |s| s.frames);
        let is_over = ticks >= frames * TICKS_PER_SCENE_FRAME;
        if is_over && let Some(scene) = quest.scene.take() {
            self.end_scene(&plan, scene.what);
        }
        is_over
    }

    fn end_scene(&mut self, plan: &QuestPlan, scene: Scene) {
        /// How far casts stand from each other.
        const APART: f32 = 2.0;
        let count = scene.fighters.iter().flatten().count();
        match scene.kind {
            SceneKind::Join(point) => {
                self.place_at(plan, &scene.fighters[..count], point, APART);
            }
            _ => {
                for i in scene.fighters.into_iter().flatten() {
                    match scene.kind {
                        SceneKind::Leave => self.fighters[i].leave(),
                        _ => self.fighters[i].change_state(MobStateId::Fw),
                    }
                }
            }
        }
    }

    /// `Mob::StartForm` with only a part set: neither another strength nor a
    /// skill comes with it.
    fn take_form(&mut self, fighter: Option<usize>, part_set: u32) {
        let kind = skill::kind_of_part_set(part_set as i16, "");
        if let Some((i, kind)) = fighter.zip(kind) {
            self.fighters[i].start_form(kind, 0, Some(part_set), NO_POWER_UP);
        }
    }

    fn cast_fighter(&mut self, quest: &Quest, id: i32) -> Option<&mut Fighter> {
        self.fighters.get_mut(quest.plan.cast(id)?.1.fighter?)
    }

    /// Puts casts beside each other at a point of the stage, or in its middle
    /// if it has none. `apart` is how far each is from the next.
    fn place_at(&mut self, plan: &QuestPlan, fighters: &[Option<usize>], point: i32, apart: f32) {
        let point = plan.points.get(&point).copied().unwrap_or(SpawnTransform {
            position: Vec3::ZERO,
            forward: Vec3::Z,
        });
        let facing = point.forward.normalize_or(Vec3::Z);
        let across = Vec3::new(facing.z, 0.0, -facing.x);
        let first = (fighters.len() as f32 - 1.0) * -0.5;
        for (i, fighter) in fighters.iter().enumerate() {
            let side = (first + i as f32) * apart;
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
            cast.out_for = if cast.is_out { cast.out_for + 1 } else { 0 };
            if fighter.is_away() {
                continue;
            }
            cast.defeats += u32::from(fighter.stats.ko && !cast.is_out);
            cast.is_out = fighter.stats.ko;
            if cast.is_out && planned.side == side::ENEMIES {
                fighter.presence = Presence::Beaten;
                cast.lies += u32::from(fighter.is_down());
                if cast.lies > planned.leaves_after && !cast.stays {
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
            // 0x14080a440
            3 => quest.has_failed,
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
            out_for,
            lies,
            stays,
        } = *self;
        is_out.checksum(h);
        defeats.checksum(h);
        out_for.checksum(h);
        lies.checksum(h);
        stays.checksum(h);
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

impl Checksum for Scene {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { kind, fighters } = *self;
        let (number, point) = match kind {
            SceneKind::Join(point) => (0u8, point),
            SceneKind::PowerUp => (1, 0),
            SceneKind::Leave => (2, 0),
        };
        number.checksum(h);
        point.checksum(h);
        fighters.checksum(h);
    }
}

impl Checksum for WaitingTalk {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { talk, priority } = *self;
        talk.checksum(h);
        priority.checksum(h);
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
            past_events,
            has_failed,
            ticks,
            clock,
            shows_hud,
            has_begun,
            success,
            title,
            talk,
            waiting_talks,
            past_talks,
            powered_up,
            scene,
            outcome,
            tallies,
        } = self;
        runners.checksum(h);
        casts.checksum(h);
        seed.checksum(h);
        flags.checksum(h);
        past_events.len().checksum(h);
        for (script, state, event) in past_events {
            script.checksum(h);
            state.checksum(h);
            event.checksum(h);
        }
        has_failed.checksum(h);
        ticks.checksum(h);
        clock.checksum(h);
        shows_hud.checksum(h);
        has_begun.checksum(h);
        success.checksum(h);
        title.checksum(h);
        talk.checksum(h);
        waiting_talks.checksum(h);
        past_talks.checksum(h);
        powered_up.checksum(h);
        scene.checksum(h);
        outcome.checksum(h);
        tallies.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checksum::checksum_of;
    use crate::{CameraOptions, CameraStick, CameraSystem};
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

    /// As long as in the game, without its motions. Somebody turns into a
    /// Super Saiyan 2 (as in 43) and disappears (as in 27).
    fn scene(number: i32) -> EventScene {
        let only = |is_it: bool| is_it.then_some(0);
        EventScene {
            forms: only(number == 158)
                .map(|i| (i, (15, 101)))
                .into_iter()
                .collect(),
            gone: only(number == 26).map(|i| (i, 80)).into_iter().collect(),
            frames: match number {
                14 => 125,
                20 => 65,
                26 => 105,
                _ => 100,
            },
            ..Default::default()
        }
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
            level: 5,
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
            attackers: 1,
            points: BTreeMap::from([(4, point)]),
            talks: vec![vec![100, 50], vec![5]],
            scenes: BTreeMap::from([14, 20, 26, 158].map(|i| (i, scene(i)))),
            is_level_synced: true,
            is_uninterrupted: false,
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
            .push(script(&[(0, &[(47, &[])], &[(40, &[])])]));
        assert_eq!(plan.unsupported(), (vec![47], vec![40]));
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
        // A cut straight to the player follows it, also if it had no camera.
        let mut cameras = CameraSystem::new(CameraOptions::default());
        cameras.update(&world, &CameraStick::default());
        let scene = quest(&world).scene().unwrap().what;
        let fighters = [Some(3), Some(2), None];
        let kind = SceneKind::Join(4);
        assert_eq!(scene, Scene { kind, fighters });
        assert_eq!(quest(&world).talk().map(|t| t.what), Some(1));
        assert!(!quest(&world).has_controls());
        assert_eq!(until(&mut world, |w| quest(w).scene().is_none()), 250);
        cameras.update(&world, &CameraStick::default());
        let mut at_once = CameraSystem::new(CameraOptions::default());
        at_once.reset(&world);
        at_once.update(&world, &CameraStick::default());
        assert_eq!(cameras.pose(), at_once.pose());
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
    fn a_conversation_waits_for_the_last_one() {
        let mut world = world();
        until(&mut world, |w| quest(w).spoken_line().is_some());
        let quest = world.quest.as_mut().unwrap();
        quest.request_talk(1, 100);
        assert_eq!(quest.spoken_line().unwrap().talk, 0);
        quest.request_talk(5, 1);
        assert_eq!(quest.waiting_talks.len(), 1, "it is not important enough");
        assert_eq!(quest.past_talks, 0);
        until(&mut world, |w| self::quest(w).past_talks == 0b1);
        assert_eq!(self::quest(&world).spoken_line().unwrap().talk, 1);
        until(&mut world, |w| self::quest(w).past_talks == 0b11);
    }

    /// The shape of the last fight of PQ 184.
    #[test]
    fn an_enemy_powers_up_and_stays_when_beaten() {
        let mut plan = plan();
        plan.scripts.push(script(&[
            (0, &[(1, &[])], &[(56, &[3])]),
            (
                0,
                &[(9, &[1, 3, seconds(50.0)]), (32, &[3])],
                &[
                    (49, &[3, -1, 158]),
                    (39, &[3, 4, 200]),
                    (39, &[3, 11, 20]),
                    (62, &[3, 5, 0]),
                ],
            ),
            (0, &[(20, &[40, 1])], &[(12, &[3])]),
        ]));
        let teams = [Team::Alpha, Team::Beta, Team::Beta, Team::Beta];
        let mut world = BattleWorld::new_battle(&teams);
        world.begin_quest(Arc::new(plan));
        until(&mut world, |w| quest(w).has_controls());
        let enemy = &mut world.fighters[1];
        enemy.stamina = 0.0;
        enemy.health = enemy.max_health * 0.509;
        until(&mut world, |w| quest(w).scene().is_some());
        let scene = quest(&world).scene().unwrap().what;
        let fighters = [Some(1), None, None];
        let kind = SceneKind::PowerUp;
        assert_eq!(scene, Scene { kind, fighters });
        assert_eq!(world.fighters[1].stamina, world.fighters[1].max_stamina);
        assert!(!quest(&world).has_controls());
        assert!(world.fighters[1].form().is_none());
        let wait = until(&mut world, |w| w.fighters[1].form().is_some());
        assert!(wait.abs_diff(2 * 15) <= 1, "{wait}");
        let form = world.fighters[1].form().unwrap();
        assert_eq!((form.kind(), form.part_set()), (1, Some(101)));
        until(&mut world, |w| w.fighters[1].skill_seals.is_sealed(5));
        let stats = &world.fighters[1].stats;
        assert_eq!(stats.attack_scale.basic_melee, 2.0);
        assert_eq!(stats.defense_scale.ki_blast_super, 0.2);

        world.fighters[1].knock_out();
        (0..600).for_each(|_| world.step(&[]));
        assert_eq!(world.fighters[1].presence, Presence::Beaten);
        world.quest.as_mut().unwrap().set_flag(40, true);
        until(&mut world, |w| w.fighters[1].is_away());
    }

    /// Otherwise the last fight of PQ 184 would be left out if the third one
    /// ends after its conversation.
    #[test]
    fn a_defeat_can_count_at_once_or_a_little_later() {
        let mut plan = plan();
        plan.scripts.push(script(&[
            (0, &[(3, &[3, 1])], &[(34, &[50, 1])]),
            (0, &[(3, &[3, 0])], &[(34, &[51, 1])]),
        ]));
        let mut world = world();
        world.begin_quest(Arc::new(plan));
        until(&mut world, |w| quest(w).has_controls());
        world.fighters[1].knock_out();
        until(&mut world, |w| quest(w).flag(51));
        assert!(!quest(&world).flag(50));
        let later = until(&mut world, |w| quest(w).flag(50));
        assert!(later.abs_diff(SETTLED_TICKS) < 5, "{later}");
    }

    fn world_with(events: &[(i16, Commands, Commands)]) -> BattleWorld {
        let mut plan = plan();
        plan.scripts.push(script(events));
        let mut world = world();
        world.begin_quest(Arc::new(plan));
        until(&mut world, |w| quest(w).has_controls());
        world
    }

    /// Like PQ 100, in which every enemy gives way to the next one.
    #[test]
    fn one_enemy_leaves_and_another_joins() {
        let mut world = world_with(&[
            (
                0,
                &[(9, &[1, 3, seconds(50.0)])],
                &[(46, &[3, 0, -1, 26]), (27, &[8, 4, 1, 20])],
            ),
            (0, &[(42, &[2, 0, 0])], &[(34, &[40, 1])]),
        ]);
        world.fighters[1].health *= 0.5;
        until(&mut world, |w| quest(w).scene().is_some());
        let scene = |w: &BattleWorld| quest(w).scene().unwrap().what;
        let leaves = Scene {
            kind: SceneKind::Leave,
            fighters: [Some(1), None, None],
        };
        assert_eq!(scene(&world), leaves);
        let kind = SceneKind::Join(4);
        let shown = until(&mut world, |w| w.fighters[1].is_away());
        assert!(shown.abs_diff(2 * 80) <= 2, "{shown}");
        assert_eq!(scene(&world), leaves);
        let length = shown
            + until(&mut world, |w| {
                quest(w).scene().is_some_and(|s| s.what.kind == kind)
            });
        assert!(length.abs_diff(2 * 105) <= 2, "{length}");
        assert!(world.fighters[1].is_away());
        assert_eq!(scene(&world).fighters, [Some(3), None, None]);
        assert_eq!(quest(&world).talk().map(|t| t.what), Some(1));
        assert!(!quest(&world).flag(40), "the event is still running");
        assert_eq!(until(&mut world, |w| quest(w).scene().is_none()), 2 * 65);
        until(&mut world, |w| quest(w).flag(40));
        assert_eq!(world.targets_of(0), [3]);
        assert_eq!(quest(&world).outcome(), None);
    }

    #[test]
    fn a_failure_is_the_end_although_the_enemies_are_beaten() {
        let mut plan = plan();
        plan.lose.push(EndRule {
            kind: 3,
            compare: 0,
            cast: 0,
        });
        plan.scripts.push(script(&[(
            0,
            &[(33, &[3])],
            &[(38, &[]), (33, &[2]), (19, &[])],
        )]));
        let mut world = world();
        world.begin_quest(Arc::new(plan));
        until(&mut world, |w| quest(w).talk().is_some());
        world.fighters[1].knock_out();
        until(&mut world, |w| quest(w).is_over());
        assert_eq!(quest(&world).outcome().unwrap().what, Outcome::Failure);
        assert!(quest(&world).talk().is_none());
    }

    #[test]
    fn an_enemy_can_keep_some_of_its_health() {
        let mut world = world_with(&[
            (0, &[(1, &[])], &[(37, &[1, 3, seconds(20.0)])]),
            (0, &[(20, &[40, 1])], &[(37, &[0, 3, seconds(0.0)])]),
            (0, &[(20, &[41, 1])], &[(43, &[3, 0]), (43, &[6, 1])]),
        ]);
        let enemy = &mut world.fighters[1];
        let (max, stats) = (enemy.max_health, &mut enemy.stats);
        let is_beaten = stats.apply_damage(&mut enemy.health, max, 2.0 * max, 0.0, false);
        assert!(!is_beaten);
        assert!((enemy.health / max - 0.2).abs() < 0.001);
        world.quest.as_mut().unwrap().set_flag(40, true);
        until(&mut world, |w| w.fighters[1].stats.kept_health == 0.0);
        world.quest.as_mut().unwrap().set_flag(41, true);
        until(&mut world, |w| w.fighters[1].is_away());
        until(&mut world, |w| !w.fighters[2].is_away());
    }

    #[test]
    fn weak_enemies_fight_like_strong_ones() {
        let mut plan = plan();
        let mut cast = plan.casts[2].clone();
        let modes = [131, 803].map(|mode| plan.ai_mode(&cast, mode));
        assert_eq!((modes, plan.own_level(1)), ([0, 803], None));
        cast.level = 120;
        assert_eq!(plan.ai_mode(&cast, 303), 303);

        plan.is_level_synced = false;
        cast.level = 5;
        assert_eq!(plan.ai_mode(&cast, 131), 131);
        assert_eq!([0, 1].map(|i| plan.own_level(i)), [None, Some(5)]);
    }

    #[test]
    fn nothing_interrupts_a_quest_that_is_set_so() {
        let mut plan = plan();
        plan.is_uninterrupted = true;
        // Like PQ 184: two power-ups with only a conversation between them.
        plan.talks.push(vec![400]);
        plan.scripts.push(script(&[
            (
                0,
                &[(27, &[0]), (9, &[1, 3, seconds(50.0)])],
                &[(49, &[3, -1, 158]), (26, &[2, 1000, 24])],
            ),
            (0, &[(27, &[2])], &[(34, &[40, 1])]),
        ]));
        let teams = [Team::Alpha, Team::Beta, Team::Beta, Team::Beta];
        let mut world = BattleWorld::new_battle(&teams);
        world.begin_quest(Arc::new(plan));
        until(&mut world, |w| quest(w).has_controls());
        let enemy = &mut world.fighters[1];
        enemy.stamina = 0.0;
        enemy.health = enemy.max_health * 0.5;
        // The first conversation takes 150 ticks and more.
        assert!(until(&mut world, |w| w.fighters[1].stamina > 0.0) < 10);
        assert!(until(&mut world, |w| w.fighters[1].form().is_some()) < 10);
        assert!(quest(&world).has_controls());
        until(&mut world, |w| quest(w).past_talks & 0b100 != 0);
        assert_eq!(quest(&world).talk().map(|t| t.what), Some(0));
        assert!(!quest(&world).flag(40));
        let later = until(&mut world, |w| quest(w).flag(40));
        assert!(later.abs_diff(POWER_UP_PAUSE) < 5, "{later}");

        world.fighters[1].knock_out();
        until(&mut world, |w| !w.fighters[2].is_away());
        assert!(quest(&world).scene().is_none());
        let places = [2, 3].map(|i| world.fighters[i].position.x);
        assert!((places[0] - places[1]).abs() > 1.0, "{places:?}");
        // They can fight at once.
        world.step(&[]);
        assert!(quest(&world).has_controls());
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

//! `toki-combo-sweep`: plays every combo string of every character of the
//! select screen, and of a fresh created character of each race, on a Goku
//! that only recovers from being knocked down. It says which strings miss or
//! let go of him.
//!
//! It is a tool to run by hand and not part of the tests: it needs the game's
//! files. Nothing is drawn, and the ticks run as fast as they can.
//!
//! The strings are not a fixed list. After each attack it presses light and
//! heavy, each in a copy of the battle, and goes on with whatever the
//! character's commands answer. A string is over when neither does anything.

use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use glam::Vec3;
use toki_formats::avatar::Race;
use toki_formats::bcm::BcmHoldType;
use toki_formats::camera::{CHARA_MODEL_PATH, CharaFiles};
use toki_formats::chara_select::SelectTable;
use toki_formats::chara_stats::SUPER_SOUL_PATH;
use toki_formats::combination;
use toki_formats::costume_item::Wardrobe;
use toki_formats::power_up;
use toki_sim::hit::item_flags;
use toki_sim::input::{PlayerInput, buttons};
use toki_sim::{
    BattleWorld, FIGHTER_HALF_HEIGHT, FlickAssist, MobStateId, NodeRef, PadLayout, SpawnTransform,
    TrainingSettings,
};

use crate::FighterFiles;
use crate::archive::Archive;
use crate::catalog::Catalog;
use crate::select::Fighter;
use crate::stage_loader::{self, CameraFiles};
use toki_formats::avatar::{BUILDS, HEIGHTS};

type Error = Box<dyn std::error::Error>;

const USAGE: &str = "usage: toki-combo-sweep <data.cpk> <out.tsv> [--only CODE,...] [--distance M]
    [--stages CODE,...] [--seeds N,...] [--part N/OF] [--heights N,...]
    [--trace STRING]
Plays every light and heavy combo string of every character on Goku, and writes a line for each string.
--only takes the codes of characters, HUM and so on for the created ones. --part 1/4 plays a fourth of them.
--heights 1,2,3,4 plays the created ones in these heights, as SYM-1 and so on, not in the one they begin with.
--trace prints each tick of one string, such as 5L3H, with the timing that the sweep finds.";

/// The Hyperbolic Time Chamber is flat; the Time Rift has its floor 43 m below
/// the fighters.
const STAGES: &str = "BFsei,BFtok";
const FOE: &str = "GOK";
const USER: usize = 0;
const TARGET: usize = 1;

/// Ticks before the first press.
const SETTLE: u32 = 30;
/// Ticks after an attack began in which nothing is pressed: light and heavy
/// that close together are another command.
const AFTER_START: u32 = 8;
/// A press, and the pause before the next one.
const PRESSED: u32 = 2;
const RELEASED: u32 = 3;
/// Ticks that an attack can take.
const LONGEST: u32 = 900;
/// Attacks in a string, in case one goes around in a circle.
const MOST_ATTACKS: usize = 24;
/// How much later than possible a button is pressed when the earliest press
/// misses.
const DELAYS: [u32; 9] = [2, 4, 6, 8, 12, 16, 20, 26, 34];
/// The searches for a timing that works: how many attacks before the one that
/// misses may come later as well, and how many battles may be tried. Vegeta's
/// HLH4L needs the second one: its last light attack reaches only if the one
/// three attacks earlier came later.
const SEARCHES: [(usize, u32); 2] = [(2, 200), (3, 800)];
/// The same for each other roll of the dice.
const REROLL_SEARCH: (usize, u32) = (2, 40);
const BUTTONS: [u32; 2] = [buttons::LIGHT, buttons::HEAVY];
/// Where the fighters start instead when the first attack does not reach.
const NEARER: [f32; 2] = [2.0, 1.0];
/// Added to the seed for other rolls of the dice, for strings that fail: how the target
/// staggers is a matter of chance, and so is how far it goes.
const REROLLS: [u32; 5] = [101, 102, 103, 104, 105];

/// One attack of a string.
#[derive(Debug, Clone, Default)]
struct Attack {
    button: char,
    /// Its actions, and what each does.
    actions: Vec<Action>,
}

#[derive(Debug, Clone, Default)]
struct Action {
    id: i32,
    /// By the frame at which its hitboxes begin.
    swings: BTreeMap<u16, Swing>,
    /// Shots that hit.
    shots_hit: u32,
    /// Shots that it fired.
    shots: u32,
}

#[derive(Debug, Clone, Default)]
struct Swing {
    hits: u32,
    /// Ticks in which the target could be hit.
    open: u32,
    /// The target when it could first be hit: ahead, above, and its state.
    target: Option<(f32, f32, &'static str)>,
}

impl Attack {
    fn hits(&self) -> u32 {
        self.actions
            .iter()
            .map(|a| a.shots_hit + a.swings.values().map(|s| s.hits).sum::<u32>())
            .sum()
    }

    fn can_hit(&self) -> bool {
        self.actions
            .iter()
            .any(|a| a.shots > 0 || !a.swings.is_empty())
    }
}

/// The combo ended before this attack hit.
#[derive(Debug, Clone)]
struct Drop {
    /// The attack that hit again, or missed.
    attack: usize,
    /// What the target did, and for how many ticks it had been free.
    state: &'static str,
    ticks: u32,
}

/// A battle in the middle of a string.
#[derive(Clone)]
struct Branch {
    world: BattleWorld,
    attacks: Vec<Attack>,
    node: Option<NodeRef>,
    starts: u32,
    last_shot: u32,
    /// The attack and action that fired each shot.
    fired: BTreeMap<u32, (usize, usize)>,
    /// Ticks since the last attack began.
    since: u32,
    /// Ticks since the target got free after the first hit, and how.
    free: Option<(u32, &'static str)>,
    drops: Vec<Drop>,
    /// The string ended and another one began.
    restarted: bool,
    /// The same battle once the last attack is over, if it was looked at.
    ending: OnceLock<Arc<Branch>>,
    /// Every tick in words, if it was asked for.
    trace: Option<Vec<String>>,
}

impl Branch {
    fn new(world: BattleWorld) -> Self {
        let f = &world.fighters[USER];
        Self {
            node: f.command.current_node(),
            starts: f.mob_action.starts(),
            last_shot: world.last_shot_id,
            fired: BTreeMap::new(),
            world,
            attacks: Vec::new(),
            since: 0,
            free: None,
            drops: Vec::new(),
            restarted: false,
            ending: OnceLock::new(),
            trace: None,
        }
    }

    fn is_child(&self, node: NodeRef) -> bool {
        let Some(from) = self.node else { return false };
        let f = &self.world.fighters[USER];
        from.slot == node.slot
            && f.command
                .bcm()
                .file(from.slot)
                .is_some_and(|file| file.children_of(from.index).any(|e| e.index == node.index))
    }

    fn tick(&mut self, pressed: u32) {
        self.ending.take();
        let input = PlayerInput {
            buttons: pressed,
            ..Default::default()
        };
        self.world.step(&[input]);
        if let Some(trace) = &mut self.trace {
            trace.push(describe(&self.world));
        }
        self.since += 1;
        let [user, foe] = &self.world.fighters[..] else {
            unreachable!("a battle of two");
        };

        let starts = user.mob_action.starts();
        let is_attacking = is_attacking(user.state.id);
        if starts != self.starts && is_attacking {
            let command = user.command.result();
            let node = user.command.current_node();
            if command.is_valid() && node != self.node && user.state.id == MobStateId::Skill {
                let mask = user.command.current_entry().map_or(0, |e| e.button_mask);
                let button = match mask {
                    buttons::LIGHT => 'L',
                    buttons::HEAVY => 'H',
                    _ => '?',
                };
                let is_child = self.is_child(node.unwrap());
                self.restarted |= !self.attacks.is_empty() && !is_child;
                // Commands without a button follow by themselves, as the blow
                // after a rush does.
                if mask != 0 || self.attacks.is_empty() || !is_child {
                    self.attacks.push(Attack {
                        button,
                        actions: Vec::new(),
                    });
                }
                self.node = node;
                self.since = 0;
            }
            if let Some(attack) = self.attacks.last_mut() {
                attack.actions.push(Action {
                    id: user.mob_action.action_id(),
                    ..Default::default()
                });
            }
        }
        self.starts = starts;

        // What the attack does this tick.
        let current = self.attacks.len().saturating_sub(1);
        let mut landed = None;
        let mut shot_hits = Vec::new();
        for shot in &self.world.shots {
            if shot.owner == USER
                && shot.id > self.last_shot
                && let Some(attack) = self.attacks.last_mut()
                && let Some(action) = attack.actions.last_mut()
            {
                action.shots += 1;
                let place = (current, attack.actions.len() - 1);
                self.fired.insert(shot.id, place);
            }
        }
        if let Some(action) = self.attacks.last_mut().and_then(|a| a.actions.last_mut()) {
            let items = user.mob_action.entry().map_or(&[][..], |e| e.hitboxes());
            // A blow that begins a throw has already changed the action.
            let is_same = user.mob_action.action_id() == action.id;
            if is_same {
                let was_hit = |hit: &&toki_sim::HitResult| hit.attacker == USER;
                let is_open = !foe.is_invincible() || self.world.hits.iter().any(|h| was_hit(&h));
                for (_, item) in user.mob_action.active_hitboxes() {
                    if !is_blow(item.hitbox_flags, user.state.id) || !is_attacking {
                        continue;
                    }
                    let swing = action.swings.entry(item.hdr.start_time as u16).or_default();
                    if is_open {
                        swing.open += 1;
                        let way = foe.position - user.position;
                        let place = (way.with_y(0.0).length(), way.y, foe.state.id.name());
                        swing.target.get_or_insert(place);
                    }
                }
            }
            for hit in &self.world.hits {
                let result = (self.world.resolved_hits.iter())
                    .find(|r| r.hit_id == hit.hit_id && r.victim == TARGET);
                if hit.attacker != USER || hit.victim != TARGET || result.is_none() {
                    continue;
                }
                if let Some(shot) = &hit.shot {
                    shot_hits.push(shot.id);
                } else {
                    landed = Some(current);
                    let item = items.get(hit.item as usize).filter(|_| is_same);
                    let start = item.map_or(0, |i| i.hdr.start_time as u16);
                    let first = action.swings.keys().next().copied();
                    let start = if item.is_some() {
                        start
                    } else {
                        first.unwrap_or(0)
                    };
                    action.swings.entry(start).or_default().hits += 1;
                }
            }
        }
        for id in shot_hits {
            // Shots that split into others are not followed: those belong to the
            // attack of the moment.
            let last = self.attacks[current].actions.len() - 1;
            let (attack, action) = self.fired.get(&id).copied().unwrap_or((current, last));
            self.attacks[attack].actions[action].shots_hit += 1;
            landed = landed.or(Some(attack));
        }
        self.last_shot = self.world.last_shot_id;

        if let Some(attack) = landed {
            if let Some((ticks, state)) = self.free.take() {
                self.drops.push(Drop {
                    attack,
                    state,
                    ticks,
                });
            }
        } else if self.attacks.iter().any(|a| a.hits() > 0) {
            let state = foe.state.id;
            if let Some((ticks, _)) = &mut self.free {
                *ticks += 1;
            } else if !state.is_damage_state() && state != MobStateId::LockSkillDamage {
                self.free = Some((1, state.name()));
            }
        }
    }

    fn is_over(&self) -> bool {
        let user = &self.world.fighters[USER];
        !is_attacking(user.state.id)
    }

    /// Lets a rush reach its blow. False if it never does.
    fn arrive(&mut self) -> bool {
        while self.attacks.len() == 1 && !self.attacks[0].can_hit() {
            if self.is_over() || self.since > LONGEST {
                return false;
            }
            self.tick(0);
        }
        true
    }

    /// Whether every attack so far hits, and the target cannot get away.
    fn is_clean(&self) -> bool {
        let end = self.ending();
        end.drops.is_empty() && end.attacks.iter().all(|a| a.hits() > 0 || !a.can_hit())
    }

    /// Presses a button until the next attack begins. The second is for how many
    /// ticks since the last one that took.
    fn go_on(&self, button: u32) -> Option<(Self, u32)> {
        let mut next = self.clone();
        let count = self.attacks.len();
        if count > 0 {
            while next.since < AFTER_START {
                next.tick(0);
                if next.attacks.len() > count {
                    return None;
                }
            }
        }
        for tick in 0..LONGEST {
            let is_pressed = tick % (PRESSED + RELEASED) < PRESSED;
            let before = next.since;
            // Once the attack is over, only a new string can begin.
            if count > 0 && next.is_over() {
                return None;
            }
            next.tick(if is_pressed { button } else { 0 });
            if next.attacks.len() > count {
                let is_right = next.attacks.last()?.button == letter(button);
                return (is_right && !next.restarted).then_some((next, before + 1));
            }
        }
        None
    }

    /// The same, but the button is pressed only once, after `ticks`.
    fn go_on_after(&self, button: u32, ticks: u32) -> Option<Self> {
        let mut next = self.clone();
        let count = self.attacks.len();
        for _ in 0..LONGEST {
            if count > 0 && next.is_over() {
                return None;
            }
            let is_pressed = (ticks..ticks + PRESSED).contains(&(next.since + 1));
            next.tick(if is_pressed { button } else { 0 });
            if next.attacks.len() > count {
                let is_right = next.attacks.last()?.button == letter(button);
                return (is_right && !next.restarted).then_some(next);
            }
        }
        None
    }

    /// How it ends without another press.
    fn ending(&self) -> &Self {
        self.ending.get_or_init(|| {
            let mut end = self.clone();
            end.finish();
            end.into()
        })
    }

    /// Lets the last attack play to its end.
    fn finish(&mut self) {
        let mut idle = 0;
        for _ in 0..LONGEST {
            self.tick(0);
            let has_shots = self.world.shots.iter().any(|s| s.owner == USER);
            idle = if self.is_over() && !has_shots {
                idle + 1
            } else {
                0
            };
            if idle > 5 {
                break;
            }
        }
    }

    fn name(&self) -> String {
        name(&self.attacks.iter().map(|a| a.button).collect::<Vec<_>>())
    }

    /// What went wrong, if anything did.
    fn faults(&self) -> Vec<String> {
        let mut faults = Vec::new();
        let place = |i: usize| {
            let attack = &self.attacks[i];
            let ids: Vec<_> = attack.actions.iter().map(|a| a.id.to_string()).collect();
            format!(
                "hit {} ({}, action {})",
                i + 1,
                attack.button,
                ids.join(">")
            )
        };
        for (i, attack) in self.attacks.iter().enumerate() {
            if attack.hits() == 0 {
                let swings = attack.actions.iter().flat_map(|a| a.swings.values());
                let at = swings.filter_map(|s| s.target).next();
                let at = at.map_or(String::new(), |(ahead, above, state)| {
                    format!(", target {ahead:.1} m away, {above:+.1} m up, {state}")
                });
                let what = match attack.can_hit() {
                    true => "MISS",
                    false => "NO-HITBOX",
                };
                faults.push(format!("{what} {}{at}", place(i)));
            }
        }
        for drop in &self.drops {
            faults.push(format!(
                "DROP before {}, target free for {} ticks, {}",
                place(drop.attack),
                drop.ticks,
                drop.state
            ));
        }
        faults
    }

    /// Hits per action, to compare the strings with each other.
    fn counts(&self) -> String {
        let count = |a: &Action| {
            let swings = a.swings.values();
            let swings = swings.map(|s| match (s.hits, s.open) {
                (0, 0) => "-".to_owned(),
                (hits, _) => hits.to_string(),
            });
            let mut all: Vec<_> = swings.collect();
            if a.shots > 0 {
                all.push(format!("{}of{}shots", a.shots_hit, a.shots));
            }
            format!("{}:{}", a.id, all.join("+"))
        };
        let attack = |a: &Attack| {
            let actions: Vec<_> = a.actions.iter().map(count).collect();
            format!("{}[{}]", a.button, actions.join(">"))
        };
        let all: Vec<_> = self.attacks.iter().map(attack).collect();
        all.join(" ")
    }

    /// Commands that go on from here with this button and nothing else, which
    /// the game would only take under some condition.
    fn refused(&self, button: u32) -> Vec<String> {
        let f = &self.world.fighters[USER];
        let Some(node) = self.node else {
            return Vec::new();
        };
        let Some(file) = f.command.bcm().file(node.slot) else {
            return Vec::new();
        };
        let entries = file.children_of(node.index).filter(|e| {
            e.button_mask == button && e.dir_condition == 0 && e.hold_type == BcmHoldType::PressEdge
        });
        entries
            .map(|e| {
                format!(
                    "{}:{}(cond {:#x} state {:#x})",
                    letter(button),
                    e.bac_id,
                    e.cancel_flags,
                    e.bac_entry_id_1c
                )
            })
            .collect()
    }
}

/// The fighters after a tick, for `--trace`.
fn describe(world: &BattleWorld) -> String {
    let mut line = format!("{:4}", world.tick);
    for f in &world.fighters {
        let feet = f.position - Vec3::Y * FIGHTER_HALF_HEIGHT;
        line += &format!(
            " | {:<12} {:>4} {:6.2} at {:6.2} {:6.2} {:6.2} pitch {:5.2}{}{}",
            f.state.id.name(),
            f.mob_action.action_id(),
            f.mob_action.frame(),
            feet.x,
            feet.y,
            feet.z,
            f.pitch,
            if f.path.is_some() { " path" } else { "" },
            if f.is_invincible() { " inv" } else { "" },
        );
    }
    for hit in world.resolved_hits.iter() {
        line += &format!(" | hit {} -> {:?}", hit.damage, hit.next_state);
    }
    line
}

fn is_attacking(state: MobStateId) -> bool {
    matches!(state, MobStateId::Skill | MobStateId::LockSkill)
}

/// Whether a hitbox is there to hurt the opponent.
fn is_blow(flags: u16, state: MobStateId) -> bool {
    use item_flags::*;
    const OTHER: u16 = SENSOR
        | OWN_SIDE
        | SELF_ONLY
        | ABSORB_SHOT
        | REFLECT_SHOT
        | ERASE_SHOT
        | BOUNCE_SHOT
        | COUNTER_SHOT;
    flags & OTHER == 0 && (flags & GRABBED == 0 || state == MobStateId::LockSkill)
}

fn letter(button: u32) -> char {
    match button {
        buttons::LIGHT => 'L',
        _ => 'H',
    }
}

/// `5L3H` for eight presses.
fn name(presses: &[char]) -> String {
    let mut out = String::new();
    for run in presses.chunk_by(|a, b| a == b) {
        if run.len() > 1 {
            out += &run.len().to_string();
        }
        out.push(run[0]);
    }
    out
}

/// One string that was played to its end.
struct Played {
    end: Branch,
    presses: Vec<u32>,
    /// How much later than the earliest each press was.
    delays: Vec<u32>,
    refused: Vec<String>,
}

impl Played {
    /// Which attack is the first to miss, or the last one if none does.
    fn fails_at(&self, end: &Branch) -> usize {
        let missed = end.attacks.iter().position(|a| a.hits() == 0);
        missed.unwrap_or(self.presses.len() - 1)
    }

    /// The string as a failure, with the delays that get the furthest. With those it may
    /// be a later attack that no timing saves.
    fn failed(&self, start: &Branch, mut furthest: Vec<u32>) -> Judged {
        let is_further = furthest.len() > self.fails_at(&self.end);
        furthest.resize(self.presses.len(), 0);
        let end = is_further
            .then(|| play(start, &self.presses, &furthest))
            .flatten();
        Judged {
            verdict: "FAIL",
            delays: match end {
                Some(_) => furthest,
                None => self.delays.clone(),
            },
            end,
        }
    }
}

/// Every string that goes on from `at` with one of these buttons.
fn explore(
    at: &Branch,
    next: &[u32],
    presses: &mut Vec<u32>,
    delays: &mut Vec<u32>,
    out: &mut Vec<Played>,
) {
    let mut refused = Vec::new();
    let mut goes_on = false;
    // After an attack that misses at any time, no later press can help.
    let is_broken = !presses.is_empty() && !at.is_clean();
    for &button in next {
        let Some((mut next, earliest)) = at.go_on(button) else {
            if !presses.is_empty() {
                refused.extend(at.refused(button));
            }
            continue;
        };
        if presses.len() >= MOST_ATTACKS {
            continue;
        }
        goes_on = true;
        let mut delay = 0;
        next.arrive();
        // The earliest press can be too early. A player would learn to wait.
        if !presses.is_empty() && !is_broken && !next.is_clean() {
            let mut later = DELAYS.into_iter().filter_map(|delay| {
                let next = at.go_on_after(button, earliest + delay)?;
                next.is_clean().then_some((next, delay))
            });
            if let Some(found) = later.next() {
                (next, delay) = found;
            }
        }
        presses.push(button);
        delays.push(delay);
        explore(&next, &BUTTONS, presses, delays, out);
        presses.pop();
        delays.pop();
    }
    if goes_on || presses.is_empty() {
        return;
    }
    out.push(Played {
        end: at.ending().clone(),
        presses: presses.clone(),
        delays: delays.clone(),
        refused,
    });
}

/// A search for a timing with which every attack of a string hits, also where
/// that means to delay an attack that hits either way.
struct Search<'a> {
    presses: &'a [u32],
    /// The first presses, which stay as late as they are.
    kept: &'a [u32],
    /// How many battles may still be tried.
    tries: u32,
    /// The delays so far, and those that got the furthest without a fault.
    delays: Vec<u32>,
    furthest: Vec<u32>,
}

impl<'a> Search<'a> {
    fn new(presses: &'a [u32], kept: &'a [u32], tries: u32) -> Self {
        Self {
            presses,
            kept,
            tries,
            delays: Vec::new(),
            furthest: Vec::new(),
        }
    }

    /// Whether the presses that are left can all hit; `delays` then has how.
    fn run(&mut self, at: &Branch) -> bool {
        let count = self.delays.len();
        let Some(&button) = self.presses.get(count) else {
            return true;
        };
        let Some((_, earliest)) = at.go_on(button) else {
            return false;
        };
        for delay in [0].into_iter().chain(DELAYS) {
            if self.kept.get(count).is_some_and(|own| *own != delay) {
                continue;
            }
            if self.tries == 0 || count == 0 && delay > 0 {
                return false;
            }
            self.tries -= 1;
            let next = match delay {
                0 => at.go_on(button).map(|(next, _)| next),
                _ => at.go_on_after(button, earliest + delay),
            };
            let Some(mut next) = next else { continue };
            if !next.arrive() || !next.is_clean() {
                continue;
            }
            self.delays.push(delay);
            if self.delays.len() > self.furthest.len() {
                self.furthest.clone_from(&self.delays);
            }
            if self.run(&next) {
                return true;
            }
            self.delays.pop();
        }
        false
    }
}

/// Plays a string with presses that come so much later than the earliest ones.
fn play(start: &Branch, presses: &[u32], delays: &[u32]) -> Option<Branch> {
    let mut at = start.clone();
    for (&button, &delay) in presses.iter().zip(delays) {
        let (next, earliest) = at.go_on(button)?;
        at = match delay {
            0 => next,
            _ => at.go_on_after(button, earliest + delay)?,
        };
        at.arrive();
    }
    at.finish();
    Some(at)
}

/// A stage with Goku on it.
struct Arena {
    code: String,
    world: BattleWorld,
}

/// What every battle needs.
struct Loader {
    cpk: Archive,
    wardrobe: Wardrobe,
    camera: Option<CameraFiles>,
    power_ups: Option<Arc<power_up::PowerUps>>,
    duals: Option<Arc<combination::Combinations>>,
    super_souls: Vec<u8>,
}

impl Loader {
    fn open(path: &Path) -> Result<Self, String> {
        let cpk = Archive::open(path).map_err(|e| e.to_string())?;
        let read = |path: &str| cpk.read(path).map_err(|e| format!("{path}: {e}"));
        let wardrobe = Wardrobe::load(|path| read(path).ok()).map_err(|e| e.to_string())?;
        Ok(Self {
            wardrobe,
            camera: CameraFiles::new(CameraFiles::PATHS.map(read)),
            power_ups: stage_loader::power_ups(power_up::PATHS.map(read)),
            duals: stage_loader::duals(combination::PATHS.map(read)),
            super_souls: read(SUPER_SOUL_PATH)?,
            cpk,
        })
    }

    /// Makes the fighter at `index` this one, as at the start of a battle.
    fn set_up(
        &self,
        worlds: &mut [&mut BattleWorld],
        index: usize,
        who: &Fighter,
    ) -> Result<(), String> {
        let list = std::slice::from_ref(who);
        let assets = stage_loader::load_characters(&self.cpk, None, &self.wardrobe, list)?;
        let (_, asset) = assets
            .into_iter()
            .next()
            .ok_or("its files cannot be read")?;
        let created = stage_loader::created(list, &self.wardrobe);
        let created = created.first().map(|(_, created)| created);
        let files = FighterFiles {
            camera: self.camera.as_ref(),
            created,
            power_ups: self.power_ups.as_ref(),
            duals: self.duals.as_ref(),
        };
        let items = Ok(self.super_souls.clone());
        let souls = stage_loader::super_souls(items, list, self.camera.as_ref(), |_| None);
        for world in worlds {
            let fighter = &mut world.fighters[index];
            crate::set_up_fighter(fighter, &asset, files);
            if let Some((_, souls)) = souls.first() {
                fighter.set_souls(souls.own.clone(), souls.race.as_ref());
            }
        }
        Ok(())
    }

    fn arena(&self, code: &str) -> Result<Arena, String> {
        let stage = stage_loader::load_stage(&self.cpk, code)?;
        let setup = stage_loader::prepare(&stage);
        let mut world = BattleWorld::new_training_arena();
        world.apply_stage(setup.terrain, setup.arena_radius, setup.ceiling, |name| {
            stage.markers.get(name).map(|m| SpawnTransform {
                position: Vec3::from(m.position),
                forward: Vec3::from(m.forward),
            })
        });
        self.set_up(&mut [&mut world], TARGET, &Fighter::new(FOE, 0))?;
        Ok(Arena {
            code: code.to_owned(),
            world,
        })
    }
}

/// Puts the fighters so far apart, around the middle of where they would start.
fn place(world: &mut BattleWorld, distance: f32) {
    let [a, b] = [USER, TARGET].map(|i| world.fighters[i].position);
    let ahead = (b - a).with_y(0.0).normalize_or(Vec3::Z);
    let middle = (a + b) / 2.0;
    for (index, side) in [(USER, -0.5), (TARGET, 0.5)] {
        let feet = middle + ahead * distance * side - Vec3::Y * FIGHTER_HALF_HEIGHT;
        let spawn = SpawnTransform {
            position: feet,
            forward: ahead * -side.signum(),
        };
        world.place_fighter(index, spawn);
    }
}

/// Who plays, and what the file calls them.
struct Player {
    fighter: Fighter,
    code: String,
    name: String,
}

/// Everyone on the character screen, once each, and a new character of each
/// race in each of these heights (from 1), or in the one it begins with.
fn roster(path: &Path, heights: &[u32]) -> Result<Vec<Player>, String> {
    let cpk = Archive::open(path).map_err(|e| e.to_string())?;
    let ui = stage_loader::open_ui_cpk(path).ok_or("data1.cpk is missing")?;
    let read = |cpk: &Archive, path: &str| cpk.read(path).map_err(|e| format!("{path}: {e}"));
    let table = read(&cpk, SelectTable::PATH)?;
    let table = SelectTable::parse(&table).map_err(|e| e.to_string())?;
    let models = read(&cpk, CHARA_MODEL_PATH)?;
    let names = stage_loader::select_names(&ui);
    let mut seen = HashSet::new();
    let mut all = Vec::new();
    let costumes = table
        .slots
        .iter()
        .flat_map(|slot| (1..).zip(&slot.costumes));
    for (number, c) in costumes {
        if c.is_created() || !cpk.has(&CharaFiles::find(&models, &c.code).bcs) {
            continue;
        }
        if seen.insert(c.code.clone()) {
            let mut fighter = Fighter::new(&c.code, c.costume);
            fighter.preset = c.preset;
            let name = names.character(&c.code, c.costume);
            all.push((fighter, name, names.costume(c, number)));
        }
    }
    // Some costumes are characters of their own, with other combos.
    let mut count: HashMap<String, u32> = HashMap::new();
    for (_, name, _) in &all {
        *count.entry(name.clone()).or_default() += 1;
    }
    let mut all: Vec<_> = all
        .into_iter()
        .map(|(fighter, name, costume)| match count[&name] {
            1 => (fighter, name),
            _ => (fighter, format!("{name}, costume {costume}")),
        })
        .map(|(fighter, name)| Player {
            code: fighter.code.clone(),
            fighter,
            name,
        })
        .collect();
    let owned = stage_loader::owned_dlc(path);
    let catalog = Catalog::load(|path| read(&cpk, path), |path| read(&ui, path), owned)?;
    for race in Race::ALL {
        let gender = if race.is_female() { "female" } else { "male" };
        let fresh = catalog.fresh("Created", race);
        let usual = [fresh.body / BUILDS + 1];
        for &height in if heights.is_empty() { &usual } else { heights } {
            let mut character = fresh.clone();
            character.body = (height - 1) * BUILDS + fresh.body % BUILDS;
            let fighter = Fighter::created(Arc::new(character), 0);
            all.push(Player {
                code: match heights {
                    [] => fighter.code.clone(),
                    _ => format!("{}-{height}", fighter.code),
                },
                name: format!("Created {race:?} ({gender}, height {height})"),
                fighter,
            });
        }
    }
    Ok(all)
}

/// What came of a string.
struct Judged {
    verdict: &'static str,
    delays: Vec<u32>,
    /// How it goes with these delays, where that is not the first attempt.
    end: Option<Branch>,
}

/// The verdict on every string. `roll` starts over with other dice.
fn judge(played: &[Played], start: &Branch, roll: impl Fn(u32) -> Branch + Sync) -> Vec<Judged> {
    let mut judged = Vec::new();
    // Strings that fail, by the part of them up to the first miss.
    let mut failed: Vec<(&[u32], Vec<usize>)> = Vec::new();
    for (i, one) in played.iter().enumerate() {
        let is_late = one.delays.iter().any(|&d| d > 0);
        let verdict = match (one.end.faults().is_empty(), is_late) {
            (true, false) => "ok",
            (true, true) => "timing",
            _ => "FAIL",
        };
        judged.push(Judged {
            verdict,
            delays: one.delays.clone(),
            end: None,
        });
        if verdict == "FAIL" {
            let beginning = &one.presses[..=one.fails_at(&one.end)];
            match failed.iter_mut().find(|(b, _)| *b == beginning) {
                Some((_, strings)) => strings.push(i),
                None => failed.push((beginning, vec![i])),
            }
        }
    }
    let search_one = |i: usize| {
        let one = &played[i];
        let fails_at = one.fails_at(&one.end);
        let found = |verdict, delays| Judged {
            verdict,
            delays,
            end: None,
        };
        let search = |(before, tries): (usize, u32)| {
            let kept = &one.delays[..fails_at.saturating_sub(before)];
            Search::new(&one.presses, kept, tries)
        };
        let mut furthest = Vec::new();
        for how in SEARCHES {
            let mut search = search(how);
            if search.run(start) {
                return found("timing", search.delays);
            }
            if search.furthest.len() > furthest.len() {
                furthest = search.furthest;
            }
        }
        for more in REROLLS {
            let mut search = search(REROLL_SEARCH);
            if search.run(&roll(more)) {
                return found("chance", search.delays);
            }
        }
        one.failed(start, furthest)
    };
    let next = AtomicUsize::new(0);
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..threads().min(failed.len()) {
            scope.spawn(|| {
                while let Some((_, strings)) = failed.get(next.fetch_add(1, Ordering::Relaxed)) {
                    // What no timing and no luck gets through once stops
                    // every other string that begins the same.
                    let mut hopeless: Vec<(&[u32], Vec<u32>)> = Vec::new();
                    for &i in strings {
                        let one = &played[i];
                        let known = hopeless.iter().find(|(b, _)| one.presses.starts_with(b));
                        let way = match known {
                            Some((_, delays)) => one.failed(start, delays.clone()),
                            None => search_one(i),
                        };
                        if known.is_none() && way.verdict == "FAIL" {
                            let at = one.fails_at(way.end.as_ref().unwrap_or(&one.end));
                            hopeless.push((&one.presses[..=at], way.delays[..at].to_vec()));
                        }
                        found.lock().expect("no panic").push((i, way));
                    }
                }
            });
        }
    });
    for (i, way) in found.into_inner().expect("no panic") {
        judged[i] = way;
    }
    judged
}

fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// The lines for one character.
fn sweep(
    loader: &Loader,
    arenas: &[Arena],
    player: &Player,
    distance: f32,
    seeds: &[u32],
    trace: Option<&str>,
) -> Result<String, String> {
    let mut worlds: Vec<_> = arenas.iter().map(|a| a.world.clone()).collect();
    loader.set_up(
        &mut worlds.iter_mut().collect::<Vec<_>>(),
        USER,
        &player.fighter,
    )?;
    let mut lines = String::new();
    for (arena, mut world) in arenas.iter().zip(worlds) {
        for f in &mut world.fighters {
            f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        }
        // The defaults of training mode: the opponent stands, and always
        // recovers from being knocked down.
        world.set_training(TrainingSettings::default());
        let begin = |distance: f32, seed: u32| {
            let mut world = world.clone();
            place(&mut world, distance);
            world.reseed(seed);
            for f in &mut world.fighters {
                f.damage.rng.set_seed(seed.wrapping_mul(0x9e37_79b9) ^ f.id);
            }
            let mut start = Branch::new(world);
            for _ in 0..SETTLE {
                start.tick(0);
            }
            start
        };
        for (&seed, button) in seeds.iter().flat_map(|s| BUTTONS.map(|b| (s, b))) {
            let nearer = NEARER.into_iter().filter(|&d| d < distance);
            let mut starts = [distance]
                .into_iter()
                .chain(nearer)
                .map(|d| (d, begin(d, seed)));
            let Some(usual) = starts.next() else { continue };
            let reaches = |start: &Branch| {
                (start.go_on(button)).is_none_or(|(mut next, _)| next.arrive() && next.is_clean())
            };
            let near = (!reaches(&usual.1)).then(|| starts.find(|(_, start)| reaches(start)));
            let (from, start) = near.flatten().unwrap_or(usual);
            let mut played = Vec::new();
            explore(
                &start,
                &[button],
                &mut Vec::new(),
                &mut Vec::new(),
                &mut played,
            );
            if let Some(wanted) = trace {
                for one in played.iter().filter(|p| p.end.name() == wanted) {
                    let mut start = start.clone();
                    start.trace = Some(Vec::new());
                    let end = play(&start, &one.presses, &one.delays);
                    let ticks = end.and_then(|end| end.trace).unwrap_or_default();
                    println!("{}, {}, {wanted}, from {from} m", player.name, arena.code);
                    println!("{}", ticks.join("\n"));
                }
                continue;
            }
            let judged = judge(&played, &start, |more| begin(from, seed + more));
            for (one, judged) in played.iter().zip(judged) {
                let end = judged.end.as_ref().unwrap_or(&one.end);
                let delays: Vec<_> = judged.delays.iter().map(u32::to_string).collect();
                let row = [
                    player.code.clone(),
                    player.name.clone(),
                    arena.code.clone(),
                    seed.to_string(),
                    one.end.name(),
                    judged.verdict.to_owned(),
                    end.faults().join("; "),
                    delays.join(","),
                    end.counts(),
                    one.refused.join(" "),
                    from.to_string(),
                ];
                lines += &row.join("\t");
                lines.push('\n');
            }
        }
    }
    Ok(lines)
}

pub fn run(mut args: impl Iterator<Item = String>) -> Result<(), Error> {
    env_logger::init();
    let (Some(cpk), Some(out)) = (args.next(), args.next()) else {
        return Err(USAGE.into());
    };
    let (mut only, mut distance, mut seeds, mut part) = (Vec::new(), 3.0, vec![1], (1, 1));
    let mut stages = STAGES.to_owned();
    let mut trace = None;
    let mut heights = Vec::new();
    while let Some(arg) = args.next() {
        let value = args.next().ok_or(USAGE)?;
        match arg.as_str() {
            "--only" => only = value.split(',').map(str::to_owned).collect(),
            "--distance" => distance = value.parse()?,
            "--stages" => stages = value,
            "--heights" => {
                heights = value.split(',').map(str::parse).collect::<Result<_, _>>()?;
                if heights.iter().any(|h| !(1..=HEIGHTS).contains(h)) {
                    return Err(USAGE.into());
                }
            }
            "--trace" => trace = Some(value),
            "--seeds" => seeds = value.split(',').map(str::parse).collect::<Result<_, _>>()?,
            "--part" => {
                let (n, of) = value.split_once('/').ok_or(USAGE)?;
                part = (n.parse::<usize>()?, of.parse::<usize>()?);
            }
            _ => return Err(USAGE.into()),
        }
    }
    let path = Path::new(&cpk);
    let start = std::time::Instant::now();
    let mut who = roster(path, &heights)?;
    who.retain(|p| only.is_empty() || only.contains(&p.code) || only.contains(&p.fighter.code));
    let who: Vec<_> = (0..)
        .zip(who)
        .filter(|(i, _)| i % part.1 == part.0 - 1)
        .map(|(_, f)| f)
        .collect();
    let loader = Loader::open(path)?;
    let arenas = stages.split(',').map(|code| loader.arena(code));
    let arenas = arenas.collect::<Result<Vec<_>, _>>()?;
    eprintln!(
        "{} characters, ready after {:.1?}",
        who.len(),
        start.elapsed()
    );

    let head =
        "code\tname\tstage\tseed\tstring\tverdict\tfaults\tdelays\thits\tnot_answered\tstart\n";
    let mut file = std::fs::File::create(&out)?;
    file.write_all(head.as_bytes())?;
    let file = Mutex::new(file);
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..threads() {
            scope.spawn(|| {
                while let Some(one) = who.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let lines = sweep(&loader, &arenas, one, distance, &seeds, trace.as_deref());
                    let lines = lines.unwrap_or_else(|e| {
                        format!(
                            "{}\t{}\t\t\t\tNOT-PLAYED\t{e}\t\t\t\t\n",
                            one.code, one.name
                        )
                    });
                    let mut file = file.lock().expect("no panic");
                    file.write_all(lines.as_bytes())
                        .expect("the file can be written");
                }
            });
        }
    });
    eprintln!("done after {:.1?}", start.elapsed());
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn strings_have_the_names_that_players_use() {
        assert_eq!(super::name(&['L'; 9]), "9L");
        assert_eq!(
            super::name(&['L', 'L', 'L', 'L', 'L', 'H', 'H', 'H']),
            "5L3H"
        );
        assert_eq!(super::name(&['H', 'L', 'H', 'L', 'H']), "HLHLH");
    }
}

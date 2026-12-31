//! What happens in a quest, in short: who has to be beaten one after the
//! other, and what a quick player gets to see. It comes from playing the
//! quest's scripts without a battle, in which the players win every fight.

use std::collections::BTreeSet;

use toki_formats::quest::{Cast, Command, Script, cast_kind, side};

use crate::quest::{action, condition};

/// More events than any quest has.
const MOST_EVENTS: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// These come into the battle and are beaten.
    Fight(Vec<i32>),
    /// These power up, the last time anybody did once they had at most this
    /// share of their health.
    PowerUp(Vec<i32>, Option<i32>),
    Success,
    UltimateFinish,
}

/// What happens in every case, and then only for some.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outline {
    pub always: Vec<Step>,
    /// Only for players who got there within so many seconds.
    pub in_time: Option<(u32, Vec<Step>)>,
    pub too_late: Vec<Step>,
}

impl Outline {
    pub fn new(scripts: &[Script], casts: &[Cast]) -> Self {
        let mut always = Run::new(scripts, casts, false).steps();
        let mut late = Run::new(scripts, casts, true).steps();
        let limit = time_limits(scripts).min();
        let same = always.iter().zip(&late).take_while(|(a, b)| a == b).count();
        let (early, too_late) = (always.split_off(same), late.split_off(same));
        Self {
            always,
            in_time: limit.map(|t| (t, early)).filter(|(_, s)| !s.is_empty()),
            too_late,
        }
    }

    /// A few lines about it. Some have a number before them.
    pub fn lines(&self, name: impl Fn(i32) -> String) -> Vec<(Option<usize>, String)> {
        let mut words = Words {
            lines: Vec::new(),
            fights: 0,
            last: Vec::new(),
            has_joined: false,
            name: &name,
        };
        words.add(&self.always, None);
        if let Some((seconds, steps)) = &self.in_time {
            let limit = match (seconds / 60, seconds % 60) {
                (1, 0) => "1 minute".to_owned(),
                (minutes, 0) => format!("{minutes} minutes"),
                (minutes, seconds) => format!("{minutes}:{seconds:02}"),
            };
            match self.too_late.is_empty() {
                true => (words.lines).push((None, format!("Over {limit}: quest complete"))),
                false => words.add(&self.too_late, Some(&format!("Over {limit}"))),
            }
            words.add(steps, Some(&format!("Under {limit}")));
        } else if !self.always.contains(&Step::UltimateFinish) {
            words.lines.push((None, "Quest complete".to_owned()));
        }
        words.lines
    }
}

/// What the scripts compare the length of the battle with, in seconds.
fn time_limits(scripts: &[Script]) -> impl Iterator<Item = u32> {
    let events = scripts.iter().flat_map(|s| s.states.values().flatten());
    let limits = events.flat_map(|e| &e.conditions);
    let limits = limits.filter(|c| c.kind == condition::BATTLE_TIME);
    limits.map(|c| c.args.float(1) as u32)
}

struct Words<'a> {
    lines: Vec<(Option<usize>, String)>,
    fights: usize,
    last: Vec<i32>,
    /// Whether the last ones were said to join, and not to be beaten.
    has_joined: bool,
    name: &'a dyn Fn(i32) -> String,
}

impl Words<'_> {
    fn names(&self, casts: &[i32]) -> String {
        let names: Vec<_> = casts.iter().map(|&cast| (self.name)(cast)).collect();
        match names.split_last() {
            Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
            _ => names.concat(),
        }
    }

    fn add(&mut self, steps: &[Step], mut when: Option<&str>) {
        for step in steps {
            match step {
                Step::Fight(casts) => {
                    let names = self.names(casts);
                    self.fights += 1;
                    let when = when.take();
                    self.has_joined = when.is_some();
                    let joins = if casts.len() == 1 { "joins" } else { "join" };
                    let line = match when {
                        Some(when) => format!("{when}: {names} {joins}"),
                        None => format!("Defeat {names}"),
                    };
                    self.lines.push((Some(self.fights), line));
                    self.last.clone_from(casts);
                }
                Step::PowerUp(casts, share) => {
                    let is_all = self.last.iter().all(|cast| casts.contains(cast));
                    let who = match casts.len() {
                        2 if is_all && self.last.len() == 2 => "both power up".to_owned(),
                        1 => format!("{} powers up", self.names(casts)),
                        _ => format!("{} power up", self.names(casts)),
                    };
                    let at = match share {
                        Some(share) => format!("At {share}% health, {who}"),
                        None => format!("Then {who}"),
                    };
                    self.lines.push((None, at));
                }
                Step::UltimateFinish => {
                    let how = match (self.has_joined, self.last.len()) {
                        (true, 2..) => "Defeat them for the Ultimate Finish",
                        _ => "Ultimate Finish",
                    };
                    self.lines.push((None, how.to_owned()));
                }
                // The end says so.
                Step::Success => {}
            }
        }
    }
}

struct Member {
    id: i32,
    is_enemy: bool,
    is_there: bool,
    is_out: bool,
    /// In percent.
    health: i32,
}

/// The quest while its scripts run. Nothing takes time but the fights.
struct Run<'a> {
    scripts: &'a [Script],
    /// The state of each script, and the events that ran.
    states: Vec<i16>,
    done: BTreeSet<(usize, i16, i16)>,
    members: Vec<Member>,
    flags: BTreeSet<i32>,
    talks: BTreeSet<i32>,
    is_late: bool,
    /// Whether the events that wait a little come now.
    waits: bool,
    /// Whether nothing else happened since the last fight.
    is_settled: bool,
    is_over: bool,
    share: Option<i32>,
    steps: Vec<Step>,
}

impl<'a> Run<'a> {
    fn new(scripts: &'a [Script], casts: &[Cast], is_late: bool) -> Self {
        let members = casts.iter().map(|cast| Member {
            id: cast.id,
            is_enemy: cast.kind != cast_kind::PLAYER && cast.side == side::ENEMIES,
            is_there: cast.is_on,
            is_out: false,
            health: 100,
        });
        Self {
            scripts,
            states: vec![0; scripts.len()],
            done: BTreeSet::new(),
            members: members.collect(),
            flags: BTreeSet::new(),
            talks: BTreeSet::new(),
            is_late,
            waits: false,
            is_settled: true,
            is_over: false,
            share: None,
            steps: Vec::new(),
        }
    }

    fn steps(mut self) -> Vec<Step> {
        let first = self.members.iter().filter(|m| m.is_enemy && m.is_there);
        self.enter(first.map(|m| m.id).collect());
        for _ in 0..MOST_EVENTS {
            // Each script has its turn, as in every tick of a quest.
            let mut did = false;
            for script in 0..self.scripts.len() {
                did |= self.run_event(script);
            }
            if self.is_over {
                break;
            }
            if did {
                self.waits = false;
            } else if !self.is_settled {
                self.is_settled = true;
            } else if !self.waits {
                self.waits = true;
            } else if !self.fight() {
                break;
            }
        }
        self.steps
    }

    fn enter(&mut self, casts: Vec<i32>) {
        let is_fighting = (self.members.iter()).any(|m| m.is_enemy && m.is_there && !m.is_out);
        let mut enemies = Vec::new();
        for member in &mut self.members {
            if casts.contains(&member.id) {
                (member.is_there, member.is_out, member.health) = (true, false, 100);
                if member.is_enemy {
                    enemies.push(member.id);
                }
            }
        }
        self.share = None;
        match self.steps.last_mut() {
            _ if enemies.is_empty() => {}
            // All who are there at once are one fight.
            Some(Step::Fight(others)) if is_fighting => others.extend(enemies),
            _ => self.steps.push(Step::Fight(enemies)),
        }
    }

    /// The enemies lose the next share of their health that a script asks for,
    /// or all of it. Says whether there was one.
    fn fight(&mut self) -> bool {
        let there = |m: &&mut Member| m.is_enemy && m.is_there && !m.is_out;
        let Some(now) = self
            .members
            .iter_mut()
            .filter(there)
            .map(|m| m.health)
            .max()
        else {
            return false;
        };
        let events = (self.scripts.iter()).flat_map(|s| s.states.values().flatten());
        let shares = events.flat_map(|e| &e.conditions);
        let shares = shares.filter(|c| c.kind == condition::HEALTH);
        let shares = shares.map(|c| c.args.float(2) as i32);
        let next = shares.filter(|share| (1..now).contains(share)).max();
        for member in self.members.iter_mut().filter(there) {
            member.health = next.unwrap_or(0);
            member.is_out = next.is_none();
        }
        self.share = next;
        self.waits = false;
        self.is_settled = false;
        true
    }

    fn holds(&self, command: &Command) -> bool {
        let args = &command.args;
        let cast = |i| self.members.iter().find(|m| m.id == args.int(i));
        match command.kind {
            condition::NEVER => false,
            condition::EVENT_RAN => {
                let event = (args.int(0) as usize, args.int(1) as i16, args.int(2) as i16);
                self.done.contains(&event)
            }
            condition::CAST_DOWN => cast(0).is_some_and(|m| m.is_out),
            // Some only ask a while after the end of a fight.
            condition::CAST_OUT => {
                cast(0).is_some_and(|m| m.is_out) && (args.int(1) == 0 || self.is_settled)
            }
            condition::CAST_NOT_OUT => cast(0).is_some_and(|m| !m.is_out),
            condition::EVENT_TIME => self.waits,
            condition::BATTLE_TIME => (args.int(0) == 0) == self.is_late,
            condition::HEALTH => cast(1).is_some_and(|m| match args.int(0) {
                0 => m.health >= args.float(2) as i32,
                _ => m.health <= args.float(2) as i32,
            }),
            condition::FLAG => self.flags.contains(&args.int(0)) == (args.int(1) != 0),
            condition::TALK_OVER => self.talks.contains(&args.int(0)),
            condition::DEFEATS => {
                self.members
                    .iter()
                    .filter(|m| m.is_enemy && m.is_out)
                    .count() as i32
                    >= args.int(0)
            }
            _ => true,
        }
    }

    /// The first event whose conditions hold. Says whether there was one.
    fn run_event(&mut self, script: usize) -> bool {
        let state = self.states[script];
        let Some(events) = self.scripts[script].states.get(&state) else {
            return false;
        };
        let next = events.iter().find(|event| {
            !self.done.contains(&(script, state, event.id))
                && event.conditions.iter().all(|c| self.holds(c))
        });
        let Some(event) = next else {
            return false;
        };
        self.done.insert((script, state, event.id));
        for command in &event.actions {
            self.act(script, command);
        }
        true
    }

    fn act(&mut self, script: usize, command: &Command) {
        let args = &command.args;
        let casts = |count| (0..count).map(|i| args.int(i)).collect::<Vec<_>>();
        match command.kind {
            action::END => self.is_over = true,
            action::CHANGE_STATE => self.states[script] = args.int(0) as i16,
            action::TALK => _ = self.talks.insert(args.int(0)),
            action::TITLE => match args.int(0) {
                0 => self.steps.push(Step::Success),
                1 => self.steps.push(Step::UltimateFinish),
                _ => {}
            },
            action::SET_FLAG => {
                match args.int(1) {
                    0 => self.flags.remove(&args.int(0)),
                    _ => self.flags.insert(args.int(0)),
                };
            }
            action::JOIN_ONE | action::JOIN_TWO | action::JOIN_THREE => {
                let count = match command.kind {
                    action::JOIN_ONE => 1,
                    action::JOIN_THREE => 3,
                    _ => 2,
                };
                self.enter(casts(count));
                self.talks.insert(args.int(count + 1));
            }
            action::LEAVE => {
                let mut members = self.members.iter_mut();
                if let Some(member) = members.find(|m| m.id == args.int(0)) {
                    member.is_there = false;
                }
                self.talks.insert(args.int(2));
            }
            action::POWER_UP => match self.steps.last_mut() {
                Some(Step::PowerUp(others, share)) if *share == self.share => {
                    others.extend(casts(1));
                }
                _ => (self.steps).push(Step::PowerUp(casts(1), self.share)),
            },
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::quest::{Args, Event};

    use super::*;

    type Commands<'a> = &'a [(i16, &'a [i32])];

    fn script(events: &[(i16, Commands, Commands)]) -> Script {
        let mut script = Script::default();
        for (state, conditions, actions) in events {
            let list = |commands: Commands| {
                let commands = commands.iter().map(|(kind, args)| Command {
                    kind: *kind,
                    args: Args(args.iter().map(|v| *v as u32).collect()),
                });
                commands.collect()
            };
            let events = script.states.entry(*state).or_default();
            events.push(Event {
                id: events.len() as i16,
                conditions: list(conditions),
                actions: list(actions),
            });
        }
        script
    }

    fn cast(id: i32, is_on: bool) -> Cast {
        Cast {
            id,
            stage: 0,
            is_on,
            kind: cast_kind::CPU,
            side: side::ENEMIES,
            character: id,
            leaves_after: 0,
        }
    }

    fn lines(scripts: &[Script]) -> Vec<(Option<usize>, String)> {
        let casts = [cast(3, true), cast(4, true), cast(6, false), cast(8, false)];
        Outline::new(scripts, &casts).lines(|id| format!("C{id}"))
    }

    #[test]
    fn a_quick_player_sees_more() {
        let limit = 300.0f32.to_bits() as i32;
        let half = 50.0f32.to_bits() as i32;
        let script = script(&[
            (0, &[(3, &[3, 1]), (3, &[4, 1])], &[(33, &[0]), (23, &[1])]),
            (1, &[(8, &[0, limit])], &[(19, &[])]),
            (1, &[(8, &[1, limit])], &[(44, &[8, 6, 4, 1])]),
            (
                1,
                &[(27, &[1]), (9, &[1, 8, half])],
                &[(49, &[8, 0]), (49, &[6, 0])],
            ),
            (1, &[(3, &[6, 1]), (3, &[8, 1])], &[(33, &[1]), (19, &[])]),
        ]);
        let wanted = [
            (Some(1), "Defeat C3 and C4"),
            (None, "Over 5 minutes: quest complete"),
            (Some(2), "Under 5 minutes: C6 and C8 join"),
            (None, "At 50% health, both power up"),
            (None, "Defeat them for the Ultimate Finish"),
        ];
        assert_eq!(lines(&[script]), wanted.map(|(n, l)| (n, l.to_owned())));
    }

    #[test]
    fn a_quest_can_be_a_single_fight() {
        let end = script(&[(0, &[(28, &[2, 2])], &[(33, &[0]), (19, &[])])]);
        let wanted = [(Some(1), "Defeat C3 and C4"), (None, "Quest complete")];
        assert_eq!(lines(&[end]), wanted.map(|(n, l)| (n, l.to_owned())));
        // Nor does it hang without an end.
        assert_eq!(lines(&[Script::default()]).len(), 2);
    }
}

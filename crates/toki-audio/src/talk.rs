//! What fighters say before and after a fight (`Battle::SpecialEventVoice`).
//!
//! Every machine picks the lines by itself: before the fight and after it, the
//! player at this machine speaks and the opponent answers. So the lines can
//! differ between two players, as in the game.

use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

use toki_formats::event_voice::{EventVoiceFile, LineBank, Occasion, Talk, Who};
use toki_sim::demo::{Demo, INTRO_LEAD, Step};
use toki_sim::{BattleWorld, Fighter, Verdict};

use crate::bank::Bank;
use crate::mixer::{Handle, Player};
use crate::plan::BattleBanks;

/// The source of these sounds is no fighter.
const NOBODY: u32 = u32::MAX;
/// A step that began longer ago, in ticks, was jumped into.
const LATE: u16 = 16;
/// The cry after a KO comes this many ticks into the slow motion, measured in
/// a recording. Stand-in: what the game waits for is not known. Online there is
/// no slow motion, but the fighters have moved for as long.
const CRY: u16 = 35;
const ONLINE_CRY: u16 = 16;

/// The lines of the fighters of a battle.
#[derive(Debug, Clone, Default)]
pub struct Talks {
    pub lines: EventVoiceFile,
    /// By [`Fighter::id`].
    pub fighters: HashMap<u32, Who>,
    /// [`toki_formats::sound_files::dialogue_banks`]
    pub dialogue: [Option<Arc<Bank>>; 2],
}

impl Talks {
    fn dialogue(&self, cue: u32) -> Option<(Arc<Bank>, u32)> {
        let [first, more] = &self.dialogue;
        let first = first.as_ref()?;
        match cue.checked_sub(first.sheet.cues.len() as u32) {
            None => Some((first.clone(), cue)),
            Some(cue) => Some((more.clone()?, cue)),
        }
    }
}

/// What casts say in a quest.
#[derive(Debug, Clone, Default)]
pub struct QuestVoices {
    pub bank: Option<Arc<Bank>>,
    /// The cue of each line of each conversation.
    pub cues: Vec<Vec<Option<u32>>>,
    /// How many ticks each takes in the language that takes longer, so that
    /// everybody in an online quest waits for the same time.
    pub ticks: Vec<Vec<u32>>,
}

/// Says the lines of a quest. The battle itself knows when each begins.
#[derive(Debug, Default)]
pub(crate) struct QuestTalker {
    /// The conversation and the line that were said last.
    last: Option<(usize, usize)>,
    speaks: Option<Handle>,
}

impl QuestTalker {
    /// The battle jumps to another moment.
    pub fn stop(&mut self) {
        self.last = None;
        if let Some(line) = self.speaks.take() {
            line.stop(0.0);
        }
    }

    pub fn note_tick(&mut self, world: &BattleWorld, voices: &QuestVoices, player: &Player) {
        let spoken = world.quest.as_ref().and_then(|q| q.spoken_line());
        let now = spoken.map(|s| (s.talk, s.line));
        if now == self.last {
            return;
        }
        self.stop();
        self.last = now;
        let Some((spoken, bank)) = spoken.zip(voices.bank.as_ref()) else {
            return;
        };
        let cue = (voices.cues.get(spoken.talk)).and_then(|talk| talk.get(spoken.line));
        if let Some(cue) = cue.copied().flatten()
            && spoken.ticks < u32::from(LATE)
        {
            self.speaks = Some(player.play(bank, cue, None, NOBODY));
        }
    }
}

/// Whose mouth moves with a line ([`Fighter::id`]), and which line of the
/// fighter's lip file it follows.
pub(crate) type Mouth = (u32, u32);

/// A line that waits for its turn.
#[derive(Debug)]
struct Waiting {
    bank: Arc<Bank>,
    cue: u32,
    delay: u32,
    mouth: Option<Mouth>,
}

#[derive(Debug, Default)]
struct Running {
    lines: VecDeque<Waiting>,
    speaks: Option<Handle>,
}

impl Running {
    /// Goes on by a tick. Says whether there is more to come. A mouth that
    /// starts to move goes to `mouths`.
    fn advance(&mut self, player: &Player, mouths: &mut Vec<Mouth>) -> bool {
        if self.speaks.as_ref().is_some_and(|line| !line.is_over()) {
            return true;
        }
        self.speaks = None;
        match self.lines.front_mut() {
            None => return false,
            Some(line) if line.delay > 0 => line.delay -= 1,
            Some(_) => {
                let line = self.lines.pop_front();
                mouths.extend(line.as_ref().and_then(|l| l.mouth));
                self.speaks = line.map(|l| player.play(&l.bank, l.cue, None, NOBODY));
            }
        }
        true
    }
}

/// Starts the lines when it is time.
#[derive(Debug)]
pub(crate) struct Talker {
    running: Vec<Running>,
    /// The step of the last tick.
    step: Option<Step>,
    has_cried: bool,
    random: u32,
}

impl Default for Talker {
    fn default() -> Self {
        Self {
            running: Vec::new(),
            step: None,
            has_cried: false,
            // Another one each time the game runs.
            random: RandomState::new().hash_one(0) as u32 | 1,
        }
    }
}

impl Talker {
    /// The battle jumps to another moment.
    pub fn stop(&mut self) {
        for line in self.running.drain(..).filter_map(|r| r.speaks) {
            line.stop(0.0);
        }
        self.step = None;
        self.has_cried = false;
    }

    /// Takes in a tick that was not seen before. Returns the mouths that
    /// start to move.
    pub fn note_tick(
        &mut self,
        world: &BattleWorld,
        listener: usize,
        banks: &BattleBanks,
        player: &Player,
    ) -> Vec<Mouth> {
        let mut mouths = Vec::new();
        let (Some(demo), Some(talks)) = (&world.demo, &banks.talks) else {
            return mouths;
        };
        let last = self.step.replace(demo.step());
        let begins = last != Some(demo.step()) && demo.frame() < LATE;
        let own = world.fighters.get(listener);
        match demo.step() {
            Step::Entrance if begins => {
                self.begin(own, Occasion::Entrance, INTRO_LEAD, world, banks, talks);
                self.has_cried = false;
            }
            Step::Result if begins => {
                let occasion = own.and_then(|own| match demo.verdict(own.team) {
                    Verdict::Won => Some(Occasion::Won),
                    Verdict::Lost => Some(Occasion::Lost),
                    Verdict::Draw => None,
                });
                if let Some(occasion) = occasion {
                    self.begin(own, occasion, 0, world, banks, talks);
                }
            }
            _ if is_time_to_cry(demo) && !std::mem::replace(&mut self.has_cried, true) => {
                for fighter in world.fighters.iter().filter(|f| f.stats.ko) {
                    self.begin(Some(fighter), Occasion::Ko, 0, world, banks, talks);
                }
            }
            _ => {}
        }
        self.running.retain_mut(|r| r.advance(player, &mut mouths));
        mouths
    }

    /// Picks something to say. `gone` ticks of the wait are over.
    fn begin(
        &mut self,
        speaker: Option<&Fighter>,
        occasion: Occasion,
        gone: u32,
        world: &BattleWorld,
        banks: &BattleBanks,
        talks: &Talks,
    ) {
        let Some(speaker) = speaker else {
            return;
        };
        let Some(who) = talks.fighters.get(&speaker.id) else {
            return;
        };
        let opponents = world.fighters.iter().filter(|f| f.team != speaker.team);
        let opponents: Vec<u32> = opponents.map(|f| f.id).collect();
        let to = |id: &u32| match talks.fighters.get(id) {
            Some(other) => talks.lines.to_opponent(*who, *other, occasion),
            None => &[],
        };
        // Lines for one of the opponents come before those for anyone.
        let known: Vec<u32> = (opponents.iter().copied())
            .filter(|id| !to(id).is_empty())
            .collect();
        let (opponent, choice): (Option<u32>, &[Talk]) = match self.pick(&known) {
            Some(id) => (Some(*id), to(id)),
            None => (
                self.pick(&opponents).copied(),
                talks.lines.to_anyone(*who, occasion),
            ),
        };
        let Some(talk) = self.pick(choice) else {
            return;
        };
        let voice = |id: Option<u32>| banks.fighters.get(&id?)?.voice.clone();
        let mut lines = VecDeque::new();
        for line in &talk.lines {
            let mut pair = [Some(speaker.id), opponent];
            if line.by_opponent {
                pair.reverse();
            }
            let found = match line.bank {
                LineBank::Own => voice(pair[0]).map(|bank| (bank, line.cue)),
                LineBank::Other => voice(pair[1]).map(|bank| (bank, line.cue)),
                LineBank::Dialogue => talks.dialogue(line.cue),
            };
            if let Some((bank, cue)) = found {
                let gone = if lines.is_empty() { gone } else { 0 };
                lines.push_back(Waiting {
                    bank,
                    cue,
                    mouth: pair[0].zip(line.mouth),
                    delay: line.delay.saturating_sub(gone),
                });
            }
        }
        self.running.push(Running {
            lines,
            speaks: None,
        });
    }

    fn pick<'a, T>(&mut self, all: &'a [T]) -> Option<&'a T> {
        let random = &mut self.random;
        *random ^= *random << 13;
        *random ^= *random >> 17;
        *random ^= *random << 5;
        all.get((*random >> 8) as usize % all.len().max(1))
    }
}

fn is_time_to_cry(demo: &Demo) -> bool {
    match demo.step() {
        Step::Ko => demo.frame() >= ONLINE_CRY,
        step => step == Step::KoSlow && demo.frame() >= CRY,
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::acb::TrackStep;
    use toki_formats::event_voice::sample;
    use toki_formats::lips::{LipFile, LipKey, LipLine};
    use toki_sim::Ending;

    use super::*;
    use crate::battle::BattleSound;
    use crate::mixer::tests::{bank, cue};
    use crate::mixer::{Mixer, mixer};
    use crate::mob_sound::FighterBanks;

    /// Samples of a tick, left and right.
    const TICK: usize = 48_000 / 60 * 2;

    /// Line 1 opens the mouth at once, for 40 frames.
    fn lips() -> LipFile {
        let line = LipLine {
            frames: 40,
            keys: vec![LipKey {
                frame: 1,
                mouth: 3,
                expression: 0,
            }],
        };
        LipFile {
            lines: vec![LipLine::default(), line],
        }
    }

    fn battle(ending: Ending) -> (BattleWorld, BattleSound, Mixer) {
        const NONE: i32 = -1;
        let mut world = BattleWorld::new_training_arena();
        world.begin_demo(ending);
        let ids = [world.fighters[0].id, world.fighters[1].id];
        let anyone = (NONE, NONE);
        let file = sample(&[
            // Cue 3 is the first of the second bank.
            (
                (7, 0),
                false,
                (8, NONE),
                Occasion::Entrance,
                [45, 1, 2, 30, 3, 2, 0, 1, 1],
            ),
            (
                (8, NONE),
                false,
                anyone,
                Occasion::Ko,
                [0, 0, 0, 0, NONE, 0, 0, 0, NONE],
            ),
        ]);
        let voice = |name| {
            bank(
                name,
                (0..3).map(|i| cue(i, vec![TrackStep::Play(0)])).collect(),
            )
        };
        let talks = Talks {
            lines: EventVoiceFile::parse(&file).unwrap(),
            fighters: [(ids[0], (7, 0)), (ids[1], (8, 0))].into(),
            dialogue: ["ALL", "ADD"].map(|name| Some(voice(name))),
        };
        let fighter = FighterBanks {
            voice: Some(voice("VOICE")),
            lips: Some(Arc::new(lips())),
            ..Default::default()
        };
        let (player, mixer) = mixer(48_000);
        let mut sound = BattleSound::new(player);
        sound.begin(BattleBanks {
            talks: Some(Arc::new(talks)),
            fighters: ids.map(|id| (id, fighter.clone())).into(),
            ..Default::default()
        });
        (world, sound, mixer)
    }

    /// Runs ticks and says at which of them lines began, from 1.
    fn starts(
        world: &mut BattleWorld,
        sound: &mut BattleSound,
        mixer: &mut Mixer,
        listener: usize,
        ticks: usize,
    ) -> Vec<usize> {
        let mut starts = Vec::new();
        for tick in 1..=ticks {
            let before = mixer.playing();
            let last = world.tick;
            world.step(&[]);
            if world.tick != last {
                sound.note_tick(world, listener, false);
            }
            // A tick that runs again says nothing twice.
            sound.note_tick(world, listener, false);
            mixer.render(&mut vec![0.0; TICK]);
            if mixer.playing() > before {
                starts.push(tick);
            }
        }
        starts
    }

    #[test]
    fn one_speaks_before_the_fight_and_the_other_answers() {
        let (mut world, mut sound, mut mixer) = battle(Ending::Full);
        let heard = starts(&mut world, &mut sound, &mut mixer, 0, 200);
        assert_eq!(heard.len(), 2, "{heard:?}");
        assert_eq!(heard[0], 16);
        // The tone lasts about a second.
        assert!((105..115).contains(&heard[1]), "{heard:?}");

        // The other player has nothing to say to this one.
        let (mut world, mut sound, mut mixer) = battle(Ending::Full);
        let heard = starts(&mut world, &mut sound, &mut mixer, 1, 200);
        assert!(heard.is_empty(), "{heard:?}");
    }

    #[test]
    fn only_the_fighters_own_line_moves_a_mouth() {
        let (mut world, mut sound, mut mixer) = battle(Ending::Full);
        let speaker = world.fighters[0].id;
        let mut speaking = Vec::new();
        for tick in 1..=200 {
            starts(&mut world, &mut sound, &mut mixer, 0, 1);
            let mouths = sound.mouths();
            assert!(mouths.keys().all(|id| *id == speaker));
            if let Some(mix) = mouths.get(&speaker) {
                assert!(mix.iter().all(|(clip, _)| [0, 3].contains(clip)));
                speaking.push(tick);
            }
        }
        // The line starts at tick 16 and lasts 40, and the mouth takes 14 to
        // close.
        assert_eq!(speaking.first(), Some(&17));
        assert_eq!(speaking.len(), 54, "{speaking:?}");
    }

    #[test]
    fn a_restart_begins_with_the_same_occasion() {
        let (mut world, mut sound, mut mixer) = battle(Ending::Full);
        let first = world.clone();
        starts(&mut world, &mut sound, &mut mixer, 0, 30);
        assert_eq!(mixer.playing(), 1);
        world = first;
        sound.jump();
        mixer.render(&mut vec![0.0; TICK]);
        assert_eq!(mixer.playing(), 0);
        let heard = starts(&mut world, &mut sound, &mut mixer, 0, 30);
        assert_eq!(heard, [16]);
    }

    #[test]
    fn a_quest_says_each_line_once() {
        use toki_sim::quest::{LINE_CLOSES, QuestPlan};

        let cues = (0..2).map(|i| cue(i, vec![TrackStep::Play(0)]));
        let voices = QuestVoices {
            bank: Some(bank("QUEST", cues.collect())),
            cues: vec![vec![Some(0), None, Some(1)]],
            ..Default::default()
        };
        let say = toki_formats::quest::Script {
            states: [(0, vec![say_first_talk()])].into(),
        };
        let mut world = BattleWorld::new_training_arena();
        world.begin_quest(Arc::new(QuestPlan {
            scripts: vec![say],
            talks: vec![vec![100, 20, 100]],
            ..Default::default()
        }));
        let (player, mut mixer) = mixer(48_000);
        let mut sound = BattleSound::new(player);
        sound.begin(BattleBanks {
            quest: Some(Arc::new(voices)),
            ..Default::default()
        });
        let heard = starts(&mut world, &mut sound, &mut mixer, 0, 400);
        assert_eq!(heard.len(), 2, "{heard:?}");
        let between = 100 + 20 + 2 * LINE_CLOSES;
        assert_eq!(heard[1] - heard[0], between as usize);
    }

    fn say_first_talk() -> toki_formats::quest::Event {
        use toki_formats::quest::{Args, Command, Event};

        let command = |kind, args: &[u32]| Command {
            kind,
            args: Args(args.to_vec()),
        };
        Event {
            id: 0,
            conditions: vec![command(1, &[])],
            actions: vec![command(26, &[0, 100, 24])],
        }
    }

    #[test]
    fn whoever_is_out_cries_once() {
        for ending in [Ending::Full, Ending::Online] {
            let (mut world, mut sound, mut mixer) = battle(ending);
            while world.is_in_intro() {
                world.step(&[]);
            }
            world.step(&[]);
            world.fighters[1].health = 0.0;
            world.fighters[1].stats.ko = true;
            let heard = starts(&mut world, &mut sound, &mut mixer, 0, 300);
            assert_eq!(heard.len(), 1, "{ending:?}: {heard:?}");
        }
    }
}

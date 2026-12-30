//! The files of a quest, in `data/quest/<kind>/`:
//!
//! - `<kind>_data.qxd`: every quest of the kind and the characters in them
//! - `<name>/<name>.qml`: who takes part ("casts"), on which side and where
//! - `<name>/<name>.qsl`: the places on each stage
//! - `<name>/<script>.qed`: scripts of states, conditions and actions
//! - `<name>/<name>.qbt`: conversations
//!
//! Layouts from the decomp (`Game::Quest`), checked on the files of all
//! parallel quests. Fields whose meaning is not known are left out.

use std::collections::BTreeMap;

use crate::Result;
use crate::bin_util::*;
use crate::chara_stats::{CharaStats, HitRates};

/// The folder of the parallel quests. The story is in `tpq`.
pub const PARALLEL: &str = "tmq";

/// Stats of the enemies in quests, laid out like
/// [`crate::chara_stats::LEVEL_PARAM_PATH`].
pub const QUEST_LEVEL_PARAM_PATH: &str = "data/system/quest_level_parameter.lcp";

pub fn table_path(kind: &str) -> String {
    format!("data/quest/{kind}/{kind}_data.qxd")
}

/// Path of a quest's file. The scripts have names of their own.
pub fn file_path(kind: &str, quest: &str, file: &str, extension: &str) -> String {
    let (quest, file) = (quest.to_lowercase(), file.to_lowercase());
    format!("data/quest/{kind}/{quest}/{file}.{extension}")
}

/// What the files with the texts and voices of an episode are named after. The
/// names are from `QuestFiles.cpp` in the decomp.
pub fn episode_name(episode: i32) -> String {
    const FIRST_DLC: i32 = 19;
    match episode {
        0 => "athor".to_owned(),
        99 => "cep99".to_owned(),
        FIRST_DLC.. => format!("cep{:02}", episode - FIRST_DLC),
        _ => format!("ep{episode:02}"),
    }
}

/// The texts of an episode's quests in English, and which cue each has. Both
/// are in `data1.cpk`.
pub fn text_paths(episode: i32) -> [String; 2] {
    ["en", "voice"].map(|part| format!("data/msg/qe_{}_{part}.msg", episode_name(episode)))
}

/// The start of each entry of a table whose count and offset are at `header`.
fn table(d: &[u8], header: usize, size: usize) -> Result<impl Iterator<Item = usize> + use<>> {
    let (count, start) = (u32_at(d, header)? as usize, u32_at(d, header + 4)? as usize);
    check(d, start, count.saturating_mul(size))?;
    Ok((0..count).map(move |i| start + i * size))
}

fn names(d: &[u8], header: usize) -> Result<Vec<String>> {
    const SIZE: usize = 0x20;
    let starts = table(d, header, SIZE)?;
    starts.map(|at| fixed_str_at(d, at, SIZE)).collect()
}

/// `_data.qxd`.
#[derive(Debug, Clone, Default)]
pub struct QuestTable {
    pub quests: Vec<QuestRecord>,
    pub characters: BTreeMap<i32, QuestCharacter>,
}

/// A quest. Its place in the table is not the number that the game shows.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestRecord {
    /// Such as `TMQ_0101`.
    pub name: String,
    pub id: i32,
    /// The texts are in `data/msg/qe_ep<episode>_<language>.msg`.
    pub episode: i32,
    /// Title, success, failure, outline, hint and ultimate finish.
    pub texts: Vec<String>,
    pub win: Vec<EndRule>,
    pub lose: Vec<EndRule>,
    /// In seconds.
    pub time_limit: u16,
    /// From 0: one less than the stars in the list.
    pub difficulty: i16,
    pub stage: i32,
    pub scripts: Vec<String>,
    /// How many computers of a team fight the same target. The others hang
    /// back, unless it aims at them (0x140812dc1, 0x14007e81a).
    pub attackers: i16,
    /// Points for each rank from D to Z.
    pub ranks: [i16; 6],
    /// The numbers and costumes of the enemies in the list.
    pub enemies: Vec<(i16, i16)>,
}

/// One way for the quest to end. The game asks all of them every tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndRule {
    pub kind: i16,
    /// How a time or health is compared.
    pub compare: i16,
    pub cast: i32,
}

/// A character as it is in quests. `None` stands for the usual value.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestCharacter {
    pub id: i32,
    pub code: String,
    pub costume: i32,
    pub level: i32,
    pub stats: QuestStats,
    /// Which rules the CPU plays by (`data/battle/ai_table.ait`).
    pub ai: i32,
    /// Four supers, two ultimates, evasive, blast and awoken, each counted from
    /// the first of its category.
    pub skills: [Option<i16>; 9],
    /// The number of its Super Soul (GUESS: `EventMobSpec` hands it on like the
    /// one of a player, and the numbers fit). Few have one.
    pub super_soul: Option<u16>,
    /// Beating it earns the bonus "Defeated a strong enemy" (bit 0x20 of
    /// `+0x0c`, looked at in 0x14023bf02).
    pub is_strong: bool,
}

/// These take the place of the value for the character's level
/// (`EventMobSpec::ApplyStats`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct QuestStats {
    pub health: Option<f32>,
    pub scale: Option<f32>,
    pub ki: Option<f32>,
    pub stamina: Option<f32>,
    /// Basic attacks, basic ki blasts, strike and ki blast supers.
    pub attack: [Option<f32>; 4],
    /// How much of each kind of damage gets through.
    pub damage_taken: [Option<f32>; 4],
    pub stamina_attack: Option<f32>,
    pub stamina_damage_taken: Option<f32>,
    pub move_speed: Option<f32>,
    pub boost_speed: Option<f32>,
}

impl QuestStats {
    pub fn apply(&self, stats: &mut CharaStats) {
        let put = |value: Option<f32>, stat: &mut f32| *stat = value.unwrap_or(*stat);
        let all = |values: [Option<f32>; 4], rates: &mut HitRates| {
            put(values[0], &mut rates.basic_melee);
            put(values[1], &mut rates.basic_ki_blast);
            put(values[2], &mut rates.strike_super);
            put(values[3], &mut rates.ki_blast_super);
        };
        put(self.health, &mut stats.health);
        put(self.ki, &mut stats.ki);
        put(self.stamina, &mut stats.stamina);
        all(self.attack, &mut stats.attack);
        all(self.damage_taken, &mut stats.defence);
        put(self.stamina_attack, &mut stats.stamina_attack);
        put(self.stamina_damage_taken, &mut stats.stamina_defence);
        put(self.move_speed, &mut stats.air_speed);
        put(self.boost_speed, &mut stats.boost_speed);
    }
}

impl QuestTable {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#QXD")?;
        let mut characters = BTreeMap::new();
        for header in [0x10, 0x18] {
            for at in table(d, header, 0x84)? {
                let character = QuestCharacter::parse(d, at)?;
                characters.insert(character.id, character);
            }
        }
        Ok(Self {
            quests: table(d, 0x08, 0x124)?
                .map(|at| QuestRecord::parse(d, at))
                .collect::<Result<_>>()?,
            characters,
        })
    }

    pub fn quest(&self, name: &str) -> Option<&QuestRecord> {
        (self.quests.iter()).find(|q| q.name.eq_ignore_ascii_case(name))
    }
}

impl QuestRecord {
    fn parse(d: &[u8], at: usize) -> Result<Self> {
        let rules = |header: usize| -> Result<Vec<EndRule>> {
            let rule = |at: usize| {
                Ok(EndRule {
                    kind: i16_at(d, at)?,
                    compare: i16_at(d, at + 2)?,
                    cast: i32_at(d, at + 4)?,
                })
            };
            table(d, at + header, 0x20)?.map(rule).collect()
        };
        let mut ranks = [0; 6];
        for (i, rank) in ranks.iter_mut().enumerate() {
            *rank = i16_at(d, at + 0xF0 + i * 2)?;
        }
        let mut enemies = Vec::new();
        for enemy in (0..6).map(|i| at + 0xCC + i * 6) {
            let number = i16_at(d, enemy)?;
            if number >= 0 {
                enemies.push((number, i16_at(d, enemy + 2)?));
            }
        }
        Ok(Self {
            name: fixed_str_at(d, at, 0x10)?,
            id: i32_at(d, at + 0x10)?,
            episode: i32_at(d, at + 0x14)?,
            texts: names(d, at + 0x20)?,
            win: rules(0x58)?,
            lose: rules(0x60)?,
            time_limit: u16_at(d, at + 0x68)?,
            difficulty: i16_at(d, at + 0x6A)?,
            stage: i32_at(d, at + 0x74)?,
            scripts: names(d, at + 0x78)?,
            attackers: i16_at(d, at + 0xC8)?,
            ranks,
            enemies,
        })
    }
}

impl QuestCharacter {
    fn parse(d: &[u8], at: usize) -> Result<Self> {
        let floats: [f32; 15] = f32s_at(d, at + 0x14)?;
        let stat = |i: usize| Some(floats[i]).filter(|v| *v > 0.0);
        let four = |i: usize| std::array::from_fn(|n| stat(i + n));
        let mut skills = [None; 9];
        for (i, skill) in skills.iter_mut().enumerate() {
            *skill = Some(i16_at(d, at + 0x5C + i * 2)?).filter(|id| *id >= 0);
        }
        Ok(Self {
            id: i32_at(d, at)?,
            code: fixed_str_at(d, at + 0x04, 4)?,
            costume: i32_at(d, at + 0x08)?,
            level: i32_at(d, at + 0x10)?,
            stats: QuestStats {
                health: stat(0),
                scale: stat(1),
                ki: stat(2),
                stamina: stat(3),
                attack: four(4),
                damage_taken: four(8),
                stamina_attack: stat(12),
                stamina_damage_taken: stat(13),
                move_speed: stat(14),
                boost_speed: Some(f32_at(d, at + 0x50)?).filter(|v| *v > 0.0),
            },
            ai: i32_at(d, at + 0x58)?,
            skills,
            super_soul: u16::try_from(i16_at(d, at + 0x7E)?).ok(),
            is_strong: u32_at(d, at + 0x0C)? & 0x20 != 0,
        })
    }
}

/// What a cast is, the first value of [`Cast::kind`].
pub mod cast_kind {
    pub const PLAYER: i32 = 0;
    pub const BYSTANDER: i32 = 1;
    pub const CPU: i32 = 2;
}

/// The sides of [`Cast::side`]. 0 takes no side.
pub mod side {
    pub const ALLIES: i32 = 1;
    pub const ENEMIES: i32 = 2;
}

/// Someone in a quest, from `.qml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cast {
    /// The number by which scripts name it.
    pub id: i32,
    pub stage: i32,
    /// Fights from the start. The others wait for a script.
    pub is_on: bool,
    pub kind: i32,
    pub side: i32,
    /// Key in [`QuestTable::characters`].
    pub character: i32,
    /// Seconds that it lies there once beaten.
    pub leaves_after: i32,
}

pub fn parse_casts(d: &[u8]) -> Result<Vec<Cast>> {
    expect_magic(d, b"#QML")?;
    let cast = |at: usize| {
        Ok(Cast {
            id: i32_at(d, at)?,
            stage: i32_at(d, at + 0x10)?,
            is_on: i32_at(d, at + 0x14)? != 0,
            kind: i32_at(d, at + 0x18)?,
            side: i32_at(d, at + 0x1C)?,
            character: i32_at(d, at + 0x20)?,
            leaves_after: i32_at(d, at + 0x28)?,
        })
    };
    table(d, 0x08, 0x4C)?.map(cast).collect()
}

/// Where something of a quest is, from `.qsl`: an object in the stage's
/// `_qst.map`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub stage: i32,
    pub name: String,
    pub kind: i16,
    pub cast: i16,
}

pub fn parse_places(d: &[u8]) -> Result<Vec<Place>> {
    const PLACE: usize = 0x40;
    expect_magic(d, b"#QSL")?;
    let count = u32_at(d, 0x0C)? as usize;
    let offsets = u32_at(d, 0x14)? as usize;
    check(d, offsets, count.saturating_mul(4))?;
    let mut places = Vec::new();
    for i in 0..count {
        let stage = u32_at(d, offsets + i * 4)? as usize;
        // Places are counted from the stage they belong to.
        let start = stage.saturating_add(u32_at(d, stage.saturating_add(0x0C))? as usize);
        for n in 0..u16_at(d, stage + 0x0A)? as usize {
            let at = start.saturating_add(n * PLACE);
            places.push(Place {
                stage: i32_at(d, stage)?,
                name: fixed_str_at(d, at, 0x20)?,
                kind: i16_at(d, at + 0x20)?,
                cast: i16_at(d, at + 0x22)?,
            });
        }
    }
    Ok(places)
}

/// The arguments of a [`Command`], four bytes each. Its kind says what they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args(pub Vec<u32>);

impl Args {
    /// 0 where the file has nothing.
    pub fn int(&self, index: usize) -> i32 {
        self.0.get(index).map_or(0, |v| *v as i32)
    }

    pub fn float(&self, index: usize) -> f32 {
        self.0.get(index).map_or(0.0, |v| f32::from_bits(*v))
    }

    /// A text that starts at an argument, if it reads like one.
    pub fn text(&self, index: usize) -> Option<String> {
        let bytes = self.0.get(index..)?.iter().flat_map(|v| v.to_le_bytes());
        let text: Vec<u8> = bytes.take_while(|b| *b != 0).collect();
        let is_text = text.len() >= 4
            && text[0].is_ascii_alphabetic()
            && text.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_');
        is_text.then(|| String::from_utf8_lossy(&text).into_owned())
    }
}

/// A condition or an action of a script (`Game/Quest/QuestCommands.h` in the
/// decomp).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub kind: i16,
    pub args: Args,
}

/// Its actions run one after the other once all its conditions hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Event {
    pub id: i16,
    pub conditions: Vec<Command>,
    pub actions: Vec<Command>,
}

/// `.qed`: the events of each state, in the order in which the game asks
/// them. A script starts in state 0.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Script {
    pub states: BTreeMap<i16, Vec<Event>>,
}

impl Script {
    pub fn parse(d: &[u8]) -> Result<Self> {
        const COMMAND: usize = 0x0C;
        /// No command has more arguments than this.
        const MOST_ARGS: usize = 0x80;

        expect_magic(d, b"#QED")?;
        let root = u32_at(d, 0x0C)? as usize;
        let lists = [
            table(d, root.saturating_add(4), COMMAND)?,
            table(d, root.saturating_add(12), COMMAND)?,
        ];
        let mut commands = Vec::new();
        for (is_action, list) in [false, true].into_iter().zip(lists) {
            for at in list {
                let args = u32_at(d, at + 8)? as usize;
                check(d, args, 0)?;
                commands.push((is_action, at, args));
            }
        }
        // Arguments go up to those of the next command.
        let mut ends: Vec<usize> = commands.iter().map(|c| c.2).collect();
        ends.push(d.len());
        ends.sort_unstable();

        let mut script = Self::default();
        for (is_action, at, start) in commands {
            let id = i16_at(d, at + 2)?;
            // Not used.
            if id < 0 {
                continue;
            }
            let end = ends[ends
                .partition_point(|end| *end <= start)
                .min(ends.len() - 1)];
            let end = end.min(start + MOST_ARGS);
            let args = (start..).step_by(4).take_while(|at| at + 4 <= end);
            let args = args.map(|at| u32_at(d, at)).collect::<Result<_>>()?;
            let events = script.states.entry(i16_at(d, at + 4)?).or_default();
            let place = events.iter().position(|e| e.id == id);
            let place = place.unwrap_or_else(|| {
                events.push(Event {
                    id,
                    ..Default::default()
                });
                events.len() - 1
            });
            let event = &mut events[place];
            let command = Command {
                kind: i16_at(d, at)?,
                args: Args(args),
            };
            if is_action {
                event.actions.push(command);
            } else {
                event.conditions.push(command);
            }
        }
        Ok(script)
    }
}

/// One line of a conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TalkLine {
    /// The number of the character who speaks.
    pub speaker: i16,
    pub costume: i16,
    pub face: i16,
    /// Names the text, and the voice.
    pub text: Option<String>,
}

/// `.qbt`: the conversations of a quest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Talks {
    /// Those that scripts start, by number.
    pub normal: Vec<Vec<TalkLine>>,
}

impl Talks {
    pub fn parse(d: &[u8]) -> Result<Self> {
        const HEADER: usize = 0x24;
        const TALK: usize = 0x40;
        const LINE: usize = 0x14;
        const TEXT: usize = 0x20;

        expect_magic(d, b"#QBT")?;
        let lines = HEADER + u16_at(d, 0x0C)? as usize * TALK;
        let texts = lines + u16_at(d, 0x0E)? as usize * LINE;
        let start = u32_at(d, 0x18)? as usize;
        let mut normal = Vec::new();
        for i in 0..u16_at(d, 0x10)? as usize {
            let at = start.saturating_add(i * TALK);
            let first = u32_at(d, at.saturating_add(4))? as usize;
            let mut talk = Vec::new();
            for n in 0..u16_at(d, at + 8)? as usize {
                let at = lines.saturating_add(first.saturating_add(n).saturating_mul(LINE));
                let text = i16_at(d, at.saturating_add(0x12))?;
                talk.push(TalkLine {
                    speaker: i16_at(d, at + 0x0A)?,
                    costume: i16_at(d, at + 0x0C)?,
                    face: i16_at(d, at + 0x0E)?,
                    text: match usize::try_from(text) {
                        Ok(text) => Some(fixed_str_at(d, texts + text * TEXT, TEXT)?),
                        Err(_) => None,
                    },
                });
            }
            normal.push(talk);
        }
        Ok(Self { normal })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(d: &mut Vec<u8>, at: usize, bytes: &[u8]) {
        d.resize(d.len().max(at + bytes.len()), 0);
        d[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn ints(d: &mut Vec<u8>, at: usize, values: &[i32]) {
        for (i, v) in values.iter().enumerate() {
            put(d, at + i * 4, &v.to_le_bytes());
        }
    }

    fn shorts(d: &mut Vec<u8>, at: usize, values: &[i16]) {
        for (i, v) in values.iter().enumerate() {
            put(d, at + i * 2, &v.to_le_bytes());
        }
    }

    /// A script with these commands: kind, event, state and arguments.
    fn script(
        conditions: &[(i16, i16, i16, &[i32])],
        actions: &[(i16, i16, i16, &[i32])],
    ) -> Vec<u8> {
        let mut d = b"#QED".to_vec();
        ints(&mut d, 0x08, &[1, 0x10]);
        let (c, a) = (0x24, 0x24 + conditions.len() * 12);
        let counts = [0, conditions.len(), c, actions.len(), a].map(|v| v as i32);
        ints(&mut d, 0x10, &counts);
        let mut args = a + actions.len() * 12;
        for (i, (kind, event, state, values)) in conditions.iter().chain(actions).enumerate() {
            shorts(&mut d, c + i * 12, &[*kind, *event, *state, 0]);
            ints(&mut d, c + i * 12 + 8, &[args as i32]);
            ints(&mut d, args, values);
            args += values.len() * 4;
        }
        d
    }

    #[test]
    fn scripts_are_split_by_state_and_event() {
        let d = script(
            &[
                (3, 1, 0, &[4, 1]),
                (1, 0, 0, &[]),
                (1, -1, 0, &[]),
                (20, 0, 2, &[63, 0]),
            ],
            &[
                (23, 1, 0, &[2]),
                (57, 0, 2, &[5.0f32.to_bits() as i32]),
                (19, 0, 2, &[]),
            ],
        );
        let script = Script::parse(&d).unwrap();
        let ids = |state: i16| -> Vec<i16> { script.states[&state].iter().map(|e| e.id).collect() };
        assert_eq!((ids(0), ids(2)), (vec![1, 0], vec![0]));
        let beaten = &script.states[&0][0].conditions[0];
        assert_eq!(
            (beaten.kind, beaten.args.int(0), beaten.args.int(1)),
            (3, 4, 1)
        );
        let last = &script.states[&2][0];
        assert_eq!(last.actions[0].args.float(0), 5.0);
        assert_eq!(last.actions[1].kind, 19);
        for len in 0..d.len() - 1 {
            // Never panics, whatever is missing.
            let _ = Script::parse(&d[..len]);
        }
    }

    #[test]
    fn arguments_can_be_a_text() {
        let word = |s: &[u8; 4]| u32::from_le_bytes(*s);
        let args = Args(vec![7, word(b"QUES"), word(b"T_01"), 0]);
        assert_eq!(args.text(1).as_deref(), Some("QUEST_01"));
        assert_eq!(args.text(0), None);
    }

    #[test]
    fn table_reads_quests_and_characters() {
        let mut d = b"#QXD".to_vec();
        let (quest, character, texts, rules) = (0x20, 0x150, 0x1E0, 0x220);
        ints(&mut d, 0x08, &[1, quest as i32, 1, character as i32, 0, 0]);
        put(&mut d, quest + 0x123, &[0]);
        put(&mut d, quest, b"TMQ_0101");
        ints(&mut d, quest + 0x20, &[2, texts as i32]);
        ints(&mut d, quest + 0x60, &[1, rules as i32]);
        ints(&mut d, quest + 0x68, &[900]);
        ints(&mut d, quest + 0x74, &[24]);
        shorts(&mut d, quest + 0xC8, &[1, 0]);
        shorts(&mut d, quest + 0xF0, &[1, 3, 5, 7, 9, 11]);
        put(&mut d, texts, b"Title");
        put(&mut d, texts + 0x20, b"Success");
        put(&mut d, rules + 0x1F, &[0]);
        shorts(&mut d, rules, &[2, 3, 7]);
        ints(&mut d, character, &[152]);
        put(&mut d, character + 4, b"YMC\0");
        for i in 0..16 {
            put(&mut d, character + 0x14 + i * 4, &(-1.0f32).to_le_bytes());
        }
        put(&mut d, character + 0x34, &1.2f32.to_le_bytes());
        shorts(
            &mut d,
            character + 0x5C,
            &[-1, 110, -1, -1, 32, -1, -1, -1, -1],
        );
        put(&mut d, character + 0x83, &[0]);

        let table = QuestTable::parse(&d).unwrap();
        let q = table.quest("tmq_0101").unwrap();
        assert_eq!(q.texts, ["Title", "Success"]);
        assert_eq!((q.time_limit, q.stage, q.ranks[5]), (900, 24, 11));
        assert_eq!(q.attackers, 1);
        let rule = EndRule {
            kind: 2,
            compare: 3,
            cast: 7,
        };
        assert_eq!((q.lose.as_slice(), q.win.len()), (&[rule][..], 0));
        let c = &table.characters[&152];
        assert_eq!(
            (c.code.as_str(), c.skills[1], c.skills[4]),
            ("YMC", Some(110), Some(32))
        );
        assert_eq!((c.stats.health, c.stats.damage_taken[0]), (None, Some(1.2)));
        assert_eq!(c.skills[0], None);
    }

    #[test]
    fn casts_and_places() {
        let mut d = b"#QML".to_vec();
        ints(&mut d, 0x08, &[1, 0x10]);
        ints(&mut d, 0x10, &[6, -1, 0, 0, 24, 0, 2, 2, 155, 9999, 5]);
        put(&mut d, 0x10 + 0x4B, &[0]);
        let casts = parse_casts(&d).unwrap();
        let piccolo = &casts[0];
        assert_eq!(
            (piccolo.id, piccolo.character, piccolo.is_on),
            (6, 155, false)
        );
        assert_eq!(
            (piccolo.kind, piccolo.side),
            (cast_kind::CPU, side::ENEMIES)
        );

        let mut d = b"#QSL".to_vec();
        ints(&mut d, 0x0C, &[1, 0, 0x18, 0x1C, 24, 0]);
        shorts(&mut d, 0x24, &[0, 2]);
        ints(&mut d, 0x28, &[0x10]);
        put(&mut d, 0x2C, b"QUEST_0101_POS_00");
        shorts(&mut d, 0x4C, &[1, 0]);
        put(&mut d, 0x6C, b"QUEST_0101_POS_03");
        shorts(&mut d, 0x8C, &[1, 3]);
        put(&mut d, 0xAB, &[0]);
        let places = parse_places(&d).unwrap();
        assert_eq!(
            (places[1].name.as_str(), places[1].cast),
            ("QUEST_0101_POS_03", 3)
        );
        assert_eq!((places.len(), places[0].stage), (2, 24));
    }

    #[test]
    fn talks_name_their_texts() {
        let mut d = b"#QBT".to_vec();
        shorts(&mut d, 0x0C, &[1, 2, 1, 0, 0]);
        ints(&mut d, 0x18, &[0x24, 0, 0]);
        ints(&mut d, 0x24, &[0, 0, 2]);
        let lines = 0x64;
        shorts(&mut d, lines + 0x0A, &[10, 0, 1, 0, 1]);
        shorts(&mut d, lines + 0x14 + 0x0A, &[11, 0, 0, 0, -1]);
        put(&mut d, lines + 0x28 + 0x20, b"TMQ_0101_00");
        put(&mut d, lines + 0x28 + 0x3F, &[0]);
        let talks = Talks::parse(&d).unwrap();
        let [first, second] = &talks.normal[0][..] else {
            panic!("two lines");
        };
        assert_eq!(
            (first.speaker, first.text.as_deref()),
            (10, Some("TMQ_0101_00"))
        );
        assert_eq!((second.speaker, second.text.as_deref()), (11, None));
    }
}

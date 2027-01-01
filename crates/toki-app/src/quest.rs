//! Reads a quest and turns it into a battle: who fights, where, and the
//! scripts.
//!
//! The enemies have the highest level, as all players do here, or the one that
//! the quest gives them ([`QuestOptions`]). See [`QuestPlan::ai_mode`] for how
//! they fight.

use std::sync::Arc;

use glam::Vec3;
use toki_audio::talk::QuestVoices;
use toki_formats::chara_stats::{CharaStats, FIGHTER_LEVEL};
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::event_motions::{EventScene, SCENES_PATH};
use toki_formats::msg::MsgFile;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::quest::side;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::quest::{
    Cast, PARALLEL, Place, QUEST_LEVEL_PARAM_PATH, QuestRecord, QuestTable, Script, TalkLine,
    Talks, file_path, parse_casts, parse_places, table_path, text_paths,
};
use toki_formats::quest::{QuestStats, cast_kind};
use toki_formats::result::{Facts, ResultTable, rank};
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::result::{RESULT_PATH, TEXT_PATH};
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::skill::{CustomSkillFile, OtherSkills, SLOT_COUNT};
use toki_formats::stage::StageAsset;
#[cfg(not(target_arch = "wasm32"))]
use toki_net::RoomSettings;
use toki_render::quest_result::{Bonus, QuestResultView};
use toki_sim::quest::{Outcome, PlannedCast, QuestPlan};
use toki_sim::{AiChoice, BattleWorld, SpawnTransform, Team};

#[cfg(not(target_arch = "wasm32"))]
use crate::archive::Archive;
use crate::select::Fighter;
use crate::stage_loader::CameraFiles;

/// The character that a mentor's visit stands for. No mentor comes here.
#[cfg(not(target_arch = "wasm32"))]
const MENTOR: &str = "MST";

/// The names of the points of a stage at which casts join.
const JOIN_POINTS: std::ops::Range<i32> = 0..64;

/// The casts that stand for players without a seat count from here, far from
/// any number in the files.
const FIRST_EXTRA_ID: i32 = 1 << 24;

/// As far as fighters of a team stand from each other in a battle.
const ROW_DISTANCE: f32 = 2.0;

/// What the players can set about a quest. The game has neither.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuestOptions {
    /// The enemies are at the level of the players, with a computer player to
    /// match, and not at the level that the quest gives them.
    pub is_level_synced: bool,
    /// No cutscene plays, and nothing waits for the end of a conversation.
    pub is_uninterrupted: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl From<&RoomSettings> for QuestOptions {
    fn from(settings: &RoomSettings) -> Self {
        Self {
            is_level_synced: settings.is_level_synced,
            is_uninterrupted: settings.is_uninterrupted,
        }
    }
}

/// A quest to load, by a name such as `TMQ_0101`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChosenQuest {
    pub name: String,
    pub options: QuestOptions,
}

/// A fighter of a quest that nobody plays.
#[derive(Debug, Clone)]
pub struct QuestFighter {
    pub fighter: Fighter,
    pub team: Team,
    pub stats: QuestStats,
    /// Its own level.
    level: i32,
    /// The mode of its computer player ([`QuestPlan::ai_mode`]).
    ai: i32,
}

/// Somebody says something in a quest.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Speech {
    /// The number of the character, and which costume its picture shows.
    pub speaker: u32,
    pub costume: u32,
    pub text: String,
    /// The name of the voice's cue.
    pub cue: Option<String>,
}

/// A quest as it is in the files.
#[derive(Debug, Clone)]
pub struct QuestFiles {
    pub name: String,
    #[cfg(not(target_arch = "wasm32"))]
    pub stage: String,
    pub others: Vec<QuestFighter>,
    /// Where each fighter starts, after the players. A seat of a player counts
    /// from the first place.
    seats: Vec<Option<String>>,
    starts: Vec<Option<String>>,
    /// The fighters are counted without the players.
    plan: QuestPlan,
    /// [`QUEST_LEVEL_PARAM_PATH`]
    levels: Vec<u8>,
    pub episode: i32,
    /// The conversations, by number.
    pub talks: Vec<Vec<Speech>>,
    /// Points for each rank from D to Z.
    ranks: [i16; 6],
    bonuses: Option<ResultTable>,
    /// The titles and descriptions of the bonuses.
    result_texts: Option<MsgFile>,
}

/// Something that earned points.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Earned {
    pub title: String,
    pub description: String,
    pub points: i32,
}

/// What a player gets to see at the end of a quest.
#[derive(Debug, Clone, PartialEq)]
pub struct QuestResult {
    pub outcome: Outcome,
    /// Seconds from the start to the end.
    pub time: f32,
    pub earned: Vec<Earned>,
    /// An index into [`toki_formats::result::RANKS`].
    pub rank: Option<usize>,
}

impl QuestResult {
    pub fn view(&self) -> QuestResultView {
        let bonuses = self.earned.iter().map(|earned| Bonus {
            title: earned.title.clone(),
            description: earned.description.clone(),
        });
        QuestResultView {
            time: self.time,
            bonuses: bonuses.collect(),
            rank: self.rank,
        }
    }
}

impl QuestFiles {
    /// The result for one fighter, once the quest has ended.
    pub fn result(&self, world: &BattleWorld, fighter: usize) -> Option<QuestResult> {
        let quest = world.quest.as_deref()?;
        let outcome = quest.outcome()?.what;
        let (seconds_left, time_limit) = (quest.seconds_left(), quest.time_limit());
        let facts = Facts {
            quest: &self.name,
            seconds_left,
            time_limit,
            number: &|code| quest.number(world, fighter, code),
        };
        let bonuses = self.bonuses.as_ref();
        let bonuses = bonuses.map_or(Vec::new(), |table| table.earned(&facts));
        let points = bonuses.iter().map(|b| b.points).sum();
        let text = |key: &str| {
            let text = self.result_texts.as_ref().and_then(|t| t.get(key));
            text.unwrap_or_default().to_owned()
        };
        let earned = bonuses.iter().map(|bonus| Earned {
            title: text(&bonus.text),
            description: text(&bonus.description()),
            points: bonus.points,
        });
        Some(QuestResult {
            outcome,
            time: time_limit - seconds_left,
            earned: earned.collect(),
            rank: rank(points, &self.ranks),
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl QuestFiles {
    /// Reads a quest. `skills` says which blast a
    /// character has by itself, and `chara` finds its number. The texts are in
    /// another archive.
    pub fn read(
        cpk: &Archive,
        texts: Option<&Archive>,
        ChosenQuest { name, options }: &ChosenQuest,
        skills: Option<&CustomSkillFile>,
        chara: impl Fn(&str) -> Option<i32>,
    ) -> Result<Self, String> {
        let read = |path: String| cpk.read(&path).map_err(|e| format!("{path}: {e}"));
        let failed = |e: toki_formats::FormatError| format!("{name}: {e}");
        let table = QuestTable::parse(&read(table_path(PARALLEL))?).map_err(failed)?;
        let quest = table
            .quest(name)
            .ok_or_else(|| format!("no quest {name}"))?;
        let file = |file: &str, extension| read(file_path(PARALLEL, &quest.name, file, extension));
        let casts = parse_casts(&file(&quest.name, "qml")?).map_err(failed)?;
        let places = parse_places(&file(&quest.name, "qsl")?).map_err(failed)?;
        let scripts = quest.scripts.iter().map(|script| {
            let script = file(script, "qed")?;
            Script::parse(&script).map_err(failed)
        });
        let scripts = scripts.collect::<Result<Vec<_>, _>>()?;

        let mut others = Vec::new();
        let mut starts = Vec::new();
        let mut planned = Vec::new();
        for cast in &casts {
            let fighter = quest_fighter(&table, cast, skills, &chara);
            let place = place_of(&places, quest, cast);
            let cast = PlannedCast {
                id: cast.id,
                fighter: fighter.is_some().then_some(others.len()),
                kind: cast.kind,
                side: cast.side,
                is_on: cast.is_on,
                leaves_after: 60 * u32::try_from(cast.leaves_after).unwrap_or(0),
                is_strong: (table.characters.get(&cast.character)).is_some_and(|c| c.is_strong),
                level: (table.characters.get(&cast.character)).map_or(1, |c| c.level),
            };
            planned.push(cast);
            if let Some(fighter) = fighter {
                others.push(fighter);
                starts.push(place);
            }
        }
        // Without them, casts come and go at once.
        let scenes = read(SCENES_PATH.to_owned())
            .and_then(|file| EventScene::parse_all(&file).map_err(failed))
            .inspect_err(|e| log::warn!("{e}"))
            .unwrap_or_default();
        let mut plan = QuestPlan {
            scripts,
            casts: planned,
            lose: quest.lose.clone(),
            time_limit: 60 * u32::from(quest.time_limit),
            attackers: i32::from(quest.attackers),
            scenes,
            is_level_synced: options.is_level_synced,
            is_uninterrupted: options.is_uninterrupted,
            ..Default::default()
        };
        plan.keep_own_scenes();
        for (fighter, set) in plan.forms() {
            others[fighter].fighter.quest_forms.push(set);
        }
        let talks = Talks::parse(&file(&quest.name, "qbt")?).map_err(failed)?;
        // A line whose costume is not given wears what its cast wears.
        let costume = |line: &TalkLine| {
            let of_cast = || {
                let characters = casts
                    .iter()
                    .filter_map(|c| table.characters.get(&c.character));
                let mut known = characters.filter(|c| chara(&c.code) == Some(line.speaker.into()));
                known.next().map(|c| c.costume)
            };
            let given = Some(i32::from(line.costume)).filter(|c| *c >= 0);
            given.or_else(of_cast).and_then(|c| u32::try_from(c).ok())
        };
        let players = casts.iter().filter(|c| c.kind == cast_kind::PLAYER);
        let stage = toki_formats::stage_list::stage_code(quest.stage)
            .ok_or_else(|| format!("{name}: no stage {}", quest.stage))?;
        Ok(Self {
            name: quest.name.clone(),
            stage: stage.to_owned(),
            others,
            seats: players.map(|c| place_of(&places, quest, c)).collect(),
            starts,
            plan,
            levels: read(QUEST_LEVEL_PARAM_PATH.to_owned())?,
            episode: quest.episode,
            talks: read_talks(&talks, quest.episode, texts, costume),
            ranks: quest.ranks,
            bonuses: read(RESULT_PATH.to_owned())
                .and_then(|file| ResultTable::parse(&file).map_err(failed))
                .inspect_err(|e| log::warn!("{e}"))
                .ok(),
            result_texts: read_texts(texts, TEXT_PATH),
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_texts(archive: Option<&Archive>, path: &str) -> Option<MsgFile> {
    let file = archive?.read(path).map_err(|e| e.to_string());
    file.and_then(|file| MsgFile::parse(&file).map_err(|e| e.to_string()))
        .inspect_err(|e| log::warn!("{path}: {e}"))
        .ok()
}

/// Finds the texts and the voices of the lines.
#[cfg(not(target_arch = "wasm32"))]
fn read_talks(
    talks: &Talks,
    episode: i32,
    archive: Option<&Archive>,
    costume: impl Fn(&TalkLine) -> Option<u32>,
) -> Vec<Vec<Speech>> {
    let [texts, cues] = text_paths(episode).map(|path| read_texts(archive, &path));
    let speech = |line: &TalkLine| {
        let name = line.text.as_deref();
        let find = |file: &Option<MsgFile>| file.as_ref()?.get(name?).map(str::to_owned);
        Speech {
            speaker: u32::try_from(line.speaker).unwrap_or(0),
            costume: costume(line).unwrap_or(0),
            text: find(&texts).unwrap_or_default(),
            // Later quests leave it empty: their cues have the texts' names.
            cue: (find(&cues).filter(|cue| !cue.is_empty())).or_else(|| line.text.clone()),
        }
    };
    let talks = talks.normal.iter();
    talks
        .map(|talk| talk.iter().map(speech).collect())
        .collect()
}

/// The fighter that stands for a cast, if it is not a player or left out.
#[cfg(not(target_arch = "wasm32"))]
fn quest_fighter(
    table: &QuestTable,
    cast: &Cast,
    skills: Option<&CustomSkillFile>,
    chara: impl Fn(&str) -> Option<i32>,
) -> Option<QuestFighter> {
    let character = table.characters.get(&cast.character)?;
    if cast.kind != cast_kind::CPU || character.code == MENTOR {
        return None;
    }
    let costume = u32::try_from(character.costume).unwrap_or(0);
    // The quest names all skills. Only the blast is the character's own if it
    // doesn't (`EventMobSpec::ApplySkills`).
    let own = chara(&character.code)
        .and_then(|id| skills?.set(id, character.costume, 0))
        .map(|set| set.skills);
    let ids = std::array::from_fn(|slot| match character.skills[slot] {
        Some(skill) => skill + toki_formats::skill::first_id(slot),
        None if slot == toki_formats::skill::BLAST_SLOT => own.map_or(-1, |own| own[slot]),
        None => -1,
    });
    let ids: [i16; SLOT_COUNT] = ids;
    Some(QuestFighter {
        fighter: Fighter {
            others: OtherSkills {
                ids: Some(ids),
                ..OtherSkills::NONE
            },
            super_soul: character.super_soul,
            ..Fighter::new(&character.code, costume)
        },
        team: match cast.side {
            side::ALLIES => Team::Alpha,
            _ => Team::Beta,
        },
        stats: character.stats,
        level: character.level,
        ai: character.ai,
    })
}

/// The place where a cast starts.
#[cfg(not(target_arch = "wasm32"))]
fn place_of(places: &[Place], quest: &QuestRecord, cast: &Cast) -> Option<String> {
    let mut places = places.iter().filter(|p| p.stage == quest.stage);
    let place = places.find(|p| i32::from(p.cast) == cast.id)?;
    Some(place.name.clone())
}

/// The casts of a quest that so many players take on. The fighters of `casts`
/// are counted without the players.
///
/// The game has seats for three. Whoever comes on top of that is nobody that a
/// script names, but counts wherever all players do.
fn cast_players(casts: &[PlannedCast], players: usize) -> Vec<PlannedCast> {
    let mut seats = 0..players;
    let mut all: Vec<_> = casts
        .iter()
        .map(|cast| PlannedCast {
            fighter: match cast.kind {
                cast_kind::PLAYER => seats.next(),
                _ => cast.fighter.map(|i| i + players),
            },
            ..cast.clone()
        })
        .collect();
    let seat = casts.iter().find(|cast| cast.kind == cast_kind::PLAYER);
    all.extend(seats.zip(FIRST_EXTRA_ID..).filter_map(|(fighter, id)| {
        Some(PlannedCast {
            id,
            fighter: Some(fighter),
            ..seat?.clone()
        })
    }));
    all
}

/// Where a player without a seat of their own starts, `row` rows behind the
/// one who has this place. GUESS: the game has no more than three players.
fn behind(place: SpawnTransform, row: usize) -> SpawnTransform {
    let back = place.forward.with_y(0.0).normalize_or(Vec3::Z) * ROW_DISTANCE;
    SpawnTransform {
        position: place.position - back * row as f32,
        ..place
    }
}

impl QuestFiles {
    /// The teams of all fighters, with so many players.
    pub fn teams(&self, players: usize) -> Vec<Team> {
        let players = std::iter::repeat_n(Team::Alpha, players);
        players.chain(self.others.iter().map(|o| o.team)).collect()
    }

    /// The places of those who move in a scene, without the players.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn actors(&self) -> Vec<usize> {
        self.plan.actors()
    }

    /// What they do there ([`QuestPlan::motions`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn motions(&self) -> Vec<i32> {
        self.plan.motions()
    }

    /// What the enemy with this place among all fighters begins with. `None`
    /// for players.
    pub fn stats(&self, index: usize, players: usize, camera: &CameraFiles) -> Option<CharaStats> {
        let other = self.others.get(index.checked_sub(players)?)?;
        let QuestFighter { fighter, stats, .. } = other;
        let level = match self.plan.is_level_synced {
            true => FIGHTER_LEVEL,
            false => (other.level).clamp(1, FIGHTER_LEVEL as i32) as u32,
        };
        let levels = &self.levels;
        let mut all = camera.level_stats(&fighter.code, fighter.costume, levels, level)?;
        stats.apply(&mut all);
        Some(all)
    }

    /// Puts everybody in place and starts the scripts. The first `players`
    /// fighters are those of players.
    ///
    /// `voices` tells how long each line takes.
    pub fn begin(
        &self,
        world: &mut BattleWorld,
        stage: &StageAsset,
        players: usize,
        voices: Option<&QuestVoices>,
    ) {
        let find = |name: &str| {
            let found = stage.markers.get(name)?;
            Some(SpawnTransform {
                position: Vec3::from(found.position),
                forward: Vec3::from(found.forward),
            })
        };
        let rows = (0..players).map(|i| {
            let count = self.seats.len().max(1);
            (
                self.seats.get(i % count).and_then(Option::as_ref),
                i / count,
            )
        });
        let starts = self.starts.iter().map(|place| (place.as_ref(), 0));
        let plan = QuestPlan {
            casts: cast_players(&self.plan.casts, players),
            talks: voices.map(|v| v.ticks.clone()).unwrap_or_default(),
            points: JOIN_POINTS
                .filter_map(|i| Some((i, find(&format!("TRESPASS_{i}"))?)))
                .collect(),
            ..self.plan.clone()
        };
        for (index, (place, row)) in rows.chain(starts).enumerate() {
            let Some(name) = place else { continue };
            match find(name) {
                Some(place) => world.place_fighter(index, behind(place, row)),
                None => log::warn!("{}: the stage has no {name}", self.name),
            }
        }
        let missing = plan.unsupported();
        if missing != (Vec::new(), Vec::new()) {
            log::warn!(
                "{}: conditions {:?} and actions {:?} do nothing yet",
                self.name,
                missing.0,
                missing.1
            );
        }
        let plan = Arc::new(plan);
        world.begin_quest(Arc::clone(&plan));
        for cast in &plan.casts {
            // A seat of a player has no computer player.
            let Some(index) = cast.fighter else { continue };
            let other = index.checked_sub(players).and_then(|i| self.others.get(i));
            if let Some(other) = other {
                let mode = plan.ai_mode(cast, other.ai);
                world.set_ai(index, Some(AiChoice::Mode(mode)));
            }
        }
    }
}

#[cfg(test)]
mod player_tests {
    use super::*;

    fn cast(id: i32, kind: i32, fighter: Option<usize>) -> PlannedCast {
        PlannedCast {
            id,
            fighter,
            kind,
            side: side::ALLIES,
            is_on: true,
            leaves_after: 60,
            is_strong: false,
            level: 1,
        }
    }

    #[test]
    fn more_players_than_seats_all_count() {
        let seat = |id| cast(id, cast_kind::PLAYER, None);
        let casts = [seat(0), seat(1), seat(2), cast(3, cast_kind::CPU, Some(0))];
        let fighters = |players| {
            let all = cast_players(&casts, players);
            let of = |kind| {
                let all = all.iter().filter(|c| c.kind == kind);
                all.map(|c| c.fighter).collect::<Vec<_>>()
            };
            (of(cast_kind::PLAYER), of(cast_kind::CPU))
        };
        // As in the game: seats without a player stay empty.
        let two = vec![Some(0), Some(1), None];
        assert_eq!(fighters(2), (two, vec![Some(2)]));
        let six: Vec<_> = (0..6).map(Some).collect();
        assert_eq!(fighters(6), (six, vec![Some(6)]));
        // Each has a number of their own, and the scripts keep theirs.
        let ids: Vec<_> = cast_players(&casts, 6).iter().map(|c| c.id).collect();
        assert_eq!(ids[..4], [0, 1, 2, 3]);
        assert!(ids[4..].windows(2).all(|w| w[0] < w[1]) && ids[4] == FIRST_EXTRA_ID);
    }

    #[test]
    fn the_second_row_stands_behind_the_first() {
        let place = SpawnTransform {
            position: Vec3::new(1.0, 5.0, 2.0),
            forward: Vec3::NEG_Z,
        };
        assert_eq!(behind(place, 0).position, place.position);
        let second = behind(place, 1);
        assert_eq!(second.position, Vec3::new(1.0, 5.0, 2.0 + ROW_DISTANCE));
        assert_eq!(second.forward, place.forward);
    }
}

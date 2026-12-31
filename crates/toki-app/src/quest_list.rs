//! The parallel quests that can be chosen, with what the list says about each,
//! and the best rank the player got in them.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::PathBuf;

use toki_formats::msg::MsgFile;
use toki_formats::quest::{PARALLEL, QuestTable, Script, file_path, parse_casts, table_path};
use toki_formats::result::RANKS;
use toki_render::quest_menu::QuestCard;
use toki_sim::quest_outline::Outline;

use crate::archive::Archive;
use crate::select::SelectNames;
use crate::user_files::{self, Place};

/// The numbers that the game shows, the names of the files, and the titles.
///
/// A number is the quest's place in the game's `data/system/QuestSort.qsf`.
pub const QUESTS: [(u16, &str, &str); 10] = [
    (2, "TMQ_1401", "A Deal?! The Saiyan Brothers"),
    (3, "TMQ_0101", "World Tournament Tag Team"),
    (26, "TMQ_1800", "Clash of Kin!"),
    (43, "TMQ_2000", "Change the Future"),
    (48, "TMQ_0101_Z", "2nd World Tournament Tag Team"),
    (82, "TMQ_2401", "Ultimate Brotherly Battle"),
    (100, "TMQ_2502", "The Ultimate Rivalry"),
    (166, "TMQ_4203", "Escape from West City"),
    (181, "TMQ_4402", "The Greatest Training Ever"),
    (184, "TMQ_4502", "The Invincible Duo"),
];
/// Players that each of these is made for, and has places for.
pub const SEATS: usize = 3;
/// As many as Jerry wants to be able to play together. The game stops at
/// [`SEATS`].
pub const MOST_PLAYERS: usize = 6;

/// The name of the files of the quest with this number.
pub fn file_name(number: u16) -> Option<&'static str> {
    let quest = QUESTS.iter().find(|quest| quest.0 == number);
    quest.map(|quest| quest.1)
}

/// Such as "PQ3. World Tournament Tag Team".
pub fn full_title(number: u16) -> String {
    match QUESTS.iter().find(|quest| quest.0 == number) {
        Some((_, _, title)) => format!("PQ{number}. {title}"),
        None => format!("PQ{number}"),
    }
}

const TITLES_PATH: &str = "data/msg/qe_title_en.msg";

/// Reads the cards of [`QUESTS`]. `chara` finds the number of a character.
pub fn read_cards(
    cpk: &Archive,
    texts: &Archive,
    names: &SelectNames,
    chara: impl Fn(&str) -> Option<i32>,
) -> Result<Vec<QuestCard>, String> {
    let read = |archive: &Archive, path: &str| {
        let file = archive.read(path);
        file.map_err(|e| format!("{path}: {e}"))
    };
    let path = table_path(PARALLEL);
    let table = QuestTable::parse(&read(cpk, &path)?).map_err(|e| format!("{path}: {e}"))?;
    let texts = read(texts, TITLES_PATH)?;
    let texts = MsgFile::parse(&texts).map_err(|e| format!("{TITLES_PATH}: {e}"))?;
    let cards = QUESTS.map(|(number, name, _)| {
        let failed = |e: toki_formats::FormatError| format!("{name}: {e}");
        let quest = table
            .quest(name)
            .ok_or_else(|| format!("no quest {name}"))?;
        let file =
            |file: &str, extension| read(cpk, &file_path(PARALLEL, &quest.name, file, extension));
        let casts = parse_casts(&file(&quest.name, "qml")?).map_err(failed)?;
        let scripts = quest.scripts.iter().map(|script| {
            let script = file(script, "qed")?;
            Script::parse(&script).map_err(failed)
        });
        let scripts = scripts.collect::<Result<Vec<_>, _>>()?;
        let character =
            |code: &str, costume: i32| names.character(code, u32::try_from(costume).unwrap_or(0));
        let steps = Outline::new(&scripts, &casts).lines(|cast| {
            let cast = casts.iter().find(|c| c.id == cast);
            let of_cast = cast.and_then(|c| table.characters.get(&c.character));
            of_cast.map_or("?".to_owned(), |c| character(&c.code, c.costume))
        });
        let face = |&(number, costume): &(i16, i16)| {
            let mut characters = table.characters.values();
            let found = characters.find(|c| chara(&c.code) == Some(number.into()))?;
            Some((found.code.clone(), u32::try_from(costume).unwrap_or(0)))
        };
        let text = |i: usize| {
            let text = quest.texts.get(i).and_then(|key| texts.get(key));
            text.unwrap_or_default().to_owned()
        };
        let lines = |i: usize| text(i).lines().map(str::to_owned).collect::<Vec<_>>();
        Ok(QuestCard {
            name: name.to_owned(),
            number,
            title: text(0),
            stage: toki_formats::stage_list::stage_code(quest.stage)
                .unwrap_or_default()
                .to_owned(),
            stars: usize::try_from(quest.difficulty + 1).unwrap_or(0),
            time_limit: quest.time_limit,
            win: text(1),
            win_more: [lines(4), lines(5)].concat(),
            lose: lines(2),
            enemies: quest.enemies.iter().filter_map(face).collect(),
            plot: text(3),
            steps,
        })
    });
    cards.into_iter().collect()
}

/// The best rank in each quest that was won, as an index into [`RANKS`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BestRanks(BTreeMap<String, usize>);

impl BestRanks {
    fn path() -> Option<PathBuf> {
        const PLACE: Place = Place {
            name: "quest_ranks.txt",
            variable: "TOKI_QUEST_RANKS",
            folders: ["APPDATA", "XDG_CONFIG_HOME"],
            home_folder: ".config",
        };
        PLACE.path(|name| std::env::var_os(name))
    }

    /// Those in the player's folder.
    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(e) => {
                if e.kind() != ErrorKind::NotFound {
                    log::warn!("{}: {e}", path.display());
                }
                Self::default()
            }
        }
    }

    /// Lines such as `TMQ_0101 S`. Others are left out.
    fn parse(text: &str) -> Self {
        let line = |line: &str| {
            let (quest, rank) = line.split_once(' ')?;
            let rank = RANKS.iter().position(|r| *r == rank.trim())?;
            Some((quest.to_owned(), rank))
        };
        Self(text.lines().filter_map(line).collect())
    }

    fn text(&self) -> String {
        let lines = self.0.iter();
        let lines = lines.map(|(quest, rank)| format!("{quest} {}\n", RANKS[*rank]));
        lines.collect()
    }

    pub fn get(&self, quest: &str) -> Option<usize> {
        self.0.get(quest).copied()
    }

    /// Whether it is better than the last one.
    fn note(&mut self, quest: &str, rank: usize) -> bool {
        let is_better = self.get(quest).is_none_or(|last| rank > last);
        if is_better {
            self.0.insert(quest.to_owned(), rank);
        }
        is_better
    }

    /// Notes a rank in the player's folder if it is the best one.
    pub fn save(quest: &str, rank: usize) {
        let mut ranks = Self::load();
        if let Some(path) = Self::path()
            && ranks.note(quest, rank)
            && let Err(e) = user_files::write(&path, ranks.text().as_bytes())
        {
            log::warn!("{}: {e}", path.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_better_ranks_are_noted() {
        let mut ranks = BestRanks::default();
        assert!(ranks.note("TMQ_0101", 2));
        assert!(!ranks.note("TMQ_0101", 2));
        assert!(!ranks.note("TMQ_0101", 0));
        assert!(ranks.note("TMQ_0101", 5));
        assert_eq!(ranks.get("TMQ_0101"), Some(5));
        assert_eq!(ranks.get("TMQ_4502"), None);
    }

    #[test]
    fn ranks_survive_in_a_file() {
        let mut ranks = BestRanks::default();
        ranks.note("TMQ_4502", 0);
        ranks.note("TMQ_0101", 4);
        assert_eq!(BestRanks::parse(&ranks.text()), ranks);
        assert_eq!(
            BestRanks::parse("nonsense\nTMQ_0101 9\n"),
            BestRanks::default()
        );
    }
}

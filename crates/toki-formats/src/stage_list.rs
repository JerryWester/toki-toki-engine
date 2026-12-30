//! Which stages an archive holds, and what to call them.
//!
//! The game's own names are in `data/msg/proper_noun_stage_name_*.msg`, which
//! is not in `data.cpk`. The names here come from XV2-Tools
//! (`Xv2CoreLib/Resources/xv2_stage_def.xml`). The codes, their order and
//! their directories match the stage table in `DBXV2.exe` (0x140fa7698 is the
//! `BFcel` row).

use std::collections::HashSet;

use crate::cpk::CpkToc;
use crate::owned_dlc::{self as dlc, OwnedDlc};
use crate::stage::map_path;

/// Stage loaded when none is chosen: the Cell Games Arena.
pub const DEFAULT_STAGE: &str = "BFcel";

/// Stage code and display name, in the order of the game's stage table.
/// Stages without a known name are left out and go by their code.
const STAGE_NAMES: &[(&str, &str)] = &[
    ("BFlbb", "Toki Toki City Ruins"),
    ("BFlby", "Toki Toki City"),
    ("BFpln", "Pod Landing"),
    ("BFrck", "Mountains"),
    ("BFrcn", "Mountains (Night)"),
    ("BFnmc", "Planet Namek"),
    ("BFnms", "Frieza's Spaceship"),
    ("BFnmb", "Destroyed Planet Namek"),
    ("BFtwc", "Capsule Corporation"),
    ("BFtwn", "West City (Industrial Sector)"),
    ("BFtwh", "West City (Suburbs)"),
    ("BFcel", "Cell Games Arena"),
    ("BFceb", "Destroyed Cell Games Arena"),
    ("BFkoh", "Wasteland"),
    ("BFsin", "Kami's Lookout"),
    ("BFsky", "Sky"),
    ("BFsei", "Hyperbolic Time Chamber"),
    ("BFkai", "Supreme Kai's World"),
    ("BFspe", "Space (Earth)"),
    ("BFspv", "Space (Planet Vegeta)"),
    ("BFice", "Glacier"),
    ("BFtfl", "Planet Tuffle"),
    ("BFgen", "Open Field"),
    ("BFten", "World Tournament Stage"),
    ("BFund", "Underground Lake"),
    ("BFtok", "Time Rift"),
    ("DMkok", "Time Vault"),
    ("DMtwh", "West City Ruins"),
    ("LBY01", "Toki Toki City - Time Machine Port"),
    ("LBY02", "Toki Toki City - Industrial Sector"),
    ("LBY03", "Toki Toki City - Plaza of Time"),
    ("LBY04", "Time Nest"),
    ("DMtwh3", "Earth from an Unknown Time"),
    ("BFlnd", "Archipelago"),
    ("BFlnc", "Beach"),
    ("BFhel", "Hell"),
    ("DMtwh2", "West City (Suburbs)"),
    ("BFtre", "Tree of Might"),
    ("BFbrw", "World of Mind Control"),
    ("BFsmt", "The Nameless Planet"),
    ("BFtwf", "Future In Ruins"),
    ("BFwis", "Inside Whis's Staff"),
    ("BFpot", "Tournament of Power Arena"),
    ("BFvol", "Volcanic Wasteland"),
    ("BFrrg", "Red Ribbon Army (Yard)"),
    ("BFlbn", "Conton City"),
    ("BFlbh", "Conton City Ruins"),
    ("BFtol", "Twisted Timespace"),
];

/// All rows of the game's stage table, by the numbers that its other files give
/// stages.
const STAGE_TABLE: &[&str] = &[
    "LBY", "BFlbb", "BFlby", "BFpln", "BFrck", "BFrcn", "BFnmc", "BFnms", "BFnmb", "BFtwc",
    "BFtwn", "BFtwh", "BFcel", "BFceb", "BFkoh", "BFsin", "BFsky", "BFsei", "BFkai", "BFspe",
    "BFspv", "BFice", "BFtfl", "BFgen", "BFten", "BFund", "BFtok", "BFnmt", "DMkok", "DMnmc",
    "DMnms", "DMtwh", "DMdom", "LBY01", "LBY02", "LBY03", "LBY04", "DMtwh3", "BFlnd", "BFlnc",
    "BFhel", "LBY05", "NLBY", "NLBY02", "NLBY03", "FLBY01", "FLBY02", "FLBY03", "FLBY04", "FLBY05",
    "DMtwh2", "BFtre", "BFbrw", "FLBY03IN", "FLBY04IN", "FLBY05IN", "BFsmt", "LBY06", "BFtwf",
    "BFwis", "BFpot", "BFvol", "BFrrg", "MLBY", "PLBY", "BFlbn", "BFlbh", "BFtol", "TRN", "CHR",
    "SANDBOX", "NMC",
];

/// The code of a stage, by its number in the game's files.
pub fn stage_code(number: i32) -> Option<&'static str> {
    STAGE_TABLE.get(usize::try_from(number).ok()?).copied()
}

/// Endings of the maps that add spawns, collision or quest objects to a
/// stage's main `<code>.map`.
const COMPANION_SUFFIXES: &[&str] = &["_CMB", "_EVE", "_QST", "_GBB", "_BTL"];

/// Maps that are not stages: an empty template and maps without any model.
const NOT_STAGES: &[&str] = &["template", "CHR", "LBY", "NLBY_Cls"];

/// Whether fighters float over the ground around a stage's ring instead of
/// setting foot on it, as leaving the ring loses the match in the story. The
/// game asks for stage 24 of its table (`BattleUtil::IsEvent24`,
/// `0x140279600`), the World Tournament Stage.
pub fn has_ring_out(code: &str) -> bool {
    code == "BFten"
}

/// The stage screen's order, and which picture of its movie each stage has
/// (from 0). Both from `DBXV2.exe`: the picture table is by the movie's stage
/// numbers (0x140fa8020).
const SELECT_ORDER: &[(&str, usize)] = &[
    ("BFten", 23),
    ("BFsei", 15),
    ("BFkoh", 12),
    ("BFpln", 1),
    ("BFrck", 2),
    ("BFrcn", 3),
    ("BFnmc", 4),
    ("BFnmb", 5),
    ("BFtre", 29),
    ("BFlnd", 24),
    ("BFcel", 7),
    ("BFceb", 8),
    ("BFtwh", 11),
    ("BFtwn", 10),
    ("BFtwc", 9),
    ("DMtwh", 25),
    ("BFsin", 14),
    ("BFsky", 13),
    ("BFlnc", 26),
    ("BFhel", 27),
    ("BFkai", 16),
    ("BFspe", 18),
    ("BFspv", 19),
    ("BFund", 17),
    ("BFice", 20),
    ("BFtfl", 21),
    ("BFgen", 22),
    ("BFtok", 28),
    ("BFsmt", 30),
    ("BFtwf", 31),
    ("BFpot", 32),
    ("BFvol", 33),
    ("BFrrg", 34),
    ("BFlbh", 35),
    ("BFtol", 36),
];

/// The packs that the stages of downloadable content come with, one of them is
/// enough. The first five are from `DBXV2.exe` (0x1410cd5e0). The last two are
/// opened by quests there; that these are in FUTURE SAGA is a guess.
const STAGE_PACKS: &[(&str, &[u32])] = &[
    ("BFsmt", &[dlc::SUPER_2]),
    ("BFtwf", &[dlc::SUPER_4]),
    ("BFpot", &[dlc::EXTRA_4]),
    ("BFvol", &[dlc::LEGENDARY_2]),
    ("BFrrg", &[dlc::HERO_OF_JUSTICE_2]),
    ("BFlbh", FUTURE_SAGA),
    ("BFtol", FUTURE_SAGA),
];
const FUTURE_SAGA: &[u32] = &[
    dlc::FUTURE_SAGA_1,
    dlc::FUTURE_SAGA_2,
    dlc::FUTURE_SAGA_3,
    dlc::FUTURE_SAGA_4,
];

/// The stages of the select screen that the archive has and somebody may play,
/// in its order, each with the number of its small picture.
pub fn select_stages(toc: &CpkToc, owned: &OwnedDlc) -> Vec<(&'static str, usize)> {
    let has_map = |(code, _): &&(&str, usize)| toc.find(&map_path(code)).is_some();
    let is_open = |(code, _): &&(&str, usize)| {
        let pack = STAGE_PACKS.iter().find(|(stage, _)| stage == code);
        pack.is_none_or(|(_, packs)| owned.has_any(packs))
    };
    let stages = SELECT_ORDER.iter().filter(has_map).filter(is_open);
    stages.copied().collect()
}

/// A stage that can be picked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageChoice {
    pub code: String,
    /// Display name; the code itself when the stage has no known name.
    pub label: String,
}

/// Display name of a stage, if it has a known one.
pub fn stage_name(code: &str) -> Option<&'static str> {
    STAGE_NAMES
        .iter()
        .find(|(c, _)| c.eq_ignore_ascii_case(code))
        .map(|&(_, name)| name)
}

/// Where a stage keeps its lighting files, as (directory, file stem). Most
/// use their code for both.
pub(crate) fn asset_location(code: &str) -> (&str, &str) {
    match code {
        "BFnmc" | "DMnmc" => ("AFnmc", "AFnmc"),
        "DMnms" => ("BFnms", "BFnms"),
        "DMtwh2" => ("BFtwh", "BFtwh"),
        "NLBY02" | "NLBY03" => ("LBY", "NLBY"),
        _ if code.starts_with("LBY") || code.starts_with("FLBY") || code == "NLBY" => ("LBY", code),
        _ => (code, code),
    }
}

/// Every stage in the archive that has a layout map: named stages in the
/// game's order, then the rest by code.
pub fn available_stages(toc: &CpkToc) -> Vec<StageChoice> {
    let paths = toc.entries.iter().map(|e| e.path.as_str());
    stages_in(paths, |path| toc.find(path).is_some())
}

fn stages_in<'a>(
    paths: impl Iterator<Item = &'a str>,
    exists: impl Fn(&str) -> bool,
) -> Vec<StageChoice> {
    let mut seen_names = HashSet::new();
    let mut out: Vec<StageChoice> = STAGE_NAMES
        .iter()
        .filter(|(code, _)| exists(&map_path(code)))
        .map(|&(code, name)| StageChoice {
            code: code.to_owned(),
            label: if seen_names.insert(name) {
                name.to_owned()
            } else {
                format!("{name} [{code}]")
            },
        })
        .collect();

    let mut unnamed: Vec<&str> = paths
        .filter_map(|p| p.strip_prefix("data/stage/")?.strip_suffix(".map"))
        .filter(|code| !code.contains('/') && !NOT_STAGES.contains(code))
        .filter(|code| !COMPANION_SUFFIXES.iter().any(|s| code.ends_with(s)))
        .filter(|code| stage_name(code).is_none())
        .collect();
    unnamed.sort_unstable();
    unnamed.dedup();
    out.extend(unnamed.into_iter().map(|code| StageChoice {
        code: code.to_owned(),
        label: code.to_owned(),
    }));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(codes: &[&str]) -> Vec<(String, String)> {
        let paths: Vec<String> = codes.iter().map(|c| map_path(c)).collect();
        stages_in(paths.iter().map(String::as_str), |p| {
            paths.iter().any(|q| q == p)
        })
        .into_iter()
        .map(|s| (s.code, s.label))
        .collect()
    }

    #[test]
    fn named_stages_come_first_and_companion_maps_are_hidden() {
        let got = list(&[
            "template",
            "NLBY",
            "CHR",
            "FLBY01",
            "BFsei",
            "BFsei_EVE",
            "BFcel",
            "BFcel_CMB",
            "BFcel_GBB",
            "BFlnc_BTL",
            "BFcel_QST",
        ]);
        let want = [
            ("BFcel", "Cell Games Arena"),
            ("BFsei", "Hyperbolic Time Chamber"),
            ("FLBY01", "FLBY01"),
            ("NLBY", "NLBY"),
        ];
        assert_eq!(got, want.map(|(c, l)| (c.to_owned(), l.to_owned())));
    }

    #[test]
    fn repeated_names_get_their_code() {
        let labels: Vec<String> = list(&["BFtwh", "DMtwh2"])
            .into_iter()
            .map(|s| s.1)
            .collect();
        assert_eq!(
            labels,
            ["West City (Suburbs)", "West City (Suburbs) [DMtwh2]"]
        );
    }

    #[test]
    fn default_stage_is_the_cell_games_arena() {
        assert_eq!(stage_name(DEFAULT_STAGE), Some("Cell Games Arena"));
    }

    #[test]
    fn namek_lighting_is_in_its_own_directory() {
        assert_eq!(
            crate::spm::stage_spm_path("BFnmc"),
            "data/stage/AFnmc/AFnmc.spm"
        );
        assert_eq!(
            crate::spm::stage_spm_path("LBY04"),
            "data/stage/LBY/LBY04.spm"
        );
        assert_eq!(
            crate::spm::stage_spm_path("BFcel"),
            "data/stage/BFcel/BFcel.spm"
        );
    }
}

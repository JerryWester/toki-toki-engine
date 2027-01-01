//! Which sound files a battle needs. The names were read from `DBXV2.exe`:
//! 0x140172870 (battle), 0x1401736f0 (ground), 0x140298d30 and 0x140298f90
//! (characters), 0x140172d70 (skills), and the tables 0x141488940 (sounds of
//! the stages) and 0x140fd8700 (their music).

use crate::skill::{SkillSpec, is_created};

/// The folder of all of them.
const ROOT: &str = "data/sound";

/// Hits, dashes and all that fighters share (`BtlSound +0x08`).
pub const BATTLE: &str = "SE/Battle/Common/CAR_BTL_CMN";
/// Steps and falls, by the kind of ground.
pub const GROUND: &str = "SE/Battle/Field/CAR_BTL_BKG_CMN";
/// Music of the battles and the menus.
pub const MUSIC: &str = "BGM/CAR_BGM";
/// The cue of the character and stage select in it (`CAR_SBGM_02`), as heard
/// in a recording.
pub const SELECT_MUSIC: u32 = 29;
/// The cue of the online menus in it (`BRD_SBGM_04`), the lobby music of the
/// first Xenoverse. Jerry chose it.
pub const LOBBY_MUSIC: u32 = 23;

/// Which of the two voices of a character is heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VoiceLanguage {
    #[default]
    English,
    Japanese,
}

impl VoiceLanguage {
    fn folder(self) -> &'static str {
        match self {
            Self::English => "en/",
            Self::Japanese => "",
        }
    }
}

/// Archive path of a bank: its cue sheet, and the `.awb` with streamed waves.
pub fn paths(bank: &str) -> [String; 2] {
    ["acb", "awb"].map(|ending| format!("{ROOT}/{bank}.{ending}"))
}

/// `name` is [`crate::chara_sound::CharaSound::sound`].
pub fn chara_bank(name: &str) -> Option<String> {
    (!name.is_empty()).then(|| format!("SE/Battle/Chara/{name}"))
}

/// `name` is [`crate::chara_sound::CharaSound::voice`].
pub fn voice_bank(name: &str, language: VoiceLanguage) -> Option<String> {
    let folder = language.folder();
    (!name.is_empty()).then(|| format!("VOX/Battle/Chara/{folder}{name}"))
}

/// The bank whose cue 1 the options play when the volume of the voices changes.
pub fn voice_sample(language: VoiceLanguage) -> String {
    format!("VOX/Sys/{}CAS_ALL_VOX", language.folder())
}

/// What the characters say when they are chosen for a battle.
pub fn select_voice_bank(language: VoiceLanguage) -> String {
    format!("VOX/Sys/{}CRT_CS_vox", language.folder())
}

/// What fighters say to each other. The cues of the second bank follow those of
/// the first: with 100 cues in the first, 100 is cue 0 of the second.
pub fn dialogue_banks(language: VoiceLanguage) -> [String; 2] {
    ["ALL", "ADD"].map(|part| {
        let folder = language.folder();
        format!("VOX/Quest/Dialogue/{folder}CAQD_{part}_VOX")
    })
}

/// What casts say in the quests of an episode. `kind` is as in
/// [`crate::quest::PARALLEL`].
pub fn quest_bank(kind: &str, episode: i32, language: VoiceLanguage) -> String {
    let (kind, folder) = (kind.to_ascii_uppercase(), language.folder());
    let episode = crate::quest::episode_name(episode);
    let stem = if episode.starts_with("ep") {
        "CBQM"
    } else {
        "CAQM"
    };
    format!("VOX/Quest/{kind}/{folder}{stem}_{episode}_VOX")
}

/// What the names of a skill's banks have in common: `CAR_BTL_S000_KMH_`.
fn skill_stem(skill: &SkillSpec, kind: &str) -> String {
    let kind = &kind[..1];
    format!("CAR_BTL_{kind}{:03}_{}_", skill.number, skill.code)
}

/// The sounds of a skill, if it has any. `kind` is the folder of its kind.
pub fn skill_bank(skill: &SkillSpec, kind: &str) -> Option<String> {
    let name = match &skill.sound {
        Some(name) => name.clone(),
        None => skill_stem(skill, kind) + "SE",
    };
    skill.has_sound().then(|| format!("SE/Battle/Skill/{name}"))
}

/// What a character says with a skill. `voice` is the code of its voice:
/// [`crate::chara_sound::CharaSound::skill_voice`] or else that of the
/// character. The file need not exist.
pub fn skill_voice_bank(
    skill: &SkillSpec,
    kind: &str,
    voice: &str,
    language: VoiceLanguage,
) -> Option<String> {
    let stem = match &skill.voice {
        Some(stem) => stem.clone(),
        None => skill_stem(skill, kind),
    };
    let folder = language.folder();
    skill
        .has_voice()
        .then(|| format!("VOX/Battle/Skill/{folder}{stem}{voice}_VOX"))
}

/// The code in the names of a character's skill voices.
pub fn skill_voice_code(chara: i32, code: &str, skill_voice: &str) -> String {
    if !skill_voice.is_empty() || is_created(chara) {
        skill_voice.to_owned()
    } else {
        code.to_owned()
    }
}

/// Code of a stage, the cue of its music in [`MUSIC`], and the ending of the
/// name of its own bank. In the order of the game's stage table.
const STAGES: &[(&str, u32, &str)] = &[
    ("BFlbb", 0, "lbb"),
    ("BFlby", 0, "lby"),
    ("BFpln", 9, "pln"),
    ("BFrck", 1, "rck"),
    ("BFrcn", 32, "rcn"),
    ("BFnmc", 30, "nmc"),
    ("BFnms", 0, "nms"),
    ("BFnmb", 2, "nmb"),
    ("BFtwc", 33, "twc"),
    ("BFtwn", 35, "twn"),
    ("BFtwh", 34, "twh"),
    ("BFcel", 31, "cel"),
    ("BFceb", 3, "ceb"),
    ("BFkoh", 7, "koh"),
    ("BFsin", 39, "sin"),
    ("BFsky", 33, "sky"),
    ("BFsei", 41, "sei"),
    ("BFkai", 5, "kai"),
    ("BFspe", 17, "spe"),
    ("BFspv", 10, "spv"),
    ("BFice", 18, "ice"),
    ("BFtfl", 6, "tfl"),
    ("BFgen", 13, "gen"),
    ("BFten", 38, "ten"),
    ("BFund", 34, "und"),
    ("BFtok", 22, "tok"),
    ("DMkok", 0, "DMkok"),
    ("DMnmc", 0, "nmc"),
    ("DMnms", 0, "nms"),
    ("DMtwh", 36, "twh"),
    ("LBY04", 0, "LBY04"),
    ("DMtwh3", 66, "twh"),
    ("BFlnd", 36, "pln"),
    ("BFlnc", 2, "pln"),
    ("BFhel", 31, "pln"),
    ("BFtre", 32, "pln"),
    ("BFsmt", 38, "ten"),
    ("BFtwf", 34, "twf"),
    ("BFwis", 9, "pln"),
    ("BFpot", 35, "pot"),
    ("BFvol", 10, "sky"),
    ("BFrrg", 2, "pln"),
    ("BFlbn", 0, "sky"),
    // The game takes the music of these two (cues 175 and 171) from a bank of
    // their own, 643, whose file is not known yet.
    ("BFlbh", 0, "sky"),
    ("BFtol", 0, "tok"),
];

/// The cue of the music of a stage. Those that no battle takes place on have
/// the first one, and the sounds of the pod landing.
pub fn stage_music(code: &str) -> u32 {
    stage(code).1
}

pub fn stage_bank(code: &str) -> String {
    format!("SE/Battle/Field/CAR_BTL_BKG_{}", stage(code).2)
}

fn stage(code: &str) -> &'static (&'static str, u32, &'static str) {
    const OTHER: &(&str, u32, &str) = &("", 0, "pln");
    STAGES.iter().find(|s| s.0 == code).unwrap_or(OTHER)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(flags: u32) -> SkillSpec {
        SkillSpec {
            code: "KMH".to_owned(),
            id: 0,
            number: 0,
            flags,
            ean: None,
            camera: None,
            effects: None,
            sound: None,
            voice: None,
            form_bac: None,
            form_bcm: None,
            kind: 0,
            ai_side: 0,
            ai_ranges: 0,
            ai_kind: 0,
            power_up: None,
            transformation: None,
        }
    }

    #[test]
    fn names_the_banks_of_a_skill() {
        let both = skill(0x30_0000);
        assert_eq!(
            skill_bank(&both, "SPA").unwrap(),
            "SE/Battle/Skill/CAR_BTL_S000_KMH_SE"
        );
        let voice = |l| skill_voice_bank(&both, "SPA", "GOK", l).unwrap();
        assert_eq!(
            voice(VoiceLanguage::Japanese),
            "VOX/Battle/Skill/CAR_BTL_S000_KMH_GOK_VOX"
        );
        assert_eq!(
            voice(VoiceLanguage::English),
            "VOX/Battle/Skill/en/CAR_BTL_S000_KMH_GOK_VOX"
        );
        assert_eq!(skill_bank(&skill(0), "SPA"), None);
    }

    #[test]
    fn borrows_the_sounds_of_another_skill() {
        let mut borrowed = skill(0x10_0000);
        borrowed.sound = Some("CAR_BTL_S010_GLC_SE".to_owned());
        assert_eq!(
            skill_bank(&borrowed, "SPA").unwrap(),
            "SE/Battle/Skill/CAR_BTL_S010_GLC_SE"
        );
    }

    #[test]
    fn knows_the_stages() {
        assert_eq!(stage_music("BFcel"), 31);
        assert_eq!(stage_bank("BFhel"), "SE/Battle/Field/CAR_BTL_BKG_pln");
        assert_eq!(stage_music("PLBY"), 0);
    }
}

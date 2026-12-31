//! Which sound files a battle needs, and what each is for.

use std::collections::HashMap;
use std::sync::Arc;

use toki_formats::acf::Acf;
use toki_formats::chara_sound::CharaSoundFile;
use toki_formats::lips::{LipFile, lip_path};
use toki_formats::skill::{SLOT_COUNT, SkillSpec};
use toki_formats::sound_files::{self as files, VoiceLanguage};

use crate::bank::Bank;
use crate::mob_sound::{CommonBanks, FighterBanks};
use crate::talk::{QuestVoices, Talks};

/// Who fights.
#[derive(Debug, Clone)]
pub struct Contestant<'a> {
    /// [`toki_sim::Fighter::id`].
    pub id: u32,
    /// The stage of the fighter's awoken skill that turns it into this one, or
    /// that gives it these skills.
    pub form: Option<i16>,
    /// The id of the character, and its code.
    pub chara: i32,
    pub code: &'a str,
    pub costume: i32,
    /// The code of the voice that a created character has
    /// ([`toki_formats::avatar::voice_code`]).
    pub voice: Option<&'a str>,
    /// Its skills by slot, each with the folder of its kind.
    pub skills: [Option<(&'a SkillSpec, &'static str)>; SLOT_COUNT],
}

#[derive(Debug, Clone, Default)]
struct FighterFiles {
    id: u32,
    form: Option<i16>,
    sound: Option<String>,
    voice: Option<String>,
    skills: [[Option<String>; 2]; SLOT_COUNT],
    lips: Option<String>,
}

/// The names of the banks of a battle, as [`files::paths`] takes them.
#[derive(Debug, Clone)]
pub struct SoundPlan {
    stage: String,
    fighters: Vec<FighterFiles>,
    /// The cue of the music in [`files::MUSIC`]. Of that bank only the waves
    /// of this cue should be read; it is a few hundred megabytes.
    pub music: u32,
}

/// Everything a battle can be heard with. What is missing is silent.
#[derive(Debug, Clone, Default)]
pub struct BattleBanks {
    pub acf: Arc<Acf>,
    pub common: CommonBanks,
    pub stage: Option<Arc<Bank>>,
    pub music: Option<(Arc<Bank>, u32)>,
    /// What [`crate::battle::BattleSound::set_lobby_music`] plays.
    pub lobby_music: Option<(Arc<Bank>, u32)>,
    /// What the options play for the volume of the voices.
    pub voice_sample: Option<Arc<Bank>>,
    /// What characters say when they are chosen.
    pub select_voices: Option<Arc<Bank>>,
    /// What the fighters say to each other before and after the fight.
    pub talks: Option<Arc<Talks>>,
    pub quest: Option<Arc<QuestVoices>>,
    pub fighters: HashMap<u32, FighterBanks>,
    /// Those of the other characters that fighters turn into, by the stage of
    /// the awoken skill.
    pub forms: HashMap<(u32, i16), FighterBanks>,
}

/// Sounds of the menus and the HUD.
pub const SYSTEM: &str = "SE/Sys/Common/CAR_SYS_CMN";

impl SoundPlan {
    pub fn new(
        stage: &str,
        fighters: &[Contestant],
        names: Option<&CharaSoundFile>,
        language: VoiceLanguage,
    ) -> Self {
        let fighter = |f: &Contestant| {
            let row = names.and_then(|n| n.find(f.chara, f.costume));
            let skill_voice = row.map_or("", |r| r.skill_voice.as_str());
            let code = match f.voice {
                Some(voice) => voice.to_owned(),
                None => files::skill_voice_code(f.chara, f.code, skill_voice),
            };
            let created_voice = f.voice.map(|voice| format!("CAR_BTL_{voice}_VOX"));
            let skill = |slot: usize| match f.skills[slot] {
                Some((skill, kind)) => [
                    files::skill_bank(skill, kind),
                    files::skill_voice_bank(skill, kind, &code, language),
                ],
                None => [None, None],
            };
            FighterFiles {
                id: f.id,
                form: f.form,
                sound: row.and_then(|r| files::chara_bank(&r.sound)),
                voice: created_voice
                    .as_ref()
                    .or(row.map(|r| &r.voice))
                    .and_then(|name| files::voice_bank(name, language)),
                skills: std::array::from_fn(skill),
                lips: row.and_then(|r| lip_path(&r.lips)),
            }
        };
        Self {
            stage: files::stage_bank(stage),
            fighters: fighters.iter().map(fighter).collect(),
            music: files::stage_music(stage),
        }
    }

    /// The banks to read whole, each once.
    pub fn banks(&self) -> Vec<&str> {
        let own = self.fighters.iter().flat_map(|f| {
            let skills = f.skills.iter().flatten();
            [&f.sound, &f.voice].into_iter().chain(skills)
        });
        let shared = [files::BATTLE, files::GROUND, SYSTEM, &self.stage];
        let mut all: Vec<&str> = shared
            .into_iter()
            .chain(own.filter_map(|name| name.as_deref()))
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// The files with the mouths, each once.
    pub fn lips(&self) -> Vec<&str> {
        let all = self.fighters.iter().filter_map(|f| f.lips.as_deref());
        let mut all: Vec<&str> = all.collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// Gives every bank that could be read its place.
    pub fn assign(
        &self,
        acf: Acf,
        banks: HashMap<String, Arc<Bank>>,
        lips: HashMap<String, Arc<LipFile>>,
        music: Option<Arc<Bank>>,
    ) -> BattleBanks {
        let get = |name: &str| banks.get(name).cloned();
        let own = |name: &Option<String>| get(name.as_deref()?);
        let banks_of = |f: &FighterFiles| FighterBanks {
            sound: own(&f.sound),
            voice: own(&f.voice),
            skills: std::array::from_fn(|i| f.skills[i].each_ref().map(own)),
            lips: f.lips.as_ref().and_then(|path| lips.get(path).cloned()),
        };
        BattleBanks {
            acf: Arc::new(acf),
            common: CommonBanks {
                battle: get(files::BATTLE),
                ground: get(files::GROUND),
                system: get(SYSTEM),
            },
            stage: get(&self.stage),
            music: music.map(|bank| (bank, self.music)),
            lobby_music: None,
            voice_sample: None,
            select_voices: None,
            talks: None,
            quest: None,
            fighters: (self.fighters.iter())
                .filter(|f| f.form.is_none())
                .map(|f| (f.id, banks_of(f)))
                .collect(),
            forms: (self.fighters.iter())
                .filter_map(|f| Some(((f.id, f.form?), banks_of(f))))
                .collect(),
        }
    }
}

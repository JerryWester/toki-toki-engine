//! Reads the sounds of a battle out of the CPKs.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::Arc;

use toki_audio::bank::{AWB_HEADER, Bank};
use toki_audio::battle::VOICE_SAMPLE;
#[cfg(not(target_arch = "wasm32"))]
use toki_audio::plan::SYSTEM;
use toki_audio::plan::{BattleBanks, Contestant, SoundPlan};
use toki_audio::talk::{QuestVoices, Talks};
use toki_formats::acf::{ACF_PATH, Acf};
use toki_formats::chara::CharaAsset;
use toki_formats::chara_sound::{CHARA_SOUND_PATH, CharaSoundFile};
use toki_formats::event_voice::{self, EVENT_VOICE_PATH, EventVoiceFile};
use toki_formats::lips::LipFile;
use toki_formats::quest::PARALLEL;
use toki_formats::sound_files::{self, VoiceLanguage};

use crate::quest::{QuestFiles, Speech};
use crate::stage_loader::{CameraFiles, Created};

/// The archives to read from. The browser can only read with a wait.
pub trait Source {
    /// None if there is no such file.
    async fn read(&mut self, path: &str) -> Option<Vec<u8>>;
    async fn read_part(&mut self, path: &str, part: Range<u64>) -> Option<Vec<u8>>;
}

/// The language of the voices: the game's English one, or Japanese with
/// `TOKI_VOICES=ja`.
pub fn voice_language() -> VoiceLanguage {
    match std::env::var("TOKI_VOICES").as_deref() {
        Ok("ja") => VoiceLanguage::Japanese,
        Ok("en") | Err(_) => VoiceLanguage::English,
        Ok(other) => {
            log::warn!("TOKI_VOICES={other}: it can be en or ja");
            VoiceLanguage::English
        }
    }
}

/// Whose sounds to read.
#[derive(Clone, Copy)]
pub struct Who<'a> {
    pub characters: &'a [(u32, CharaAsset)],
    pub created: &'a [(u32, Created)],
    pub camera: Option<&'a CameraFiles>,
}

/// `music` is a cue to play instead of the stage's own.
pub async fn load(
    source: &mut impl Source,
    stage: &str,
    who: Who<'_>,
    language: VoiceLanguage,
    music: Option<u32>,
    quest: Option<&QuestFiles>,
) -> BattleBanks {
    let start = web_time::Instant::now();
    let Who {
        characters,
        created,
        camera,
    } = who;
    let names = source.read(CHARA_SOUND_PATH).await.and_then(|b| {
        CharaSoundFile::parse(&b)
            .inspect_err(|e| log::warn!("{CHARA_SOUND_PATH}: {e}"))
            .ok()
    });
    let all = characters.iter().flat_map(|(id, chara)| {
        let forms = chara.form_charas.iter();
        let forms = forms.map(move |(stage, form)| (id, Some(*stage), form));
        // The same character with other skills.
        let changed = (!chara.form_skills.is_empty()).then_some((id, Some(0), chara));
        std::iter::once((id, None, chara))
            .chain(forms)
            .chain(changed)
    });
    let fighters: Vec<Contestant> = all
        .map(|(id, form, c)| Contestant {
            id: *id,
            form,
            chara: camera
                .and_then(|f| f.cms_id(&c.code))
                .map_or(-1, |id| id as i32),
            code: &c.code,
            costume: c.costume as i32,
            voice: (created.iter())
                .find(|(fighter, _)| fighter == id)
                .map(|(_, created)| &created.voice[..]),
            skills: std::array::from_fn(|i| {
                let changes = c.form_skills.iter().filter(|_| form.is_some());
                let change = changes.clone().find(|(slot, _)| *slot == i);
                let skill = change.map_or(&c.skills[i], |(_, skill)| skill);
                let def = &skill.as_ref()?.def;
                Some((&def.spec, def.kind_folder()))
            }),
        })
        .collect();
    let mut plan = SoundPlan::new(stage, &fighters, names.as_ref(), language);
    plan.music = music.unwrap_or(plan.music);

    let mut banks = HashMap::new();
    for name in plan.banks() {
        if let Some(bank) = read_bank(source, name).await {
            banks.insert(name.to_owned(), Arc::new(bank));
        }
    }
    let mut lips = HashMap::new();
    for path in plan.lips() {
        let Some(file) = source.read(path).await else {
            continue;
        };
        match LipFile::parse(&file) {
            Ok(file) => drop(lips.insert(path.to_owned(), Arc::new(file))),
            Err(e) => log::warn!("{path}: {e}"),
        }
    }
    let music = read_cue(source, sound_files::MUSIC, plan.music).await;
    let acf = source.read(ACF_PATH).await.and_then(|b| {
        Acf::parse(&b)
            .inspect_err(|e| log::warn!("{ACF_PATH}: {e}"))
            .ok()
    });
    log::info!(
        "Loaded {} of {} sound banks and music {} in {:.1?}",
        banks.len(),
        plan.banks().len(),
        plan.music,
        start.elapsed()
    );
    let sample = sound_files::voice_sample(language);
    let sample = read_cue(source, &sample, VOICE_SAMPLE).await;
    let own = fighters.iter().filter(|f| f.form.is_none());
    let who = own.map(|f| (f.id, (f.chara, f.costume)));
    let talks = read_talks(source, who.collect(), language).await;
    let quest = match quest {
        Some(quest) => Some(Arc::new(read_quest_voices(source, quest, language).await)),
        None => None,
    };
    BattleBanks {
        quest,
        voice_sample: sample.map(Arc::new),
        talks: talks.map(Arc::new),
        ..plan.assign(acf.unwrap_or_default(), banks, lips, music.map(Arc::new))
    }
}

/// The sounds and the music of the character and stage select, and the music
/// of the online menus.
#[cfg(not(target_arch = "wasm32"))]
pub async fn load_menu(source: &mut impl Source, language: VoiceLanguage) -> BattleBanks {
    let plan = SoundPlan::new("", &[], None, language);
    let mut banks = HashMap::new();
    if let Some(bank) = read_bank(source, SYSTEM).await {
        banks.insert(SYSTEM.to_owned(), Arc::new(bank));
    }
    let acf = source.read(ACF_PATH).await;
    let acf = acf.and_then(|b| Acf::parse(&b).ok()).unwrap_or_default();
    let sample = sound_files::voice_sample(language);
    let sample = read_cue(source, &sample, VOICE_SAMPLE).await;
    let cues = [sound_files::SELECT_MUSIC, sound_files::LOBBY_MUSIC];
    let music = read_cues(source, sound_files::MUSIC, &cues).await;
    let music = music.map(Arc::new);
    let voices = read_bank(source, &sound_files::select_voice_bank(language)).await;
    BattleBanks {
        voice_sample: sample.map(Arc::new),
        select_voices: voices.map(Arc::new),
        music: (music.clone()).map(|bank| (bank, sound_files::SELECT_MUSIC)),
        lobby_music: music.map(|bank| (bank, sound_files::LOBBY_MUSIC)),
        ..plan.assign(acf, banks, HashMap::new(), None)
    }
}

/// Everything that a created character with this voice says of its own.
#[cfg(not(target_arch = "wasm32"))]
pub async fn load_voice(
    source: &mut impl Source,
    code: &str,
    language: VoiceLanguage,
) -> Option<Bank> {
    let name = sound_files::voice_bank(&format!("CAR_BTL_{code}_VOX"), language)?;
    read_bank(source, &name).await
}

/// Many skills have no voice in some language, so a missing bank is no error.
async fn read_bank(source: &mut impl Source, name: &str) -> Option<Bank> {
    let [acb, awb] = sound_files::paths(name);
    let Some(sheet) = source.read(&acb).await else {
        log::debug!("{acb}: not there");
        return None;
    };
    let waves = source.read(&awb).await;
    Bank::with_streams(&sheet, waves.as_deref())
        .inspect_err(|e| log::warn!("{name}: {e}"))
        .ok()
}

/// What these fighters say to each other before and after the fight.
async fn read_talks(
    source: &mut impl Source,
    fighters: HashMap<u32, event_voice::Who>,
    language: VoiceLanguage,
) -> Option<Talks> {
    let file = source.read(EVENT_VOICE_PATH).await?;
    let lines = EventVoiceFile::parse(&file)
        .inspect_err(|e| log::warn!("{EVENT_VOICE_PATH}: {e}"))
        .ok()?;
    let cues = lines.dialogue_cues(&fighters.values().copied().collect::<Vec<_>>());
    let [first, more] = sound_files::dialogue_banks(language);
    let first = read_cues(source, &first, &cues).await;
    // The second one goes on counting where the first ends.
    let count = first
        .as_ref()
        .map_or(0, |bank| bank.sheet.cues.len() as u32);
    let more_cues: Vec<u32> = cues.iter().filter_map(|c| c.checked_sub(count)).collect();
    let more = match more_cues.is_empty() {
        true => None,
        false => read_cues(source, &more, &more_cues).await,
    };
    Some(Talks {
        lines,
        fighters,
        dialogue: [first, more].map(|bank| bank.map(Arc::new)),
    })
}

/// What is said in a quest. Both languages are read, for how long they take.
async fn read_quest_voices(
    source: &mut impl Source,
    quest: &QuestFiles,
    language: VoiceLanguage,
) -> QuestVoices {
    /// Seconds that a line without a voice stays (`QuestBattleTalk`).
    const UNVOICED: f32 = 3.0;
    let mut voices = QuestVoices {
        ticks: (quest.talks.iter())
            .map(|talk| vec![0; talk.len()])
            .collect(),
        ..QuestVoices::default()
    };
    for spoken in [VoiceLanguage::English, VoiceLanguage::Japanese] {
        let name = sound_files::quest_bank(PARALLEL, quest.episode, spoken);
        let [acb, _] = sound_files::paths(&name);
        let Some(sheet) = source.read(&acb).await.and_then(|b| Bank::parse(&b).ok()) else {
            continue;
        };
        let cue = |speech: &Speech| {
            let wanted = speech.cue.as_ref()?;
            let mut cues = sheet.sheet.cues.iter();
            Some(cues.find(|c| c.name == *wanted)?.id)
        };
        let cues: Vec<Vec<_>> = (quest.talks.iter())
            .map(|talk| talk.iter().map(cue).collect())
            .collect();
        let used: Vec<u32> = cues.iter().flatten().copied().flatten().collect();
        let Some(bank) = read_cues(source, &name, &used).await else {
            continue;
        };
        for (talk, ticks) in cues.iter().zip(&mut voices.ticks) {
            for (cue, ticks) in talk.iter().zip(ticks) {
                let length = cue.and_then(|cue| {
                    let waves = bank.waves_of(bank.sheet.cue(cue)?);
                    waves
                        .filter_map(|w| Some(bank.wave(w)?.seconds()))
                        .reduce(f32::max)
                });
                *ticks = (*ticks).max((length.unwrap_or(0.0) * 60.0).ceil() as u32);
            }
        }
        if spoken == language {
            (voices.bank, voices.cues) = (Some(Arc::new(bank)), cues);
        }
    }
    for ticks in voices.ticks.iter_mut().flatten().filter(|t| **t == 0) {
        *ticks = (UNVOICED * 60.0) as u32;
    }
    log::debug!("lines of the quest last {:?} ticks", voices.ticks);
    voices
}

/// A bank with nothing but the waves of one cue.
async fn read_cue(source: &mut impl Source, name: &str, cue: u32) -> Option<Bank> {
    read_cues(source, name, &[cue]).await
}

/// A bank with nothing but the waves of these cues.
async fn read_cues(source: &mut impl Source, name: &str, cues: &[u32]) -> Option<Bank> {
    let [acb, awb] = sound_files::paths(name);
    let sheet = source.read(&acb).await?;
    let header = source.read_part(&awb, 0..AWB_HEADER as u64).await?;
    let read = Bank::parse(&sheet).and_then(|bank| {
        let streams = cues.iter().map(|cue| bank.streams(&header, Some(*cue)));
        Ok((
            streams.collect::<toki_formats::Result<Vec<_>>>()?.concat(),
            bank,
        ))
    });
    let (streams, mut bank) = read.inspect_err(|e| log::warn!("{name}: {e}")).ok()?;
    for (index, place) in streams {
        let place = place.start as u64..place.end as u64;
        if let Some(data) = source.read_part(&awb, place).await {
            bank.add(index, &data);
        }
    }
    Some(bank)
}

//! Battle asset loading: reads the stage and fighter models straight out of a CPK
//! archive in place (never extracting to disk) and prepares simulation terrain.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::{Mutex, PoisonError};

use toki_audio::plan::BattleBanks;
use toki_formats::ai::{
    AI_SETTING_PATH, AI_TABLE_PATH, AiModes, AiRules, AiSettings, COMMON_RULES_PATH,
};
use toki_formats::aur::AurFile;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::avatar::voice_code;
use toki_formats::bac::{BacProjectile, BacTypeItems};
use toki_formats::bcs::Bcs;
use toki_formats::body_shape::{BODY_SHAPE_PATH, BodyShape};
use toki_formats::bpe::BpeFile;
use toki_formats::camera::{
    CAMERA_PATH, CHARA_MODEL_PATH, CHARA_SPEC_PATH, CameraTable, CharaFiles, CharaModelSpec,
    camera_ids, chara_model_code, chara_model_spec,
};
use toki_formats::camera_scene::{CAMERA_SCENE_PATH, CameraScenes};
use toki_formats::chara::{CharaAsset, CharaDef};
use toki_formats::chara_select::{SelectCostume, SelectTable};
use toki_formats::chara_stats::{
    BATTLE_SETTING_PATH, BattleSetting, CharaStats, FIGHTER_LEVEL, LEVEL_PARAM_PATH, avatar_stats,
    chara_stats, unlisted_stats,
};
use toki_formats::chara_stats::{SUPER_SOUL_PATH, super_soul};
use toki_formats::chara_stats::{stat_chart, super_soul_text};
use toki_formats::collision::layer;
use toki_formats::combination::{self, Combinations};
use toki_formats::costume_item::Wardrobe;
use toki_formats::cpk::CpkToc;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::ean::SharedEans;
use toki_formats::eepk::EepkFile;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::emb::Emb;
use toki_formats::ers::ErsFile;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::event_motions::{ACTIONS_PATH, CAMERAS_PATH, EventMotions, POSES_PATH};
use toki_formats::hci::CharaImages;
use toki_formats::music_list::{MUSIC_LIST_PATH, battle_songs};
use toki_formats::nav::{NavMesh, nav_path};
use toki_formats::owned_dlc::OwnedDlc;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::portrait::{PORTRAIT_PATH, PortraitKind, PortraitShot};
use toki_formats::power_up::{self, POWER_UP_PATH, PowerUps};
use toki_formats::shader_archive::{ENHANCED_WATER_FILE, ShaderArchive, archive_paths};
use toki_formats::skill::SkillNames;
use toki_formats::skill::{CUSTOM_SKILL_PATH, CustomSkillFile, FormCharaRef, kind_of_part_set};
use toki_formats::spm::Spm;
use toki_formats::spm::stage_spm_path;
use toki_formats::stage::StageAsset;
use toki_formats::stage::{
    DYN_TOON_LIGHT_PATH, StageLighting, build_lighting, environment_toon_paths,
};
use toki_formats::stage_list::select_stages;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::stage_list::{StageChoice, available_stages};
use toki_formats::super_soul::SuperSoul;
use toki_formats::vibration::{VIBRATION_PATH, VibrationTable};
use toki_formats::wgsl_cache::WgslCache;
use toki_render::combo_counter::ComboCounterArt;
use toki_render::cut_in::CutInArt;
use toki_render::demo_text::DemoTextArt;
use toki_render::dual_hud::DualHudArt;
use toki_render::gauge::GaugeArt;
use toki_render::hud_font::HudFont;
use toki_render::lock_cursor::LockCursorArt;
use toki_render::menu::MenuArt;
use toki_render::quest_hud::TalkArt;
#[cfg(not(target_arch = "wasm32"))]
use toki_render::quest_hud::TalkLine;
#[cfg(not(target_arch = "wasm32"))]
use toki_render::quest_menu::QuestCard;
use toki_render::quest_result::QuestResultArt;
use toki_render::scouter::{self, ScouterArt};
use toki_render::select::SelectArt;
use toki_render::skill_palette::SkillPaletteArt;
use toki_render::split::SplitLineArt;
use toki_render::training_hud::TrainingHudArt;
use toki_render::vfx::VfxPackageAsset;
use toki_render::vfx::battle::STAGE_OBJECT_BANK;
use toki_render::vfx::loader::{build_vfx_package, package_dependency_paths};
use toki_sim::ai::festival_mode;
use toki_sim::{AiData, CameraParams, CameraStage, Heightfield, StageMesh, Team, Terrain};

use crate::archive::{Archive, in_parallel};
#[cfg(target_arch = "wasm32")]
use crate::archive::{complete, read_start};
#[cfg(not(target_arch = "wasm32"))]
use crate::catalog::Catalog;
#[cfg(not(target_arch = "wasm32"))]
use crate::quest::ChosenQuest;
use crate::quest::QuestFiles;
#[cfg(not(target_arch = "wasm32"))]
use crate::quest_list;
use crate::select::Fighter;
use crate::select::{Details, Roster, SelectNames};
use crate::sound_loader::{self, voice_language};
#[cfg(target_arch = "wasm32")]
use crate::web_files::WholeFiles;

pub const VFX_SPEC_PATH: &str = "data/vfx/vfx_spec.ers";
pub const AURA_SETTING_PATH: &str = "data/system/aura_setting.aur";
pub const SCREEN_EFFECTS_PATH: &str = "data/pe/cmn.bpe";

/// Who fights when nobody was chosen: Goku and Vegeta.
#[cfg(not(target_arch = "wasm32"))]
pub fn default_fighters() -> Vec<Fighter> {
    vec![Fighter::new("GOK", 0), Fighter::new("VGT", 0)]
}

/// Ground level of the mirror void outside the raised courtyard platform.
const VOID_FLOOR: f32 = 0.0;
const GRID_HALF_EXTENT: f32 = 64.0;
const GRID_CELL: f32 = 1.0;

/// Combined stage + character assets assembled in memory from `data.cpk`.
pub struct BattleBundle {
    pub stage: StageAsset,
    /// What the simulation takes from the stage.
    pub setup: StageSetup,
    /// How many fight in each team. Those whose files cannot be read are not
    /// in the lists. In a quest these are only the players.
    pub teams: Vec<usize>,
    /// The quest that this battle is. Its fighters come after the players.
    pub quest: Option<QuestFiles>,
    pub characters: Vec<(u32, CharaAsset)>,
    /// What the HUD calls each fighter. Without `data1.cpk` there are none.
    pub names: Vec<(u32, String)>,
    /// The game's camera framing; `None` keeps the engine's own.
    pub camera: Option<CameraFiles>,
    /// How the computer plays; `None` leaves it standing.
    pub ai: Option<AiFiles>,
    /// What skills do to their user's stats; `None` leaves that out.
    pub power_ups: Option<Arc<PowerUps>>,
    /// The DUAL ultimates; without them nobody can join in one.
    pub duals: Option<Arc<Combinations>>,
    /// The Super Soul and the trait of each fighter that has either.
    pub super_souls: Vec<(u32, Souls)>,
    /// What is known of the created characters.
    pub created: Vec<(u32, Created)>,
    /// How it gets around the scenery; only some stages have it.
    pub nav_mesh: Option<Arc<NavMesh>>,
    /// The game's shader library (`adam_shader/*.emz`), translated to WGSL
    /// when the stage and characters are uploaded. `None` keeps the engine's own shaders.
    pub shaders: Option<Arc<ShaderArchive>>,
    /// Shader translations saved by an earlier run.
    pub saved_shaders: WgslCache,
    /// Loaded `.eepk` VFX packages (`BTL_CMN`, `BTL_AURA`, stage, character, skills).
    pub vfx_packages: Vec<VfxPackageAsset>,
    /// `data/system/aura_setting.aur`.
    pub aura_setting: Option<AurFile>,
    /// `data/pe/cmn.bpe`.
    pub screen_effects: Option<BpeFile>,
    /// Stage VFX ID in `vfx_spec.ers` group `1`, or `-1`.
    pub stage_vfx_id: i32,
    /// `(fighter_id, stage, cms_id, costume, chara_vfx_id)` for each loaded character. Those
    /// with a stage are what that stage of its awoken skill turns the fighter into.
    pub fighter_vfx: Vec<(u32, Option<i16>, u32, u32, i32)>,
    /// The effect package of each skill, by the skill's id.
    pub skill_vfx: Vec<(i32, (i16, i32))>,
    /// The game's health, ki and stamina bars, from `data1.cpk`. `None` shows
    /// the numbers alone.
    pub gauge_art: Option<GaugeArt>,
    /// How to take the pictures of fighters: those of everybody for the
    /// cut-ins, and those of created characters for the bars.
    #[cfg(not(target_arch = "wasm32"))]
    pub portraits: Vec<(u32, PortraitKind, PortraitShot)>,
    /// The cut-ins of ultimate attacks.
    pub cut_in_art: Option<CutInArt>,
    pub lock_cursor_art: Option<LockCursorArt>,
    pub combo_counter_art: Option<ComboCounterArt>,
    pub training_hud_art: Option<TrainingHudArt>,
    pub demo_text_art: Option<DemoTextArt>,
    pub dual_hud_art: Option<DualHudArt>,
    pub split_line_art: Option<SplitLineArt>,
    /// What is said in the quest.
    pub talk_art: Option<TalkArt>,
    pub quest_result_art: Option<QuestResultArt>,
    pub menu_art: Option<MenuArt>,
    pub skill_palette_art: Option<SkillPaletteArt>,
    pub scouter_art: Option<ScouterArt>,
    /// The lighting that all stages share, with the look through the scouter.
    pub common_lighting: Option<Spm>,
    /// The user's own font for the HUD, from beside `data.cpk`.
    pub hud_font: Option<HudFont>,
    /// Voices are in `data0.cpk`, everything else in `data.cpk`.
    pub sounds: BattleBanks,
}

/// What a battle needs of a created character besides its looks and skills.
pub struct Created {
    /// The id of its race (`char_model_spec.cms`).
    pub chara: i32,
    /// What its attribute points and its clothes add ([`Wardrobe::bonus`]).
    pub bonus: CharaStats,
    /// [`voice_code`].
    pub voice: String,
}

/// What works for a fighter by itself in a battle.
#[derive(Debug, Clone)]
pub struct Souls {
    pub own: Option<Arc<SuperSoul>>,
    /// What the race of a created character can do ([`Race::trait_item`]).
    ///
    /// [`Race::trait_item`]: toki_formats::avatar::Race::trait_item
    pub race: Option<SuperSoul>,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn created(fighters: &[Fighter], wardrobe: &Wardrobe) -> Vec<(u32, Created)> {
    let created = |(id, fighter): (u32, &Fighter)| {
        let character = fighter.created.as_ref()?;
        let created = Created {
            chara: character.race.chara(),
            bonus: wardrobe.bonus(character, fighter.outfit()?),
            voice: voice_code(character.race, character.voice),
        };
        Some((id, created))
    };
    (0..).zip(fighters).filter_map(created).collect()
}

/// Whether to run the game's own shaders. On by default; set
/// `TOKI_GAME_SHADERS=0` to compare with the engine's shaders.
fn game_shaders_enabled() -> bool {
    std::env::var("TOKI_GAME_SHADERS").map_or(true, |v| v != "0")
}

/// Builds the shader library from the archive files read so far; a broken or
/// missing file only means the engine's shaders are used.
fn shader_archive<'a>(
    files: impl IntoIterator<Item = (&'a str, Result<impl AsRef<[u8]>, String>)>,
) -> Option<ShaderArchive> {
    let mut archive = ShaderArchive::new();
    for (path, bytes) in files {
        match bytes.map(|b| archive.add_file(b.as_ref()).map_err(|e| e.to_string())) {
            Ok(Ok(())) => archive.enhanced |= is_enhanced(path),
            Ok(Err(e)) | Err(e) => log::warn!("{path}: {e}"),
        }
    }
    if archive.is_empty() {
        None
    } else {
        log::info!("Loaded {} game shaders", archive.shader_count());
        Some(archive)
    }
}

impl BattleBundle {
    /// How many of the fighters are not from the quest.
    pub fn player_count(&self) -> usize {
        self.teams.iter().sum()
    }

    /// The team of each fighter.
    pub fn sides(&self) -> Vec<Team> {
        match &self.quest {
            Some(quest) => quest.teams(self.player_count()),
            None => crate::teams_of(&self.teams),
        }
    }

    /// The close views that moves bring on.
    pub fn camera_scenes(&self) -> Arc<CameraScenes> {
        let files = self.camera.as_ref();
        files.map(|c| Arc::clone(&c.scenes)).unwrap_or_default()
    }

    /// How the gamepad shakes.
    pub fn vibration(&self) -> Arc<VibrationTable> {
        let files = self.camera.as_ref();
        files.map(|c| Arc::clone(&c.vibration)).unwrap_or_default()
    }
}

/// Files that frame the battle camera for each character, and hold its stats.
pub struct CameraFiles {
    table: CameraTable,
    chara_spec: Vec<u8>,
    chara_model: Vec<u8>,
    levels: Vec<u8>,
    scenes: Arc<CameraScenes>,
    /// The values all fighters share.
    pub setting: BattleSetting,
    shapes: Option<Vec<u8>>,
    vibration: Arc<VibrationTable>,
}

impl CameraFiles {
    /// In the order [`CameraFiles::new`] takes them.
    pub const PATHS: [&str; 8] = [
        CAMERA_PATH,
        CHARA_SPEC_PATH,
        CHARA_MODEL_PATH,
        LEVEL_PARAM_PATH,
        BATTLE_SETTING_PATH,
        CAMERA_SCENE_PATH,
        BODY_SHAPE_PATH,
        VIBRATION_PATH,
    ];

    pub fn new(files: [Result<Vec<u8>, String>; 8]) -> Option<Self> {
        let load = || {
            let [
                table,
                chara_spec,
                chara_model,
                levels,
                setting,
                scenes,
                shapes,
                vibration,
            ] = files;
            let vibration = vibration.and_then(|d| {
                VibrationTable::parse(&d).map_err(|e| format!("{VIBRATION_PATH}: {e}"))
            });
            let scenes = scenes.and_then(|d| {
                CameraScenes::parse(&d).map_err(|e| format!("{CAMERA_SCENE_PATH}: {e}"))
            });
            Ok::<_, String>(Self {
                table: CameraTable::parse(&table?).map_err(|e| format!("{CAMERA_PATH}: {e}"))?,
                chara_spec: chara_spec?,
                chara_model: chara_model?,
                levels: levels?,
                scenes: scenes
                    .inspect_err(|e| log::warn!("no close views of moves: {e}"))
                    .unwrap_or_default()
                    .into(),
                setting: BattleSetting::parse(&setting?)
                    .map_err(|e| format!("{BATTLE_SETTING_PATH}: {e}"))?,
                shapes: shapes
                    .inspect_err(|e| log::warn!("all bodies have the usual size: {e}"))
                    .ok(),
                vibration: vibration
                    .inspect_err(|e| log::warn!("no gamepad vibration: {e}"))
                    .unwrap_or_default()
                    .into(),
            })
        };
        load()
            .inspect_err(|e| log::warn!("no battle camera values or stats: {e}"))
            .ok()
    }

    /// Sizes and camera records of a character's costume.
    pub fn chara(&self, code: &str, costume: u32) -> Option<(CharaModelSpec, CameraParams)> {
        let model = chara_model_spec(&self.chara_model, code).ok()??;
        let ids = camera_ids(&self.chara_spec, model.id, costume as i32).ok()??;
        Some((model, CameraParams::from_table(&self.table, ids)?))
    }

    /// The same as [`Self::chara`] and [`Self::stats`] for a character that a
    /// form turns someone into. Not all of them have values of their own: the
    /// game takes the first camera records then, and its usual stats.
    pub fn form(
        &self,
        code: &str,
        costume: u32,
    ) -> Option<(CharaModelSpec, CameraParams, CharaStats)> {
        let model = chara_model_spec(&self.chara_model, code).ok()??;
        let ids = camera_ids(&self.chara_spec, model.id, costume as i32).ok()?;
        let params = CameraParams::from_table(&self.table, ids.unwrap_or_default())?;
        let stats = self.stats(code, costume);
        let stats = stats.or_else(|| unlisted_stats(&self.levels, FIGHTER_LEVEL).ok())?;
        Some((model, params, stats))
    }

    /// How large a body is. `created` has the race and body of a created
    /// character; the others only have one.
    pub fn shape(&self, code: &str, created: Option<(i32, u32)>) -> BodyShape {
        let find = || {
            let (chara, body) = match created {
                Some(created) => created,
                None => (chara_model_spec(&self.chara_model, code).ok()??.id, 0),
            };
            BodyShape::find(self.shapes.as_ref()?, chara, body)
                .inspect_err(|e| log::warn!("{BODY_SHAPE_PATH}: {e}"))
                .ok()
        };
        find().unwrap_or(BodyShape::USUAL)
    }

    /// The same as [`Self::stats`] for a created character.
    pub fn created_stats(&self, created: &Created, body: u32) -> Option<CharaStats> {
        avatar_stats(
            &self.chara_spec,
            &self.levels,
            created.chara,
            body as i32,
            FIGHTER_LEVEL,
            &created.bonus,
        )
        .ok()?
    }

    /// What a character's costume starts a battle with.
    pub fn stats(&self, code: &str, costume: u32) -> Option<CharaStats> {
        self.level_stats(code, costume, &self.levels, FIGHTER_LEVEL)
    }

    /// The same with the values of another table of levels.
    pub fn level_stats(
        &self,
        code: &str,
        costume: u32,
        levels: &[u8],
        level: u32,
    ) -> Option<CharaStats> {
        let model = chara_model_spec(&self.chara_model, code).ok()??;
        chara_stats(&self.chara_spec, levels, model.id, costume as i32, level).ok()?
    }

    /// The number of the Super Soul that a costume comes with.
    fn super_soul(&self, code: &str, costume: u32) -> Option<u16> {
        let model = chara_model_spec(&self.chara_model, code).ok()??;
        super_soul(&self.chara_spec, model.id, costume as i32).ok()?
    }

    /// Character CMS ID (`char_model_spec.cms`), used by `aura_setting.aur` and `vfx_spec.ers`.
    pub fn cms_id(&self, code: &str) -> Option<u32> {
        let model = chara_model_spec(&self.chara_model, code).ok()??;
        (model.id >= 0).then_some(model.id as u32)
    }

    /// The character with this [`Self::cms_id`].
    #[cfg(not(target_arch = "wasm32"))]
    pub fn code(&self, cms_id: u32) -> Option<String> {
        chara_model_code(&self.chara_model, cms_id as i32).ok()?
    }
}

/// The file at [`nav_path`]. Without it the AI goes straight.
fn parse_nav_mesh(file: Result<Vec<u8>, String>) -> Option<Arc<NavMesh>> {
    file.and_then(|file| NavMesh::parse(&file).map_err(|e| e.to_string()))
        .inspect_err(|e| log::warn!("the stage has no navigation mesh: {e}"))
        .map(Arc::new)
        .ok()
}

/// The AI files that all characters share.
pub struct AiFiles {
    common: Arc<AiRules>,
    modes: Arc<AiModes>,
    settings: Arc<AiSettings>,
}

impl AiFiles {
    /// In the order [`AiFiles::new`] takes them.
    const PATHS: [&str; 3] = [COMMON_RULES_PATH, AI_TABLE_PATH, AI_SETTING_PATH];

    fn new(files: [Result<Vec<u8>, String>; 3]) -> Option<Self> {
        let load = || {
            let [common, modes, settings] = files;
            let common = AiRules::parse(&common?);
            let modes = AiModes::parse(&modes?);
            let settings = AiSettings::parse(&settings?);
            Ok::<_, String>(Self {
                common: Arc::new(common.map_err(|e| format!("{COMMON_RULES_PATH}: {e}"))?),
                modes: Arc::new(modes.map_err(|e| format!("{AI_TABLE_PATH}: {e}"))?),
                settings: Arc::new(settings.map_err(|e| format!("{AI_SETTING_PATH}: {e}"))?),
            })
        };
        load()
            .inspect_err(|e| log::warn!("the opponent has no AI: {e}"))
            .ok()
    }

    /// What it takes to play this character.
    pub fn of(&self, chara: &CharaAsset) -> AiData {
        AiData {
            own: chara.bai.clone().unwrap_or_default(),
            common: self.common.clone(),
            modes: self.modes.clone(),
            settings: self.settings.clone(),
            festival: festival_mode(&chara.code),
        }
    }
}

/// In the order of [`power_up::PATHS`].
pub fn power_ups([list, items]: [Result<Vec<u8>, String>; 2]) -> Option<Arc<PowerUps>> {
    let load = || PowerUps::parse(&list?, &items?).map_err(|e| format!("{POWER_UP_PATH}: {e}"));
    load()
        .inspect_err(|e| log::warn!("skills give no buffs: {e}"))
        .ok()
        .map(Arc::new)
}

/// In the order of [`combination::PATHS`].
pub fn duals([skills, sets]: [Result<Vec<u8>, String>; 2]) -> Option<Arc<Combinations>> {
    let load = || {
        Combinations::parse(&skills?, &sets?)
            .map_err(|e| format!("{}: {e}", combination::SKILLS_PATH))
    };
    load()
        .inspect_err(|e| log::warn!("no DUAL ultimates: {e}"))
        .ok()
        .map(Arc::new)
}

/// The Super Souls of the fighters. `items` is the file at [`SUPER_SOUL_PATH`],
/// and `name` finds the text for a number.
pub fn super_souls(
    items: Result<Vec<u8>, String>,
    fighters: &[Fighter],
    camera: Option<&CameraFiles>,
    name: impl Fn(u16) -> Option<String>,
) -> Vec<(u32, Souls)> {
    let items = match items {
        Ok(items) => items,
        Err(e) => {
            log::warn!("no Super Souls: {e}");
            return Vec::new();
        }
    };
    let item = |number| {
        let soul = SuperSoul::parse(&items, number, &name)
            .inspect_err(|e| log::warn!("{SUPER_SOUL_PATH}: {e}"))
            .ok()?;
        if soul.is_none() {
            log::warn!("there is no Super Soul {number}");
        }
        soul
    };
    let souls = |f: &Fighter| {
        let own = || match f.outfit() {
            Some(outfit) => outfit.super_soul,
            None => camera?.super_soul(&f.code, f.costume),
        };
        let number = f.super_soul.or_else(own);
        let race = f.created.as_ref().map(|character| character.race);
        let souls = Souls {
            own: number.and_then(item).map(Arc::new),
            race: race.and_then(|race| item(race.trait_item())),
        };
        (souls.own.is_some() || souls.race.is_some()).then_some(souls)
    };
    (0..)
        .zip(fighters.iter().map(souls))
        .filter_map(|(id, souls)| Some((id, souls?)))
        .collect()
}

/// Which skills each costume has.
pub struct SkillList {
    pub list: CustomSkillFile,
    chara_model: Vec<u8>,
}

impl SkillList {
    pub fn new(list: Result<Vec<u8>, String>, chara_model: &[u8]) -> Option<Self> {
        let load = || {
            Ok::<_, String>(Self {
                list: CustomSkillFile::parse(&list?)
                    .map_err(|e| format!("{CUSTOM_SKILL_PATH}: {e}"))?,
                chara_model: chara_model.to_vec(),
            })
        };
        load().inspect_err(|e| log::warn!("no skills: {e}")).ok()
    }

    fn add_to(&self, chara: &mut CharaDef, toc: &CpkToc, bcs: &Bcs, fighter: &Fighter) {
        let (models, preset) = (&self.chara_model, fighter.preset as i16);
        let mut others = fighter.others.clone();
        if let Some(outfit) = fighter.outfit() {
            others.ids = Some(outfit.skills);
        }
        let kind = |set: &u32| Some((*set, kind_of_part_set(*set as i16, "")?));
        chara.quest_forms = fighter.quest_forms.iter().filter_map(kind).collect();
        if let Err(e) = chara.add_skills(toc, &self.list, models, bcs, preset, &others) {
            log::warn!("{}: no skills: {e}", chara.code);
        }
    }

    /// The other characters that the awoken skill turns this one into: the
    /// code and the `.bcs` of each, for [`Self::add_form`].
    fn forms_of(&self, chara: &CharaDef) -> Vec<((i16, FormCharaRef), String, String)> {
        let forms = chara.form_chara_refs().into_iter();
        let found = forms.filter_map(|form| {
            let code = chara_model_code(&self.chara_model, form.1.chara).ok()??;
            let bcs = CharaFiles::find(&self.chara_model, &code).bcs;
            Some((form, code, bcs))
        });
        found.collect()
    }

    fn add_form(
        &self,
        chara: &mut CharaDef,
        toc: &CpkToc,
        form: (i16, FormCharaRef),
        code: &str,
        bcs: Result<Vec<u8>, String>,
    ) {
        let bcs = bcs.and_then(|b| Bcs::parse(&b).map_err(|e| e.to_string()));
        let added = bcs.and_then(|bcs| {
            chara
                .add_form_chara(toc, &self.list, &self.chara_model, form, code, &bcs)
                .map_err(|e| e.to_string())
        });
        match added {
            Ok(true) => {}
            Ok(false) => log::warn!("{}: its form {code} is not in the archive", chara.code),
            Err(e) => log::warn!("{}: no form {code}: {e}", chara.code),
        }
    }
}

/// Opens `data1.cpk`, which lies beside `data.cpk` and has the game's texts and
/// UI. Without it, skills show the short names of their files and the HUD is
/// plain text.
#[cfg(not(target_arch = "wasm32"))]
pub fn open_ui_cpk(cpk_path: &std::path::Path) -> Option<Archive> {
    open_beside(cpk_path, "data1.cpk", "skill names or HUD art")
}

/// Another of the game's archives, beside the first. `what` is missing
/// without it.
#[cfg(not(target_arch = "wasm32"))]
fn open_beside(cpk_path: &std::path::Path, name: &str, what: &str) -> Option<Archive> {
    Archive::open(&cpk_path.with_file_name(name))
        .inspect_err(|e| log::warn!("no {what}: {e}"))
        .ok()
}

/// The archives that sounds are read from.
/// Reads the voices of created characters on a thread of its own, to try them
/// out.
#[cfg(not(target_arch = "wasm32"))]
pub struct VoiceThread {
    wishes: std::sync::mpsc::Sender<String>,
}

#[cfg(not(target_arch = "wasm32"))]
impl VoiceThread {
    pub fn new(
        cpk_path: std::path::PathBuf,
        done: impl Fn(Arc<toki_audio::bank::Bank>) + Send + 'static,
    ) -> Self {
        let (wishes, wished) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut archives = Archives::of_voices(&cpk_path);
            while let Ok(code) = wished.recv() {
                let code = wished.try_iter().last().unwrap_or(code);
                let bank = sound_loader::load_voice(&mut archives, &code, voice_language());
                if let Some(bank) = pollster::block_on(bank) {
                    done(Arc::new(bank));
                }
            }
        });
        Self { wishes }
    }

    /// By [`voice_code`].
    pub fn load(&self, code: String) {
        // Fails only if the thread is gone.
        let _ = self.wishes.send(code);
    }
}

struct Archives(Vec<Archive>);

impl Archives {
    /// Those with the voices.
    #[cfg(not(target_arch = "wasm32"))]
    fn of_voices(cpk_path: &std::path::Path) -> Self {
        Self(
            open_beside(cpk_path, "data0.cpk", "voices")
                .into_iter()
                .collect(),
        )
    }

    fn with(&self, path: &str) -> Option<&Archive> {
        self.0.iter().find(|cpk| cpk.has(path))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl sound_loader::Source for Archives {
    async fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        (self.with(path)?.read(path))
            .inspect_err(|e| log::warn!("{path}: {e}"))
            .ok()
    }

    async fn read_part(&mut self, path: &str, part: std::ops::Range<u64>) -> Option<Vec<u8>> {
        (self.with(path)?.read_part(path, part))
            .inspect_err(|e| log::warn!("{path}: {e}"))
            .ok()
    }
}

#[cfg(target_arch = "wasm32")]
impl sound_loader::Source for Archives {
    async fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        (self.with(path)?.fetch(path).await)
            .inspect_err(|e| log::warn!("{path}: {e}"))
            .ok()
    }

    async fn read_part(&mut self, path: &str, part: std::ops::Range<u64>) -> Option<Vec<u8>> {
        (self.with(path)?.fetch_part(path, part).await)
            .inspect_err(|e| log::warn!("{path}: {e}"))
            .ok()
    }
}

fn skill_names(cpk: &Archive) -> SkillNames {
    use toki_formats::msg::MsgFile;

    SkillNames::new(SkillNames::PATHS.map(|p| {
        cpk.read(p)
            .and_then(|b| Ok(MsgFile::parse(&b)?))
            .inspect_err(|e| log::warn!("{p}: {e}"))
            .ok()
    }))
}

pub fn select_names(cpk: &Archive) -> SelectNames {
    SelectNames::new(SelectNames::PATHS.map(|path| {
        cpk.read(path)
            .and_then(|b| Ok(toki_formats::msg::MsgFile::parse(&b)?))
            .inspect_err(|e| log::warn!("{path}: {e}"))
            .ok()
    }))
}

fn gauge_art(cpk: &Archive) -> Option<GaugeArt> {
    let [ems, emb] =
        GaugeArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    GaugeArt::parse(&ems?, &emb?)
        .inspect_err(|e| log::warn!("no HUD art: {e}"))
        .ok()
}

/// What [`collect_vfx_targets`] finds.
pub struct VfxTargets {
    /// Bank and id of each package, and its `.eepk`.
    pub packages: Vec<((i16, i32), String)>,
    pub stage_vfx_id: i32,
    /// [`BattleBundle::fighter_vfx`].
    pub fighters: Vec<(u32, Option<i16>, u32, u32, i32)>,
    /// [`BattleBundle::skill_vfx`].
    pub skills: Vec<(i32, (i16, i32))>,
}

fn lock_cursor_art(cpk: &Archive) -> Option<LockCursorArt> {
    let [ems, emb] =
        LockCursorArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    LockCursorArt::parse(&ems?, &emb?)
        .inspect_err(|e| log::warn!("no lock-on cursor: {e}"))
        .ok()
}

fn combo_counter_art(cpk: &Archive) -> Option<ComboCounterArt> {
    let [ems, emb] =
        ComboCounterArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    ComboCounterArt::parse(&ems?, &emb?)
        .inspect_err(|e| log::warn!("no combo counter: {e}"))
        .ok()
}

fn training_hud_art(cpk: &Archive) -> Option<TrainingHudArt> {
    let [ems, emb, font] =
        TrainingHudArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    TrainingHudArt::parse([&ems?, &emb?, &font?])
        .inspect_err(|e| log::warn!("no training displays: {e}"))
        .ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn cut_in_art(cpk: &Archive) -> Option<CutInArt> {
    let [iggy, iggytex] =
        CutInArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    CutInArt::parse(&iggy?, &iggytex?)
        .inspect_err(|e| log::warn!("no cut-ins: {e}"))
        .ok()
}

fn demo_text_art(cpk: &Archive) -> Option<DemoTextArt> {
    let mut files = Vec::new();
    for path in DemoTextArt::PATHS {
        let file = cpk.read(path).inspect_err(|e| log::warn!("{path}: {e}"));
        files.push(file.ok()?);
    }
    DemoTextArt::parse(std::array::from_fn(|i| &files[i][..]))
        .inspect_err(|e| log::warn!("\"READY?\" is drawn without the game's art: {e}"))
        .ok()
}

fn dual_hud_art(cpk: &Archive) -> Option<DualHudArt> {
    let [ems, emb, font, texts] =
        DualHudArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    DualHudArt::parse([&ems?, &emb?, &font?, &texts?])
        .inspect_err(|e| log::warn!("DUAL ultimates have no banner: {e}"))
        .ok()
}

fn split_line_art(cpk: &Archive) -> Option<SplitLineArt> {
    let [ems, emb] =
        SplitLineArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    SplitLineArt::parse([&ems?, &emb?])
        .inspect_err(|e| log::warn!("split pictures have no line: {e}"))
        .ok()
}

fn menu_art(cpk: &Archive) -> Option<MenuArt> {
    let mut files = Vec::new();
    for path in MenuArt::PATHS {
        let file = cpk.read(path).inspect_err(|e| log::warn!("{path}: {e}"));
        files.push(file.ok()?);
    }
    MenuArt::parse(std::array::from_fn(|i| &files[i][..]))
        .inspect_err(|e| log::warn!("the menu is drawn without the game's art: {e}"))
        .ok()
}

fn skill_palette_art(cpk: &Archive) -> Option<SkillPaletteArt> {
    let [ems, emb] =
        SkillPaletteArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    SkillPaletteArt::parse(&ems?, &emb?)
        .inspect_err(|e| log::warn!("no skill palette: {e}"))
        .ok()
}

fn scouter_art(cpk: &Archive) -> Option<ScouterArt> {
    let [ems, emb] =
        ScouterArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    ScouterArt::parse(&ems?, &emb?)
        .inspect_err(|e| log::warn!("no scouter art: {e}"))
        .ok()
}

/// How the pictures of the fighters are taken: `cut_ins` of everybody.
#[cfg(not(target_arch = "wasm32"))]
fn portraits(
    file: Result<Vec<u8>, String>,
    characters: &[(u32, CharaAsset)],
    created: &[(u32, Created)],
    camera: Option<&CameraFiles>,
    cut_ins: bool,
) -> Vec<(u32, PortraitKind, PortraitShot)> {
    let Some(camera) = camera.filter(|_| cut_ins || !created.is_empty()) else {
        return Vec::new();
    };
    let shot = |file: &[u8], code: &str, kind| {
        let model = chara_model_spec(&camera.chara_model, code).ok()??;
        let situation = match kind {
            PortraitKind::CutIn => model.cut_in,
            PortraitKind::HealthBar => model.portrait,
        };
        PortraitShot::parse(file, situation).ok()?
    };
    let file = match file {
        Ok(file) => file,
        Err(e) => {
            log::warn!("no pictures of the fighters: {e}");
            return Vec::new();
        }
    };
    let shots = characters.iter().flat_map(|(id, chara)| {
        let is_created = created.iter().any(|(c, _)| c == id);
        let kinds = [
            (PortraitKind::HealthBar, is_created),
            (PortraitKind::CutIn, cut_ins),
        ];
        let kinds = kinds.into_iter().filter(|(_, is_needed)| *is_needed);
        kinds.map(|(kind, _)| (*id, kind, &chara.code))
    });
    let shots = shots.filter_map(|(id, kind, code)| Some((id, kind, shot(&file, code, kind)?)));
    shots.collect()
}

/// Adds the pictures of the fighters to the bars.
fn add_portraits(
    art: &mut GaugeArt,
    cpk: &Archive,
    characters: &[(u32, CharaAsset)],
    created: &[(u32, Created)],
    camera: Option<&CameraFiles>,
) {
    let images = chara_images(cpk);
    for (fighter_id, chara) in characters {
        if created.iter().any(|(id, _)| id == fighter_id) {
            continue;
        }
        let Some(cms_id) = camera.and_then(|c| c.cms_id(&chara.code)) else {
            log::warn!("no portrait for {}: its number is unknown", chara.code);
            continue;
        };
        let path = CharaImages::texture_path(&chara.code);
        let kinds = chara.form_kinds();
        let ids = (cms_id, chara.costume);
        let added = cpk
            .read(&path)
            .map_err(|e| e.to_string())
            .and_then(|emb| art.read_portrait(*fighter_id, &images, ids, kinds, &emb));
        if let Err(e) = added {
            log::warn!("{path}: {e}");
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn quest_result_art(cpk: &Archive) -> Option<QuestResultArt> {
    let [iggy, iggytex, common] =
        QuestResultArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    QuestResultArt::parse(&iggy?, &iggytex?, &common?)
        .inspect_err(|e| log::warn!("the quest ends without a result: {e}"))
        .ok()
}

/// The box in which casts talk, with their names and pictures.
#[cfg(not(target_arch = "wasm32"))]
fn talk_art(
    cpk: &Archive,
    quest: &QuestFiles,
    camera: &CameraFiles,
    names: &SelectNames,
) -> Option<TalkArt> {
    let [ems, emb] =
        TalkArt::PATHS.map(|p| cpk.read(p).inspect_err(|e| log::warn!("{p}: {e}")).ok());
    let mut art = TalkArt::parse(&ems?, &emb?)
        .inspect_err(|e| log::warn!("nobody talks in the quest: {e}"))
        .ok()?;
    let images = chara_images(cpk);
    let mut pictures = HashMap::new();
    for talk in &quest.talks {
        let mut lines = Vec::new();
        for speech in talk {
            let look = (speech.speaker, speech.costume);
            let code = camera.code(speech.speaker).unwrap_or_default();
            let picture = *pictures.entry(look).or_insert_with(|| {
                let path = CharaImages::texture_path(&code);
                let picture = read_picture(cpk, &path, images.image(look.0, look.1, -1));
                let picture = picture.inspect_err(|e| log::warn!("{path}: {e}"));
                Some(art.add_picture(picture.ok()?))
            });
            lines.push(TalkLine {
                name: names.character(&code, speech.costume),
                text: speech.text.clone(),
                picture,
            });
        }
        art.talks.push(lines);
    }
    Some(art)
}

/// One picture of a `.emb`.
#[cfg(not(target_arch = "wasm32"))]
fn read_picture(cpk: &Archive, path: &str, index: usize) -> Result<RgbaImage, String> {
    let file = cpk.read(path).map_err(|e| e.to_string())?;
    let pictures = Emb::parse(&file).map_err(|e| e.to_string())?.entries;
    let picture = (pictures.get(index)).ok_or_else(|| format!("no picture {index}"))?;
    decode_dds(&picture.data).map_err(|e| e.to_string())
}

/// Which picture each character has.
fn chara_images(cpk: &Archive) -> CharaImages {
    let mut images = CharaImages::default();
    for path in CharaImages::paths() {
        if let Err(e) = cpk.read(&path).and_then(|b| Ok(images.add(&b)?)) {
            log::warn!("{path}: {e}");
        }
    }
    images
}

/// Computes which `.eepk` packages to load for a battle (`BTL_CMN`, `BTL_AURA`,
/// active stage `BG_*` and what its objects show, any character `.eepk` listed in
/// `vfx_spec.ers`, and those of the skills).
pub fn collect_vfx_targets(
    ers: Option<&ErsFile>,
    stage: Option<&StageAsset>,
    characters: &[(u32, CharaAsset)],
    camera: Option<&CameraFiles>,
) -> VfxTargets {
    let mut targets: Vec<((i16, i32), String)> = Vec::new();
    let cmn_path = ers
        .and_then(|e| e.find(0, 0))
        .map(|e| e.cpk_path())
        .unwrap_or_else(|| "data/vfx/cmn/BTL_CMN.eepk".to_owned());
    targets.push(((0, 0), cmn_path));

    let aura_path = ers
        .and_then(|e| e.find(0, 1))
        .map(|e| e.cpk_path())
        .unwrap_or_else(|| "data/vfx/cmn/BTL_AURA.eepk".to_owned());
    targets.push(((0, 1), aura_path));

    let mut stage_vfx_id = -1i32;
    if let Some(stage) = stage
        && let Some(entry) = ers.and_then(|e| e.find_by_name(1, &stage.code))
    {
        stage_vfx_id = entry.id as i32;
        targets.push(((1, stage_vfx_id), entry.cpk_path()));
    }
    // What the objects of the stage show: mist, spray, fireflies.
    let stage_effects = stage.map_or(&[][..], |stage| &stage.effects);
    for stage_effect in stage_effects {
        let entry = ers.and_then(|e| match stage_effect.effect.package {
            Some(id) => e.find(STAGE_OBJECT_BANK as usize, id),
            None => e.find_by_name(STAGE_OBJECT_BANK as usize, &stage?.code),
        });
        let Some(entry) = entry else {
            continue;
        };
        let id = i32::from(entry.id);
        if stage_effect.effect.package.is_none() && stage_vfx_id < 0 {
            stage_vfx_id = id;
        }
        if !targets.iter().any(|(k, _)| *k == (STAGE_OBJECT_BANK, id)) {
            targets.push(((STAGE_OBJECT_BANK, id), entry.cpk_path()));
        }
    }

    // Whoever a fighter can be in this battle.
    let all: Vec<(u32, Option<i16>, &CharaAsset)> = characters
        .iter()
        .flat_map(|(id, chara)| {
            let forms = chara.form_charas.iter();
            let forms = forms.map(|(stage, form)| (*id, Some(*stage), form));
            std::iter::once((*id, None, chara)).chain(forms)
        })
        .collect();
    let mut fighter_vfx = Vec::new();
    for &(fighter_id, stage, chara) in &all {
        let cms_id = camera.and_then(|c| c.cms_id(&chara.code)).unwrap_or(0);
        let chara_entry = ers
            .and_then(|e| e.find(2, cms_id as u16))
            .or_else(|| ers.and_then(|e| e.find_by_name(2, &chara.code)));
        let chara_vfx_id = if let Some(entry) = chara_entry {
            let id = entry.id as i32;
            if !targets.iter().any(|(k, _)| *k == (2, id)) {
                targets.push(((2, id), entry.cpk_path()));
            }
            id
        } else {
            -1
        };
        fighter_vfx.push((fighter_id, stage, cms_id, chara.costume, chara_vfx_id));
    }

    // Skills bring their own.
    let mut skill_vfx = Vec::new();
    for skill in all.iter().flat_map(|(.., c)| c.all_skills()) {
        let Some(path) = &skill.def.eepk else {
            continue;
        };
        let category = BacProjectile::category_of(skill.def.kind_index);
        let key = (i16::from(category), i32::from(skill.def.spec.number));
        skill_vfx.push((i32::from(skill.def.spec.id), key));
        if !targets.iter().any(|(k, _)| *k == key) {
            targets.push((key, path.clone()));
        }
    }

    // Other packages that the moves name.
    if let Some(ers) = ers {
        for (.., chara) in &all {
            for (bank, id) in named_packages(chara) {
                let key = (bank, i32::from(id));
                if let Some(entry) = ers.find(bank as usize, id)
                    && !targets.iter().any(|(k, _)| *k == key)
                {
                    targets.push((key, entry.cpk_path()));
                }
            }
        }
    }

    VfxTargets {
        packages: targets,
        stage_vfx_id,
        fighters: fighter_vfx,
        skills: skill_vfx,
    }
}

/// The packages that the effects of a character's moves, shots and hits name by their id. The banks of
/// the stage and of the skills go another way (`Vfx::Manager::Play`).
fn named_packages(chara: &CharaAsset) -> Vec<(i16, u16)> {
    let mut found = Vec::new();
    let skills = || chara.all_skills();
    let bacs = [&chara.bac, &chara.cmn_bac].into_iter();
    for bac in bacs
        .chain(skills().flat_map(|s| [&s.bac, &s.form_bac]))
        .flatten()
    {
        let items = bac.entries.iter().flat_map(|e| &e.types);
        for item in items {
            if let BacTypeItems::Effect(effects) = item {
                found.extend(effects.iter().map(|e| (i32::from(e.bank), e.skill_id)));
            }
        }
    }
    let bsas = std::iter::once(&chara.cmn_bsa).chain(skills().map(|s| &s.bsa));
    for entry in bsas.flatten().flat_map(|bsa| bsa.entries.iter().flatten()) {
        let starts = entry.effect_starts().iter();
        found.extend(starts.map(|e| (i32::from(e.item.bank), i32::from(e.item.package_id))));
        let stage = entry.stage_effects.iter();
        found.extend(stage.map(|e| (i32::from(e.bank), i32::from(e.package_id))));
        // What a barrier shows for a shot that it ends.
        if !entry.reflects().is_empty() {
            found.push((0, 6));
        }
    }
    let bdms = [&chara.bdm, &chara.cmn_bdm, &chara.cmn_shot_bdm].into_iter();
    let skill_bdms = skills().flat_map(|s| [&s.bdm, &s.shot_bdm]);
    for bdm in bdms.chain(skill_bdms).flatten() {
        for data in bdm.entries.iter().flat_map(|e| &e.sub_entries) {
            for slot in data.hit_effects() {
                if slot.effect_id >= 0 {
                    found.push((slot.bank, i32::from(slot.package_id)));
                }
            }
            // `Mob::Func0E1C30` plays its own effects for these two from the package 6.
            if matches!(data.damage_type, 0x20 | 0x21) {
                found.push((0, 6));
            }
        }
    }
    found.sort_unstable();
    found.dedup();
    found
        .into_iter()
        .filter(|(bank, id)| !matches!((bank, id), (1 | 3, _) | (2 | 11, ..0)))
        .filter_map(|(bank, id)| Some((i16::try_from(bank).ok()?, u16::try_from(id.max(0)).ok()?)))
        .filter(|(bank, _)| *bank >= 0)
        .collect()
}

/// Simulation parameters derived from a loaded stage.
#[derive(Clone)]
pub struct StageSetup {
    pub terrain: Terrain,
    pub arena_radius: f32,
    pub ceiling: f32,
    pub camera: CameraStage,
}

pub fn prepare(asset: &StageAsset) -> StageSetup {
    let solid = asset
        .collision
        .triangles
        .iter()
        .filter(|t| layer::is_solid(t.layer))
        .map(|t| (t.vertices, t.layer, t.material));
    let camera = StageMesh::new(asset.collision.on_layers(layer::stops_camera));
    let camera = CameraStage::new(&asset.code, camera);
    if let Some(mesh) = StageMesh::with_materials(solid) {
        let mesh = mesh.with_ring_out(toki_formats::stage_list::has_ring_out(&asset.code));
        log::info!("Stage collision: {} triangles", mesh.triangle_count());
        // The map's own walls bound the arena; these only catch escapes.
        let (min, max) = mesh.bounds();
        let corner = min.abs().max(max.abs());
        return StageSetup {
            arena_radius: glam::Vec2::new(corner.x, corner.z).length(),
            ceiling: max.y,
            terrain: Terrain::Mesh(mesh),
            camera,
        };
    }
    log::warn!(
        "stage {} has no collision data; using its visible floor",
        asset.code
    );

    let n = (GRID_HALF_EXTENT * 2.0 / GRID_CELL) as usize;
    let min = -GRID_HALF_EXTENT;
    let heights = asset
        .sample_heights(min, min, GRID_CELL, n, n, 40.0)
        .into_iter()
        .map(|h| h.unwrap_or(VOID_FLOOR))
        .collect();

    StageSetup {
        terrain: Terrain::Heights(Heightfield {
            min_x: min,
            min_z: min,
            cell: GRID_CELL,
            cols: n,
            rows: n,
            heights,
            fallback: VOID_FLOOR,
        }),
        arena_radius: 250.0,
        ceiling: 200.0,
        camera,
    }
}

/// Stages in a local CPK that can be loaded.
#[cfg(not(target_arch = "wasm32"))]
pub fn list_stages_in_cpk(cpk_path: &std::path::Path) -> Result<Vec<StageChoice>, String> {
    let cpk = Archive::open(cpk_path)?;
    Ok(available_stages(&cpk.toc))
}

/// Whether the shaders of the enhanced water are in this file.
fn is_enhanced(path: &str) -> bool {
    path.to_ascii_lowercase().ends_with(ENHANCED_WATER_FILE)
}

/// The shader archives to read, in load order. The first file with a shader
/// wins, so the enhanced water goes before the plain archives.
fn shader_paths(toc: &CpkToc) -> Vec<&str> {
    let all = || toc.entries.iter().map(|e| e.path.as_str());
    let enhanced = toki_render::graphics::enhanced()
        .then(|| all().find(|p| is_enhanced(p)))
        .flatten();
    enhanced.into_iter().chain(archive_paths(all())).collect()
}

/// The game's shaders, unless they are switched off.
fn game_shaders(cpk: &Archive) -> Option<Arc<ShaderArchive>> {
    /// Those that were read last, from which files of which archive.
    type Last = (Arc<CpkToc>, Vec<String>, Arc<ShaderArchive>);
    static LAST: Mutex<Option<Last>> = Mutex::new(None);

    if !game_shaders_enabled() {
        return None;
    }
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    // The enhanced graphics have one more.
    let paths: Vec<String> = shader_paths(&cpk.toc)
        .into_iter()
        .map(str::to_owned)
        .collect();
    if let Some((toc, files, shaders)) = &*last
        && Arc::ptr_eq(toc, &cpk.toc)
        && *files == paths
    {
        return Some(shaders.clone());
    }
    let files = cpk.read_all(paths.clone());
    #[cfg(target_arch = "wasm32")]
    if cpk.has_missed() {
        return None;
    }
    let files = files.iter().map(|(path, file)| {
        let file = file.as_ref().map(|f| &f[..]);
        (path.as_str(), file.map_err(|e| e.to_string()))
    });
    let shaders = Arc::new(shader_archive(files)?);
    *last = Some((cpk.toc.clone(), paths, shaders.clone()));
    Some(shaders)
}

/// Reads and assembles a stage plus default fighters (Goku vs Vegeta) from a local CPK.
/// `teams` says how many of the fighters are in each team, in their order.
/// `music` is a cue to play instead of the stage's own. A `quest`
/// brings its own stage and opponents; the `fighters` are those of
/// the players then, all in one team.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_battle_from_cpk(
    cpk_path: &std::path::Path,
    code: &str,
    fighters: &[Fighter],
    teams: Vec<usize>,
    music: Option<u32>,
    quest: Option<&ChosenQuest>,
) -> Result<BattleBundle, String> {
    let start = std::time::Instant::now();
    let cpk = &Archive::open(cpk_path)?;
    let ui_cpk = &open_ui_cpk(cpk_path);
    let ui_cpk = ui_cpk.as_ref();
    let quest = quest.map(|quest| read_quest(cpk, ui_cpk, quest));
    let quest = quest.transpose()?;
    let others = quest.iter().flat_map(|q| &q.others);
    let all: Vec<Fighter> = (fighters.iter())
        .chain(others.map(|other| &other.fighter))
        .cloned()
        .collect();
    let (players, fighters) = (fighters.len(), &all[..]);
    let stage = quest.as_ref().map(|q| q.stage.clone());
    let code = stage.as_deref().unwrap_or(code);

    std::thread::scope(|scope| {
        // Nothing here waits for anything else.
        let stage = scope.spawn(|| load_stage(cpk, code));
        let shaders = scope.spawn(|| game_shaders(cpk));
        let lock_cursor_art = scope.spawn(|| ui_cpk.and_then(lock_cursor_art));
        let combo_counter_art = scope.spawn(|| ui_cpk.and_then(combo_counter_art));
        let training_hud_art = scope.spawn(|| ui_cpk.and_then(training_hud_art));
        let demo_text_art = scope.spawn(|| ui_cpk.and_then(demo_text_art));
        let dual_hud_art = scope.spawn(|| ui_cpk.and_then(dual_hud_art));
        let split_line_art = scope.spawn(|| ui_cpk.and_then(split_line_art));
        let cut_in_art = scope.spawn(|| ui_cpk.and_then(cut_in_art));
        let menu_art = scope.spawn(|| ui_cpk.and_then(menu_art));
        let skill_palette_art = scope.spawn(|| ui_cpk.and_then(skill_palette_art));
        let scouter_art = scope.spawn(|| ui_cpk.and_then(scouter_art));
        let gauge_art = scope.spawn(|| ui_cpk.and_then(gauge_art));
        let names = scope.spawn(|| {
            let names = ui_cpk.map(select_names)?;
            let name = |f: &Fighter| match &f.created {
                Some(character) => character.name.clone(),
                None => names.character(&f.code, f.costume),
            };
            let shown = (0..).zip(fighters.iter().map(name)).collect();
            Some((shown, names))
        });
        let read = |p| cpk.read(p).map_err(|e| format!("{p}: {e}"));
        let wardrobe = match fighters.iter().any(|f| f.created.is_some()) {
            true => Wardrobe::load(|path| cpk.read(path).ok()).map_err(|e| e.to_string())?,
            false => Wardrobe::default(),
        };
        let created = &created(fighters, &wardrobe);
        let mut characters = load_characters(cpk, ui_cpk, &wardrobe, fighters)?;
        if let Some(quest) = &quest {
            let motions = event_motions(
                [ACTIONS_PATH, POSES_PATH, CAMERAS_PATH].map(read),
                &quest.motions(),
            );
            for index in quest.actors() {
                if let Some((_, actor)) = characters.get_mut(players + index) {
                    actor.event_motions.clone_from(&motions);
                }
            }
        }
        let camera = CameraFiles::new(CameraFiles::PATHS.map(read));
        let cut_in_art = joined(cut_in_art);
        let portraits = portraits(
            read(PORTRAIT_PATH),
            &characters,
            created,
            camera.as_ref(),
            cut_in_art.is_some(),
        );
        let ai = AiFiles::new(AiFiles::PATHS.map(read));
        let power_ups = power_ups(power_up::PATHS.map(read));
        let duals = duals(combination::PATHS.map(read));
        let (names, texts) = joined(names).unzip();
        let soul_name = |number| {
            texts
                .as_ref()
                .and_then(|t: &SelectNames| t.super_soul(number))
        };
        let mut super_souls =
            super_souls(read(SUPER_SOUL_PATH), fighters, camera.as_ref(), soul_name);
        if quest.is_some() {
            // An opponent in a quest only has one that the quest gives it.
            super_souls.retain(|(id, _)| {
                let index = *id as usize;
                index < players || fighters[index].super_soul.is_some()
            });
        }

        let talk_files = quest.as_ref().zip(camera.as_ref()).zip(ui_cpk);
        let talk_art = talk_files
            .and_then(|((quest, camera), cpk)| talk_art(cpk, quest, camera, texts.as_ref()?));
        let quest_result_art = (quest.as_ref().and(ui_cpk)).and_then(quest_result_art);

        let ers = cpk.read(VFX_SPEC_PATH).ok();
        let ers = ers.and_then(|b| ErsFile::parse(&b).ok());
        let mut archives = Archives(vec![Archive::open(cpk_path)?]);
        (archives.0).extend(open_beside(cpk_path, "data0.cpk", "voices"));
        let (sounds, gauge_art, (stage, setup), vfx) = std::thread::scope(|scope| {
            let (characters, camera) = (&characters, camera.as_ref());
            let spoken = quest.as_ref();
            let sounds = scope.spawn(move || {
                let language = voice_language();
                let who = sound_loader::Who {
                    characters,
                    created,
                    camera,
                };
                let sounds = sound_loader::load(&mut archives, code, who, language, music, spoken);
                pollster::block_on(sounds)
            });
            let gauge_art = scope.spawn(move || {
                let mut art = joined(gauge_art)?;
                add_portraits(&mut art, ui_cpk?, characters, created, camera);
                Some(art)
            });
            let stage = joined(stage)?;
            let vfx = collect_vfx_targets(ers.as_ref(), Some(&stage), characters, camera);
            let load = |(key, path): &((i16, i32), String)| load_vfx_package(cpk, *key, path);
            let (setup, packages) = std::thread::scope(|scope| {
                let setup = scope.spawn(|| prepare(&stage));
                let packages = in_parallel(&vfx.packages, load);
                (joined(setup), packages)
            });
            let art = joined(gauge_art);
            Ok::<_, String>((joined(sounds), art, (stage, setup), (vfx, packages)))
        })?;
        let (vfx, vfx_packages) = vfx;
        let nav_path = nav_path(code);
        let nav_mesh = (cpk.has(&nav_path))
            .then(|| cpk.read(&nav_path).map_err(|e| format!("{nav_path}: {e}")))
            .and_then(parse_nav_mesh);
        let aura_setting = cpk.read(AURA_SETTING_PATH).ok();
        let screen_effects = cpk.read(SCREEN_EFFECTS_PATH).ok();
        let common_lighting = cpk.read(scouter::FILTER_PATH).ok();
        let bundle = BattleBundle {
            stage,
            setup,
            teams,
            quest,
            characters,
            names: names.unwrap_or_default(),
            camera,
            ai,
            power_ups,
            duals,
            super_souls,
            created: self::created(fighters, &wardrobe),
            nav_mesh,
            shaders: joined(shaders),
            saved_shaders: crate::shader_store::load(),
            vfx_packages: vfx_packages.into_iter().flatten().collect(),
            aura_setting: aura_setting.and_then(|b| AurFile::parse(&b).ok()),
            screen_effects: screen_effects.and_then(|b| BpeFile::parse(&b).ok()),
            stage_vfx_id: vfx.stage_vfx_id,
            fighter_vfx: vfx.fighters,
            skill_vfx: vfx.skills,
            gauge_art,
            portraits,
            cut_in_art,
            lock_cursor_art: joined(lock_cursor_art),
            combo_counter_art: joined(combo_counter_art),
            training_hud_art: joined(training_hud_art),
            demo_text_art: joined(demo_text_art),
            dual_hud_art: joined(dual_hud_art),
            split_line_art: joined(split_line_art),
            talk_art,
            quest_result_art,
            menu_art: joined(menu_art),
            skill_palette_art: joined(skill_palette_art),
            scouter_art: joined(scouter_art),
            common_lighting: common_lighting.and_then(|b| Spm::parse(&b).ok()),
            hud_font: toki_render::hud_font::own_font(cpk_path),
            sounds,
        };
        log::info!("Read the battle in {:.1?}", start.elapsed());
        Ok(bundle)
    })
}

/// What casts do in the scenes.
#[cfg(not(target_arch = "wasm32"))]
fn event_motions(files: [Result<Vec<u8>, String>; 3], ids: &[i32]) -> Option<Arc<EventMotions>> {
    let [actions, poses, cameras] = files;
    let motions =
        (|| EventMotions::parse(&actions?, &poses?, &cameras?, ids).map_err(|e| e.to_string()))();
    let motions = motions.inspect_err(|e| log::warn!("nobody moves in the quest's scenes: {e}"));
    motions.ok().map(Arc::new)
}

#[cfg(not(target_arch = "wasm32"))]
fn read_quest(
    cpk: &Archive,
    texts: Option<&Archive>,
    quest: &ChosenQuest,
) -> Result<QuestFiles, String> {
    let read = |path: &str| cpk.read(path).map_err(|e| format!("{path}: {e}"));
    let models = read(CHARA_MODEL_PATH)?;
    let skills = SkillList::new(read(CUSTOM_SKILL_PATH), &models);
    let chara = |code: &str| Some(chara_model_spec(&models, code).ok()??.id);
    QuestFiles::read(cpk, texts, quest, skills.as_ref().map(|s| &s.list), chara)
}

/// The result of a thread, or its panic.
#[cfg(not(target_arch = "wasm32"))]
fn joined<T>(thread: std::thread::ScopedJoinHandle<'_, T>) -> T {
    (thread.join()).unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

pub fn load_stage(cpk: &Archive, code: &str) -> Result<StageAsset, String> {
    use toki_formats::fmp::Fmp;
    use toki_formats::stage::{
        StageDef, build_stage, combination_map_path, eve_map_path, map_path, quest_map_path,
    };

    let mp = map_path(code);
    let mut def = if cpk.has(&mp) {
        let map_bytes = cpk.read(&mp).map_err(|e| e.to_string())?;
        let fmp = Fmp::parse(&map_bytes).map_err(|e| e.to_string())?;
        StageDef::from_fmp(code, &fmp)
    } else {
        StageDef::resolve(&cpk.toc, code).ok_or_else(|| format!("stage {code} not found"))?
    };
    let read = |path: String| Fmp::parse(&cpk.read(&path).ok()?).ok();
    for path in [eve_map_path(code), quest_map_path(code)] {
        if let Some(fmp) = read(path) {
            def.add_markers_from_fmp(&fmp);
        }
    }
    if let Some(fmp) = read(combination_map_path(code)) {
        def.add_dual_places(&fmp);
    }

    let mut files = required_files(cpk, def.required_paths())?;
    let mut optional = def.optional_paths();
    optional.retain(|path| cpk.has(path));
    for (path, file) in cpk.read_all(optional) {
        match file {
            Ok(bytes) => _ = files.insert(path, bytes),
            Err(e) => log::warn!("{path}: {e}"),
        }
    }
    build_stage(&def, &|p: &str| files.get(p).map(Vec::as_slice)).map_err(|e| e.to_string())
}

/// Reads files that all have to be there.
pub fn required_files(
    cpk: &Archive,
    paths: Vec<String>,
) -> Result<HashMap<String, Vec<u8>>, String> {
    let files = cpk.read_all(paths).into_iter();
    files
        .map(|(path, file)| match file {
            Ok(bytes) => Ok((path, bytes)),
            Err(e) => Err(format!("{path}: {e}")),
        })
        .collect()
}

/// Lists the files of a fighter and its skills. None if it is not there.
pub fn resolve_fighter(
    cpk: &Archive,
    models: &[u8],
    skills: Option<&SkillList>,
    wardrobe: &Wardrobe,
    fighter: &Fighter,
) -> Option<CharaDef> {
    let (code, costume) = (fighter.code.as_str(), fighter.costume);
    let files = CharaFiles::find(models, code);
    let bcs_path = files.bcs.clone();
    let bcs = cpk.read(&bcs_path).and_then(|b| Ok(Bcs::parse(&b)?));
    let bcs = bcs.inspect_err(|e| log::warn!("{bcs_path}: {e}")).ok()?;
    let def = match fighter.look(wardrobe) {
        Some(look) => CharaDef::resolve_avatar(&cpk.toc, code, files, &look, &bcs),
        None => CharaDef::resolve(&cpk.toc, code, files, costume, &bcs),
    };
    let Some(mut def) = def else {
        log::warn!("Character {code}_{costume:03} not found in CPK");
        return None;
    };
    if let Some(skills) = skills {
        skills.add_to(&mut def, &cpk.toc, &bcs, fighter);
        for (form, code, path) in skills.forms_of(&def) {
            let bcs = cpk.read(&path).map_err(|e| e.to_string());
            skills.add_form(&mut def, &cpk.toc, form, &code, bcs);
        }
    }
    Some(def)
}

/// The fighters with their number. Leaves out those that cannot be built.
pub fn load_characters(
    cpk: &Archive,
    ui_cpk: Option<&Archive>,
    wardrobe: &Wardrobe,
    fighters: &[Fighter],
) -> Result<Vec<(u32, CharaAsset)>, String> {
    use toki_formats::chara::{COMMON_EANS, build_character_sharing};

    let read = |path: &str| cpk.read(path).map_err(|e| e.to_string());
    let models = read(CHARA_MODEL_PATH)?;
    let skills = SkillList::new(read(CUSTOM_SKILL_PATH), &models);
    let skill_names = ui_cpk.map(skill_names).unwrap_or_default();
    // Those of every character are large, so all of them share one copy.
    let eans = SharedEans::default();
    let common = COMMON_EANS.iter().filter(|path| cpk.has(path));
    let common = required_files(cpk, common.map(|path| path.to_string()).collect())?;
    let load = |fighter: &Fighter| {
        let (code, costume) = (fighter.code.as_str(), fighter.costume);
        let Some(def) = resolve_fighter(cpk, &models, skills.as_ref(), wardrobe, fighter) else {
            return Ok(None);
        };
        let mut paths = def.required_paths();
        paths.retain(|path| !common.contains_key(path));
        let files = required_files(cpk, paths)?;
        let file = |p: &str| files.get(p).or_else(|| common.get(p)).map(Vec::as_slice);
        match build_character_sharing(&def, &file, &eans) {
            Ok(mut asset) => {
                asset.name_skills(&skill_names);
                Ok(Some(asset))
            }
            Err(err) => {
                log::warn!("Failed to build {code}_{costume:03}: {err}");
                Ok(None)
            }
        }
    };
    let characters: Result<Vec<_>, String> = in_parallel(fighters, load).into_iter().collect();
    let numbered = (0..).zip(characters?);
    Ok(numbered.filter_map(|(id, c)| Some((id, c?))).collect())
}

pub fn load_vfx_package(cpk: &Archive, key: (i16, i32), path: &str) -> Option<VfxPackageAsset> {
    let Ok(eepk) = cpk.read(path) else {
        log::warn!("VFX package not found: {path}");
        return None;
    };
    let Ok(eepk) = EepkFile::parse(&eepk) else {
        log::warn!("VFX package failed to parse: {path}");
        return None;
    };
    let mut paths = package_dependency_paths(&eepk, path);
    paths.retain(|p| cpk.has(p));
    let files: HashMap<_, _> = (cpk.read_all(paths).into_iter())
        .filter_map(|(path, file)| Some((path, file.ok()?)))
        .collect();
    let file = |p: &str| files.get(p).map(Vec::as_slice);
    Some(build_vfx_package(key, path, eepk, &file))
}

/// The page of an account with thousands of games is far smaller.
const MOST_PAGE_BYTES: u64 = 16 << 20;

/// Looks beside the archive for the page with what somebody owns on Steam
/// ([`OwnedDlc`]). Browsers save it under different names.
#[cfg(not(target_arch = "wasm32"))]
pub fn owned_dlc(cpk_path: &std::path::Path) -> OwnedDlc {
    let folder = cpk_path.parent().filter(|p| !p.as_os_str().is_empty());
    let folder = folder.unwrap_or(std::path::Path::new("."));
    let pages = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let pages = pages.filter(|file| {
        let path = file.path();
        let ending = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        ["json", "txt", "htm", "html"]
            .iter()
            .any(|e| ending.eq_ignore_ascii_case(e))
            && file
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() < MOST_PAGE_BYTES)
    });
    let read = |file: std::fs::DirEntry| {
        let page = std::fs::read(file.path()).ok()?;
        OwnedDlc::parse(&String::from_utf8_lossy(&page))
    };
    match pages.filter_map(read).max_by_key(OwnedDlc::packs) {
        Some(owned) => {
            log::info!("{} packs of downloadable content are owned", owned.packs());
            owned
        }
        None => {
            log::info!(
                "no list of what is owned on Steam beside data.cpk, so no downloadable content"
            );
            OwnedDlc::default()
        }
    }
}

/// What the character and stage select needs: what there is to choose from, its
/// art, and what else every menu takes from a battle's bundle.
pub struct SelectBundle {
    pub roster: Roster,
    /// What created characters can have. None if a file is missing.
    #[cfg(not(target_arch = "wasm32"))]
    pub catalog: Option<Arc<Catalog>>,
    pub art: SelectArt,
    pub menu_art: Option<MenuArt>,
    #[cfg(not(target_arch = "wasm32"))]
    pub hud_font: Option<HudFont>,
    pub sounds: BattleBanks,
    pub shaders: Option<Arc<ShaderArchive>>,
    pub saved_shaders: WgslCache,
    /// The light on the character that is shown.
    pub lighting: StageLighting,
    /// Empty if a file is missing.
    #[cfg(not(target_arch = "wasm32"))]
    pub quests: Vec<QuestCard>,
}

/// Has the lighting files of the menus' characters, like a stage.
const MENU_LIGHTING: &str = "CHR";

/// The slots of the skills in the order of the character screen: RT with Y, X,
/// B and A, then both triggers with Y, X, A and B.
pub const SKILL_ROWS: [usize; 8] = [1, 0, 2, 3, 5, 4, 6, 8];

/// What there is to choose from. Without created characters, which come from
/// the player's folder.
fn read_roster(
    cpk: &Archive,
    ui: &Archive,
    names: &SelectNames,
    owned: &OwnedDlc,
) -> Result<Roster, String> {
    let read = |cpk: &Archive, path: &str| cpk.read(path).map_err(|e| format!("{path}: {e}"));
    let table = read(cpk, SelectTable::PATH)?;
    let table = SelectTable::parse(&table).map_err(|e| format!("{}: {e}", SelectTable::PATH))?;
    let models = read(cpk, CHARA_MODEL_PATH)?;
    let table = table.filtered(|c| {
        let has_files = || {
            let files = CharaFiles::find(&models, &c.code);
            cpk.has(&files.bcs)
        };
        owned.opens(c.keys) && !c.is_hidden && !c.is_created() && has_files()
    });
    let skill_names = skill_names(ui);
    let skills = read(cpk, CUSTOM_SKILL_PATH);
    let skills = skills.and_then(|b| CustomSkillFile::parse(&b).map_err(|e| e.to_string()));
    let skills = skills
        .inspect_err(|e| log::warn!("{CUSTOM_SKILL_PATH}: {e}"))
        .unwrap_or_default();
    let [specs, levels, setting, super_souls] = [
        CHARA_SPEC_PATH,
        LEVEL_PARAM_PATH,
        BATTLE_SETTING_PATH,
        SUPER_SOUL_PATH,
    ]
    .map(|path| read(cpk, path).inspect_err(|e| log::warn!("{e}")))
    .map(Result::unwrap_or_default);
    let details = |c: &SelectCostume| {
        let model = chara_model_spec(&models, &c.code).ok().flatten();
        let set = model.and_then(|m| skills.set(m.id, c.costume as i32, c.preset as i16));
        let name = |&slot: &usize| {
            let spec = skills.skill(slot, set?.skills[slot])?;
            Some(skill_names.of_slot(slot, spec)?.to_owned())
        };
        let super_soul = model.and_then(|m| super_soul(&specs, m.id, c.costume as i32).ok()?);
        let soul_name = || names.super_soul(super_soul_text(&super_souls, super_soul?).ok()??);
        let shown = SKILL_ROWS.iter().map(name).chain([soul_name()]);
        let files = [&specs[..], &levels, &setting, &super_souls];
        let chart = |id| stat_chart(files, id, c.costume as i32, FIGHTER_LEVEL).ok()?;
        Details {
            skills: shown.map(|n| n.unwrap_or_else(|| "---".into())).collect(),
            chart: model.and_then(|m| chart(m.id)),
            skill_ids: set.map(|set| set.skills),
            super_soul,
        }
    };
    let stages = select_stages(&cpk.toc, owned);
    let roster = Roster::new(&table, stages, names, details)
        .ok_or("no characters or stages to choose from")?;
    let songs = read(cpk, MUSIC_LIST_PATH);
    let songs = songs.and_then(|b| battle_songs(&b).map_err(|e| e.to_string()));
    let songs = songs
        .inspect_err(|e| log::warn!("{MUSIC_LIST_PATH}: {e}"))
        .unwrap_or_default();
    Ok(roster.with_songs(songs.iter().map(|s| (s.cue, names.song(*s))).collect()))
}

fn read_select_art(ui: &Archive) -> Result<SelectArt, String> {
    let mut files = required_files(ui, SelectArt::PATHS.map(str::to_owned).to_vec())?;
    let files = SelectArt::PATHS.map(|path| files.remove(path).unwrap_or_default());
    SelectArt::parse(std::array::from_fn(|i| &files[i][..]))
}

/// Reads the select screens out of `data.cpk` and `data1.cpk` beside it.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_select_from_cpk(cpk_path: &std::path::Path) -> Result<SelectBundle, String> {
    let cpk = Archive::open(cpk_path)?;
    let ui = Archive::open(&cpk_path.with_file_name("data1.cpk"))?;
    let read = |cpk: &Archive, path: &str| cpk.read(path).map_err(|e| format!("{path}: {e}"));
    let owned = owned_dlc(cpk_path);
    let names = select_names(&ui);
    let roster = read_roster(&cpk, &ui, &names, &owned)?;
    let models = read(&cpk, CHARA_MODEL_PATH)?;
    let chara = |code: &str| Some(chara_model_spec(&models, code).ok()??.id);
    let quests = quest_list::read_cards(&cpk, &ui, &names, chara)
        .inspect_err(|e| log::warn!("no list of quests: {e}"))
        .unwrap_or_default();

    let art = read_select_art(&ui)?;
    let menu_art = menu_art(&ui);
    let shaders = game_shaders(&cpk);
    let lighting = menu_lighting(&cpk);
    let start = web_time::Instant::now();
    let catalog = Catalog::load(|path| read(&cpk, path), |path| read(&ui, path), owned)
        .inspect_err(|e| log::warn!("no created characters: {e}"))
        .ok()
        .map(Arc::new);
    log::info!(
        "What characters can wear and learn read in {:.1?}",
        start.elapsed()
    );
    let mut archives = Archives(vec![cpk, ui]);
    archives
        .0
        .extend(open_beside(cpk_path, "data0.cpk", "voices"));
    Ok(SelectBundle {
        roster,
        catalog,
        art,
        menu_art,
        hud_font: toki_render::hud_font::own_font(cpk_path),
        sounds: pollster::block_on(sound_loader::load_menu(&mut archives, voice_language())),
        shaders,
        saved_shaders: crate::shader_store::load(),
        lighting,
        quests,
    })
}

fn menu_lighting(cpk: &Archive) -> StageLighting {
    let [toon, _] = environment_toon_paths(MENU_LIGHTING);
    let paths = [
        stage_spm_path(MENU_LIGHTING),
        toon,
        DYN_TOON_LIGHT_PATH.to_owned(),
    ];
    let files: Vec<_> = (paths.into_iter())
        .filter_map(|path| {
            let file = cpk.read(&path).inspect_err(|e| log::warn!("{path}: {e}"));
            Some((path, file.ok()?))
        })
        .collect();
    let file = |path: &str| {
        let (_, file) = files.iter().find(|(p, _)| p == path)?;
        Some(&file[..])
    };
    let mut warnings = Vec::new();
    let lighting = build_lighting(MENU_LIGHTING, &file, &mut warnings);
    for w in warnings {
        log::warn!("light of the character select: {w}");
    }
    lighting
}

/// The game's CPKs that were picked in the browser.
#[cfg(target_arch = "wasm32")]
pub struct WebFiles {
    /// `data.cpk`.
    pub data: Archive,
    /// `data1.cpk`, with the texts and the UI.
    ui: Archive,
    /// `data0.cpk`.
    voices: Option<Archive>,
    /// None without the page from Steam.
    owned: Option<Result<OwnedDlc, String>>,
}

#[cfg(target_arch = "wasm32")]
impl WebFiles {
    pub async fn open(files: WholeFiles) -> Result<Self, String> {
        let WholeFiles {
            data,
            ui,
            voices,
            owned,
        } = files;
        let owned = match owned {
            Some(file) => Some(read_owned_dlc(&file).await),
            None => None,
        };
        let voices = match voices {
            Some(file) => (Archive::open(file).await)
                .inspect_err(|e| log::warn!("no voices: {e}"))
                .ok(),
            None => None,
        };
        Ok(Self {
            data: Archive::open(data).await?,
            ui: Archive::open(ui).await?,
            voices,
            owned,
        })
    }

    /// What the menu says once they are open.
    pub fn about(&self) -> String {
        match &self.owned {
            Some(Ok(owned)) => format!(
                "The files are open, with {} of your DLC packs. Confirm to select others.",
                owned.packs()
            ),
            Some(Err(problem)) => format!("Opened without DLC: {problem}"),
            None => "The files are open. For your DLC, also select the .json from Steam's store."
                .to_owned(),
        }
    }

    /// Those with sounds.
    fn of_sounds(&self) -> Archives {
        let all = [&self.data, &self.ui].into_iter().chain(&self.voices);
        Archives(all.map(Archive::another).collect())
    }
}

/// Reads the page with what somebody owns on Steam.
#[cfg(target_arch = "wasm32")]
async fn read_owned_dlc(file: &web_sys::File) -> Result<OwnedDlc, String> {
    let name = file.name();
    let page = read_start(file, MOST_PAGE_BYTES).await;
    let page = page.inspect_err(|e| log::warn!("{name}: {e}"));
    let page = page.map_err(|_| format!("{name} can't be read."))?;
    OwnedDlc::parse(&String::from_utf8_lossy(&page))
        .ok_or_else(|| format!("{name} is not the list from Steam's store."))
}

/// Reads the select screens out of files picked in the browser. Created
/// characters are left out.
#[cfg(target_arch = "wasm32")]
pub async fn load_select_from_web(files: &WebFiles) -> Result<SelectBundle, String> {
    let (cpk, ui) = (&files.data.another(), &files.ui.another());
    let both = &[cpk, ui];
    let owned = match &files.owned {
        Some(Ok(owned)) => owned,
        _ => &OwnedDlc::default(),
    };
    let roster = complete(both, || read_roster(cpk, ui, &select_names(ui), owned));
    Ok(SelectBundle {
        roster: roster.await?,
        art: complete(&[ui], || read_select_art(ui)).await?,
        menu_art: complete(&[ui], || menu_art(ui)).await,
        sounds: sound_loader::load_menu(&mut files.of_sounds(), voice_language()).await,
        shaders: complete(&[cpk], || game_shaders(cpk)).await,
        saved_shaders: crate::shader_store::load().await,
        lighting: complete(&[cpk], || menu_lighting(cpk)).await,
    })
}

/// Reads and assembles a battle out of files picked in the browser, like
/// `load_battle_from_cpk`. The live pictures of the fighters are left out.
#[cfg(target_arch = "wasm32")]
pub async fn load_battle_from_web(
    files: &WebFiles,
    code: &str,
    fighters: &[Fighter],
    teams: Vec<usize>,
    music: Option<u32>,
) -> Result<BattleBundle, String> {
    let start = web_time::Instant::now();
    let (cpk, ui) = (&files.data.another(), &files.ui.another());
    let both = &[cpk, ui];
    let stage = complete(&[cpk], || load_stage(cpk, code)).await?;
    let wardrobe = Wardrobe::default();
    let characters = complete(both, || load_characters(cpk, Some(ui), &wardrobe, fighters));
    let characters = characters.await?;
    let optional = complete(both, || {
        let read = |p| cpk.read(p).map_err(|e| format!("{p}: {e}"));
        let camera = CameraFiles::new(CameraFiles::PATHS.map(read));
        let texts = select_names(ui);
        let names = fighters.iter().map(|f| texts.character(&f.code, f.costume));
        let soul_name = |number| texts.super_soul(number);
        let super_souls = super_souls(read(SUPER_SOUL_PATH), fighters, camera.as_ref(), soul_name);
        let nav_path = nav_path(code);
        let nav_mesh = (cpk.has(&nav_path))
            .then(|| cpk.read(&nav_path).map_err(|e| format!("{nav_path}: {e}")))
            .and_then(parse_nav_mesh);
        (
            (0..).zip(names).collect(),
            super_souls,
            nav_mesh,
            AiFiles::new(AiFiles::PATHS.map(read)),
            power_ups(power_up::PATHS.map(read)),
            duals(combination::PATHS.map(read)),
            camera,
        )
    });
    let (names, super_souls, nav_mesh, ai, power_ups, duals, camera) = optional.await;
    let only_ui = &[ui];
    let gauge_art = complete(only_ui, || {
        let mut art = gauge_art(ui)?;
        add_portraits(&mut art, ui, &characters, &[], camera.as_ref());
        Some(art)
    });
    let gauge_art = gauge_art.await;
    let shaders = complete(&[cpk], || game_shaders(cpk)).await;

    let ers = cpk.fetch(VFX_SPEC_PATH).await.ok();
    let ers = ers.and_then(|b| ErsFile::parse(&b).ok());
    let vfx = collect_vfx_targets(ers.as_ref(), Some(&stage), &characters, camera.as_ref());
    let mut vfx_packages = Vec::new();
    for (key, path) in &vfx.packages {
        let package = complete(&[cpk], || load_vfx_package(cpk, *key, path)).await;
        vfx_packages.extend(package);
    }
    let who = sound_loader::Who {
        characters: &characters,
        created: &[],
        camera: camera.as_ref(),
    };
    let language = voice_language();
    let mut archives = files.of_sounds();
    let sounds = sound_loader::load(&mut archives, code, who, language, music, None).await;
    let aura_setting = cpk.fetch(AURA_SETTING_PATH).await.ok();
    let screen_effects = cpk.fetch(SCREEN_EFFECTS_PATH).await.ok();
    let common_lighting = cpk.fetch(scouter::FILTER_PATH).await.ok();

    let bundle = BattleBundle {
        setup: prepare(&stage),
        stage,
        teams,
        quest: None,
        characters,
        names,
        camera,
        ai,
        power_ups,
        duals,
        super_souls,
        created: Vec::new(),
        nav_mesh,
        shaders,
        saved_shaders: crate::shader_store::load().await,
        vfx_packages,
        aura_setting: aura_setting.and_then(|b| AurFile::parse(&b).ok()),
        screen_effects: screen_effects.and_then(|b| BpeFile::parse(&b).ok()),
        stage_vfx_id: vfx.stage_vfx_id,
        fighter_vfx: vfx.fighters,
        skill_vfx: vfx.skills,
        gauge_art,
        // It only has pictures that are taken live.
        cut_in_art: None,
        lock_cursor_art: complete(&[ui], || lock_cursor_art(ui)).await,
        combo_counter_art: complete(&[ui], || combo_counter_art(ui)).await,
        training_hud_art: complete(&[ui], || training_hud_art(ui)).await,
        demo_text_art: complete(&[ui], || demo_text_art(ui)).await,
        dual_hud_art: complete(&[ui], || dual_hud_art(ui)).await,
        split_line_art: complete(&[ui], || split_line_art(ui)).await,
        talk_art: None,
        quest_result_art: None,
        // The mode select has set it already.
        menu_art: None,
        skill_palette_art: complete(&[ui], || skill_palette_art(ui)).await,
        scouter_art: complete(&[ui], || scouter_art(ui)).await,
        common_lighting: common_lighting.and_then(|b| Spm::parse(&b).ok()),
        hud_font: None,
        sounds,
    };
    log::info!("Read the battle in {:.1?}", start.elapsed());
    Ok(bundle)
}

//! Shows what a skill does while it is chosen for a created character: the
//! character uses it once on Goku, in a small picture without HUD and sound.
//!
//! The stage and both characters are loaded once. Of the skills only the one
//! that is selected is in memory.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use glam::Vec3;
use toki_audio::plan::BattleBanks;
use toki_formats::aur::AurFile;
use toki_formats::bcm::{BcmEntry, BcmFile};
use toki_formats::bpe::BpeFile;
use toki_formats::camera::CHARA_MODEL_PATH;
use toki_formats::chara::CharaAsset;
use toki_formats::combination::{self, Combinations};
use toki_formats::costume_item::Wardrobe;
use toki_formats::ers::ErsFile;
use toki_formats::power_up::{self, PowerUps};
use toki_formats::skill::{AWOKEN_SLOT, CUSTOM_SKILL_PATH, SLOT_COUNT, SkillAsset};
use toki_formats::wgsl_cache::WgslCache;
use toki_render::Renderer;
use toki_render::display::Display;
use toki_render::vfx::VfxPackageAsset;
use toki_sim::command::BcmSlot;
use toki_sim::input::{PlayerInput, buttons};
use toki_sim::script::{self, Step};
use toki_sim::training::{CpuStatus, HealthRule, Refill, TrainingSettings};
use toki_sim::{BattleCamera, BattleWorld, FIGHTER_HALF_HEIGHT, FlickAssist, PadLayout};

use crate::archive::{Archive, in_parallel};
use crate::select::Fighter;
use crate::skill_triggers::{self, Triggers};
use crate::stage_loader::{self, BattleBundle, CameraFiles, Created, SkillList};
use crate::{FighterFiles, shader_store};

/// World Tournament. It has no reflections and few triangles.
pub const STAGE: &str = "BFten";
pub const FOE: &str = "GOK";
const USER_ID: u32 = 0;
const FOE_ID: u32 = 1;

/// How long a skill has to be selected before it is loaded, in seconds. Those
/// that are only passed by don't matter.
const PAUSE: f32 = 0.15;
/// A tick of the battle, in seconds, and how many run at most in a frame.
const TICK: f32 = 1.0 / 60.0;
const MOST_TICKS: u32 = 4;

/// A skill to demonstrate.
#[derive(Debug, Clone, PartialEq)]
pub struct Wish {
    /// A created character without skills.
    pub user: Fighter,
    pub slot: usize,
    /// By its id ([`toki_formats::skill::SkillSpec::id`]).
    pub skill: i16,
}

/// Packages of effects, by bank and id.
type PackageKey = (i16, i32);

/// What has to be uploaded for a skill, and the battle in which it is used.
pub struct Loaded {
    pub wish: Wish,
    /// The stage and Goku, the first time.
    scene: Option<Box<BattleBundle>>,
    /// The character, if it looks different than before.
    user: Option<Box<CharaAsset>>,
    /// The character with the skill, but without its model.
    skilled: CharaAsset,
    /// The effect packages that are new, and all that are needed.
    packages: Vec<VfxPackageAsset>,
    needed: HashSet<PackageKey>,
    fighter_vfx: Vec<(u32, Option<i16>, u32, u32, i32)>,
    skill_vfx: Vec<(i32, PackageKey)>,
    pub play: Play,
}

/// The character that was loaded last.
struct User {
    fighter: Fighter,
    created: Option<Created>,
    /// Without its model and skills.
    asset: CharaAsset,
    /// The battle before anything happens.
    world: BattleWorld,
}

/// Reads the skills, and what they are shown with.
pub struct DemonstrationLoader {
    cpk: Archive,
    models: Vec<u8>,
    skills: SkillList,
    wardrobe: Wardrobe,
    ers: Option<ErsFile>,
    camera: Option<CameraFiles>,
    power_ups: Option<Arc<PowerUps>>,
    duals: Option<Arc<Combinations>>,
    /// The stage and Goku until they are handed over.
    scene: Option<Box<BattleBundle>>,
    /// The battle with Goku and nobody else.
    world: BattleWorld,
    /// The effect packages of the stage and Goku.
    scene_packages: HashSet<PackageKey>,
    user: Option<User>,
    /// The packages that were handed over last.
    uploaded: HashSet<PackageKey>,
    /// Read once a skill needs them.
    triggers: Option<Triggers>,
    cpk_path: PathBuf,
}

impl DemonstrationLoader {
    /// `cpk_path` is `data.cpk`. This reads the stage and Goku.
    pub fn open(cpk_path: &Path) -> Result<Self, String> {
        let cpk = Archive::open(cpk_path)?;
        let read = |path: &str| cpk.read(path).map_err(|e| format!("{path}: {e}"));
        let models = read(CHARA_MODEL_PATH)?;
        let skills = SkillList::new(read(CUSTOM_SKILL_PATH), &models).ok_or("no skills")?;
        let wardrobe = Wardrobe::load(|path| read(path).ok()).map_err(|e| e.to_string())?;
        let ers = read(stage_loader::VFX_SPEC_PATH)?;
        let ers = ErsFile::parse(&ers).ok();
        let camera = CameraFiles::new(CameraFiles::PATHS.map(read));
        let power_ups = stage_loader::power_ups(power_up::PATHS.map(read));
        let duals = stage_loader::duals(combination::PATHS.map(read));

        let mut stage = stage_loader::load_stage(&cpk, STAGE)?;
        // Without the confetti.
        stage.particles = None;
        let setup = stage_loader::prepare(&stage);
        let foe = foe(&cpk, &models, &skills, &wardrobe);
        let foe = stage_loader::load_characters(&cpk, None, &wardrobe, &[foe])?;
        let (_, foe) = foe.into_iter().next().ok_or("no opponent")?;
        let characters = vec![(FOE_ID, foe)];
        let ers = ers.as_ref();
        let vfx =
            stage_loader::collect_vfx_targets(ers, Some(&stage), &characters, camera.as_ref());
        let packages = in_parallel(&vfx.packages, |(key, path)| {
            stage_loader::load_vfx_package(&cpk, *key, path)
        });
        let aura_setting = read(stage_loader::AURA_SETTING_PATH);
        let screen_effects = read(stage_loader::SCREEN_EFFECTS_PATH);
        let mut scene = BattleBundle {
            stage,
            setup,
            teams: vec![1, 1],
            quest: None,
            characters,
            names: Vec::new(),
            camera,
            ai: None,
            power_ups: power_ups.clone(),
            duals: duals.clone(),
            super_souls: Vec::new(),
            created: Vec::new(),
            nav_mesh: None,
            // The display borrows them.
            shaders: None,
            saved_shaders: WgslCache::default(),
            vfx_packages: packages.into_iter().flatten().collect(),
            screen_effects: screen_effects.ok().and_then(|b| BpeFile::parse(&b).ok()),
            aura_setting: aura_setting.ok().and_then(|b| AurFile::parse(&b).ok()),
            stage_vfx_id: vfx.stage_vfx_id,
            fighter_vfx: vfx.fighters,
            skill_vfx: vfx.skills,
            gauge_art: None,
            portraits: Vec::new(),
            lock_cursor_art: None,
            combo_counter_art: None,
            training_hud_art: None,
            demo_text_art: None,
            dual_hud_art: None,
            split_line_art: None,
            talk_art: None,
            quest_result_art: None,
            cut_in_art: None,
            menu_art: None,
            skill_palette_art: None,
            scouter_art: None,
            common_lighting: None,
            hud_font: None,
            sounds: BattleBanks::default(),
        };
        let mut world = BattleWorld::new_training_arena();
        crate::set_up_battle(&mut world, &scene, USER_ID as usize);
        let scene_packages: HashSet<_> = vfx.packages.iter().map(|(key, _)| *key).collect();
        Ok(Self {
            skills,
            wardrobe,
            ers: ers.cloned(),
            camera: scene.camera.take(),
            power_ups,
            duals,
            scene: Some(Box::new(scene)),
            world,
            uploaded: scene_packages.clone(),
            scene_packages,
            user: None,
            triggers: None,
            cpk_path: cpk_path.to_owned(),
            models,
            cpk,
        })
    }

    pub fn load(&mut self, wish: Wish) -> Result<Loaded, String> {
        let is_new = (self.user.as_ref()).is_none_or(|user| user.fighter != wish.user);
        let model = match is_new {
            true => Some(self.load_user(&wish.user)?),
            false => None,
        };
        let user = self.user.as_ref().ok_or("no character")?;

        let mut ids = [-1; SLOT_COUNT];
        *ids.get_mut(wish.slot).ok_or("no such slot")? = wish.skill;
        let cpk = &self.cpk;
        let read = |ids| {
            let fighter = with_skills(&wish.user, ids);
            let (skills, wardrobe) = (Some(&self.skills), &self.wardrobe);
            let def = stage_loader::resolve_fighter(cpk, &self.models, skills, wardrobe, &fighter)
                .ok_or("no such character")?;
            let files = stage_loader::required_files(cpk, def.skill_paths())?;
            let mut skilled = user.asset.clone();
            let file = |path: &str| files.get(path).map(Vec::as_slice);
            skilled.set_skills(&def, &file).map_err(|e| e.to_string())?;
            Ok::<_, String>(skilled)
        };
        let mut skilled = read(ids)?;
        let commands = |skilled: &CharaAsset| {
            let skill = skilled.skills.get(wish.slot)?.as_ref()?;
            skill.bcm.clone()
        };
        let commands = commands(&skilled).ok_or("no commands")?;
        let start = Start::of(&commands);
        if start.transformed && wish.slot != AWOKEN_SLOT {
            ids[AWOKEN_SLOT] = AWOKEN;
            skilled = read(ids)?;
        }

        let camera = self.camera.as_ref();
        let files = FighterFiles {
            camera,
            created: user.created.as_ref(),
            power_ups: self.power_ups.as_ref(),
            duals: self.duals.as_ref(),
        };
        let battle = |skilled: &CharaAsset| {
            let mut world = user.world.clone();
            let fighter = &mut world.fighters[USER_ID as usize];
            let mut bcm = (**fighter.command.bcm()).clone();
            crate::add_skill_commands(&mut bcm, skilled);
            let mut bac = (**fighter.mob_action.bac()).clone();
            crate::add_skill_actions(&mut bac, skilled);
            fighter.set_bcm(Arc::new(bcm));
            fighter.set_bac(Arc::new(bac));
            crate::set_up_forms(fighter, skilled, files);
            world
        };
        // With another skill that sets off its shots, if there is one.
        let triggers = match (&skilled.skills[wish.slot], &wish.user.created) {
            (Some(skill), Some(character)) => {
                let (skills, path) = (&self.skills.list, &self.cpk_path);
                let read = || Triggers::read(cpk, skills, &stage_loader::owned_dlc(path));
                let race = character.race;
                skill_triggers::of(wish.slot, skill, race, &mut self.triggers, read)
            }
            _ => Vec::new(),
        };
        let triggered = triggers.into_iter().find_map(|(slot, id)| {
            let mut ids = ids;
            if ids[slot] != -1 {
                return None;
            }
            ids[slot] = id;
            let skilled = read(ids).ok()?;
            let play = Play::find_triggered(&battle(&skilled), wish.slot, slot, &start)?;
            Some((skilled, play))
        });
        let (skilled, play) = triggered.unwrap_or_else(|| {
            let is_shield = skilled.skills[wish.slot].as_ref().is_some_and(is_shield);
            let play = Play::find(&battle(&skilled), wish.slot, &commands, &start, is_shield);
            (skilled, play)
        });

        let shown = [(USER_ID, skilled)];
        let vfx = stage_loader::collect_vfx_targets(self.ers.as_ref(), None, &shown, camera);
        let [(_, skilled)] = shown;
        let mut needed = self.scene_packages.clone();
        needed.extend(vfx.packages.iter().map(|(key, _)| *key));
        let mut new = vfx.packages;
        new.retain(|(key, _)| !self.uploaded.contains(key));
        let packages = in_parallel(&new, |(key, path)| {
            stage_loader::load_vfx_package(cpk, *key, path)
        });

        self.uploaded.clone_from(&needed);
        Ok(Loaded {
            wish,
            scene: self.scene.take(),
            user: model.map(Box::new),
            skilled,
            packages: packages.into_iter().flatten().collect(),
            needed,
            fighter_vfx: vfx.fighters,
            skill_vfx: vfx.skills,
            play,
        })
    }

    /// Reads another character. Returns it with its model.
    fn load_user(&mut self, fighter: &Fighter) -> Result<CharaAsset, String> {
        let fighters = std::slice::from_ref(fighter);
        let user = stage_loader::load_characters(&self.cpk, None, &self.wardrobe, fighters)?;
        let (_, mut asset) = user.into_iter().next().ok_or("no such character")?;
        let created = stage_loader::created(fighters, &self.wardrobe);
        let created = created.into_iter().next().map(|(_, created)| created);
        let files = FighterFiles {
            camera: self.camera.as_ref(),
            created: created.as_ref(),
            power_ups: self.power_ups.as_ref(),
            duals: self.duals.as_ref(),
        };
        let mut world = self.world.clone();
        crate::set_up_fighter(&mut world.fighters[USER_ID as usize], &asset, files);
        self.user = Some(User {
            fighter: fighter.clone(),
            created,
            asset: asset.without_model(),
            world,
        });
        Ok(asset)
    }
}

/// Goku with his ki blasts but no other skills.
fn foe(cpk: &Archive, models: &[u8], skills: &SkillList, wardrobe: &Wardrobe) -> Fighter {
    let mut foe = Fighter::new(FOE, 0);
    let def = stage_loader::resolve_fighter(cpk, models, Some(skills), wardrobe, &foe);
    let blast = def.and_then(|def| Some(def.skills[KI_BLAST_SLOT].as_ref()?.spec.id));
    let mut ids = [-1; SLOT_COUNT];
    ids[KI_BLAST_SLOT] = blast.unwrap_or(-1);
    foe.others.ids = Some(ids);
    foe
}

pub fn with_skills(fighter: &Fighter, ids: [i16; SLOT_COUNT]) -> Fighter {
    let mut fighter = fighter.clone();
    if let Some(character) = &mut fighter.created {
        let character = Arc::make_mut(character);
        character.presets[fighter.preset as usize].skills = ids;
    }
    fighter
}

/// A battle in which a skill is used once.
#[derive(Clone)]
pub struct Play {
    pub world: BattleWorld,
    script: Vec<Step>,
    /// The step of the script, and its ticks that are over.
    at: (usize, u32),
    /// The number of the way in which the skill is used.
    pub way: usize,
    /// Ticks of the transformation that comes first, if there has to be one.
    transforming: Option<u32>,
    slot: usize,
    /// What is pressed whenever a command waits for it, and for how many ticks
    /// one has.
    answer: Option<Answer>,
    waiting: u32,
    /// The slot of the skill that sets off the shots of the first one, and for
    /// how many ticks it could have been used.
    trigger: Option<(usize, u32)>,
    view: SideView,
}

/// What has to be so for a skill to start. This is what all of its first
/// commands ask for (`Mob::vf57`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Start {
    /// The most health that the user may have, in points or as a share.
    health: Option<Health>,
    /// The opponent has little health left.
    foe_is_weak: bool,
    /// The user's awoken skill is active.
    transformed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Health {
    Points(f32),
    Share(f32),
}

impl Start {
    fn of(skill: &BcmFile) -> Self {
        const NOT_TRANSFORMED: u32 = 0x80;
        const TRANSFORMED: u32 = 0x100;
        const FOE_IS_WEAK: u32 = 0x2000_0000;
        let all = |asks: &dyn Fn(&BcmEntry) -> bool| {
            let mut commands = skill.children_of(0).peekable();
            commands.peek().is_some() && commands.all(asks)
        };
        let flag = |flag| all(&|c| c.cancel_flags & flag != 0);
        let limits = |c: &BcmEntry| match (c.health_limit(), c.health_rate()) {
            (points, _) if points < 0 => Some(Health::Points(f32::from(-points))),
            (0, share) if share < 0.0 => Some(Health::Share(-share)),
            _ => None,
        };
        let is_limited = all(&|c| limits(c).is_some());
        let health = skill.children_of(0).find_map(limits);
        Self {
            health: health.filter(|_| is_limited),
            foe_is_weak: flag(FOE_IS_WEAK),
            transformed: flag(TRANSFORMED) && !flag(NOT_TRANSFORMED),
        }
    }
}

/// Whether a skill puts up a shield that answers a shot: an action goes on with
/// another one once its shots are gone (type 0x0f function 0x1d), and one of
/// them hits where it stands until it turns into one that flies.
fn is_shield(skill: &SkillAsset) -> bool {
    const AFTER_SHOTS: u16 = 0x1d;
    let (Some(actions), Some(shots)) = (&skill.bac, &skill.bsa) else {
        return false;
    };
    let mut functions = actions.entries.iter().flat_map(|e| e.functions());
    let flies = |id: i16| {
        let next = usize::try_from(id).ok().and_then(|id| shots.entry(id));
        next.is_some_and(|e| !e.hits().is_empty() && !e.moves().is_empty())
    };
    let mut entries = shots.entries.iter().flatten();
    functions.any(|f| f.func_type == AFTER_SHOTS)
        && entries.any(|e| !e.hits().is_empty() && e.moves().is_empty() && flies(e.next))
}

/// A button that a skill waits for once it has begun.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Answer {
    /// As the commands name it.
    mask: u32,
    /// As it is pressed.
    buttons: u32,
}

impl Answer {
    /// Condition of commands that go on with the skill's shots under way.
    const SHOTS_LIVE: u32 = 0x100_0000;

    /// All that the skill's commands wait for.
    fn all(skill: &BcmFile, slot: usize) -> Vec<Self> {
        let step = script::parse(&format!("1:{}", BUTTONS[slot])).expect("a right script");
        let own = step[0].input.buttons;
        let face = own & (buttons::LIGHT | buttons::HEAVY | buttons::KIBLAST | buttons::JUMP);
        let first: Vec<_> = skill.children_of(0).collect();
        let mut found: Vec<Self> = Vec::new();
        for command in skill.entries.iter().skip(1) {
            let is_first = first.iter().any(|c| std::ptr::eq(*c, command));
            let mask = command.button_mask;
            if (is_first && command.cancel_flags & Self::SHOTS_LIVE == 0)
                || mask == 0
                || found.iter().any(|a| a.mask == mask)
            {
                continue;
            }
            let buttons = match mask {
                buttons::ACTIVE_FACE => face,
                _ if mask & !buttons::PAD_MASK == 0 => mask,
                _ => own,
            };
            found.push(Self { mask, buttons });
        }
        found
    }

    /// Whether a command waits for it now.
    fn is_wanted(&self, world: &BattleWorld, slot: usize) -> bool {
        let user = &world.fighters[USER_ID as usize];
        let slot = BcmSlot::Skill(slot as u8);
        let Some(skill) = user.command.bcm().file(slot) else {
            return false;
        };
        let node = user.command.current_node().filter(|n| n.slot == slot);
        let is_running = user.mob_action.is_active() && user.mob_action.active_skill_slot() >= 0;
        let next = node.filter(|_| is_running);
        let mut next = next.into_iter().flat_map(|n| skill.children_of(n.index));
        let has_shots = world.shots.iter().any(|s| s.owner == USER_ID as usize);
        let mut first = skill.children_of(0);
        next.any(|c| c.button_mask == self.mask)
            || has_shots
                && first
                    .any(|c| c.button_mask == self.mask && c.cancel_flags & Self::SHOTS_LIVE != 0)
    }
}

/// What a way to use a skill leads to.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
    Hits,
    /// It holds off an attack, as counters, dodges and barriers do.
    Catches,
    Nothing,
}

impl Play {
    /// Tries the ways to use a skill until one hits the opponent. For a skill
    /// that never does this is one in which it holds off an attack, or the first.
    /// A shield begins with the ways in which the opponent shoots.
    fn find(
        world: &BattleWorld,
        slot: usize,
        skill: &BcmFile,
        start: &Start,
        is_shield: bool,
    ) -> Self {
        let answers = Answer::all(skill, slot).into_iter();
        let answered = answers.flat_map(|a| ANSWERED.map(|way| (way, Some(a))));
        let ways = WAYS.map(|way| (way, None)).into_iter().chain(answered);
        let mut ways: Vec<_> = ways.enumerate().collect();
        if is_shield {
            ways.sort_by_key(|(_, ((_, script), _))| !script.contains("foe+ki"));
        }
        let mut plays = ways.into_iter().map(|(number, (way, answer))| Self {
            way: number,
            answer,
            ..Self::new(world.clone(), slot, way, start)
        });
        let first = plays.next().expect("a way");
        let (mut hits, mut catches) = (None, None);
        for play in std::iter::once(first.clone()).chain(plays) {
            match play.clone().outcome() {
                Outcome::Hits => {
                    hits = Some(play);
                    break;
                }
                Outcome::Catches => catches = catches.or(Some(play)),
                Outcome::Nothing => {}
            }
        }
        hits.or(catches).unwrap_or(first)
    }

    /// Tries to use the skill in `trigger` once the first one's shots are under
    /// way. This is a way that does more damage with these than without it.
    fn find_triggered(
        world: &BattleWorld,
        slot: usize,
        trigger: usize,
        start: &Start,
    ) -> Option<Self> {
        TRIGGERED.iter().enumerate().find_map(|(number, way)| {
            let mut play = Self::new(world.clone(), slot, *way, start);
            play.way = FIRST_TRIGGERED + number;
            let without = play.clone().shot_damage();
            play.trigger = Some((trigger, 0));
            (play.clone().shot_damage() > without).then_some(play)
        })
    }

    /// Damage of the skill's own hits until nothing happens any more.
    fn shot_damage(&mut self) -> f32 {
        let (mut idle, mut damage) = (0, 0.0);
        for _ in 0..LONGEST {
            self.tick();
            let hits = self.world.resolved_hits.iter();
            let own = hits.filter(|h| {
                h.victim == FOE_ID as usize && h.skill_slot == self.slot as i32 && !h.guarded
            });
            damage += own.map(|h| h.damage).sum::<f32>();
            idle = if self.is_busy() { 0 } else { idle + 1 };
            if idle > IDLE {
                break;
            }
        }
        damage
    }

    /// Whether something still goes on.
    fn is_busy(&self) -> bool {
        self.transforming.is_some()
            || self.at.0 < self.script.len()
            || self.world.fighters[USER_ID as usize].mob_action.is_active()
            || !self.world.shots.is_empty()
    }

    /// Runs the battle until the skill hits the opponent, or nothing happens
    /// any more.
    fn outcome(&mut self) -> Outcome {
        let (mut idle, mut catches, mut was_countering) = (0, false, false);
        for _ in 0..LONGEST {
            self.tick();
            let mut hits = self.world.resolved_hits.iter();
            if hits.any(|hit| hit.victim == FOE_ID as usize) {
                return Outcome::Hits;
            }
            catches |= self.is_attack_held_off(was_countering);
            was_countering = self.world.fighters[USER_ID as usize].is_countering();
            idle = if self.is_busy() { 0 } else { idle + 1 };
            if idle > IDLE {
                break;
            }
        }
        match catches {
            true => Outcome::Catches,
            false => Outcome::Nothing,
        }
    }

    /// Whether the skill has just kept an attack of the opponent from the user.
    /// `was_countering`: in the tick before.
    fn is_attack_held_off(&self, was_countering: bool) -> bool {
        let mut shots = self.world.shots.iter();
        if shots.any(|shot| shot.is_absorbed()) {
            return true;
        }
        let mut hits = self.world.hits.iter();
        if !hits.any(|h| h.victim == USER_ID as usize && !h.by_itself) {
            return false;
        }
        let mut results = self.world.resolved_hits.iter();
        let Some(hit) = results.find(|h| h.victim == USER_ID as usize) else {
            // It was dodged.
            return true;
        };
        let user = &self.world.fighters[USER_ID as usize];
        // Ultimates and transformations often have armour while they begin, which
        // is not what they are for.
        let is_using = user.mob_action.active_skill_slot() == self.slot as i32;
        let has_side_armor = is_using && matches!(self.slot, 4 | 5 | AWOKEN_SLOT);
        hit.guarded
            || was_countering && user.damage.hit_held_off
            || !has_side_armor && (hit.damage <= 0.0 || hit.super_armored)
    }

    fn new(mut world: BattleWorld, slot: usize, way: Way, start: &Start) -> Self {
        /// Of the health that a skill allows its user, and of the opponent's.
        const LITTLE: f32 = 0.8;
        const WEAK: f32 = 0.2;
        let (distance, script) = way;
        let script = script.replace("SKILL", BUTTONS[slot]);
        world.set_training(TrainingSettings {
            health: HealthRule::Refill(match start.health.is_some() || start.foe_is_weak {
                true => Refill::Normal,
                false => Refill::Unlimited,
            }),
            stamina: Refill::Unlimited,
            ki: Refill::Unlimited,
            cpu: CpuStatus::Standing,
            cpu_recovery: true,
        });
        let [user, foe] = &mut world.fighters[..] else {
            unreachable!("a battle of two");
        };
        user.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        user.health = match start.health {
            Some(Health::Points(most)) => (most * LITTLE).min(user.max_health),
            Some(Health::Share(most)) => user.max_health * most * LITTLE,
            None => user.health,
        };
        if start.foe_is_weak {
            foe.health = foe.max_health * WEAK;
        }
        let ahead = (foe.position - user.position).with_y(0.0);
        let ahead = ahead.normalize_or(Vec3::X);
        let middle = (user.position + foe.position) / 2.0;
        for (fighter, side) in [(user, -0.5), (foe, 0.5)] {
            let feet = middle + ahead * distance * side - Vec3::Y * FIGHTER_HALF_HEIGHT;
            let height = world.terrain.spawn_height(feet, fighter.body);
            fighter.position = feet.with_y(height + FIGHTER_HALF_HEIGHT);
            fighter.facing = ahead * -side.signum();
        }
        Self {
            view: SideView::new(&world, ahead),
            script: script::parse(&script).expect("a script that is right"),
            at: (0, 0),
            way: 0,
            transforming: start.transformed.then_some(0),
            slot,
            answer: None,
            waiting: 0,
            trigger: None,
            world,
        }
    }

    /// Runs a tick of the battle.
    pub fn tick(&mut self) {
        if let Some(ticks) = self.transforming {
            self.transform(ticks);
            self.view.follow(&self.world);
            return;
        }
        match self.script.get(self.at.0).copied() {
            Some(step) => {
                if self.at.1 == 0 {
                    step.begin(&mut self.world);
                }
                let input = step.input(&self.world);
                if step.by_foe {
                    let foe = &mut self.world.fighters[FOE_ID as usize];
                    foe.command.inject_buttons(input.buttons);
                    self.world.step(&[step.held]);
                } else {
                    self.world.step(&[input]);
                }
                self.at.1 += 1;
                if self.at.1 >= step.frames {
                    self.at = (self.at.0 + 1, 0);
                }
            }
            None => {
                let answer = self.answer.filter(|a| a.is_wanted(&self.world, self.slot));
                self.waiting = answer.map_or(0, |_| self.waiting + 1);
                let is_pressed = self.waiting % (PRESSED + RELEASED) >= RELEASED;
                let buttons = answer.filter(|_| is_pressed).map_or(0, |a| a.buttons);
                let input = PlayerInput {
                    buttons,
                    ..Default::default()
                };
                let input = self.pull_trigger().unwrap_or(input);
                self.world.step(&[input]);
            }
        }
        self.view.follow(&self.world);
    }

    /// Presses the buttons of the skill that sets off the shots, from when the
    /// user can move again until it begins.
    fn pull_trigger(&mut self) -> Option<PlayerInput> {
        let (slot, ticks) = self.trigger?;
        let user = &self.world.fighters[USER_ID as usize];
        let running = user.mob_action.active_skill_slot();
        let is_running = user.mob_action.is_active();
        if is_running && running == slot as i32 {
            self.trigger = None;
            return None;
        }
        let first = self.slot as i32;
        let has_shots = (self.world.shots.iter())
            .any(|shot| shot.owner == USER_ID as usize && shot.skill_slot == first);
        if !has_shots || is_running && running == first {
            return None;
        }
        self.trigger = Some((slot, ticks + 1));
        let step = script::parse(&format!("1:{}", BUTTONS[slot])).expect("a right script");
        let is_pressed = ticks % (PRESSED + RELEASED) < PRESSED;
        is_pressed.then_some(step[0].input)
    }

    /// Uses the awoken skill, and waits until the user can move again.
    fn transform(&mut self, ticks: u32) {
        const PRESSED: std::ops::Range<u32> = 25..33;
        const LONGEST: u32 = 400;
        let mut input = PlayerInput::default();
        if PRESSED.contains(&ticks) {
            input.buttons = buttons::SKILL_MOD | buttons::ULT_MOD | buttons::KIBLAST;
        }
        self.world.step(&[input]);
        let user = &self.world.fighters[USER_ID as usize];
        let is_busy = user.mob_action.is_active() && user.mob_action.active_skill_slot() >= 0;
        let is_over = user.form().is_some() && !is_busy;
        self.transforming = Some(ticks + 1).filter(|t| !is_over && *t < LONGEST);
    }

    pub fn camera(&self) -> &BattleCamera {
        &self.view.camera
    }
}

/// An awoken skill that every race can use ("Potential Unleashed"), for skills
/// that only work while one is active.
const AWOKEN: i16 = 25006;
/// The slot of ki blasts.
const KI_BLAST_SLOT: usize = 7;

/// The buttons of a slot in a [`script`].
const BUTTONS: [&str; SLOT_COUNT] = [
    "super1", "super2", "super3", "super4", "ult1", "ult2", "evasive", "ki", "awoken",
];

/// Ticks that a skill can take until it hits.
const LONGEST: u32 = 900;
/// Ticks without anything after which it is over.
const IDLE: u32 = 60;

/// How long an [`Answer`] is held, and the pause before the next one.
const PRESSED: u32 = 8;
const RELEASED: u32 = 4;

/// How many metres the fighters are apart, and what they do ([`script`]).
type Way = (f32, &'static str);

/// The ways to use a skill that waits for an [`Answer`].
const ANSWERED: [Way; 2] = [(6.0, "25 8:SKILL"), (2.0, "25 8:SKILL")];

/// The ways to use a skill whose shots another skill sets off, and the number
/// of the first.
const TRIGGERED: [Way; 4] = [
    (6.0, "25 8:SKILL"),
    (12.0, "25 8:SKILL"),
    (2.0, "25 8:SKILL"),
    (20.0, "25 8:SKILL"),
];
const FIRST_TRIGGERED: usize = 100;

/// The ways to use a skill.
const WAYS: [Way; 13] = [
    (6.0, "25 20:SKILL"),
    // Those that only reach a little.
    (2.0, "25 20:SKILL"),
    (1.2, "25 20:SKILL"),
    // Counters.
    (1.5, "25 8:SKILL 5 4:foe+light 6 4:foe+light 6 4:foe+light"),
    (8.0, "25 8:SKILL 1 4:foe+ki 6 4:foe+ki 6 4:foe+ki"),
    // Those that have to be pressed again.
    (
        6.0,
        "25 10:SKILL 12 4:SKILL 6 4:SKILL 6 4:SKILL 6 4:SKILL 6 4:SKILL 6 4:SKILL 6 4:SKILL",
    ),
    // Those that do something else if the button is held.
    (6.0, "25 5:SKILL"),
    (6.0, "25 100:SKILL"),
    (12.0, "25 20:SKILL"),
    // Those that hit who is behind the user. A fighter that stands longer
    // turns to its target.
    (2.0, "4:away 20:away+SKILL"),
    // Counters that strike back if the button is held.
    (
        1.5,
        "25 13:SKILL 4:foe+light+hold 6:SKILL 4:foe+light+hold 6:SKILL 4:foe+light+hold 60:SKILL",
    ),
    // Those that protect the user afterwards.
    (
        1.5,
        "25 8:SKILL 220 4:foe+light 6 4:foe+light 6 4:foe+light",
    ),
    (8.0, "25 8:SKILL 60 4:foe+ki 6 4:foe+ki 6 4:foe+ki"),
];

/// Sees both fighters from the side.
#[derive(Clone)]
struct SideView {
    camera: BattleCamera,
    /// Which way it looks.
    ahead: Vec3,
    /// What is in the middle, and how far away.
    middle: Vec3,
    distance: f32,
}

impl SideView {
    const FOV: f32 = 0.7;
    const ASPECT: f32 = 16.0 / 9.0;
    /// Metres around the fighters that are in view too.
    const MARGIN: [f32; 2] = [1.1, 1.2];
    const DISTANCES: [f32; 2] = [5.5, 45.0];
    /// How much of the way it goes in a tick.
    const SPEED: f32 = 0.09;
    /// How far above the ground it stays, and how much it looks down.
    const ABOVE_GROUND: f32 = 0.6;
    const RISE: f32 = 0.1;

    /// `way` goes from the first fighter to the second.
    fn new(world: &BattleWorld, way: Vec3) -> Self {
        let mut camera = BattleCamera::default();
        camera.fov_y_radians = Self::FOV;
        let mut view = Self {
            camera,
            // The first fighter is on the left.
            ahead: way.cross(Vec3::Y),
            middle: Vec3::ZERO,
            distance: 0.0,
        };
        (view.middle, view.distance) = view.wanted(world);
        view.look(world);
        view
    }

    fn wanted(&self, world: &BattleWorld) -> (Vec3, f32) {
        let right = Vec3::Y.cross(self.ahead);
        let places = world.fighters.iter().map(|f| f.position);
        let low = places.clone().reduce(Vec3::min).unwrap_or_default();
        let high = places.clone().reduce(Vec3::max).unwrap_or_default();
        let middle = (low + high) / 2.0;
        let most = |along: Vec3| {
            let offsets = places.clone().map(|p| (p - middle).dot(along).abs());
            offsets.fold(0.0, f32::max)
        };
        let up = (Self::FOV / 2.0).tan();
        let [beside, above] = Self::MARGIN;
        let distance =
            ((most(right) + beside) / (up * Self::ASPECT)).max((most(Vec3::Y) + above) / up);
        let [least, furthest] = Self::DISTANCES;
        let distance = (distance + most(self.ahead)).clamp(least, furthest);
        (middle, distance)
    }

    fn follow(&mut self, world: &BattleWorld) {
        let (middle, distance) = self.wanted(world);
        self.middle += (middle - self.middle) * Self::SPEED;
        self.distance += (distance - self.distance) * Self::SPEED;
        self.look(world);
    }

    fn look(&mut self, world: &BattleWorld) {
        let mut eye = self.middle - self.ahead * self.distance;
        eye.y += self.distance * Self::RISE;
        let body = world.fighters[0].body;
        let ground = world.terrain.spawn_height(eye, body);
        eye.y = eye.y.max(ground + Self::ABOVE_GROUND);
        self.camera.look_at(eye, self.middle);
    }
}

/// Demonstrates the selected skill in the panel of the menu.
pub struct Demonstrator {
    wishes: Sender<Wish>,
    loaded: Receiver<Loaded>,
    display: Option<Display>,
    /// The skill that is selected, how long it has been, and whether it is
    /// being loaded.
    wish: Option<Wish>,
    waited: f32,
    is_asked: bool,
    /// What is shown, and the same before its first tick.
    play: Option<(Play, Play)>,
    /// Time that no tick has covered yet.
    owed: f32,
}

impl Demonstrator {
    /// Starts to read the stage and Goku.
    pub fn new(cpk_path: PathBuf) -> Self {
        let (wishes, wished) = channel::<Wish>();
        let (done, loaded) = channel();
        std::thread::spawn(move || {
            let start = std::time::Instant::now();
            let mut loader = match DemonstrationLoader::open(&cpk_path) {
                Ok(loader) => loader,
                Err(e) => {
                    log::warn!("skills are not demonstrated: {e}");
                    return;
                }
            };
            log::info!("Read the demonstration's stage in {:.1?}", start.elapsed());
            while let Ok(wish) = wished.recv() {
                // Of several, only the last one still matters.
                let wish = wished.try_iter().last().unwrap_or(wish);
                let (skill, start) = (wish.skill, std::time::Instant::now());
                match loader.load(wish) {
                    Ok(loaded) => {
                        log::info!("Read skill {skill} in {:.1?}", start.elapsed());
                        if done.send(loaded).is_err() {
                            return;
                        }
                    }
                    Err(e) => log::warn!("skill {skill} is not demonstrated: {e}"),
                }
            }
        });
        Self {
            wishes,
            loaded,
            display: None,
            wish: None,
            waited: 0.0,
            is_asked: false,
            play: None,
            owed: 0.0,
        }
    }

    /// Goes on by `seconds`. `wish` is the skill that is selected now.
    pub fn update(&mut self, wish: Option<Wish>, seconds: f32, renderer: &mut Renderer) {
        if self.wish != wish {
            // The last one's effects go, and the fighters just stand there.
            if let (Some((play, start)), Some(display)) = (&mut self.play, &mut self.display) {
                start.script.clear();
                *play = start.clone();
                display.with(renderer, Renderer::restart_battle);
            }
            self.wish = wish;
            self.waited = 0.0;
            self.is_asked = false;
        }
        while let Ok(loaded) = self.loaded.try_recv() {
            self.receive(loaded, renderer);
        }
        let Some(wish) = &self.wish else {
            return;
        };
        self.waited += seconds;
        if !self.is_asked && self.waited >= PAUSE {
            self.is_asked = true;
            // Fails only if the thread has given up, which it has said.
            let _ = self.wishes.send(wish.clone());
        }
        if let (Some((play, _)), Some(display)) = (&mut self.play, &mut self.display) {
            self.owed += seconds;
            let ticks = ((self.owed / TICK) as u32).min(MOST_TICKS);
            self.owed = (self.owed - ticks as f32 * TICK).min(TICK);
            for _ in 0..ticks {
                play.tick();
                display.with(renderer, |renderer| renderer.note_vfx_tick(&play.world));
            }
            display.draw(renderer, &play.world, play.camera());
        }
    }

    /// Uploads a skill, and shows it if it is still the selected one.
    fn receive(&mut self, loaded: Loaded, renderer: &mut Renderer) {
        let start = std::time::Instant::now();
        let is_wanted = self.wish.as_ref() == Some(&loaded.wish);
        let display = self.display.get_or_insert_with(|| Display::new(renderer));
        let mut play = display.with(renderer, |renderer| loaded.upload(renderer));
        if !is_wanted {
            play.script.clear();
        }
        self.play = Some((play.clone(), play));
        self.owed = 0.0;
        log::info!("Uploaded the skill in {:.1?}", start.elapsed());
    }
}

impl Loaded {
    /// Hands everything to the renderer of the display. These have to be
    /// uploaded in the order in which they were loaded.
    pub fn upload(self, renderer: &mut Renderer) -> Play {
        let clock = &mut || None;
        if let Some(scene) = &self.scene {
            crate::upload_bundle(renderer, scene, clock);
        }
        renderer.restart_battle();
        renderer.unload_vfx_packages(|key| self.needed.contains(&key));
        if let Some(user) = &self.user {
            renderer.set_character(USER_ID, user);
        }
        renderer.set_skills(USER_ID, &self.skilled);
        for &(id, stage, cms_id, costume, vfx_id) in &self.fighter_vfx {
            renderer.register_vfx_fighter(id, stage, cms_id, costume, vfx_id);
        }
        for &(skill, package) in &self.skill_vfx {
            renderer.register_vfx_skill(skill, package);
        }
        for package in &self.packages {
            renderer.load_vfx_package(package);
        }
        renderer.warm_up_vfx(clock);
        if let Some(blob) = renderer.take_unsaved_shaders() {
            shader_store::save(blob);
        }
        self.play
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command: its button, conditions, share of health, next and first
    /// follow-up.
    type Command = (u32, u32, f32, Option<usize>, Option<usize>);

    fn skill(commands: &[Command]) -> BcmFile {
        const HEAD: usize = 0x10;
        const SIZE: usize = 0x70;
        let place = |index: Option<usize>| index.map_or(0, |i| (HEAD + i * SIZE) as u32);
        let mut file = b"#BCM".to_vec();
        file.extend([0; 4]);
        file.extend((commands.len() as u32).to_le_bytes());
        file.extend((HEAD as u32).to_le_bytes());
        for &(button, conditions, health, next, child) in commands {
            let mut entry = [0; SIZE];
            let mut put = |at: usize, value: u32| {
                entry[at..at + 4].copy_from_slice(&value.to_le_bytes());
            };
            put(0x8, button);
            put(0x18, conditions);
            put(0x30, place(next));
            put(0x34, place(child));
            put(0x60, health.to_bits());
            file.extend(entry);
        }
        BcmFile::parse(&file).expect("a file that is right")
    }

    const ROOT: Command = (0, 0, 0.0, None, Some(1));

    #[test]
    fn a_skill_says_what_it_needs_to_start() {
        let start = |commands: &[Command]| Start::of(&skill(commands));
        let plain = (buttons::SUPER1, 0xc00, 0.0, None, None);
        assert_eq!(start(&[ROOT, plain]), Start::default());
        // Both ways to start it ask for little health.
        let first = (buttons::SUPER1, 0x1010_0c00, -0.25, Some(2), None);
        let second = (buttons::SUPER1, 0x1000_0c00, -0.25, None, None);
        let needs = start(&[ROOT, first, second]);
        assert_eq!(needs.health, Some(Health::Share(0.25)));
        assert!(!needs.foe_is_weak && !needs.transformed);
        // One of them doesn't.
        assert_eq!(start(&[ROOT, first, plain]), Start::default());
        let weak = start(&[ROOT, (buttons::ULT1, 0x3000_0c00, 0.0, None, None)]);
        assert!(weak.foe_is_weak);
        let form = start(&[ROOT, (buttons::ULT1, 0xd00, 0.0, None, None)]);
        assert!(form.transformed);
        assert_eq!(start(&[(0, 0, 0.0, None, None)]), Start::default());
    }

    #[test]
    fn a_skill_says_which_buttons_it_waits_for() {
        let commands = [
            ROOT,
            // Throws the shots that the second one has made.
            (buttons::ACTIVE_SUPER, 0x100_0c00, 0.0, Some(2), None),
            (buttons::SUPER1, 0xc00, 0.0, None, Some(3)),
            (buttons::ACTIVE_FACE, 0xc00, 0.0, Some(4), None),
            (0, 0xc00, 0.0, Some(5), None),
            (buttons::HEAVY, 0xc00, 0.0, Some(6), None),
            (buttons::HEAVY, 0xc02, 0.0, None, None),
        ];
        let answers = Answer::all(&skill(&commands), 0);
        let own = buttons::SKILL_MOD | buttons::LIGHT;
        let expected = [
            (buttons::ACTIVE_SUPER, own),
            (buttons::ACTIVE_FACE, buttons::LIGHT),
            (buttons::HEAVY, buttons::HEAVY),
        ];
        assert_eq!(
            answers,
            expected.map(|(mask, buttons)| Answer { mask, buttons })
        );
    }
}

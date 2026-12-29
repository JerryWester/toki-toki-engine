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
use toki_formats::camera::CHARA_MODEL_PATH;
use toki_formats::chara::CharaAsset;
use toki_formats::costume_item::Wardrobe;
use toki_formats::ers::ErsFile;
use toki_formats::power_up::{self, PowerUps};
use toki_formats::skill::{CUSTOM_SKILL_PATH, SLOT_COUNT};
use toki_formats::wgsl_cache::WgslCache;
use toki_render::Renderer;
use toki_render::display::Display;
use toki_render::vfx::VfxPackageAsset;
use toki_sim::script::{self, Step};
use toki_sim::training::{CpuStatus, HealthRule, Refill, TrainingSettings};
use toki_sim::{BattleCamera, BattleWorld, FIGHTER_HALF_HEIGHT, FlickAssist, PadLayout};

use crate::archive::{Archive, in_parallel};
use crate::select::Fighter;
use crate::stage_loader::{self, BattleBundle, CameraFiles, Created, SkillList};
use crate::{FighterFiles, shader_store};

/// World Tournament. It has no reflections and few triangles.
const STAGE: &str = "BFten";
const FOE: &str = "GOK";
const USER_ID: u32 = 0;
const FOE_ID: u32 = 1;

/// How long a skill has to be selected before it is loaded, in seconds. Those
/// that are only passed by don't matter.
const PAUSE: f32 = 0.15;
/// Metres between the fighters.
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
    /// The stage and Goku until they are handed over.
    scene: Option<Box<BattleBundle>>,
    /// The battle with Goku and nobody else.
    world: BattleWorld,
    /// The effect packages of the stage and Goku.
    scene_packages: HashSet<PackageKey>,
    user: Option<User>,
    /// The packages that were handed over last.
    uploaded: HashSet<PackageKey>,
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
        let mut scene = BattleBundle {
            stage,
            setup,
            characters,
            names: Vec::new(),
            camera,
            ai: None,
            power_ups: power_ups.clone(),
            super_souls: Vec::new(),
            created: Vec::new(),
            nav_mesh: None,
            // The display borrows them.
            shaders: None,
            saved_shaders: WgslCache::default(),
            vfx_packages: packages.into_iter().flatten().collect(),
            aura_setting: aura_setting.ok().and_then(|b| AurFile::parse(&b).ok()),
            stage_vfx_id: vfx.stage_vfx_id,
            fighter_vfx: vfx.fighters,
            skill_vfx: vfx.skills,
            gauge_art: None,
            portraits: Vec::new(),
            lock_cursor_art: None,
            combo_counter_art: None,
            demo_text_art: None,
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
            scene: Some(Box::new(scene)),
            world,
            uploaded: scene_packages.clone(),
            scene_packages,
            user: None,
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
        let fighter = with_skills(&wish.user, ids);
        let (cpk, skills) = (&self.cpk, Some(&self.skills));
        let def =
            stage_loader::resolve_fighter(cpk, &self.models, skills, &self.wardrobe, &fighter)
                .ok_or("no such character")?;
        let files = stage_loader::required_files(cpk, def.skill_paths())?;
        let mut skilled = user.asset.clone();
        let file = |path: &str| files.get(path).map(Vec::as_slice);
        skilled.set_skills(&def, &file).map_err(|e| e.to_string())?;

        let shown = [(USER_ID, skilled)];
        let (ers, camera) = (self.ers.as_ref(), self.camera.as_ref());
        let vfx = stage_loader::collect_vfx_targets(ers, None, &shown, camera);
        let [(_, skilled)] = shown;
        let mut needed = self.scene_packages.clone();
        needed.extend(vfx.packages.iter().map(|(key, _)| *key));
        let mut new = vfx.packages;
        new.retain(|(key, _)| !self.uploaded.contains(key));
        let packages = in_parallel(&new, |(key, path)| {
            stage_loader::load_vfx_package(cpk, *key, path)
        });

        let mut world = user.world.clone();
        let fighter = &mut world.fighters[USER_ID as usize];
        let mut bcm = (**fighter.command.bcm()).clone();
        crate::add_skill_commands(&mut bcm, &skilled);
        let mut bac = (**fighter.mob_action.bac()).clone();
        crate::add_skill_actions(&mut bac, &skilled);
        fighter.set_bcm(Arc::new(bcm));
        fighter.set_bac(Arc::new(bac));
        let files = FighterFiles {
            camera,
            created: user.created.as_ref(),
            power_ups: self.power_ups.as_ref(),
        };
        crate::set_up_forms(fighter, &skilled, files);
        let play = Play::find(&world, wish.slot);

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
    view: SideView,
}

impl Play {
    /// Tries the ways to use a skill until one hits the opponent. Skills that
    /// never do are used in the first way.
    fn find(world: &BattleWorld, slot: usize) -> Self {
        let ways = 0..WAYS.len();
        let mut plays = ways.map(|way| Self::new(world.clone(), slot, way));
        let first = Self::new(world.clone(), slot, 0);
        plays.find(|play| play.clone().hits()).unwrap_or(first)
    }

    /// Runs the battle until the skill hits the opponent. Returns false once
    /// nothing happens any more.
    fn hits(&mut self) -> bool {
        let mut idle = 0;
        for _ in 0..LONGEST {
            self.tick();
            let mut hits = self.world.resolved_hits.iter();
            if hits.any(|hit| hit.victim == FOE_ID as usize) {
                return true;
            }
            let user = &self.world.fighters[USER_ID as usize];
            let is_busy = self.at.0 < self.script.len()
                || user.mob_action.is_active()
                || !self.world.shots.is_empty();
            idle = if is_busy { 0 } else { idle + 1 };
            if idle > IDLE {
                break;
            }
        }
        false
    }

    fn new(mut world: BattleWorld, slot: usize, way: usize) -> Self {
        let (distance, script) = WAYS[way];
        let script = script.replace("SKILL", BUTTONS[slot]);
        world.set_training(TrainingSettings {
            health: HealthRule::Refill(Refill::Unlimited),
            stamina: Refill::Unlimited,
            ki: Refill::Unlimited,
            cpu: CpuStatus::Standing,
            cpu_recovery: true,
        });
        let [user, foe] = &mut world.fighters[..] else {
            unreachable!("a battle of two");
        };
        user.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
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
            way,
            world,
        }
    }

    /// Runs a tick of the battle.
    pub fn tick(&mut self) {
        match self.script.get(self.at.0).copied() {
            Some(step) => {
                if self.at.1 == 0 {
                    step.begin(&mut self.world);
                }
                let input = step.input(&self.world);
                if step.by_foe {
                    let foe = &mut self.world.fighters[FOE_ID as usize];
                    foe.command.inject_buttons(input.buttons);
                    self.world.step(&[]);
                } else {
                    self.world.step(&[input]);
                }
                self.at.1 += 1;
                if self.at.1 >= step.frames {
                    self.at = (self.at.0 + 1, 0);
                }
            }
            None => self.world.step(&[]),
        }
        self.view.follow(&self.world);
    }

    pub fn camera(&self) -> &BattleCamera {
        &self.view.camera
    }
}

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

/// The ways to use a skill: how many metres the fighters are apart, and what
/// they do ([`script`]).
const WAYS: [(f32, &str); 10] = [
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

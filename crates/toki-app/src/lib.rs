//! Cross-platform runner bridging `winit`, `toki-sim`, `toki-render`, and `toki-formats`.

// The browser build can't play online.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod address;
#[cfg(not(target_arch = "wasm32"))]
mod archive;
#[cfg(target_arch = "wasm32")]
#[path = "web_archive.rs"]
mod archive;
#[cfg(not(target_arch = "wasm32"))]
mod catalog;
#[cfg(not(target_arch = "wasm32"))]
mod characters;
#[cfg(not(target_arch = "wasm32"))]
pub mod combo_sweep;
mod controls;
#[cfg(not(target_arch = "wasm32"))]
mod creator;
#[cfg(not(target_arch = "wasm32"))]
mod demonstration;
mod gamepads;
#[cfg(not(target_arch = "wasm32"))]
mod icon;
#[cfg(not(target_arch = "wasm32"))]
mod modes;
#[cfg(not(target_arch = "wasm32"))]
mod online;
mod options;
mod pause;
mod preview;
// The browser version has no quests.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod quest;
#[cfg(not(target_arch = "wasm32"))]
mod quest_list;
#[cfg(not(target_arch = "wasm32"))]
mod quick_match;
#[cfg(not(target_arch = "wasm32"))]
mod replay;
#[cfg(not(target_arch = "wasm32"))]
mod room_visit;
#[cfg(not(target_arch = "wasm32"))]
mod rooms;
mod saved_settings;
// The browser version has no created characters, quests and rooms.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
mod select;
mod shader_store;
#[cfg(not(target_arch = "wasm32"))]
mod skill_triggers;
#[cfg(not(target_arch = "wasm32"))]
pub mod snapshot;
mod sound;
mod sound_loader;
mod stage_loader;
mod target_pick;
#[cfg(not(target_arch = "wasm32"))]
mod user_files;
mod watching;
#[cfg(target_arch = "wasm32")]
mod web_files;
#[cfg(target_arch = "wasm32")]
mod web_log;
// On other systems only its tests use it.
#[cfg(any(target_arch = "wasm32", test))]
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
mod web_modes;

use std::collections::HashSet;
use std::sync::Arc;

#[cfg(not(target_arch = "wasm32"))]
use archive::Archive;
#[cfg(not(target_arch = "wasm32"))]
use catalog::Catalog;
#[cfg(not(target_arch = "wasm32"))]
use characters::Characters;
use controls::{ControlMode, ControlSettings, DeviceState};
#[cfg(not(target_arch = "wasm32"))]
use creator::Creator;
#[cfg(not(target_arch = "wasm32"))]
use demonstration::Demonstrator;
use gamepads::{Gamepads, Sample};
use glam::Vec3;
#[cfg(not(target_arch = "wasm32"))]
use modes::ModeMenu;
#[cfg(not(target_arch = "wasm32"))]
use online::{Online, OnlineSettings};
use options::Settings;
use pause::{Choice, HeldBack, Offer, PadResult, PadWatch, PauseMenu, Press};
use preview::{Preview, PreviewThread};
#[cfg(not(target_arch = "wasm32"))]
use quest::ChosenQuest;
#[cfg(not(target_arch = "wasm32"))]
use quest_list::BestRanks;
#[cfg(not(target_arch = "wasm32"))]
use quick_match::{OnlineGame, QuickMatch};
#[cfg(not(target_arch = "wasm32"))]
use replay::{FAST_FORWARD, ReplayMode, Target, View, clock};
#[cfg(not(target_arch = "wasm32"))]
use room_visit::RoomVisit;
#[cfg(not(target_arch = "wasm32"))]
use rooms::{ListChoice, RoomBrowser};
use select::{Fighter, Match, SelectMenu};
use sound::{GameSound, volumes_from_env};
#[cfg(not(target_arch = "wasm32"))]
use stage_loader::VoiceThread;
#[cfg(target_arch = "wasm32")]
use stage_loader::WebFiles;
use stage_loader::{BattleBundle, SelectBundle};
use target_pick::{Hints, Sight, TargetPicker};
#[cfg(not(target_arch = "wasm32"))]
use toki_audio::bank::Bank;
use toki_audio::battle::MenuSound;
use toki_audio::mixer::Volumes;
use toki_audio::plan::BattleBanks;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::avatar::voice_code;
use toki_formats::body_shape::BodyShape;
use toki_formats::chara::CharaAsset;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::character_rules::CharacterRules;
use toki_formats::combination::Combinations;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::game_files;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::portrait::PortraitKind;
use toki_formats::power_up::PowerUps;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::skill::OtherSkills;
use toki_formats::stage_list::stage_name;
#[cfg(not(target_arch = "wasm32"))]
use toki_formats::stage_list::{DEFAULT_STAGE, StageChoice};
#[cfg(not(target_arch = "wasm32"))]
use toki_net::replay::ReplayTick;
use toki_render::graphics;
use toki_render::loading::{LoadingClock, LoadingTime};
use toki_render::{Renderer, menu};
#[cfg(not(target_arch = "wasm32"))]
use toki_sim::Simulation;
use toki_sim::demo::Step;
use toki_sim::vibration::Vibration;
use toki_sim::{
    AiChoice, BLEND_FRAMES, BacSet, BattleCamera, BattleWorld, BcmSet, CameraIndex, CameraParams,
    CameraPose, CameraStage, CameraStick, CameraSystem, Ending, FIXED_DT, FormChara, FreeCamInput,
    HEALTH_SHOWN, Homebrew, PlayerInput, SpawnTransform, Team, interpolate,
};
use watching::Watching;
#[cfg(target_arch = "wasm32")]
use web_files::{Picked, PickedFiles};
#[cfg(target_arch = "wasm32")]
use web_modes::{Files, ModeMenu};
use web_time::Instant;
use winit::application::ApplicationHandler;
#[cfg(not(target_arch = "wasm32"))]
use winit::dpi::LogicalSize;
use winit::dpi::PhysicalPosition;
use winit::event::{
    DeviceEvent, DeviceId, ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, EventLoop, EventLoopProxy};
#[cfg(not(target_arch = "wasm32"))]
use winit::keyboard::Key;
use winit::keyboard::{KeyCode, PhysicalKey};
#[cfg(not(target_arch = "wasm32"))]
use winit::window::Fullscreen;
use winit::window::{CursorGrabMode, Window, WindowAttributes, WindowId};

#[cfg(target_arch = "wasm32")]
use std::rc::Rc;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen::prelude::*;

#[allow(dead_code)]
enum AppEvent {
    RendererReady(Box<Renderer>),
    RendererError(String),
    BattleLoaded(Box<BattleBundle>),
    BattleError(String),
    #[cfg(not(target_arch = "wasm32"))]
    SelectLoaded(Box<SelectBundle>),
    SelectError(String),
    PreviewLoaded(Box<Preview>),
    /// What came of the file window, or of looking for the last files.
    #[cfg(target_arch = "wasm32")]
    FilesPicked(Picked),
    #[cfg(target_arch = "wasm32")]
    FilesRead(Rc<WebFiles>, Box<SelectBundle>),
    #[cfg(not(target_arch = "wasm32"))]
    VoiceLoaded(Arc<Bank>),
}

struct App {
    #[cfg(target_arch = "wasm32")]
    proxy: EventLoopProxy<AppEvent>,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    pending_bundle: Option<BattleBundle>,
    battle_ready: bool,
    world: BattleWorld,
    /// In slow motion, the battle and the camera's view before the last tick,
    /// to show what lies in between.
    slow_from: Option<Box<(BattleWorld, CameraPose)>>,
    /// Whether the offline battle is in training mode, which has no
    /// beginning and end.
    is_training: bool,
    /// The battle before its first tick, to start it over.
    first_world: Option<Box<BattleWorld>>,
    /// The pause menu while it is open. Offline the battle stands still
    /// meanwhile; online it goes on.
    pause_menu: Option<PauseMenu>,
    /// The quest that is played.
    quest: Option<quest::QuestFiles>,
    /// The mode select, with the last choices. None if something else settled
    /// what is played.
    modes: Option<ModeMenu>,
    /// Whether it is shown instead of a battle.
    is_choosing_mode: bool,
    #[cfg(target_arch = "wasm32")]
    page: web_files::Page,
    #[cfg(target_arch = "wasm32")]
    picked: PickedFiles,
    /// Those that are played with.
    #[cfg(target_arch = "wasm32")]
    files: Option<Rc<WebFiles>>,
    #[cfg(target_arch = "wasm32")]
    is_reading_battle: bool,
    /// What created characters can have.
    #[cfg(not(target_arch = "wasm32"))]
    catalog: Option<Arc<Catalog>>,
    /// The menu for created characters, over the mode select.
    #[cfg(not(target_arch = "wasm32"))]
    creator: Option<Creator>,
    /// The same while the character is tried in a battle, to go back to it.
    #[cfg(not(target_arch = "wasm32"))]
    creator_aside: Option<Creator>,
    /// Shows there what skills do.
    #[cfg(not(target_arch = "wasm32"))]
    demonstrator: Option<Demonstrator>,
    /// Reads the voices that are tried out there.
    #[cfg(not(target_arch = "wasm32"))]
    voices: Option<VoiceThread>,
    /// How many were heard so far.
    #[cfg(not(target_arch = "wasm32"))]
    voices_heard: u32,
    /// The character and stage select, with the last choices.
    select: Option<SelectMenu>,
    /// Whether it is shown instead of a battle.
    is_selecting: bool,
    /// The sounds and the music that go with it.
    select_sounds: BattleBanks,
    previews: Option<PreviewThread>,
    /// The character that the select shows, or will once it is loaded.
    previewed: Option<Fighter>,
    /// Where the mouse took hold of that character. The cursor stays there, and
    /// moving the mouse turns the character.
    turned_from: Option<PhysicalPosition<f64>>,
    /// Whether a battle was chosen and the select screens are leaving.
    is_match_chosen: bool,
    /// How many fighters each side of an offline battle has.
    teams: Vec<usize>,
    /// That battle, if it was read before they have left.
    early_bundle: Option<Box<BattleBundle>>,
    /// What the options change.
    settings: Settings,
    /// How far the mouse wheel turned in a menu since the last whole row.
    menu_scroll: f32,
    pad_watch: PadWatch,
    held_back: HeldBack,
    /// The fighter this machine's input drives and its camera follows.
    local_player: usize,
    #[cfg(not(target_arch = "wasm32"))]
    online_settings: Option<OnlineSettings>,
    #[cfg(not(target_arch = "wasm32"))]
    online: Option<Online>,
    /// The quick match or direct connection, from the mode select until one goes
    /// back there.
    #[cfg(not(target_arch = "wasm32"))]
    quick: Option<OnlineGame>,
    /// The list of rooms, also while the player is in one of them.
    #[cfg(not(target_arch = "wasm32"))]
    browser: Option<RoomBrowser>,
    /// Records the battle, or plays a recorded one back.
    #[cfg(not(target_arch = "wasm32"))]
    replay: Option<ReplayMode>,
    /// Whether that is the one of `TOKI_REPLAY`, for as long as the engine
    /// runs. Otherwise each match gets its own, if the options say so.
    #[cfg(not(target_arch = "wasm32"))]
    has_replay_file: bool,
    /// The stage of the battle.
    #[cfg(not(target_arch = "wasm32"))]
    battle_stage: String,
    /// Whether the window has the keyboard.
    #[cfg(not(target_arch = "wasm32"))]
    focused: bool,
    /// What is drawn: the battle camera's view, or the free camera.
    /// Presentation only, outside the rolled-back state.
    camera: BattleCamera,
    battle_cameras: CameraSystem,
    watching: Watching,
    control_mode: ControlMode,
    gamepads: Gamepads,
    /// Of the player's own gamepad. Presentation only, as the cameras.
    vibration: Vibration,
    /// What the gamepad does when its vibration is switched on.
    sample: Sample,
    /// The player last used the gamepad, and not the keyboard or the mouse.
    uses_gamepad: bool,
    /// Player 1's keys, button layout and flick assist.
    controls: ControlSettings,
    #[cfg(not(target_arch = "wasm32"))]
    stages: StageCycler,
    /// What the title bar shows of the commands.
    #[cfg(not(target_arch = "wasm32"))]
    command_debug: String,
    pressed_keys: HashSet<KeyCode>,
    pressed_mouse: HashSet<MouseButton>,
    /// The cursor is hidden and held, and moving the mouse turns the camera.
    /// Without this, dragging does.
    cursor_captured: bool,
    /// Whether the browser had given the page the mouse in the last frame.
    #[cfg(target_arch = "wasm32")]
    was_locked: bool,
    mouse_dragging: bool,
    last_cursor_pos: Option<PhysicalPosition<f64>>,
    pending_mouse_delta: (f32, f32),
    pending_scroll_delta: f32,
    target_picker: TargetPicker,
    pending_camera_reset: bool,
    sound: GameSound,
    started_at: Instant,
    last_frame: Instant,
    accumulator: f32,
    #[cfg(target_arch = "wasm32")]
    canvas_id: String,
}

/// This machine has read the battle of a quick match first.
#[cfg(not(target_arch = "wasm32"))]
const OTHER_LOADS: &str = "Waiting for the other player to load the battle.";

/// How fast the right stick turns the character of the character select, per
/// second (`Menu::Camera`, 0x140659510).
const TURN_SPEED: f32 = 3.0;
/// How far a pixel of the mouse turns it. The game takes 0.3 times the length
/// of the frame; this is that at 60 frames per second.
const TURN_PER_PIXEL: f32 = 0.3 / 60.0;

/// The spoken lines among the cues of a created character's voice: from which
/// one on, and how many.
#[cfg(not(target_arch = "wasm32"))]
const SPOKEN: (u32, u32) = (72, 18);

/// How long the music of the select screens takes to fade, once they have left,
/// in milliseconds.
const MUSIC_FADE: f32 = 500.0;

/// Default controls plus `controls.cfg` (native: the working directory;
/// web: the `toki-controls` localStorage entry), if there is one.
fn load_control_settings() -> ControlSettings {
    let mut settings = ControlSettings::default();
    #[cfg(not(target_arch = "wasm32"))]
    let text = std::fs::read_to_string("controls.cfg").ok();
    #[cfg(target_arch = "wasm32")]
    let text = web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item("toki-controls").ok().flatten());
    if let Some(text) = text {
        for e in settings.apply_config(&text) {
            log::warn!("controls.cfg: {e}");
        }
        log::info!("loaded control settings");
    }
    settings
}

/// The address of the matchmaking server: `TOKI_SERVER`, or what was typed in
/// the options.
#[cfg(not(target_arch = "wasm32"))]
fn matchmaking_server() -> String {
    let saved = || saved_settings::load().server().map(str::to_owned);
    (std::env::var("TOKI_SERVER").ok())
        .or_else(saved)
        .map(|server| server.trim().to_owned())
        .filter(|server| !server.is_empty())
        .filter(|server| {
            let is_good = address::server_address(server).is_some();
            if !is_good {
                log::warn!("`{server}` is no address of a matchmaking server");
            }
            is_good
        })
        .unwrap_or_else(|| address::DEFAULT_SERVER.to_owned())
}

/// A computer opponent shouldn't fight every battle alike.
fn new_seed() -> u32 {
    let now = web_time::SystemTime::now().duration_since(web_time::UNIX_EPOCH);
    now.map_or(0, |t| t.as_millis() as u32)
}

/// How the game has a computer fight outside of quests and training: the
/// character's own rules get stronger with the level of its opponent.
const OPPONENT: AiChoice = AiChoice::Mode(0);

/// Gives the battle a beginning and an end, and the computer its fighters.
fn begin_match(world: &mut BattleWorld, is_cpu: impl Fn(usize) -> bool) {
    world.begin_demo(Ending::Full);
    for index in 0..world.fighters.len() {
        world.set_ai(index, is_cpu(index).then_some(OPPONENT));
    }
}

/// The team of each fighter, in the order in which they are chosen, for teams
/// with this many.
fn teams_of(sizes: &[usize]) -> Vec<Team> {
    let teams = Team::ALL.into_iter().zip(sizes);
    let members = teams.flat_map(|(team, &size)| std::iter::repeat_n(team, size));
    members.collect()
}

/// A fresh battle with player 1's control settings.
fn new_world(controls: &ControlSettings, teams: &[Team]) -> BattleWorld {
    let mut world = BattleWorld::new_battle(teams);
    if let Some(p1) = world.fighters.get_mut(world.player_index) {
        p1.set_controls(controls.layout(), controls.flick_assist);
        // The web build has no environment, so it keeps the game's rules.
        p1.homebrew = Homebrew::from_env(|name| std::env::var(name).ok());
    }
    world
}

/// Whether pressing `code` switches between windowed and borderless
/// fullscreen: F11, or Enter with either Alt held.
#[cfg(not(target_arch = "wasm32"))]
fn is_fullscreen_shortcut(code: KeyCode, held: &HashSet<KeyCode>) -> bool {
    match code {
        KeyCode::F11 => true,
        KeyCode::Enter => held.contains(&KeyCode::AltLeft) || held.contains(&KeyCode::AltRight),
        _ => false,
    }
}

/// Whether a key pastes from the clipboard: the paste key, Ctrl+V, Cmd+V or
/// Shift+Insert. `logical` finds the V of other keyboard layouts.
#[cfg(not(target_arch = "wasm32"))]
fn is_paste_shortcut(code: KeyCode, logical: &Key, held: &HashSet<KeyCode>) -> bool {
    let holds = |keys: [KeyCode; 2]| keys.iter().any(|key| held.contains(key));
    let is_v = match logical {
        Key::Character(c) if c.is_ascii() => c.eq_ignore_ascii_case("v"),
        // Layouts without Latin letters keep it in its usual place.
        _ => code == KeyCode::KeyV,
    };
    let has_control = holds([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let has_command = holds([KeyCode::SuperLeft, KeyCode::SuperRight]);
    // AltGr counts as Ctrl and Alt on Windows, and types letters.
    let has_alt = holds([KeyCode::AltLeft, KeyCode::AltRight]);
    match code {
        KeyCode::Paste => true,
        KeyCode::Insert => holds([KeyCode::ShiftLeft, KeyCode::ShiftRight]),
        _ => is_v && !has_alt && (has_control || (cfg!(target_os = "macos") && has_command)),
    }
}

/// The text in the clipboard. Nothing if it holds something else.
#[cfg(not(target_arch = "wasm32"))]
fn clipboard_text() -> String {
    let text = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text());
    text.unwrap_or_else(|error| {
        log::warn!("nothing to paste: {error}");
        String::new()
    })
}

/// Borderless fullscreen on the monitor the window is on, which keeps the
/// desktop's resolution and refresh rate, or nothing for a window.
#[cfg(not(target_arch = "wasm32"))]
fn display_mode(fullscreen: bool) -> Option<Fullscreen> {
    fullscreen.then_some(Fullscreen::Borderless(None))
}

/// Loads stages in the background for the desktop build, which has no menu
/// yet: PageUp and PageDown step through the stages in the CPK.
#[cfg(not(target_arch = "wasm32"))]
struct StageCycler {
    proxy: EventLoopProxy<AppEvent>,
    cpk_path: std::path::PathBuf,
    stages: Vec<StageChoice>,
    /// Stage last asked for.
    code: String,
    fighters: Vec<Fighter>,
    /// How many of them are in each team.
    teams: Vec<usize>,
    /// The cue of the music, if it is not that of the stage.
    music: Option<u32>,
    /// The quest to play, which has its own stage and opponents.
    quest: Option<ChosenQuest>,
    /// What the player's fighter gets offline, to try skills that no
    /// character on the select screen has: the settings `TOKI_SUPERS` and
    /// `TOKI_AWOKEN`.
    others: OtherSkills,
    /// The same from `TOKI_SUPER_SOUL`.
    super_soul: Option<u16>,
    /// The fighters are settled, by another player or by a replay.
    is_online: bool,
    loading: bool,
    /// The fighters of the battle that was loaded last.
    loaded: Vec<Fighter>,
}

#[cfg(not(target_arch = "wasm32"))]
impl StageCycler {
    fn new(proxy: EventLoopProxy<AppEvent>, cpk_path: std::path::PathBuf, code: String) -> Self {
        let stages = stage_loader::list_stages_in_cpk(&cpk_path).unwrap_or_else(|e| {
            log::warn!("no stage list: {e}");
            Vec::new()
        });
        Self {
            proxy,
            cpk_path,
            stages,
            code,
            fighters: stage_loader::default_fighters(),
            teams: vec![1, 1],
            music: None,
            quest: None,
            others: OtherSkills::NONE,
            super_soul: None,
            is_online: false,
            loading: false,
            loaded: Vec::new(),
        }
    }

    fn load(&mut self) {
        self.loading = true;
        let (proxy, cpk_path) = (self.proxy.clone(), self.cpk_path.clone());
        let (code, mut fighters) = (self.code.clone(), self.fighters.clone());
        if let Some(player) = fighters.first_mut().filter(|_| !self.is_online) {
            let ids = player.others.ids;
            player.others = OtherSkills {
                ids,
                ..self.others.clone()
            };
            player.super_soul = self.super_soul.or(player.super_soul);
        }
        self.loaded = fighters.clone();
        let (teams, music) = (self.teams.clone(), self.music);
        let quest = self.quest.clone();
        std::thread::spawn(move || {
            let names: Vec<_> = (fighters.iter())
                .map(|f| format!("{}_{:03}", f.code, f.costume))
                .collect();
            log::info!(
                "Loading {} + {} in-place from {}...",
                stage_label(&code),
                names.join("/"),
                cpk_path.display()
            );
            let bundle = stage_loader::load_battle_from_cpk(
                &cpk_path,
                &code,
                &fighters,
                teams,
                music,
                quest.as_ref(),
            );
            let event = match bundle {
                Ok(bundle) => AppEvent::BattleLoaded(Box::new(bundle)),
                Err(err) => AppEvent::BattleError(err),
            };
            let _ = proxy.send_event(event);
        });
    }

    /// Loads the character and stage select.
    fn load_select(&self) {
        let (proxy, cpk_path) = (self.proxy.clone(), self.cpk_path.clone());
        std::thread::spawn(move || {
            let event = match stage_loader::load_select_from_cpk(&cpk_path) {
                Ok(bundle) => AppEvent::SelectLoaded(Box::new(bundle)),
                Err(err) => AppEvent::SelectError(err),
            };
            let _ = proxy.send_event(event);
        });
    }

    /// Loads the next (or previous) stage, unless one is still loading.
    fn step(&mut self, forward: bool) {
        let n = self.stages.len();
        if self.loading || n == 0 {
            return;
        }
        let next = match self.stages.iter().position(|s| s.code == self.code) {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None => 0,
        };
        self.code = self.stages[next].code.clone();
        self.load();
    }
}

/// In a browser the title is that of the page.
fn set_title(window: &Window, title: &str) {
    window.set_title(title);
    #[cfg(target_arch = "wasm32")]
    if let Some(document) = web_sys::window().and_then(|w| w.document()) {
        document.set_title(title);
    }
}

/// A stage's name and code, for logs and titles.
fn stage_label(code: &str) -> String {
    match stage_name(code) {
        Some(name) => format!("{name} ({code})"),
        None => code.to_owned(),
    }
}

impl App {
    fn new(
        #[cfg(target_arch = "wasm32")] proxy: EventLoopProxy<AppEvent>,
        #[cfg(target_arch = "wasm32")] canvas_id: String,
        #[cfg(target_arch = "wasm32")] page: web_files::Page,
        #[cfg(not(target_arch = "wasm32"))] stages: StageCycler,
        #[cfg(not(target_arch = "wasm32"))] online_settings: Option<OnlineSettings>,
        #[cfg(not(target_arch = "wasm32"))] replay: Option<ReplayMode>,
    ) -> Self {
        let now = Instant::now();
        #[cfg(target_arch = "wasm32")]
        let local_player = 0;
        #[cfg(not(target_arch = "wasm32"))]
        let local_player = match (&online_settings, &replay) {
            (Some(online), _) => online.player,
            (None, Some(replay)) => replay.player().unwrap_or(0),
            (None, None) => 0,
        };
        let mut controls = load_control_settings();
        let mut volumes = Settings::default().volumes(Volumes::default());
        let saved = saved_settings::load();
        for e in saved.apply(&mut controls, &mut volumes) {
            log::warn!("saved options: {e}");
        }
        let world = new_world(&controls, &teams_of(&[1, 1]));
        let sound = GameSound::new(volumes_from_env(volumes, |name| std::env::var(name).ok()));
        Self {
            settings: Settings {
                #[cfg(not(target_arch = "wasm32"))]
                server: matchmaking_server(),
                #[cfg(not(target_arch = "wasm32"))]
                player_name: (saved.player_name())
                    // The file can have been written by hand.
                    .filter(|name| toki_net::is_name(name))
                    .unwrap_or(address::DEFAULT_NAME)
                    .to_owned(),
                exact_hud: saved.exact_hud(),
                physics: saved.physics(),
                record_replays: saved.record_replays(),
                vibration: saved.vibration(),
                fullscreen: saved.fullscreen(),
                graphics: saved.graphics(),
                enhanced_graphics: graphics::enhanced(),
                ..Settings::new(&controls, sound.volumes())
            },
            menu_scroll: 0.0,
            #[cfg(target_arch = "wasm32")]
            proxy,
            window: None,
            renderer: None,
            pending_bundle: None,
            battle_ready: false,
            world,
            slow_from: None,
            is_training: true,
            first_world: None,
            pause_menu: None,
            quest: None,
            #[cfg(not(target_arch = "wasm32"))]
            modes: None,
            #[cfg(target_arch = "wasm32")]
            modes: Some(ModeMenu::new()),
            is_choosing_mode: cfg!(target_arch = "wasm32"),
            #[cfg(target_arch = "wasm32")]
            page,
            #[cfg(target_arch = "wasm32")]
            picked: PickedFiles::default(),
            #[cfg(target_arch = "wasm32")]
            files: None,
            #[cfg(target_arch = "wasm32")]
            is_reading_battle: false,
            #[cfg(not(target_arch = "wasm32"))]
            catalog: None,
            #[cfg(not(target_arch = "wasm32"))]
            creator: None,
            #[cfg(not(target_arch = "wasm32"))]
            creator_aside: None,
            #[cfg(not(target_arch = "wasm32"))]
            demonstrator: None,
            #[cfg(not(target_arch = "wasm32"))]
            voices: None,
            #[cfg(not(target_arch = "wasm32"))]
            voices_heard: 0,
            select: None,
            is_selecting: false,
            select_sounds: BattleBanks::default(),
            previews: None,
            previewed: None,
            turned_from: None,
            is_match_chosen: false,
            teams: vec![1, 1],
            early_bundle: None,
            pad_watch: PadWatch::default(),
            held_back: HeldBack::default(),
            local_player,
            #[cfg(not(target_arch = "wasm32"))]
            online_settings,
            #[cfg(not(target_arch = "wasm32"))]
            online: None,
            #[cfg(not(target_arch = "wasm32"))]
            quick: None,
            #[cfg(not(target_arch = "wasm32"))]
            browser: None,
            #[cfg(not(target_arch = "wasm32"))]
            has_replay_file: replay.is_some(),
            #[cfg(not(target_arch = "wasm32"))]
            replay,
            #[cfg(not(target_arch = "wasm32"))]
            battle_stage: String::new(),
            #[cfg(not(target_arch = "wasm32"))]
            focused: true,
            camera: BattleCamera::default(),
            battle_cameras: CameraSystem::new(controls.camera),
            watching: Watching::default(),
            control_mode: ControlMode::Fighter,
            gamepads: Gamepads::new(),
            vibration: Vibration::default(),
            sample: Sample::default(),
            uses_gamepad: false,
            controls,
            #[cfg(not(target_arch = "wasm32"))]
            stages,
            #[cfg(not(target_arch = "wasm32"))]
            command_debug: String::new(),
            pressed_keys: HashSet::new(),
            pressed_mouse: HashSet::new(),
            cursor_captured: false,
            #[cfg(target_arch = "wasm32")]
            was_locked: false,
            mouse_dragging: false,
            last_cursor_pos: None,
            pending_mouse_delta: (0.0, 0.0),
            pending_scroll_delta: 0.0,
            target_picker: TargetPicker::default(),
            pending_camera_reset: false,
            sound,
            started_at: now,
            last_frame: now,
            accumulator: 0.0,
            #[cfg(target_arch = "wasm32")]
            canvas_id,
        }
    }

    fn install_bundle(&mut self, bundle: BattleBundle) {
        for w in bundle
            .stage
            .warnings
            .iter()
            .chain(&bundle.stage.collision.warnings)
        {
            log::warn!("stage {}: {w}", bundle.stage.code);
        }
        for (_, chara) in &bundle.characters {
            for w in &chara.warnings {
                log::warn!("chara {}_{:03}: {w}", chara.code, chara.costume);
            }
        }

        // A stage change starts the battle over.
        self.world = new_world(&self.controls, &bundle.sides());
        let (camera_params, camera_stage) =
            set_up_battle(&mut self.world, &bundle, self.local_player);

        // Online the machines agree on another one.
        self.world.reseed(new_seed());
        self.quest.clone_from(&bundle.quest);
        if let Some(quest) = &bundle.quest {
            quest.begin(
                &mut self.world,
                &bundle.stage,
                bundle.player_count(),
                bundle.sounds.quest.as_deref(),
            );
        } else if self.owns_battle() && !self.is_training {
            begin_match(&mut self.world, |index| index != self.local_player);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.battle_stage.clone_from(&bundle.stage.code);
            self.begin_replay();
        }
        self.first_world = Some(Box::new(self.world.clone()));
        if self.trains() {
            self.world.set_training(self.settings.training);
        }

        self.battle_cameras
            .set_stage(camera_params, Arc::new(camera_stage));
        self.battle_cameras.set_scenes(bundle.camera_scenes());
        self.vibration.set_table(bundle.vibration());
        self.reset_cameras();
        self.sound.wake();
        self.sound.battle.begin(bundle.sounds.clone());
        for fighter in &self.world.fighters {
            log::info!(
                "Spawned {} ({:?}) at ({:.2}, {:.2}, {:.2}) facing ({:.2}, {:.2}, {:.2})",
                fighter.name,
                fighter.team,
                fighter.position.x,
                fighter.position.y,
                fighter.position.z,
                fighter.facing.x,
                fighter.facing.y,
                fighter.facing.z
            );
        }

        #[cfg(not(target_arch = "wasm32"))]
        if let Some(settings) = self.online_settings {
            // Any number that is unlikely to come up twice.
            let seed_share = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |t| t.as_micros() as u32);
            self.online = Online::new(settings, &bundle.stage.code, &self.controls, seed_share)
                .inspect_err(|e| log::error!("online: {e}; playing offline"))
                .ok();
        } else {
            self.online = (self.quick.as_ref()).and_then(|game| game.online(&self.controls));
        }

        if let Some(renderer) = &mut self.renderer {
            // A stage change keeps showing the last battle.
            let mut clock = loading_clock(self.started_at, !self.battle_ready);
            upload_bundle(renderer, &bundle, &mut clock);
            self.battle_ready = true;
            self.last_frame = Instant::now();
            self.accumulator = 0.0;
            if let Some(window) = &self.window {
                set_title(
                    window,
                    &format!("Toki-Toki Engine — {}", stage_label(&bundle.stage.code)),
                );
                window.request_redraw();
            }
        } else {
            self.pending_bundle = Some(bundle);
        }
        // A browser wants a click first.
        #[cfg(not(target_arch = "wasm32"))]
        self.update_cursor_capture();
    }

    /// Begins the recording or the playback of a battle that is about to start.
    /// Online, the recording begins once both players are there.
    #[cfg(not(target_arch = "wasm32"))]
    fn begin_replay(&mut self) {
        if !self.has_replay_file {
            // What is left of the last one is written now.
            self.replay = None;
            // They don't say which quest it was.
            let is_plain = self.quest.is_none() && !self.trains();
            if self.settings.record_replays && is_plain {
                self.replay = Target::of_player().map(ReplayMode::ToRecord);
                if self.replay.is_none() {
                    log::warn!("replay: there is no folder for them; not recording");
                }
            }
        }
        if self.online_settings.is_none()
            && self.quick.is_none()
            && let Some(replay) = &mut self.replay
        {
            let fighters = &self.stages.loaded;
            replay.begin(
                &self.battle_stage,
                fighters,
                &self.controls,
                &mut self.world,
            );
        }
    }

    /// Whether the battle is in training mode. The others have to agree on
    /// everything, or are recorded without it.
    fn trains(&self) -> bool {
        self.is_training && self.owns_battle()
    }

    /// Looks at the battle as at its start.
    fn reset_cameras(&mut self) {
        self.slow_from = None;
        self.watching = Watching::default();
        self.camera = BattleCamera::default();
        let view = self.world.seen_by(self.watching.subject(self.local_player));
        self.camera
            .snap_to_world(&view.fighters, view.player_index, view.player_target());
        self.battle_cameras.reset(&view);
        self.vibration.reset(&self.world, self.local_player);
        self.show_battle_camera();
    }

    /// Moves the battle cameras on by a tick that the player took part in.
    /// The gamepad shakes with them.
    fn follow_battle(&mut self, view: &BattleWorld, look: &CameraStick) {
        self.battle_cameras.update(view, look);
        // While they watch an ally, the camera's shakes are not theirs.
        let shakes = match view.player_index == self.local_player {
            true => self.battle_cameras.shakes(),
            false => &[],
        };
        self.vibration.watch(view, self.local_player, shakes);
    }

    /// Shakes the gamepad as the battle asks for, while it is played with it,
    /// or to show that its vibration was switched on.
    fn vibrate(&mut self, seconds: f32) {
        #[cfg(not(target_arch = "wasm32"))]
        let is_in_front = self.focused;
        #[cfg(target_arch = "wasm32")]
        let is_in_front = true;
        let is_on = self.settings.vibration
            && self.uses_gamepad
            && is_in_front
            && self.battle_ready
            && !self.is_paused();
        let sample = self.sample.run(seconds).filter(|_| is_in_front);
        let levels = sample.or_else(|| is_on.then(|| self.vibration.levels()));
        self.gamepads.vibrate(levels.unwrap_or_default());
    }

    /// Whether this machine may start the battle over: not one that is shared
    /// with another player, or that `TOKI_REPLAY` records or plays back.
    fn can_restart(&self) -> bool {
        self.owns_battle() && self.battle_ready && self.first_world.is_some()
    }

    /// Whether nothing else has to know how the battle goes: neither another
    /// player nor the replay of `TOKI_REPLAY`.
    fn owns_battle(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.online_settings.is_some() || self.quick.is_some() || self.has_replay_file {
            return false;
        }
        true
    }

    /// Puts the fighters back to where and how they started. The music plays
    /// on.
    fn restart_battle(&mut self) {
        let Some(first) = self.first_world.as_deref().filter(|_| self.can_restart()) else {
            return;
        };
        self.world = first.clone();
        self.world.reseed(new_seed());
        // It is another match, with a recording of its own.
        #[cfg(not(target_arch = "wasm32"))]
        self.begin_replay();
        if self.trains() {
            self.world.set_training(self.settings.training);
        }
        self.reset_cameras();
        self.sound.battle.jump();
        if let Some(renderer) = &mut self.renderer {
            renderer.restart_battle();
        }
        log::info!("battle restarted");
    }

    /// Whether the battle only tries a character of the creator.
    fn is_preview_battle(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.creator_aside.is_some() {
            return true;
        }
        false
    }

    /// Whether one can go from the battle back to the character select.
    fn can_select(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let is_quick = self.quick.is_some();
        #[cfg(target_arch = "wasm32")]
        let is_quick = false;
        // From there, those of a room go on together.
        #[cfg(not(target_arch = "wasm32"))]
        if self.room().is_some() {
            return false;
        }
        self.select.is_some()
            && !self.is_selecting
            && !self.is_preview_battle()
            && (self.owns_battle() || is_quick)
            && self.battle_ready
            && !self.is_loading()
    }

    /// Whether one can go from here back to the mode select.
    fn can_change_mode(&self) -> bool {
        if self.modes.is_some() && !self.is_choosing_mode && !self.is_preview_battle() {
            return (self.is_selecting || self.battle_ready) && !self.is_loading();
        }
        false
    }

    /// Whether another battle is being read, which would start over whatever is
    /// shown by then.
    fn is_loading(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.stages.loading {
            return true;
        }
        #[cfg(target_arch = "wasm32")]
        if self.is_reading_battle {
            return true;
        }
        false
    }

    /// Ends the battle and the connection to the other player, if there are
    /// any.
    fn leave_battle(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.online = None;
            self.online_settings = None;
            if !self.has_replay_file {
                self.replay = None;
            }
        }
        self.local_player = 0;
        self.is_match_chosen = false;
        self.early_bundle = None;
        self.battle_ready = false;
        self.first_world = None;
        self.accumulator = 0.0;
        if let Some(renderer) = &mut self.renderer {
            renderer.end_battle();
        }
    }

    /// Shows the mode select over the loading screen. Only its online pages have
    /// music.
    fn open_modes(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.quick = None;
            self.browser = None;
        }
        self.show_modes();
    }

    /// The same, but a room or the list of rooms can go over it.
    fn show_modes(&mut self) {
        self.leave_battle();
        self.is_selecting = false;
        self.is_choosing_mode = true;
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(modes) = &mut self.modes {
            modes.set_ranks(&BestRanks::load());
        }
        self.sound.battle.begin(BattleBanks {
            music: None,
            stage: None,
            ..self.select_sounds.clone()
        });
        if let Some(window) = &self.window {
            set_title(window, "Toki-Toki Engine — Mode Select");
        }
        self.update_cursor_capture();
    }

    /// Plays the sounds of the mode select, and does what was chosen.
    #[cfg(not(target_arch = "wasm32"))]
    fn note_modes(&mut self, chosen: Option<modes::Choice>, event_loop: &ActiveEventLoop) {
        if let Some(modes) = &mut self.modes {
            self.sound.play_menu(modes.take_sounds());
        }
        match chosen {
            None => {}
            Some(
                choice @ (modes::Choice::Training
                | modes::Choice::Battle(_)
                | modes::Choice::Quest(_)),
            ) => {
                self.is_training = choice == modes::Choice::Training;
                (self.teams, self.stages.quest) = match choice {
                    modes::Choice::Battle(teams) => (teams, None),
                    modes::Choice::Quest(quest) => (vec![1], Some(quest)),
                    _ => (vec![1, 1], None),
                };
                self.is_choosing_mode = false;
                self.open_select();
            }
            Some(modes::Choice::Online(settings)) => {
                let (data, rules) = (self.data_checksum(), self.character_rules());
                let quick = QuickMatch::direct(settings, data, rules);
                self.start_quick_match(OnlineGame::Quick(Box::new(quick)));
            }
            Some(modes::Choice::QuickMatch) => {
                let server = self.settings.server.clone();
                let (data, rules) = (self.data_checksum(), self.character_rules());
                let quick = QuickMatch::new(server, data, rules);
                self.start_quick_match(OnlineGame::Quick(Box::new(quick)));
            }
            Some(modes::Choice::CreateRoom(plan)) => {
                let room = plan.room(&self.settings.player_name);
                let (data, rules) = (self.data_checksum(), self.character_rules());
                let visit = RoomVisit::host(&self.settings.server, data, rules, room);
                self.quick = Some(OnlineGame::Room(Box::new(visit)));
            }
            Some(modes::Choice::SearchRooms(conditions)) => {
                let server = self.settings.server.clone();
                let build = quick_match::build(self.data_checksum());
                self.browser = RoomBrowser::new(server, build, conditions)
                    .inspect_err(|e| log::error!("rooms: {e}"))
                    .ok();
            }
            Some(modes::Choice::Create) => self.open_creator(),
            Some(modes::Choice::Options) => {
                self.pause_menu = Some(PauseMenu::only_options(&self.settings));
            }
            Some(modes::Choice::CloseGame) => event_loop.exit(),
        }
    }

    /// The same in a browser.
    #[cfg(target_arch = "wasm32")]
    fn note_modes(&mut self, chosen: Option<web_modes::Choice>, _: &ActiveEventLoop) {
        if let Some(modes) = &mut self.modes {
            self.sound.play_menu(modes.take_sounds());
        }
        match chosen {
            None => {}
            Some(web_modes::Choice::OpenFiles { is_plain }) => {
                let proxy = self.proxy.clone();
                self.page.open(is_plain, move |picked| {
                    let _ = proxy.send_event(AppEvent::FilesPicked(picked));
                });
            }
            Some(choice @ (web_modes::Choice::Training | web_modes::Choice::Battle(_))) => {
                self.is_training = choice == web_modes::Choice::Training;
                self.teams = match choice {
                    web_modes::Choice::Battle(teams) => teams,
                    _ => vec![1, 1],
                };
                self.is_choosing_mode = false;
                self.open_select();
            }
            Some(web_modes::Choice::Options) => {
                self.pause_menu = Some(PauseMenu::only_options(&self.settings));
            }
        }
    }

    /// Reads the files once all that it takes are there, or says in the mode
    /// select what is missing.
    #[cfg(target_arch = "wasm32")]
    fn note_picked(&mut self, picked: Picked) {
        let Some(modes) = &mut self.modes else {
            return;
        };
        let problem = match picked {
            Picked::Files(files) => match (self.picked.add(files), self.picked.whole()) {
                (true, Ok(files)) => {
                    modes.set_files(Files::Reading);
                    let proxy = self.proxy.clone();
                    wasm_bindgen_futures::spawn_local(async move {
                        let read = async {
                            let files = WebFiles::open(files).await?;
                            let select = stage_loader::load_select_from_web(&files).await?;
                            Ok((files, select))
                        };
                        let _ = proxy.send_event(match read.await {
                            Ok((files, select)) => {
                                AppEvent::FilesRead(Rc::new(files), Box::new(select))
                            }
                            Err(e) => AppEvent::SelectError(e),
                        });
                    });
                    return;
                }
                (_, Err(missing)) => missing.to_owned(),
                (false, Ok(_)) => "None of these is data.cpk, data0.cpk, data1.cpk or your list from Steam.".to_owned(),
            },
            Picked::NeedsPermission => {
                modes.set_files(Files::Remembered);
                return;
            }
            Picked::Nothing => return,
            Picked::Cancelled => {
                modes.offer_plain_files();
                return;
            }
            Picked::Denied => {
                "The browser may not use the last files. Confirm to select them again.".to_owned()
            }
            Picked::Moved => {
                "The last files are not where they were. Confirm to select them again.".to_owned()
            }
            Picked::NeedsKey => {
                "The browser only opens its file window for a key or the mouse. Press Enter or click."
                    .to_owned()
            }
            Picked::Failed(e) => {
                log::error!("file window: {e}");
                modes.offer_plain_files();
                "The browser did not open its file window.".to_owned()
            }
        };
        modes.set_files(Files::Problem(problem));
    }

    /// Reads a battle while the select screens leave.
    #[cfg(target_arch = "wasm32")]
    fn read_battle(&mut self, chosen: Match) {
        let Some(files) = self.files.clone() else {
            return;
        };
        self.is_reading_battle = true;
        let proxy = self.proxy.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let Match {
                stage,
                fighters,
                teams,
                music,
                ..
            } = chosen;
            let bundle =
                stage_loader::load_battle_from_web(&files, &stage, &fighters, teams, music).await;
            let _ = proxy.send_event(match bundle {
                Ok(bundle) => AppEvent::BattleLoaded(Box::new(bundle)),
                Err(e) => AppEvent::BattleError(e),
            });
        });
    }

    /// Whether a room or the list of rooms has the controls.
    #[cfg(not(target_arch = "wasm32"))]
    fn has_lobby(&self) -> bool {
        self.is_choosing_mode && (self.browser.is_some() || self.is_in_room())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn is_in_room(&self) -> bool {
        self.room().is_some_and(RoomVisit::is_in_room)
    }

    /// The room that the player is in, or on the way to, also during a battle.
    #[cfg(not(target_arch = "wasm32"))]
    fn room(&self) -> Option<&RoomVisit> {
        self.quick.as_ref()?.room()
    }

    /// The one whose page is to be seen.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_room(&mut self) -> Option<&mut RoomVisit> {
        (self.quick.as_mut()?.room_mut()).filter(|room| room.is_in_room())
    }

    /// The page of the room or the list of rooms.
    #[cfg(not(target_arch = "wasm32"))]
    fn lobby_page(&self) -> Option<menu::Page> {
        if !self.is_choosing_mode {
            return None;
        }
        match self.room().filter(|room| room.is_in_room()) {
            Some(room) => Some(room.view()),
            None => Some(self.browser.as_ref()?.view()),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn press_in_lobby(&mut self, press: Press) {
        if let Some(room) = self.open_room() {
            let event = room.press(press);
            self.note_quick_match(event);
        } else if let Some(browser) = &mut self.browser {
            let choice = browser.press(press);
            self.note_browser(choice);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn point_in_lobby(&mut self) {
        let Some((place, size)) = self.cursor() else {
            return;
        };
        if let Some(room) = self.open_room() {
            room.point(place, size);
        } else if let Some(browser) = &mut self.browser {
            browser.point(place, size);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn click_in_lobby(&mut self, button: MouseButton) {
        let Some((place, size)) = self.cursor() else {
            return;
        };
        let hint = (self.renderer.as_ref()).and_then(|renderer| renderer.hint_at(place));
        if let Some(room) = self.open_room() {
            let event = room.click(button, place, size, hint);
            self.note_quick_match(event);
        } else if let Some(browser) = &mut self.browser {
            let choice = browser.click_at(button, place, size, hint);
            self.note_browser(choice);
        }
    }

    /// Goes into the room that was chosen, or back to the conditions.
    #[cfg(not(target_arch = "wasm32"))]
    fn note_browser(&mut self, choice: Option<ListChoice>) {
        match choice {
            None => {}
            Some(ListChoice::Join(room, pass)) => {
                let (data, rules) = (self.data_checksum(), self.character_rules());
                let Settings {
                    server,
                    player_name,
                    ..
                } = &self.settings;
                let visit = RoomVisit::join(server, data, rules, (&room, pass), player_name);
                self.quick = Some(OnlineGame::Room(Box::new(visit)));
            }
            Some(ListChoice::Back) => {
                self.play_lobby_sounds();
                self.browser = None;
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn play_lobby_sounds(&mut self) {
        if let Some(room) = self.quick.as_mut().and_then(OnlineGame::room_mut) {
            self.sound.play_menu(room.take_sounds());
        }
        if let Some(browser) = &mut self.browser {
            self.sound.play_menu(browser.take_sounds());
        }
    }

    /// Stands for the game's files, which have to be the same for two players.
    #[cfg(not(target_arch = "wasm32"))]
    fn data_checksum(&self) -> u64 {
        let data = Archive::open(&self.stages.cpk_path).map(|cpk| cpk.checksum());
        let data = data.inspect_err(|e| log::warn!("quick match: {e}"));
        data.unwrap_or_default()
    }

    /// What created characters can have online.
    #[cfg(not(target_arch = "wasm32"))]
    fn character_rules(&self) -> Option<Arc<CharacterRules>> {
        Some(self.catalog.as_ref()?.rules.clone())
    }

    /// Shows the character select for a match against another player.
    #[cfg(not(target_arch = "wasm32"))]
    fn start_quick_match(&mut self, quick: OnlineGame) {
        self.quick = Some(quick);
        self.stages.quest = None;
        self.is_training = false;
        self.is_choosing_mode = false;
        self.open_select();
    }

    /// Shows the menu for created characters. The music of the character select
    /// goes with it.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_creator(&mut self) {
        let Some(catalog) = self.catalog.clone() else {
            log::warn!("characters can't be created: some of the game's files are missing");
            return;
        };
        self.show_creator(Creator::new(catalog, Characters::of_player()));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn show_creator(&mut self, creator: Creator) {
        self.creator = Some(creator);
        self.demonstrator = Some(Demonstrator::new(self.stages.cpk_path.clone()));
        self.sound.battle.begin(self.select_sounds.clone());
        if let Some(window) = &self.window {
            set_title(window, "Toki-Toki Engine — Create Character");
        }
    }

    /// Plays the sounds of that menu, and leaves it when the player is done.
    #[cfg(not(target_arch = "wasm32"))]
    fn note_creator(&mut self) {
        let Some(creator) = &mut self.creator else {
            return;
        };
        self.sound.play_menu(creator.take_sounds());
        if let (Some((race, voice)), Some(voices)) = (creator.take_voice(), &self.voices) {
            voices.load(voice_code(race, voice));
        }
        let tried = creator.take_battle();
        if creator.is_done() {
            self.hide_creator();
            self.open_modes();
        } else if let Some(tried) = tried {
            self.creator_aside = self.hide_creator();
            self.try_in_battle(tried);
        }
    }

    /// Clears that menu away, with the character and the panel beside it.
    #[cfg(not(target_arch = "wasm32"))]
    fn hide_creator(&mut self) -> Option<Creator> {
        self.stop_turning();
        self.demonstrator = None;
        self.previewed = None;
        if let Some(renderer) = &mut self.renderer {
            renderer.set_preview(None);
            renderer.look_at_face(false);
            renderer.show_display(None);
        }
        self.creator.take()
    }

    /// Starts training with a created character in the place of the skill
    /// demonstrations, against the same opponent.
    #[cfg(not(target_arch = "wasm32"))]
    fn try_in_battle(&mut self, fighter: Fighter) {
        self.is_choosing_mode = false;
        self.is_training = true;
        self.sound.battle.player().stop_all(MUSIC_FADE);
        self.stages.code = demonstration::STAGE.to_owned();
        self.stages.fighters = vec![fighter, Fighter::new(demonstration::FOE, 0)];
        self.stages.teams = vec![1, 1];
        self.stages.music = None;
        self.stages.quest = None;
        self.stages.is_online = false;
        self.stages.load();
    }

    /// Goes from that battle back to where the creator was left.
    #[cfg(not(target_arch = "wasm32"))]
    fn return_to_creator(&mut self) {
        if let Some(creator) = self.creator_aside.take() {
            self.open_modes();
            self.show_creator(creator);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn click_in_creator(&mut self, button: MouseButton) {
        let Some((place, size)) = self.cursor() else {
            return;
        };
        let renderer = self.renderer.as_ref();
        let hint = renderer.and_then(|renderer| renderer.hint_at(place));
        let is_near = renderer.is_some_and(|renderer| renderer.is_near_preview(place));
        let Some(creator) = &mut self.creator else {
            return;
        };
        if !creator.click_at(button, place, size, hint) && button == MouseButton::Left && is_near {
            self.start_turning();
        }
        self.note_creator();
    }

    fn click_in_modes(&mut self, button: MouseButton, event_loop: &ActiveEventLoop) {
        let hint = (self.cursor().zip(self.renderer.as_ref()))
            .and_then(|((place, _), renderer)| renderer.hint_at(place));
        if let (Some((place, size)), Some(modes)) = (self.cursor(), &mut self.modes) {
            let chosen = modes.click_at(button, place, size, hint);
            self.note_modes(chosen, event_loop);
        }
    }

    /// Ends the battle, if there is one, and shows the character select.
    fn open_select(&mut self) {
        let Some(select) = &mut self.select else {
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(catalog) = &self.catalog {
            let room = self.quick.as_ref().and_then(OnlineGame::room);
            let is_unrestricted = room.is_some_and(RoomVisit::is_unrestricted);
            let characters = Characters::of_player().load();
            select.set_custom(catalog.roster(&characters, is_unrestricted));
        }
        #[cfg(not(target_arch = "wasm32"))]
        match &self.quick {
            // The others choose for themselves.
            Some(game) if game.room().is_some_and(|room| !room.picks_stage()) => {
                select.reopen_without_stages();
            }
            Some(_) => select.reopen(&[1]),
            None if self.stages.quest.is_some() => select.reopen_without_stages(),
            None => select.reopen(&self.teams),
        }
        #[cfg(target_arch = "wasm32")]
        select.reopen(&self.teams);
        self.leave_battle();
        self.is_selecting = true;
        self.sound.battle.begin(self.select_sounds.clone());
        if let Some(window) = &self.window {
            set_title(window, "Toki-Toki Engine — Character Select");
        }
        self.update_cursor_capture();
    }

    /// Plays the sounds of the select screens, and notes what was chosen.
    fn note_select(&mut self, chosen: Option<Match>) {
        if let Some(select) = &mut self.select {
            self.sound.play_menu(select.take_sounds());
            if let Some(voice) = select.take_voice() {
                self.sound.battle.play_select_voice(voice);
            }
            if select.take_leave() && self.modes.is_some() {
                #[cfg(target_arch = "wasm32")]
                self.open_modes();
                // Out of a room, the list of rooms comes next.
                #[cfg(not(target_arch = "wasm32"))]
                match self.quick.as_mut().filter(|quick| quick.room().is_some()) {
                    Some(quick) => {
                        quick.leave();
                        self.note_quick_match(Some(quick_match::Event::Lobby));
                    }
                    None => self.open_modes(),
                }
                return;
            }
        }
        if let Some(chosen) = chosen {
            // The screens stay until there is an opponent.
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(quick) = &mut self.quick {
                self.stages.music = chosen.music;
                quick.choose(chosen);
                return;
            }
            self.is_selecting = false;
            self.is_match_chosen = true;
            #[cfg(not(target_arch = "wasm32"))]
            {
                self.stages.code = chosen.stage;
                self.stages.fighters = chosen.fighters;
                self.stages.teams = chosen.teams;
                self.stages.music = chosen.music;
                self.stages.is_online = false;
                self.stages.load();
            }
            #[cfg(target_arch = "wasm32")]
            self.read_battle(chosen);
        }
    }

    /// Goes on with the search for an opponent, or keeps in touch with them.
    #[cfg(not(target_arch = "wasm32"))]
    fn update_quick_match(&mut self) {
        if self.is_choosing_mode
            && !self.is_in_room()
            && let Some(browser) = &mut self.browser
        {
            browser.update();
        }
        self.play_lobby_sounds();
        let Some(quick) = &mut self.quick else {
            return;
        };
        let event = quick.update(self.online.as_mut());
        self.note_quick_match(event);
    }

    /// The online menus, the list of rooms and the rooms share their music. The
    /// mode select keeps its page while a room is open.
    #[cfg(not(target_arch = "wasm32"))]
    fn update_lobby_music(&mut self) {
        let is_online = self.modes.as_ref().is_some_and(ModeMenu::is_online);
        (self.sound.battle).set_lobby_music(self.is_choosing_mode && is_online);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn note_quick_match(&mut self, event: Option<quick_match::Event>) {
        match event {
            None => {}
            Some(quick_match::Event::Start(battle, player)) => {
                self.pause_menu = None;
                self.is_selecting = false;
                self.is_match_chosen = true;
                self.local_player = player;
                self.stages.code = battle.stage;
                self.stages.fighters = battle.fighters;
                self.stages.teams = battle.teams;
                self.stages.quest = self.room().and_then(RoomVisit::quest);
                self.stages.is_online = true;
                self.stages.load();
            }
            Some(quick_match::Event::Select) => {
                self.close_pause_menu();
                self.is_choosing_mode = false;
                self.open_select();
            }
            Some(quick_match::Event::Left) => self.end_quick_match(),
            Some(quick_match::Event::Lobby) => {
                self.play_lobby_sounds();
                self.close_pause_menu();
                if !self.is_choosing_mode {
                    self.show_modes();
                }
                if self.quick.as_ref().is_some_and(OnlineGame::is_closed) {
                    self.quick = None;
                    if let Some(browser) = &mut self.browser {
                        browser.restart();
                    }
                }
            }
        }
    }

    /// The other player left during a match.
    #[cfg(not(target_arch = "wasm32"))]
    fn end_quick_match(&mut self) {
        // A battle that is still being read would start later.
        if !self.battle_ready || self.is_loading() {
            return;
        }
        if self.world.is_decided() {
            // It is decided, so the end can still be seen.
            if let Some(online) = &mut self.online {
                online.drop_peer();
            }
            return;
        }
        let event = self.quick.as_mut().map(OnlineGame::leave_because_alone);
        self.note_quick_match(event);
    }

    /// The window of the quick match over everything else. It has the controls.
    #[cfg(not(target_arch = "wasm32"))]
    fn quick_window(&self) -> Option<menu::Page> {
        self.quick.as_ref()?.window()
    }

    /// A press while that window is open.
    #[cfg(not(target_arch = "wasm32"))]
    fn press_quick_window(&mut self, press: Press) {
        let Some(quick) = &mut self.quick else {
            return;
        };
        let is_wanted = match press {
            Press::Back => true,
            Press::Confirm => quick.is_notice(),
            _ => false,
        };
        if is_wanted {
            let sound = match quick.is_notice() {
                true => MenuSound::Confirm,
                false => MenuSound::Cancel,
            };
            self.sound.play_menu(vec![sound]);
            let event = quick.close_window();
            self.note_quick_match(event);
        }
    }

    /// Shows another character at the right of the select once it is loaded.
    fn change_preview(&mut self) {
        let select = self.select.as_ref().filter(|_| self.is_selecting);
        #[cfg(target_arch = "wasm32")]
        let (fighter, is_empty, is_creating) = (
            select.and_then(SelectMenu::fighter),
            select.is_some_and(SelectMenu::is_on_switch),
            false,
        );
        #[cfg(not(target_arch = "wasm32"))]
        let is_creating = self.creator.is_some();
        #[cfg(not(target_arch = "wasm32"))]
        let fighter = match &self.creator {
            Some(creator) => creator.fighter(),
            None => select.and_then(SelectMenu::fighter),
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(creator), Some(renderer)) = (&self.creator, &mut self.renderer) {
            renderer.look_at_face(creator.is_on_face());
        }
        #[cfg(not(target_arch = "wasm32"))]
        let is_empty = match &self.creator {
            Some(_) => fighter.is_none(),
            None => select.is_some_and(SelectMenu::is_on_switch),
        };
        if is_empty
            && self.previewed.take().is_some()
            && let Some(renderer) = &mut self.renderer
        {
            renderer.set_preview(None);
        }
        if let Some(fighter) = fighter
            && self.previewed.as_ref() != Some(fighter)
        {
            self.previewed = Some(fighter.clone());
            // A created character changes under one's eyes.
            if let Some(renderer) = &mut self.renderer
                && !is_creating
            {
                renderer.set_preview(None);
            }
            if let Some(previews) = &self.previews {
                previews.load(fighter.clone());
            }
        }
    }

    /// Shows what the skill does that is selected for a created character.
    #[cfg(not(target_arch = "wasm32"))]
    fn demonstrate(&mut self, seconds: f32) {
        if let (Some(creator), Some(demonstrator), Some(renderer)) =
            (&self.creator, &mut self.demonstrator, &mut self.renderer)
        {
            demonstrator.update(creator.demonstrated(), seconds, renderer);
        }
    }

    /// Clears the select away once its screens have left, and starts the chosen battle if it is
    /// there already.
    fn finish_select(&mut self) {
        let is_leaving = (self.renderer.as_ref()).is_some_and(Renderer::is_selecting);
        if is_leaving || !std::mem::take(&mut self.is_match_chosen) {
            return;
        }
        self.sound.battle.player().stop_all(MUSIC_FADE);
        self.previewed = None;
        if let Some(renderer) = &mut self.renderer {
            renderer.set_preview(None);
        }
        if let Some(bundle) = self.early_bundle.take() {
            self.start_battle(*bundle);
        }
    }

    /// Takes over what the menus need of the game's files.
    fn install_select(&mut self, bundle: SelectBundle) {
        #[cfg(not(target_arch = "wasm32"))]
        self.sound.wake();
        self.select_sounds = bundle.sounds;
        self.select = Some(SelectMenu::new(Arc::new(bundle.roster)));
        if let Some(renderer) = &mut self.renderer {
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(font) = bundle.hud_font {
                renderer.set_hud_font(font);
            }
            if let Some(art) = &bundle.menu_art {
                renderer.set_menu_art(art);
            }
            renderer.set_select_art(bundle.art);
            if let Some(shaders) = bundle.shaders {
                renderer.set_game_shaders(shaders, bundle.saved_shaders);
                let start = Instant::now();
                renderer.warm_up_characters(&mut loading_clock(self.started_at, true));
                log::info!("Character shaders ready after {:.1?}", start.elapsed());
                if let Some(blob) = renderer.take_unsaved_shaders() {
                    shader_store::save(blob);
                }
            }
            renderer.set_preview_lighting(bundle.lighting);
        }
    }

    /// Starts a battle that was read.
    #[cfg_attr(target_arch = "wasm32", expect(unused_mut))]
    fn start_battle(&mut self, mut bundle: BattleBundle) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.stages.loading = false;
            // Without the confetti, as in the demonstrations.
            if self.is_preview_battle() && bundle.stage.code == demonstration::STAGE {
                bundle.stage.particles = None;
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.is_reading_battle = false;
        }
        log::info!(
            "Loaded stage {} ({} draws, {} triangles) + {} characters",
            bundle.stage.code,
            bundle.stage.draws.len(),
            bundle.stage.triangle_count(),
            bundle.characters.len()
        );
        self.install_bundle(bundle);
    }

    /// What of the select screens is under the cursor.
    fn select_target(&self) -> Option<toki_render::select::Target> {
        let (place, _) = self.cursor()?;
        self.renderer.as_ref()?.select_target_at(place)
    }

    fn point_in_select(&mut self) {
        let (target, row) = (self.select_target(), self.select_row());
        match &mut self.select {
            Some(select) if select.is_list_open() => select.point_at_row(row),
            Some(select) => select.point(target),
            None => {}
        }
    }

    /// The row under the cursor, of the list over the select screens.
    fn select_row(&self) -> Option<usize> {
        let (place, size) = self.cursor()?;
        self.select.as_ref()?.row_at(place, size)
    }

    fn click_in_select(&mut self, button: MouseButton) {
        let hint = (self.cursor().zip(self.renderer.as_ref()))
            .and_then(|((place, _), renderer)| renderer.hint_at(place));
        let (target, row) = (self.select_target(), self.select_row());
        if button == MouseButton::Left
            && (target.is_none() && hint.is_none())
            && self.is_near_preview()
        {
            self.start_turning();
            return;
        }
        let chosen = match &mut self.select {
            Some(select) if select.is_list_open() => {
                select.click_row(button, row, hint);
                None
            }
            Some(select) => select.click(button, target, hint),
            None => None,
        };
        self.note_select(chosen);
    }

    /// Whether the cursor is near the character of the character select.
    fn is_near_preview(&self) -> bool {
        let is_choosing = (self.select.as_ref()).is_some_and(|select| select.fighter().is_some());
        let near = self.cursor().zip(self.renderer.as_ref());
        is_choosing && near.is_some_and(|((place, _), renderer)| renderer.is_near_preview(place))
    }

    /// Takes hold of the character with the mouse.
    fn start_turning(&mut self) {
        self.turned_from = self.last_cursor_pos;
        self.pending_mouse_delta = (0.0, 0.0);
        self.update_cursor_capture();
    }

    /// Lets the character go, and the cursor with it.
    fn stop_turning(&mut self) {
        let Some(place) = self.turned_from.take() else {
            return;
        };
        self.pending_mouse_delta = (0.0, 0.0);
        self.update_cursor_capture();
        if let Some(window) = &self.window
            && window.set_cursor_position(place).is_ok()
        {
            self.last_cursor_pos = Some(place);
        }
    }

    /// Turns the character of the character select, once per frame.
    fn turn_preview(&mut self, pad: &DeviceState, seconds: f32) {
        #[cfg(not(target_arch = "wasm32"))]
        let is_creating = self.creator.is_some();
        #[cfg(target_arch = "wasm32")]
        let is_creating = false;
        if !(self.is_selecting || is_creating) || self.pause_menu.is_some() {
            return;
        }
        let mut by = pad.look.0 * TURN_SPEED * seconds;
        if self.turned_from.is_some() {
            by += std::mem::take(&mut self.pending_mouse_delta).0 * TURN_PER_PIXEL;
        }
        if by != 0.0
            && let Some(renderer) = &mut self.renderer
        {
            renderer.turn_preview(by);
        }
    }

    /// Whether the battle stands still.
    fn is_paused(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.online.is_some() {
            return false;
        }
        // After the battle, the winner goes on standing there.
        (self.pause_menu.as_ref()).is_some_and(PauseMenu::can_close)
    }

    /// What the pause menu can offer now.
    fn offer(&self) -> Offer {
        Offer {
            can_restart: self.can_restart(),
            #[cfg(not(target_arch = "wasm32"))]
            rematch: self.quick.as_ref().map(OnlineGame::can_rematch),
            #[cfg(target_arch = "wasm32")]
            rematch: None,
            #[cfg(not(target_arch = "wasm32"))]
            is_room: self.room().is_some(),
            #[cfg(target_arch = "wasm32")]
            is_room: false,
            is_training: self.trains(),
            can_select: self.can_select(),
            can_change_mode: self.can_change_mode(),
        }
    }

    /// Opens the pause menu. A preview battle has none, and ends instead.
    fn open_pause_menu(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.is_preview_battle() {
            // What is being read would start over the creator.
            if !self.is_loading() {
                self.return_to_creator();
                self.sound.play_menu(vec![MenuSound::Cancel]);
            }
            return;
        }
        self.open_menu(PauseMenu::new(self.offer(), &self.settings));
    }

    /// Asks what to do next once a battle is over. A playback stands still
    /// instead.
    fn open_menu_after_battle(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.replay, Some(ReplayMode::Playing(_))) {
            return;
        }
        if self.battle_ready
            && self.world.is_over()
            && self.pause_menu.is_none()
            && !self.shows_quest_result()
        {
            self.open_menu(PauseMenu::after_battle(self.offer(), &self.settings));
        }
    }

    /// Shows what the quest ended with, until the player has read it.
    fn shows_quest_result(&mut self) -> bool {
        let Some(renderer) = &mut self.renderer else {
            return false;
        };
        if let Some(screen) = renderer.quest_result() {
            return !screen.is_closed();
        }
        let quest = self.quest.as_ref();
        let result = quest.and_then(|quest| quest.result(&self.world, self.local_player));
        #[cfg(not(target_arch = "wasm32"))]
        if let (Some(quest), Some(result)) = (quest, &result)
            && result.outcome != toki_sim::quest::Outcome::Failure
            && let Some(rank) = result.rank
            && !matches!(self.replay, Some(ReplayMode::Playing(_)))
        {
            BestRanks::save(&quest.name, rank);
        }
        let is_shown = result.is_some_and(|r| renderer.show_quest_result(Some(r.view())));
        if is_shown {
            self.update_cursor_capture();
        }
        is_shown
    }

    /// Whether the result of a quest has the controls.
    fn reads_quest_result(&mut self) -> bool {
        let screen = self.renderer.as_mut().and_then(Renderer::quest_result);
        self.pause_menu.is_none() && screen.is_some_and(|screen| !screen.is_closed())
    }

    fn press_quest_result(&mut self, press: Press) {
        let Some(screen) = self.renderer.as_mut().and_then(Renderer::quest_result) else {
            return;
        };
        let (did, sound) = match press {
            Press::Up => (screen.select(-1), MenuSound::Move),
            Press::Down => (screen.select(1), MenuSound::Move),
            Press::Confirm | Press::Back => (screen.confirm(), MenuSound::Confirm),
            _ => return,
        };
        if did {
            self.sound.play_menu(vec![sound]);
        }
    }

    fn open_menu(&mut self, mut menu: PauseMenu) {
        self.stop_turning();
        self.sound.play_menu(menu.take_sounds());
        if let Some(window) = &self.window {
            let size = window.inner_size();
            let [x, y] = menu::cursor_place(0, menu.len(), size.into());
            self.pause_menu = Some(menu);
            self.update_cursor_capture();
            // A browser does not let a page move the cursor.
            let place = PhysicalPosition::new(f64::from(x), f64::from(y));
            if let Some(window) = &self.window
                && window.set_cursor_position(place).is_ok()
            {
                self.last_cursor_pos = Some(place);
            }
        }
        self.mouse_dragging = false;
        // The menu after a fight lets the winner finish the sentence.
        let is_paused = self.is_paused() && !self.world.is_over();
        self.sound.battle.player().hold(is_paused);
    }

    /// Whether keys write an address in a menu.
    fn is_typing(&self) -> bool {
        if let Some(menu) = &self.pause_menu {
            return menu.is_typing();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(creator) = &self.creator {
            return creator.is_typing();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(modes) = self.modes.as_ref().filter(|_| self.is_choosing_mode) {
            return modes.is_typing();
        }
        false
    }

    fn close_pause_menu(&mut self) {
        self.pause_menu = None;
        self.held_back.start();
        // What the mouse did in the menu is not for the camera.
        self.pending_mouse_delta = (0.0, 0.0);
        self.pending_scroll_delta = 0.0;
        self.mouse_dragging = false;
        self.update_cursor_capture();
        self.sound.battle.player().hold(false);
    }

    fn choose(&mut self, choice: Choice, event_loop: &ActiveEventLoop) {
        match choice {
            Choice::Resume => self.close_pause_menu(),
            Choice::Restart => {
                self.restart_battle();
                self.close_pause_menu();
            }
            Choice::Rematch => {
                // Its window waits over the menu.
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(quick) = &mut self.quick {
                    let event = quick.ask_for_rematch();
                    self.note_quick_match(event);
                }
            }
            Choice::Select => {
                self.close_pause_menu();
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(quick) = &mut self.quick {
                    quick.leave();
                }
                self.open_select();
            }
            Choice::Modes => {
                self.close_pause_menu();
                self.open_modes();
            }
            Choice::CloseGame => event_loop.exit(),
            // The menu opens them itself.
            Choice::Training | Choice::Options => {}
        }
    }

    /// Takes over what changed in the options, and plays the menu's sounds.
    fn note_menu(&mut self) {
        self.apply_settings();
        if let Some(menu) = &mut self.pause_menu {
            if let Some(training) = menu.take_training()
                && self.battle_ready
                && self.is_training
            {
                self.world.set_training(training);
                if let Some(renderer) = &mut self.renderer {
                    let settings = &self.settings;
                    renderer.set_training_display(settings.training_display, settings.frame_data);
                }
            }
            // With the new volumes.
            self.sound.play_menu(menu.take_sounds());
        }
    }

    /// The shortcut for the option of the same name.
    #[cfg(not(target_arch = "wasm32"))]
    fn toggle_fullscreen(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let fullscreen = window.fullscreen().is_none();
        window.set_fullscreen(display_mode(fullscreen));
        let before = self.settings.clone();
        self.settings.fullscreen = fullscreen;
        saved_settings::save(&self.settings.changes_since(&before));
        if let Some(menu) = &mut self.pause_menu {
            menu.settings.fullscreen = fullscreen;
        }
    }

    fn apply_settings(&mut self) {
        let Some(menu) = &self.pause_menu else {
            return;
        };
        if menu.settings == self.settings {
            return;
        }
        let before = std::mem::replace(&mut self.settings, menu.settings.clone());
        let now = &self.settings;
        saved_settings::save(&now.changes_since(&before));
        if now.vibration != before.vibration {
            self.sample = Sample::when(now.vibration);
        }
        if now.camera != before.camera {
            self.controls.camera = now.camera;
            self.battle_cameras.set_options(now.camera);
        }
        if now.flick_assist != before.flick_assist {
            self.controls.flick_assist = now.flick_assist;
            // Otherwise it was agreed on at the start, and counts from the
            // next battle on. So it does if this one is recorded, as the
            // replay only has what it was at the start.
            #[cfg(not(target_arch = "wasm32"))]
            let is_recorded = self.replay.is_some();
            #[cfg(target_arch = "wasm32")]
            let is_recorded = false;
            if self.owns_battle() {
                let current = (!is_recorded).then_some(&mut self.world);
                let first = self.first_world.as_deref_mut();
                for world in [current, first].into_iter().flatten() {
                    if let Some(p1) = world.fighters.get_mut(world.player_index) {
                        p1.command.set_flick_assist(now.flick_assist);
                    }
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(quick) = &mut self.quick {
            quick.set_server(&now.server);
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(window) = &self.window
            && now.fullscreen != before.fullscreen
        {
            window.set_fullscreen(display_mode(now.fullscreen));
        }
        graphics::set_enhanced(now.enhanced_graphics);
        self.controls.bindings.clone_from(&now.bindings);
        if let Some(renderer) = &mut self.renderer {
            renderer.set_graphics(now.graphics);
            renderer.set_pad_buttons(now.bindings.buttons);
            renderer.set_exact_hud(now.exact_hud);
            renderer.set_physics(now.physics);
        }
        if !now.has_same_volumes(&before) {
            let volumes = now.volumes(self.sound.volumes());
            self.sound.set_volumes(volumes);
        }
    }

    /// Where the cursor is, and the size of the window.
    fn cursor(&self) -> Option<([f32; 2], (u32, u32))> {
        let at = self.last_cursor_pos?;
        let size = self.window.as_ref()?.inner_size().into();
        Some(([at.x as f32, at.y as f32], size))
    }

    fn point_in_menu(&mut self) {
        if let Some((place, size)) = self.cursor()
            && let Some(menu) = &mut self.pause_menu
        {
            menu.point(place, size);
        }
        self.note_menu();
    }

    fn click_in_menu(&mut self, button: MouseButton, event_loop: &ActiveEventLoop) {
        let cursor = self.cursor();
        let hint = (cursor.zip(self.renderer.as_ref()))
            .and_then(|((place, _), renderer)| renderer.hint_at(place));
        let Some(menu) = &mut self.pause_menu else {
            return;
        };
        let choice = match (button, cursor) {
            _ if hint.is_none() && menu.take_mouse(button) => None,
            (MouseButton::Left, Some((place, size))) => menu.click_at(place, size, hint),
            (MouseButton::Right, _) => menu.press(Press::Back),
            _ => None,
        };
        self.note_menu();
        if let Some(choice) = choice {
            self.choose(choice, event_loop);
        }
    }

    /// Lets the pad open and work the menu, once per frame.
    fn work_menu_with_pad(
        &mut self,
        pad: &DeviceState,
        seconds: f32,
        event_loop: &ActiveEventLoop,
    ) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.quick_window().is_some() {
            for press in self.pad_watch.update(pad, seconds).presses() {
                self.press_quick_window(press);
            }
            return;
        }
        if self.reads_quest_result() {
            let input = self.pad_watch.update(pad, seconds);
            for press in input.presses() {
                self.press_quest_result(press);
            }
            return;
        }
        let offer = self.offer();
        if let Some(menu) = &mut self.pause_menu {
            // The battle can finish loading behind the menu, and the other
            // player can leave.
            menu.set_offer(offer);
        }
        let result = self.pad_watch.work(pad, seconds, self.pause_menu.as_mut());
        self.note_menu();
        match result {
            PadResult::Nothing => {}
            #[cfg(not(target_arch = "wasm32"))]
            PadResult::Pressed(input) if self.creator.is_some() => {
                if let Some(creator) = &mut self.creator {
                    creator.press_pad(input);
                }
                self.note_creator();
            }
            #[cfg(not(target_arch = "wasm32"))]
            PadResult::Pressed(input) if self.has_lobby() => {
                for press in input.presses() {
                    self.press_in_lobby(press);
                }
            }
            PadResult::Pressed(input) if self.is_choosing_mode => {
                let chosen = (self.modes.as_mut()).and_then(|modes| modes.press_pad(input));
                self.note_modes(chosen, event_loop);
            }
            // There is nothing to pause.
            PadResult::Open if self.is_choosing_mode => {}
            PadResult::Pressed(input) => {
                if self.is_selecting
                    && let Some(select) = &mut self.select
                {
                    let chosen = select.press_pad(input);
                    self.note_select(chosen);
                }
            }
            PadResult::Open => self.open_pause_menu(),
            PadResult::Chose(choice) => self.choose(choice, event_loop),
        }
    }

    /// A browser keeps the Escape key to itself while a page holds the mouse,
    /// and lets the mouse go. That opens the menu instead.
    #[cfg(target_arch = "wasm32")]
    fn open_menu_when_mouse_is_let_go(&mut self) {
        let is_locked = web_sys::window()
            .and_then(|w| w.document())
            .is_some_and(|d| d.pointer_lock_element().is_some());
        let was_locked = std::mem::replace(&mut self.was_locked, is_locked);
        if was_locked && !is_locked && self.cursor_captured && self.pause_menu.is_none() {
            self.open_pause_menu();
        }
    }

    fn take_camera_input(&mut self) -> FreeCamInput {
        let mut input = FreeCamInput::default();
        if self.pressed_keys.contains(&KeyCode::KeyW) {
            input.move_z += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyS) {
            input.move_z -= 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyD) {
            input.move_x += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::KeyA) {
            input.move_x -= 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::Space) || self.pressed_keys.contains(&KeyCode::KeyE)
        {
            input.vertical += 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::ControlLeft)
            || self.pressed_keys.contains(&KeyCode::KeyC)
            || self.pressed_keys.contains(&KeyCode::KeyQ)
        {
            input.vertical -= 1.0;
        }
        if self.pressed_keys.contains(&KeyCode::ShiftLeft)
            || self.pressed_keys.contains(&KeyCode::ShiftRight)
        {
            input.fast = true;
        }
        if self.pressed_keys.contains(&KeyCode::AltLeft)
            || self.pressed_keys.contains(&KeyCode::AltRight)
        {
            input.slow = true;
        }

        const KEY_LOOK_SPEED: f32 = 1.8;
        // In a playback, left and right move through the replay.
        #[cfg(not(target_arch = "wasm32"))]
        let can_turn = !matches!(self.replay, Some(ReplayMode::Playing(_)));
        #[cfg(target_arch = "wasm32")]
        let can_turn = true;
        if can_turn && self.pressed_keys.contains(&KeyCode::ArrowRight) {
            input.yaw_delta += KEY_LOOK_SPEED * FIXED_DT;
        }
        if can_turn && self.pressed_keys.contains(&KeyCode::ArrowLeft) {
            input.yaw_delta -= KEY_LOOK_SPEED * FIXED_DT;
        }
        if self.pressed_keys.contains(&KeyCode::ArrowUp) {
            input.pitch_delta += KEY_LOOK_SPEED * FIXED_DT;
        }
        if self.pressed_keys.contains(&KeyCode::ArrowDown) {
            input.pitch_delta -= KEY_LOOK_SPEED * FIXED_DT;
        }

        const MOUSE_SENSITIVITY: f32 = 0.0045;
        let (dx, dy) = std::mem::take(&mut self.pending_mouse_delta);
        input.yaw_delta += dx * MOUSE_SENSITIVITY;
        input.pitch_delta -= dy * MOUSE_SENSITIVITY;
        input.zoom_delta = std::mem::take(&mut self.pending_scroll_delta);
        input.reset = std::mem::take(&mut self.pending_camera_reset);
        input
    }

    /// Gives the renderer the battle cameras' view.
    fn show_battle_camera(&mut self) {
        if self.control_mode != ControlMode::FreeCamera {
            let subject = self.watching.subject(self.local_player);
            self.camera.show(&self.battle_cameras.pose());
            self.camera
                .follow(&self.battle_cameras, &self.world, subject);
        }
    }

    fn change_control_mode(&mut self) {
        self.control_mode = self.control_mode.toggled();
        self.camera.alone = None;
        self.camera.inside = None;
        self.camera.split = None;
        self.use_mode_camera(BLEND_FRAMES);
        self.update_cursor_capture();
        log::info!("control mode: {}", self.control_mode.label());
    }

    /// Whether the mouse belongs to the fighter: its buttons attack, so it
    /// turns the camera without one held.
    fn wants_cursor(&self) -> bool {
        if self.turned_from.is_some() {
            return true;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if matches!(self.replay, Some(ReplayMode::Playing(_))) {
            return false;
        }
        let is_reading = self.renderer.as_ref();
        let is_reading = is_reading.is_some_and(Renderer::has_quest_result);
        self.battle_ready
            && !is_reading
            && self.pause_menu.is_none()
            && self.control_mode != ControlMode::FreeCamera
    }

    /// Takes the cursor for the camera, or gives it back. A browser only gives
    /// it after a click, so each click asks again.
    fn update_cursor_capture(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let is_wanted = self.wants_cursor() && window.has_focus();
        if !is_wanted && !self.cursor_captured {
            return;
        }
        let result = if is_wanted {
            window
                .set_cursor_grab(CursorGrabMode::Locked)
                .or_else(|_| window.set_cursor_grab(CursorGrabMode::Confined))
        } else {
            window.set_cursor_grab(CursorGrabMode::None)
        };
        if let Err(e) = &result {
            log::warn!("mouse: {e}; hold a button to turn the camera");
        }
        self.cursor_captured = is_wanted && result.is_ok();
        window.set_cursor_visible(!self.cursor_captured);
        self.last_cursor_pos = None;
    }

    /// Changes to the battle camera of the control mode, within `frames` if
    /// that can be seen.
    fn use_mode_camera(&mut self, frames: u32) {
        match self.control_mode {
            ControlMode::SharedScreen => {
                self.battle_cameras.set_camera(CameraIndex::Local, frames);
            }
            // The free camera hides the change back.
            ControlMode::FreeCamera | ControlMode::Fighter => {
                self.battle_cameras.set_camera(CameraIndex::Default, 0);
            }
        }
    }

    /// Only the fighter's own camera can look through the scouter. The other
    /// control modes keep it closed.
    fn without_scouter(&self, mut input: PlayerInput) -> PlayerInput {
        let button = controls::sim_buttons().scouter;
        if self.control_mode != ControlMode::Fighter {
            input.buttons &= !button;
            let own = self.world.fighters.get(self.local_player);
            let is_open = own.is_some_and(|f| f.scouter.is_open());
            // Pressed again and again, because each press toggles it.
            if is_open && self.world.tick.is_multiple_of(2) {
                input.buttons |= button;
            }
        }
        input
    }

    /// `input` with the fighter that the player means to lock on to.
    fn with_target_pick(&mut self, input: PlayerInput, hints: Hints) -> PlayerInput {
        let aspect = self.window.as_ref().map_or(1.0, |window| {
            let size = window.inner_size();
            size.width.max(1) as f32 / size.height.max(1) as f32
        });
        let sight = Sight {
            view_proj: self.camera.view_projection(aspect),
            aspect,
        };
        self.target_picker
            .add_to(input, &self.world, self.local_player, hints, sight)
    }

    fn step_simulation(&mut self, pad: DeviceState, frame_dt: f32) {
        if self.is_paused() {
            self.accumulator = 0.0;
            return;
        }
        self.accumulator += frame_dt;
        self.vibration.run(frame_dt);
        let pad = self.controls.bindings.pad_state(pad);

        loop {
            let tick_dt = self.tick_dt();
            if self.accumulator < tick_dt {
                break;
            }
            self.accumulator -= tick_dt;
            #[cfg(not(target_arch = "wasm32"))]
            if matches!(self.replay, Some(ReplayMode::Playing(_))) {
                self.play_replay();
                continue;
            }
            if self.pause_menu.is_some() {
                // Online and after the end the battle goes on, but the menu
                // has the controls.
                if self.step_world(PlayerInput::default(), CameraStick::default(), false) {
                    let view = self.world.seen_by(self.watching.subject(self.local_player));
                    self.follow_battle(&view, &CameraStick::default());
                    self.show_battle_camera();
                }
            } else if self.control_mode != ControlMode::FreeCamera {
                let mut state = controls::keyboard_state(
                    &self.pressed_keys,
                    &self.pressed_mouse,
                    &self.controls.bindings.keys,
                )
                .merge(pad);
                state.buttons = self.held_back.filter(state.buttons);
                let input = state.to_player_input(self.camera.yaw);
                let mut look = CameraStick {
                    stick: state.look,
                    mouse: std::mem::take(&mut self.pending_mouse_delta),
                };
                let mut reset = std::mem::take(&mut self.pending_camera_reset);
                let hints = Hints {
                    stick: state.look,
                    wheel: std::mem::take(&mut self.pending_scroll_delta),
                };
                if self.world.is_in_intro() {
                    // Nothing counts yet, nor is it recorded.
                    (look, reset) = Default::default();
                }
                let input = self.without_scouter(input);
                let input = self.with_target_pick(input, hints);
                if !self.step_world(input, look, reset) {
                    continue;
                }
                let view = self.world.seen_by(self.watching.subject(self.local_player));
                if reset {
                    self.battle_cameras.reset(&view);
                }
                self.follow_battle(&view, &look);
                self.show_battle_camera();
            } else {
                // The keyboard flies the camera; a gamepad still drives the
                // player.
                let cam_input = self.take_camera_input();
                let mut pad = pad;
                pad.buttons = self.held_back.filter(pad.buttons);
                let input = pad.to_player_input(self.camera.yaw);
                self.camera.apply_free_input(&cam_input, FIXED_DT);
                let input = self.without_scouter(input);
                if self.step_world(input, CameraStick::default(), false) {
                    let view = self.world.seen_by(self.watching.subject(self.local_player));
                    self.follow_battle(&view, &CameraStick::default());
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.update_command_debug();
    }

    /// Shows the next tick of the replay, or the third from here while the
    /// right arrow is held. The battle stands still at the end.
    #[cfg(not(target_arch = "wasm32"))]
    fn play_replay(&mut self) {
        let free = self.control_mode == ControlMode::FreeCamera;
        if free {
            let cam_input = self.take_camera_input();
            self.camera.apply_free_input(&cam_input, FIXED_DT);
        } else {
            // The recording turns the camera.
            self.pending_mouse_delta = (0.0, 0.0);
            self.pending_scroll_delta = 0.0;
            self.pending_camera_reset = false;
        }
        let ticks = if self.pressed_keys.contains(&KeyCode::ArrowRight) {
            FAST_FORWARD
        } else {
            1
        };
        for _ in 0..ticks {
            let Some(ReplayMode::Playing(playback)) = &mut self.replay else {
                return;
            };
            let differed = playback.differs_at();
            let view = || View {
                cameras: self.battle_cameras.clone(),
                mode: self.control_mode,
                shot_effects: (self.renderer.as_ref())
                    .map(|r| r.shot_effects().clone())
                    .unwrap_or_default(),
            };
            let before = (
                self.world.tick,
                slow_motion_from(&self.world, &self.battle_cameras),
            );
            let Some(tick) = playback.advance(&mut self.world, view) else {
                return;
            };
            if let (None, Some(at)) = (differed, playback.differs_at()) {
                log::warn!(
                    "replay: the battle is not the recorded one from {} (tick {at}) on; \
                     was it recorded with another build or another data.cpk?",
                    clock(at)
                );
            }
            if self.world.tick == before.0 {
                continue;
            }
            self.slow_from = before.1;
            self.log_hits();
            self.note_tick();
            let view = self.world.seen_by(self.watching.subject(self.local_player));
            if tick.camera_reset {
                self.battle_cameras.reset(&view);
            }
            self.battle_cameras.update(&view, &tick.look);
            self.show_battle_camera();
        }
    }

    /// Jumps back to the last snapshot of the replay, or to the one before.
    #[cfg(not(target_arch = "wasm32"))]
    fn rewind_replay(&mut self) {
        let Some(ReplayMode::Playing(playback)) = &mut self.replay else {
            return;
        };
        let Some(view) = playback.rewind(&mut self.world) else {
            return;
        };
        self.battle_cameras = view.cameras;
        self.slow_from = None;
        if view.mode != self.control_mode {
            self.use_mode_camera(0);
        }
        self.show_battle_camera();
        self.sound.battle.jump();
        if let Some(renderer) = &mut self.renderer {
            renderer.restart_vfx(view.shot_effects);
        }
    }

    /// Seconds the next tick stands for: 1/60, or a little more while this
    /// machine is ahead of the other player's.
    fn tick_dt(&self) -> f32 {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(online) = &self.online {
            return FIXED_DT * online.tick_scale();
        }
        FIXED_DT
    }

    /// Runs one tick with this machine's input. Online, the battle stands
    /// still while it waits for the other player. The camera's input is only
    /// for the recording. Says whether the camera goes on: after a KO, time
    /// stands still for a moment.
    #[cfg_attr(target_arch = "wasm32", allow(unused_variables))]
    fn step_world(&mut self, input: PlayerInput, look: CameraStick, camera_reset: bool) -> bool {
        let tick = self.world.tick;
        let slow_from = slow_motion_from(&self.world, &self.battle_cameras);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(online) = &mut self.online {
            let stepped = online.advance(&mut self.world, input);
            if let (Some(replay), Some(finals)) = (&mut self.replay, online.finals()) {
                let look = stepped.then_some((look, camera_reset));
                replay.record_online(finals, &self.stages.loaded, &self.world, look);
            }
            if !stepped {
                return true;
            }
            if self.world.tick == tick {
                return false;
            }
            self.slow_from = slow_from;
            self.log_hits();
            self.note_tick();
            return true;
        }
        let mut inputs = vec![PlayerInput::default(); self.world.fighters.len()];
        inputs[self.local_player] = input;
        self.world.step(&inputs);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(replay) = &mut self.replay
            && replay::counts(&self.world)
        {
            replay.record(ReplayTick {
                inputs,
                look,
                camera_reset,
                checksum: self.world.checksum(),
            });
        }
        if self.world.tick == tick {
            return false;
        }
        self.slow_from = slow_from;
        self.log_hits();
        self.note_tick();
        true
    }

    /// The battle and the camera to draw, if that isn't the last tick but
    /// something on the way there.
    fn in_slow_motion(&self) -> Option<(BattleWorld, BattleCamera)> {
        let (before, pose) = self.slow_from.as_deref()?;
        let world = self.world.in_slow_motion(before)?;
        let mut camera = self.camera.clone();
        if self.control_mode != ControlMode::FreeCamera {
            let share = 1.0 - world.ticks_behind();
            camera.show(&interpolate(pose, &self.battle_cameras.pose(), share));
        }
        Some((world, camera))
    }

    /// Shows the effects of a tick that has run, and plays its sounds.
    fn note_tick(&mut self) {
        self.watching.update(&self.world, self.local_player);
        #[cfg(target_arch = "wasm32")]
        let online = false;
        #[cfg(not(target_arch = "wasm32"))]
        let online = self.online.is_some();
        self.sound
            .battle
            .note_tick(&self.world, self.local_player, online);
        if let Some(renderer) = &mut self.renderer {
            renderer.note_vfx_tick(&self.world);
            renderer.set_mouths(&self.sound.battle.mouths());
        }
    }

    /// Logs resolved hits (damage, guard/Just Guard/guard break, KO, state).
    fn log_hits(&self) {
        for hit in &self.world.resolved_hits {
            let name = |i: usize| self.world.fighters[i].name.clone();
            let victim = &self.world.fighters[hit.victim];
            log::info!(
                "{} -> {}: dmg={:.0} hp={:.0}/{:.0} stam={:.0}/{:.0} ki={:.0} guard={} jg={} break={} armor={} ko={} state={:?} combo={} ({:.0})",
                name(hit.attacker),
                victim.name,
                hit.damage * HEALTH_SHOWN,
                victim.health * HEALTH_SHOWN,
                victim.max_health * HEALTH_SHOWN,
                victim.stamina,
                victim.max_stamina,
                victim.ki,
                hit.guarded,
                hit.just_guarded,
                hit.guard_broken,
                hit.super_armored,
                hit.ko,
                hit.next_state,
                victim.stats.combo_count,
                victim.stats.combo_damage * HEALTH_SHOWN,
            );
        }
    }

    /// What the title bar tells about the commands: the player's position in
    /// the BCM tree and the last one it committed.
    #[cfg(not(target_arch = "wasm32"))]
    fn command_debug_text(&self) -> String {
        let Some(f) = self.world.fighters.get(self.local_player) else {
            return String::new();
        };
        let cmd = &f.command;
        let node = cmd.current_node().map_or_else(
            || "none".to_owned(),
            |n| format!("{:?} #{}", n.slot, n.index),
        );
        let last = cmd.buffered_result();
        let last = match (last.node, last.bac_id()) {
            (Some(n), Some(bac)) => format!("#{} -> BAC {bac}", n.index),
            _ => "none".to_owned(),
        };
        let act = &f.mob_action;
        let action = if act.is_active() {
            format!(
                "{} ({}) action {} frame {}/{}",
                f.state.id.name(),
                if f.in_air() { "air" } else { "ground" },
                act.action_id(),
                act.frame() >> 16,
                act.end_frame() >> 16
            )
        } else {
            "idle".to_owned()
        };
        let head = cmd.head_frame();
        let opp_hp = self
            .world
            .lock_target_of(self.local_player)
            .map(|target| {
                let o = &self.world.fighters[target];
                format!(
                    "\ntarget {}: HP {:.0}/{:.0} STAM {:.0}/{:.0}{} combo {} ({:.0})",
                    o.name,
                    o.health * HEALTH_SHOWN,
                    o.max_health * HEALTH_SHOWN,
                    o.stamina,
                    o.max_stamina,
                    if o.stats.is_stamina_broken() {
                        " [BROKEN]"
                    } else {
                        ""
                    },
                    o.stats.combo_count,
                    o.stats.combo_damage * HEALTH_SHOWN,
                )
            })
            .unwrap_or_default();
        format!(
            "mode: {} (Tab)\nBCM entries: {}\nnode: {node}\nlast command: {last}\naction: {action}\nHP {:.0}/{:.0} KI {:.0}/{:.0} STAM {:.0}/{:.0}{}\ncancel mask: {:#07x}\nbuttons: {:#010x} dir: {:#05x}\nflick assist: {:?}{opp_hp}",
            self.control_mode.label(),
            cmd.bcm().base.as_ref().map_or(0, |b| b.entries.len()),
            f.health * HEALTH_SHOWN,
            f.max_health * HEALTH_SHOWN,
            f.ki,
            f.max_ki,
            f.stamina,
            f.max_stamina,
            if f.stats.is_stamina_broken() {
                " [BROKEN]"
            } else {
                ""
            },
            cmd.active_cancel_mask(),
            head.buttons,
            head.dir,
            cmd.flick_assist(),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn update_command_debug(&mut self) {
        let mut text = self.command_debug_text();
        if let Some(online) = &self.online {
            text.push_str(&format!("\nonline: {}", online.status()));
        }
        if let Some(replay) = &self.replay {
            text.push_str(&format!("\n{}", replay.status()));
        }
        if text == self.command_debug {
            return;
        }
        if let Some(window) = &self.window {
            // The title bar carries the summary.
            let mut lines = text.lines();
            let summary: Vec<_> = (&mut lines).skip(2).take(3).collect();
            let online = self.online.as_ref().map(Online::status);
            let replay = self.replay.as_ref().map(ReplayMode::status);
            let mode: String = (online.iter().chain(&replay))
                .map(|status| format!(" | {status}"))
                .collect();
            set_title(
                window,
                &format!("Toki-Toki Engine{mode} | {}", summary.join(" | ")),
            );
        }
        self.command_debug = text;
    }
}

/// What to keep of this battle before a tick of slow motion.
fn slow_motion_from(
    world: &BattleWorld,
    cameras: &CameraSystem,
) -> Option<Box<(BattleWorld, CameraPose)>> {
    let step = world.demo.as_ref()?.step();
    matches!(step, Step::KoStop | Step::KoSlow).then(|| Box::new((world.clone(), cameras.pose())))
}

/// The size of a character's body, how tall the camera takes it for, its
/// reach and how high its middle is. What its file does not say stays as `fighter` has it.
fn default_body(
    chara: &CharaAsset,
    fighter: &toki_sim::Fighter,
    shape: &BodyShape,
) -> (toki_sim::Body, f32, f32, f32) {
    let or = |value: f32, usual: f32| if value > 0.0 { value } else { usual };
    let body = if chara.body_height > 0.0 && chara.body_radius > 0.0 {
        toki_sim::Body {
            height: chara.body_height * shape.height,
            radius: chara.body_radius * shape.radius,
        }
    } else {
        fighter.body
    };
    (
        body,
        or(chara.view_height, fighter.view_height),
        or(chara.reach, fighter.reach),
        or(chara.center_height, fighter.center_height),
    )
}

/// The commands of a character and its skills.
fn bcm_set(chara: &CharaAsset) -> Option<BcmSet> {
    let Some(bcm) = &chara.bcm else {
        log::warn!("no {}_PLAYER.bcm; commands disabled", chara.code);
        return None;
    };
    log::info!(
        "{}_PLAYER.bcm with {} command entries",
        chara.code,
        bcm.entries.len()
    );
    let mut bcm = BcmSet::with_base(bcm.clone());
    add_skill_commands(&mut bcm, chara);
    Some(bcm)
}

/// Gives the commands of a character those of its skills.
fn add_skill_commands(bcm: &mut BcmSet, chara: &CharaAsset) {
    for (slot, skill) in chara.skills.iter().enumerate() {
        bcm.skills[slot] = skill.as_ref().and_then(|s| s.bcm.clone());
    }
    let awoken = chara.skills[toki_formats::skill::AWOKEN_SLOT].as_ref();
    if let Some(form) = awoken.and_then(|s| s.form_bcm.clone()) {
        bcm.set_form_commands(form);
    }
    bcm.set_form_skills(&chara.form_skills);
}

/// The moves of a character and its skills, with all that they need.
fn bac_set(chara: &CharaAsset, files: FighterFiles) -> BacSet {
    let FighterFiles {
        camera,
        created,
        power_ups,
        duals,
    } = files;
    let mut bac = BacSet {
        created: created.map(|c| c.chara),
        chara_code: chara.code.clone(),
        chara_id: match (created, camera) {
            (Some(created), _) => u32::try_from(created.chara).ok(),
            (None, Some(files)) => files.cms_id(&chara.code),
            (None, None) => None,
        },
        ..BacSet::default()
    };
    bac.slots[toki_sim::mob_action::slot::CMN] = chara.cmn_bac.clone();
    bac.slots[toki_sim::mob_action::slot::CHARA] = chara.bac.clone();
    let rig = toki_sim::Rig::with_scales(&chara.skeleton, &chara.bone_scales);
    let bank = |ean: &Option<Arc<toki_formats::ean::Ean>>| {
        ean.as_ref()
            .map(|ean| toki_sim::mob_action::AnimBank::from_ean(ean, Some(&rig)))
    };
    bac.cmn_anims = bank(&chara.cmn_ean);
    bac.chara_anims = bank(&chara.ean);
    bac.tail_anims = bank(&chara.tail_ean);
    bac.face_anims = [0, 1].map(|i| {
        let ean = chara.face_eans[i].as_ref()?;
        Some(toki_sim::mob_action::AnimBank::from_ean(ean, None))
    });
    if let Some(bsa) = &chara.cmn_bsa {
        bac.set_common_shots(bsa.clone(), chara.cmn_shot_bdm.clone());
    }
    bac.power_ups = power_ups.cloned();
    if let (Some(duals), Some(id)) = (duals, bac.chara_id) {
        bac.known_duals = duals.known_by(id, chara.costume, chara.preset.max(0) as u32);
    }
    bac.duals = duals.cloned();
    bac.rig = Some(rig);
    let cameras = |ean: &Option<Arc<toki_formats::ean::Ean>>| {
        ean.as_deref().map(toki_sim::CameraBank::from_ean)
    };
    bac.cmn_cameras = cameras(&chara.cmn_cam_ean);
    bac.chara_cameras = cameras(&chara.cam_ean);
    if let Some(event) = &chara.event_motions {
        use toki_sim::mob_action::{AnimBank, slot};
        bac.slots[slot::EVENT] = Some(event.actions.clone());
        bac.event_anims = Some(AnimBank::from_ean(&event.poses, bac.rig.as_ref()));
        bac.event_cameras = Some(toki_sim::CameraBank::from_ean(&event.cameras));
    }
    bac.cmn_bdm = chara.cmn_bdm.clone();
    bac.chara_bdm = chara.bdm.clone();
    if bac.chara_bdm.is_none() {
        log::warn!("no {}_PLAYER.bdm; its own hitboxes do nothing", chara.code);
    }
    if bac.slots[toki_sim::mob_action::slot::CHARA].is_none() {
        log::warn!("no {}_PLAYER.bac; commands start no actions", chara.code);
    }
    add_skill_actions(&mut bac, chara);
    bac
}

/// Gives the actions of a character those of its skills.
fn add_skill_actions(bac: &mut BacSet, chara: &CharaAsset) {
    let rig = bac.rig.clone();
    for (slot, skill) in chara.skills.iter().enumerate() {
        if let Some(skill) = skill {
            bac.set_skill(slot, skill, rig.as_ref());
        }
    }
    if let Some(skill) = &chara.skills[toki_formats::skill::AWOKEN_SLOT]
        && let Some(form) = skill.form_bac.clone()
    {
        let kind = (skill.def.spec.transformation.as_ref()).map(|t| t.first_kind);
        let giant = chara.forms.first();
        let giant = giant.filter(|_| kind == Some(toki_sim::forms::kind::GIANT));
        let rig =
            giant.map(|(_, giant)| toki_sim::Rig::with_scales(&giant.skeleton, &giant.bone_scales));
        bac.set_form_actions(form, rig);
    }
    let rig = bac.rig.clone();
    bac.set_form_skills(&chara.form_skills, rig.as_ref());
}

/// What a fighter needs besides the files of its character.
#[derive(Clone, Copy)]
struct FighterFiles<'a> {
    camera: Option<&'a stage_loader::CameraFiles>,
    created: Option<&'a stage_loader::Created>,
    power_ups: Option<&'a Arc<PowerUps>>,
    duals: Option<&'a Arc<Combinations>>,
}

impl FighterFiles<'_> {
    /// See [`stage_loader::CameraFiles::shape`].
    fn shape(&self, code: &str, created: Option<(i32, u32)>) -> BodyShape {
        (self.camera).map_or(BodyShape::USUAL, |c| c.shape(code, created))
    }
}

/// Makes a fighter this character. Returns its battle camera values, if the
/// game has some.
fn set_up_fighter(
    fighter: &mut toki_sim::Fighter,
    chara: &CharaAsset,
    files: FighterFiles,
) -> Option<CameraParams> {
    let FighterFiles {
        camera, created, ..
    } = files;
    let body = created.map(|c| (c.chara, chara.costume));
    fighter.shape = files.shape(&chara.code, body);
    let own = default_body(chara, fighter, &fighter.shape);
    fighter.body = own.0;
    fighter.view_height = own.1;
    fighter.reach = own.2;
    fighter.center_height = own.3;
    fighter.kin = Some(chara.kin);
    let shown = camera.and_then(|c| c.chara(&chara.code, chara.costume));
    match shown {
        Some((model, _)) => {
            fighter.size_class = model.size;
            fighter.build = model.build;
        }
        None => log::warn!("{}: no battle camera values; using stand-ins", fighter.name),
    }
    let stats = |c: &stage_loader::CameraFiles| match created {
        Some(created) => c.created_stats(created, chara.costume),
        None => c.stats(&chara.code, chara.costume),
    };
    match camera.and_then(|c| Some((stats(c)?, c.setting))) {
        Some((stats, setting)) => fighter.set_stats(&stats, &setting),
        None => log::warn!("{}: no stats; using stand-ins", fighter.name),
    }
    if let Some(bcm) = bcm_set(chara) {
        fighter.set_bcm(Arc::new(bcm));
    }
    fighter.set_bac(Arc::new(bac_set(chara, files)));
    set_up_forms(fighter, chara, files);
    shown.map(|(_, params)| params)
}

/// Tells a fighter which other characters its awoken skill turns it into.
fn set_up_forms(fighter: &mut toki_sim::Fighter, chara: &CharaAsset, files: FighterFiles) {
    let forms = chara.form_charas.iter();
    let forms = forms.filter_map(|(stage, form)| {
        let shown = files.camera.and_then(|c| c.form(&form.code, form.costume));
        let shape = files.shape(&form.code, None);
        let (body, view_height, reach, center_height) = default_body(form, fighter, &shape);
        let form = FormChara {
            bcm: Arc::new(bcm_set(form)?),
            bac: Arc::new(bac_set(form, files)),
            stats: shown.map(|(.., stats)| stats),
            body,
            shape,
            view_height,
            center_height,
            reach,
            size_class: shown.map_or(fighter.size_class, |(model, ..)| model.size),
            build: shown.map_or(fighter.build, |(model, ..)| model.build),
            camera: shown.map(|(_, params, _)| params),
        };
        Some((*stage, form))
    });
    fighter.form_charas = Arc::new(forms.collect());
}

/// Gives the fighters of a new battle their files and puts them on the stage. Returns what the
/// camera of the fighter `local_player` needs.
fn set_up_battle(
    world: &mut BattleWorld,
    bundle: &BattleBundle,
    local_player: usize,
) -> (CameraParams, CameraStage) {
    let setup = bundle.setup.clone();
    let mut camera_params = CameraParams::STAND_IN;
    world.apply_stage(setup.terrain, setup.arena_radius, setup.ceiling, |name| {
        bundle.stage.markers.get(name).map(|m| SpawnTransform {
            position: Vec3::from(m.position),
            forward: Vec3::from(m.forward),
        })
    });
    world.nav_mesh = bundle.nav_mesh.clone();
    for (fighter_id, name) in &bundle.names {
        if let Some(fighter) = world.fighters.iter_mut().find(|f| f.id == *fighter_id) {
            fighter.name = name.as_str().into();
        }
    }
    let player_id = world.fighters[local_player].id;
    for (fighter_id, chara) in &bundle.characters {
        let Some(fighter) = world.fighters.iter_mut().find(|f| f.id == *fighter_id) else {
            continue;
        };
        let created = bundle.created.iter().find(|(id, _)| id == fighter_id);
        let files = FighterFiles {
            camera: bundle.camera.as_ref(),
            created: created.map(|(_, created)| created),
            power_ups: bundle.power_ups.as_ref(),
            duals: bundle.duals.as_ref(),
        };
        let params = set_up_fighter(fighter, chara, files);
        if let (Some(quest), Some(camera)) = (&bundle.quest, &bundle.camera)
            && let Some(stats) = quest.stats(*fighter_id as usize, bundle.player_count(), camera)
        {
            fighter.set_stats(&stats, &camera.setting);
        }
        if *fighter_id == player_id {
            camera_params = params.unwrap_or(camera_params);
        }
        if let Some((_, souls)) = bundle.super_souls.iter().find(|(id, _)| id == fighter_id) {
            for soul in souls.own.as_deref().into_iter().chain(&souls.race) {
                let missing = (soul.effects.iter())
                    .filter(|e| !toki_sim::super_soul::supports(e))
                    .map(|e| format!("type {} on condition {}", e.kind, e.condition))
                    .collect::<Vec<_>>();
                log::info!("{}: Super Soul {} {:?}", fighter.name, soul.id, soul.name);
                if !missing.is_empty() {
                    log::warn!("not all of it works yet: {}", missing.join(", "));
                }
            }
            fighter.set_souls(souls.own.clone(), souls.race.as_ref());
        }
        fighter.ai_data = bundle.ai.as_ref().map(|ai| Arc::new(ai.of(chara)));
    }
    (camera_params, setup.camera)
}

/// Hands everything a battle draws to the renderer. This holds up the frames, so `clock` can
/// have the loading screen go on in between.
fn upload_bundle(renderer: &mut Renderer, bundle: &BattleBundle, clock: LoadingClock) {
    let upload_start = Instant::now();
    if let Some(shaders) = &bundle.shaders {
        renderer.set_game_shaders(shaders.clone(), bundle.saved_shaders.clone());
    }
    let start = Instant::now();
    let characters = bundle.characters.iter().map(|(_, chara)| chara);
    renderer.warm_up_models(&bundle.stage, characters, clock);
    log::info!("Model shaders ready after {:.1?}", start.elapsed());
    renderer.set_stage(&bundle.stage);
    renderer.show_loading(clock);
    for (fighter_id, chara) in &bundle.characters {
        renderer.set_character(*fighter_id, chara);
        renderer.show_loading(clock);
    }
    renderer.reset_vfx_for_stage(&bundle.stage.code, bundle.stage_vfx_id);
    #[cfg_attr(target_arch = "wasm32", expect(unused_mut))]
    let (mut gauge_art, mut cut_in_art) = (bundle.gauge_art.clone(), bundle.cut_in_art.clone());
    #[cfg(not(target_arch = "wasm32"))]
    {
        let start = Instant::now();
        for (fighter, kind, shot) in &bundle.portraits {
            let Some((_, chara)) = bundle.characters.iter().find(|(id, _)| id == fighter) else {
                continue;
            };
            let forms = chara
                .form_part_sets()
                .map(|(set, form)| (Some(set), Some(form)));
            for (set, form) in std::iter::once((None, None)).chain(forms) {
                let Some(picture) = renderer.take_portrait(*fighter, chara, set, *kind, shot)
                else {
                    continue;
                };
                match (kind, &mut gauge_art, &mut cut_in_art) {
                    (PortraitKind::HealthBar, Some(art), _) => {
                        art.set_portrait(*fighter, form, picture);
                    }
                    (PortraitKind::CutIn, _, Some(art)) => {
                        art.set_picture(*fighter, form, picture);
                    }
                    _ => {}
                }
            }
            renderer.show_loading(clock);
        }
        log::info!(
            "Pictures of the fighters taken after {:.1?}",
            start.elapsed()
        );
    }
    if let Some(art) = gauge_art {
        renderer.set_gauge_art(art);
    }
    if let Some(art) = cut_in_art {
        renderer.set_cut_in_art(art);
    }
    if let Some(art) = &bundle.lock_cursor_art {
        renderer.set_lock_cursor_art(art.clone());
    }
    if let Some(art) = &bundle.combo_counter_art {
        renderer.set_combo_counter_art(art.clone());
    }
    if let Some(art) = &bundle.training_hud_art {
        renderer.set_training_hud_art(art.clone());
    }
    if let Some(art) = &bundle.demo_text_art {
        renderer.set_demo_text_art(art.clone());
    }
    if let Some(art) = &bundle.split_line_art {
        renderer.set_split_line_art(art.clone());
    }
    if let Some(art) = &bundle.dual_hud_art {
        renderer.set_dual_hud_art(art.clone());
    }
    renderer.set_talk_art(bundle.talk_art.clone());
    renderer.set_quest_result_art(bundle.quest_result_art.clone());
    if let Some(art) = &bundle.menu_art {
        renderer.set_menu_art(art);
    }
    if let Some(art) = &bundle.skill_palette_art {
        renderer.set_skill_palette_art(art.clone());
    }
    if let Some(art) = &bundle.scouter_art {
        renderer.set_scouter_art(art.clone());
    }
    if let Some(common) = &bundle.common_lighting {
        renderer.set_scouter_filter(common);
    }
    if let Some(font) = &bundle.hud_font {
        renderer.set_hud_font(font.clone());
    }
    if let Some(aur) = &bundle.aura_setting {
        renderer.set_aura_setting(aur.clone());
    }
    if let Some(effects) = &bundle.screen_effects {
        renderer.set_screen_effects(effects.clone());
    }
    for &(fighter_id, stage, cms_id, costume, chara_vfx_id) in &bundle.fighter_vfx {
        renderer.register_vfx_fighter(fighter_id, stage, cms_id, costume, chara_vfx_id);
    }
    for &(skill_id, package) in &bundle.skill_vfx {
        renderer.register_vfx_skill(skill_id, package);
    }
    for pkg in &bundle.vfx_packages {
        renderer.load_vfx_package(pkg);
        renderer.show_loading(clock);
    }
    let start = Instant::now();
    renderer.warm_up_vfx(clock);
    log::info!("Effect shaders ready after {:.1?}", start.elapsed());
    if let Some(blob) = renderer.take_unsaved_shaders() {
        shader_store::save(blob);
    }
    log::info!("Battle ready to draw after {:.1?}", upload_start.elapsed());
}

/// Seconds since midnight on the system's clock.
fn time_of_day() -> f32 {
    #[cfg(target_arch = "wasm32")]
    let (hour, minute, second, ms) = {
        let now = js_sys::Date::new_0();
        (
            now.get_hours(),
            now.get_minutes(),
            now.get_seconds(),
            now.get_milliseconds(),
        )
    };
    #[cfg(not(target_arch = "wasm32"))]
    let (hour, minute, second, ms) = {
        let now = jiff::ZonedDateTime::now();
        (now.hour(), now.minute(), now.second(), now.millisecond())
    };
    hour as f32 * 3600.0 + minute as f32 * 60.0 + second as f32 + ms as f32 / 1000.0
}

/// Has the loading screen drawn about 30 times a second, or never if not `shown`. A browser
/// shows nothing before the work is done, so there it isn't worth it.
fn loading_clock(started_at: Instant, shown: bool) -> impl FnMut() -> Option<LoadingTime> {
    let mut last = Instant::now();
    move || {
        let now = Instant::now();
        if !shown || cfg!(target_arch = "wasm32") || (now - last).as_millis() < 33 {
            return None;
        }
        last = now;
        Some(LoadingTime {
            elapsed: (now - started_at).as_secs_f32(),
            time_of_day: time_of_day(),
        })
    }
}

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let mut attrs = WindowAttributes::default().with_title("Toki-Toki Engine — Loading...");

        #[cfg(not(target_arch = "wasm32"))]
        {
            attrs = (attrs.with_inner_size(LogicalSize::new(1280, 720)))
                .with_fullscreen(display_mode(self.settings.fullscreen));
        }

        // No size here: it would override the page's style, which makes the
        // canvas fill the browser window.
        #[cfg(target_arch = "wasm32")]
        {
            use wasm_bindgen::JsCast;
            use winit::platform::web::WindowAttributesExtWebSys;

            let web_window = web_sys::window().expect("browser window unavailable");
            let document = web_window.document().expect("browser document unavailable");
            let canvas = document
                .get_element_by_id(&self.canvas_id)
                .and_then(|el| el.dyn_into::<web_sys::HtmlCanvasElement>().ok())
                .expect("target canvas element not found");

            attrs = attrs.with_canvas(Some(canvas));
        }

        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create application window"),
        );
        #[cfg(not(target_arch = "wasm32"))]
        icon::set(&window);
        self.window = Some(Arc::clone(&window));

        let size = window.inner_size();
        let width = size.width.max(1);
        let height = size.height.max(1);

        #[cfg(not(target_arch = "wasm32"))]
        {
            match pollster::block_on(Renderer::new(Arc::clone(&window), width, height)) {
                Ok(mut renderer) => {
                    renderer.set_graphics(self.settings.graphics);
                    if let Some(bundle) = self.pending_bundle.take() {
                        let mut clock = loading_clock(self.started_at, true);
                        upload_bundle(&mut renderer, &bundle, &mut clock);
                        self.battle_ready = true;
                        self.last_frame = Instant::now();
                        self.accumulator = 0.0;
                        set_title(
                            &window,
                            &format!("Toki-Toki Engine — {}", stage_label(&bundle.stage.code)),
                        );
                    }
                    renderer.set_pad_buttons(self.controls.bindings.buttons);
                    renderer.set_exact_hud(self.settings.exact_hud);
                    renderer.set_physics(self.settings.physics);
                    self.renderer = Some(renderer);
                    window.request_redraw();
                    self.update_cursor_capture();
                }
                Err(err) => {
                    log::error!("WebGPU initialization failed: {err}");
                    event_loop.exit();
                }
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            let proxy = self.proxy.clone();
            wasm_bindgen_futures::spawn_local(async move {
                match Renderer::new(Arc::clone(&window), width, height).await {
                    Ok(renderer) => {
                        let _ = proxy.send_event(AppEvent::RendererReady(Box::new(renderer)));
                    }
                    Err(err) => {
                        let _ = proxy.send_event(AppEvent::RendererError(err));
                    }
                }
            });
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::RendererReady(mut renderer) => {
                renderer.set_graphics(self.settings.graphics);
                if let Some(bundle) = self.pending_bundle.take() {
                    let mut clock = loading_clock(self.started_at, true);
                    upload_bundle(&mut renderer, &bundle, &mut clock);
                    self.battle_ready = true;
                    self.last_frame = Instant::now();
                    self.accumulator = 0.0;
                }
                if let Some(window) = &self.window {
                    let size = window.inner_size();
                    if size.width > 0 && size.height > 0 {
                        renderer.resize(size.width, size.height);
                    }
                    window.request_redraw();
                }
                #[cfg(target_arch = "wasm32")]
                renderer.set_menu_art(&menu::MenuArt::placeholder());
                self.renderer = Some(*renderer);
                #[cfg(target_arch = "wasm32")]
                {
                    self.open_modes();
                    let proxy = self.proxy.clone();
                    self.page.look_for_remembered(move |picked| {
                        let _ = proxy.send_event(AppEvent::FilesPicked(picked));
                    });
                }
                if let Some(renderer) = &mut self.renderer {
                    renderer.set_pad_buttons(self.controls.bindings.buttons);
                    renderer.set_exact_hud(self.settings.exact_hud);
                    renderer.set_physics(self.settings.physics);
                }
            }
            AppEvent::RendererError(err) => {
                log::error!("WebGPU initialization failed: {err}");
                #[cfg(target_arch = "wasm32")]
                self.page.fail(&err);
                event_loop.exit();
            }
            AppEvent::BattleLoaded(bundle) if self.is_match_chosen => {
                self.early_bundle = Some(bundle);
            }
            AppEvent::BattleLoaded(bundle) => self.start_battle(*bundle),
            #[cfg(not(target_arch = "wasm32"))]
            AppEvent::SelectLoaded(mut bundle) => {
                let SelectBundle {
                    catalog, quests, ..
                } = &mut *bundle;
                let (catalog, quests) = (catalog.take(), std::mem::take(quests));
                self.install_select(*bundle);
                let proxy = self.stages.proxy.clone();
                let done = move |preview| {
                    let _ = proxy.send_event(AppEvent::PreviewLoaded(Box::new(preview)));
                };
                self.previews = Some(PreviewThread::new(self.stages.cpk_path.clone(), done));
                self.catalog = catalog;
                let proxy = self.stages.proxy.clone();
                let done = move |bank| {
                    let _ = proxy.send_event(AppEvent::VoiceLoaded(bank));
                };
                self.voices = Some(VoiceThread::new(self.stages.cpk_path.clone(), done));
                self.modes = Some(ModeMenu::new(quests));
                self.open_modes();
            }
            #[cfg(not(target_arch = "wasm32"))]
            AppEvent::SelectError(err) => {
                log::warn!("no character select: {err}");
                self.stages.load();
            }
            #[cfg(target_arch = "wasm32")]
            AppEvent::SelectError(err) => {
                log::error!("no character select: {err}");
                if let Some(modes) = &mut self.modes {
                    modes.set_files(Files::Problem(format!("These files can't be used: {err}")));
                }
            }
            #[cfg(target_arch = "wasm32")]
            AppEvent::FilesPicked(picked) => self.note_picked(picked),
            #[cfg(target_arch = "wasm32")]
            AppEvent::FilesRead(files, bundle) => {
                self.install_select(*bundle);
                let proxy = self.proxy.clone();
                let done = move |preview| {
                    let _ = proxy.send_event(AppEvent::PreviewLoaded(Box::new(preview)));
                };
                self.previews = Some(PreviewThread::new(files.data.another(), done));
                if let Some(modes) = &mut self.modes {
                    modes.set_files(Files::Ready(files.about()));
                }
                self.files = Some(files);
                // With the sounds, which were missing before.
                self.open_modes();
            }
            #[cfg(target_arch = "wasm32")]
            AppEvent::PreviewLoaded(preview) => {
                if self.previewed.as_ref() == Some(&preview.fighter)
                    && let Some(renderer) = &mut self.renderer
                {
                    renderer.set_preview(Some((&preview.asset, preview.camera)));
                    if let Some(blob) = renderer.take_unsaved_shaders() {
                        shader_store::save(blob);
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            AppEvent::PreviewLoaded(preview) => {
                // Unless another one was chosen meanwhile. A created character
                // shows every step while something of it is changed.
                let is_wanted = match self.creator {
                    Some(_) => self.previewed.is_some(),
                    None => self.previewed.as_ref() == Some(&preview.fighter),
                };
                if is_wanted && let Some(renderer) = &mut self.renderer {
                    match self.creator {
                        Some(_) => {
                            renderer.change_preview(&preview.asset, preview.beside_creator());
                        }
                        None => renderer.set_preview(Some((&preview.asset, preview.camera))),
                    }
                    if let Some(blob) = renderer.take_unsaved_shaders() {
                        shader_store::save(blob);
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            AppEvent::VoiceLoaded(bank) => {
                if self.creator.is_some() {
                    let (first, count) = SPOKEN;
                    let cue = first + self.voices_heard % count;
                    self.voices_heard += 1;
                    self.sound.battle.play_voice(&bank, cue);
                }
            }
            AppEvent::BattleError(err) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.stages.loading = false;
                }
                #[cfg(target_arch = "wasm32")]
                {
                    self.is_reading_battle = false;
                }
                log::error!("Failed to load battle assets from CPK: {err}");
                #[cfg(not(target_arch = "wasm32"))]
                let event = (self.quick.as_mut()).map(OnlineGame::leave_because_not_loaded);
                #[cfg(not(target_arch = "wasm32"))]
                if event.is_some() {
                    self.note_quick_match(event);
                } else if let Some(creator) = &mut self.creator_aside {
                    creator.note_no_battle();
                    self.return_to_creator();
                } else {
                    self.open_select();
                }
                #[cfg(target_arch = "wasm32")]
                self.open_select();
                if let Some(window) = &self.window {
                    set_title(window, "Toki-Toki Engine — Asset Load Error");
                }
            }
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let DeviceEvent::MouseMotion { delta: (x, y) } = event
            && self.cursor_captured
        {
            self.pending_mouse_delta.0 += x as f32;
            self.pending_mouse_delta.1 += y as f32;
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(new_size) => {
                if let Some(renderer) = &mut self.renderer {
                    renderer.resize(new_size.width, new_size.height);
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                self.sound.wake();
                let is_down = state == ElementState::Pressed;
                self.uses_gamepad &= !is_down;
                #[cfg(not(target_arch = "wasm32"))]
                if self.quick_window().is_some() {
                    let hint = (self.cursor().zip(self.renderer.as_ref()))
                        .and_then(|((place, _), renderer)| renderer.hint_at(place));
                    if is_down && let Some(hint) = hint {
                        self.press_quick_window(Press::of_hint(hint));
                    } else if is_down && button == MouseButton::Right {
                        self.press_quick_window(Press::Back);
                    }
                    return;
                }
                if self.pause_menu.is_some() {
                    if !is_down {
                        self.pressed_mouse.remove(&button);
                        return;
                    }
                    // Held back from the fighter until it is let go.
                    self.pressed_mouse.insert(button);
                    self.click_in_menu(button, event_loop);
                    return;
                }
                if self.reads_quest_result() {
                    if is_down && button == MouseButton::Left {
                        self.press_quest_result(Press::Confirm);
                    }
                    return;
                }
                #[cfg(not(target_arch = "wasm32"))]
                if self.creator.is_some() {
                    if is_down {
                        self.click_in_creator(button);
                    } else if button == MouseButton::Left {
                        if let Some(creator) = &mut self.creator {
                            creator.release();
                        }
                        self.stop_turning();
                    }
                    return;
                }
                #[cfg(not(target_arch = "wasm32"))]
                if self.has_lobby() {
                    if is_down {
                        self.click_in_lobby(button);
                    }
                    return;
                }
                if self.is_choosing_mode {
                    if is_down {
                        self.click_in_modes(button, event_loop);
                    }
                    return;
                }
                if self.is_selecting {
                    if is_down {
                        self.click_in_select(button);
                    } else if button == MouseButton::Left {
                        self.stop_turning();
                    }
                    return;
                }
                if is_down {
                    self.pressed_mouse.insert(button);
                    self.update_cursor_capture();
                } else {
                    self.pressed_mouse.remove(&button);
                }
                if matches!(button, MouseButton::Left | MouseButton::Right) {
                    self.mouse_dragging = is_down;
                    if !is_down {
                        self.last_cursor_pos = None;
                    }
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            WindowEvent::CursorMoved { position, .. } if self.quick_window().is_some() => {
                self.last_cursor_pos = Some(position);
            }
            WindowEvent::CursorMoved { position, .. } if self.pause_menu.is_some() => {
                self.last_cursor_pos = Some(position);
                self.point_in_menu();
            }
            #[cfg(not(target_arch = "wasm32"))]
            WindowEvent::DroppedFile(path) => {
                if let Some(creator) = self.creator.as_mut().filter(|_| self.pause_menu.is_none()) {
                    creator.import(&path);
                    self.note_creator();
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            WindowEvent::CursorMoved { position, .. }
                if self.creator.is_some() && self.turned_from.is_none() =>
            {
                self.last_cursor_pos = Some(position);
                if let (Some((place, size)), Some(creator)) = (self.cursor(), &mut self.creator) {
                    creator.point(place, size);
                }
                self.note_creator();
            }
            #[cfg(not(target_arch = "wasm32"))]
            WindowEvent::CursorMoved { position, .. } if self.has_lobby() => {
                self.last_cursor_pos = Some(position);
                self.point_in_lobby();
            }
            // The creator lies over it, but was asked before.
            WindowEvent::CursorMoved { position, .. }
                if self.is_choosing_mode && self.turned_from.is_none() =>
            {
                self.last_cursor_pos = Some(position);
                if let (Some((place, size)), Some(modes)) = (self.cursor(), &mut self.modes) {
                    modes.point(place, size);
                }
                self.note_modes(None, event_loop);
            }
            WindowEvent::CursorMoved { position, .. } if self.turned_from.is_some() => {
                // Only if the system does not let the cursor be held.
                if !self.cursor_captured
                    && let Some(last) = self.last_cursor_pos.replace(position)
                {
                    self.pending_mouse_delta.0 += (position.x - last.x) as f32;
                }
            }
            WindowEvent::CursorMoved { position, .. } if self.is_selecting => {
                self.last_cursor_pos = Some(position);
                self.point_in_select();
                self.note_select(None);
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.mouse_dragging && !self.cursor_captured {
                    if let Some(prev) = self.last_cursor_pos {
                        self.pending_mouse_delta.0 += (position.x - prev.x) as f32;
                        self.pending_mouse_delta.1 += (position.y - prev.y) as f32;
                    }
                    self.last_cursor_pos = Some(position);
                } else {
                    self.last_cursor_pos = Some(position);
                }
            }
            #[cfg(not(target_arch = "wasm32"))]
            WindowEvent::MouseWheel { .. } if self.quick_window().is_some() => {}
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y) = match delta {
                    MouseScrollDelta::LineDelta(x, y) => (x, y),
                    MouseScrollDelta::PixelDelta(p) => (p.x as f32 / 60.0, p.y as f32 / 60.0),
                };
                let has_shift = [KeyCode::ShiftLeft, KeyCode::ShiftRight]
                    .iter()
                    .any(|key| self.pressed_keys.contains(key));
                // Some systems turn the wheel sideways with Shift.
                let y = if has_shift && y == 0.0 { x } else { y };
                #[cfg(not(target_arch = "wasm32"))]
                let is_creating = self.creator.is_some() || self.has_lobby();
                #[cfg(target_arch = "wasm32")]
                let is_creating = false;
                let is_reading = self.reads_quest_result();
                if self.pause_menu.is_some() || self.is_selecting || is_creating || is_reading {
                    // A touchpad sends small parts of a row.
                    self.menu_scroll -= y;
                    let rows = self.menu_scroll.trunc();
                    self.menu_scroll -= rows;
                    if rows == 0.0 {
                        return;
                    }
                    if let Some(menu) = &mut self.pause_menu {
                        menu.scroll(rows as i32);
                        self.point_in_menu();
                        return;
                    }
                    if is_reading {
                        let press = if rows > 0.0 { Press::Down } else { Press::Up };
                        self.press_quest_result(press);
                        return;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(creator) = &mut self.creator {
                        creator.scroll(rows as i32);
                        self.note_creator();
                        return;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.has_lobby() {
                        let is_in_room = self.is_in_room();
                        if let Some(browser) = self.browser.as_mut().filter(|_| !is_in_room) {
                            browser.scroll(rows as i32);
                        }
                        return;
                    }
                    if let Some(select) = &mut self.select {
                        if has_shift {
                            select.scroll_costumes(rows as i32);
                        } else {
                            select.scroll(rows as i32);
                        }
                        self.note_select(None);
                    }
                    return;
                }
                self.pending_scroll_delta += y;
            }
            WindowEvent::Focused(true) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.focused = true;
                }
                // A browser wants a click first.
                #[cfg(not(target_arch = "wasm32"))]
                self.update_cursor_capture();
            }
            WindowEvent::Focused(false) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.focused = false;
                }
                self.pressed_keys.clear();
                self.pressed_mouse.clear();
                // No frame may come for as long as the window is hidden.
                self.gamepads.vibrate((0.0, 0.0));
                self.turned_from = None;
                self.update_cursor_capture();
                self.mouse_dragging = false;
                self.last_cursor_pos = None;
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key: PhysicalKey::Code(code),
                        #[cfg(not(target_arch = "wasm32"))]
                        logical_key,
                        state,
                        repeat,
                        text,
                        ..
                    },
                is_synthetic: _is_synthetic,
                ..
            } => match state {
                ElementState::Pressed => {
                    // The shortcut never reaches the fighter's key bindings.
                    // Synthetic presses are keys already down when the window
                    // gains focus, which switching modes can itself cause.
                    #[cfg(not(target_arch = "wasm32"))]
                    if is_fullscreen_shortcut(code, &self.pressed_keys) {
                        if !repeat && !_is_synthetic {
                            self.toggle_fullscreen();
                        }
                        return;
                    }
                    self.pressed_keys.insert(code);
                    self.uses_gamepad = false;
                    self.sound.wake();
                    if code == KeyCode::KeyM && !repeat && !self.is_typing() {
                        self.sound.toggle_mute();
                    }
                    // To the menus, pasting is one key that types all of the
                    // clipboard. A browser has nothing to type into.
                    #[cfg(not(target_arch = "wasm32"))]
                    let (code, text) = if self.is_typing()
                        && is_paste_shortcut(code, &logical_key, &self.pressed_keys)
                    {
                        if repeat || _is_synthetic {
                            return;
                        }
                        (KeyCode::Paste, Some(clipboard_text().into()))
                    } else {
                        (code, text)
                    };
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.quick_window().is_some() {
                        if let Some(press) = Press::of_key(code, repeat) {
                            self.press_quick_window(press);
                        }
                        return;
                    }
                    if let Some(menu) = &mut self.pause_menu {
                        let choice = menu.press_key(code, repeat, text.as_deref());
                        self.note_menu();
                        if let Some(choice) = choice {
                            self.choose(choice, event_loop);
                        }
                        return;
                    }
                    if self.reads_quest_result() {
                        if let Some(press) = Press::of_key(code, repeat) {
                            self.press_quest_result(press);
                        }
                        return;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if let Some(creator) = &mut self.creator {
                        creator.press_key(code, repeat, text.as_deref());
                        self.note_creator();
                        return;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.has_lobby() {
                        if let Some(press) = Press::of_key(code, repeat) {
                            self.press_in_lobby(press);
                        }
                        return;
                    }
                    #[cfg(target_arch = "wasm32")]
                    if self.is_choosing_mode {
                        let modes = self.modes.as_mut();
                        let chosen = modes.and_then(|modes| modes.press_key(code, repeat));
                        self.note_modes(chosen, event_loop);
                        return;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.is_choosing_mode {
                        let modes = self.modes.as_mut();
                        let chosen =
                            modes.and_then(|modes| modes.press_key(code, repeat, text.as_deref()));
                        self.note_modes(chosen, event_loop);
                        return;
                    }
                    if code == KeyCode::Escape && !repeat {
                        let select = self.select.as_mut().filter(|_| self.is_selecting);
                        match select.filter(|select| select.is_list_open()) {
                            Some(select) => {
                                select.press(select::Press::Back);
                                self.note_select(None);
                            }
                            None => self.open_pause_menu(),
                        }
                        return;
                    }
                    if self.is_selecting {
                        let select = self.select.as_mut();
                        let chosen = select.and_then(|select| select.press_key(code, repeat));
                        self.note_select(chosen);
                        return;
                    }
                    if code == KeyCode::Home {
                        self.pending_camera_reset = true;
                    }
                    if code == KeyCode::Tab && !repeat {
                        self.change_control_mode();
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if !repeat
                        && self.battle_ready
                        && self.online_settings.is_none()
                        && self.quick.is_none()
                        && self.stages.quest.is_none()
                        && matches!(code, KeyCode::PageUp | KeyCode::PageDown)
                    {
                        // `TOKI_REPLAY` is one battle on one stage.
                        if self.has_replay_file {
                            log::warn!("replay: set TOKI_STAGE to record on another stage");
                        } else {
                            self.stages.step(code == KeyCode::PageDown);
                        }
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if code == KeyCode::ArrowLeft && !repeat {
                        self.rewind_replay();
                    }
                }
                ElementState::Released => {
                    self.pressed_keys.remove(&code);
                }
            },
            WindowEvent::RedrawRequested => {
                let now = Instant::now();
                let frame_dt = (now - self.last_frame).as_secs_f32().min(0.1);
                self.last_frame = now;
                let pad = self.gamepads.poll();
                // The window in front gets the gamepad, which sdl3-cc-rs
                // reads in the background too.
                #[cfg(not(target_arch = "wasm32"))]
                let pad = if self.focused {
                    pad
                } else {
                    Default::default()
                };
                self.uses_gamepad |= pad != DeviceState::default();
                #[cfg(target_arch = "wasm32")]
                self.open_menu_when_mouse_is_let_go();
                #[cfg(not(target_arch = "wasm32"))]
                self.update_quick_match();
                #[cfg(not(target_arch = "wasm32"))]
                self.update_lobby_music();
                self.work_menu_with_pad(&pad, frame_dt, event_loop);
                self.turn_preview(&pad, frame_dt);
                if self.battle_ready {
                    self.step_simulation(pad, frame_dt);
                    (self.sound.battle).listen(self.camera.eye, self.camera.target);
                    self.open_menu_after_battle();
                }
                self.vibrate(frame_dt);
                if let Some(screen) = self.renderer.as_mut().and_then(Renderer::quest_result) {
                    screen.run(frame_dt);
                }

                self.change_preview();
                #[cfg(not(target_arch = "wasm32"))]
                self.demonstrate(frame_dt);
                let wall_elapsed = (Instant::now() - self.started_at).as_secs_f32();
                let slowed = self.in_slow_motion();
                #[cfg(not(target_arch = "wasm32"))]
                let window = self.quick_window();
                #[cfg(target_arch = "wasm32")]
                let window = None;
                #[cfg(not(target_arch = "wasm32"))]
                let lobby = self.lobby_page();
                if let Some(renderer) = &mut self.renderer {
                    let select = self.select.as_ref().filter(|_| self.is_selecting);
                    let page = window.or_else(|| Some(self.pause_menu.as_ref()?.view()));
                    let page = page.or_else(|| select?.page());
                    // It waits until the select screens have left.
                    #[cfg(not(target_arch = "wasm32"))]
                    let page = page.or_else(|| Some(self.creator.as_ref()?.view()));
                    let page = page.or_else(|| {
                        let is_shown = self.is_choosing_mode && !renderer.is_selecting();
                        let modes = self.modes.as_ref().filter(|_| is_shown)?;
                        #[cfg(not(target_arch = "wasm32"))]
                        if let Some(lobby) = lobby {
                            return Some(lobby);
                        }
                        Some(modes.view())
                    });
                    #[cfg(not(target_arch = "wasm32"))]
                    let page = page.or_else(|| {
                        let is_waiting = self.online.as_ref().is_some_and(Online::is_waiting);
                        (self.battle_ready && self.quick.is_some() && is_waiting)
                            .then(|| quick_match::waiting(OTHER_LOADS, None))
                    });
                    renderer.set_menu(page, wall_elapsed);
                    renderer.set_select(select.map(SelectMenu::view).as_ref(), wall_elapsed);
                    let loading = LoadingTime {
                        elapsed: wall_elapsed,
                        time_of_day: time_of_day(),
                    };
                    let (world, camera) = match &slowed {
                        Some((world, camera)) => (world, camera),
                        None => (&self.world, &self.camera),
                    };
                    renderer.render(world, camera, self.local_player, loading);
                }

                self.finish_select();

                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            _ => {}
        }
    }
}

/// Launches the native desktop window with the mode select, read
/// in-place from `data.cpk` ([`game_files::data_cpk`]) and the `data1.cpk` beside it.
/// Without that one, online, with a replay or with a stage code in
/// `TOKI_STAGE`, Goku (P1) and Vegeta (P2) fight right away.
#[cfg(not(target_arch = "wasm32"))]
pub fn run_native() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .expect("failed to build event loop");
    let proxy: EventLoopProxy<AppEvent> = event_loop.create_proxy();

    let cpk_path = game_files::data_cpk().unwrap_or_else(|| {
        log::warn!("{}", game_files::not_found());
        "orig/data.cpk".into()
    });
    let online = OnlineSettings::from_env(|name| std::env::var(name).ok()).unwrap_or_else(|e| {
        log::error!("{e}; playing offline");
        None
    });
    let mut replay = ReplayMode::from_env(|name| std::env::var(name).ok()).unwrap_or_else(|e| {
        log::error!("replay: {e}; not recording");
        None
    });
    if online.is_some() && matches!(replay, Some(ReplayMode::Playing(_))) {
        log::error!("replay: the file exists already, so this online battle is not recorded");
        replay = None;
    }
    // Another player, a replay and a named stage settle what is played.
    let has_choice =
        online.is_none() && replay.is_none() && std::env::var_os("TOKI_STAGE").is_none();
    let stage_code = match replay.as_ref().and_then(ReplayMode::stage) {
        Some(stage) => stage.to_owned(),
        None => std::env::var("TOKI_STAGE").unwrap_or_else(|_| DEFAULT_STAGE.to_owned()),
    };

    let mut stages = StageCycler::new(proxy, cpk_path.clone(), stage_code);
    let fighters = replay.as_ref().and_then(ReplayMode::fighters);
    let is_playback = matches!(replay, Some(ReplayMode::Playing(_)));
    stages.is_online = online.is_some() || is_playback;
    if let Some(fighters) = fighters {
        stages.teams = (replay.as_ref())
            .and_then(ReplayMode::teams)
            .unwrap_or_else(|| vec![1, 1]);
        stages.fighters = fighters;
    }
    // The other player and a replay don't know of them.
    if replay.is_none() {
        let [supers, ultimates, awoken] = ["TOKI_SUPERS", "TOKI_ULTIMATES", "TOKI_AWOKEN"]
            .map(|name| std::env::var(name).unwrap_or_default());
        stages.others = OtherSkills::parse(&supers, &ultimates, &awoken).unwrap_or_else(|e| {
            log::error!("TOKI_SUPERS, TOKI_ULTIMATES or TOKI_AWOKEN: {e}");
            OtherSkills::NONE
        });
        if let Ok(number) = std::env::var("TOKI_SUPER_SOUL") {
            stages.super_soul = (number.trim().parse())
                .inspect_err(|e| log::error!("TOKI_SUPER_SOUL: {e}"))
                .ok();
        }
    }
    choose_enhanced();
    if cpk_path.exists() && has_choice {
        stages.load_select();
    } else if cpk_path.exists() {
        stages.load();
    } else {
        log::warn!(
            "{} not found, waiting on the loading screen",
            cpk_path.display()
        );
    }

    let mut app = App::new(stages, online, replay);
    event_loop.run_app(&mut app).expect("event loop error");
}

/// Takes over the saved choice, which whatever loads a battle asks for.
fn choose_enhanced() {
    if let Some(enhanced) = saved_settings::load().enhanced_graphics() {
        graphics::init_enhanced(enhanced);
    }
}

/// Shows the engine in the `<canvas>` with this id. `page` has the player pick
/// the game's files.
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen]
pub fn start(canvas_id: &str, page: web_files::Page) -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    web_log::init();

    let event_loop = EventLoop::<AppEvent>::with_user_event()
        .build()
        .map_err(|e| JsValue::from_str(&format!("failed to create event loop: {e}")))?;
    choose_enhanced();
    let app = App::new(event_loop.create_proxy(), canvas_id.to_owned(), page);

    use winit::platform::web::EventLoopExtWebSys;
    event_loop.spawn_app(app);
    Ok(())
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn pasting_is_control_v_on_every_layout() {
        use KeyCode::*;
        let is_paste = |code, logical: &str, held: &[KeyCode]| {
            let held = held.iter().copied().collect();
            is_paste_shortcut(code, &Key::Character(logical.into()), &held)
        };
        assert!(is_paste(KeyV, "v", &[ControlLeft]));
        assert!(is_paste(KeyV, "V", &[ControlRight]));
        assert!(!is_paste(KeyV, "v", &[]));
        assert!(!is_paste(KeyC, "c", &[ControlLeft]));
        assert!(!is_paste(KeyV, "v", &[ControlLeft, AltRight]));
        // Dvorak has it elsewhere, and Russian has none.
        assert!(is_paste(Period, "v", &[ControlLeft]));
        assert!(!is_paste(KeyV, "k", &[ControlLeft]));
        assert!(is_paste(KeyV, "\u{43c}", &[ControlLeft]));
        assert!(is_paste(Insert, "", &[ShiftLeft]));
        assert!(!is_paste(Insert, "", &[]));
    }

    #[test]
    fn fullscreen_shortcut_is_f11_or_alt_enter() {
        let none = HashSet::new();
        assert!(is_fullscreen_shortcut(KeyCode::F11, &none));
        assert!(!is_fullscreen_shortcut(KeyCode::Enter, &none));
        for alt in [KeyCode::AltLeft, KeyCode::AltRight] {
            let held = HashSet::from([alt]);
            assert!(is_fullscreen_shortcut(KeyCode::Enter, &held));
            assert!(!is_fullscreen_shortcut(KeyCode::KeyJ, &held));
        }
    }
}

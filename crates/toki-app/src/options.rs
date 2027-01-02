//! The options of the pause menu: what is on their pages, and what a press or
//! a click does there. [`toki_render::options`] draws them.
//!
//! The pages, rows and texts are those of the game's options in training. What the
//! engine has nothing for is left out. The game has no rows for the stamina
//! breaks, exact HUD values, physics and replays, and can't leave a function without a button.
//! Its graphics settings are in two tabs.

use toki_audio::battle::MenuSound;
use toki_audio::mixer::Volumes;
use toki_render::button_text::pad_picture;
use toki_render::graphics::Graphics;
use toki_render::menu::Hint;
use toki_render::options::{Answer, Dialog, Kind, Options, Pushed, Row, Target, Value};
use toki_render::post::{AntiAliasing, GlareLevel};
use toki_render::shadow::ShadowQuality;
use toki_render::training_hud::TrainingDisplay;
use toki_sim::input::pad;
use toki_sim::{CameraOptions, CpuStatus, FlickAssist, HealthRule, Refill, TrainingSettings};
use winit::keyboard::KeyCode;

use crate::address::{self, DEFAULT_NAME, DEFAULT_SERVER, Of, server_address};
use crate::controls::{Bindings, ControlSettings, Function, Input, PAD_NAMES, flick_name};
use crate::pause::Press;
use crate::saved_settings::{
    ANTI_ALIASING, DISPLAY_MODE, ENHANCED_GRAPHICS, EXACT_HUD, GLARE_LEVEL, HDR_FILTER, PARTICLES,
    PHYSICS, PLAYER_NAME, RECORD_REPLAYS, SERVER, SHADOW_QUALITY, VIBRATION, VSYNC,
    anti_aliasing_name, glare_name, shadow_name,
};

/// Steps of a volume. The game has 5, and starts at the loudest.
const VOLUME_STEPS: u8 = 10;
const DEFAULT_VOLUME: u8 = 5;
/// Steps of the camera's speed.
const SPEED_STEPS: u8 = 10;

const BAD_SERVER: &str = "That is no address of a server. One looks like 127.0.0.1:7777.";

/// What the options change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub camera: CameraOptions,
    /// Volumes, in steps up to [`VOLUME_STEPS`].
    pub music: u8,
    pub effects: u8,
    pub voices: u8,
    pub flick_assist: FlickAssist,
    /// Numbers on the bars of the battle HUD.
    pub exact_hud: bool,
    /// Hair and cloth swing.
    pub physics: bool,
    /// Matches are recorded, from the next one on.
    pub record_replays: bool,
    /// The gamepad shakes.
    pub vibration: bool,
    /// The window covers the screen.
    pub fullscreen: bool,
    pub graphics: Graphics,
    /// See [`toki_render::graphics::enhanced`].
    pub enhanced_graphics: bool,
    pub bindings: Bindings,
    /// The address of the matchmaking server.
    pub server: String,
    /// What other players see.
    pub player_name: String,
    /// Not saved: each start of the game begins with the defaults.
    pub training: TrainingSettings,
    /// The displays of training mode, not saved either.
    pub training_display: TrainingDisplay,
    /// The damage display also has the frames of attacks. The engine's own.
    pub frame_data: bool,
}

impl Settings {
    pub fn new(controls: &ControlSettings, volumes: Volumes) -> Self {
        let steps = |volume: f32| (volume * f32::from(VOLUME_STEPS)).round() as u8;
        Self {
            camera: controls.camera,
            bindings: controls.bindings.clone(),
            flick_assist: controls.flick_assist,
            exact_hud: false,
            physics: true,
            record_replays: false,
            vibration: true,
            fullscreen: false,
            graphics: Graphics::default(),
            enhanced_graphics: true,
            music: steps(volumes.music),
            effects: steps(volumes.effects),
            voices: steps(volumes.voices),
            server: DEFAULT_SERVER.to_owned(),
            player_name: DEFAULT_NAME.to_owned(),
            training: TrainingSettings::default(),
            training_display: TrainingDisplay::default(),
            frame_data: false,
        }
    }

    /// These settings on top of the volumes from before.
    pub fn volumes(&self, before: Volumes) -> Volumes {
        let volume = |steps| f32::from(steps) / f32::from(VOLUME_STEPS);
        Volumes {
            music: volume(self.music),
            effects: volume(self.effects),
            voices: volume(self.voices),
            ..before
        }
    }

    /// What differs from `before`, by the names it is saved under.
    pub fn changes_since(&self, before: &Self) -> Vec<(String, String)> {
        let yes_no = |yes| if yes { "yes" } else { "no" }.to_owned();
        let percent = |steps| format!("{}%", u32::from(steps) * 100 / u32::from(VOLUME_STEPS));
        let display = |full| if full { "borderless" } else { "windowed" }.to_owned();
        let all = |s: &Self| {
            [
                ("camera_speed", s.camera.speed.to_string()),
                ("camera_invert_x", yes_no(s.camera.invert_x)),
                ("camera_invert_y", yes_no(s.camera.invert_y)),
                ("music_volume", percent(s.music)),
                ("sfx_volume", percent(s.effects)),
                ("voice_volume", percent(s.voices)),
                ("flick_assist", flick_name(s.flick_assist).to_owned()),
                (EXACT_HUD, yes_no(s.exact_hud)),
                (PHYSICS, yes_no(s.physics)),
                (RECORD_REPLAYS, yes_no(s.record_replays)),
                (VIBRATION, yes_no(s.vibration)),
                (DISPLAY_MODE, display(s.fullscreen)),
                (VSYNC, yes_no(s.graphics.vsync)),
                (
                    ANTI_ALIASING,
                    anti_aliasing_name(s.graphics.anti_aliasing).to_owned(),
                ),
                (HDR_FILTER, yes_no(s.graphics.hdr_filter)),
                (SHADOW_QUALITY, shadow_name(s.graphics.shadows).to_owned()),
                (GLARE_LEVEL, glare_name(s.graphics.glare).to_owned()),
                (PARTICLES, yes_no(s.graphics.particles)),
                (ENHANCED_GRAPHICS, yes_no(s.enhanced_graphics)),
                (SERVER, s.server.clone()),
                (PLAYER_NAME, s.player_name.clone()),
            ]
        };
        let options = all(self).into_iter().zip(all(before));
        let options = options.filter(|(now, old)| now != old);
        let options = options.map(|((name, value), _)| (name.to_owned(), value));
        let bindings = self.bindings.changes_since(&before.bindings);
        options.chain(bindings).collect()
    }

    pub fn has_same_volumes(&self, other: &Self) -> bool {
        let volumes = |s: &Self| (s.music, s.effects, s.voices);
        volumes(self) == volumes(other)
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            physics: true,
            camera: CameraOptions::default(),
            music: DEFAULT_VOLUME,
            effects: DEFAULT_VOLUME,
            voices: DEFAULT_VOLUME,
            flick_assist: FlickAssist::default(),
            exact_hud: false,
            record_replays: false,
            vibration: true,
            fullscreen: false,
            graphics: Graphics::default(),
            enhanced_graphics: true,
            bindings: Bindings::default(),
            server: DEFAULT_SERVER.to_owned(),
            player_name: DEFAULT_NAME.to_owned(),
            training: TrainingSettings::default(),
            training_display: TrainingDisplay::default(),
            frame_data: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Pages,
    Controls,
    Camera,
    Game,
    Graphics,
    Online,
    /// On its own, not behind the first page.
    Training,
}

/// The pages in the order of the first one, with their labels and texts.
const PAGES: [(Page, &str, &str); 5] = [
    (Page::Controls, "Control Settings", "Select Input Settings."),
    (
        Page::Camera,
        "Camera Settings",
        "Select camera operation settings.",
    ),
    (Page::Game, "Game Settings", "Adjust in-game settings."),
    (
        Page::Graphics,
        "Graphics Settings",
        "Adjust how the game looks.",
    ),
    // The game has no such page.
    (
        Page::Online,
        "Online Settings",
        "Adjust settings for matches over the internet.",
    ),
];

/// The browser build can't play online, so it goes without the last page.
fn pages() -> &'static [(Page, &'static str, &'static str)] {
    let count = PAGES.len() - usize::from(cfg!(target_arch = "wasm32"));
    &PAGES[..count]
}

impl Page {
    fn kind(self) -> Kind {
        match self {
            Self::Pages => Kind::Pages,
            Self::Controls => Kind::Buttons,
            Self::Camera | Self::Game | Self::Graphics | Self::Online => Kind::Values,
            Self::Training => Kind::Training,
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Pages => "Options",
            Self::Controls => "Control Settings",
            Self::Camera => "Camera Settings",
            Self::Game => "Game Settings",
            Self::Graphics => "Graphics Settings",
            Self::Online => "Online Settings",
            Self::Training => "Training Settings",
        }
    }

    fn hints(self) -> Vec<Hint> {
        match self {
            Self::Pages => vec![Hint::Confirm, Hint::Return],
            Self::Controls => vec![Hint::Rebind, Hint::Clear, Hint::Return, Hint::Default],
            Self::Camera | Self::Game | Self::Graphics => vec![Hint::Return, Hint::Default],
            Self::Online => vec![Hint::Confirm, Hint::Return, Hint::Default],
            Self::Training => vec![Hint::Return],
        }
    }
}

/// What a row with a value changes.
#[derive(Clone, Copy)]
enum Setting {
    /// One of two: the names of off and on.
    Switch(fn(&mut Settings) -> &mut bool, [&'static str; 2]),
    Flick(fn(&mut Settings) -> &mut FlickAssist),
    /// One of several names: which one it is, and how to change that.
    Choice(
        &'static [&'static str],
        fn(&Settings) -> usize,
        fn(&mut Settings, usize),
    ),
    /// A bar from the first number to the second.
    Level(fn(&mut Settings) -> &mut u8, u8, u8),
    /// The address of the matchmaking server, which is typed.
    Server,
    /// The player's name, which is typed too.
    Name,
}

struct Line {
    label: &'static str,
    description: &'static str,
    setting: Setting,
}

const fn line(label: &'static str, description: &'static str, setting: Setting) -> Line {
    Line {
        label,
        description,
        setting,
    }
}

const DIRECTIONS: [&str; 2] = ["Default", "Inverted"];

const CAMERA: [Line; 3] = [
    line(
        "Camera Vertical Control",
        "Set input direction to use when rotating camera vertically.",
        Setting::Switch(|s| &mut s.camera.invert_y, DIRECTIONS),
    ),
    line(
        "Camera Horizontal Control",
        "Set input direction to use when rotating camera horizontally.",
        Setting::Switch(|s| &mut s.camera.invert_x, DIRECTIONS),
    ),
    line(
        "Camera Speed Setting",
        "Set camera rotation speed.",
        Setting::Level(|s| &mut s.camera.speed, 1, SPEED_STEPS),
    ),
];

const GAME: [Line; 8] = [
    line(
        "Music Volume",
        "Adjust the volume of the background music that plays during the game.",
        Setting::Level(|s| &mut s.music, 0, VOLUME_STEPS),
    ),
    line(
        "SFX Volume",
        "Adjust the volume of the sound effects that play during the game.",
        Setting::Level(|s| &mut s.effects, 0, VOLUME_STEPS),
    ),
    line(
        "Voice Volume",
        "Adjust the volume of character voices heard during the game.",
        Setting::Level(|s| &mut s.voices, 0, VOLUME_STEPS),
    ),
    line(
        "Vibration",
        "Turn controller vibration on or off.",
        Setting::Switch(|s| &mut s.vibration, ["OFF", "ON"]),
    ),
    line(
        "Stamina Break Flick",
        "Set timing of the stick flick for Stamina Breaks. When off, only their buttons work.",
        Setting::Flick(|s| &mut s.flick_assist),
    ),
    line(
        "Exact HUD Values",
        "Show health, ki and stamina as numbers on their bars.",
        Setting::Switch(|s| &mut s.exact_hud, ["OFF", "ON"]),
    ),
    line(
        "Physics Effects",
        "Have hair, clothes and the like swing, and rocks fly around charging fighters.",
        Setting::Switch(|s| &mut s.physics, ["OFF", "ON"]),
    ),
    line(
        "Record Replays",
        "Save a replay file of each match, from the next one on. Training is not recorded.",
        Setting::Switch(|s| &mut s.record_replays, ["OFF", "ON"]),
    ),
];

/// The names and the order of the game, as far as the engine has them.
const GRAPHICS: [Line; 8] = [
    line(
        "Display Mode",
        "Play in a window, or on the whole screen.",
        Setting::Switch(|s| &mut s.fullscreen, ["Windowed", "Borderless Fullscreen"]),
    ),
    line(
        "Vsync",
        "Have each picture wait for the monitor, so that none is torn.",
        Setting::Switch(|s| &mut s.graphics.vsync, ["OFF", "ON"]),
    ),
    line(
        // The game has FXAA alone, and calls the line that.
        "Anti-Aliasing",
        "Smooth jagged edges. FXAA is what the game has. SMAA keeps the picture sharper.",
        Setting::Choice(
            &["OFF", "FXAA", "SMAA"],
            |s| place(&AntiAliasing::ALL, s.graphics.anti_aliasing),
            |s, i| s.graphics.anti_aliasing = AntiAliasing::ALL[i],
        ),
    ),
    line(
        "HDR Filter",
        "Stronger colors and a sharper picture on most stages. Works on any monitor.",
        Setting::Switch(|s| &mut s.graphics.hdr_filter, ["OFF", "ON"]),
    ),
    line(
        "Shadow Quality",
        "Set how sharp shadows are. Higher settings need a faster graphics card.",
        Setting::Choice(
            &["OFF", "LOW", "MEDIUM", "HIGH"],
            |s| place(&ShadowQuality::ALL, s.graphics.shadows),
            |s, i| s.graphics.shadows = ShadowQuality::ALL[i],
        ),
    ),
    line(
        "Glare Level",
        "Set how far bright things glow. A faint glow stays even when off.",
        Setting::Choice(
            &["OFF", "LOW", "HIGH"],
            |s| place(&GlareLevel::ALL, s.graphics.glare),
            |s, i| s.graphics.glare = GlareLevel::ALL[i],
        ),
    ),
    line(
        "Massive Particles",
        "Show snow, embers, confetti and the like on stages.",
        Setting::Switch(|s| &mut s.graphics.particles, ["OFF", "ON"]),
    ),
    line(
        "Enhanced Graphics",
        "Better water and reflections, and more loose rocks. Applies from the next battle.",
        Setting::Switch(|s| &mut s.enhanced_graphics, ["OFF", "ON"]),
    ),
];

const ONLINE: [Line; 2] = [
    line(
        "Player Name",
        "The name that others see in a room, and in the list of rooms.",
        Setting::Name,
    ),
    line(
        "Matchmaking Server",
        "The server that finds opponents for a quick match, and has the list of rooms.",
        Setting::Server,
    ),
];

const REFILLS: [&str; 3] = ["Normal", "Unlimited", "Auto-Recovery"];

const TRAINING: [Line; 7] = [
    line(
        "Health",
        "",
        Setting::Choice(
            &["Normal", "Unlimited", "Auto-Recovery", "Danger"],
            |s| place(&HealthRule::ALL, s.training.health),
            |s, i| s.training.health = HealthRule::ALL[i],
        ),
    ),
    line(
        "Stamina",
        "",
        Setting::Choice(
            &REFILLS,
            |s| place(&Refill::ALL, s.training.stamina),
            |s, i| s.training.stamina = Refill::ALL[i],
        ),
    ),
    line(
        "Ki",
        "",
        Setting::Choice(
            &REFILLS,
            |s| place(&Refill::ALL, s.training.ki),
            |s, i| s.training.ki = Refill::ALL[i],
        ),
    ),
    line(
        "CPU Status",
        "",
        Setting::Choice(
            &[
                "Standing",
                "Guard",
                "Guard From Start",
                "Auto Just Guard",
                "Super Attack 1",
                "Super Attack 2",
                "Super Attack 3",
                "Super Attack 4",
                "Ultimate Attack 1",
                "Ultimate Attack 2",
                "Evasive Skill",
                "Z-Vanish",
                "AI (Weak)",
                "AI (Normal)",
                "AI (Strong)",
                "AI (Super Strong)",
                "AI (Festival)",
            ],
            |s| place(&CpuStatus::ALL, s.training.cpu),
            |s, i| s.training.cpu = CpuStatus::ALL[i],
        ),
    ),
    line(
        "CPU Recovery",
        "",
        Setting::Switch(|s| &mut s.training.cpu_recovery, ["OFF", "ON"]),
    ),
    line(
        "Display",
        "",
        Setting::Choice(
            &["All", "Display Count", "Display Input", "Hide All"],
            |s| place(&TrainingDisplay::ALL, s.training_display),
            |s, i| s.training_display = TrainingDisplay::ALL[i],
        ),
    ),
    line(
        "Frame Data",
        "",
        Setting::Switch(|s| &mut s.frame_data, ["OFF", "ON"]),
    ),
];

fn place<T: PartialEq>(all: &[T], value: T) -> usize {
    all.iter().position(|a| *a == value).unwrap_or(0)
}

/// The game has no such row, and no words for these.
fn flick_label(flick: FlickAssist) -> &'static str {
    match flick {
        FlickAssist::Original => "Default",
        FlickAssist::Lenient => "Lenient",
        FlickAssist::Off => "OFF",
    }
}

struct Control {
    label: &'static str,
    description: &'static str,
    function: Function,
}

const fn control(label: &'static str, description: &'static str, function: Function) -> Control {
    Control {
        label,
        description,
        function,
    }
}

const LIGHT: Control = control("Weak Attack", "Use weak attack", Function::Light);
const HEAVY: Control = control("Strong Attack", "Use strong attack", Function::Heavy);
const KI_BLAST: Control = control("Ki Blast", "Use Ki Blast", Function::KiBlast);
const JUMP: Control = control("Jump", "Perform a jump", Function::Jump);
const DESCEND: Control = control("Descend", "Decrease altitude", Function::Descend);
const GUARD: Control = control("Guard", "Block incoming attacks", Function::Guard);
const LOCK_ON: Control = control("Lock On", "Lock on target", Function::LockOn);
const SCOUTER: Control = control("Scouter", "Scouter view", Function::Scouter);
const LIGHT_BREAK: Control = control(
    "Light Stamina Break",
    "Perform a light Stamina Break without flicking the stick",
    Function::StaminaBreakLight,
);
const HEAVY_BREAK: Control = control(
    "Heavy Stamina Break",
    "Perform a heavy Stamina Break without flicking the stick",
    Function::StaminaBreakHeavy,
);

const BREAK_MODIFIER: Control = control(
    "Stamina Break Modifier",
    "Hold to use Stamina Breaks instead of weak and strong attacks",
    Function::StaminaBreakModifier,
);

const KEYBOARD: [Control; 14] = [
    LIGHT,
    HEAVY,
    KI_BLAST,
    JUMP,
    DESCEND,
    control("Boost/Step", "Fly faster in battles", Function::Boost),
    GUARD,
    LOCK_ON,
    control(
        "Skill Display",
        "Open Skill menu in combat",
        Function::SkillMenu,
    ),
    control(
        "Ultimate Attack",
        "Open Ultimate Skill menu in combat",
        Function::UltimateMenu,
    ),
    SCOUTER,
    LIGHT_BREAK,
    HEAVY_BREAK,
    BREAK_MODIFIER,
];

const CONTROLLER: [Control; 13] = [
    LIGHT,
    HEAVY,
    KI_BLAST,
    JUMP,
    DESCEND,
    control(
        "Boost/Step (Ultimate Attack)",
        "Fly faster in battles. Press together with Skill Display to open Ultimate Attack menu",
        Function::BoostStep,
    ),
    GUARD,
    LOCK_ON,
    control(
        "Skill Display (Ultimate Attack)",
        "Open Skill menu in combat. Press together with Boost/Step to open Ultimate Attack menu",
        Function::SkillMenu,
    ),
    SCOUTER,
    LIGHT_BREAK,
    HEAVY_BREAK,
    BREAK_MODIFIER,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Device {
    Keyboard,
    Controller,
}

impl Device {
    fn name(self) -> &'static str {
        match self {
            Self::Keyboard => "Keyboard",
            Self::Controller => "Controller",
        }
    }

    fn other(self) -> Self {
        match self {
            Self::Keyboard => Self::Controller,
            Self::Controller => Self::Keyboard,
        }
    }

    fn controls(self) -> &'static [Control] {
        match self {
            Self::Keyboard => &KEYBOARD,
            Self::Controller => &CONTROLLER,
        }
    }

    /// The picture and name of what a function is on. Nothing if it has none,
    /// as in the game.
    fn value(self, function: Function, bindings: &Bindings) -> Value {
        let value = match self {
            Self::Keyboard => {
                let key = bindings.key(function);
                key.map(|key| Value::Button(key.picture(), key.name()))
            }
            Self::Controller => bindings.button(function).map(|button| {
                // The last name is the Xbox pad's.
                let name = PAD_NAMES.iter().rfind(|(_, b)| *b == button);
                let name = name.map_or(String::new(), |(name, _)| name.to_uppercase());
                Value::Button(pad_picture(button).unwrap_or(0), name)
            }),
        };
        value.unwrap_or(Value::None)
    }

    fn clear(self, function: Function, bindings: &mut Bindings) {
        match self {
            Self::Keyboard => bindings.clear_keys(function),
            Self::Controller => bindings.clear_button(function),
        }
    }

    /// Whether the player can bind something to this in the options.
    fn takes(self, input: Input) -> bool {
        match input {
            Input::Key(key) => self == Self::Keyboard && key.can_be_bound(),
            // It opens the menu.
            Input::Pad(button) => self == Self::Controller && button != pad::START,
        }
    }
}

/// The window over the list of controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Window {
    /// Waits for what the selected function goes on. `refused` says that the
    /// last key can't be used.
    Press { refused: bool },
    /// Something else is on this already.
    Reassign(Input, Answer),
    /// Whether to set the page back.
    Reset(Answer),
}

/// The open options.
#[derive(Debug, Clone)]
pub struct OptionsMenu {
    page: Page,
    /// The selected page while another than the first is open.
    came_from: usize,
    /// The arrow beside a value that was pushed last.
    pushed: Option<Pushed>,
    selected: usize,
    first: usize,
    /// Whose controls are listed.
    device: Device,
    window: Option<Window>,
    /// The address while it is typed.
    typed: Option<String>,
    /// It could not be used, until the next press.
    is_refused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Open,
    /// Back to the pause menu.
    Closed,
}

impl OptionsMenu {
    pub fn new() -> Self {
        Self {
            page: Page::Pages,
            came_from: 0,
            pushed: None,
            selected: 0,
            first: 0,
            device: Device::Keyboard,
            window: None,
            typed: None,
            is_refused: false,
        }
    }

    /// The settings of training mode, which are a page of their own.
    pub fn training() -> Self {
        Self {
            page: Page::Training,
            ..Self::new()
        }
    }

    pub fn is_training(&self) -> bool {
        self.page == Page::Training
    }

    fn lines(&self) -> &'static [Line] {
        match self.page {
            Page::Camera => &CAMERA,
            // The browser build has no replays, so it goes without the last row.
            Page::Game => &GAME[..GAME.len() - usize::from(cfg!(target_arch = "wasm32"))],
            // A browser decides about the window, and always waits for the monitor.
            Page::Graphics => &GRAPHICS[if cfg!(target_arch = "wasm32") { 2 } else { 0 }..],
            Page::Online => &ONLINE,
            Page::Training => &TRAINING,
            _ => &[],
        }
    }

    fn rows(&self, settings: &Settings) -> Vec<Row> {
        let row = |label: &str, value| Row {
            label: label.to_owned(),
            icon: None,
            value,
            is_on: true,
        };
        match self.page {
            Page::Pages => (pages().iter())
                .map(|(_, label, _)| row(label, Value::None))
                .collect(),
            Page::Controls => {
                let device = row("", Value::Choice(self.device.name().into()));
                let value = |c: &Control| self.device.value(c.function, &settings.bindings);
                let controls = self.device.controls().iter();
                let controls = controls.map(|c| row(c.label, value(c)));
                [device].into_iter().chain(controls).collect()
            }
            Page::Camera | Page::Game | Page::Graphics | Page::Online | Page::Training => {
                // The rows only know how to reach what they change.
                let mut settings = settings.clone();
                let mut line_row = |line: &Line| {
                    let value = match line.setting {
                        Setting::Switch(of, names) => {
                            Value::Choice(names[usize::from(*of(&mut settings))].into())
                        }
                        Setting::Flick(of) => Value::Choice(flick_label(*of(&mut settings)).into()),
                        Setting::Choice(names, of, _) => Value::Choice(names[of(&settings)].into()),
                        Setting::Level(of, _, most) => Value::Bar(*of(&mut settings), most),
                        Setting::Server => Value::Text(
                            self.typed_in(line)
                                .unwrap_or_else(|| settings.server.clone()),
                        ),
                        Setting::Name => Value::Text(
                            self.typed_in(line)
                                .unwrap_or_else(|| settings.player_name.clone()),
                        ),
                    };
                    row(line.label, value)
                };
                self.lines().iter().map(&mut line_row).collect()
            }
        }
    }

    fn description(&self) -> &'static str {
        match self.page {
            _ if self.is_refused => BAD_SERVER,
            _ if self.typed.is_some() => self.typed_of().hint(),
            Page::Pages => PAGES[self.selected].2,
            Page::Controls => match self.control() {
                Some(control) => control.description,
                None => "Switch device type.",
            },
            Page::Camera | Page::Game | Page::Graphics | Page::Online | Page::Training => {
                self.lines()[self.selected].description
            }
        }
    }

    /// The selected one in the list of controls.
    fn control(&self) -> Option<&'static Control> {
        let row = self.selected.checked_sub(1)?;
        match self.page {
            Page::Controls => self.device.controls().get(row),
            _ => None,
        }
    }

    fn dialog(&self) -> Option<Dialog> {
        let (text, answer) = match self.window? {
            Window::Press { refused: true } => {
                ("That key can't be assigned.\nPress another key.", None)
            }
            Window::Press { .. } => match self.device {
                Device::Keyboard => ("Press key you want to assign to this action.", None),
                Device::Controller => ("Press button you want to assign to this action.", None),
            },
            Window::Reassign(Input::Key(_), answer) => (
                "Selected key is already assigned to another action.\n\
                 Do you want to reassign the key?",
                Some(answer),
            ),
            Window::Reassign(Input::Pad(_), answer) => (
                "Selected button is already assigned to another action.\n\
                 Do you want to reassign the button?",
                Some(answer),
            ),
            Window::Reset(answer) => ("Would you like to reset to default settings?", Some(answer)),
        };
        Some(Dialog {
            text,
            answer,
            is_waiting: answer.is_none(),
        })
    }

    fn hints(&self) -> Vec<Hint> {
        match self.window {
            None if self.typed.is_some() => vec![Hint::Confirm],
            None => self.page.hints(),
            // The buttons themselves are what it waits for.
            Some(Window::Press { .. }) if self.device == Device::Controller => {
                vec![Hint::Cancel]
            }
            Some(Window::Press { .. }) => vec![Hint::Return],
            Some(_) => vec![Hint::Confirm, Hint::Return],
        }
    }

    /// Whether keys write an address.
    pub fn is_typing(&self) -> bool {
        self.typed.is_some()
    }

    /// A key went down while an address is typed. Returns the press if it is
    /// one.
    pub fn type_key(&mut self, code: KeyCode, repeat: bool, text: Option<&str>) -> Option<Press> {
        self.is_refused = false;
        let of = self.typed_of();
        address::press_key(self.typed.as_mut()?, of, code, repeat, text)
    }

    /// What is typed into the selected row.
    fn typed_of(&self) -> Of {
        match self.lines().get(self.selected).map(|line| line.setting) {
            Some(Setting::Name) => Of::Name,
            _ => Of::Server,
        }
    }

    /// What has been typed into this row so far.
    fn typed_in(&self, line: &Line) -> Option<String> {
        let selected = self.lines().get(self.selected)?;
        let typed = self.typed.as_ref()?;
        (selected.label == line.label).then(|| format!("{typed}_"))
    }

    /// Takes the typed address over. Nothing at all means the default. Leaves
    /// the setting alone and returns false if it is no address.
    fn take_typed(&mut self, settings: &mut Settings) -> bool {
        let of = self.typed_of();
        let typed = self.typed.take().unwrap_or_default();
        if of == Of::Name {
            settings.player_name = match typed.trim() {
                "" => DEFAULT_NAME.to_owned(),
                name => name.to_owned(),
            };
        } else if typed.is_empty() {
            settings.server = DEFAULT_SERVER.to_owned();
        } else if server_address(&typed).is_some() {
            settings.server = typed;
        } else {
            return false;
        }
        true
    }

    /// A press while an address is typed.
    fn press_typing(&mut self, press: Press, settings: &mut Settings) -> Option<MenuSound> {
        let of = self.typed_of();
        let typed = self.typed.as_mut()?;
        if !address::press(typed, of, press) {
            return None;
        }
        let kept = typed.clone();
        if !self.take_typed(settings) && press == Press::Confirm {
            // To correct it. Back gives it up.
            self.typed = Some(kept);
            self.is_refused = true;
            return None;
        }
        Some(MenuSound::Confirm)
    }

    /// Whether the next key or button is for the selected function, and which
    /// device's.
    pub fn waits_for_key(&self) -> bool {
        self.is_waiting(Device::Keyboard)
    }

    pub fn waits_for_button(&self) -> bool {
        self.is_waiting(Device::Controller)
    }

    fn is_waiting(&self, device: Device) -> bool {
        matches!(self.window, Some(Window::Press { .. })) && self.device == device
    }

    /// This went down while the menu waits for it.
    pub fn take(&mut self, input: Input, settings: &mut Settings) -> Option<MenuSound> {
        let function = self.control()?.function;
        if !self.device.takes(input) {
            self.window = Some(Window::Press { refused: true });
            return Some(MenuSound::Open);
        }
        if settings.bindings.is_taken(input, function) {
            self.window = Some(Window::Reassign(input, Answer::Yes));
            return Some(MenuSound::Open);
        }
        settings.bindings.bind(input, function);
        self.window = None;
        None
    }

    /// Closes the window without a change.
    pub fn cancel(&mut self) -> MenuSound {
        self.window = None;
        MenuSound::Cancel
    }

    /// A press in the window with a question.
    fn answer(&mut self, press: Press, settings: &mut Settings) -> Option<MenuSound> {
        let (Window::Reassign(_, answer) | Window::Reset(answer)) = self.window.as_mut()? else {
            return (press == Press::Back).then(|| self.cancel());
        };
        let wanted = match press {
            Press::Left => Answer::Yes,
            Press::Right => Answer::No,
            Press::Back => return Some(self.cancel()),
            Press::Confirm if *answer == Answer::No => return Some(self.cancel()),
            Press::Confirm => {
                match self.window.take()? {
                    Window::Reassign(input, _) => {
                        settings.bindings.bind(input, self.control()?.function);
                    }
                    _ => self.reset(settings),
                }
                return Some(MenuSound::Confirm);
            }
            _ => return None,
        };
        (std::mem::replace(answer, wanted) != wanted).then_some(MenuSound::Move)
    }

    /// Sets the page back to the defaults.
    fn reset(&self, settings: &mut Settings) {
        let default = Settings::default();
        if self.page == Page::Controls {
            match self.device {
                Device::Keyboard => settings.bindings.keys = default.bindings.keys,
                Device::Controller => settings.bindings.buttons = default.bindings.buttons,
            }
            return;
        }
        for line in self.lines() {
            match line.setting {
                Setting::Switch(of, _) => *of(settings) = *of(&mut default.clone()),
                Setting::Flick(of) => *of(settings) = *of(&mut default.clone()),
                Setting::Choice(_, of, set) => set(settings, of(&default)),
                Setting::Level(of, ..) => *of(settings) = *of(&mut default.clone()),
                Setting::Server => settings.server.clone_from(&default.server),
                Setting::Name => settings.player_name.clone_from(&default.player_name),
            }
        }
    }

    /// What to draw.
    pub fn view(&self, settings: &Settings) -> Options {
        Options {
            kind: self.page.kind(),
            title: None,
            emblem: None,
            subtitle: self.page.subtitle().into(),
            tab: None,
            rows: self.rows(settings),
            selected: self.selected,
            first: self.first,
            description: self.description().into(),
            hints: self.hints(),
            pushed: self.pushed,
            dialog: self.dialog(),
            chart: None,
            palette: None,
            search: None,
            demonstration: None,
            soul: None,
            teams: None,
            quests: None,
            online: None,
        }
    }

    /// Says what becomes of the menu, and what the press sounds like.
    pub fn press(&mut self, press: Press, settings: &mut Settings) -> (Outcome, Option<MenuSound>) {
        if self.window.is_some() {
            return (Outcome::Open, self.answer(press, settings));
        }
        self.is_refused = false;
        if self.typed.is_some() {
            return (Outcome::Open, self.press_typing(press, settings));
        }
        let sound = match press {
            Press::Up => self.step(-1, settings),
            Press::Down => self.step(1, settings),
            Press::Left => self.change(-1, settings),
            Press::Right => self.change(1, settings),
            Press::Confirm => self.confirm(settings),
            Press::Back if matches!(self.page, Page::Pages | Page::Training) => {
                return (Outcome::Closed, Some(MenuSound::Cancel));
            }
            Press::Back => {
                self.page = Page::Pages;
                (self.selected, self.first) = (self.came_from, 0);
                self.pushed = None;
                Some(MenuSound::Cancel)
            }
            Press::Default if self.page == Page::Controls => {
                self.window = Some(Window::Reset(Answer::Yes));
                Some(MenuSound::Open)
            }
            Press::Default if self.page.hints().contains(&Hint::Default) => {
                self.reset(settings);
                Some(MenuSound::Confirm)
            }
            Press::Clear => self.control().and_then(|control| {
                let before = settings.bindings.clone();
                self.device.clear(control.function, &mut settings.bindings);
                (settings.bindings != before).then_some(MenuSound::Confirm)
            }),
            Press::Default => None,
        };
        (Outcome::Open, sound)
    }

    /// The mouse is over this.
    pub fn hover(&mut self, target: Target) -> Option<MenuSound> {
        if self.typed.is_some() {
            return None;
        }
        let before = self.selected;
        self.selected = match (target, &mut self.window) {
            (Target::Answer(new), Some(Window::Reassign(_, answer) | Window::Reset(answer))) => {
                let old = std::mem::replace(answer, new);
                return (old != new).then_some(MenuSound::Move);
            }
            (
                Target::Row(row) | Target::Before(row) | Target::After(row) | Target::Parts(row, _),
                None,
            ) => row,
            // The rest is not on these pages.
            _ => return None,
        };
        (self.selected != before).then_some(MenuSound::Move)
    }

    /// The left mouse button went down on this.
    pub fn click(&mut self, target: Target, settings: &mut Settings) -> Option<MenuSound> {
        if self.typed.is_some() {
            if target == Target::Row(self.selected) {
                return None;
            }
            self.take_typed(settings);
        }
        self.hover(target);
        if self.window.is_some() && !matches!(target, Target::Answer(_)) {
            return None;
        }
        match target {
            Target::Answer(_) => self.answer(Press::Confirm, settings),
            Target::Row(_) => self.confirm(settings),
            Target::Before(_) => self.change(-1, settings),
            Target::After(_) => self.change(1, settings),
            Target::Parts(row, parts) => {
                let Setting::Level(of, least, _) = self.lines().get(row)?.setting else {
                    return None;
                };
                let before = std::mem::replace(of(settings), parts.max(least));
                (*of(settings) != before).then_some(MenuSound::Move)
            }
            _ => None,
        }
    }

    /// The mouse wheel turned: moves the list by this many rows.
    pub fn scroll(&mut self, by: i32, settings: &Settings) {
        if self.window.is_some() {
            return;
        }
        let count = self.rows(settings).len();
        let last = self.page.kind().last_first(count);
        let first = self.first.saturating_add_signed(by as isize).min(last);
        // The selected row stays at its place on the screen.
        let above = usize::from(self.page == Page::Controls);
        if self.selected >= above {
            self.selected = self.selected + first - self.first;
        }
        self.first = first;
    }

    /// Moves the selection, around the ends.
    fn step(&mut self, by: i32, settings: &Settings) -> Option<MenuSound> {
        let count = self.rows(settings).len();
        let next = self.selected as i32 + by;
        self.selected = next.rem_euclid(count as i32) as usize;
        self.first = (self.page.kind()).first_shown(self.first, self.selected, count);
        Some(MenuSound::Move)
    }

    /// Changes the value of the selected row.
    fn change(&mut self, by: i32, settings: &mut Settings) -> Option<MenuSound> {
        if self.page == Page::Controls {
            if self.selected > 0 {
                return None;
            }
            self.device = self.device.other();
            self.first = 0;
        } else {
            match self.lines().get(self.selected)?.setting {
                Setting::Switch(of, _) => {
                    let value = of(settings);
                    *value = !*value;
                }
                Setting::Flick(of) => {
                    let value = of(settings);
                    let all = FlickAssist::ALL;
                    let at = all.iter().position(|a| a == value).unwrap_or(0) as i32;
                    *value = all[(at + by).rem_euclid(all.len() as i32) as usize];
                }
                Setting::Choice(names, of, set) => {
                    let next = (of(settings) as i32 + by).rem_euclid(names.len() as i32);
                    set(settings, next as usize);
                }
                Setting::Level(of, least, most) => {
                    let value = of(settings);
                    let before = *value;
                    *value = value.saturating_add_signed(by as i8).clamp(least, most);
                    // A bar has no arrows to push.
                    return (*value != before).then_some(MenuSound::Move);
                }
                Setting::Server | Setting::Name => return None,
            }
        }
        self.pushed = Some(Pushed {
            row: self.selected,
            is_after: by > 0,
            count: self.pushed.map_or(0, |last| last.count.wrapping_add(1)),
        });
        Some(match self.page {
            Page::Training => MenuSound::Page,
            _ => MenuSound::Move,
        })
    }

    fn confirm(&mut self, settings: &mut Settings) -> Option<MenuSound> {
        match self.page {
            Page::Pages => {
                self.came_from = self.selected;
                self.page = PAGES[self.selected].0;
                (self.selected, self.first) = (0, 0);
            }
            Page::Controls if self.selected > 0 => {
                self.window = Some(Window::Press { refused: false });
                return Some(MenuSound::Open);
            }
            Page::Controls => return self.change(1, settings),
            Page::Camera | Page::Game | Page::Graphics | Page::Online | Page::Training => {
                return match self.lines().get(self.selected)?.setting {
                    Setting::Switch(..) | Setting::Flick(_) | Setting::Choice(..) => {
                        self.change(1, settings)
                    }
                    Setting::Level(..) => None,
                    Setting::Server => {
                        self.typed = Some(settings.server.clone());
                        Some(MenuSound::Confirm)
                    }
                    Setting::Name => {
                        // Whoever has none yet begins with an empty line.
                        let name = settings.player_name.clone();
                        self.typed = Some(if name == DEFAULT_NAME {
                            String::new()
                        } else {
                            name
                        });
                        Some(MenuSound::Confirm)
                    }
                };
            }
        }
        Some(MenuSound::Confirm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::controls::Key;

    fn open(page: Page) -> (OptionsMenu, Settings) {
        let mut menu = OptionsMenu::new();
        let mut settings = Settings::default();
        let index = PAGES.iter().position(|(p, ..)| *p == page).unwrap();
        for _ in 0..index {
            menu.press(Press::Down, &mut settings);
        }
        menu.press(Press::Confirm, &mut settings);
        assert_eq!(menu.page, page);
        (menu, settings)
    }

    #[test]
    fn the_graphics_page_changes_and_resets() {
        let (mut menu, mut settings) = open(Page::Graphics);
        let value = |menu: &OptionsMenu, settings: &Settings| {
            menu.view(settings).rows[menu.selected].value.clone()
        };
        let mut seen = Vec::new();
        for _ in 0..GRAPHICS.len() {
            menu.press(Press::Right, &mut settings);
            seen.push(value(&menu, &settings));
            menu.press(Press::Down, &mut settings);
        }
        let expected = [
            "Borderless Fullscreen",
            "OFF",
            "SMAA",
            "OFF",
            "MEDIUM",
            "HIGH",
            "OFF",
            "OFF",
        ];
        assert_eq!(seen, expected.map(|name| Value::Choice(name.into())));
        let changes = settings.changes_since(&Settings::default());
        assert_eq!(changes.len(), GRAPHICS.len());
        menu.press(Press::Default, &mut settings);
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn every_page_opens_and_goes_back_to_its_row() {
        for (index, (page, ..)) in PAGES.into_iter().enumerate() {
            let (mut menu, mut settings) = open(page);
            let view = menu.view(&settings);
            for selected in 0..view.rows.len() {
                menu.selected = selected;
                assert!(!menu.view(&settings).description.is_empty());
            }
            assert_eq!(menu.press(Press::Back, &mut settings).0, Outcome::Open);
            assert_eq!((menu.page, menu.selected), (Page::Pages, index));
            assert_eq!(menu.press(Press::Back, &mut settings).0, Outcome::Closed);
        }
    }

    #[test]
    fn the_camera_can_be_changed_and_reset() {
        let (mut menu, mut settings) = open(Page::Camera);
        menu.press(Press::Right, &mut settings);
        assert!(settings.camera.invert_y && !settings.camera.invert_x);
        menu.press(Press::Down, &mut settings);
        menu.press(Press::Left, &mut settings);
        assert!(settings.camera.invert_x);
        menu.press(Press::Down, &mut settings);
        for _ in 0..12 {
            menu.press(Press::Left, &mut settings);
        }
        assert_eq!(settings.camera.speed, 1);
        menu.click(Target::Parts(2, 0), &mut settings);
        assert_eq!(settings.camera.speed, 1);
        menu.click(Target::Parts(2, 8), &mut settings);
        assert_eq!(settings.camera.speed, 8);
        menu.press(Press::Default, &mut settings);
        assert_eq!(settings.camera, CameraOptions::default());
    }

    #[test]
    fn volumes_go_from_silent_to_full() {
        let (mut menu, mut settings) = open(Page::Game);
        for _ in 0..4 {
            menu.press(Press::Left, &mut settings);
        }
        let all = Volumes {
            all: 0.5,
            ..Volumes::default()
        };
        let volumes = settings.volumes(all);
        assert_eq!(
            (volumes.all, volumes.music, volumes.effects),
            (0.5, 0.1, 0.5)
        );
        assert_eq!(Settings::new(&ControlSettings::default(), volumes).music, 1);
        menu.press(Press::Left, &mut settings);
        menu.press(Press::Left, &mut settings);
        assert_eq!(settings.volumes(all).music, 0.0);
        for _ in 0..12 {
            menu.press(Press::Right, &mut settings);
        }
        assert_eq!(settings.volumes(all).music, 1.0);
        menu.press(Press::Default, &mut settings);
        assert_eq!(settings.volumes(all).music, 0.5);
    }

    #[test]
    fn the_flick_goes_round_its_three_kinds() {
        let (mut menu, mut settings) = open(Page::Game);
        for _ in 0..4 {
            menu.press(Press::Down, &mut settings);
        }
        let mut seen = Vec::new();
        for press in [Press::Right, Press::Confirm, Press::Right, Press::Left] {
            menu.press(press, &mut settings);
            seen.push(settings.flick_assist);
        }
        use FlickAssist::{Lenient, Off, Original};
        assert_eq!(seen, [Lenient, Off, Original, Off]);
        assert_eq!(
            menu.view(&settings).rows[4].value,
            Value::Choice("OFF".into())
        );
        menu.press(Press::Default, &mut settings);
        assert_eq!(settings.flick_assist, Original);
    }

    #[test]
    fn switches_are_off_until_switched_on() {
        type IsOn = fn(&Settings) -> bool;
        let switches: [(usize, IsOn); 2] = [(5, |s| s.exact_hud), (7, |s| s.record_replays)];
        for (row, is_on) in switches {
            let (mut menu, mut settings) = open(Page::Game);
            for _ in 0..row {
                menu.press(Press::Down, &mut settings);
            }
            let value = |menu: &OptionsMenu, s: &Settings| menu.view(s).rows[row].value.clone();
            assert_eq!(value(&menu, &settings), Value::Choice("OFF".into()));
            menu.press(Press::Right, &mut settings);
            assert_eq!(value(&menu, &settings), Value::Choice("ON".into()));
            assert!(is_on(&settings));
            menu.press(Press::Default, &mut settings);
            assert!(!is_on(&settings));
        }
    }

    #[test]
    fn the_gamepad_vibrates_until_switched_off() {
        let (mut menu, mut settings) = open(Page::Game);
        for _ in 0..3 {
            menu.press(Press::Down, &mut settings);
        }
        let row = |menu: &OptionsMenu, s: &Settings| menu.view(s).rows[3].value.clone();
        assert_eq!(row(&menu, &settings), Value::Choice("ON".into()));
        menu.press(Press::Right, &mut settings);
        assert_eq!(row(&menu, &settings), Value::Choice("OFF".into()));
        assert!(!settings.vibration);
        menu.press(Press::Default, &mut settings);
        assert!(settings.vibration);
    }

    fn type_all(menu: &mut OptionsMenu, text: &str) {
        for c in text.chars() {
            let press = menu.type_key(KeyCode::KeyW, false, Some(&c.to_string()));
            assert_eq!(press, None);
        }
    }

    /// As the pause menu does it.
    fn end(menu: &mut OptionsMenu, code: KeyCode, settings: &mut Settings) -> Option<MenuSound> {
        let press = menu.type_key(code, false, None).unwrap();
        menu.press(press, settings).1
    }

    #[test]
    fn the_server_can_be_typed_and_reset() {
        let (mut menu, mut settings) = open(Page::Online);
        menu.press(Press::Down, &mut settings);
        menu.press(Press::Confirm, &mut settings);
        for _ in 0..DEFAULT_SERVER.len() {
            menu.type_key(KeyCode::Backspace, false, None);
        }
        type_all(&mut menu, "my-server.org");
        let shown =
            |menu: &OptionsMenu, settings: &Settings| menu.view(settings).rows[1].value.clone();
        assert_eq!(
            shown(&menu, &settings),
            Value::Text("my-server.org_".into())
        );
        // It counts, and is saved, once it is complete.
        assert_eq!(settings, Settings::default());
        let sound = end(&mut menu, KeyCode::Enter, &mut settings);
        assert_eq!(sound, Some(MenuSound::Confirm));
        assert!(!menu.is_typing());
        assert_eq!(shown(&menu, &settings), Value::Text("my-server.org".into()));
        assert_eq!(
            settings.changes_since(&Settings::default()),
            [(SERVER.to_owned(), "my-server.org".to_owned())]
        );
        menu.press(Press::Default, &mut settings);
        assert_eq!(settings, Settings::default());

        // Nothing at all means the default too.
        settings.server = "x".to_owned();
        menu.press(Press::Confirm, &mut settings);
        menu.type_key(KeyCode::Backspace, false, None);
        end(&mut menu, KeyCode::Escape, &mut settings);
        assert_eq!(settings, Settings::default());
        assert_eq!(menu.page, Page::Online);
    }

    #[test]
    fn a_player_can_have_a_name() {
        let (mut menu, mut settings) = open(Page::Online);
        let shown = |menu: &OptionsMenu, settings: &Settings| {
            let rows = menu.view(settings).rows;
            rows.into_iter().map(|row| row.value).collect::<Vec<_>>()
        };
        let server = Value::Text(DEFAULT_SERVER.to_owned());
        menu.press(Press::Confirm, &mut settings);
        type_all(&mut menu, "Zo\u{eb} 2");
        assert_eq!(menu.view(&settings).description, address::TYPING_NAME);
        let typed = Value::Text("Zo\u{eb} 2_".into());
        assert_eq!(shown(&menu, &settings), [typed, server.clone()]);
        end(&mut menu, KeyCode::Enter, &mut settings);
        let name = Value::Text("Zo\u{eb} 2".into());
        assert_eq!(shown(&menu, &settings), [name, server]);
        let changed = (PLAYER_NAME.to_owned(), "Zo\u{eb} 2".to_owned());
        assert_eq!(settings.changes_since(&Settings::default()), [changed]);
        // Only spaces are no name.
        menu.press(Press::Confirm, &mut settings);
        for _ in 0..5 {
            menu.type_key(KeyCode::Backspace, false, None);
        }
        type_all(&mut menu, "  ");
        end(&mut menu, KeyCode::Escape, &mut settings);
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn a_bad_server_is_explained_and_not_taken() {
        let (mut menu, mut settings) = open(Page::Online);
        menu.press(Press::Down, &mut settings);
        menu.click(Target::Row(1), &mut settings);
        type_all(&mut menu, "0");
        assert_eq!(menu.view(&settings).description, address::TYPING);
        assert_eq!(end(&mut menu, KeyCode::Enter, &mut settings), None);
        assert!(menu.is_typing());
        assert_eq!(menu.view(&settings).description, BAD_SERVER);
        type_all(&mut menu, "0");
        assert_eq!(menu.view(&settings).description, address::TYPING);
        end(&mut menu, KeyCode::Escape, &mut settings);
        assert!(!menu.is_typing());
        assert_eq!(settings, Settings::default());
    }

    #[test]
    fn long_lists_scroll() {
        let (mut menu, mut settings) = open(Page::Controls);
        let last = KEYBOARD.len();
        menu.press(Press::Up, &mut settings);
        assert_eq!((menu.first, menu.selected), (last - 10, last));

        menu.scroll(-100, &settings);
        assert_eq!((menu.first, menu.selected), (0, 10));
        menu.scroll(3, &settings);
        assert_eq!((menu.first, menu.selected), (3, 13));
        // Not behind a window.
        menu.press(Press::Confirm, &mut settings);
        menu.scroll(-3, &settings);
        assert_eq!((menu.first, menu.selected), (3, 13));
    }

    #[test]
    fn controls_show_what_the_buttons_are() {
        let (mut menu, settings) = open(Page::Controls);
        let value = |menu: &OptionsMenu, row: usize| menu.view(&settings).rows[row].value.clone();
        assert_eq!(value(&menu, 0), Value::Choice("Keyboard".into()));
        assert_eq!(value(&menu, 1), Value::Button(1, "Left mouse".into()));
        assert_eq!(value(&menu, 3), Value::Button(81, "Q".into()));
        assert_eq!(value(&menu, 6), Value::Button(160, "ShiftLeft".into()));
        let mut later = settings.clone();
        menu.press(Press::Right, &mut later);
        assert_eq!(value(&menu, 0), Value::Choice("Controller".into()));
        assert_eq!(value(&menu, 1), Value::Button(402, "X".into()));
        assert_eq!(value(&menu, 6), Value::Button(410, "LT".into()));
    }

    #[test]
    fn by_default_only_stamina_breaks_are_free() {
        for device in [Device::Keyboard, Device::Controller] {
            for control in device.controls() {
                let value = device.value(control.function, &Bindings::default());
                match value {
                    Value::Button(picture, _) => assert_ne!(picture, 0, "{}", control.label),
                    _ if control.function == Function::StaminaBreakModifier => {}
                    _ => {
                        assert_eq!(device, Device::Controller);
                        assert!(control.label.ends_with("Stamina Break"));
                    }
                }
            }
        }
    }

    fn key(code: KeyCode) -> Input {
        Input::Key(Key::Board(code))
    }

    /// The controls with the row of the jump selected.
    fn at_jump(device: Device) -> (OptionsMenu, Settings) {
        let (mut menu, settings) = open(Page::Controls);
        menu.device = device;
        let controls = device.controls().iter();
        let row = controls
            .map(|c| c.function)
            .position(|f| f == Function::Jump);
        menu.selected = row.unwrap() + 1;
        (menu, settings)
    }

    #[test]
    fn a_free_key_is_taken_at_once() {
        let (mut menu, mut settings) = at_jump(Device::Keyboard);
        assert!(!menu.waits_for_key());
        menu.press(Press::Confirm, &mut settings);
        assert!(menu.waits_for_key() && !menu.waits_for_button());
        // What moves the fighter stays.
        menu.take(key(KeyCode::KeyW), &mut settings);
        assert!(menu.waits_for_key());
        assert_eq!(settings, Settings::default());
        menu.take(key(KeyCode::KeyG), &mut settings);
        assert_eq!(menu.window, None);
        let jump = settings.bindings.key(Function::Jump);
        assert_eq!(jump, Some(Key::Board(KeyCode::KeyG)));
        assert_eq!(
            settings.changes_since(&Settings::default()),
            [("jump_key".to_owned(), "KeyG".to_owned())]
        );
        // The same key again is no question.
        menu.press(Press::Confirm, &mut settings);
        menu.take(key(KeyCode::KeyG), &mut settings);
        assert_eq!(menu.window, None);
    }

    #[test]
    fn a_taken_button_asks_first() {
        for (answer, is_moved) in [
            (vec![Press::Confirm], true),
            (vec![Press::Right, Press::Confirm], false),
            (vec![Press::Right, Press::Left, Press::Confirm], true),
            (vec![Press::Back], false),
        ] {
            let (mut menu, mut settings) = at_jump(Device::Controller);
            menu.press(Press::Confirm, &mut settings);
            assert!(menu.waits_for_button());
            menu.take(Input::Pad(pad::LT), &mut settings);
            assert_eq!(settings, Settings::default());
            for press in answer {
                assert!(menu.dialog().unwrap().answer.is_some());
                assert_eq!(menu.press(press, &mut settings).0, Outcome::Open);
            }
            assert_eq!((menu.window, menu.page), (None, Page::Controls));
            let on = |function| settings.bindings.button(function);
            let expected = match is_moved {
                true => (Some(pad::LT), None),
                false => (Some(pad::SOUTH), Some(pad::LT)),
            };
            assert_eq!((on(Function::Jump), on(Function::BoostStep)), expected);
        }
    }

    #[test]
    fn a_button_is_cleared_and_the_defaults_come_back() {
        let (mut menu, mut settings) = at_jump(Device::Controller);
        let (_, sound) = menu.press(Press::Clear, &mut settings);
        assert_eq!(sound, Some(MenuSound::Confirm));
        assert_eq!(settings.bindings.button(Function::Jump), None);
        assert_eq!(menu.view(&settings).rows[menu.selected].value, Value::None);
        assert_eq!(settings.bindings.keys, Bindings::default().keys);
        // Nothing is left to clear.
        assert_eq!(menu.press(Press::Clear, &mut settings).1, None);

        menu.press(Press::Default, &mut settings);
        menu.click(Target::Row(2), &mut settings);
        menu.click(Target::Answer(Answer::No), &mut settings);
        assert_eq!(settings.bindings.button(Function::Jump), None);
        menu.press(Press::Default, &mut settings);
        menu.click(Target::Answer(Answer::Yes), &mut settings);
        assert_eq!(settings, Settings::default());
        // The row with the device has nothing to clear.
        menu.selected = 0;
        assert_eq!(menu.press(Press::Clear, &mut settings).1, None);
    }
}

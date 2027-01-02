//! The options that a player changed in the menu, kept between runs: a text
//! file on native, a localStorage entry on the web. They come after
//! `controls.cfg`, which only the player writes, and before the environment.
//!
//! Only what was changed is in there. The rest keeps following `controls.cfg`
//! and the engine's own defaults. Every failure is logged and ignored.

use toki_audio::mixer::Volumes;
use toki_render::graphics::Graphics;
use toki_render::post::{AntiAliasing, GlareLevel};
use toki_render::shadow::ShadowQuality;

use crate::controls::ControlSettings;

const HEADER: &str = "# Written by the options menu of toki-toki-engine.\n";

/// The name of the matchmaking server's address.
pub const SERVER: &str = "matchmaking_server";
/// What other players see.
pub const PLAYER_NAME: &str = "player_name";
/// Whether the bars of the battle HUD have numbers.
pub const EXACT_HUD: &str = "exact_hud_values";
/// Whether hair and cloth swing.
pub const PHYSICS: &str = "physics_effects";
/// Whether matches are recorded.
pub const RECORD_REPLAYS: &str = "record_replays";
/// Whether the gamepad shakes.
pub const VIBRATION: &str = "vibration";
/// `windowed` or `borderless`.
pub const DISPLAY_MODE: &str = "display_mode";
pub const VSYNC: &str = "vsync";
/// See [`anti_aliasing_name`].
pub const ANTI_ALIASING: &str = "anti_aliasing";
/// `yes` or `no`, from when there was nothing else. Only read.
const OLD_FXAA: &str = "fxaa";
pub const HDR_FILTER: &str = "hdr_filter";
/// See [`shadow_name`].
pub const SHADOW_QUALITY: &str = "shadow_quality";
/// See [`glare_name`].
pub const GLARE_LEVEL: &str = "glare_level";
/// Whether stages have snow, embers and the like.
pub const PARTICLES: &str = "massive_particles";
pub const ENHANCED_GRAPHICS: &str = "enhanced_graphics";

pub fn anti_aliasing_name(kind: AntiAliasing) -> &'static str {
    match kind {
        AntiAliasing::Off => "off",
        AntiAliasing::Fxaa => "fxaa",
        AntiAliasing::Smaa => "smaa",
    }
}

pub fn shadow_name(quality: ShadowQuality) -> &'static str {
    match quality {
        ShadowQuality::Off => "off",
        ShadowQuality::Low => "low",
        ShadowQuality::Medium => "medium",
        ShadowQuality::High => "high",
    }
}

pub fn glare_name(level: GlareLevel) -> &'static str {
    match level {
        GlareLevel::Off => "off",
        GlareLevel::Low => "low",
        GlareLevel::High => "high",
    }
}

/// The lines `name = value`, in the order they were first saved. Names that
/// this version does not know stay, for a newer one that does.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SavedSettings(Vec<(String, String)>);

impl SavedSettings {
    pub fn parse(text: &str) -> Self {
        let mut saved = Self::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("");
            if let Some((name, value)) = line.split_once('=') {
                saved.set(name.trim(), value.trim());
            }
        }
        saved
    }

    fn set(&mut self, name: &str, value: &str) {
        match self.0.iter_mut().find(|(n, _)| n == name) {
            Some((_, old)) => *old = value.to_owned(),
            None => self.0.push((name.to_owned(), value.to_owned())),
        }
    }

    fn to_text(&self) -> String {
        let lines = self
            .0
            .iter()
            .map(|(name, value)| format!("{name} = {value}\n"));
        HEADER.to_owned() + &lines.collect::<String>()
    }

    /// The matchmaking server.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn server(&self) -> Option<&str> {
        self.text(SERVER)
    }

    /// The player's own name.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn player_name(&self) -> Option<&str> {
        self.text(PLAYER_NAME).filter(|name| !name.is_empty())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn text(&self, name: &str) -> Option<&str> {
        let (_, value) = self.0.iter().find(|(n, _)| n == name)?;
        Some(value)
    }

    pub fn exact_hud(&self) -> bool {
        self.is_on(EXACT_HUD)
    }

    /// On unless it was switched off.
    pub fn physics(&self) -> bool {
        !self.has(PHYSICS, "no")
    }

    pub fn record_replays(&self) -> bool {
        self.is_on(RECORD_REPLAYS)
    }

    /// On unless it was switched off.
    pub fn vibration(&self) -> bool {
        !self.has(VIBRATION, "no")
    }

    /// Whether the window covers the screen.
    pub fn fullscreen(&self) -> bool {
        self.has(DISPLAY_MODE, "borderless")
    }

    /// The default stands for what is missing or wrong.
    pub fn graphics(&self) -> Graphics {
        let was_off = self.has(OLD_FXAA, "no");
        let shadows = ShadowQuality::ALL.into_iter();
        let glares = GlareLevel::ALL.into_iter();
        Graphics {
            vsync: !self.has(VSYNC, "no"),
            anti_aliasing: (AntiAliasing::ALL.into_iter())
                .find(|kind| self.has(ANTI_ALIASING, anti_aliasing_name(*kind)))
                .or(was_off.then_some(AntiAliasing::Off))
                .unwrap_or_default(),
            shadows: (shadows.rev())
                .find(|q| self.has(SHADOW_QUALITY, shadow_name(*q)))
                .unwrap_or_default(),
            glare: (glares.rev())
                .find(|g| self.has(GLARE_LEVEL, glare_name(*g)))
                .unwrap_or_default(),
            particles: !self.has(PARTICLES, "no"),
            hdr_filter: !self.has(HDR_FILTER, "no"),
        }
    }

    /// Nothing if it was never chosen.
    pub fn enhanced_graphics(&self) -> Option<bool> {
        let is = |value| self.has(ENHANCED_GRAPHICS, value);
        (is("yes") || is("no")).then(|| is("yes"))
    }

    fn is_on(&self, name: &str) -> bool {
        self.has(name, "yes")
    }

    fn has(&self, name: &str, value: &str) -> bool {
        let mut lines = self.0.iter();
        lines.any(|(n, v)| n == name && v.eq_ignore_ascii_case(value))
    }

    /// What is wrong if the value is none of these.
    fn check(&self, name: &str, value: &str, names: &[&str]) -> Option<String> {
        if names.iter().any(|known| self.has(name, known)) {
            return None;
        }
        let names: Vec<String> = names.iter().map(|known| format!("`{known}`")).collect();
        Some(format!("{name} is {}, not `{value}`", names.join(" or ")))
    }

    /// Puts these settings over the given ones. Returns one message per
    /// setting it could not use.
    pub fn apply(&self, controls: &mut ControlSettings, volumes: &mut Volumes) -> Vec<String> {
        let mut errors = Vec::new();
        for (name, value) in &self.0 {
            let volume = match name.as_str() {
                "music_volume" => &mut volumes.music,
                "sfx_volume" => &mut volumes.effects,
                "voice_volume" => &mut volumes.voices,
                // Neither a control nor a volume.
                SERVER | PLAYER_NAME => continue,
                EXACT_HUD | PHYSICS | RECORD_REPLAYS | VIBRATION | VSYNC | OLD_FXAA | PARTICLES
                | HDR_FILTER | ENHANCED_GRAPHICS => {
                    errors.extend(self.check(name, value, &["yes", "no"]));
                    continue;
                }
                DISPLAY_MODE => {
                    errors.extend(self.check(name, value, &["windowed", "borderless"]));
                    continue;
                }
                ANTI_ALIASING => {
                    let names = AntiAliasing::ALL.map(anti_aliasing_name);
                    errors.extend(self.check(name, value, &names));
                    continue;
                }
                SHADOW_QUALITY => {
                    let names = ShadowQuality::ALL.map(shadow_name);
                    errors.extend(self.check(name, value, &names));
                    continue;
                }
                GLARE_LEVEL => {
                    let names = GlareLevel::ALL.map(glare_name);
                    errors.extend(self.check(name, value, &names));
                    continue;
                }
                _ => {
                    errors.extend(
                        controls
                            .apply_setting(name, &value.to_ascii_lowercase())
                            .err(),
                    );
                    continue;
                }
            };
            match parse_volume(value) {
                Some(Saved::Volume(saved)) => *volume = saved,
                Some(Saved::OldDefault) => {}
                None => errors.push(format!("{name} is 0% to 100%, not `{value}`")),
            }
        }
        errors
    }
}

enum Saved {
    Volume(f32),
    OldDefault,
}

/// A volume in percent. A number without the sign is from the first version of
/// the options, which saved fifths. Its default was 5, full volume, so whoever
/// went back to that gets today's default.
fn parse_volume(value: &str) -> Option<Saved> {
    if let Some(percent) = value.strip_suffix('%') {
        let percent = percent.trim_end().parse::<u8>().ok()?;
        return (percent <= 100).then(|| Saved::Volume(f32::from(percent) / 100.0));
    }
    match value.parse::<u8>().ok()? {
        5 => Some(Saved::OldDefault),
        fifths @ 0..5 => Some(Saved::Volume(f32::from(fifths) / 5.0)),
        _ => None,
    }
}

pub fn load() -> SavedSettings {
    match store::read() {
        Ok(text) => SavedSettings::parse(&text.unwrap_or_default()),
        Err(e) => {
            log::warn!("reading the saved options: {e}");
            SavedSettings::default()
        }
    }
}

/// Saves these settings and leaves the others as they are, also those that
/// another running copy of the engine saved meanwhile.
pub fn save(changes: &[(String, String)]) {
    let result = store::read().and_then(|text| {
        let mut saved = SavedSettings::parse(&text.unwrap_or_default());
        for (name, value) in changes {
            saved.set(name, value);
        }
        store::write(&saved.to_text())
    });
    if let Err(e) = result {
        log::warn!("saving the options: {e}");
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod store {
    use std::io::ErrorKind;
    use std::path::PathBuf;

    use crate::user_files::{self, Place};

    fn path() -> Option<PathBuf> {
        const PLACE: Place = Place {
            name: "settings.cfg",
            variable: "TOKI_SETTINGS",
            folders: ["APPDATA", "XDG_CONFIG_HOME"],
            home_folder: ".config",
        };
        PLACE.path(|name| std::env::var_os(name))
    }

    pub fn read() -> Result<Option<String>, String> {
        let Some(path) = path() else {
            return Ok(None);
        };
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Some(String::from_utf8_lossy(&bytes).into_owned())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn write(text: &str) -> Result<(), String> {
        let Some(path) = path() else {
            return Ok(());
        };
        user_files::write(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(target_arch = "wasm32")]
mod store {
    const KEY: &str = "toki-settings";

    fn storage() -> Result<web_sys::Storage, String> {
        web_sys::window()
            .and_then(|w| w.local_storage().ok().flatten())
            .ok_or_else(|| "this browser keeps nothing for this page".to_owned())
    }

    pub fn read() -> Result<Option<String>, String> {
        storage()?.get_item(KEY).map_err(|e| format!("{e:?}"))
    }

    pub fn write(text: &str) -> Result<(), String> {
        storage()?.set_item(KEY, text).map_err(|e| format!("{e:?}"))
    }
}

#[cfg(test)]
mod tests {
    use toki_sim::input::pad;
    use toki_sim::{CameraOptions, FlickAssist};
    use winit::keyboard::KeyCode;

    use super::*;
    use crate::controls::{Bindings, Function, Input, Key};
    use crate::options::Settings;

    fn read(text: &str) -> (Settings, Vec<String>) {
        let mut controls = ControlSettings::default();
        let mut volumes = Settings::default().volumes(Volumes::default());
        let saved = SavedSettings::parse(text);
        let errors = saved.apply(&mut controls, &mut volumes);
        let settings = Settings {
            exact_hud: saved.exact_hud(),
            physics: saved.physics(),
            record_replays: saved.record_replays(),
            vibration: saved.vibration(),
            fullscreen: saved.fullscreen(),
            graphics: saved.graphics(),
            enhanced_graphics: saved.enhanced_graphics().unwrap_or(true),
            ..Settings::new(&controls, volumes)
        };
        (settings, errors)
    }

    #[test]
    fn what_was_changed_comes_back() {
        let mut bindings = Bindings::default();
        let shift = Input::Key(Key::Board(KeyCode::ShiftLeft));
        bindings.bind(shift, Function::Jump);
        bindings.bind(Input::Pad(pad::RS), Function::StaminaBreakLight);
        bindings.clear_button(Function::Scouter);
        let changed = Settings {
            camera: CameraOptions {
                speed: 8,
                invert_x: true,
                invert_y: true,
            },
            music: 0,
            effects: 2,
            voices: 3,
            flick_assist: FlickAssist::Off,
            exact_hud: true,
            physics: false,
            record_replays: true,
            vibration: false,
            fullscreen: true,
            graphics: Graphics {
                vsync: false,
                anti_aliasing: AntiAliasing::Smaa,
                shadows: ShadowQuality::High,
                glare: GlareLevel::Off,
                particles: false,
                hdr_filter: false,
            },
            enhanced_graphics: false,
            bindings,
            ..Settings::default()
        };
        let mut saved = SavedSettings::default();
        for (name, value) in changed.changes_since(&Settings::default()) {
            saved.set(&name, &value);
        }
        // The keys may come back in another order.
        let (back, errors) = read(&saved.to_text());
        assert_eq!((back.changes_since(&changed), errors), (vec![], vec![]));

        // Back to where it was, which is a change too.
        for (name, value) in Settings::default().changes_since(&changed) {
            saved.set(&name, &value);
        }
        let (back, errors) = read(&saved.to_text());
        let left = back.changes_since(&Settings::default());
        assert_eq!((left, errors), (vec![], vec![]));
    }

    #[test]
    fn the_old_fxaa_switch_still_counts() {
        let kind = |text| {
            let (settings, errors) = read(text);
            assert_eq!(errors, [] as [String; 0]);
            settings.graphics.anti_aliasing
        };
        assert_eq!(kind("fxaa = no\n"), AntiAliasing::Off);
        assert_eq!(kind("fxaa = yes\n"), AntiAliasing::Fxaa);
        assert_eq!(
            kind("fxaa = no\nanti_aliasing = smaa\n"),
            AntiAliasing::Smaa
        );
    }

    #[test]
    fn the_server_is_no_unknown_setting() {
        let text = "matchmaking_server = [2001:db8::1]:7777\n";
        assert_eq!(read(text), (Settings::default(), vec![]));
        let saved = SavedSettings::parse(text);
        assert_eq!(saved.server(), Some("[2001:db8::1]:7777"));
    }

    #[test]
    fn only_changes_are_saved() {
        let before = Settings::default();
        assert_eq!(before.changes_since(&before), []);
        let now = Settings {
            music: 4,
            ..before.clone()
        };
        assert_eq!(
            now.changes_since(&before),
            [("music_volume".to_owned(), "40%".to_owned())]
        );
    }

    #[test]
    fn volumes_of_the_first_version_stay_as_loud() {
        let (settings, errors) = read("music_volume = 3\nsfx_volume = 0\nvoice_volume = 5\n");
        let expected = Settings {
            music: 6,
            effects: 0,
            ..Settings::default()
        };
        assert_eq!((settings, errors), (expected, vec![]));
    }

    #[test]
    fn a_damaged_file_costs_only_its_bad_lines() {
        let (settings, errors) = read(
            "\u{fffd}\0\nmusic_volume = 101%\nvoice_volume\nsfx_volume = 10%\ncamera_speed = 0\nexact_hud_values = 1\nvibration = off\n",
        );
        assert_eq!(errors.len(), 4, "{errors:?}");
        let expected = Settings {
            effects: 1,
            ..Settings::default()
        };
        assert_eq!(settings, expected);
        assert_eq!(read(""), (Settings::default(), vec![]));
    }

    #[test]
    fn every_level_of_the_graphics_comes_back() {
        for shadows in ShadowQuality::ALL {
            for glare in GlareLevel::ALL {
                let text = format!(
                    "shadow_quality = {}\nglare_level = {}\n",
                    shadow_name(shadows),
                    glare_name(glare)
                );
                let (settings, errors) = read(&text);
                let expected = Graphics {
                    shadows,
                    glare,
                    ..Graphics::default()
                };
                assert_eq!((settings.graphics, errors), (expected, vec![]));
            }
        }
        let text = "shadow_quality = ultra\nglare_level = 3\ndisplay_mode = full\nvsync = 1\n";
        let (settings, errors) = read(text);
        assert_eq!((settings, errors.len()), (Settings::default(), 4));
    }

    #[test]
    fn settings_of_a_newer_version_stay() {
        let mut saved = SavedSettings::parse("hints = xbox\nmusic_volume = 10%\n");
        saved.set("music_volume", "20%");
        assert_eq!(
            saved.to_text(),
            format!("{HEADER}hints = xbox\nmusic_volume = 20%\n")
        );
    }
}

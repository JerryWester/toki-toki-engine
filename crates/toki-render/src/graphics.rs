//! The choices of the graphics settings, after the game's menu of that name
//! (`RenderSettingDesc` in `render_pass_x64`, and `OptionDisplayConfig`, which
//! names the values).

use std::sync::atomic::{AtomicU8, Ordering};

use crate::post::{AntiAliasing, GlareLevel};
use crate::shadow::ShadowQuality;

/// What the renderer can change while it runs ([`crate::Renderer::set_graphics`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Graphics {
    /// Each picture waits for the monitor. Browsers always do.
    pub vsync: bool,
    pub anti_aliasing: AntiAliasing,
    pub shadows: ShadowQuality,
    pub glare: GlareLevel,
    /// Snow, embers, confetti and the like, which the game calls "Massive Particles".
    pub particles: bool,
    /// Stronger colors and a sharper stage, where the stage has that
    /// ([`crate::bg_edge`]). It has nothing to do with HDR monitors.
    pub hdr_filter: bool,
}

/// The game's defaults.
impl Default for Graphics {
    fn default() -> Self {
        Self {
            vsync: true,
            anti_aliasing: AntiAliasing::Fxaa,
            shadows: ShadowQuality::Low,
            glare: GlareLevel::Low,
            particles: true,
            hdr_filter: true,
        }
    }
}

/// 2 as long as nobody chose.
static ENHANCED: AtomicU8 = AtomicU8::new(2);

/// Whether the next battle is loaded and drawn as with the game's "Enhanced
/// graphics" on: ripples from a moving height map ([`crate::water_noise`]), a
/// longer search for what the ground mirrors, more loose rocks, and grass
/// that drifts by. The loader, which has threads of its own, asks too.
///
/// On unless the player says otherwise, as in the game. For the tools, which
/// have no menu, `TOKI_ENHANCED_GRAPHICS=0` turns it off.
pub fn enhanced() -> bool {
    match ENHANCED.load(Ordering::Relaxed) {
        2 => from_environment().unwrap_or(true),
        chosen => chosen == 1,
    }
}

fn from_environment() -> Option<bool> {
    let value = std::env::var("TOKI_ENHANCED_GRAPHICS").ok()?;
    Some(value != "0")
}

/// What was saved, which the environment goes before, as with the other options.
pub fn init_enhanced(saved: bool) {
    set_enhanced(from_environment().unwrap_or(saved));
}

/// Counts from the next battle that is loaded on. The game asks for a restart.
pub fn set_enhanced(on: bool) {
    ENHANCED.store(on.into(), Ordering::Relaxed);
}

//! Deterministic 60Hz battle simulation.
//!
//! Kept completely decoupled from rendering and platform windowing so the same
//! simulation runs identically on native desktop, headless tests, and WASM.

pub mod camera;
pub mod fighter;

use glam::Vec3;

pub use camera::BattleCamera;
pub use fighter::{Fighter, FighterAction, Team};

/// Xenoverse 2 battle frame data (`.bac`) runs at 60 ticks per second.
pub const TICK_RATE_HZ: f32 = 60.0;
pub const FIXED_DT: f32 = 1.0 / TICK_RATE_HZ;

/// Arena boundary radius in meters for the starter training stage.
pub const ARENA_RADIUS: f32 = 40.0;

/// Per-tick player input snapshot.
#[derive(Debug, Clone, Copy, Default)]
pub struct InputState {
    /// Horizontal movement on the camera-relative XZ plane (`x`: right, `y`: forward).
    pub move_x: f32,
    pub move_z: f32,
    /// Vertical flight input (`+1.0` ascend, `-1.0` descend).
    pub vertical: f32,
    /// Boost dash / sprint held.
    pub boost: bool,
    /// Guard held.
    pub guard: bool,
    /// Orbit camera yaw delta in radians (mouse / right stick).
    pub camera_yaw_delta: f32,
}

/// Top-level state for an active battle instance.
#[derive(Debug, Clone)]
pub struct BattleWorld {
    pub tick: u64,
    pub fighters: Vec<Fighter>,
    pub player_index: usize,
    pub lock_on_target: Option<usize>,
    pub camera: BattleCamera,
}

impl BattleWorld {
    /// Creates a starter 1v1 training arena scenario.
    pub fn new_training_arena() -> Self {
        let player = Fighter::new(0, "Player", Team::Alpha, Vec3::new(0.0, 1.5, 6.0));
        let rival = Fighter::new(1, "CPU Rival", Team::Beta, Vec3::new(0.0, 1.5, -6.0));

        let mut world = Self {
            tick: 0,
            fighters: vec![player, rival],
            player_index: 0,
            lock_on_target: Some(1),
            camera: BattleCamera::default(),
        };
        world.camera.sync_to_world(&world.fighters, world.player_index, world.lock_on_target);
        world
    }

    /// Advances the battle simulation by exactly one fixed 60Hz tick.
    pub fn step(&mut self, input: &InputState) {
        self.tick += 1;
        self.camera.yaw_offset += input.camera_yaw_delta;

        let cam_forward = self.camera.horizontal_forward();
        let cam_right = self.camera.horizontal_right();

        if let Some(player) = self.fighters.get_mut(self.player_index) {
            player.apply_input(input, cam_forward, cam_right, FIXED_DT);
        }

        // Gentle idle hover for the rival fighter so the scene feels alive.
        if let Some(rival) = self.fighters.get_mut(1) {
            let phase = self.tick as f32 * FIXED_DT * 1.8;
            rival.position.y = 1.5 + phase.sin() * 0.25;
            rival.position.x = (phase * 0.5).sin() * 2.5;
        }

        // Clamp all fighters within the arena cylinder and above the stage floor.
        for fighter in &mut self.fighters {
            fighter.position.y = fighter.position.y.clamp(0.8, 30.0);
            let horiz = glam::Vec2::new(fighter.position.x, fighter.position.z);
            let dist = horiz.length();
            if dist > ARENA_RADIUS {
                let clamped = horiz / dist * ARENA_RADIUS;
                fighter.position.x = clamped.x;
                fighter.position.z = clamped.y;
            }
        }

        // Keep player facing the locked target when idle/guarding.
        if let Some(target_idx) = self.lock_on_target {
            if let (Some(player_pos), Some(target_pos)) = (
                self.fighters.get(self.player_index).map(|f| f.position),
                self.fighters.get(target_idx).map(|f| f.position),
            ) {
                let to_target = (target_pos - player_pos).normalize_or_zero();
                if to_target.length_squared() > 0.001 {
                    if let Some(player) = self.fighters.get_mut(self.player_index) {
                        player.facing = to_target;
                    }
                    if let Some(target) = self.fighters.get_mut(target_idx) {
                        target.facing = -to_target;
                    }
                }
            }
        }

        self.camera.sync_to_world(&self.fighters, self.player_index, self.lock_on_target);
    }

    pub fn elapsed_seconds(&self) -> f32 {
        self.tick as f32 * FIXED_DT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_deterministically_at_60hz() {
        let mut world = BattleWorld::new_training_arena();
        let input = InputState {
            move_z: 1.0,
            boost: true,
            ..Default::default()
        };

        let start_pos = world.fighters[0].position;
        for _ in 0..60 {
            world.step(&input);
        }

        assert_eq!(world.tick, 60);
        assert!((world.elapsed_seconds() - 1.0).abs() < 1e-5);
        assert_ne!(world.fighters[0].position, start_pos);
        assert!(world.fighters[0].stamina < world.fighters[0].max_stamina);
    }
}

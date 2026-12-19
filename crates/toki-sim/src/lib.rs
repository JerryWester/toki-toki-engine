//! Deterministic 60Hz battle simulation.
//!
//! Kept completely decoupled from rendering and platform windowing so the same
//! simulation runs identically on native desktop, headless tests, and WASM.

pub mod camera;
pub mod fighter;
pub mod terrain;

use glam::Vec3;

pub use camera::BattleCamera;
pub use fighter::{Fighter, FighterAction, Team};
pub use terrain::Heightfield;

/// Xenoverse 2 battle frame data (`.bac`) runs at 60 ticks per second.
pub const TICK_RATE_HZ: f32 = 60.0;
pub const FIXED_DT: f32 = 1.0 / TICK_RATE_HZ;

/// Default arena boundary radius in meters (procedural training arena).
pub const ARENA_RADIUS: f32 = 40.0;

/// Half the placeholder fighter height: distance from body center to feet.
pub const FIGHTER_HALF_HEIGHT: f32 = 0.85;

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

/// World-space spawn marker position (feet) and facing direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpawnTransform {
    pub position: Vec3,
    pub forward: Vec3,
}

/// Top-level state for an active battle instance.
#[derive(Debug, Clone)]
pub struct BattleWorld {
    pub tick: u64,
    pub fighters: Vec<Fighter>,
    pub player_index: usize,
    pub lock_on_target: Option<usize>,
    pub camera: BattleCamera,
    /// Walkable ground beneath fighters.
    pub terrain: Heightfield,
    /// Horizontal battle boundary radius around the origin.
    pub arena_radius: f32,
    /// Maximum flight altitude.
    pub ceiling: f32,
}

impl BattleWorld {
    /// Creates a starter 1v1 training arena scenario (P1 Goku vs P2 Vegeta).
    pub fn new_training_arena() -> Self {
        let player = Fighter::new(0, "Goku", Team::Alpha, Vec3::new(0.0, 1.5, 6.0));
        let rival = Fighter::new(1, "Vegeta", Team::Beta, Vec3::new(0.0, 1.5, -6.0));

        let mut world = Self {
            tick: 0,
            fighters: vec![player, rival],
            player_index: 0,
            lock_on_target: Some(1),
            camera: BattleCamera::default(),
            terrain: Heightfield::flat(0.0),
            arena_radius: ARENA_RADIUS,
            ceiling: 30.0,
        };
        world.camera.sync_to_world(&world.fighters, world.player_index, world.lock_on_target);
        world
    }

    /// Places every fighter using the stage's `#FMP` markers, matching
    /// `XG::Game::Battle::DemoBegining::InitPositions`:
    ///
    /// - Team Alpha (team 1): `VS_INIT_POS_A_<n>` (or `LOCAL_VS_INIT_POS_1P`),
    ///   falling back to `(order * 2 - count, 0, +20)` facing `-Z`.
    /// - Team Beta (team 2): `VS_INIT_POS_B_<n>` (or `LOCAL_VS_INIT_POS_2P`),
    ///   falling back to `(order * 2 - count, 0, -20)` facing `+Z`.
    pub fn init_positions<F>(&mut self, local_vs: bool, find_marker: F)
    where
        F: Fn(&str) -> Option<SpawnTransform>,
    {
        let mut count_alpha = 0usize;
        let mut count_beta = 0usize;
        let mut orders = Vec::with_capacity(self.fighters.len());
        for fighter in &self.fighters {
            let order = match fighter.team {
                Team::Alpha => {
                    let o = count_alpha;
                    count_alpha += 1;
                    o
                }
                Team::Beta => {
                    let o = count_beta;
                    count_beta += 1;
                    o
                }
            };
            orders.push(order);
        }

        for (fighter, order) in self.fighters.iter_mut().zip(orders) {
            let (marker_name, fallback) = match fighter.team {
                Team::Alpha => {
                    let name = if local_vs {
                        "LOCAL_VS_INIT_POS_1P".to_owned()
                    } else {
                        format!("VS_INIT_POS_A_{order}")
                    };
                    let fb = SpawnTransform {
                        position: Vec3::new(order as f32 * 2.0 - count_alpha as f32, 0.0, 20.0),
                        forward: Vec3::NEG_Z,
                    };
                    (name, fb)
                }
                Team::Beta => {
                    let name = if local_vs {
                        "LOCAL_VS_INIT_POS_2P".to_owned()
                    } else {
                        format!("VS_INIT_POS_B_{order}")
                    };
                    let fb = SpawnTransform {
                        position: Vec3::new(order as f32 * 2.0 - count_beta as f32, 0.0, -20.0),
                        forward: Vec3::Z,
                    };
                    (name, fb)
                }
            };

            let spawn = find_marker(&marker_name).unwrap_or(fallback);
            let ground = self.terrain.height_at_point(spawn.position);
            // XV2 character origins are at the feet; our placeholder body is centered at +FIGHTER_HALF_HEIGHT.
            let body_y = (spawn.position.y + FIGHTER_HALF_HEIGHT).max(ground + FIGHTER_HALF_HEIGHT);
            fighter.position = Vec3::new(spawn.position.x, body_y, spawn.position.z);
            fighter.facing = spawn.forward.normalize_or(Vec3::Z);
            fighter.velocity = Vec3::ZERO;
            fighter.home = fighter.position;
        }

        self.camera = BattleCamera::default();
        self.camera
            .snap_to_world(&self.fighters, self.player_index, self.lock_on_target);
    }

    /// Swaps in a loaded stage's ground and boundary, then spawns fighters via [`Self::init_positions`].
    pub fn apply_stage<F>(
        &mut self,
        terrain: Heightfield,
        arena_radius: f32,
        ceiling: f32,
        find_marker: F,
    ) where
        F: Fn(&str) -> Option<SpawnTransform>,
    {
        self.terrain = terrain;
        self.arena_radius = arena_radius;
        self.ceiling = ceiling;
        self.init_positions(false, find_marker);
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

        // Keep the idle rival anchored at its spawn point so initial map placement is clear.
        if let Some(rival) = self.fighters.get_mut(1) {
            rival.position = rival.home;
        }

        // Clamp all fighters within the arena cylinder and above the stage ground.
        for fighter in &mut self.fighters {
            let horiz = glam::Vec2::new(fighter.position.x, fighter.position.z);
            let dist = horiz.length();
            if dist > self.arena_radius {
                let clamped = horiz / dist * self.arena_radius;
                fighter.position.x = clamped.x;
                fighter.position.z = clamped.y;
            }
            let floor = self.terrain.height_at_point(fighter.position) + FIGHTER_HALF_HEIGHT;
            fighter.position.y = fighter.position.y.clamp(floor, self.ceiling.max(floor));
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

    #[test]
    fn init_positions_uses_vs_markers_and_falls_back_to_20u_rows() {
        let mut world = BattleWorld::new_training_arena();

        // Marker lookup path (matches BFsei_EVE.map coordinates).
        world.init_positions(false, |name| match name {
            "VS_INIT_POS_A_0" => Some(SpawnTransform {
                position: Vec3::new(0.0, 0.0, -16.0),
                forward: Vec3::NEG_Z,
            }),
            "VS_INIT_POS_B_0" => Some(SpawnTransform {
                position: Vec3::new(0.51, 0.0, -38.0),
                forward: Vec3::Z,
            }),
            _ => None,
        });
        assert_eq!(world.fighters[0].position, Vec3::new(0.0, FIGHTER_HALF_HEIGHT, -16.0));
        assert_eq!(world.fighters[1].position, Vec3::new(0.51, FIGHTER_HALF_HEIGHT, -38.0));

        // Fallback path when no markers exist in the stage.
        world.init_positions(false, |_| None);
        assert_eq!(world.fighters[0].position, Vec3::new(-1.0, FIGHTER_HALF_HEIGHT, 20.0));
        assert_eq!(world.fighters[1].position, Vec3::new(-1.0, FIGHTER_HALF_HEIGHT, -20.0));
    }
}

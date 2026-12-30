//! Deterministic 60Hz battle simulation.
//!
//! Kept completely decoupled from rendering and platform windowing so the same
//! simulation runs identically on native desktop, headless tests, and WASM.

//! Deterministic 60Hz battle simulation.
//!
//! Kept completely decoupled from rendering and platform windowing so the same
//! simulation runs identically on native desktop, headless tests, and WASM.
//!
//! Everything in [`BattleWorld`] is rolled-back state: rollback netcode clones
//! it every tick and re-simulates from old copies, so it must stay plain data
//! and every function that advances it must be bit-for-bit deterministic. The
//! rules are in `docs/DETERMINISM.md`; [`rollback::SyncTest`] enforces them.

pub mod ai;
mod aim;
pub mod buffs;
pub mod camera;
pub mod camera_effects;
pub mod camera_motion;
pub mod camera_system;
pub mod chara_collision;
pub mod checksum;
mod clash;
pub mod command;
pub mod damage;
pub mod default_camera;
pub mod demo;
pub mod dokabaki;
pub mod fighter;
pub mod forms;
pub mod grab;
pub mod hit;
mod imposed;
pub mod input;
pub mod math;
pub mod mob_action;
pub mod mob_move;
pub mod mob_state;
pub mod mob_stats;
pub mod pad;
pub mod pose;
pub mod rng;
pub mod rollback;
pub mod scenario;
pub mod scouter;
pub mod script;
pub mod shot;
pub mod skill_level;
pub mod skill_seal;
pub mod stage_mesh;
pub mod status;
pub mod sub_buffer;
pub mod super_soul;
mod taunt;
pub mod terrain;
pub mod training;

use std::sync::Arc;

use glam::{Quat, Vec3};
use toki_formats::nav::NavMesh;

use crate::status::UNSEEN_BIT;

pub use ai::{AiChoice, AiData, BattleAi};
pub use camera::{BattleCamera, FreeCamInput};
pub use camera_motion::{CameraBank, CameraClip};
pub use camera_system::{BLEND_FRAMES, CameraIndex, CameraOptions, CameraSystem, interpolate};
pub use chara_collision::{DEFAULT_PHYS_MASS, HEAVY_PHYS_MASS};
pub use checksum::{Checksum, StateHasher};
pub use command::{BcmSet, BcmSlot, Command, CommandResult, FlickAssist, NodeRef};
pub use damage::{DamageState, ResolvedHit};
pub use default_camera::{
    CameraParams, CameraPose, CameraStage, CameraStick, DefaultCamera, LocalCamera, ScouterCamera,
};
pub use demo::{Demo, Ending, Verdict};
pub use dokabaki::Clash;
pub use fighter::{Fighter, Team};
pub use forms::FormChara;
pub use grab::{GrabHold, GrabState};
pub use hit::{BdmBank, HitResult, HitShape};
pub use input::{PlayerInput, buttons, pad as pad_buttons};
pub use mob_action::{BacSet, MobAction};
pub use mob_move::LockTarget;
pub use mob_state::{Homebrew, MobShareState, MobStateId};
pub use mob_stats::{HEALTH_SHOWN, MobStats, calc_damage};
pub use pad::{ButtonMap, PadLayout};
pub use pose::Rig;
pub use rng::EmRandom;
pub use rollback::{Desync, Simulation, SyncTest};
pub use shot::{Shot, ShotBank, ShotEffect, ShotEvent, ShotSound, SoundCue};
pub use stage_mesh::{Body, SphereHit, StageMesh, Surface};
pub use sub_buffer::CharaSubBuffer;
pub use terrain::{Heightfield, Terrain};
pub use training::{AiStrength, CpuStatus, HealthRule, Refill, Training, TrainingSettings};

/// Xenoverse 2 battle frame data (`.bac`) runs at 60 ticks per second.
pub const TICK_RATE_HZ: f32 = 60.0;
pub const FIXED_DT: f32 = 1.0 / TICK_RATE_HZ;

/// Default arena boundary radius in meters (procedural training arena).
pub const ARENA_RADIUS: f32 = 40.0;

/// Half the placeholder fighter height: distance from body center to feet.
pub const FIGHTER_HALF_HEIGHT: f32 = 0.85;

/// Default battle RNG seed. Online, both peers agree on a seed before the
/// match starts and pass it to [`BattleWorld::reseed`].
pub const DEFAULT_SEED: u32 = 0x746f_6b69; // "toki"

/// World-space spawn marker position (feet) and facing direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpawnTransform {
    pub position: Vec3,
    pub forward: Vec3,
}

/// Top-level state for an active battle instance.
///
/// The free camera is *not* part of this state: each machine owns its own
/// [`BattleCamera`], and only the camera yaw that the stick is relative to
/// reaches the sim, inside [`PlayerInput`].
#[derive(Debug, Clone)]
pub struct BattleWorld {
    pub tick: u64,
    pub fighters: Vec<Fighter>,
    pub player_index: usize,
    /// Battle-wide random source (`XG::Eva::EmRandom`).
    pub rng: EmRandom,
    /// The ground and walls around the fighters. Static stage data, shared between
    /// snapshots; never mutate it during a battle.
    pub terrain: Arc<Terrain>,
    /// Where the AI goes when it is stuck. Static stage data as well.
    pub ai_markers: Arc<[Vec3]>,
    /// How the AI gets around scenery; only some stages have it. Static stage
    /// data as well.
    pub nav_mesh: Option<Arc<NavMesh>>,
    /// Horizontal battle boundary radius around the origin. On stages with
    /// collision data the walls come first; this only catches escapes.
    pub arena_radius: f32,
    /// Maximum flight altitude.
    pub ceiling: f32,
    /// Hits that landed this tick, in fighter and BAC item order.
    pub hits: Vec<HitResult>,
    /// Outcomes of resolving `hits` this tick (damage, guard, Just Guard, KO, state changes).
    pub resolved_hits: Vec<ResolvedHit>,
    /// Last id [`hit`] gave a hitbox.
    pub last_hit_id: u32,
    /// Projectiles in flight, oldest first.
    pub shots: Vec<Shot>,
    /// What they show this tick.
    pub shot_events: Vec<ShotEvent>,
    /// What they sound like this tick.
    pub shot_sounds: Vec<ShotSound>,
    pub last_shot_id: u32,
    /// Ticks until the effect of a clash of shots can show again.
    clash_pause: u8,
    /// Training mode, with its settings. Online battles have none.
    pub training: Option<Training>,
    /// What comes before and after the fight, if anything does.
    pub demo: Option<Demo>,
}

impl BattleWorld {
    /// Creates a starter 1v1 training arena scenario (P1 Goku vs P2 Vegeta).
    pub fn new_training_arena() -> Self {
        let mut player = Fighter::new(0, "Goku", Team::Alpha, Vec3::new(0.0, 1.5, 6.0));
        let mut rival = Fighter::new(1, "Vegeta", Team::Beta, Vec3::new(0.0, 1.5, -6.0));
        // Stand-in actions until a character's files are installed.
        let bac = Arc::new(scenario::demo_bac_set());
        player.set_bac(Arc::clone(&bac));
        rival.set_bac(bac);
        player.lock_on = Some(1);
        rival.lock_on = Some(0);
        player.ceiling_height = 30.0;
        rival.ceiling_height = 30.0;

        Self {
            tick: 0,
            fighters: vec![player, rival],
            player_index: 0,
            rng: EmRandom::new(DEFAULT_SEED),
            terrain: Arc::new(Terrain::flat(0.0)),
            ai_markers: Arc::default(),
            nav_mesh: None,
            arena_radius: ARENA_RADIUS,
            ceiling: 30.0,
            hits: Vec::new(),
            resolved_hits: Vec::new(),
            last_hit_id: hit::FIRST_HIT_ID - 1,
            shots: Vec::new(),
            shot_events: Vec::new(),
            shot_sounds: Vec::new(),
            last_shot_id: 0,
            clash_pause: 0,
            training: None,
            demo: None,
        }
    }

    /// Sets the battle RNG seed agreed on by all peers.
    pub fn reseed(&mut self, seed: u32) {
        self.rng.set_seed(seed);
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
            // XV2 character origins are at the feet; our placeholder body is centered at +FIGHTER_HALF_HEIGHT.
            let feet_y = self.terrain.spawn_height(spawn.position, fighter.body);
            let body_y = feet_y + FIGHTER_HALF_HEIGHT;
            fighter.position = Vec3::new(spawn.position.x, body_y, spawn.position.z);
            fighter.facing = spawn.forward.normalize_or(Vec3::Z);
            fighter.velocity = Vec3::ZERO;
            fighter.home = fighter.position;
            let half = fighter.body.height * 0.5;
            fighter.ceiling_height = self.terrain.ceiling_above(
                fighter.feet() + Vec3::Y * half,
                (200.0 - half).max(0.0),
                self.ceiling,
            );
        }
    }

    /// Swaps in a loaded stage's ground and boundary, then spawns fighters via [`Self::init_positions`].
    /// The AI goes straight until [`Self::nav_mesh`] is set.
    pub fn apply_stage<F>(
        &mut self,
        terrain: Terrain,
        arena_radius: f32,
        ceiling: f32,
        find_marker: F,
    ) where
        F: Fn(&str) -> Option<SpawnTransform>,
    {
        self.terrain = Arc::new(terrain);
        self.arena_radius = arena_radius;
        self.ceiling = ceiling;
        self.ai_markers = (0..100)
            .filter_map(|i| find_marker(&format!("AI_MOVE_{i:02}")))
            .map(|marker| marker.position)
            .collect();
        self.nav_mesh = None;
        self.init_positions(false, find_marker);
    }

    /// Advances the battle simulation by exactly one fixed 60Hz tick.
    ///
    /// `inputs[i]` drives `fighters[i]`; missing slots get neutral input.
    /// While the fight is frozen by its [`Demo`], [`Self::tick`] stands still.
    pub fn step(&mut self, inputs: &[PlayerInput]) {
        let (moves, has_controls) = self.update_demo();
        if !moves {
            // Nothing happens twice.
            self.hits.clear();
            self.resolved_hits.clear();
            self.shot_events.clear();
            self.shot_sounds.clear();
            return;
        }
        let inputs = if has_controls { inputs } else { &[] };
        self.tick += 1;
        let trained;
        let inputs = match self.training {
            Some(_) => {
                trained = self.update_training(inputs);
                &trained
            }
            None => inputs,
        };
        let played;
        let inputs = if self.fighters.iter().any(|f| f.ai.is_some()) {
            played = self.update_ai(inputs, has_controls);
            &played
        } else {
            inputs
        };

        let ground_terrain = Arc::clone(&self.terrain);
        let targets: Vec<Option<LockTarget>> = (0..self.fighters.len())
            .map(|i| Some(self.lock_target(self.lock_target_of(i)?, &ground_terrain)))
            .collect();
        let target_air_damages: Vec<bool> = (0..self.fighters.len())
            .map(|i| {
                self.lock_target_of(i)
                    .is_some_and(|t| self.fighters[t].state.id.is_air_damage_state())
            })
            .collect();
        let target_healths: Vec<Option<f32>> = (0..self.fighters.len())
            .map(|i| {
                let target = &self.fighters[self.lock_target_of(i)?];
                Some(target.health / target.max_health)
            })
            .collect();
        let target_seals: Vec<bool> = (0..self.fighters.len())
            .map(|i| {
                self.lock_target_of(i)
                    .is_some_and(|t| self.fighters[t].statuses.is_sealed())
            })
            .collect();
        let soul_targets: Vec<_> = (0..self.fighters.len())
            .map(|i| self.soul_target_of(i))
            .collect();
        let enemies: Vec<_> = (self.fighters.iter())
            .map(|f| {
                let others = self.fighters.iter();
                others.filter(|o| o.team != f.team && !o.stats.ko).count()
            })
            .collect();
        let was_ko: Vec<bool> = self.fighters.iter().map(|f| f.stats.ko).collect();
        let stances = self.begin_clashes();
        let mut from_positions = Vec::with_capacity(self.fighters.len());
        for (i, fighter) in self.fighters.iter_mut().enumerate() {
            let input = inputs.get(i).copied().unwrap_or_default();
            fighter.is_played |= input.is_touched() && fighter.ai.is_none();
            fighter.tick_buffs();
            fighter.tick_items();
            fighter.tick_form();
            fighter.tick_super_soul(has_controls, soul_targets[i], enemies[i]);
            fighter.tick_imposed();
            fighter.tick_statuses();
            fighter.tick_skill_seals();
            fighter.target_air_damage = target_air_damages[i];
            fighter.target_health = target_healths[i];
            fighter.target_sealed = target_seals[i];
            fighter.mob_action.chest_bend = Quat::IDENTITY;
            fighter.update_command_in(&input, targets[i], Some(&ground_terrain));
            let from = fighter.position;
            from_positions.push(from);
            fighter.apply_input(&input, FIXED_DT);
            fighter.constrain(from, &ground_terrain, self.arena_radius, self.ceiling);
        }
        self.lift_seals();
        self.place_clashes(&stances, &from_positions, &ground_terrain);
        self.update_grabs(&ground_terrain);
        self.resolve_chara_collisions(&from_positions, &ground_terrain);
        self.update_aims();
        let (shot_volumes, lost_shots) = self.update_shots();
        self.update_hits(&shot_volumes);
        let chests = self.chests_at_hits();
        self.resolve_hits();
        self.try_clashes(&chests);
        self.update_clashes(&lost_shots);
        for f in &mut self.fighters {
            let held = f.command.pad_output().scouter;
            f.scouter.update(held, f.state.id);
        }
        self.tell_super_souls(&was_ko);
        self.update_taunts();
        self.update_provocations();
        self.update_lock_on();
        self.watch_for_ko();
    }

    /// What a fighter that aims at `index` knows of it.
    fn lock_target(&self, index: usize, terrain: &Terrain) -> LockTarget {
        let target = &self.fighters[index];
        let mut seen = LockTarget::from(target);
        if seen.move_velocity == Vec3::ZERO && target.damage.last_bdm_launch != Vec3::ZERO {
            let attacker = target
                .stats
                .last_attacker
                .and_then(|a| self.fighters.get(a));
            let facing = attacker.map(|a| a.facing);
            let thrown = attacker.and_then(damage::thrown_velocity);
            seen.throw_velocity =
                damage::calc_throw_velocity(target, facing, thrown, Some(terrain)).0;
        }
        seen
    }

    /// Each fighter's lock-on button lets go of its target, or takes the
    /// nearest enemy (`MobTarget::UpdateButton`, `Select`). A stand-in for the
    /// rest of the game's search: see `PLACEHOLDERS.md` 1.7.
    fn update_lock_on(&mut self) {
        for i in 0..self.fighters.len() {
            if self.fighters[i].statuses.is_provoked() {
                continue;
            }
            let is_lost = (self.lock_target_of(i))
                .is_some_and(|target| self.fighters[target].statuses.forbids(UNSEEN_BIT));
            if is_lost {
                self.fighters[i].lock_on = None;
            }
            let fighter = &self.fighters[i];
            let pressed = fighter.command.is_lock_on_triggered();
            // A fighter that nobody controls takes a new target once it has
            // recovered from the hit that cost it the last one. The AI looks
            // for its own.
            let by_itself = i != self.player_index
                && !fighter.is_played
                && fighter.ai.is_none()
                && fighter.lock_on.is_none()
                && !fighter.state.id.is_damage_state();
            if (pressed || by_itself) && !fighter.keeps_target() && !fighter.is_taunted() {
                self.fighters[i].lock_on = match fighter.lock_on {
                    Some(_) => None,
                    None => self.nearest_enemy(i),
                };
            }
        }
    }

    /// The enemy that is closest to the fighter `index`.
    fn nearest_enemy(&self, index: usize) -> Option<usize> {
        let fighter = &self.fighters[index];
        let distance = |f: &Fighter| f.center().distance_squared(fighter.center());
        (self.fighters.iter().enumerate())
            .filter(|(_, f)| f.team != fighter.team && !f.statuses.forbids(UNSEEN_BIT))
            .min_by(|(_, a), (_, b)| distance(a).total_cmp(&distance(b)))
            .map(|(i, _)| i)
    }

    /// This world with `player` as the one the camera follows. For drawing
    /// only: online, both machines must simulate the same `player_index`.
    pub fn seen_by(&self, player: usize) -> Self {
        let mut view = self.clone();
        view.player_index = player;
        view
    }

    /// How far the picture is behind the last tick, in ticks. Only slow motion
    /// has that.
    pub fn ticks_behind(&self) -> f32 {
        let share = self.demo.as_ref().and_then(Demo::slow_share);
        1.0 - share.unwrap_or(1.0)
    }

    /// The time that the picture shows.
    pub fn elapsed_seconds(&self) -> f32 {
        (self.tick as f32 - self.ticks_behind()) * FIXED_DT
    }
}

impl Checksum for BattleWorld {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            tick,
            fighters,
            player_index,
            rng,
            // Static stage data that both peers load from the same files.
            terrain: _,
            ai_markers: _,
            nav_mesh: _,
            arena_radius,
            ceiling,
            hits,
            resolved_hits,
            last_hit_id,
            shots,
            shot_events,
            // Nothing in the battle depends on them, and recordings made
            // before they existed still match.
            shot_sounds: _,
            last_shot_id,
            clash_pause,
            training,
            demo,
        } = self;
        tick.checksum(h);
        fighters.checksum(h);
        player_index.checksum(h);
        rng.checksum(h);
        arena_radius.checksum(h);
        ceiling.checksum(h);
        hits.checksum(h);
        resolved_hits.checksum(h);
        last_hit_id.checksum(h);
        shots.checksum(h);
        shot_events.checksum(h);
        last_shot_id.checksum(h);
        clash_pause.checksum(h);
        // Recordings made before it existed still match.
        if let Some(training) = training {
            training.checksum(h);
        }
        if let Some(demo) = demo {
            demo.checksum(h);
        }
    }
}

impl Simulation for BattleWorld {
    type Input = PlayerInput;

    fn advance(&mut self, inputs: &[PlayerInput]) {
        self.step(inputs);
    }

    fn checksum(&self) -> u64 {
        checksum::checksum_of(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_deterministically_at_60hz() {
        let mut world = BattleWorld::new_training_arena();
        let input = PlayerInput {
            stick_y: 127,
            buttons: pad_buttons::LT,
            ..Default::default()
        };

        let start = world.fighters[0].position;
        for _ in 0..60 {
            world.step(&[input]);
        }

        assert_eq!(world.tick, 60);
        assert!((world.elapsed_seconds() - 1.0).abs() < 1e-5);
        assert!(world.fighters[0].position.z > start.z);
        assert_eq!(world.fighters[1].velocity, Vec3::ZERO);
    }

    #[test]
    fn each_player_sees_their_own_side() {
        let world = BattleWorld::new_training_arena();
        let hash = checksum::checksum_of::<BattleWorld>;
        assert_eq!(hash(&world.seen_by(0)), hash(&world));
        let p2 = world.seen_by(1);
        assert_eq!((p2.player_index, p2.player_target()), (1, Some(0)));
        assert_eq!(p2.lock_target_of(0), Some(1));
    }

    #[test]
    fn each_player_locks_on_with_their_own_button() {
        let mut world = BattleWorld::new_training_arena();
        let press = PlayerInput {
            buttons: pad_buttons::RB,
            ..Default::default()
        };
        let none = PlayerInput::default();
        let mut tap = |inputs: [PlayerInput; 2]| {
            world.step(&inputs);
            world.step(&[none; 2]);
            [0, 1].map(|i| world.lock_target_of(i))
        };
        assert_eq!(tap([none; 2]), [Some(1), Some(0)]);
        assert_eq!(tap([press, none]), [None, Some(0)]);
        assert_eq!(tap([none, press]), [None, None]);
        assert_eq!(tap([press, none]), [Some(1), None]);
        assert_eq!(tap([press, press]), [None, Some(0)]);
    }

    #[test]
    fn a_fighter_without_a_player_locks_on_by_itself() {
        let mut world = BattleWorld::new_training_arena();
        for f in &mut world.fighters {
            f.lock_on = None;
        }
        world.fighters[1].state.id = MobStateId::Down;
        world.update_lock_on();
        assert_eq!(world.lock_target_of(1), None, "not while it is down");
        world.fighters[1].state.id = MobStateId::Fw;
        world.update_lock_on();
        assert_eq!(world.lock_target_of(1), Some(0));
        assert_eq!(world.lock_target_of(0), None, "player 1 has a player");
        world.fighters[1].lock_on = None;
        world.fighters[1].is_played = true;
        world.update_lock_on();
        assert_eq!(world.lock_target_of(1), None);
    }

    #[test]
    fn locks_on_to_the_nearest_enemy() {
        let mut world = BattleWorld::new_training_arena();
        let mut near = world.fighters[1].clone();
        near.position.z = 0.0;
        let mut friend = world.fighters[0].clone();
        friend.position.z = 5.0;
        world.fighters.extend([near, friend]);
        assert_eq!(world.nearest_enemy(0), Some(2));
        assert_eq!(world.nearest_enemy(1), Some(3));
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
        assert_eq!(
            world.fighters[0].position,
            Vec3::new(0.0, FIGHTER_HALF_HEIGHT, -16.0)
        );
        assert_eq!(
            world.fighters[1].position,
            Vec3::new(0.51, FIGHTER_HALF_HEIGHT, -38.0)
        );

        // Fallback path when no markers exist in the stage.
        world.init_positions(false, |_| None);
        assert_eq!(
            world.fighters[0].position,
            Vec3::new(-1.0, FIGHTER_HALF_HEIGHT, 20.0)
        );
        assert_eq!(
            world.fighters[1].position,
            Vec3::new(-1.0, FIGHTER_HALF_HEIGHT, -20.0)
        );
    }
}

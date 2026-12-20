use glam::Vec3;

use crate::FIGHTER_HALF_HEIGHT;
use crate::checksum::{Checksum, StateHasher};
use crate::input::{PlayerInput, buttons};
use crate::terrain::Heightfield;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Team {
    Alpha,
    Beta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FighterAction {
    Idle,
    Moving,
    BoostDash,
    Guard,
}

/// Core combatant state modeled after Xenoverse 2's battle parameters.
#[derive(Debug, Clone)]
pub struct Fighter {
    pub id: u32,
    pub name: &'static str,
    pub team: Team,
    pub position: Vec3,
    pub velocity: Vec3,
    pub facing: Vec3,
    /// Current and maximum HP.
    pub health: f32,
    pub max_health: f32,
    /// Ki meter in hundredths of a bar (e.g., 500 = 5 bars).
    pub ki: f32,
    pub max_ki: f32,
    /// Stamina meter in hundredths of a bar (e.g., 500 = 5 bars).
    pub stamina: f32,
    pub max_stamina: f32,
    pub action: FighterAction,
    /// Spawn / anchor point (used by idle AI behaviors).
    pub home: Vec3,
}

impl Fighter {
    pub fn new(id: u32, name: &'static str, team: Team, position: Vec3) -> Self {
        Self {
            id,
            name,
            team,
            position,
            velocity: Vec3::ZERO,
            facing: Vec3::NEG_Z,
            health: 20_000.0,
            max_health: 20_000.0,
            ki: 300.0,
            max_ki: 500.0,
            stamina: 500.0,
            max_stamina: 500.0,
            action: FighterAction::Idle,
            home: position,
        }
    }

    /// Placeholder movement until `Mob` and `MobAction` are ported. Not
    /// XV2's numbers; only here so the sync test has motion to check.
    pub fn apply_input(&mut self, input: &PlayerInput, dt: f32) {
        if input.held(buttons::GUARD) {
            self.action = FighterAction::Guard;
            self.velocity *= 0.8;
            self.stamina = (self.stamina + 45.0 * dt).min(self.max_stamina);
            self.position += self.velocity * dt;
            return;
        }

        let vertical = input.held(buttons::ASCEND) as i32 - input.held(buttons::DESCEND) as i32;
        let wish = (input.world_stick() + Vec3::Y * vertical as f32).clamp_length_max(1.0);

        let is_moving = wish.length_squared() > 0.01;
        let can_boost = input.held(buttons::BOOST_DASH) && is_moving && self.stamina > 5.0;

        let speed = if can_boost {
            self.action = FighterAction::BoostDash;
            self.stamina = (self.stamina - 85.0 * dt).max(0.0);
            18.0
        } else if is_moving {
            self.action = FighterAction::Moving;
            self.stamina = (self.stamina + 35.0 * dt).min(self.max_stamina);
            9.0
        } else {
            self.action = FighterAction::Idle;
            self.stamina = (self.stamina + 60.0 * dt).min(self.max_stamina);
            0.0
        };

        let target_vel = wish * speed;
        self.velocity = self.velocity.lerp(target_vel, (12.0 * dt).min(1.0));
        self.position += self.velocity * dt;
    }

    /// Keeps the body above the ground, below the ceiling and inside the arena.
    pub fn constrain(&mut self, terrain: &Heightfield, arena_radius: f32, ceiling: f32) {
        let floor = terrain.height_at_point(self.position) + FIGHTER_HALF_HEIGHT;
        if self.position.y < floor {
            self.position.y = floor;
            self.velocity.y = self.velocity.y.max(0.0);
        }
        if self.position.y > ceiling {
            self.position.y = ceiling;
            self.velocity.y = self.velocity.y.min(0.0);
        }
        let flat = Vec3::new(self.position.x, 0.0, self.position.z);
        let dist = flat.length();
        if dist > arena_radius {
            let pulled = flat * (arena_radius / dist);
            self.position.x = pulled.x;
            self.position.z = pulled.z;
        }
    }
}

impl Checksum for Team {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for FighterAction {
    fn checksum(&self, h: &mut StateHasher) {
        (*self as u8).checksum(h);
    }
}

impl Checksum for Fighter {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            id,
            name,
            team,
            position,
            velocity,
            facing,
            health,
            max_health,
            ki,
            max_ki,
            stamina,
            max_stamina,
            action,
            home,
        } = self;
        // Destructured so that adding a field without hashing it fails to compile.
        id.checksum(h);
        name.checksum(h);
        team.checksum(h);
        position.checksum(h);
        velocity.checksum(h);
        facing.checksum(h);
        health.checksum(h);
        max_health.checksum(h);
        ki.checksum(h);
        max_ki.checksum(h);
        stamina.checksum(h);
        max_stamina.checksum(h);
        action.checksum(h);
        home.checksum(h);
    }
}

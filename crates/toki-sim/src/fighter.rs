use glam::Vec3;

use crate::InputState;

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

    pub fn apply_input(&mut self, input: &InputState, cam_forward: Vec3, cam_right: Vec3, dt: f32) {
        if input.guard {
            self.action = FighterAction::Guard;
            self.velocity *= 0.8;
            self.stamina = (self.stamina + 45.0 * dt).min(self.max_stamina);
            self.position += self.velocity * dt;
            return;
        }

        let wish = (cam_right * input.move_x + cam_forward * input.move_z + Vec3::Y * input.vertical)
            .clamp_length_max(1.0);

        let is_moving = wish.length_squared() > 0.01;
        let can_boost = input.boost && is_moving && self.stamina > 5.0;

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
}

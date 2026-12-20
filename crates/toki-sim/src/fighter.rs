use std::sync::Arc;

use glam::Vec3;

use crate::FIGHTER_HALF_HEIGHT;
use crate::checksum::{Checksum, StateHasher};
use crate::command::{BcmSet, BcmSlot, Command, CommandMob, CommandResult, FlickAssist};
use crate::input::{PlayerInput, buttons};
use crate::mob_action::{BacSet, MobAction, SLOT_BASE_IDS, slot};
use crate::pad::PadLayout;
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
    /// Input ring and BCM evaluator (`Mob +0x4e8`).
    pub command: Command,
    /// BAC timeline runner (`Mob +0x11d0`): the action the last command
    /// started.
    pub mob_action: MobAction,
}

/// What the fighter tells its [`Command`].
struct FighterMobView<'a> {
    facing: Vec3,
    has_target: bool,
    action: &'a MobAction,
}

impl CommandMob for FighterMobView<'_> {
    fn action_id(&self) -> i32 {
        self.action.action_id()
    }
    fn action_frame(&self) -> u32 {
        if self.action.is_active() {
            self.action.frame() as u32
        } else {
            0
        }
    }
    fn has_cancel_mask(&self, mask: u32) -> i32 {
        self.action.cancel_window_count(mask)
    }
    fn check_cancel_flag(&self, mask: u32, frame: i32) -> bool {
        self.action.is_active() && self.action.is_in_cancel_window(mask, frame)
    }
    fn has_lock_target(&self) -> bool {
        self.has_target
    }
    fn facing(&self) -> Vec3 {
        self.facing
    }
}

/// The action id a committed command starts. Skill BCMs already carry
/// absolute ids (`PatchBcmSkillOffsets`); the character BCM's ids are local
/// to `_PLAYER.bac`, so they get its slot base. The `Mob` code that does
/// this is not decompiled, so the base-BCM offset is inferred from the BAC
/// slot table.
pub fn command_action_id(result: &CommandResult) -> Option<i32> {
    let bac = result.bac_id()? as i32;
    Some(match result.node?.slot {
        BcmSlot::Base => bac + SLOT_BASE_IDS[slot::CHARA],
        BcmSlot::Skill(_) => bac,
    })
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
            command: Self::default_command(),
            mob_action: MobAction::new(Arc::new(BacSet::default())),
        }
    }

    fn default_command() -> Command {
        let mut command = Command::new(Arc::new(BcmSet::default()));
        command.set_pad_layout(Arc::new(PadLayout::xv2_default()));
        command
    }

    /// Sets this player's button layout and flick assist. Part of match
    /// setup: online, both peers must apply the same settings.
    pub fn set_controls(&mut self, layout: Arc<PadLayout>, flick_assist: FlickAssist) {
        self.command.set_pad_layout(layout);
        self.command.set_flick_assist(flick_assist);
    }

    /// Installs the character's command trees and returns to the root.
    pub fn set_bcm(&mut self, bcm: Arc<BcmSet>) {
        self.command.set_bcm(bcm);
        self.mob_action.stop();
    }

    /// Installs the character's BAC files and stops the current action.
    pub fn set_bac(&mut self, bac: Arc<BacSet>) {
        self.mob_action.set_bac(bac);
    }

    /// Advances the current action, samples input into the command ring and
    /// evaluates the BCM tree. A match starts its BAC action.
    pub fn update_command(&mut self, input: &PlayerInput, has_target: bool) {
        if self.mob_action.is_active() {
            self.mob_action.advance();
            if self.mob_action.is_finished() {
                // Stand-in for the `Mob` state machine, which returns to
                // neutral when an attack ends.
                self.mob_action.stop();
                self.command.reset_bcm_state();
            }
        }
        let view = FighterMobView {
            facing: self.facing,
            has_target,
            action: &self.mob_action,
        };
        self.command.update_input(input, &view);
        let result = self.command.update_command(&view);
        if result.is_valid()
            && let Some(id) = command_action_id(&result)
        {
            self.mob_action.start_action(id);
        }
    }

    /// Placeholder movement until `Mob` is ported (BAC movement items, when
    /// active, take over). Not
    /// XV2's numbers; only here so the sync test has motion to check. Reads
    /// the BCM bits the pad layout produced in [`Self::update_command`].
    pub fn apply_input(&mut self, input: &PlayerInput, dt: f32) {
        if self.mob_action.is_active() {
            // While an action plays, its BAC movement items and its
            // animation's root motion move the body.
            let local = self.mob_action.movement().map_or(Vec3::ZERO, |v| v * dt)
                + self.mob_action.root_motion();
            let delta = self.local_to_world(local);
            self.velocity = delta / dt;
            self.position += delta;
            return;
        }
        let bits = self.command.pad_output().buttons;
        let held = |b: u32| bits & b != 0;
        if held(buttons::GUARD) {
            self.action = FighterAction::Guard;
            self.velocity *= 0.8;
            self.stamina = (self.stamina + 45.0 * dt).min(self.max_stamina);
            self.position += self.velocity * dt;
            return;
        }

        let vertical = held(buttons::ASCEND) as i32 - held(buttons::DASH) as i32;
        let wish = (input.world_stick() + Vec3::Y * vertical as f32).clamp_length_max(1.0);

        let is_moving = wish.length_squared() > 0.01;
        let can_boost = held(buttons::BOOST_DASH) && is_moving && self.stamina > 5.0;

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

    /// Character space to world, with XV2's character axes: `-Z` forward,
    /// `+Y` up, and `+X` along `Y x facing` (the basis `Command` uses).
    pub fn local_to_world(&self, local: Vec3) -> Vec3 {
        let fwd = Vec3::new(self.facing.x, 0.0, self.facing.z).normalize_or(Vec3::Z);
        let right = Vec3::Y.cross(fwd);
        right * local.x + Vec3::Y * local.y - fwd * local.z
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
            command,
            mob_action,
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
        command.checksum(h);
        mob_action.checksum(h);
    }
}

use std::sync::Arc;

use glam::Vec3;

use crate::checksum::{Checksum, StateHasher};
use crate::command::{BcmSet, BcmSlot, Command, CommandMob, CommandResult, FlickAssist};
use crate::input::PlayerInput;
use crate::mob_action::{BacSet, MobAction, SLOT_BASE_IDS, slot};
use crate::mob_state::{
    ActivatorContext, MobShareState, activator_conditions_allow, activator_state_allows,
};
use crate::pad::PadLayout;
use crate::stage_mesh::Body;
use crate::terrain::Terrain;
use crate::{FIGHTER_HALF_HEIGHT, FIXED_DT};
use toki_formats::bcm::BcmEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Team {
    Alpha,
    Beta,
}

/// Core combatant state modeled after Xenoverse 2's battle parameters.
#[derive(Debug, Clone)]
pub struct Fighter {
    pub id: u32,
    pub name: &'static str,
    pub team: Team,
    pub position: Vec3,
    /// Size of the collision capsule (`Mob +0x300` / `+0x304`).
    pub body: Body,
    /// Size the battle camera follows the fighter by (`.bcs` header `+0x34`).
    pub view_height: f32,
    /// Size class the battle camera frames the fighter as (`Mob::Func0C8360`,
    /// the `.cms` entry's `+0x10`): 0 smallest, 5 and 6 giants.
    pub size_class: usize,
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
    /// `Mob` state machine (`Mob +0x15c0` and the share states).
    pub state: MobShareState,
    /// `Mob +0x54 & 0x30`: in the air (flying) rather than on the ground.
    pub airborne: bool,
    /// `Mob +0x1a90`: velocity the states set in code, world units per frame.
    pub move_velocity: Vec3,
    /// This tick's stick in world space (camera yaw applied), for the
    /// share states' move direction.
    pub stick_world: Vec3,
    /// Direction the action's BAC movement pushes along, when it is not
    /// the facing: locked-on flight faces the target but moves along the
    /// stick (its back / side clips all move along local `-Z`).
    pub move_heading: Option<Vec3>,
    /// Position of the lock-on target this tick (`Mob +0x2020`), if any.
    pub target: Option<Vec3>,
    /// Floor height under the fighter, from the last [`Self::constrain`].
    pub floor: f32,
    /// Spawn / anchor point (used by idle AI behaviors).
    pub home: Vec3,
    /// Input ring and BCM evaluator (`Mob +0x4e8`).
    pub command: Command,
    /// BAC timeline runner (`Mob +0x11d0`): the action the last command
    /// started.
    pub mob_action: MobAction,
    /// `{hit id, victim}` of every hit this action landed (`Mob +0x1d40`).
    pub hits_dealt: Vec<(u32, u32)>,
}

/// What the fighter tells its [`Command`].
pub(crate) struct FighterMobView<'a> {
    facing: Vec3,
    to_target: Option<Vec3>,
    airborne: bool,
    state: i32,
    /// The playing action as a share-state id (see `BacSet::share_base`).
    share_action: i32,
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
        self.to_target.is_some()
    }
    fn check_bcm_resources(&self, _slot: BcmSlot, resolved: &BcmEntry, _hold: bool) -> bool {
        let ctx = ActivatorContext {
            airborne: self.airborne,
            to_target: self.to_target,
        };
        activator_conditions_allow(resolved.cancel_flags, &ctx)
    }
    fn check_bcm_bac_entry(&self, states: u32, _entry: &BcmEntry) -> bool {
        activator_state_allows(states, self.state, self.share_action)
    }
    fn action_state(&self) -> i32 {
        self.state
    }
    fn flags_54(&self) -> u32 {
        if self.airborne { 0x10 } else { 0 }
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
            body: Body::default(),
            view_height: 1.0,
            size_class: 2,
            velocity: Vec3::ZERO,
            facing: Vec3::NEG_Z,
            health: 20_000.0,
            max_health: 20_000.0,
            ki: 300.0,
            max_ki: 500.0,
            stamina: 500.0,
            max_stamina: 500.0,
            state: MobShareState::default(),
            airborne: false,
            move_velocity: Vec3::ZERO,
            stick_world: Vec3::ZERO,
            move_heading: None,
            target: None,
            floor: 0.0,
            home: position,
            command: Self::default_command(),
            mob_action: MobAction::new(Arc::new(BacSet::default())),
            hits_dealt: Vec::new(),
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
        self.hits_dealt.clear();
    }

    /// Installs the character's BAC files and stops the current action.
    pub fn set_bac(&mut self, bac: Arc<BacSet>) {
        self.mob_action.set_bac(bac);
        self.hits_dealt.clear();
    }

    pub(crate) fn mob_view(&self) -> FighterMobView<'_> {
        FighterMobView {
            facing: self.facing,
            to_target: self.target.map(|t| t - self.position),
            airborne: self.airborne,
            state: self.state.id as i32,
            share_action: self.mob_action.action_id() - self.mob_action.bac().share_base,
            action: &self.mob_action,
        }
    }

    /// One tick of `Mob`'s update: advances the current action, samples
    /// input into the command ring and evaluates the BCM tree. A matched
    /// command starts its action (the skill state); otherwise the current
    /// state runs. `target` is the lock-on target's position.
    pub fn update_command(&mut self, input: &PlayerInput, target: Option<Vec3>) {
        self.target = target;
        self.stick_world = input.world_stick();
        if self.mob_action.is_active() {
            self.mob_action.advance();
        }
        let view = FighterMobView {
            facing: self.facing,
            to_target: target.map(|t| t - self.position),
            airborne: self.airborne,
            state: self.state.id as i32,
            share_action: self.mob_action.action_id() - self.mob_action.bac().share_base,
            action: &self.mob_action,
        };
        self.command.update_input(input, &view);
        let result = self.command.update_command(&view);
        if result.is_valid()
            && let Some(id) = command_action_id(&result)
        {
            self.enter_skill(id);
        } else {
            self.update_state(FIXED_DT);
        }
    }

    /// Moves the body by this tick's action (BAC movement items and
    /// animation root motion, in character space) plus the velocity the
    /// state set.
    pub fn apply_input(&mut self, _input: &PlayerInput, dt: f32) {
        let movement = self.mob_action.movement().unwrap_or(Vec3::ZERO);
        let movement = match self.move_heading {
            Some(heading) => Self::local_to_world_along(heading, movement),
            None => self.local_to_world(movement),
        };
        let delta =
            movement + self.local_to_world(self.mob_action.root_motion()) + self.move_velocity;
        self.velocity = delta / dt;
        self.position += delta;
    }

    /// Character space to world, with XV2's character axes: `-Z` forward,
    /// `+Y` up, and `+X` along `facing x Y` (the rotation that takes `-Z`
    /// to the facing; `Command` uses the same basis).
    pub fn local_to_world(&self, local: Vec3) -> Vec3 {
        Self::local_to_world_along(self.facing, local)
    }

    /// [`Self::local_to_world`] with `forward` in place of the facing.
    pub fn local_to_world_along(forward: Vec3, local: Vec3) -> Vec3 {
        let fwd = Vec3::new(forward.x, 0.0, forward.z).normalize_or(Vec3::Z);
        let right = fwd.cross(Vec3::Y);
        right * local.x + Vec3::Y * local.y - fwd * local.z
    }

    /// Moves the body from `from` to its current position as far as the
    /// stage allows, and keeps it below the ceiling and inside the arena.
    pub fn constrain(&mut self, from: Vec3, terrain: &Terrain, arena_radius: f32, ceiling: f32) {
        let to_feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
        let mut to = self.position;
        if !self.airborne {
            // On foot the floor sets the height; an action's own vertical
            // motion does not lift the body off it.
            to.y = from.y;
        }
        let moved = terrain.move_body(from - to_feet, to - to_feet, self.body, self.airborne);
        self.floor = moved.floor;
        self.position = moved.feet + to_feet;
        if moved.feet.y <= moved.floor {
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

impl Checksum for Body {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { height, radius } = self;
        height.checksum(h);
        radius.checksum(h);
    }
}

impl Checksum for Fighter {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            id,
            name,
            team,
            position,
            body,
            view_height,
            size_class,
            velocity,
            facing,
            health,
            max_health,
            ki,
            max_ki,
            stamina,
            max_stamina,
            state,
            airborne,
            move_velocity,
            stick_world,
            move_heading,
            target,
            floor,
            home,
            command,
            mob_action,
            hits_dealt,
        } = self;
        // Destructured so that adding a field without hashing it fails to compile.
        id.checksum(h);
        name.checksum(h);
        team.checksum(h);
        position.checksum(h);
        body.checksum(h);
        view_height.checksum(h);
        size_class.checksum(h);
        velocity.checksum(h);
        facing.checksum(h);
        health.checksum(h);
        max_health.checksum(h);
        ki.checksum(h);
        max_ki.checksum(h);
        stamina.checksum(h);
        max_stamina.checksum(h);
        state.checksum(h);
        airborne.checksum(h);
        move_velocity.checksum(h);
        stick_world.checksum(h);
        move_heading.checksum(h);
        target.checksum(h);
        floor.checksum(h);
        home.checksum(h);
        command.checksum(h);
        mob_action.checksum(h);
        hits_dealt.len().checksum(h);
        for (id, victim) in hits_dealt {
            id.checksum(h);
            victim.checksum(h);
        }
    }
}

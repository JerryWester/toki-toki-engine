//! Rollback-safe battle VFX observer (`MobAction::vf13`, `MobAction::vf29`,
//! `MobShareStateBoostDash`, `Mob::Func0E2620`, `Mob::Func0E1C30`).
//!
//! Watches [`BattleWorld`] read-only each rendered frame without ever mutating
//! simulation state, translating BAC Type `0x08` effects, BAC Type `0x13` &
//! boost-dash auras (`aura_setting.aur` + `BTL_AURA.eepk`), `#BDM` hit /
//! guard / stamina-break effects, and the effects of shots (`Shot::BsaRunner`) into
//! [`VfxSystem`] calls.
//!
//! Left out: the effects that go on while a status lasts (`Mob::m_hitEffects28d0`), and the
//! hits of giants.

use std::collections::{HashMap, VecDeque};

use glam::{EulerRot, Mat4, Quat, Vec3};
use toki_formats::aur::{AurFile, aura_screen_effect, aura_type, form_aura};
use toki_formats::bac::{BacAuraEffect, BacEffect, BacEffectHold, BacPostEffect, BacTypeItems};
use toki_formats::bdm::BdmSubEntry;
use toki_formats::chara_stats::Assist;
use toki_formats::collision::layer;
use toki_formats::stage::StageEffectDef;
use toki_formats::super_soul::EffectId;
use toki_sim::forms::kind;
use toki_sim::mob_action::Trigger;
use toki_sim::mob_state::MobStateId;
use toki_sim::status::Statuses;
use toki_sim::{BattleWorld, Fighter, Shot, ShotEffect, ShotEvent, Surface};

use crate::screen_effect::{Anchor, ScreenEffects};
use crate::vfx::STAGE_BANK;
use crate::vfx::effect::{VfxCamera, VfxOwnerState, VfxRng, quat_from_basis};
use crate::vfx::{EffectGround, PlayVfxParams, VfxSystem};

/// Body bone slots (`Chara::m_node_slot4e0`, matching `toki-sim/src/pose.rs`).
const SLOT_BONES: [&str; 35] = [
    "b_C_Base",
    "b_C_Chest",
    "b_C_Head",
    "b_C_Neck1",
    "b_C_Pelvis",
    "b_C_Spine1",
    "b_C_Spine2",
    "b_R_Hand",
    "b_L_Hand",
    "b_R_Elbow",
    "b_L_Elbow",
    "b_R_Shoulder",
    "b_L_Shoulder",
    "b_R_Foot",
    "b_L_Foot",
    "b_R_Knee",
    "b_L_Knee",
    "g_C_Head",
    "g_C_Pelvis",
    "g_L_Foot",
    "g_L_Hand",
    "g_R_Foot",
    "g_R_Hand",
    "g_x_CAM",
    "g_x_LND",
    "h_L_Thumb3",
    "h_L_Index3",
    "h_L_Middle3",
    "h_L_Ring3",
    "h_L_Pinky3",
    "h_R_Thumb3",
    "h_R_Index3",
    "h_R_Middle3",
    "h_R_Ring3",
    "h_R_Pinky3",
];

/// `MobCharge::Step`: the effect of a charged attack (`kChargeEffect`), and how many frames into
/// the charge it shows (`kChargeEffectFrame`).
const CHARGE_EFFECT: u32 = 8;
const CHARGE_EFFECT_FRAME: i32 = 6;

/// `Mob`'s update: the effect while the button of a ki blast is held, and its package.
const HOLD_EFFECT: u32 = 0x11;
const HOLD_PACKAGE: (i16, i32) = (0, 2);
/// `BTL_CMN`, the package of the effects of buffs.
const BUFF_PACKAGE: (i16, i32) = (0, 0);

/// The common effects, and those for the statuses of Super Souls and skills.
const COMMON: (i16, i32) = (0, 0);
const STATUS_PACKAGE: (i16, i32) = (0, 6);

/// The candy that a fighter is turned into, and the puffs before and after
/// (`MobPlayStatusVfx` and `BadStatusCandy::End`).
const CANDY: u32 = 0x4D;
const CANDY_BEGINS: u32 = 0x4E;
const CANDY_ENDS: u32 = 0x4F;

/// What bursts when a sealed awoken skill works again.
const SEAL_ENDS: u32 = 0x15;

/// The edge of the player's screen in the second stage of "The Power
/// to Overcome" (`Mob::SetEffect29`).
const OVERCOME_EFFECT: u32 = 0x29;

/// Around a fallen fighter whom the player can help up, while nobody does and while its gauge
/// fills (`Mob::Func0EB3B0`), and their size (the .psc value at `Mob +0xb0 +0xf4`, the same for
/// every character: the square of how near one must be to help).
const FALLEN: u32 = 0x19;
const HELPED_UP: u32 = 0x1A;
const FALLEN_SCALE: f32 = 5.0;

/// On a fighter that is out and assists an ally, and on that ally, by its
/// kind (`Mob::ShowSupport`).
fn assist_effects(assist: Assist) -> [u32; 2] {
    match assist {
        Assist::Ki(_) => [0x1d7, 0x1e1],
        Assist::Stamina(_) => [0x1d8, 0x1e2],
        Assist::Health(_) => [0x1d6, 0x1e0],
        Assist::Defence(_) => [0x1da, 0x1e4],
        Assist::Attack(_) => [0x1d9, 0x1e3],
        Assist::Speed(_) => [0x1db, 0x1e5],
    }
}

/// Ticks until they start again. They end when there was no assist for as long.
const ASSIST_TICKS: u64 = 8;
/// How long after that their owners stay, for what still fades.
const ASSIST_FADE_TICKS: u64 = 120;

/// Whether the viewer gets to see this effect of a fighter's move. Some are only for the fighter's
/// own player (`Mob::IsLocalPlayer` in `MobAction::vf13`), such as the red line of Beast.
fn is_for(item: &BacEffect, viewer: Option<u32>, fighter: u32) -> bool {
    item.flags & 0x80 == 0 || viewer == Some(fighter)
}

/// What shows around the fighter while it waits to be helped up by the viewer's side. `before` is
/// how full its gauge was a moment ago.
fn fallen_effect(
    world: &BattleWorld,
    viewer: Option<u32>,
    fighter: &Fighter,
    before: f32,
) -> Option<u32> {
    let is_with = |id| {
        let mut team = world.fighters.iter().filter(|f| f.team == fighter.team);
        team.any(|f| Some(f.id) == id)
    };
    let has_ally = (world.fighters.iter()).any(|f| f.id != fighter.id && f.team == fighter.team);
    let is_waiting = is_with(viewer) && has_ally && fighter.needs_help() && fighter.is_down();
    is_waiting.then_some(if fighter.stats.revival != before {
        HELPED_UP
    } else {
        FALLEN
    })
}

/// Ticks that each of several marks over a head shows.
const MARK_TICKS: u64 = 128;

/// The marks over the head for what lasts, in turn (`MobObj11A8::Func11D720`).
/// That of a sealed skill goes before all others.
fn mark_of(statuses: &Statuses, ticks: u64) -> Option<((i16, i32), u32)> {
    if statuses.is_sealed() {
        return Some((STATUS_PACKAGE, 0x14));
    }
    let marks = [
        (statuses.is_poisoned(), 0x42),
        (statuses.is_immune_to_poison(), 0x41),
        (statuses.is_slowed(), 0x4B),
        (statuses.is_immune_to_slowness(), 0x4C),
        (statuses.is_provoked(), 0x49),
    ];
    let on = || marks.iter().filter(|(on, _)| *on);
    let turn = (ticks / MARK_TICKS) as usize % on().count().max(1);
    on().nth(turn).map(|&(_, effect)| (COMMON, effect))
}

/// The state that keeps the effects of a hit of this kind on
/// (the table at 0x140f6c450).
fn holding_state(damage_type: u16) -> Option<MobStateId> {
    Some(match damage_type {
        0x0E => MobStateId::ShockDamage,
        0x0F => MobStateId::SleepDamage,
        0x10 => MobStateId::ParalysisDamage,
        0x11 => MobStateId::StopDamage,
        0x1F => MobStateId::TimeStopDamage,
        _ => return None,
    })
}

/// The spark of two blows that clash, one of the common effects.
const CLASH_EFFECT: u32 = 5;

/// The bank that names a skill by its id (`Vfx::Manager::FindEntry`).
const SKILL_BANK: i16 = 3;

/// Shots own effects under their own ids, away from those of the fighters.
const SHOT_OWNER: u32 = 0x8000_0000;

/// Owner ids of the objects of the stage: this and their place in the list.
const STAGE_OWNER: u32 = 0x4000_0000;
/// With twice the giver's place in the list of fighters, and 1 more for the
/// one that gets something.
const ASSIST_OWNER: u32 = 0x2000_0000;

/// The bank of the effects that the objects of a stage show.
pub const STAGE_OBJECT_BANK: i16 = 11;

/// The nodes of a shot (`Shot::Actor::GetBoneNodeIndex`). All of them are where the shot is.
const SHOT_NODES: [&str; 6] = ["ROOT", "TRS", "NULL_0", "NULL_1", "NULL_2", "NULL_3"];

/// How far a rollback goes back at most, in ticks, with room to spare.
const ROLLBACK_TICKS: u64 = 16;

/// How much stronger than its file says the light of a Super Saiyan's aura falls on fighters.
///
/// Measured, not read: in five screenshots of the unmodified game, Goku's clothes get a light of
/// the aura's colour, of a strength of 1.3, where the file of the light says 0.50 to 0.55. What
/// makes it stronger in the game is not known, nor whether it holds for other forms.
const SUPER_SAIYAN_LIGHT: f32 = 2.5;

/// The aura of a boost or, without one, of a transformation.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ShownAura {
    is_boost: bool,
    /// The preset of `aura_setting.aur`.
    preset: u32,
}

/// The aura that belongs to a character in its costume.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct OwnAura {
    /// The preset of `aura_setting.aur`.
    preset: u32,
    /// It shows all the time and not only with a boost or transformation (`+0xc` in the class
    /// at `Mob +0xa00`).
    is_lasting: bool,
}

/// The aura of a fighter that has `own` as its own one.
///
/// The states that a status holds it in have none (0x140102810).
fn aura_of(fighter: &Fighter, own: OwnAura) -> Option<ShownAura> {
    if fighter.state.id.holds() {
        return None;
    }
    let is_boost = fighter.has_boost_aura();
    (is_boost || own.is_lasting || fighter.form().is_some()).then(|| ShownAura {
        is_boost,
        preset: aura_preset(fighter, own.preset),
    })
}

fn aura_preset(fighter: &Fighter, own: u32) -> u32 {
    let form = fighter.form().and_then(|f| form_aura(f.kind()));
    form.unwrap_or(own)
}

/// Whether it is the aura of Super Saiyan 1, 2 or 3 at rest.
fn has_strong_light(aura: ShownAura) -> bool {
    let of_form = |kind| form_aura(kind) == Some(aura.preset);
    !aura.is_boost && (0..=2).any(of_form)
}

/// The effects to stop and those to start when one aura takes the place of
/// another, as kinds of `aura_type` with their presets (0x1401023a0,
/// 0x1401025c0, 0x1401028a0, 0x140102950).
fn aura_change(old: Option<ShownAura>, new: Option<ShownAura>) -> [Vec<(u32, usize)>; 2] {
    use aura_type::*;
    let (mut stops, mut starts) = (Vec::new(), Vec::new());
    if let Some(ShownAura { is_boost, preset }) = old {
        if is_boost {
            stops.extend([(preset, BOOST_LOOP), (preset, BOOST_START)]);
        } else {
            stops.extend([(preset, HENSHIN_START), (preset, KIAI_CHARGE)]);
        }
        let boosts = new.is_some_and(|n| n.is_boost);
        if is_boost {
            starts.push((preset, BOOST_END));
        } else if !boosts {
            starts.push((preset, HENSHIN_END));
        }
    }
    if let Some(ShownAura { is_boost, preset }) = new {
        if is_boost {
            starts.extend([(preset, BOOST_START), (preset, BOOST_LOOP)]);
        } else {
            starts.push((preset, HENSHIN_START));
        }
    }
    [stops, starts]
}

/// The effects of an aura that come and go with the body of the fighter.
fn aura_parts(aura: ShownAura) -> [(u32, usize); 2] {
    use aura_type::*;
    let ShownAura { is_boost, preset } = aura;
    if is_boost {
        [(preset, BOOST_START), (preset, BOOST_LOOP)]
    } else {
        [(preset, HENSHIN_START), (preset, KIAI_CHARGE)]
    }
}

#[derive(Debug, Clone)]
struct WatchedFighter {
    /// It takes no part in the battle, so nothing plays on it.
    is_away: bool,
    action_id: i32,
    last_frame: i32,
    /// The aura that is on (the class at `Mob +0xa00`).
    aura: Option<ShownAura>,
    /// It is hidden with the body (the reverse of `+0x1c` there).
    aura_unseen: bool,
    /// The effect of the current charge has been shown (`MobCharge::m_isEffectDue30`).
    charge_shown: bool,
    /// The effect of a held ki blast button is on (`Mob +0x1a50`).
    hold_effect_on: bool,
    /// The effect of a buff that is on (`MobObj11A8`, `Mob +0x11a8`).
    buff_effect: Option<u32>,
    /// The same of its Super Soul, and how many of that's effects have
    /// started.
    /// Of its Super Soul and of its race.
    soul_effects: [Option<EffectId>; 2],
    soul_starts: u32,
    /// The state now, and the effects of hits that go on while it lasts
    /// (`Mob +0x28d0`).
    state: Option<MobStateId>,
    held_effects: Vec<((i16, i32), u32)>,
    held_in: Option<MobStateId>,
    /// It is candy, and the effect for it is on.
    is_candy: bool,
    candy_effect_on: bool,
    /// The mark over the head, and since when there have been any.
    mark: Option<((i16, i32), u32)>,
    marks_since: Option<u64>,
    is_sealed: bool,
    overcome_effect_on: bool,
    /// The effect around the fallen fighter, and how full its gauge was then.
    fallen_effect: Option<u32>,
    /// The last assist that showed.
    assist: Option<ShownAssist>,
    revival: f32,
    /// How often the state had changed (`MobShareState::changes`), for the last ticks.
    state_changes: VecDeque<(u64, u32)>,
    /// The last ticks whose new state ended all effects.
    ended_ticks: VecDeque<u64>,
    /// The last spark of a clash that was shown: the state it belongs to, and its number there.
    clash_spark: Option<(u32, u32)>,
    /// Where one is to show with the next frame that is drawn.
    clash_due: Option<Vec3>,
    /// The effects end with the next frame that is drawn.
    effects_end: bool,
    own_aura: OwnAura,
    chara_vfx_id: i32,
    /// Both for each character that the fighter can be, by the stage of its
    /// awoken skill or `None` for itself.
    charas: Vec<(Option<i16>, OwnAura, i32)>,
}

/// An assist whose effects show.
#[derive(Debug, Clone, Copy)]
struct ShownAssist {
    /// The place of the ally in the list of fighters.
    target: usize,
    /// The tick at which they start again or end.
    until: u64,
    is_on: bool,
}

/// The owner of an assist's effects, `part` 0 on the giver and 1 on the ally.
fn assist_owner(giver: usize, part: usize) -> u32 {
    ASSIST_OWNER + (2 * giver + part) as u32
}

impl WatchedFighter {
    /// Takes the effects of the character that the fighter is now.
    fn become_chara(&mut self, stage: Option<i16>) {
        let found = self.charas.iter().find(|(s, ..)| *s == stage);
        if let Some(&(_, own_aura, chara_vfx_id)) = found {
            (self.own_aura, self.chara_vfx_id) = (own_aura, chara_vfx_id);
        }
    }
}

impl Default for WatchedFighter {
    fn default() -> Self {
        Self {
            action_id: -1,
            last_frame: -1,
            aura: None,
            aura_unseen: false,
            charge_shown: false,
            hold_effect_on: false,
            buff_effect: None,
            soul_effects: [None; 2],
            soul_starts: 0,
            state: None,
            held_effects: Vec::new(),
            held_in: None,
            is_candy: false,
            candy_effect_on: false,
            mark: None,
            marks_since: None,
            is_sealed: false,
            overcome_effect_on: false,
            fallen_effect: None,
            assist: None,
            revival: 0.0,
            state_changes: VecDeque::new(),
            ended_ticks: VecDeque::new(),
            clash_spark: None,
            clash_due: None,
            effects_end: false,
            own_aura: OwnAura::default(),
            is_away: false,
            chara_vfx_id: -1,
            charas: Vec::new(),
        }
    }
}

/// Observes `BattleWorld` and dispatches accurate Xenoverse 2 VFX events.
pub struct BattleVfxObserver {
    /// The fighter of the player who looks, by [`Fighter::id`].
    pub viewer: Option<u32>,
    /// The screen effects of moves.
    pub(crate) screen: ScreenEffects,
    aur: Option<AurFile>,
    stage_vfx_id: i32,
    stage_effects: Vec<StageEffectDef>,
    /// `stage_effects` have yet to start.
    stage_effects_due: bool,
    /// The kind of ground that counts as none here ([`plain_ground`]).
    plain_ground: Option<u32>,
    last_tick: Option<u64>,
    /// Ticks that the effects have yet to go.
    owed: f32,
    watched: HashMap<u32, WatchedFighter>,
    rng: VfxRng,
    /// The last tick whose hits are in `hits`.
    noted_tick: Option<u64>,
    hits: Vec<NotedHit>,
    shots: Vec<NotedShotEvent>,
    in_flight: ShotEffects,
    /// All effects but the stage's end with the next frame that is drawn.
    all_end: bool,
    /// The shot events of the last ticks, by tick.
    shown_shots: VecDeque<(u64, ShotEventKey)>,
    /// The packages that ids of skills stand for.
    skill_packages: HashMap<i32, (i16, i32)>,
}

/// The effects that the shots in flight have started, to start them again after a jump to that
/// time.
#[derive(Debug, Clone, Default)]
pub struct ShotEffects(Vec<NotedShotEvent>);

/// What a shot did, taken down in its tick.
#[derive(Debug, Clone)]
struct NotedShotEvent {
    event: ShotEvent,
    /// Where the shot was. Several ticks can pass before the next frame is drawn, and effects
    /// that do not move along stay where they started.
    shot: Option<VfxOwnerState>,
    /// The fighter that shot.
    fighter: Option<u32>,
    ground: f32,
    surface: Option<EffectGround>,
}

/// Tells the events of a tick that a rollback runs again from those that are new: the shot, the
/// kind of event, and the effect.
type ShotEventKey = (u32, u8, (i16, i16, i16));

fn shot_event_key(event: &ShotEvent) -> ShotEventKey {
    let key = |e: &ShotEffect| (e.bank, e.package_id, e.effect_id);
    match event {
        ShotEvent::EffectStart { shot, effect, .. } => (*shot, 0, key(effect)),
        ShotEvent::EffectHold {
            shot,
            bank,
            package_id,
            effect_id,
            ..
        } => (*shot, 1, (*bank, *package_id, *effect_id)),
        ShotEvent::Contact { shot, effect, .. } => (*shot, 2, key(effect)),
        ShotEvent::Over { shot } => (*shot, 3, (0, 0, 0)),
    }
}

/// What the effects of the shots follow (`Shot::ShotVfxOwner`).
pub fn shot_owners(world: &BattleWorld) -> impl Iterator<Item = (u32, VfxOwnerState)> {
    world.shots.iter().map(|shot| {
        let owner = shot_owner(shot, ground_below(world, shot.position));
        (SHOT_OWNER | shot.id, owner)
    })
}

fn shot_owner(shot: &Shot, ground_height: f32) -> VfxOwnerState {
    // The nodes are at the head of a beam, everything else is at its start.
    let node = Mat4::from_mat3_translation(shot.axes, shot.position);
    VfxOwnerState {
        world_matrix: Mat4::from_mat3_translation(shot.axes, shot.base),
        // `ShotVfxOwner` leaves this one as `IVfxOwner` has it.
        rotation: Quat::IDENTITY,
        position: shot.position,
        forward: shot.prev_direction,
        up: Vec3::NEG_Y,
        ground_height,
        scale: Vec3::new(1.0, 1.0, shot.reach()),
        time_scale: shot.step(),
        bones: SHOT_NODES.map(|name| (name.to_owned(), node)).into(),
        bone_offsets: vec![Vec3::ZERO; SHOT_NODES.len()],
    }
}

fn stage_owner(transform: Mat4) -> VfxOwnerState {
    let place = transform.w_axis.truncate();
    VfxOwnerState {
        world_matrix: transform,
        rotation: quat_from_basis(transform),
        position: place,
        forward: transform.z_axis.truncate().normalize_or(Vec3::Z),
        up: Vec3::Y,
        ground_height: place.y,
        scale: Vec3::ONE,
        time_scale: 1.0,
        bones: Vec::new(),
        bone_offsets: Vec::new(),
    }
}

/// The ground that an effect finds (`EffectCastRay`): up to two metres above or below, or else
/// too far down for effects on the ground.
fn ground_below(world: &BattleWorld, place: Vec3) -> f32 {
    let reach = Vec3::Y * 2.0;
    world
        .terrain
        .ray_hits(place + reach, place - reach, |l| l == layer::GROUND)
        .first()
        .map_or(place.y - 3.0, |hit| hit.point.y)
}

/// The kind of ground that a stage's effects take for the first one (exe 0x140969653). The kinds
/// of the effects there would otherwise run into the next ones.
fn plain_ground(stage_code: &str) -> Option<u32> {
    match stage_code {
        "BFrck" | "BFrcn" | "BFceb" | "BFund" => Some(10),
        "BFcel" => Some(13),
        _ => None,
    }
}

/// The surface at `height` as the effects of the stage see it (`Vfx::ManagerEntry::Dispatch`).
fn effect_ground(surface: Surface, height: f32, plain: Option<u32>) -> EffectGround {
    let is_ground = surface.layer == layer::GROUND;
    let kind = if is_ground && plain == Some(surface.material) {
        0
    } else {
        surface.material
    };
    EffectGround {
        height: (is_ground || surface.layer == layer::WATER).then_some(height),
        kind,
    }
}

/// The first surface up to two metres above or below a place.
fn ground_near(world: &BattleWorld, place: Vec3, plain: Option<u32>) -> Option<EffectGround> {
    let reach = Vec3::Y * 2.0;
    let hits = (world.terrain).ray_hits(place + reach, place - reach, layer::stops_effects);
    let hit = hits.first()?;
    Some(effect_ground(hit.surface(), hit.point.y, plain))
}

/// What the effects of a hit need, taken down in the tick of the hit.
#[derive(Debug, Clone, Copy)]
struct NotedHit {
    attacker: u32,
    victim: u32,
    point: Vec3,
    direction: Vec3,
    /// The victim's armour took the hit.
    armored: bool,
    /// The victim's barrier ended the shot.
    reflected: bool,
    just_guarded: bool,
    /// The guard of the victim broke or, after a Just Guard, that of the attacker.
    guard_broken: bool,
    /// Health of the victim in percent.
    health: f32,
    /// What is under the point of the hit, and under the victim.
    ground: [Option<EffectGround>; 2],
    data: Option<BdmSubEntry>,
}

impl Default for BattleVfxObserver {
    fn default() -> Self {
        Self {
            viewer: None,
            screen: ScreenEffects::default(),
            aur: None,
            stage_vfx_id: -1,
            stage_effects: Vec::new(),
            stage_effects_due: false,
            plain_ground: None,
            last_tick: None,
            owed: 0.0,
            watched: HashMap::new(),
            rng: VfxRng(0xBADC_0FFE),
            noted_tick: None,
            hits: Vec::new(),
            shots: Vec::new(),
            in_flight: ShotEffects::default(),
            all_end: false,
            shown_shots: VecDeque::new(),
            skill_packages: HashMap::new(),
        }
    }
}

impl BattleVfxObserver {
    pub fn set_aur(&mut self, aur: AurFile) {
        self.aur = Some(aur);
    }

    pub fn set_stage(&mut self, code: &str, vfx_id: i32) {
        self.stage_vfx_id = vfx_id;
        self.plain_ground = plain_ground(code);
    }

    /// The effects that the objects of the stage show. They start with the next tick, and again
    /// after each [`Self::reset`].
    pub fn set_stage_effects(&mut self, effects: Vec<StageEffectDef>) {
        self.stage_effects = effects;
        self.stage_effects_due = true;
    }

    /// The objects of the stage, for their effects (`StageVfxOwner`).
    pub fn stage_owners(&self) -> impl Iterator<Item = (u32, VfxOwnerState)> {
        (STAGE_OWNER..)
            .zip(&self.stage_effects)
            .map(|(id, e)| (id, stage_owner(e.transform)))
    }

    fn play_stage_effects(
        &mut self,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        if !std::mem::take(&mut self.stage_effects_due) {
            return;
        }
        for (owner_id, stage) in (STAGE_OWNER..).zip(&self.stage_effects) {
            let place = stage.transform.w_axis.truncate();
            let package = stage.effect.package.map_or(self.stage_vfx_id, i32::from);
            let params = PlayVfxParams {
                bank: STAGE_OBJECT_BANK,
                package_id: package,
                effect_id: stage.effect.effect_id,
                owner_id: Some(owner_id),
                place,
                direction: stage.transform.z_axis.truncate(),
                extra_euler: Vec3::ZERO,
                ground_height: place.y,
                ..PlayVfxParams::default()
            };
            vfx.play(&params, owners, camera);
        }
    }

    /// Configures a fighter's aura preset (looked up via `aura_setting.aur`) and
    /// optional character `.eepk` ID in `vfx_spec.ers` group `2`: its own, or those of the
    /// character that `stage` of its awoken skill turns it into.
    pub fn register_fighter(
        &mut self,
        fighter_id: u32,
        stage: Option<i16>,
        chara_cms_id: u32,
        costume: u32,
        chara_vfx_id: i32,
    ) {
        let own_aura = self.aur.as_ref().map_or(OwnAura::default(), |a| OwnAura {
            preset: a.aura_id_for_chara(chara_cms_id, costume).unwrap_or(0),
            is_lasting: a.has_lasting_aura(chara_cms_id, costume),
        });
        let entry = self.watched.entry(fighter_id).or_default();
        entry.charas.retain(|(s, ..)| *s != stage);
        entry.charas.push((stage, own_aura, chara_vfx_id));
        entry.become_chara(None);
    }

    /// Tells which package belongs to the skill with the id `skill_id`.
    pub fn register_skill(&mut self, skill_id: i32, package: (i16, i32)) {
        self.skill_packages.insert(skill_id, package);
    }

    pub fn reset(&mut self) {
        self.stage_effects_due = true;
        self.screen.reset();
        self.last_tick = None;
        self.owed = 0.0;
        self.noted_tick = None;
        self.all_end = false;
        self.forget_effects();
        for w in self.watched.values_mut() {
            w.soul_starts = 0;
        }
    }

    /// Forgets which effects the fighters and their shots have.
    fn forget_effects(&mut self) {
        self.hits.clear();
        self.shots.clear();
        self.in_flight.0.clear();
        self.shown_shots.clear();
        for w in self.watched.values_mut() {
            w.action_id = -1;
            w.last_frame = -1;
            w.aura = None;
            w.charge_shown = false;
            w.hold_effect_on = false;
            w.buff_effect = None;
            w.soul_effects = [None; 2];
            w.held_effects.clear();
            w.held_in = None;
            w.is_candy = false;
            w.candy_effect_on = false;
            w.mark = None;
            w.is_sealed = false;
            w.overcome_effect_on = false;
            w.fallen_effect = None;
            w.assist = None;
            w.state_changes.clear();
            w.ended_ticks.clear();
            w.effects_end = false;
            w.clash_spark = None;
            w.clash_due = None;
        }
    }

    pub fn shot_effects(&self) -> &ShotEffects {
        &self.in_flight
    }

    /// [`Self::reset`] for a jump to a time that had these [`Self::shot_effects`]. They start
    /// again with the next tick.
    pub fn jump(&mut self, shots: ShotEffects) {
        self.reset();
        self.shots.clone_from(&shots.0);
        self.in_flight = shots;
    }

    /// Takes down the hits and shots of a tick for the next frame that is drawn. Without it, only
    /// those of the last tick before each frame show their effects.
    pub fn note_tick(&mut self, world: &BattleWorld) {
        if world.demo.as_ref().is_some_and(|d| d.clears_the_stage()) {
            self.forget_effects();
            self.all_end = true;
        }
        self.note_shots(world);
        self.note_states(world);
        // A tick that a rollback runs again has shown its hits already.
        if self.noted_tick.is_some_and(|noted| world.tick <= noted) {
            return;
        }
        self.noted_tick = Some(world.tick);
        for resolved in &world.resolved_hits {
            let Some(hit) = world.hits.iter().find(|h| {
                h.hit_id == resolved.hit_id
                    && h.attacker == resolved.attacker
                    && h.victim == resolved.victim
            }) else {
                continue;
            };
            let (Some(attacker), Some(victim)) = (
                world.fighters.get(hit.attacker),
                world.fighters.get(hit.victim),
            ) else {
                continue;
            };
            // `Mob::Func0E2620`: a counter catches a hit without an effect.
            if resolved.super_armored && victim.is_countering() {
                continue;
            }
            let data = world
                .hit_bdm(hit)
                .and_then(|bdm| bdm.find(resolved.bdm_entry_id))
                .and_then(|e| e.sub_entries.get(usize::from(hit.bdm_state)))
                .copied();
            self.hits.push(NotedHit {
                attacker: attacker.id,
                victim: victim.id,
                point: hit.point,
                direction: hit.direction,
                armored: resolved.super_armored,
                reflected: resolved.reflected,
                just_guarded: resolved.just_guarded,
                guard_broken: resolved.guard_broken,
                health: if victim.max_health > 0.0 {
                    victim.health / victim.max_health * 100.0
                } else {
                    0.0
                },
                ground: [hit.point, victim.position]
                    .map(|place| ground_near(world, place, self.plain_ground)),
                data,
            });
        }
    }

    /// Takes down which fighters lose their effects because of a new state (`Mob::SetupState`).
    /// A tick that a rollback runs again does so only if it did not before.
    fn note_states(&mut self, world: &BattleWorld) {
        let tick = world.tick;
        for fighter in &world.fighters {
            let state = &fighter.state;
            let w = self.watched.entry(fighter.id).or_default();
            w.state = Some(state.id);
            w.become_chara(fighter.form().and_then(|f| f.chara()));
            w.state_changes
                .retain(|&(t, _)| t < tick && t + ROLLBACK_TICKS >= tick);
            w.ended_ticks.retain(|t| t + ROLLBACK_TICKS >= tick);
            let was_seen = !w.state_changes.is_empty();
            let changed = (w.state_changes.back()).is_some_and(|&(_, n)| n != state.changes);
            w.state_changes.push_back((tick, state.changes));
            if changed && state.id.ends_effects(state.prev_id) && !w.ended_ticks.contains(&tick) {
                w.ended_ticks.push_back(tick);
                w.effects_end = true;
            }
            if let Some(clash) = fighter.clash() {
                let spark = Some((state.changes, clash.sparks));
                if w.clash_spark < spark {
                    w.clash_spark = spark;
                    // After a jump into a clash its spark is over.
                    w.clash_due = was_seen.then_some(clash.spark_at);
                }
            }
        }
    }

    /// Takes down what the shots did. In a tick that a rollback runs again, only what has not
    /// been shown yet counts: a shot lasts, so one that the prediction missed must still get its
    /// effects.
    fn note_shots(&mut self, world: &BattleWorld) {
        let tick = world.tick;
        let again = self.noted_tick.is_some_and(|noted| tick <= noted);
        while (self.shown_shots.front()).is_some_and(|(t, _)| t + ROLLBACK_TICKS < tick) {
            self.shown_shots.pop_front();
        }
        let flies = |id: u32| world.shots.iter().any(|s| s.id == id);
        (self.in_flight.0)
            .retain(|e| matches!(e.event, ShotEvent::EffectStart { shot, .. } if flies(shot)));
        for event in &world.shot_events {
            let key = shot_event_key(event);
            if again && self.shown_shots.iter().any(|(_, shown)| *shown == key) {
                continue;
            }
            self.shown_shots.push_back((tick, key));
            let (ShotEvent::EffectStart { shot, .. }
            | ShotEvent::EffectHold { shot, .. }
            | ShotEvent::Contact { shot, .. }
            | ShotEvent::Over { shot }) = event;
            let shot = world.shots.iter().find(|s| s.id == *shot);
            let fighter = shot.and_then(|s| world.fighters.get(s.owner));
            // `ShotVfxOwner`: as for actions, no ground effects around a ring.
            if let ShotEvent::EffectStart {
                effect,
                flags,
                on_fighter: true,
                ..
            } = event
                && effect.bank == STAGE_BANK
                && flags & 1 == 0
                && fighter.is_some_and(|f| world.terrain.is_out_of_ring(f.feet(), f.body))
            {
                continue;
            }
            let ground = match event {
                ShotEvent::EffectStart { effect, .. } | ShotEvent::Contact { effect, .. } => {
                    ground_below(world, effect.position)
                }
                _ => 0.0,
            };
            let surface = match event {
                ShotEvent::EffectStart { effect, .. }
                | ShotEvent::Contact {
                    effect,
                    surface: None,
                    ..
                } => ground_near(world, effect.position, self.plain_ground),
                ShotEvent::Contact {
                    effect,
                    surface: Some(surface),
                    ..
                } => Some(effect_ground(
                    *surface,
                    effect.position.y,
                    self.plain_ground,
                )),
                _ => None,
            };
            let noted = NotedShotEvent {
                event: *event,
                shot: shot.map(|s| shot_owner(s, ground_below(world, s.position))),
                fighter: fighter.map(|f| f.id),
                ground,
                surface,
            };
            self.shots.push(noted.clone());
            if matches!(event, ShotEvent::EffectStart { shot, on_fighter: false, .. } if flies(*shot))
            {
                self.in_flight.0.push(noted);
            }
        }
    }

    /// Observes the latest simulation tick and advances `vfx`. `owners` has the fighters and the
    /// [`shot_owners`].
    pub fn observe_and_update(
        &mut self,
        world: &BattleWorld,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        self.note_tick(world);
        let tick = world.tick;
        let delta_ticks = match self.last_tick {
            None => {
                self.last_tick = Some(tick);
                0
            }
            Some(prev) if tick < prev => {
                // Rollback occurred: resync cursors without re-spawning one-shots.
                self.last_tick = Some(tick);
                for f in &world.fighters {
                    let w = self.watched.entry(f.id).or_default();
                    w.action_id = f.mob_action.action_id();
                    w.last_frame = f.mob_action.raw_frame();
                }
                0
            }
            Some(prev) => {
                self.last_tick = Some(tick);
                (tick - prev).min(4)
            }
        };

        if std::mem::take(&mut self.all_end) {
            self.screen.reset();
            vfx.end_all_but(|owner| (STAGE_OWNER..SHOT_OWNER).contains(&owner));
        }
        if delta_ticks > 0 {
            self.play_stage_effects(owners, camera, vfx);

            // 1. Observe per-fighter BAC effects & auras
            for (idx, fighter) in world.fighters.iter().enumerate() {
                let w = self.watched.entry(fighter.id).or_default();
                if fighter.is_away() {
                    if !std::mem::replace(&mut w.is_away, true) {
                        // The rest is forgotten when it comes back.
                        (w.aura, w.effects_end) = (None, true);
                        vfx.stop_effect(fighter.id, None, None, -1);
                        self.screen.stop_aura(fighter.id);
                    }
                    continue;
                }
                w.is_away = false;
                self.observe_fighter(world, idx, fighter, owners, camera, vfx);
            }

            // 2. Observe hit sparks, guard flashes, and stamina breaks (`Mob::Func0E2620` / `0E1C30`)
            self.play_hits(owners, camera, vfx);
            self.play_clash_sparks(owners, camera, vfx);
            self.play_shots(owners, camera, vfx);

            self.owed += delta_ticks as f32;
        }
        // 3. Advance all active particles, traces, objects, and color fades.
        // In slow motion the picture is behind the last tick.
        let behind = world.ticks_behind();
        while self.owed - behind > 1e-3 {
            let step = (self.owed - behind).min(1.0);
            self.owed -= step;
            vfx.update(step, owners, camera);
            self.screen.update(step, owners);
        }
    }

    fn observe_fighter(
        &mut self,
        world: &BattleWorld,
        fighter_idx: usize,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let cur_action = fighter.mob_action.action_id();
        let cur_frame = fighter.mob_action.raw_frame();

        let (prev_frame, own_aura) = {
            let w = self.watched.entry(fighter.id).or_default();
            let prev = if w.action_id != cur_action {
                w.action_id = cur_action;
                w.last_frame = -1;
                w.charge_shown = false;
                -1
            } else {
                w.last_frame
            };
            w.last_frame = cur_frame;
            (prev, w.own_aura)
        };

        if let Some(w) = self.watched.get_mut(&fighter.id)
            && std::mem::take(&mut w.effects_end)
        {
            w.hold_effect_on = false;
            w.buff_effect = None;
            w.soul_effects = [None; 2];
            w.held_effects.clear();
            w.held_in = None;
            w.candy_effect_on = false;
            w.mark = None;
            w.overcome_effect_on = false;
            // A transformation's comes back at once.
            w.aura = w.aura.filter(|a| a.is_boost);
            vfx.stop_effect(fighter.id, None, None, -1);
        }

        let preset = aura_preset(fighter, own_aura.preset);
        self.observe_action(
            world,
            fighter_idx,
            fighter,
            prev_frame,
            preset,
            owners,
            camera,
            vfx,
        );
        // A form's aura comes after the effects of the action that begins it. Its color fade
        // would end with theirs otherwise (`OwnerColorFades::push`).
        self.observe_aura(fighter, own_aura, owners, camera, vfx);
        self.observe_ki_blast_hold(fighter, owners, camera, vfx);
        self.observe_buff(fighter, owners, camera, vfx);
        self.observe_super_soul(fighter, owners, camera, vfx);
        self.observe_statuses(world.tick, fighter, owners, camera, vfx);
        self.observe_fallen(world, fighter, owners, camera, vfx);
        self.observe_assist(world, fighter_idx, owners, camera, vfx);
        self.observe_charge(fighter, owners, camera, vfx);
    }

    /// The effects of the action's frames since the last tick: BAC types 0x08
    /// (`MobAction::vf13`), 0x13 (`MobAction::vf29`) and 0x10.
    #[allow(clippy::too_many_arguments)]
    fn observe_action(
        &mut self,
        world: &BattleWorld,
        fighter_idx: usize,
        fighter: &Fighter,
        prev_frame: i32,
        aura_id: u32,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let cur_frame = fighter.mob_action.raw_frame();
        if cur_frame == prev_frame {
            return;
        }
        let action = &fighter.mob_action;
        let Some(entry) = action.entry() else {
            return;
        };

        let target_id = (world.lock_target_of(fighter_idx)).map(|t| world.fighters[t].id);

        for track in &entry.types {
            match track {
                BacTypeItems::Effect(items) => {
                    for item in items {
                        let trig = action.trigger_from(prev_frame, cur_frame, &item.hdr);
                        if !matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                            continue;
                        }
                        self.trigger_bac_effect(
                            world, fighter, item, target_id, owners, camera, vfx,
                        );
                    }
                }
                BacTypeItems::EffectHold(items) => {
                    for item in items {
                        let trig = action.trigger_from(prev_frame, cur_frame, &item.hdr);
                        if matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                            self.trigger_bac_hold(world, fighter, item, vfx);
                        }
                    }
                }
                BacTypeItems::AuraEffect(items) => {
                    for item in items {
                        let trig = action.trigger_from(prev_frame, cur_frame, &item.hdr);
                        if !matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                            continue;
                        }
                        self.trigger_bac_aura(fighter, item, aura_id, owners, camera, vfx);
                    }
                }
                BacTypeItems::PostEffect(items) => {
                    for item in items {
                        let trig = action.trigger_from(prev_frame, cur_frame, &item.hdr);
                        if matches!(trig, Trigger::Enter | Trigger::EnterAndExit) {
                            self.trigger_bac_post_effect(fighter.id, item);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// `MobAction::vf14` (BAC type 0x10). Only the fighter's own player sees most of them.
    fn trigger_bac_post_effect(&mut self, fighter: u32, item: &BacPostEffect) {
        if item.flags & 1 == 0 && self.viewer != Some(fighter) {
            return;
        }
        if item.flags & 2 != 0 {
            self.screen.stop(fighter);
        } else {
            let anchor = Anchor {
                bone: SLOT_BONES.get(usize::from(item.bone)).copied(),
                offset: Vec3::from(item.offset),
            };
            self.screen.play(item.effect_id as usize, fighter, anchor);
        }
    }

    /// The effect of a ki blast button that is held, from the update of `Mob`.
    fn observe_ki_blast_hold(
        &mut self,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let on = fighter.shows_ki_blast_hold();
        let watched = self.watched.entry(fighter.id).or_default();
        if on == watched.hold_effect_on {
            return;
        }
        watched.hold_effect_on = on;
        if !on {
            vfx.stop_effect(fighter.id, Some(HOLD_PACKAGE), Some(HOLD_EFFECT), -1);
            return;
        }
        let owner = owners.get(&fighter.id);
        vfx.play(
            &PlayVfxParams {
                bank: HOLD_PACKAGE.0,
                package_id: HOLD_PACKAGE.1,
                effect_id: HOLD_EFFECT,
                owner_id: Some(fighter.id),
                place: owner.map_or(fighter.position, |o| o.position),
                direction: owner.map_or(fighter.facing, |o| o.forward),
                ground_height: owner.map_or(0.0, |o| o.ground_height),
                ..PlayVfxParams::default()
            },
            owners,
            camera,
        );
    }

    /// Starts and ends the auras of boosts and transformations.
    ///
    /// While the body is hidden, as in Dragon Fist, its aura goes on without being seen, and so
    /// does what starts meanwhile (0x140102dd0, 0x140103f80).
    fn observe_aura(
        &mut self,
        fighter: &Fighter,
        own: OwnAura,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let watched = self.watched.entry(fighter.id).or_default();
        let aura = aura_of(fighter, own);
        let old = std::mem::replace(&mut watched.aura, aura);
        let unseen = fighter.mob_action.is_hidden() || fighter.statuses.is_candy();
        let was_unseen = std::mem::replace(&mut watched.aura_unseen, unseen);
        if old == aura && !unseen && !was_unseen {
            return;
        }
        if old != aura {
            // The lasting aura of a costume begins none.
            let glow = aura.filter(|a| !a.is_boost && fighter.form().is_some());
            match glow.and_then(|a| aura_screen_effect(a.preset)) {
                Some(id) => self.screen.play_aura(id, fighter.id),
                None => self.screen.stop_aura(fighter.id),
            }
        }
        let Some(aur) = &self.aur else { return };
        let effect = |(preset, kind)| aur.aura(preset)?.effect_id(kind);
        let [stops, starts] = if old == aura {
            Default::default()
        } else {
            aura_change(old, aura)
        };
        let mut hiding = aura.map_or(Vec::new(), |a| aura_parts(a).to_vec());
        if unseen {
            hiding.extend(&starts);
        }
        for effect_id in stops.into_iter().filter_map(effect) {
            vfx.stop_effect(fighter.id, Some((0, 1)), Some(effect_id), -1);
        }
        let owner = owners.get(&fighter.id);
        for effect_id in starts.into_iter().filter_map(effect) {
            vfx.play(
                &PlayVfxParams {
                    bank: 0,
                    package_id: 1,
                    effect_id,
                    owner_id: Some(fighter.id),
                    place: owner.map_or(fighter.position, |o| o.position),
                    direction: owner.map_or(fighter.facing, |o| o.forward),
                    ground_height: owner.map_or(0.0, |o| o.ground_height),
                    ..PlayVfxParams::default()
                },
                owners,
                camera,
            );
        }
        // The lasting auras of costumes use the same effects, but not this strength.
        if let Some(aura) = aura.filter(|&a| has_strong_light(a) && fighter.form().is_some()) {
            for effect_id in aura_parts(aura).into_iter().filter_map(effect) {
                vfx.set_chara_light_strength(fighter.id, (0, 1), effect_id, SUPER_SAIYAN_LIGHT);
            }
        }
        for effect_id in hiding.into_iter().filter_map(effect) {
            vfx.set_effect_unseen(fighter.id, (0, 1), effect_id, unseen);
        }
    }

    /// The effect that shows while a buff lasts (0x14011ced0). A new buff with
    /// the same effect leaves it as it is.
    ///
    /// In the game it belongs to an owner of its own, so what ends all other
    /// effects of the fighter does not end it. Here it starts again. It is off
    /// while the fighter is transformed.
    fn observe_buff(
        &mut self,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let is_plain = fighter.form().is_none();
        let effect = fighter.buffs().filter(|_| is_plain).and_then(|b| b.vfx());
        let watched = self.watched.entry(fighter.id).or_default();
        if effect == watched.buff_effect {
            return;
        }
        if let Some(old) = std::mem::replace(&mut watched.buff_effect, effect) {
            vfx.stop_effect(fighter.id, Some(BUFF_PACKAGE), Some(old), -1);
        }
        let Some(effect_id) = effect else { return };
        play_on(
            fighter,
            (BUFF_PACKAGE.1 as u32, effect_id),
            owners,
            camera,
            vfx,
        );
    }

    /// The effect that shows once when a Super Soul starts (0x140063760), and
    /// the one that shows as long as it works (0x14011d51d). That is off while
    /// the fighter is out.
    ///
    /// The game also has it off while the fighter begins to charge ki.
    fn observe_super_soul(
        &mut self,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let soul = fighter.super_soul();
        let (starts, start_effect) = soul.map_or((0, None), |s| s.starts());
        let lasting = soul.filter(|_| !fighter.stats.ko);
        let lasting = lasting.map_or([None; 2], |s| s.lasting_vfx());
        let watched = self.watched.entry(fighter.id).or_default();
        let has_started = starts > watched.soul_starts;
        watched.soul_starts = starts;
        if let Some(effect) = start_effect.filter(|_| has_started) {
            play_on(fighter, effect, owners, camera, vfx);
        }
        let shown = std::mem::replace(&mut watched.soul_effects, lasting);
        for (effect, shown) in lasting.into_iter().zip(shown) {
            if effect == shown {
                continue;
            }
            if let Some((package, id)) = shown {
                let package = Some((BUFF_PACKAGE.0, package as i32));
                vfx.stop_effect(fighter.id, package, Some(id), -1);
            }
            if let Some(effect) = effect {
                play_on(fighter, effect, owners, camera, vfx);
            }
        }
    }

    /// What shows for as long as a status lasts: the effects of the hit that
    /// began it, the candy, and a mark over the head.
    fn observe_statuses(
        &mut self,
        tick: u64,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let owner = owners.get(&fighter.id);
        let play = |vfx: &mut VfxSystem, (bank, package_id): (i16, i32), effect_id| {
            let params = PlayVfxParams {
                bank,
                package_id,
                effect_id,
                owner_id: Some(fighter.id),
                place: owner.map_or(fighter.position, |o| o.position),
                direction: owner.map_or(fighter.facing, |o| o.forward),
                ground_height: owner.map_or(0.0, |o| o.ground_height),
                ..PlayVfxParams::default()
            };
            vfx.play(&params, owners, camera);
        };
        let stop = |vfx: &mut VfxSystem, (package, effect_id)| {
            vfx.stop_effect(fighter.id, Some(package), Some(effect_id), -1);
        };
        let w = self.watched.entry(fighter.id).or_default();
        let statuses = &fighter.statuses;

        if w.held_in.is_some_and(|state| state != fighter.state.id) {
            w.held_in = None;
            for effect in w.held_effects.drain(..) {
                stop(vfx, effect);
            }
        }

        let is_candy = statuses.is_candy();
        let was_candy = std::mem::replace(&mut w.is_candy, is_candy);
        let effect_was_on = std::mem::replace(&mut w.candy_effect_on, is_candy);
        if is_candy && !effect_was_on {
            play(vfx, COMMON, CANDY);
        }
        if is_candy && !was_candy {
            play(vfx, COMMON, CANDY_BEGINS);
        }
        if was_candy && !is_candy {
            stop(vfx, (COMMON, CANDY));
            play(vfx, COMMON, CANDY_ENDS);
        }

        let since = *w.marks_since.get_or_insert(tick);
        let mark = mark_of(statuses, tick.saturating_sub(since));
        if mark.is_none() {
            w.marks_since = None;
        }
        let old = std::mem::replace(&mut w.mark, mark);
        if old != mark {
            if let Some(old) = old {
                stop(vfx, old);
            }
            if let Some((package, effect)) = mark {
                play(vfx, package, effect);
            }
        }
        let is_overcoming = self.viewer == Some(fighter.id)
            && (fighter.form()).is_some_and(|f| f.kind() == kind::OVERCOME_TIMED);
        let was_overcoming = std::mem::replace(&mut w.overcome_effect_on, is_overcoming);
        if is_overcoming && !was_overcoming {
            // Its material takes places on the screen, from -1 to 1, so it is at no place of the
            // stage and turns nowhere.
            let (bank, package_id) = STATUS_PACKAGE;
            let params = PlayVfxParams {
                bank,
                package_id,
                effect_id: OVERCOME_EFFECT,
                owner_id: Some(fighter.id),
                ..PlayVfxParams::default()
            };
            vfx.play(&params, owners, camera);
        }
        if was_overcoming && !is_overcoming {
            stop(vfx, (STATUS_PACKAGE, OVERCOME_EFFECT));
        }

        if std::mem::replace(&mut w.is_sealed, statuses.is_sealed()) && !statuses.is_sealed() {
            play(vfx, STATUS_PACKAGE, SEAL_ENDS);
        }
    }

    /// What shows around a fighter of the player's side that waits to be helped up.
    fn observe_fallen(
        &mut self,
        world: &BattleWorld,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let w = self.watched.entry(fighter.id).or_default();
        let effect = fallen_effect(world, self.viewer, fighter, w.revival);
        w.revival = fighter.stats.revival;
        let old = std::mem::replace(&mut w.fallen_effect, effect);
        if old == effect {
            return;
        }
        if let Some(old) = old {
            vfx.stop_effect(fighter.id, Some(COMMON), Some(old), -1);
        }
        if let Some(effect_id) = effect {
            let owner = owners.get(&fighter.id);
            let (bank, package_id) = COMMON;
            let params = PlayVfxParams {
                bank,
                package_id,
                effect_id,
                owner_id: Some(fighter.id),
                place: owner.map_or(fighter.position, |o| o.position),
                direction: owner.map_or(fighter.facing, |o| o.forward),
                ground_height: owner.map_or(0.0, |o| o.ground_height),
                scale: Some(FALLEN_SCALE),
                ..PlayVfxParams::default()
            };
            vfx.play(&params, owners, camera);
        }
    }

    /// What the effects of assists follow (`MobSupportVfxOwner`): the two
    /// fighters, but each turned to the other.
    pub fn assist_owners(
        &self,
        world: &BattleWorld,
        owners: &HashMap<u32, VfxOwnerState>,
    ) -> Vec<(u32, VfxOwnerState)> {
        let mut all = Vec::new();
        for (giver, fighter) in world.fighters.iter().enumerate() {
            let shown = self.watched.get(&fighter.id).and_then(|w| w.assist);
            let shown = shown.filter(|s| world.tick < s.until + ASSIST_FADE_TICKS);
            let now = fighter.assists().map(|(target, _)| target);
            let Some(target) = now.or(shown.map(|s| s.target)) else {
                continue;
            };
            let Some(other) = world.fighters.get(target) else {
                continue;
            };
            let way = other.center() - fighter.center();
            for (part, (id, way)) in [(fighter.id, way), (other.id, -way)].iter().enumerate() {
                if let Some(owner) = owners.get(id) {
                    let mut owner = owner.clone();
                    owner.forward = way.normalize_or(Vec3::Y);
                    all.push((assist_owner(giver, part), owner));
                }
            }
        }
        all
    }

    /// `Mob::ShowSupport` (in 0x1400e7500): an effect on both, again and again
    /// for as long as the assist goes on.
    fn observe_assist(
        &mut self,
        world: &BattleWorld,
        giver: usize,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let fighter = &world.fighters[giver];
        let w = self.watched.entry(fighter.id).or_default();
        if w.assist.is_some_and(|s| s.is_on && world.tick < s.until) {
            return;
        }
        let ids = [0, 1].map(|part| assist_owner(giver, part));
        let Some((target, assist)) = fighter.assists() else {
            if let Some(shown) = w.assist.as_mut().filter(|s| s.is_on) {
                shown.is_on = false;
                for id in ids {
                    vfx.stop_effect(id, None, None, -1);
                }
            }
            return;
        };
        w.assist = Some(ShownAssist {
            target,
            until: world.tick + ASSIST_TICKS,
            is_on: true,
        });
        for (id, effect_id) in ids.into_iter().zip(assist_effects(assist)) {
            let Some(owner) = owners.get(&id) else {
                continue;
            };
            let params = PlayVfxParams {
                bank: COMMON.0,
                package_id: COMMON.1,
                effect_id,
                owner_id: Some(id),
                place: owner.position,
                direction: owner.forward,
                ground_height: owner.ground_height,
                ..PlayVfxParams::default()
            };
            vfx.play(&params, owners, camera);
        }
    }

    /// `MobCharge::Step` (0x140105a40): one effect at a bone, once an attack has been held for a
    /// moment. Attacks of skills do without it.
    fn observe_charge(
        &mut self,
        fighter: &Fighter,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        if fighter.mob_action.active_skill_slot() >= 0 {
            return;
        }
        let watched = self.watched.entry(fighter.id).or_default();
        if !charge_effect_due(&mut watched.charge_shown, fighter.mob_action.charge_time()) {
            return;
        }
        let Some(owner) = owners.get(&fighter.id) else {
            return;
        };
        let bone = fighter.mob_action.entry().and_then(|entry| {
            entry.types.iter().find_map(|track| match track {
                BacTypeItems::ChargeA(items) => items.first().map(|item| item.param),
                _ => None,
            })
        });
        let place = bone
            .and_then(|bone| SLOT_BONES.get(usize::from(bone)))
            .and_then(|name| owner.find_bone_matrix(name))
            .unwrap_or(owner.world_matrix)
            .w_axis
            .truncate();
        vfx.play(
            &PlayVfxParams {
                effect_id: CHARGE_EFFECT,
                owner_id: Some(fighter.id),
                place,
                direction: Vec3::Y,
                ground_height: owner.ground_height,
                ..PlayVfxParams::default()
            },
            owners,
            camera,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn trigger_bac_effect(
        &self,
        world: &BattleWorld,
        fighter: &Fighter,
        item: &BacEffect,
        target_id: Option<u32>,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        // Frames that play again show only the effects with the flag 0x8 again.
        if (item.flags & 0x08) == 0 && fighter.mob_action.replay_count() > 0 {
            return;
        }
        // Left out: 0x02 tilts the direction by `Mob::m_effectTilt22d8`, 0x10 and 0x40 ask the
        // recorded cameras who is in view, and 0x20 picks a side of the versus screen.
        if !is_for(item, self.viewer, fighter.id) {
            return;
        }
        let on_stage = item.bank == STAGE_BANK && (item.flags & 0x01) == 0;
        if on_stage && (world.terrain).is_out_of_ring(fighter.feet(), fighter.body) {
            return;
        }
        let owner_id = if (item.flags & 0x04) != 0 {
            target_id.unwrap_or(fighter.id)
        } else {
            fighter.id
        };
        let Some(owner) = owners.get(&owner_id) else {
            return;
        };
        let owner_chara_vfx_id = self.watched.get(&owner_id).map_or(-1, |w| w.chara_vfx_id);

        // Bone matrix + rotated local offset (`MobAction.cpp::vf13`)
        let bone_mat = SLOT_BONES
            .get(item.bone as usize)
            .and_then(|name| owner.find_bone_matrix(name))
            .unwrap_or(owner.world_matrix);
        let local_pos = Vec3::from(item.pos);
        let place = bone_mat.w_axis.truncate() + bone_mat.transform_vector3(local_pos);

        // Direction: `(world * rot(item.rot)) * (0, 0, -1)` (`EulerRot::ZYX`)
        let rot = Mat4::from_quat(Quat::from_euler(
            EulerRot::ZYX,
            item.rot[2],
            item.rot[1],
            item.rot[0],
        ));
        let turned = owner.world_matrix * rot;
        let direction = turned
            .transform_vector3(Vec3::NEG_Z)
            .normalize_or(owner.forward);

        let (bank, package_id) =
            self.package(i32::from(item.bank), item.skill_id, owner_chara_vfx_id);
        let effect_id = u32::try_from(item.effect_id).ok();
        // With the flag 1 `Vfx::Manager::Play` stops the effect instead; no id means all of them.
        if (item.flags & 1) != 0 {
            vfx.stop_effect(owner_id, Some((bank, package_id)), effect_id, -1);
            return;
        }
        let Some(effect_id) = effect_id else {
            return;
        };
        vfx.play(
            &PlayVfxParams {
                bank,
                package_id,
                effect_id,
                owner_id: Some(owner_id),
                place,
                direction,
                ground_height: owner.ground_height,
                ground: ground_near(world, place, self.plain_ground),
                ..PlayVfxParams::default()
            },
            owners,
            camera,
        );
    }

    /// `MobAction::vf36` (BAC type 0x1b): holds effects in place for a while, those of the
    /// skill's shots too.
    fn trigger_bac_hold(
        &self,
        world: &BattleWorld,
        fighter: &Fighter,
        item: &BacEffectHold,
        vfx: &mut VfxSystem,
    ) {
        if item.hdr.duration == 0 {
            return;
        }
        let chara = self.watched.get(&fighter.id).map_or(-1, |w| w.chara_vfx_id);
        let bank = i32::from(item.bank);
        let package = self.package(bank, i32::from(item.package_id), chara);
        let (hold, frames) = item.hold();
        let shots = world.shots.iter().filter(|shot| {
            let owner = world.fighters.get(shot.owner);
            owner.is_some_and(|f| f.id == fighter.id)
                && i32::from(shot.bank.category) == bank
                && shot.bank.number == i32::from(item.package_id)
        });
        for owner in shots
            .map(|s| SHOT_OWNER | s.id)
            .chain(std::iter::once(fighter.id))
        {
            vfx.hold_effect(
                owner,
                package,
                u32::try_from(item.effect_id).ok(),
                hold,
                f32::from(frames),
            );
        }
    }

    fn trigger_bac_aura(
        &self,
        fighter: &Fighter,
        item: &BacAuraEffect,
        aura_id: u32,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let Some(aur) = self.aur.as_ref().and_then(|a| a.aura(aura_id)) else {
            return;
        };
        let Some(effect_id) = aur.effect_id(item.aura_type as usize) else {
            return;
        };
        // Bit 0 of `BacType13AuraEffect::m_flags0a` stops the aura effect.
        if (item.flags & 1) != 0 {
            vfx.stop_effect(fighter.id, Some((0, 1)), Some(effect_id), -1);
            return;
        }
        let owner = owners.get(&fighter.id);
        vfx.play(
            &PlayVfxParams {
                bank: 0,
                package_id: 1,
                effect_id,
                owner_id: Some(fighter.id),
                place: owner.map_or(fighter.position, |o| o.position),
                direction: owner.map_or(fighter.facing, |o| o.forward),
                ground_height: owner.map_or(0.0, |o| o.ground_height),
                ..PlayVfxParams::default()
            },
            owners,
            camera,
        );
    }

    fn package(&self, bank: i32, id: i32, chara_vfx_id: i32) -> (i16, i32) {
        if bank == i32::from(SKILL_BANK)
            && let Some(&package) = self.skill_packages.get(&id)
        {
            return package;
        }
        package(self.stage_vfx_id, bank, id, chara_vfx_id)
    }

    /// `BsaRunner::RunEffectStart`, `RunEffectEnd` and `Finish`, and the effects where shots meet
    /// the stage or each other.
    fn play_shots(
        &mut self,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        for noted in std::mem::take(&mut self.shots) {
            let chara_vfx_id = noted
                .fighter
                .and_then(|id| self.watched.get(&id))
                .map_or(-1, |w| w.chara_vfx_id);
            let package =
                |bank: i16, id: i16| self.package(i32::from(bank), i32::from(id), chara_vfx_id);
            let mut play = |effect: &ShotEffect, owner_id, owners: &HashMap<_, _>| {
                let Ok(effect_id) = u32::try_from(effect.effect_id) else {
                    return;
                };
                let (bank, package_id) = package(effect.bank, effect.package_id);
                vfx.play(
                    &PlayVfxParams {
                        bank,
                        package_id,
                        effect_id,
                        owner_id,
                        place: effect.position,
                        direction: effect.direction,
                        ground_height: noted.ground,
                        ground: noted.surface,
                        ..PlayVfxParams::default()
                    },
                    owners,
                    camera,
                );
            };
            match noted.event {
                ShotEvent::EffectStart {
                    shot,
                    effect,
                    flags,
                    on_fighter,
                } => {
                    let (owner, at_start) = match noted.fighter {
                        Some(fighter) if on_fighter => (fighter, None),
                        _ => (SHOT_OWNER | shot, noted.shot),
                    };
                    // As for the effects of actions, the flag 1 stops it instead.
                    if flags & 1 != 0 {
                        let package = package(effect.bank, effect.package_id);
                        let id = u32::try_from(effect.effect_id).ok();
                        vfx.stop_effect(owner, Some(package), id, -1);
                    } else {
                        let at_start = at_start.map(|state| HashMap::from([(owner, state)]));
                        play(&effect, Some(owner), at_start.as_ref().unwrap_or(owners));
                    }
                }
                ShotEvent::EffectHold {
                    shot,
                    bank,
                    package_id,
                    effect_id,
                    hold,
                    frames,
                } => vfx.hold_effect(
                    SHOT_OWNER | shot,
                    package(bank, package_id),
                    u32::try_from(effect_id).ok(),
                    hold,
                    f32::from(frames),
                ),
                ShotEvent::Contact { effect, .. } => play(&effect, None, owners),
                ShotEvent::Over { shot } => vfx.stop_effect(SHOT_OWNER | shot, None, None, -1),
            }
        }
    }

    /// `SpawnClashSpark`: both fighters of a clash make one, at the same place.
    fn play_clash_sparks(
        &mut self,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        let due = (self.watched.iter_mut()).filter_map(|(id, w)| Some((*id, w.clash_due.take()?)));
        for (id, place) in due {
            vfx.play(
                &PlayVfxParams {
                    bank: 0,
                    package_id: 0,
                    effect_id: CLASH_EFFECT,
                    owner_id: Some(id),
                    place,
                    direction: Vec3::ZERO,
                    ground_height: owners.get(&id).map_or(0.0, |o| o.ground_height),
                    ..PlayVfxParams::default()
                },
                owners,
                camera,
            );
        }
    }

    fn play_hits(
        &mut self,
        owners: &HashMap<u32, VfxOwnerState>,
        camera: &VfxCamera,
        vfx: &mut VfxSystem,
    ) {
        for hit in std::mem::take(&mut self.hits) {
            let Some(owner) = owners.get(&hit.victim) else {
                continue;
            };
            let chara_vfx_id = self.watched.get(&hit.victim).map_or(-1, |w| w.chara_vfx_id);
            // A state that is on already keeps the effects that it has.
            let holding = hit.data.and_then(|data| holding_state(data.damage_type));
            let mut holds = holding.is_some_and(|state| {
                let w = self.watched.entry(hit.victim).or_default();
                w.state == Some(state) && w.held_in.replace(state) != Some(state)
            });
            // The states of statuses do without the effects of armour.
            holds &= !hit.armored && !hit.reflected;
            let [at_point, at_feet] = hit.ground;
            let mut play =
                |(bank, package_id), effect_id, place, direction, ground, replace_near| {
                    vfx.play(
                        &PlayVfxParams {
                            bank,
                            package_id,
                            effect_id,
                            owner_id: Some(hit.victim),
                            place,
                            direction,
                            ground_height: owner.ground_height,
                            ground,
                            replace_near,
                            ..PlayVfxParams::default()
                        },
                        owners,
                        camera,
                    );
                };

            // `Mob::Func0E2620` and `Mob::Func0E1C30`.
            if let Some(data) = hit.data {
                let place = hit_effect_place(hit.point, owner.ground_height, camera, &mut self.rng);
                let mut held = Vec::new();
                for slot in data.hit_effects() {
                    let Ok(mut effect_id) = u32::try_from(slot.effect_id) else {
                        continue;
                    };
                    let mut bank = slot.bank;
                    let mut package_id = i32::from(slot.package_id);
                    if hit.armored && data.damage_type != 0x22 {
                        (bank, package_id, effect_id) = (0, 0, 0x21);
                    }
                    let mut replace_near = true;
                    if bank == 0 {
                        replace_near = package_id > 0 || !is_world_effect(effect_id);
                        // Three strengths, by the health that is left.
                        if effect_id == 0x14 || effect_id == 0x15 {
                            effect_id += if hit.health > 50.0 {
                                0
                            } else if hit.health > 25.0 {
                                0x23
                            } else {
                                0x25
                            };
                        }
                    }
                    let code = if hit.reflected {
                        0x21
                    } else {
                        data.damage_type
                    };
                    match code {
                        0x0E..=0x11 | 0x1F => {
                            if holds {
                                let package = self.package(bank, package_id, chara_vfx_id);
                                play(package, effect_id, place, hit.direction, at_point, false);
                                held.push((package, effect_id));
                            }
                        }
                        // 0x33 when a skill answers the hit (`Mob::IsAnswered`); none does yet.
                        0x20 => play((0, 6), 0x32, place, hit.direction, at_point, replace_near),
                        0x21 => play((0, 6), 0x46, place, hit.direction, at_point, replace_near),
                        _ => play(
                            self.package(bank, package_id, chara_vfx_id),
                            effect_id,
                            place,
                            hit.direction,
                            at_point,
                            replace_near,
                        ),
                    }
                }
                if holds && let Some(w) = self.watched.get_mut(&hit.victim) {
                    w.held_effects = held;
                }
            }

            if hit.just_guarded {
                // `MobShareStateJustGuard::OnEnter`.
                play((0, 0), 0x20, owner.position, Vec3::ZERO, at_feet, false);
                play(
                    (1, self.stage_vfx_id),
                    0x244,
                    owner.position,
                    Vec3::ZERO,
                    at_feet,
                    false,
                );
            }
            if hit.guard_broken {
                // `MobShareStateGuardBreak::OnEnter`; its camera effect 0x2a is not there yet.
                let broken = if hit.just_guarded {
                    hit.attacker
                } else {
                    hit.victim
                };
                if let Some(owner) = owners.get(&broken) {
                    vfx.play(
                        &PlayVfxParams {
                            effect_id: 0x22,
                            owner_id: Some(broken),
                            place: owner.position,
                            ground_height: owner.ground_height,
                            ..PlayVfxParams::default()
                        },
                        owners,
                        camera,
                    );
                }
            }
        }
    }
}

/// Whether a charge that has lasted for `time` frames shows its effect now; once for each charge.
fn charge_effect_due(shown: &mut bool, time: Option<i32>) -> bool {
    let Some(time) = time else {
        *shown = false;
        return false;
    };
    time >= CHARGE_EFFECT_FRAME && !std::mem::replace(shown, true)
}

/// `Vfx::Manager::Play`: the package that a bank and an id stand for.
fn package(stage_vfx_id: i32, bank: i32, id: i32, chara_vfx_id: i32) -> (i16, i32) {
    let id = match bank {
        1 => stage_vfx_id,
        _ if id >= 0 => id,
        11 => stage_vfx_id,
        2 => chara_vfx_id,
        _ => 0,
    };
    (bank as i16, id)
}

/// `MobIsWorldEffect`: effects that several hits near each other may each show.
fn is_world_effect(effect_id: u32) -> bool {
    matches!(
        effect_id,
        103 | 104
            | 113
            | 114
            | 123
            | 124
            | 133
            | 134
            | 143
            | 144
            | 153
            | 154
            | 163
            | 164
            | 173
            | 174
    )
}

/// Where the effects of a hit go (`Mob::Func0E1C30`): not below 0.6 m, moved a little at random
/// and half a metre towards the camera.
fn hit_effect_place(point: Vec3, ground: f32, camera: &VfxCamera, rng: &mut VfxRng) -> Vec3 {
    let mut place = point;
    place.y = place.y.max(ground + 0.6);
    // The game multiplies the shift with the sideways direction for each axis.
    let side = (-camera.forward).cross(camera.up);
    let sideways = rng.next_f32() * 0.5 - 0.25;
    let upwards = rng.next_f32() * 0.5 - 0.25;
    place += Vec3::new(sideways, upwards, sideways) * side;
    let mut way = (camera.position - place).normalize_or_zero() * 0.5;
    way.y = 0.0;
    place + way
}

/// Plays an effect of the common packages on a fighter.
fn play_on(
    fighter: &Fighter,
    (package, effect_id): EffectId,
    owners: &HashMap<u32, VfxOwnerState>,
    camera: &VfxCamera,
    vfx: &mut VfxSystem,
) {
    let owner = owners.get(&fighter.id);
    vfx.play(
        &PlayVfxParams {
            bank: BUFF_PACKAGE.0,
            package_id: package as i32,
            effect_id,
            owner_id: Some(fighter.id),
            place: owner.map_or(fighter.position, |o| o.position),
            direction: owner.map_or(fighter.facing, |o| o.forward),
            ground_height: owner.map_or(0.0, |o| o.ground_height),
            ..PlayVfxParams::default()
        },
        owners,
        camera,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sealed_skill_shows_before_other_marks() {
        let mut statuses = Statuses::default();
        assert_eq!(mark_of(&statuses, 0), None);
        statuses.start_test_statuses();
        assert_eq!(mark_of(&statuses, MARK_TICKS), Some((STATUS_PACKAGE, 0x14)));
    }

    #[test]
    fn some_effects_are_only_for_the_fighters_own_player() {
        // The red line of Beast and its aura.
        let item = |flags| BacEffect {
            hdr: Default::default(),
            bank: 0,
            bone: 0,
            skill_id: 1,
            effect_id: 827,
            pos: [0.0; 3],
            rot: [0.0; 3],
            flags,
        };
        assert!(is_for(&item(0x90), Some(2), 2));
        assert!(!is_for(&item(0x90), Some(1), 2));
        assert!(!is_for(&item(0x90), None, 2));
        assert!(is_for(&item(0), Some(1), 2));
    }

    #[test]
    fn banks_choose_their_package() {
        assert_eq!(package(7, 0, 6, 3), (0, 6));
        assert_eq!(package(7, 0, -1, 3), (0, 0));
        // The stage's bank always means the current stage.
        assert_eq!(package(7, 1, 5, 3), (1, 7));
        assert_eq!(package(7, 11, 5, 3), (11, 5));
        assert_eq!(package(7, 11, -1, 3), (11, 7));
        assert_eq!(package(7, 2, -1, 3), (2, 3));
        assert_eq!(package(7, 2, 40, 3), (2, 40));
    }

    #[test]
    fn stage_effects_go_by_the_kind_of_ground() {
        let at = |layer, material, stage| {
            effect_ground(Surface { layer, material }, 1.5, plain_ground(stage))
        };
        let ground = |height, kind| EffectGround { height, kind };
        assert_eq!(at(layer::GROUND, 3, "BFcel"), ground(Some(1.5), 3));
        assert_eq!(at(layer::WATER, 7, "BFcel"), ground(Some(1.5), 7));
        assert_eq!(at(layer::WALL, 3, "BFcel"), ground(None, 3));
        // Only on the ground, and each of these stages has one such kind.
        assert_eq!(at(layer::GROUND, 13, "BFcel").kind, 0);
        assert_eq!(at(layer::WALL, 13, "BFcel").kind, 13);
        assert_eq!(at(layer::GROUND, 10, "BFcel").kind, 10);
        assert_eq!(at(layer::GROUND, 10, "BFund").kind, 0);
    }

    #[test]
    fn a_boost_takes_the_place_of_a_transformations_aura() {
        use aura_type::*;
        let aura = |is_boost, preset| Some(ShownAura { is_boost, preset });
        let (form, boost) = (aura(false, 5), aura(true, 5));
        assert_eq!(aura_change(None, form), [vec![], vec![(5, HENSHIN_START)]]);
        let [stops, starts] = aura_change(form, boost);
        assert!(stops.contains(&(5, HENSHIN_START)));
        assert_eq!(starts, [(5, BOOST_START), (5, BOOST_LOOP)]);
        let [_, starts] = aura_change(boost, form);
        assert_eq!(starts, [(5, BOOST_END), (5, HENSHIN_START)]);
        // The next stage, and the end.
        let [_, starts] = aura_change(form, aura(false, 6));
        assert_eq!(starts, [(5, HENSHIN_END), (6, HENSHIN_START)]);
        assert_eq!(aura_change(form, None)[1], [(5, HENSHIN_END)]);
    }

    #[test]
    fn only_super_saiyans_at_rest_have_a_strong_light() {
        let is_strong = |is_boost, preset| has_strong_light(ShownAura { is_boost, preset });
        assert!([5, 6, 7].into_iter().all(|preset| is_strong(false, preset)));
        assert!(!is_strong(true, 5), "a boost");
        assert!(!is_strong(false, 13), "Kaioken");
    }

    #[test]
    fn a_charge_shows_its_effect_once() {
        let mut shown = false;
        let mut run = |times: &[Option<i32>]| {
            times
                .iter()
                .filter(|&&time| charge_effect_due(&mut shown, time))
                .count()
        };
        assert_eq!(run(&[None, Some(0), Some(5), None]), 0, "let go early");
        // Frames that are not drawn may skip the exact one.
        assert_eq!(run(&[Some(0), Some(5), Some(7), Some(8), Some(29)]), 1);
        assert_eq!(run(&[None, Some(0), Some(6)]), 1, "the next charge");
    }

    #[test]
    fn an_ally_that_waits_for_help_shows_it() {
        let mut world = toki_sim::scenario::demo_team_brawl();
        let id = |f: usize| Some(world.fighters[f].id);
        let (ally, enemy) = (id(1), id(3));
        let shows = |world: &BattleWorld, viewer, before| {
            fallen_effect(world, viewer, &world.fighters[0], before)
        };
        assert_eq!(shows(&world, ally, 0.0), None);
        world.fighters[0].knock_out();
        assert_eq!(shows(&world, ally, 0.0), Some(FALLEN));
        assert_eq!(shows(&world, enemy, 0.0), None);
        world.fighters[0].stats.revival = 30.0;
        assert_eq!(shows(&world, ally, 27.0), Some(HELPED_UP));
        assert_eq!(
            shows(&world, ally, 30.0),
            Some(FALLEN),
            "the helper went away"
        );
    }

    #[test]
    fn both_fighters_of_a_clash_make_one_spark() {
        let mut seen = BattleVfxObserver::default();
        let mut world = toki_sim::scenario::demo_trade();
        let mut sparks = Vec::new();
        for _ in 0..60 {
            let before = world.clone();
            world.step(&[]);
            seen.note_tick(&world);
            let due = |seen: &mut BattleVfxObserver| {
                (seen.watched.values_mut())
                    .filter_map(|w| w.clash_due.take())
                    .count()
            };
            let count = due(&mut seen);
            if count > 0 {
                sparks.push((world.fighters[0].clash().unwrap().sparks, count));
            }
            // A rollback runs the tick again.
            world = before;
            world.step(&[]);
            seen.note_tick(&world);
            assert_eq!(due(&mut seen), 0);
        }
        assert_eq!(sparks, [(1, 2), (2, 1)], "the Alpha side makes one more");
    }

    #[test]
    fn a_hit_ends_the_effects_of_the_fighter_once() {
        let mut world = BattleWorld::new_training_arena();
        let id = world.fighters[0].id;
        let mut seen = BattleVfxObserver::default();
        let mut note = |world: &BattleWorld| {
            seen.note_tick(world);
            std::mem::take(&mut seen.watched.get_mut(&id).unwrap().effects_end)
        };
        // The next tick, in which the state changes to `state`.
        let mut enter = |state: Option<MobStateId>, world: &mut BattleWorld| {
            world.tick += 1;
            if let Some(state) = state {
                let s = &mut world.fighters[0].state;
                s.prev_id = std::mem::replace(&mut s.id, state);
                s.changes += 1;
            }
            note(world)
        };
        assert!(!enter(Some(MobStateId::Skill), &mut world));
        assert!(!enter(Some(MobStateId::Skill), &mut world));
        let before = world.clone();
        assert!(enter(Some(MobStateId::Damage), &mut world));
        // Knocked down by the same hit: the effects of the hit itself stay.
        assert!(!enter(Some(MobStateId::BlowDown), &mut world));
        // A rollback to the tick of the hit.
        world = before.clone();
        assert!(!enter(Some(MobStateId::Damage), &mut world));
        // The hit came a tick later than predicted.
        world = before;
        assert!(!enter(None, &mut world));
        assert!(enter(Some(MobStateId::Damage), &mut world));
    }

    #[test]
    fn hit_effects_stay_above_the_ground_and_come_closer() {
        let eye = Vec3::new(0.0, 1.0, -10.0);
        let camera = VfxCamera::from_view_proj(Mat4::from_translation(-eye), Mat4::IDENTITY, eye);
        let mut rng = VfxRng(9);
        for _ in 0..50 {
            let place = hit_effect_place(Vec3::ZERO, 0.0, &camera, &mut rng);
            assert!((place.y - 0.6).abs() < 1e-6);
            assert!(place.x.abs() < 0.3);
            assert!(place.z < -0.45 && place.z > -0.51);
        }
    }

    /// The demo fighter has just shot `action` of the demo moves at the other one.
    fn shooting(action: i32) -> BattleWorld {
        let mut world = BattleWorld::new_training_arena();
        world.fighters[0].mob_action.start_action(action);
        world.fighters[0].state.id = MobStateId::Skill;
        while world.shots.is_empty() {
            assert!(world.tick < 60, "nothing came out");
            world.step(&[Default::default(); 2]);
        }
        world
    }

    #[test]
    fn stage_objects_are_the_owners_of_their_effects() {
        let turned = Mat4::from_rotation_translation(
            Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::new(1.0, 2.0, 3.0),
        );
        let effect = toki_formats::fmp::FmpEffect {
            effect_id: 20,
            package: None,
        };
        let mut seen = BattleVfxObserver::default();
        seen.set_stage_effects(vec![StageEffectDef {
            effect,
            transform: turned,
        }]);
        let owners: Vec<_> = seen.stage_owners().collect();
        assert_eq!(owners.len(), 1);
        let (id, owner) = &owners[0];
        assert_eq!(*id, STAGE_OWNER);
        assert_eq!(owner.position, Vec3::new(1.0, 2.0, 3.0));
        assert!(owner.forward.abs_diff_eq(Vec3::X, 1e-5));
        assert!(seen.stage_effects_due);
        seen.stage_effects_due = false;
        seen.reset();
        assert!(seen.stage_effects_due, "they start again after a jump");
    }

    #[test]
    fn effects_of_the_fight_end_behind_the_white_screen() {
        use toki_sim::demo::Step;

        let mut world = shooting(60);
        world.begin_demo(toki_sim::Ending::Full);
        let mut seen = BattleVfxObserver::default();
        while world.is_in_intro() {
            world.step(&[Default::default(); 2]);
        }
        world.fighters[1].stats.ko = true;
        let step = |world: &BattleWorld| world.demo.as_ref().unwrap().step();
        while step(&world) != Step::White {
            seen.note_tick(&world);
            assert!(!seen.all_end);
            for w in seen.watched.values_mut() {
                w.aura = Some(ShownAura {
                    is_boost: true,
                    preset: 0,
                });
            }
            world.step(&[Default::default(); 2]);
        }
        seen.note_tick(&world);
        assert!(seen.all_end);
        assert!(seen.watched.values().all(|w| w.aura.is_none()));
        assert!(seen.shots.is_empty() && seen.in_flight.0.is_empty());
    }

    #[test]
    fn a_beam_is_as_long_as_its_way() {
        let mut world = shooting(60);
        for _ in 0..4 {
            world.step(&[Default::default(); 2]);
        }
        let shot = &world.shots[0];
        let (id, owner) = shot_owners(&world).next().unwrap();
        assert_eq!(id, SHOT_OWNER | shot.id);
        let length = shot.position.distance(shot.base);
        // The game measures up to where the shot was a tick ago.
        let step = shot.velocity.length() * toki_sim::FIXED_DT;
        assert!(owner.scale.z > 1.0 && step > 0.1);
        assert!((owner.scale.z + step - length).abs() < 1e-3, "{shot:?}");
        let at = |m: Mat4| m.w_axis.truncate();
        assert_eq!(at(owner.world_matrix), shot.base);
        assert_eq!(at(owner.find_bone_matrix("TRS").unwrap()), shot.position);
    }

    #[test]
    fn ticks_that_run_again_show_only_the_shots_that_are_new() {
        let world = shooting(50);
        let mut seen = BattleVfxObserver::default();
        seen.note_tick(&world);
        assert_eq!(seen.shots.len(), 1);
        seen.note_tick(&world);
        assert_eq!(seen.shots.len(), 1, "shown before the rollback");

        // The prediction had no shot in this tick.
        let mut late = BattleVfxObserver::default();
        let mut predicted = world.clone();
        predicted.shots.clear();
        predicted.shot_events.clear();
        late.note_tick(&predicted);
        assert_eq!(late.shots.len(), 0);
        late.note_tick(&world);
        assert_eq!(late.shots.len(), 1);
    }

    #[test]
    fn shots_in_flight_get_their_effects_back_after_a_jump() {
        let mut world = shooting(50);
        let mut seen = BattleVfxObserver::default();
        seen.note_tick(&world);
        world.step(&[Default::default(); 2]);
        seen.note_tick(&world);
        let then = seen.shot_effects().clone();
        assert_eq!(then.0.len(), 1);

        while !world.shots.is_empty() {
            assert!(world.tick < 1000, "it never ends");
            world.step(&[Default::default(); 2]);
            seen.note_tick(&world);
        }
        assert!(seen.shot_effects().0.is_empty());
        seen.jump(then);
        assert!(matches!(
            seen.shots[..],
            [NotedShotEvent {
                event: ShotEvent::EffectStart { .. },
                ..
            }]
        ));
        // They are still there for the next jump.
        assert_eq!(seen.shot_effects().0.len(), 1);
    }

    #[test]
    fn effects_start_where_the_shot_was_in_its_tick() {
        let mut world = shooting(60);
        let start = world.shots[0].position;
        let mut seen = BattleVfxObserver::default();
        seen.note_tick(&world);
        // No frame is drawn during the next ticks, as in a stutter.
        for _ in 0..4 {
            world.step(&[Default::default(); 2]);
            seen.note_tick(&world);
        }
        assert!(world.shots[0].position.distance(start) > 0.5);
        let node = seen.shots[0].shot.as_ref().unwrap().find_bone_matrix("TRS");
        assert_eq!(node.unwrap().w_axis.truncate(), start);
    }

    #[test]
    fn skills_find_their_package_by_id() {
        let mut observer = BattleVfxObserver::default();
        let skill = i32::from(SKILL_BANK);
        observer.register_skill(5, (7, 12));
        assert_eq!(observer.package(skill, 5, 0), (7, 12));
        assert_ne!(observer.package(skill, 6, 0), (7, 12));
        assert_eq!(observer.package(0, 5, 0), (0, 5));
    }
}

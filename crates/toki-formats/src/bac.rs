//! `#BAC` (Battle Action) binary timeline parser.
//!
//! Layout, type IDs, and item field semantics match `DBXV2/Game/Battle/MobAction.h`.

use crate::Result;
use crate::bin_util::*;

/// Entry condition flags (`BacItemHeader::cond_flags`, `MobAction.h::BacConditionFlag`).
pub mod cond_flags {
    /// Only for created characters, which have bit 0 of `Mob +0xb0` set.
    pub const SELF_FLAG_B0_SET: u16 = 0x0001;
    /// Only for everyone else.
    pub const SELF_FLAG_B0_CLEAR: u16 = 0x0002;
    pub const LOCAL_OR_CAM_FOCUS: u16 = 0x0004;
    pub const TARGET_FLAG_B0_SET: u16 = 0x0008;
    pub const TARGET_FLAG_B0_CLEAR: u16 = 0x0010;
}

/// BAC type IDs dispatched by `MobAction` vtable slots (`MobAction.h::BacTypeId`).
pub mod bac_type {
    pub const ANIMATION: u16 = 0x00;
    pub const HITBOX: u16 = 0x01;
    pub const MOVEMENT: u16 = 0x02;
    pub const INVULNERABILITY: u16 = 0x03;
    pub const TIMESCALE: u16 = 0x04;
    pub const TRACKING: u16 = 0x05;
    pub const CHARGE_A: u16 = 0x06;
    pub const BCM_CALLBACK: u16 = 0x07;
    pub const EFFECT: u16 = 0x08;
    pub const PROJECTILE: u16 = 0x09;
    pub const CAMERA: u16 = 0x0A;
    pub const SOUND: u16 = 0x0B;
    pub const TARGET_COL_FLAGS: u16 = 0x0C;
    pub const PART_INVISIBILITY: u16 = 0x0D;
    pub const MOB_STATUS_FLAGS: u16 = 0x0E;
    pub const FUNCTION: u16 = 0x0F;
    pub const POST_EFFECT: u16 = 0x10;
    pub const THROW_HANDLER: u16 = 0x11;
    pub const PHYSICS: u16 = 0x12;
    pub const AURA_EFFECT: u16 = 0x13;
    pub const HOMING_MOVEMENT: u16 = 0x14;
    pub const EYE_MOVEMENT: u16 = 0x15;
    pub const SPECIAL_16: u16 = 0x16;
    pub const TRANSPARENCY_2: u16 = 0x17;
    pub const DUAL_SKILL: u16 = 0x18;
    pub const CHARGE_B: u16 = 0x19;
    pub const EFFECT_HOLD: u16 = 0x1B;
    pub const TOON_COLORS: u16 = 0x1C;
    pub const EXT_1D: u16 = 0x1D;
    pub const MOB_PARAM_1E: u16 = 0x1E;
    pub const EXT_1F: u16 = 0x1F;
}

/// Shared 8-byte header at the start of every BAC timeline item (`BacItemHeader`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BacItemHeader {
    /// Start frame in 60fps frames.
    pub start_time: i16,
    /// Active duration in 60fps frames.
    pub duration: i16,
    pub unk04: u16,
    /// `cond_flags::*` bitmask evaluated by `MobAction::CheckBacEntryCondition`.
    pub cond_flags: u16,
}

impl BacItemHeader {
    fn parse(d: &[u8], off: usize) -> Result<Self> {
        Ok(Self {
            start_time: i16_at(d, off)?,
            duration: i16_at(d, off + 2)?,
            unk04: u16_at(d, off + 4)?,
            cond_flags: u16_at(d, off + 6)?,
        })
    }

    pub fn end_time(&self) -> i32 {
        self.start_time as i32 + self.duration as i32
    }
}

/// Type `0x00`: Animation (`0x24` bytes, `BacType00Animation`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacAnimation {
    pub hdr: BacItemHeader,
    /// EAN bank selector (e.g. `0` = CMN, `5` = character, `-2` = active skill/transform).
    pub ean_type: i16,
    pub ean_index: i16,
    pub flags: u32,
    pub frame_start: i16,
    /// `-1` means auto (`AnimationSequencer::GetAnimationFrameNum - 1`).
    pub frame_end: i16,
    pub frame_loop: i16,
    pub unk16: u16,
    pub speed: f32,
    pub blend_weight: f32,
    pub blend_time: f32,
}

/// Type `0x01`: Hitbox (`0x40` bytes, `BacType01Hitbox`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacHitbox {
    pub hdr: BacItemHeader,
    pub bdm_entry_id: u16,
    pub hitbox_flags: u16,
    pub damage_max: u16,
    pub unk0e: u16,
    pub unk10: u16,
    pub shape_flags: u8,
    /// `0` = CMN BDM, `1` = char BDM, `2` = skill BDM.
    pub bdm_bank: u8,
    pub unk14: u16,
    pub bone_index: u16,
    pub params: [f32; 10],
}

impl BacHitbox {
    /// Base hit damage added to `BdmSubEntry::damage_amount` (`MobHitRecord::m_damage88`, `+0x0C`).
    pub fn damage(&self) -> u16 {
        self.damage_max
    }

    /// Guard damage added to `BdmSubEntry::damage_amount` when guarded (`MobHitRecord::m_guardDamage8a`, `+0x0E`).
    pub fn guard_damage(&self) -> u16 {
        self.unk0e
    }

    /// Stamina/ki damage added to `BdmSubEntry::damage_special` (`MobHitRecord::m_ki8c`, `+0x10`).
    pub fn ki_damage(&self) -> u16 {
        self.unk10
    }
}

/// Type `0x02`: Movement (`0x24` bytes, `BacType02Movement`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacMovement {
    pub hdr: BacItemHeader,
    pub flags: u32,
    pub vel: [f32; 3],
    pub accel: [f32; 3],
}

/// Type `0x03`: Invulnerability (`0x0C` bytes, `BacType03Invulnerability`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacInvulnerability {
    pub hdr: BacItemHeader,
    pub invuln_type: i16,
    pub invuln_flags: u16,
}

/// Type `0x04`: TimeScale (`0x0C` bytes, `BacType04TimeScale`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacTimeScale {
    pub hdr: BacItemHeader,
    pub time_scale: f32,
}

/// Type `0x05`: Tracking (`0x10` bytes, `BacType05Tracking`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacTracking {
    pub hdr: BacItemHeader,
    pub rate: f32,
    pub mode: u8,
    pub flags: u8,
    pub pad0e: u16,
}

/// Type `0x06` / `0x19`: ChargeControl A/B (`0x10` bytes, `BacType06Charge`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacCharge {
    pub hdr: BacItemHeader,
    pub mode: u16,
    pub param: u16,
    pub loop_frame: i16,
    pub unk0e: u16,
}

/// Type `0x07`: BcmCallback / Cancel Flags (`0x0C` bytes, `BacType07BcmCallback`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacBcmCallback {
    pub hdr: BacItemHeader,
    /// `BacCancelFlag` bitmask opening cancel windows queried by `Command`.
    pub cancel_flags: u32,
}

/// Type `0x08`: VFX Effect (`0x30` bytes, `BacType08Effect`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacEffect {
    pub hdr: BacItemHeader,
    /// `m_bank08`, a group of `vfx_spec.ers`: 0 common, 1 the stage, 2 characters, 3 the running
    /// skill.
    pub bank: i16,
    /// `m_bone0a`: body bone slot (`SLOT_BONES`).
    pub bone: u16,
    /// `m_skillId0c`: the package in the group (not for the banks 1 and 3).
    pub skill_id: i32,
    /// `m_effectId10`: effect entry ID inside the target `.eepk`.
    pub effect_id: i32,
    /// `m_posX14..Z1c`: local offset relative to the bone.
    pub pos: [f32; 3],
    /// `m_rotX20..Z28`: Euler rotation angles.
    pub rot: [f32; 3],
    /// `m_flags2c`: `0x1` = stop it, `0x2` = tilted, `0x4` = at target, `0x8` = allow replay,
    /// `0x10` = only when shown, `0x20` = VS screen side, `0x40` = camera subject, `0x80` = local only.
    pub flags: u32,
}

/// Type `0x1B`: holds the effects of an earlier type `0x08` item (`0x18` bytes,
/// `BacType1BStopEffect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacEffectHold {
    pub hdr: BacItemHeader,
    pub package_id: i16,
    pub bank: i16,
    pub effect_id: i16,
    pub frames: u16,
    /// `0x1` = hold at all, `0x4` = the place, `0x8` = the rotation, `0x10` = until the action
    /// ends.
    pub flags: u32,
}

impl BacEffectHold {
    /// What `Effect::vf09` gets: its flags (1 the place, 2 the rotation) and for how long.
    pub fn hold(&self) -> (u32, u16) {
        if self.flags & 1 == 0 {
            return (0, 0);
        }
        ((self.flags >> 2) & 7, self.frames)
    }
}

/// Type `0x1C`: switches the character to other colour tables of its `.dyt.emb` files (`0x24`
/// bytes, `MobAction::vf37`, DBXV2.exe 0x140100980).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacToonColors {
    pub hdr: BacItemHeader,
    /// While it runs; the share goes from this one's to that of `end`.
    pub start: ToonColors,
    /// After it, until the action ends.
    pub end: ToonColors,
}

/// Two colour tables, by their number in the `.dyt.emb`, and the share of the second.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ToonColors {
    pub main: i16,
    pub blend: i16,
    pub ratio: f32,
}

impl ToonColors {
    /// The table that shows. The game doesn't mix the two for `.dyt.emb` files
    /// (`DynToonRenderingUnitEmtcSimplified`).
    pub fn table(&self) -> i16 {
        if self.ratio >= 0.5 {
            self.blend
        } else {
            self.main
        }
    }
}

/// Type `0x09`: starts a shot (`0x40` bytes, `ShotNetSpawnPacket` in the
/// decomp's `Shot/Actor.h`).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BacProjectile {
    pub hdr: BacItemHeader,
    /// The skill whose `.bsa` file has the entry: its id with [`Self::SKILL`],
    /// -1 with [`Self::COMMON`], else its number among those of its kind.
    pub skill_id: i32,
    /// Entry of the `.bsa` file.
    pub bsa_entry: i32,
    /// Body slot the shot starts at.
    pub bone: u16,
    /// Where the shot starts: 0, 2 and 3 at the fighter's bone, 1 at the
    /// target's, 4 where the target will be, 5 at the feet of the target and 6
    /// where it will be, both with the offset turned to the way there.
    pub position_mode: u8,
    /// 0 the way of the bone, 1 at the target, 3 the way of the fighter turned
    /// by [`Self::angles`].
    pub direction_mode: u8,
    pub offset: [f32; 3],
    /// Radians.
    pub angles: [f32; 3],
    /// [`Self::COMMON`], [`Self::SKILL`] or [`Self::category_of`] a kind of skill.
    pub category: i8,
    /// How many of the fighter's shots of the file there can be; 0 for 36.
    pub max_per_owner: u8,
    /// See [`projectile_flags`].
    pub flags: u16,
    /// Strength of a shot with [`projectile_flags::HAS_HP`]. For the position
    /// modes 4 and 6 how many frames ahead of the target it starts.
    pub hp_or_lead: f32,
    /// With [`projectile_flags::IN_SLOT`]: only from this many shots on.
    pub max_active: u8,
    pub unk35: [u8; 0x0B],
}

impl BacProjectile {
    /// The file `data/skill/CMN/CMN.bsa`.
    pub const COMMON: i8 = 0;
    /// Any skill, by its id.
    pub const SKILL: i8 = 3;

    /// The category of the skills in one of the folders under `data/skill`
    /// ([`crate::skill::SkillDef::kind_index`]): 5 super, 6 ultimate, 7 evasive,
    /// 8 ki blast, 9 awoken, 12 extra.
    pub fn category_of(kind_index: usize) -> i8 {
        match kind_index {
            5 => 12,
            kind => 5 + kind as i8,
        }
    }
}

/// [`BacProjectile::flags`].
pub mod projectile_flags {
    /// The shot counts as one of the skill in use.
    pub const IN_SLOT: u16 = 0x01;
    pub const HAS_HP: u16 = 0x02;
    /// Also when the frames play again.
    pub const ON_REPLAY: u16 = 0x08;
    /// One for every other fighter.
    pub const FOR_EACH: u16 = 0x10;
    pub const REFLECTABLE: u16 = 0x20;
    /// Leaves out the scale of the bone.
    pub const UNSCALED: u16 = 0x40;
    /// Keeps its place in front of the fighter while it follows.
    pub const KEEPS_PLACE: u16 = 0x80;
}

/// Type `0x0A`: Camera (`0x4C` bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacCamera {
    pub hdr: BacItemHeader,
    /// What the item does: a shake or view, or the file its recorded camera
    /// is in (3 `CMN.cam.ean`, 4 the character's, 5 the skill's).
    pub kind: u16,
    /// Body slot a recorded camera is relative to.
    pub bone_link: u16,
    pub ean_index: u16,
    /// First frame of the recorded camera.
    pub start_frame: u16,
    pub raw_10: u16,
    /// Frames until [`Self::track_values`] apply in full.
    pub blend_frames: u16,
    /// Moves the camera away from its place, with
    /// [`camera_flags::TRACKS`]: along the view, around the camera (yaw,
    /// pitch), around the point it looks at (yaw, pitch), aside, up, field
    /// of view and roll. Angles are in degrees.
    pub track_values: [f32; 9],
    /// Frames each value takes to grow from zero.
    pub track_frames: [u16; 9],
    /// [`camera_flags`].
    pub flags: u16,
}

/// [`BacCamera::flags`], from the decomp's `CameraSystem::StartEvent` and the
/// exe's camera item handler (0x1400f7d50).
pub mod camera_flags {
    /// Also for the moves of others than the local player.
    pub const EVERYONE: u16 = 0x1;
    /// The end of the item cuts back to the usual camera.
    pub const CUT_AT_END: u16 = 0x2;
    /// Shows the target instead.
    pub const AT_TARGET: u16 = 0x4;
    /// A recorded camera is not fitted to the fighter's size.
    pub const MOVE_ONLY: u16 = 0x8;
    /// Shakes and views run only while the player turns the camera.
    pub const WAIT_FOR_INPUT: u16 = 0x20;
    /// Only in a combo of ten hits or more.
    pub const COMBO: u16 = 0x40;
    pub const TRACKS: u16 = 0x80;
    /// The next change of camera is a cut.
    pub const CUT: u16 = 0x200;
    /// The change to the recorded camera is blended.
    pub const BLEND: u16 = 0x400;
    /// The end of the action does not stop it.
    pub const STAY: u16 = 0x800;
    /// A recorded camera is turned half around the fighter.
    pub const TURN_BACK: u16 = 0x4000;
}

/// Type `0x0B`: Sound (`0x10` bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacSound {
    pub hdr: BacItemHeader,
    pub acb_type: u16,
    pub flags: u16,
    pub cue_id: u16,
    pub unk0e: u16,
}

/// Type `0x0C`: Targeting / Collision Flags (`0x0C` bytes, `BacType0CTargetColFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacTargetColFlags {
    pub hdr: BacItemHeader,
    pub flags: u32,
}

/// Type `0x0D`: PartInvisibility (`0x0C` bytes, `BacType0DPartInvisibility`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacPartInvisibility {
    pub hdr: BacItemHeader,
    pub part_id: i16,
    pub vis_mode: u16,
}

/// Type `0x0E`: MobStatusFlags (`0x0C` bytes, `BacType0EMobStatusFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacMobStatusFlags {
    pub hdr: BacItemHeader,
    pub flags: u32,
}

/// Type `0x0F`: Functions (`0x20` bytes, `BacType0FFunction`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacFunction {
    pub hdr: BacItemHeader,
    pub func_type: u16,
    pub unk0a: u16,
    pub params: [f32; 5],
}

/// Type `0x10`: PostEffect (`0x20` bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacPostEffect {
    pub hdr: BacItemHeader,
    /// In `data/pe/cmn.bpe`.
    pub effect_id: u32,
    pub bone: u16,
    /// `0x1` = for every player and not only the fighter's own, `0x2` = ends those that play
    /// (`MobAction::vf14`).
    pub flags: u16,
    /// Not read by the game.
    pub unk10: f32,
    pub offset: [f32; 3],
}

/// One of the two fighters that a [`BacDualSkill`] moves.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BacDualSide {
    /// The bone of the acting fighter that the other one is put at.
    pub bone: u16,
    /// Who is moved: 1 the starter, 2 the target, 3 the partner, 0 nobody.
    pub who: i16,
    /// The bone of the moved one that gets there.
    pub moved_bone: u16,
    pub offset: [f32; 3],
}

/// Type `0x18`: what goes on between the fighters of a DUAL ultimate
/// (`0x38` bytes, `MobAction::vf34`, 0x1400f8c10).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacDualSkill {
    pub hdr: BacItemHeader,
    pub flags: u32,
    pub sides: [BacDualSide; 2],
    /// The entry of the same file that comes next, or -1 to end.
    pub next: i16,
    /// How it ends: 0 standing, 1 bouncing off the ground, 2 lying.
    pub end: i16,
}

/// Type `0x11`: ThrowHandler (`0x20` bytes, `BacType11Throw`, `MobAction.cpp:3280`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacThrowHandler {
    pub hdr: BacItemHeader,
    /// `m_flags08`: bind bits (`0x1`/`0x2`), step flags (`0x4..0x20`, `0x8000`),
    /// end triggers (`0x80`/`0x100`/`0x200`), hold flags (`0x400..0x200000`).
    pub flags: u32,
    /// `m_bone0c`: attacker bone slot (`SLOT_BONES`).
    pub bone_user: u16,
    /// `m_bone0e`: victim bone slot (`SLOT_BONES`).
    pub bone_victim: u16,
    /// `m_actionId10`: next linked BAC action id, or `-1` at the end.
    pub bac_entry_id: i16,
    /// `m_unk12`: state to enter when `bac_entry_id < 0` (`0` = Fw, `1` = Bound, `2` = Down).
    pub end_state: u16,
    /// `m_offsetX14..Z1c`: local attachment offset.
    pub pos: [f32; 3],
}

/// Type `0x12`: Physics (`0x20` bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacPhysics {
    pub hdr: BacItemHeader,
    pub raw_08_1f: [u8; 0x18],
}

/// Type `0x13`: AuraEffect (`0x10` bytes, `BacType13AuraEffect`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BacAuraEffect {
    pub hdr: BacItemHeader,
    pub aura_type: u16,
    pub flags: u16,
    pub unk0c: u32,
}

/// Type `0x14`: HomingMovement (`0x30` bytes, `BacType14HomingMovement`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacHomingMovement {
    pub hdr: BacItemHeader,
    pub homing_type: u16,
    pub flags: u16,
    pub speed: f32,
    pub unk10: i32,
    pub offset: [f32; 3],
    pub unk20: i32,
    pub unk24: i32,
    pub pad28: [u8; 8],
}

/// Type `0x15`: EyeMovement / FaceAnim (`0x20` bytes, `BacType15EyeMovement`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacEyeMovement {
    pub hdr: BacItemHeader,
    pub face_type: u16,
    pub flags: u16,
    pub arg0c: u16,
    pub arg0e: u16,
    pub arg10: i32,
    pub arg14: i32,
    pub arg18: f32,
    pub arg1c: f32,
}

/// Type `0x17`: TransparencyEffect2 (`0x40` bytes, `BAC_TYPE_TRANSPARENCY_2`).
///
/// The layout is `MobAction::vf33`'s (`0x140100b70`), read from the exe.
/// Drives character sub-buffer rendering (`Chara::vf133` / `Scene::SetCharaSubBufferDraw`):
/// screen-space scanline pixel slicing (`g_vParam9_PS`, `g_vParam10_PS`), tint & alpha
/// (`g_vColor4_PS`), and desaturation / Fresnel rim glow (`g_vParam8_PS`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacTransparency2 {
    pub hdr: BacItemHeader,
    /// Sub-buffer mode (`Chara::SetSubBufferFlags` type: `0` = off/clear, `1` = translucent,
    /// `2` = scanline slice, `3` = scanline slice + stripe dim, `4` = final translucent, `5` = figure).
    pub mode: u8,
    /// Vertical cut gap width in pixels (`g_vParam9_PS.x`).
    pub hide_x: u8,
    /// Horizontal cut gap height in pixels (`g_vParam9_PS.y`).
    pub hide_y: u8,
    /// Visible column width in pixels (`g_vParam9_PS.z`).
    pub show_x: u8,
    /// Visible row height in pixels (`g_vParam9_PS.w`).
    pub show_y: u8,
    /// Screen-space X skew per Y cell (`g_vParam10_PS.x`).
    pub skew_x: u8,
    /// Screen-space Y skew per X cell (`g_vParam10_PS.y`).
    pub skew_y: u8,
    /// Rows from one dimmed stripe to the next (`g_vParam10_PS.z`).
    pub stripe_period: u8,
    /// Brightness of the dimmed stripes (`g_vParam10_PS.w`).
    pub stripe_dim: f32,
    /// Tint color and alpha (`g_vColor4_PS`: `[R, G, B, A]`).
    pub tint: [f32; 4],
    /// Desaturation & Fresnel rim parameters (`g_vParam8_PS.xyz`: `[desat, rim_scale, rim_power]`).
    pub fresnel: [f32; 3],
    /// Not read by `MobAction::vf33`.
    pub unk30: [f32; 4],
}

/// Type `0x1E`: MobParam (`0x30` bytes, `BacType1EMobParam`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BacMobParam {
    pub hdr: BacItemHeader,
    pub value: f32,
    pub pad0c: [u8; 0x24],
}

/// Unparsed/extended BAC type list preserved with raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BacRawList {
    pub type_id: u16,
    pub count: u16,
    pub data_offset: u64,
    pub raw: Vec<u8>,
}

/// One typed event track inside a [`BacEntry`].
#[derive(Debug, Clone, PartialEq)]
pub enum BacTypeItems {
    Animation(Vec<BacAnimation>),
    Hitbox(Vec<BacHitbox>),
    Movement(Vec<BacMovement>),
    Invulnerability(Vec<BacInvulnerability>),
    TimeScale(Vec<BacTimeScale>),
    Tracking(Vec<BacTracking>),
    ChargeA(Vec<BacCharge>),
    BcmCallback(Vec<BacBcmCallback>),
    Effect(Vec<BacEffect>),
    Projectile(Vec<BacProjectile>),
    Camera(Vec<BacCamera>),
    Sound(Vec<BacSound>),
    TargetColFlags(Vec<BacTargetColFlags>),
    PartInvisibility(Vec<BacPartInvisibility>),
    MobStatusFlags(Vec<BacMobStatusFlags>),
    Function(Vec<BacFunction>),
    PostEffect(Vec<BacPostEffect>),
    ThrowHandler(Vec<BacThrowHandler>),
    Physics(Vec<BacPhysics>),
    AuraEffect(Vec<BacAuraEffect>),
    HomingMovement(Vec<BacHomingMovement>),
    DualSkill(Vec<BacDualSkill>),
    EyeMovement(Vec<BacEyeMovement>),
    Transparency2(Vec<BacTransparency2>),
    ChargeB(Vec<BacCharge>),
    MobParam(Vec<BacMobParam>),
    EffectHold(Vec<BacEffectHold>),
    ToonColors(Vec<BacToonColors>),
    Other(BacRawList),
}

impl BacTypeItems {
    pub fn type_id(&self) -> u16 {
        match self {
            Self::Animation(_) => bac_type::ANIMATION,
            Self::Hitbox(_) => bac_type::HITBOX,
            Self::Movement(_) => bac_type::MOVEMENT,
            Self::Invulnerability(_) => bac_type::INVULNERABILITY,
            Self::TimeScale(_) => bac_type::TIMESCALE,
            Self::Tracking(_) => bac_type::TRACKING,
            Self::ChargeA(_) => bac_type::CHARGE_A,
            Self::BcmCallback(_) => bac_type::BCM_CALLBACK,
            Self::Effect(_) => bac_type::EFFECT,
            Self::Projectile(_) => bac_type::PROJECTILE,
            Self::Camera(_) => bac_type::CAMERA,
            Self::Sound(_) => bac_type::SOUND,
            Self::TargetColFlags(_) => bac_type::TARGET_COL_FLAGS,
            Self::PartInvisibility(_) => bac_type::PART_INVISIBILITY,
            Self::MobStatusFlags(_) => bac_type::MOB_STATUS_FLAGS,
            Self::Function(_) => bac_type::FUNCTION,
            Self::PostEffect(_) => bac_type::POST_EFFECT,
            Self::ThrowHandler(_) => bac_type::THROW_HANDLER,
            Self::Physics(_) => bac_type::PHYSICS,
            Self::AuraEffect(_) => bac_type::AURA_EFFECT,
            Self::HomingMovement(_) => bac_type::HOMING_MOVEMENT,
            Self::DualSkill(_) => bac_type::DUAL_SKILL,
            Self::EyeMovement(_) => bac_type::EYE_MOVEMENT,
            Self::Transparency2(_) => bac_type::TRANSPARENCY_2,
            Self::ChargeB(_) => bac_type::CHARGE_B,
            Self::MobParam(_) => bac_type::MOB_PARAM_1E,
            Self::EffectHold(_) => bac_type::EFFECT_HOLD,
            Self::ToonColors(_) => bac_type::TOON_COLORS,
            Self::Other(r) => r.type_id,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Animation(v) => v.len(),
            Self::Hitbox(v) => v.len(),
            Self::Movement(v) => v.len(),
            Self::Invulnerability(v) => v.len(),
            Self::TimeScale(v) => v.len(),
            Self::Tracking(v) => v.len(),
            Self::ChargeA(v) => v.len(),
            Self::BcmCallback(v) => v.len(),
            Self::Effect(v) => v.len(),
            Self::Projectile(v) => v.len(),
            Self::Camera(v) => v.len(),
            Self::Sound(v) => v.len(),
            Self::TargetColFlags(v) => v.len(),
            Self::PartInvisibility(v) => v.len(),
            Self::MobStatusFlags(v) => v.len(),
            Self::Function(v) => v.len(),
            Self::PostEffect(v) => v.len(),
            Self::ThrowHandler(v) => v.len(),
            Self::Physics(v) => v.len(),
            Self::AuraEffect(v) => v.len(),
            Self::HomingMovement(v) => v.len(),
            Self::DualSkill(v) => v.len(),
            Self::EyeMovement(v) => v.len(),
            Self::Transparency2(v) => v.len(),
            Self::ChargeB(v) => v.len(),
            Self::MobParam(v) => v.len(),
            Self::EffectHold(v) => v.len(),
            Self::ToonColors(v) => v.len(),
            Self::Other(r) => r.count as usize,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// One action entry in a `#BAC` file (`BacEntry`, index = local action ID).
#[derive(Debug, Clone)]
pub struct BacEntry {
    pub index: usize,
    /// Bit 31 (`0x8000_0000`) indicates an empty/unused action slot.
    pub flags: u32,
    pub unk06: u16,
    pub types: Vec<BacTypeItems>,
}

impl BacEntry {
    /// Makes it an unused one.
    pub fn clear(&mut self) {
        self.flags = 0x8000_0000;
        self.types.clear();
    }

    pub fn is_empty(&self) -> bool {
        (self.flags & 0x8000_0000) != 0
    }

    pub fn animations(&self) -> &[BacAnimation] {
        self.types
            .iter()
            .find_map(|t| match t {
                BacTypeItems::Animation(v) => Some(v.as_slice()),
                _ => None,
            })
            .unwrap_or(&[])
    }

    pub fn hitboxes(&self) -> &[BacHitbox] {
        self.types
            .iter()
            .find_map(|t| match t {
                BacTypeItems::Hitbox(v) => Some(v.as_slice()),
                _ => None,
            })
            .unwrap_or(&[])
    }

    pub fn cameras(&self) -> &[BacCamera] {
        self.types
            .iter()
            .find_map(|t| match t {
                BacTypeItems::Camera(v) => Some(v.as_slice()),
                _ => None,
            })
            .unwrap_or(&[])
    }

    pub fn movements(&self) -> &[BacMovement] {
        self.types
            .iter()
            .find_map(|t| match t {
                BacTypeItems::Movement(v) => Some(v.as_slice()),
                _ => None,
            })
            .unwrap_or(&[])
    }

    pub fn invulnerabilities(&self) -> &[BacInvulnerability] {
        self.types
            .iter()
            .find_map(|t| match t {
                BacTypeItems::Invulnerability(v) => Some(v.as_slice()),
                _ => None,
            })
            .unwrap_or(&[])
    }

    pub fn bcm_callbacks(&self) -> &[BacBcmCallback] {
        self.types
            .iter()
            .find_map(|t| match t {
                BacTypeItems::BcmCallback(v) => Some(v.as_slice()),
                _ => None,
            })
            .unwrap_or(&[])
    }

    pub fn functions(&self) -> &[BacFunction] {
        self.types
            .iter()
            .find_map(|t| match t {
                BacTypeItems::Function(v) => Some(v.as_slice()),
                _ => None,
            })
            .unwrap_or(&[])
    }

    pub fn transparency2(&self) -> &[BacTransparency2] {
        self.types
            .iter()
            .find_map(|t| match t {
                BacTypeItems::Transparency2(v) => Some(v.as_slice()),
                _ => None,
            })
            .unwrap_or(&[])
    }
}

/// Known per-item byte strides for `#BAC` item types.
pub fn known_item_stride(type_id: u16) -> Option<usize> {
    match type_id {
        bac_type::ANIMATION => Some(0x24),
        bac_type::HITBOX => Some(0x40),
        bac_type::MOVEMENT => Some(0x24),
        bac_type::INVULNERABILITY => Some(0x0C),
        bac_type::TIMESCALE => Some(0x0C),
        bac_type::TRACKING => Some(0x10),
        bac_type::CHARGE_A => Some(0x10),
        bac_type::BCM_CALLBACK => Some(0x0C),
        bac_type::EFFECT => Some(0x30),
        bac_type::PROJECTILE => Some(0x40),
        bac_type::CAMERA => Some(0x4C),
        bac_type::SOUND => Some(0x10),
        bac_type::TARGET_COL_FLAGS => Some(0x0C),
        bac_type::PART_INVISIBILITY => Some(0x0C),
        bac_type::MOB_STATUS_FLAGS => Some(0x0C),
        bac_type::FUNCTION => Some(0x20),
        bac_type::POST_EFFECT => Some(0x20),
        bac_type::THROW_HANDLER => Some(0x20),
        bac_type::PHYSICS => Some(0x20),
        bac_type::AURA_EFFECT => Some(0x10),
        bac_type::HOMING_MOVEMENT => Some(0x30),
        bac_type::DUAL_SKILL => Some(0x38),
        bac_type::EYE_MOVEMENT => Some(0x20),
        bac_type::TRANSPARENCY_2 => Some(0x40),
        bac_type::CHARGE_B => Some(0x10),
        bac_type::MOB_PARAM_1E => Some(0x30),
        bac_type::EFFECT_HOLD => Some(0x18),
        bac_type::TOON_COLORS => Some(0x24),
        _ => None,
    }
}

/// Parsed `#BAC` battle action archive.
#[derive(Debug, Clone)]
pub struct BacFile {
    /// Header float parameters (`0x20..0x4F`; index 9 = `+0x44` `default_blend_time`).
    pub header_floats: [f32; 12],
    pub entries: Vec<BacEntry>,
}

impl BacFile {
    /// Default animation blend time (`BacFile + 0x44`, typically `0.3`s).
    pub fn default_blend_time(&self) -> f32 {
        self.header_floats[9]
    }

    pub fn entry(&self, local_id: usize) -> Option<&BacEntry> {
        self.entries.get(local_id).filter(|e| !e.is_empty())
    }

    pub fn active_entry_count(&self) -> usize {
        self.entries.iter().filter(|e| !e.is_empty()).count()
    }

    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#BAC")?;
        check(d, 0, 0x60)?;
        let entry_count = u32_at(d, 0x08)? as usize;
        let entries_off = u64_at(d, 0x10)? as usize;
        let header_floats = f32s_at::<12>(d, 0x20)?;

        let mut entries = Vec::with_capacity(entry_count);
        for idx in 0..entry_count {
            let eoff = entries_off + idx * 0x10;
            let flags = u32_at(d, eoff)?;
            let type_list_count = u16_at(d, eoff + 4)? as usize;
            let unk06 = u16_at(d, eoff + 6)?;
            let type_list_off = u64_at(d, eoff + 8)? as usize;

            let mut types = Vec::with_capacity(type_list_count);
            if (flags & 0x8000_0000) == 0 && type_list_off != 0 {
                for t in 0..type_list_count {
                    let toff = type_list_off + t * 0x10;
                    let type_id = u16_at(d, toff)?;
                    let count = u16_at(d, toff + 2)?;
                    let data_off = u64_at(d, toff + 8)?;
                    types.push(parse_type_items(d, type_id, count, data_off)?);
                }
            }

            entries.push(BacEntry {
                index: idx,
                flags,
                unk06,
                types,
            });
        }

        Ok(Self {
            header_floats,
            entries,
        })
    }
}

fn parse_type_items(d: &[u8], type_id: u16, count: u16, data_off: u64) -> Result<BacTypeItems> {
    let n = count as usize;
    let base = data_off as usize;
    if n == 0 || base == 0 {
        return Ok(empty_type_items(type_id, count, data_off));
    }

    match type_id {
        bac_type::ANIMATION => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x24;
                out.push(BacAnimation {
                    hdr: BacItemHeader::parse(d, o)?,
                    ean_type: i16_at(d, o + 0x08)?,
                    ean_index: i16_at(d, o + 0x0A)?,
                    flags: u32_at(d, o + 0x0C)?,
                    frame_start: i16_at(d, o + 0x10)?,
                    frame_end: i16_at(d, o + 0x12)?,
                    frame_loop: i16_at(d, o + 0x14)?,
                    unk16: u16_at(d, o + 0x16)?,
                    speed: f32_at(d, o + 0x18)?,
                    blend_weight: f32_at(d, o + 0x1C)?,
                    blend_time: f32_at(d, o + 0x20)?,
                });
            }
            Ok(BacTypeItems::Animation(out))
        }
        bac_type::HITBOX => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x40;
                out.push(BacHitbox {
                    hdr: BacItemHeader::parse(d, o)?,
                    bdm_entry_id: u16_at(d, o + 0x08)?,
                    hitbox_flags: u16_at(d, o + 0x0A)?,
                    damage_max: u16_at(d, o + 0x0C)?,
                    unk0e: u16_at(d, o + 0x0E)?,
                    unk10: u16_at(d, o + 0x10)?,
                    shape_flags: u8_at(d, o + 0x12)?,
                    bdm_bank: u8_at(d, o + 0x13)?,
                    unk14: u16_at(d, o + 0x14)?,
                    bone_index: u16_at(d, o + 0x16)?,
                    params: f32s_at::<10>(d, o + 0x18)?,
                });
            }
            Ok(BacTypeItems::Hitbox(out))
        }
        bac_type::MOVEMENT => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x24;
                out.push(BacMovement {
                    hdr: BacItemHeader::parse(d, o)?,
                    flags: u32_at(d, o + 0x08)?,
                    vel: f32s_at::<3>(d, o + 0x0C)?,
                    accel: f32s_at::<3>(d, o + 0x18)?,
                });
            }
            Ok(BacTypeItems::Movement(out))
        }
        bac_type::INVULNERABILITY => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x0C;
                out.push(BacInvulnerability {
                    hdr: BacItemHeader::parse(d, o)?,
                    invuln_type: i16_at(d, o + 0x08)?,
                    invuln_flags: u16_at(d, o + 0x0A)?,
                });
            }
            Ok(BacTypeItems::Invulnerability(out))
        }
        bac_type::TIMESCALE => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x0C;
                out.push(BacTimeScale {
                    hdr: BacItemHeader::parse(d, o)?,
                    time_scale: f32_at(d, o + 0x08)?,
                });
            }
            Ok(BacTypeItems::TimeScale(out))
        }
        bac_type::TRACKING => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x10;
                out.push(BacTracking {
                    hdr: BacItemHeader::parse(d, o)?,
                    rate: f32_at(d, o + 0x08)?,
                    mode: u8_at(d, o + 0x0C)?,
                    flags: u8_at(d, o + 0x0D)?,
                    pad0e: u16_at(d, o + 0x0E)?,
                });
            }
            Ok(BacTypeItems::Tracking(out))
        }
        bac_type::CHARGE_A | bac_type::CHARGE_B => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x10;
                out.push(BacCharge {
                    hdr: BacItemHeader::parse(d, o)?,
                    mode: u16_at(d, o + 0x08)?,
                    param: u16_at(d, o + 0x0A)?,
                    loop_frame: i16_at(d, o + 0x0C)?,
                    unk0e: u16_at(d, o + 0x0E)?,
                });
            }
            if type_id == bac_type::CHARGE_A {
                Ok(BacTypeItems::ChargeA(out))
            } else {
                Ok(BacTypeItems::ChargeB(out))
            }
        }
        bac_type::BCM_CALLBACK => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x0C;
                out.push(BacBcmCallback {
                    hdr: BacItemHeader::parse(d, o)?,
                    cancel_flags: u32_at(d, o + 0x08)?,
                });
            }
            Ok(BacTypeItems::BcmCallback(out))
        }
        bac_type::EFFECT => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x30;
                out.push(BacEffect {
                    hdr: BacItemHeader::parse(d, o)?,
                    bank: i16_at(d, o + 0x08)?,
                    bone: u16_at(d, o + 0x0A)?,
                    skill_id: i32_at(d, o + 0x0C)?,
                    effect_id: i32_at(d, o + 0x10)?,
                    pos: f32s_at::<3>(d, o + 0x14)?,
                    rot: f32s_at::<3>(d, o + 0x20)?,
                    flags: u32_at(d, o + 0x2C)?,
                });
            }
            Ok(BacTypeItems::Effect(out))
        }
        bac_type::PROJECTILE => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x40;
                let floats = |at: usize| -> Result<[f32; 3]> {
                    Ok([
                        f32_at(d, o + at)?,
                        f32_at(d, o + at + 4)?,
                        f32_at(d, o + at + 8)?,
                    ])
                };
                let mut unk35 = [0u8; 0x0B];
                unk35.copy_from_slice(slice_at(d, o + 0x35, 0x0B)?);
                out.push(BacProjectile {
                    hdr: BacItemHeader::parse(d, o)?,
                    skill_id: i32_at(d, o + 0x08)?,
                    bsa_entry: i32_at(d, o + 0x0C)?,
                    bone: u16_at(d, o + 0x10)?,
                    position_mode: u8_at(d, o + 0x12)?,
                    direction_mode: u8_at(d, o + 0x13)?,
                    offset: floats(0x14)?,
                    angles: floats(0x20)?,
                    category: u8_at(d, o + 0x2C)? as i8,
                    max_per_owner: u8_at(d, o + 0x2D)?,
                    flags: u16_at(d, o + 0x2E)?,
                    hp_or_lead: f32_at(d, o + 0x30)?,
                    max_active: u8_at(d, o + 0x34)?,
                    unk35,
                });
            }
            Ok(BacTypeItems::Projectile(out))
        }
        bac_type::CAMERA => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x4C;
                let mut track_frames = [0; 9];
                for (k, frames) in track_frames.iter_mut().enumerate() {
                    *frames = u16_at(d, o + 0x38 + k * 2)?;
                }
                out.push(BacCamera {
                    hdr: BacItemHeader::parse(d, o)?,
                    kind: u16_at(d, o + 0x08)?,
                    bone_link: u16_at(d, o + 0x0A)?,
                    ean_index: u16_at(d, o + 0x0C)?,
                    start_frame: u16_at(d, o + 0x0E)?,
                    raw_10: u16_at(d, o + 0x10)?,
                    blend_frames: u16_at(d, o + 0x12)?,
                    track_values: f32s_at(d, o + 0x14)?,
                    track_frames,
                    flags: u16_at(d, o + 0x4A)?,
                });
            }
            Ok(BacTypeItems::Camera(out))
        }
        bac_type::SOUND => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x10;
                out.push(BacSound {
                    hdr: BacItemHeader::parse(d, o)?,
                    acb_type: u16_at(d, o + 0x08)?,
                    flags: u16_at(d, o + 0x0A)?,
                    cue_id: u16_at(d, o + 0x0C)?,
                    unk0e: u16_at(d, o + 0x0E)?,
                });
            }
            Ok(BacTypeItems::Sound(out))
        }
        bac_type::TARGET_COL_FLAGS => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x0C;
                out.push(BacTargetColFlags {
                    hdr: BacItemHeader::parse(d, o)?,
                    flags: u32_at(d, o + 0x08)?,
                });
            }
            Ok(BacTypeItems::TargetColFlags(out))
        }
        bac_type::PART_INVISIBILITY => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x0C;
                out.push(BacPartInvisibility {
                    hdr: BacItemHeader::parse(d, o)?,
                    part_id: i16_at(d, o + 0x08)?,
                    vis_mode: u16_at(d, o + 0x0A)?,
                });
            }
            Ok(BacTypeItems::PartInvisibility(out))
        }
        bac_type::MOB_STATUS_FLAGS => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x0C;
                out.push(BacMobStatusFlags {
                    hdr: BacItemHeader::parse(d, o)?,
                    flags: u32_at(d, o + 0x08)?,
                });
            }
            Ok(BacTypeItems::MobStatusFlags(out))
        }
        bac_type::FUNCTION => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x20;
                out.push(BacFunction {
                    hdr: BacItemHeader::parse(d, o)?,
                    func_type: u16_at(d, o + 0x08)?,
                    unk0a: u16_at(d, o + 0x0A)?,
                    params: f32s_at::<5>(d, o + 0x0C)?,
                });
            }
            Ok(BacTypeItems::Function(out))
        }
        bac_type::POST_EFFECT => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x20;
                out.push(BacPostEffect {
                    hdr: BacItemHeader::parse(d, o)?,
                    effect_id: u32_at(d, o + 0x08)?,
                    bone: u16_at(d, o + 0x0C)?,
                    flags: u16_at(d, o + 0x0E)?,
                    unk10: f32_at(d, o + 0x10)?,
                    offset: f32s_at(d, o + 0x14)?,
                });
            }
            Ok(BacTypeItems::PostEffect(out))
        }
        bac_type::THROW_HANDLER => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x20;
                out.push(BacThrowHandler {
                    hdr: BacItemHeader::parse(d, o)?,
                    flags: u32_at(d, o + 0x08)?,
                    bone_user: u16_at(d, o + 0x0C)?,
                    bone_victim: u16_at(d, o + 0x0E)?,
                    bac_entry_id: i16_at(d, o + 0x10)?,
                    end_state: u16_at(d, o + 0x12)?,
                    pos: f32s_at::<3>(d, o + 0x14)?,
                });
            }
            Ok(BacTypeItems::ThrowHandler(out))
        }
        bac_type::PHYSICS => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x20;
                let mut raw_08_1f = [0u8; 0x18];
                raw_08_1f.copy_from_slice(slice_at(d, o + 0x08, 0x18)?);
                out.push(BacPhysics {
                    hdr: BacItemHeader::parse(d, o)?,
                    raw_08_1f,
                });
            }
            Ok(BacTypeItems::Physics(out))
        }
        bac_type::AURA_EFFECT => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x10;
                out.push(BacAuraEffect {
                    hdr: BacItemHeader::parse(d, o)?,
                    aura_type: u16_at(d, o + 0x08)?,
                    flags: u16_at(d, o + 0x0A)?,
                    unk0c: u32_at(d, o + 0x0C)?,
                });
            }
            Ok(BacTypeItems::AuraEffect(out))
        }
        bac_type::DUAL_SKILL => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x38;
                let side = |at: usize| -> Result<BacDualSide> {
                    Ok(BacDualSide {
                        bone: u16_at(d, at)?,
                        who: i16_at(d, at + 2)?,
                        moved_bone: u16_at(d, at + 4)?,
                        offset: f32s_at::<3>(d, at + 8)?,
                    })
                };
                out.push(BacDualSkill {
                    hdr: BacItemHeader::parse(d, o)?,
                    flags: u32_at(d, o + 0x08)?,
                    sides: [side(o + 0x0C)?, side(o + 0x20)?],
                    next: i16_at(d, o + 0x34)?,
                    end: i16_at(d, o + 0x36)?,
                });
            }
            Ok(BacTypeItems::DualSkill(out))
        }
        bac_type::HOMING_MOVEMENT => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x30;
                let mut pad28 = [0u8; 8];
                pad28.copy_from_slice(slice_at(d, o + 0x28, 8)?);
                out.push(BacHomingMovement {
                    hdr: BacItemHeader::parse(d, o)?,
                    homing_type: u16_at(d, o + 0x08)?,
                    flags: u16_at(d, o + 0x0A)?,
                    speed: f32_at(d, o + 0x0C)?,
                    unk10: i32_at(d, o + 0x10)?,
                    offset: f32s_at::<3>(d, o + 0x14)?,
                    unk20: i32_at(d, o + 0x20)?,
                    unk24: i32_at(d, o + 0x24)?,
                    pad28,
                });
            }
            Ok(BacTypeItems::HomingMovement(out))
        }
        bac_type::EYE_MOVEMENT => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x20;
                out.push(BacEyeMovement {
                    hdr: BacItemHeader::parse(d, o)?,
                    face_type: u16_at(d, o + 0x08)?,
                    flags: u16_at(d, o + 0x0A)?,
                    arg0c: u16_at(d, o + 0x0C)?,
                    arg0e: u16_at(d, o + 0x0E)?,
                    arg10: i32_at(d, o + 0x10)?,
                    arg14: i32_at(d, o + 0x14)?,
                    arg18: f32_at(d, o + 0x18)?,
                    arg1c: f32_at(d, o + 0x1C)?,
                });
            }
            Ok(BacTypeItems::EyeMovement(out))
        }
        bac_type::TRANSPARENCY_2 => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x40;
                out.push(BacTransparency2 {
                    hdr: BacItemHeader::parse(d, o)?,
                    mode: u8_at(d, o + 0x08)?,
                    hide_x: u8_at(d, o + 0x09)?,
                    hide_y: u8_at(d, o + 0x0A)?,
                    show_x: u8_at(d, o + 0x0B)?,
                    show_y: u8_at(d, o + 0x0C)?,
                    skew_x: u8_at(d, o + 0x0D)?,
                    skew_y: u8_at(d, o + 0x0E)?,
                    stripe_period: u8_at(d, o + 0x0F)?,
                    stripe_dim: f32_at(d, o + 0x10)?,
                    tint: f32s_at::<4>(d, o + 0x14)?,
                    fresnel: f32s_at::<3>(d, o + 0x24)?,
                    unk30: f32s_at::<4>(d, o + 0x30)?,
                });
            }
            Ok(BacTypeItems::Transparency2(out))
        }
        bac_type::MOB_PARAM_1E => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x30;
                let mut pad0c = [0u8; 0x24];
                pad0c.copy_from_slice(slice_at(d, o + 0x0C, 0x24)?);
                out.push(BacMobParam {
                    hdr: BacItemHeader::parse(d, o)?,
                    value: f32_at(d, o + 0x08)?,
                    pad0c,
                });
            }
            Ok(BacTypeItems::MobParam(out))
        }
        bac_type::EFFECT_HOLD => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x18;
                out.push(BacEffectHold {
                    hdr: BacItemHeader::parse(d, o)?,
                    package_id: i16_at(d, o + 0x08)?,
                    bank: i16_at(d, o + 0x0A)?,
                    effect_id: i16_at(d, o + 0x0C)?,
                    frames: u16_at(d, o + 0x0E)?,
                    flags: u32_at(d, o + 0x10)?,
                });
            }
            Ok(BacTypeItems::EffectHold(out))
        }
        bac_type::TOON_COLORS => {
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let o = base + i * 0x24;
                let colors = |tables: usize, ratio: usize| -> Result<ToonColors> {
                    Ok(ToonColors {
                        main: i16_at(d, o + tables)?,
                        blend: i16_at(d, o + tables + 2)?,
                        ratio: f32_at(d, o + ratio)?,
                    })
                };
                out.push(BacToonColors {
                    hdr: BacItemHeader::parse(d, o)?,
                    start: colors(0x08, 0x10)?,
                    end: colors(0x0C, 0x14)?,
                });
            }
            Ok(BacTypeItems::ToonColors(out))
        }
        _ => {
            // Preserve extended/unknown BAC types without failing the whole file.
            Ok(BacTypeItems::Other(BacRawList {
                type_id,
                count,
                data_offset: data_off,
                raw: Vec::new(),
            }))
        }
    }
}

fn empty_type_items(type_id: u16, count: u16, data_off: u64) -> BacTypeItems {
    match type_id {
        bac_type::ANIMATION => BacTypeItems::Animation(Vec::new()),
        bac_type::HITBOX => BacTypeItems::Hitbox(Vec::new()),
        bac_type::MOVEMENT => BacTypeItems::Movement(Vec::new()),
        bac_type::INVULNERABILITY => BacTypeItems::Invulnerability(Vec::new()),
        bac_type::TIMESCALE => BacTypeItems::TimeScale(Vec::new()),
        bac_type::TRACKING => BacTypeItems::Tracking(Vec::new()),
        bac_type::CHARGE_A => BacTypeItems::ChargeA(Vec::new()),
        bac_type::BCM_CALLBACK => BacTypeItems::BcmCallback(Vec::new()),
        bac_type::EFFECT => BacTypeItems::Effect(Vec::new()),
        bac_type::PROJECTILE => BacTypeItems::Projectile(Vec::new()),
        bac_type::CAMERA => BacTypeItems::Camera(Vec::new()),
        bac_type::SOUND => BacTypeItems::Sound(Vec::new()),
        bac_type::TARGET_COL_FLAGS => BacTypeItems::TargetColFlags(Vec::new()),
        bac_type::PART_INVISIBILITY => BacTypeItems::PartInvisibility(Vec::new()),
        bac_type::MOB_STATUS_FLAGS => BacTypeItems::MobStatusFlags(Vec::new()),
        bac_type::FUNCTION => BacTypeItems::Function(Vec::new()),
        bac_type::POST_EFFECT => BacTypeItems::PostEffect(Vec::new()),
        bac_type::THROW_HANDLER => BacTypeItems::ThrowHandler(Vec::new()),
        bac_type::PHYSICS => BacTypeItems::Physics(Vec::new()),
        bac_type::AURA_EFFECT => BacTypeItems::AuraEffect(Vec::new()),
        bac_type::HOMING_MOVEMENT => BacTypeItems::HomingMovement(Vec::new()),
        bac_type::DUAL_SKILL => BacTypeItems::DualSkill(Vec::new()),
        bac_type::EYE_MOVEMENT => BacTypeItems::EyeMovement(Vec::new()),
        bac_type::TRANSPARENCY_2 => BacTypeItems::Transparency2(Vec::new()),
        bac_type::CHARGE_B => BacTypeItems::ChargeB(Vec::new()),
        bac_type::MOB_PARAM_1E => BacTypeItems::MobParam(Vec::new()),
        bac_type::EFFECT_HOLD => BacTypeItems::EffectHold(Vec::new()),
        bac_type::TOON_COLORS => BacTypeItems::ToonColors(Vec::new()),
        _ => BacTypeItems::Other(BacRawList {
            type_id,
            count,
            data_offset: data_off,
            raw: Vec::new(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_bac_entry() {
        let mut buf = vec![0u8; 0xA4];
        buf[0..4].copy_from_slice(b"#BAC");
        buf[4..6].copy_from_slice(&0xFFFEu16.to_le_bytes());
        buf[0x08..0x0C].copy_from_slice(&1u32.to_le_bytes()); // 1 entry
        buf[0x10..0x18].copy_from_slice(&0x60u64.to_le_bytes()); // entries_off
        buf[0x44..0x48].copy_from_slice(&0.3f32.to_le_bytes()); // default_blend_time

        // Entry 0 at 0x60 (16 bytes)
        buf[0x64..0x66].copy_from_slice(&1u16.to_le_bytes()); // 1 type list
        buf[0x68..0x70].copy_from_slice(&0x70u64.to_le_bytes()); // type_list_off

        // TypeList 0 at 0x70 (16 bytes): Animation, count=1, data_off=0x80
        buf[0x70..0x72].copy_from_slice(&bac_type::ANIMATION.to_le_bytes());
        buf[0x72..0x74].copy_from_slice(&1u16.to_le_bytes());
        buf[0x78..0x80].copy_from_slice(&0x80u64.to_le_bytes());

        // Animation item at 0x80 (0x24 bytes)
        buf[0x80..0x82].copy_from_slice(&0i16.to_le_bytes());
        buf[0x82..0x84].copy_from_slice(&12i16.to_le_bytes());
        buf[0x88..0x8A].copy_from_slice(&5i16.to_le_bytes()); // ean_type
        buf[0x8A..0x8C].copy_from_slice(&42i16.to_le_bytes()); // ean_index
        buf[0x92..0x94].copy_from_slice(&(-1i16).to_le_bytes()); // frame_end
        buf[0x98..0x9C].copy_from_slice(&1.5f32.to_le_bytes()); // speed

        let bac = BacFile::parse(&buf).unwrap();
        assert!((bac.default_blend_time() - 0.3).abs() < 1e-6);
        let e = bac.entry(0).unwrap();
        let anims = e.animations();
        assert_eq!(anims.len(), 1);
        assert_eq!(anims[0].ean_type, 5);
        assert_eq!(anims[0].ean_index, 42);
        assert_eq!(anims[0].hdr.duration, 12);
        assert!((anims[0].speed - 1.5).abs() < 1e-6);
    }

    #[test]
    fn parses_throw_handler_layout_matching_mob_action_vf27() {
        let mut buf = vec![0u8; 0xA0];
        buf[0..4].copy_from_slice(b"#BAC");
        buf[4..6].copy_from_slice(&0xFFFEu16.to_le_bytes());
        buf[0x08..0x0C].copy_from_slice(&1u32.to_le_bytes());
        buf[0x10..0x18].copy_from_slice(&0x60u64.to_le_bytes());
        // Entry 0 at 0x60
        buf[0x64..0x66].copy_from_slice(&1u16.to_le_bytes());
        buf[0x68..0x70].copy_from_slice(&0x70u64.to_le_bytes());
        // TypeList 0 at 0x70: ThrowHandler (0x11), count=1, data_off=0x80
        buf[0x70..0x72].copy_from_slice(&bac_type::THROW_HANDLER.to_le_bytes());
        buf[0x72..0x74].copy_from_slice(&1u16.to_le_bytes());
        buf[0x78..0x80].copy_from_slice(&0x80u64.to_le_bytes());
        // ThrowHandler at 0x80 (0x20 bytes)
        buf[0x80..0x82].copy_from_slice(&58i16.to_le_bytes()); // start_time
        buf[0x82..0x84].copy_from_slice(&102i16.to_le_bytes()); // duration
        buf[0x88..0x8C].copy_from_slice(&0x0010_0201u32.to_le_bytes()); // flags
        buf[0x8C..0x8E].copy_from_slice(&22u16.to_le_bytes()); // bone_user
        buf[0x8E..0x90].copy_from_slice(&19u16.to_le_bytes()); // bone_victim
        buf[0x90..0x92].copy_from_slice(&603i16.to_le_bytes()); // bac_entry_id
        buf[0x92..0x94].copy_from_slice(&2u16.to_le_bytes()); // end_state
        buf[0x94..0x98].copy_from_slice(&0.25f32.to_le_bytes()); // pos.x
        buf[0x98..0x9C].copy_from_slice(&(-0.5f32).to_le_bytes()); // pos.y
        buf[0x9C..0xA0].copy_from_slice(&1.0f32.to_le_bytes()); // pos.z

        let bac = BacFile::parse(&buf).unwrap();
        let e = bac.entry(0).unwrap();
        let BacTypeItems::ThrowHandler(items) = &e.types[0] else {
            panic!("expected ThrowHandler");
        };
        assert_eq!(items.len(), 1);
        let th = items[0];
        assert_eq!(th.hdr.start_time, 58);
        assert_eq!(th.hdr.duration, 102);
        assert_eq!(th.flags, 0x0010_0201);
        assert_eq!(th.bone_user, 22);
        assert_eq!(th.bone_victim, 19);
        assert_eq!(th.bac_entry_id, 603);
        assert_eq!(th.end_state, 2);
        assert_eq!(th.pos, [0.25, -0.5, 1.0]);
    }

    #[test]
    fn parses_transparency2_layout() {
        let mut buf = vec![0u8; 0xC0];
        buf[0..4].copy_from_slice(b"#BAC");
        buf[4..6].copy_from_slice(&0xFFFEu16.to_le_bytes());
        buf[0x08..0x0C].copy_from_slice(&1u32.to_le_bytes());
        buf[0x10..0x18].copy_from_slice(&0x60u64.to_le_bytes());
        buf[0x64..0x66].copy_from_slice(&1u16.to_le_bytes());
        buf[0x68..0x70].copy_from_slice(&0x70u64.to_le_bytes());
        buf[0x70..0x72].copy_from_slice(&bac_type::TRANSPARENCY_2.to_le_bytes());
        buf[0x72..0x74].copy_from_slice(&1u16.to_le_bytes());
        buf[0x78..0x80].copy_from_slice(&0x80u64.to_le_bytes());

        // Transparency2 at 0x80 (0x40 bytes)
        buf[0x80..0x82].copy_from_slice(&1i16.to_le_bytes()); // start_time
        buf[0x82..0x84].copy_from_slice(&8i16.to_le_bytes()); // duration
        buf[0x88] = 2; // mode
        buf[0x89] = 0; // hide_x
        buf[0x8A] = 10; // hide_y
        buf[0x8B] = 1; // show_x
        buf[0x8C] = 30; // show_y
        buf[0x8D] = 1; // skew_x
        buf[0x8E] = 3; // skew_y
        buf[0x8F] = 5; // stripe_period
        buf[0x90..0x94].copy_from_slice(&0.6f32.to_le_bytes()); // stripe_dim
        buf[0x94..0x98].copy_from_slice(&1.0f32.to_le_bytes()); // tint.r
        buf[0x98..0x9C].copy_from_slice(&0.5f32.to_le_bytes()); // tint.g
        buf[0x9C..0xA0].copy_from_slice(&0.25f32.to_le_bytes()); // tint.b
        buf[0xA0..0xA4].copy_from_slice(&0.75f32.to_le_bytes()); // tint.a
        buf[0xA4..0xA8].copy_from_slice(&0.4f32.to_le_bytes()); // fresnel.desat
        buf[0xA8..0xAC].copy_from_slice(&2.5f32.to_le_bytes()); // fresnel.rim_scale
        buf[0xAC..0xB0].copy_from_slice(&3.0f32.to_le_bytes()); // fresnel.rim_power
        buf[0xB0..0xB4].copy_from_slice(&1.0f32.to_le_bytes()); // unk30

        let bac = BacFile::parse(&buf).unwrap();
        let e = bac.entry(0).unwrap();
        let items = e.transparency2();
        assert_eq!(items.len(), 1);
        let t = items[0];
        assert_eq!(t.hdr.start_time, 1);
        assert_eq!(t.hdr.duration, 8);
        assert_eq!(t.mode, 2);
        assert_eq!((t.hide_x, t.hide_y, t.show_x, t.show_y), (0, 10, 1, 30));
        assert_eq!((t.skew_x, t.skew_y), (1, 3));
        assert_eq!((t.stripe_period, t.stripe_dim), (5, 0.6));
        assert_eq!(t.tint, [1.0, 0.5, 0.25, 0.75]);
        assert_eq!(t.fresnel, [0.4, 2.5, 3.0]);
        assert_eq!(t.unk30, [1.0, 0.0, 0.0, 0.0]);
        assert_eq!(known_item_stride(bac_type::TRANSPARENCY_2), Some(0x40));
    }
}

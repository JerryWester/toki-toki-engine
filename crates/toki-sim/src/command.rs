//! Port of `XG::Game::Battle::Command`: the fighter's 64-frame input ring,
//! stick-direction classifier and `#BCM` command-tree evaluator.
//!
//! Source: `dbxv2_slop_decomp/src/DBXV2/Game/Battle/Command.cpp` and
//! `include/DBXV2/Game/Battle/Command.h`. Function and member names follow
//! the decomp (with its addresses) so the two can be read side by side.
//!
//! Differences from the original, all deliberate:
//!
//! - **Time is counted in ticks.** The game stamps ring frames and button
//!   presses with `Timer::GetTotalTime()` seconds and compares them with
//!   `frames / 60`. Here every stamp is the command's own tick counter, which
//!   is the same thing at a fixed 60 Hz and keeps rollback deterministic.
//!   Frame-delta accumulators (`GetFrameDelta() * GetNominalFrameRate()`)
//!   add exactly `1.0` per tick.
//! - **The owning `Mob` is a trait.** Everything `Command` reads from its
//!   `Mob` (`CommandMobView` in the decomp: flags, `MobAction` cancel windows,
//!   resource checks) goes through [`CommandMob`]. Cancel windows come from
//!   the ported `crate::mob_action::MobAction`; until `Mob` is ported, the
//!   trait's defaults stand in for the rest.
//! - **BCM files are indices, not pointers.** `BcmFile*`/`BcmEntry*` become
//!   [`BcmSlot`] plus an entry index into `toki_formats::bcm::BcmFile`.
//! - **Not ported:** the system-UI blanking in `vf03`, pad-slot remapping
//!   under `Mob +0x78 & 0x80` (`kPadBlockTable`), and the D-pad mash inputs in
//!   `vf04` (there is no D-pad in [`PlayerInput`] yet).
//! - **Timing globals** `g_141581800..g_141581814` are zero-initialized
//!   data that six static initializers (0x140002cf0..0x140002dd2) fill with
//!   `frames / g_1415817fc`, where `g_1415817fc = (int)(60.0 / target_fps)`
//!   is 1 at the game's 60 fps. [`CommandTiming::DEFAULT`] holds the results.

use std::sync::Arc;

use glam::Vec3;
use toki_formats::bcm::{BcmEntry, BcmFile, BcmHoldType};
use toki_formats::skill::{SkillAsset, SkillChanges};

use crate::checksum::{Checksum, StateHasher};
use crate::input::{PlayerInput, buttons as btn};
use crate::math;
use crate::mob_action::{SLOT_BASE_IDS, slot};
use crate::pad::{CommandPad, PadLayout, PadOutput};

/// Ring length (`Command::m_ring20[64]`).
pub const RING_LEN: usize = 64;
const RING_MASK: usize = RING_LEN - 1;

/// `BCM_BTN_CONSUMED_FRAME`: ring frame already used by a committed command.
pub const CONSUMED_FRAME: u32 = 0x8000_0000;

/// Directional bits (`BcmDirBit`), mirrored from `toki_formats::bcm::dir_bits`.
pub mod dir {
    pub const CHARA_FWD: u32 = 0x0001;
    pub const CHARA_BACK: u32 = 0x0002;
    pub const CHARA_LEFT: u32 = 0x0004;
    pub const CHARA_RIGHT: u32 = 0x0008;
    pub const FLICK: u32 = 0x0010;
    pub const CAM_UP: u32 = 0x0020;
    pub const CAM_DOWN: u32 = 0x0040;
    pub const CAM_LEFT: u32 = 0x0080;
    pub const CAM_RIGHT: u32 = 0x0100;
    /// Not in the game: the flick comes from a button. No BCM entry asks for it.
    pub const BUTTON_FLICK: u32 = 0x8000_0000;
}

/// `kHoldTrackButtons` (0x140f89c10): buttons whose hold time is tracked.
const HOLD_TRACK_BUTTONS: [u32; 8] = [
    0,
    btn::LIGHT,
    btn::HEAVY,
    btn::KIBLAST,
    btn::JUMP,
    btn::SKILL_MOD,
    btn::BOOST,
    btn::RADAR,
];

/// `kSkillSlotPriority` (0x140f89c30): skill BCM search order.
const SKILL_SLOT_PRIORITY: [i32; 9] = [4, 5, 6, 8, -1, 0, 1, 2, 3];

/// `kSkillInputMasks` (0x140f89c58): virtual button per skill slot.
/// Slots: 0-3 Super 1-4, 4-5 Ultimate 1-2, 6 Evasive, 7 Ki blast, 8 Awoken.
pub const SKILL_INPUT_MASKS: [u32; 9] = [
    btn::SUPER1,
    btn::SUPER2,
    btn::SUPER3,
    btn::SUPER4,
    btn::ULT1,
    btn::ULT2,
    btn::EVASIVE,
    btn::KIBLAST,
    btn::AWOKEN,
];

/// Cancel categories `EvaluateBcm` asks `vf37` about, in order.
const EVALUATED_CANCEL_CATEGORIES: [u32; 11] = [
    0x0000_0001,
    0x0000_0004,
    0x0000_0080,
    0x0000_0100,
    0x0000_0200,
    0x0000_0400,
    0x0000_0800,
    0x0000_1000,
    0x0001_0000,
    0x0002_0000,
    0x0020_0000,
];

/// The 16 categories `vf37` scans while `Mob +0x54 & 0x100` is set.
const ALL_CANCEL_CATEGORIES: [u32; 16] = [
    0x0000_0001,
    0x0000_0002,
    0x0000_0008,
    0x0000_0080,
    0x0000_0100,
    0x0000_0200,
    0x0000_0400,
    0x0000_0800,
    0x0000_1000,
    0x0000_2000,
    0x0000_4000,
    0x0000_8000,
    0x0001_0000,
    0x0002_0000,
    0x0010_0000,
    0x0020_0000,
];

/// Input timing windows in 60 Hz frames (`g_141581800..g_141581814`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandTiming {
    /// `g_141581800`: base input buffer window.
    pub input_buffer: i32,
    /// `g_141581804`: multi-button press tolerance.
    pub multi_button: i32,
    /// `g_141581808`: "tapped recently" window.
    pub tap_window: i32,
    /// `g_14158180c`: neutral frames needed before a flick.
    pub flick_neutral: i32,
    /// `g_141581810`: double-tap ascend window.
    pub double_tap_ascend: i32,
    /// `g_141581814`: frames scanned back over a held direction for a flick.
    pub flick_scan: i32,
}

impl CommandTiming {
    /// Values from DBXV2.exe 1.27.00's static initializers at 60 fps
    /// (each is `N / g_1415817fc`, and `g_1415817fc` is 1 at 60 fps).
    pub const DEFAULT: Self = Self {
        input_buffer: 6,
        multi_button: 6,
        tap_window: 24,
        flick_neutral: 6,
        double_tap_ascend: 12,
        flick_scan: 3,
    };
}

impl Default for CommandTiming {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// `g_14157f99c` as battle setup writes it: skill slot `i`'s BAC entries are
/// merged into the character's BAC at `1500 + 100 * i`.
pub const SKILL_BAC_BASE: [i32; 9] = [1500, 1600, 1700, 1800, 1900, 2000, 2100, 2200, 2300];

/// A fighter's command trees: the character `_PLAYER.bcm` plus equipped
/// skill BCMs. Static data loaded from `data.cpk`, shared between snapshots.
#[derive(Debug, Clone)]
pub struct BcmSet {
    /// `m_baseBcmD50`.
    pub base: Option<BcmFile>,
    /// `m_skillBcmD58[9]`, indexed like [`SKILL_INPUT_MASKS`].
    pub skills: [Option<BcmFile>; 9],
    /// `g_14157f99c[9]`: BAC id offset per skill slot, applied by
    /// [`patch_bcm_skill_offsets`]. Filled at battle setup (0x1400ed820,
    /// again near 0x1400f56e0) with [`SKILL_BAC_BASE`]. The decomp's `Mob` TU
    /// names the same address `g_mob_level_thresholds`, which these values
    /// do not support.
    pub skill_bac_base: [i32; 9],
    /// What replaces this set while the awoken skill has the fighter
    /// transformed. Most have none.
    pub form: Option<Arc<BcmSet>>,
    /// [`Self::set_form_skills`] was used for this one.
    pub has_form_skills: bool,
}

impl Default for BcmSet {
    fn default() -> Self {
        Self {
            base: None,
            skills: Default::default(),
            skill_bac_base: SKILL_BAC_BASE,
            form: None,
            has_form_skills: false,
        }
    }
}

impl BcmSet {
    pub fn with_base(base: BcmFile) -> Self {
        Self {
            base: Some(base),
            ..Default::default()
        }
    }

    /// Adds the character's commands for the time that its awoken skill has it
    /// transformed. Everything else has to be in the set already.
    pub fn set_form_commands(&mut self, base: BcmFile) {
        let mut form = self.take_form();
        form.base = Some(base);
        self.form = Some(Arc::new(form));
    }

    /// The skills that change while the awoken skill has the character
    /// transformed. The others have to be in the set already.
    pub fn set_form_skills(&mut self, changes: &SkillChanges<SkillAsset>) {
        if changes.is_empty() {
            return;
        }
        let mut form = self.take_form();
        for (slot, skill) in changes {
            form.skills[*slot] = skill.as_ref().and_then(|s| s.bcm.clone());
        }
        form.has_form_skills = true;
        self.form = Some(Arc::new(form));
    }

    /// The set of the form so far, or one like this.
    fn take_form(&mut self) -> Self {
        let form = self.form.take();
        form.map_or_else(|| self.clone(), |form| Self::clone(&form))
    }

    pub fn file(&self, slot: BcmSlot) -> Option<&BcmFile> {
        match slot {
            BcmSlot::Base => self.base.as_ref(),
            BcmSlot::Skill(i) => self.skills.get(i as usize).and_then(Option::as_ref),
        }
    }

    fn entry(&self, node: NodeRef) -> Option<&BcmEntry> {
        self.file(node.slot).and_then(|f| f.get(node.index))
    }

    /// `BcmFile::GetRootEntry`.
    fn root(&self, slot: BcmSlot) -> Option<NodeRef> {
        let file = self.file(slot)?;
        (!file.entries.is_empty()).then_some(NodeRef { slot, index: 0 })
    }
}

/// Which BCM file a node lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BcmSlot {
    Base,
    Skill(u8),
}

impl BcmSlot {
    /// See [`CommandResult::action_base`].
    pub(crate) fn action_base(self) -> i32 {
        match self {
            Self::Base => SLOT_BASE_IDS[slot::CHARA],
            Self::Skill(_) => 0,
        }
    }

    /// The skill slot whose file it is.
    pub(crate) fn skill_index(self) -> Option<usize> {
        match self {
            Self::Base => None,
            Self::Skill(index) => Some(usize::from(index)),
        }
    }
}

/// A node in one of the fighter's BCM files (a `BcmEntry*` in the game).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NodeRef {
    pub slot: BcmSlot,
    pub index: usize,
}

impl NodeRef {
    /// `BcmFile::ResolveOffset` on one of this node's links, in `slot`.
    fn link(slot: BcmSlot, index: Option<usize>) -> Option<NodeRef> {
        index.map(|index| NodeRef { slot, index })
    }
}

/// `PatchBcmSkillOffsets` (0x140195db0): a skill numbers its actions from the
/// start of its own BAC file. Moves the seven action ids of an entry to where
/// that file begins. The optional ones say "none" with 0 (`+0x22..+0x28`) or
/// a negative id (`+0x2a`, `+0x2c`), which stays as it is.
pub fn patch_bcm_skill_offsets(entry: &mut BcmEntry, base: i32) {
    let base = base as i16;
    entry.bac_id = entry.bac_id.wrapping_add(base);
    for (i, raw) in entry.aux_22[..6].iter_mut().enumerate() {
        let id = *raw as i16;
        let lowest = if i < 4 { 1 } else { 0 };
        if id >= lowest {
            *raw = id.wrapping_add(base) as u16;
        }
    }
}

/// One frame in the input ring (`CommandInputFrame`, 0x30 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct InputFrame {
    /// `m_buttons00`: button bits; [`CONSUMED_FRAME`] once used.
    pub buttons: u32,
    /// `m_dirFlags04`: [`dir`] bits.
    pub dir: u32,
    /// `m_stick10`: pad stick `(x, 0, z)`.
    pub stick: Vec3,
    /// `m_hitstopOrGuard20`: extends the buffer window while set.
    pub hitstop: bool,
}

/// A matched command (`CommandResult`, 0x90 bytes).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CommandResult {
    /// `m_flags00`: bit 31 valid; bits 8..11 skill slot + 1 (0 for base).
    pub flags: u32,
    /// `m_bcmFile08` + `m_bcmEntry10`.
    pub node: Option<NodeRef>,
    /// `m_holdFrames18`: hold duration for `ReleaseAfter` entries.
    pub hold_frames: i32,
    /// `m_mobUnk10c_1c`: `Mob +0x10c` at commit.
    pub mob_unk10c: i32,
    /// `m_resolvedEntry20`: entry copy with skill BAC offsets applied.
    pub resolved: Option<BcmEntry>,
}

impl CommandResult {
    pub fn is_valid(&self) -> bool {
        self.flags & 0x8000_0000 != 0 && self.node.is_some()
    }

    /// Skill slot that produced the command, or `None` for the base BCM.
    pub fn skill_slot(&self) -> Option<u8> {
        match (self.flags >> 8) & 0xf {
            0 => None,
            n => Some(n as u8 - 1),
        }
    }

    /// What to add to the action ids of the resolved entry to get absolute
    /// ones. Those of a skill are absolute already
    /// ([`patch_bcm_skill_offsets`]); those of the character's BCM are local
    /// to `_PLAYER.bac`.
    pub(crate) fn action_base(&self) -> Option<i32> {
        Some(self.node?.slot.action_base())
    }

    /// BAC action index to play (resolved entry's `bac_id`).
    pub fn bac_id(&self) -> Option<i16> {
        self.resolved.map(|e| e.bac_id)
    }
}

/// What `Command` reads from its owning `Mob` (`CommandMobView` in the
/// decomp). Method names keep the decomp's offsets or addresses where the
/// meaning is not known yet. The defaults describe an idle fighter with no
/// action-driven cancel windows.
pub trait CommandMob {
    /// `Mob::GetTraining` (0x1400c9340). 1 and 3 are training/CPU modes.
    fn training(&self) -> i32 {
        0
    }
    /// `Mob +0x40`.
    fn mode_40(&self) -> i32 {
        0
    }
    /// `Mob +0x54` (bit 0x100: action-locked; bit 0x2000: hitstop/guard).
    fn flags_54(&self) -> u32 {
        0
    }
    /// `Mob +0x58` (skill-slot locks).
    fn flags_58(&self) -> u32 {
        0
    }
    /// `Mob +0x60`.
    fn flags_60(&self) -> u32 {
        0
    }
    /// `Mob +0x68`.
    fn flags_68(&self) -> u32 {
        0
    }
    /// `Mob +0x78` (0x20: skip BCM evaluation; 0x40: drop this frame's
    /// buttons; 0x80: pad remap blocking).
    fn flags_78(&self) -> u32 {
        0
    }
    /// `Mob +0x1df8`.
    fn flags_1df8(&self) -> u32 {
        0
    }
    /// `Mob +0x10c`, copied into each result.
    fn unk_10c(&self) -> i32 {
        0
    }
    /// `Mob +0x11a0` status hook's `+0x214`, or 0 when there is no hook.
    fn status_hook_214(&self) -> i32 {
        0
    }
    /// `Mob::Func120030` (0x140120030).
    fn func_120030(&self) -> i32 {
        0
    }
    /// `MobAction +0xb8`: current action id.
    fn action_id(&self) -> i32 {
        -1
    }
    /// `MobAction::GetCurrentFrame` (0x1400f4b80), 16.16 fixed point.
    fn action_frame(&self) -> u32 {
        0
    }
    /// The same when `Command` looks for commands, before the action moves on.
    fn command_frame(&self) -> u32 {
        self.action_frame()
    }
    /// `MobAction +0x3f0`: action state.
    fn action_state(&self) -> i32 {
        0
    }
    /// `MobAction::HasCancelMask` (0x1400f4db0).
    fn has_cancel_mask(&self, _mask: u32) -> i32 {
        0
    }
    /// `MobAction::CheckCancelFlag` (0x1400f5730) at a whole frame.
    fn check_cancel_flag(&self, _mask: u32, _frame: i32) -> bool {
        false
    }
    /// `Mob::IsFlag0D02D0` (0x1400d02d0).
    fn is_flag_0d02d0(&self) -> bool {
        false
    }
    /// `Mob` vf56: BCM entry's `mob_cond` byte.
    fn check_bcm_mob_cond(&self, _cond: u8) -> bool {
        true
    }
    /// `Mob` vf57 (0x1400c4bf0): the resolved entry's activator conditions
    /// (`+0x18`, XV2-Tools' `PrimaryActivatorConditions`) and its costs.
    fn check_bcm_resources(&self, _slot: BcmSlot, _resolved: &BcmEntry, _hold: bool) -> bool {
        true
    }
    /// `Mob` vf58 (0x1400c6120): the entry's `+0x1c` mask of mob states
    /// it may start from (XV2-Tools' `ActivatorState`).
    fn check_bcm_bac_entry(&self, _bac_entry_id: u32, _entry: &BcmEntry) -> bool {
        true
    }
    /// `Mob::CanUseSkill` (0x1400d0990).
    fn can_use_skill(&self, _slot: i32) -> bool {
        true
    }
    /// `Mob::IsSkillSealed` (0x1400cfa10).
    fn is_skill_sealed(&self, _slot: i32) -> bool {
        false
    }
    /// `Mob::CanUseUltSlot` (0x1400d0430).
    fn can_use_ult_slot(&self, _slot: i32) -> bool {
        true
    }
    /// `IsState120650` (0x140120650) on the action state.
    fn is_state_120650(&self, _state: i32) -> bool {
        false
    }
    /// `xv2p_ProtectIsGbbMode` (0x140086cb0).
    fn is_gbb_mode(&self) -> bool {
        false
    }
    /// `Mob +0x2020` target present and `+0x2134` target mode `<= 1`.
    fn has_lock_target(&self) -> bool {
        false
    }
    /// The way the body faces, for character-relative directions. The game
    /// reads body slot 0, `b_C_Base` (`Chara` vf72, 0x140280fc0), so the turn
    /// of the playing clip counts: after an attack that spins the fighter
    /// round, "back" is toward where the fighter stood facing before.
    fn facing(&self) -> Vec3 {
        Vec3::Z
    }
    /// `Mob` vf32(-1), `Func0CFFC0`, `Func0CFFD0`, vf33(-1): conditions that
    /// end a hold loop in `vf33`.
    fn hold_loop_end_vf32(&self) -> bool {
        false
    }
    fn hold_loop_end_0cffc0(&self) -> bool {
        false
    }
    fn hold_loop_end_0cffd0(&self) -> bool {
        false
    }
    fn hold_loop_end_vf33(&self) -> bool {
        false
    }
}

/// An idle mob with every default (no action, no target).
#[derive(Debug, Clone, Copy, Default)]
pub struct IdleMob;

impl CommandMob for IdleMob {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edge {
    /// `CheckStandEdgeFunc`: all bits pressed now, none last frame.
    Stand,
    /// `CheckReleaseEdgeFunc`: none pressed now, all last frame.
    Release,
}

impl Edge {
    fn test_bits(self, cur: u32, prev: u32, mask: u32) -> bool {
        match self {
            Edge::Stand => cur & mask == mask && prev & mask == 0,
            Edge::Release => cur & mask == 0 && prev & mask == mask,
        }
    }
}

/// The commands of each list that do not need a button to go down, for one tick.
#[derive(Default)]
struct WithoutPress(Vec<(NodeRef, Vec<NodeRef>)>);

impl WithoutPress {
    /// Those in the list that starts at `first`.
    fn of(&mut self, bcm: &BcmSet, first: NodeRef, override_mask: u32) -> &[NodeRef] {
        const ACTIVE: u32 = btn::ACTIVE_FACE | btn::ACTIVE_SUPER | btn::ACTIVE_ULT;
        let known = self.0.iter().position(|(at, _)| *at == first);
        let known = known.unwrap_or_else(|| {
            let next = |node: &NodeRef| NodeRef::link(node.slot, bcm.entry(*node)?.sibling);
            let list = std::iter::successors(Some(first), next).filter(|node| {
                bcm.entry(*node).is_some_and(|e| {
                    let mask = if override_mask != 0 {
                        override_mask
                    } else {
                        e.button_mask
                    };
                    // Without an active skill, its button is none, which always counts as pressed.
                    e.hold_type != BcmHoldType::PressEdge || mask == 0 || mask & ACTIVE != 0
                })
            });
            self.0.push((first, list.collect()));
            self.0.len() - 1
        });
        &self.0[known].1
    }
}

const NEVER: i64 = i64::MIN / 2;

fn is_multi_bit(mask: u32) -> bool {
    mask != 0 && mask & (mask - 1) != 0
}

fn prev_idx(idx: usize) -> usize {
    idx.wrapping_sub(1) & RING_MASK
}

/// How a flick of the stick (the stamina-break input) is detected. Not in
/// the game; a per-player option that both peers must agree on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlickAssist {
    /// The game's rule: the stick must leave neutral (after
    /// [`CommandTiming::flick_neutral`] neutral frames) at most
    /// [`CommandTiming::flick_scan`] frames before the attack press, so the
    /// flick and the press have to land within about 4 frames.
    #[default]
    Original,
    /// The flick counts for [`LENIENT_FLICK_SCAN`] frames after the stick
    /// leaves neutral and needs only [`LENIENT_FLICK_NEUTRAL`] neutral frames
    /// before it.
    Lenient,
    /// Flicks of the stick are no stamina breaks, so a forward flick with an
    /// attack is the attack. The buttons for them still work.
    Off,
}

impl FlickAssist {
    pub const ALL: [Self; 3] = [Self::Original, Self::Lenient, Self::Off];
}

/// [`FlickAssist::Lenient`]'s frames a flick stays live (game: 3).
pub const LENIENT_FLICK_SCAN: i32 = 10;
/// [`FlickAssist::Lenient`]'s neutral frames before a flick (game: 6).
pub const LENIENT_FLICK_NEUTRAL: i32 = 3;
/// Frames a [`crate::pad::Action::FlickForward`] press counts as a forward
/// flick, from the frame it is pressed.
pub const FLICK_BUTTON_FRAMES: u16 = 6;

/// Port of `XG::Game::Battle::Command` (0x1050 bytes, owned at `Mob +0x4e8`).
#[derive(Debug, Clone)]
pub struct Command {
    pub timing: CommandTiming,
    bcm: Arc<BcmSet>,

    /// Tick counter standing in for `Timer::GetTotalTime()`.
    clock: i64,

    enabled: bool,                    // m_enabled10
    mode_14: i32,                     // m_mode14 (1 = training/CPU: buttons come from injection)
    input_mode_18: i32,               // m_inputMode18
    ring: [InputFrame; RING_LEN],     // m_ring20
    ring_head: usize,                 // m_ringHeadC20
    ring_next: usize,                 // m_ringNextC24
    consumed_ring_idx: Option<usize>, // m_consumedRingIdxC28
    ring_ticks: [i64; RING_LEN],      // m_ringTimesC2c
    move_stick: Vec3,                 // m_moveStickD30
    stick_tilt: f32,                  // m_stickTiltD40
    prev_stick_tilt: f32,             // m_prevStickTiltD44
    /// `m_padD48->m_stick100`: this tick's pad stick.
    pad_stick: Vec3,
    cur_slot: Option<BcmSlot>,      // m_curBcmFileDA0
    cur_node: Option<NodeRef>,      // m_curBcmNodeDA8
    cur_trigger_mask: u32,          // m_curTriggerMaskDB0
    cur_skill_slot: i32,            // m_curSkillSlotDB4
    since_commit_frames: f32,       // m_sinceCommitFramesDB8
    hold_cancel_used: bool,         // m_holdCancelUsedDBC
    hold_cancel_active: bool,       // m_holdCancelActiveDC0
    hold_loop_ended: bool,          // m_holdLoopEndedDC4
    hold_loop_frames: f32,          // m_holdLoopFramesDC8
    max_loop_frames: i32,           // m_maxLoopFramesDCC
    disabled_skill_mask: u32,       // m_disabledSkillMaskDD0
    hold_durations: [f32; 8],       // m_holdDurationsDD4
    mash_meter: f32,                // m_mashMeterDF4
    override_pending: bool,         // m_overridePendingDF8
    override_buttons: u32,          // m_overrideButtonsDFC
    override_dir: u32,              // m_overrideDirE00
    override_stick: (f32, f32),     // m_overrideStickXE04/YE08
    result: CommandResult,          // m_resultE10
    buffered_result: CommandResult, // m_bufferedResultEA0
    active_cancel_mask: u32,        // m_activeCancelMaskF30
    has_injected_input: bool,       // m_hasInjectedInputF34
    ai_injected: bool,              // m_aiInjectedF38
    active_hold_btn: u32,           // m_activeHoldBtnF3C
    active_hold_slot: i32,          // m_activeHoldSlotF40
    hold_lock_active: bool,         // m_holdLockActiveF44
    hold_allowed: bool,             // m_holdAllowedF48
    forced_cmd: i32,                // m_forcedCmdFC0
    last_press_ticks: [i64; 32],    // m_lastPressTimeFC4
    pad: CommandPad,                // m_padD48
    pad_out: PadOutput,
    /// Not in the game: see [`FlickAssist`].
    flick_assist: FlickAssist,
    /// Frames [`crate::pad::Action::FlickForward`] has been held.
    flick_button_frames: u16,
}

impl Command {
    /// Constructs and runs `vf01` (Initialize), then enables control.
    pub fn new(bcm: Arc<BcmSet>) -> Self {
        let mut cmd = Self {
            timing: CommandTiming::DEFAULT,
            bcm,
            clock: 0,
            enabled: false,
            mode_14: 0,
            input_mode_18: 0,
            ring: [InputFrame::default(); RING_LEN],
            ring_head: 0,
            ring_next: 0,
            consumed_ring_idx: None,
            ring_ticks: [NEVER; RING_LEN],
            move_stick: Vec3::ZERO,
            stick_tilt: 0.0,
            prev_stick_tilt: 0.0,
            pad_stick: Vec3::ZERO,
            cur_slot: None,
            cur_node: None,
            cur_trigger_mask: 0,
            cur_skill_slot: -1,
            since_commit_frames: 0.0,
            hold_cancel_used: false,
            hold_cancel_active: false,
            hold_loop_ended: false,
            hold_loop_frames: 0.0,
            max_loop_frames: 0,
            disabled_skill_mask: 0,
            hold_durations: [0.0; 8],
            mash_meter: 0.0,
            override_pending: false,
            override_buttons: 0,
            override_dir: 0,
            override_stick: (0.0, 0.0),
            result: CommandResult::default(),
            buffered_result: CommandResult::default(),
            active_cancel_mask: 0,
            has_injected_input: false,
            ai_injected: false,
            active_hold_btn: 0,
            active_hold_slot: -1,
            hold_lock_active: false,
            hold_allowed: false,
            forced_cmd: -1,
            last_press_ticks: [NEVER; 32],
            pad: CommandPad::new(Arc::new(PadLayout::passthrough())),
            pad_out: PadOutput::default(),
            flick_assist: FlickAssist::Original,
            flick_button_frames: 0,
        };
        cmd.initialize();
        cmd.set_control_enabled(true);
        cmd
    }

    pub fn bcm(&self) -> &Arc<BcmSet> {
        &self.bcm
    }

    /// Replaces the command trees (character load or skill change) and
    /// returns to the root.
    pub fn pad_layout(&self) -> &Arc<PadLayout> {
        self.pad.layout()
    }

    /// Sets the button layout that turns [`PlayerInput::buttons`] into BCM
    /// bits. [`Command::new`] starts with [`PadLayout::passthrough`].
    pub fn set_pad_layout(&mut self, layout: Arc<PadLayout>) {
        self.pad.set_layout(layout);
        self.pad_out = PadOutput::default();
        self.flick_button_frames = 0;
    }

    pub fn flick_assist(&self) -> FlickAssist {
        self.flick_assist
    }

    pub fn set_flick_assist(&mut self, assist: FlickAssist) {
        self.flick_assist = assist;
    }

    /// This tick's BCM bits from the pad layout, before the ring.
    pub fn pad_output(&self) -> PadOutput {
        self.pad_out
    }

    pub fn set_bcm(&mut self, bcm: Arc<BcmSet>) {
        self.bcm = bcm;
        self.reset_bcm_state();
    }

    /// `SetBaseBcm` (0x1401f7ba0): other commands of the character, in the
    /// middle of a battle. The awoken skill has to be the same.
    pub(crate) fn swap_base(&mut self, bcm: Arc<BcmSet>) {
        if self.bcm.has_form_skills || bcm.has_form_skills {
            return self.swap_all(bcm);
        }
        self.bcm = bcm;
        // The game goes on in the old file, which a combo cannot do here.
        if self.cur_slot == Some(BcmSlot::Base) {
            self.reset_bcm_state();
        }
    }

    /// The commands of another character. It has the same awoken skill (slot 8),
    /// which goes on.
    pub(crate) fn swap_all(&mut self, bcm: Arc<BcmSet>) {
        self.bcm = bcm;
        if self.cur_slot != Some(BcmSlot::Skill(8)) {
            self.reset_bcm_state();
        }
    }

    // ------------------------------------------------------------------
    // Per-tick driver
    // ------------------------------------------------------------------

    /// One tick of input: `vf02` (pre), `vf03` (sample) and `vf04` (post,
    /// which advances the ring). Call [`Self::update_command`] afterwards.
    pub fn update_input(&mut self, input: &PlayerInput, mob: &dyn CommandMob) {
        self.clock += 1;
        // The game's pad objects update on their own, before Command reads
        // them; the timers run whether or not Command samples this tick.
        self.pad_out = self.pad.update(input.buttons);
        self.flick_button_frames = if self.pad_out.flick_started {
            1
        } else if self.pad_out.flick_forward {
            self.flick_button_frames.saturating_add(1)
        } else {
            0
        };
        let (x, z) = input.pad_stick();
        self.pad_stick = Vec3::new(x, 0.0, z);
        self.pre_update_input(mob);
        self.sample_pad_input(input, mob);
        self.post_update_input(mob);
    }

    /// `vf31` (0x1401f60d0) UpdateCommand: evaluates the BCM tree and keeps
    /// the last valid result buffered.
    pub fn update_command(&mut self, mob: &dyn CommandMob) -> CommandResult {
        self.evaluate_bcm(mob);
        if self.result.node.is_some() && self.result.flags & 0x8000_0000 != 0 {
            self.buffered_result = self.result;
        }
        self.result
    }

    // ------------------------------------------------------------------
    // Accessors
    // ------------------------------------------------------------------

    /// `m_resultE10`: this tick's match (all zero when nothing matched).
    pub fn result(&self) -> &CommandResult {
        &self.result
    }

    /// `m_bufferedResultEA0`: the last valid match.
    pub fn buffered_result(&self) -> &CommandResult {
        &self.buffered_result
    }

    /// Current position in the command tree (`m_curBcmNodeDA8`).
    pub fn current_node(&self) -> Option<NodeRef> {
        self.cur_node
    }

    pub fn current_entry(&self) -> Option<&BcmEntry> {
        self.cur_node.and_then(|n| self.bcm.entry(n))
    }

    /// The first command that can follow the current one.
    pub(crate) fn next_entry(&self) -> Option<&BcmEntry> {
        let node = self.cur_node?;
        self.bcm
            .entry(NodeRef::link(node.slot, self.current_entry()?.child)?)
    }

    pub fn active_cancel_mask(&self) -> u32 {
        self.active_cancel_mask
    }

    /// Latest frame written to the ring.
    pub fn head_frame(&self) -> &InputFrame {
        &self.ring[self.ring_head]
    }

    /// `GetStickTilt` (0x1401f73c0): squared stick magnitude.
    pub fn stick_tilt(&self) -> f32 {
        self.stick_tilt
    }

    pub fn move_stick(&self) -> Vec3 {
        self.move_stick
    }

    /// `vf35` (0x1401f73d0) GetMashMeter.
    pub fn mash_meter(&self) -> f32 {
        self.mash_meter
    }

    /// `vf36` (0x1401f80e0) SetMashMeter.
    pub fn set_mash_meter(&mut self, value: f32) {
        self.mash_meter = if value < 0.0 { 0.0 } else { value.min(1.0) };
    }

    /// Whether the last command started so recently that a button pressed
    /// together with it may still make it another one.
    pub(crate) fn has_just_committed(&self) -> bool {
        (self.since_commit_frames as i32) < self.timing.multi_button
    }

    /// Whether the last tick started a command.
    pub fn is_new_command(&self) -> bool {
        self.buffered_result.resolved.is_some() && self.since_commit_frames == 0.0
    }

    /// `GetMultiButtonWindow` (0x1401f73b0).
    pub fn multi_button_window(&self) -> i32 {
        self.timing.multi_button
    }

    /// `GetHoldFrames` (0x1401f73e0).
    pub fn hold_frames(&self, button_mask: u32) -> i32 {
        self.hold_durations[self.hold_slot_index(button_mask)] as i32
    }

    // ------------------------------------------------------------------
    // Lifetime and control (vf01, SetControlEnabled, ...)
    // ------------------------------------------------------------------

    /// `vf01` (0x1401f7950) Initialize/ResetAll.
    pub fn initialize(&mut self) {
        self.enabled = false;
        self.clear_input_ring();
        self.reset_bcm_state();
        self.hold_loop_frames = 0.0;
        self.max_loop_frames = 0;
        self.disabled_skill_mask = 0;
        self.hold_durations = [0.0; 8];
        self.mash_meter = 0.0;
        self.active_cancel_mask = 0;
        self.has_injected_input = false;
        self.ai_injected = false;
        self.active_hold_btn = 0;
        self.active_hold_slot = -1;
        self.hold_lock_active = false;
        self.hold_allowed = false;
        self.override_pending = false;
        self.override_buttons = 0;
        self.override_dir = 0;
        self.override_stick = (0.0, 0.0);
        self.forced_cmd = -1;
        self.last_press_ticks = [NEVER; 32];
    }

    /// `SetControlEnabled` (0x1401f62a0).
    pub fn set_control_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            let saved = self.disabled_skill_mask;
            self.clear_input_ring();
            self.disabled_skill_mask = saved;
        }
    }

    /// `SetSkillSlotEnabled` (0x1401f6330); `None` means every slot.
    pub fn set_skill_slot_enabled(&mut self, slot: Option<u8>, enabled: bool) {
        let mask = slot.map_or(u32::MAX, |s| 1u32 << s);
        if enabled {
            self.disabled_skill_mask &= !mask;
        } else {
            self.disabled_skill_mask |= mask;
        }
    }

    /// Training/CPU mode (`m_mode14`): buttons are not sampled from the pad.
    pub fn set_cpu_mode(&mut self, cpu: bool) {
        self.mode_14 = cpu as i32;
    }

    /// `ClearHoldCancelState` (0x1401f7840).
    pub fn clear_hold_cancel_state(&mut self) {
        self.hold_cancel_used = false;
        self.hold_cancel_active = false;
    }

    /// `ClearInputRing` (0x1401f7850).
    pub fn clear_input_ring(&mut self) {
        self.ring = [InputFrame::default(); RING_LEN];
        self.ring_head = 0;
        self.ring_next = 0;
        self.consumed_ring_idx = None;
        self.ring_ticks = [NEVER; RING_LEN];
        self.move_stick = Vec3::ZERO;
        self.stick_tilt = 0.0;
        self.prev_stick_tilt = 0.0;
        self.has_injected_input = false;
        self.ai_injected = false;
    }

    /// The skill slot of the command in use.
    pub(crate) fn buffered_skill_slot(&self) -> Option<u8> {
        self.buffered_result.skill_slot()
    }

    /// `ResetBcmState` (0x1401f78d0): back to the base BCM's root, with
    /// both results cleared. Called when the current action ends.
    pub fn reset_bcm_state(&mut self) {
        if let Some(root) = self.bcm.root(BcmSlot::Base) {
            self.cur_slot = Some(BcmSlot::Base);
            self.cur_node = Some(root);
        } else {
            self.cur_slot = None;
            self.cur_node = None;
        }
        self.cur_trigger_mask = 0;
        self.cur_skill_slot = -1;
        self.since_commit_frames = 0.0;
        self.hold_cancel_used = false;
        self.hold_cancel_active = false;
        self.hold_loop_ended = false;
        self.result = CommandResult::default();
        self.buffered_result = CommandResult::default();
    }

    /// `SetForcedCommand` (0x1401f7bb0).
    pub fn set_forced_command(&mut self, index: i32) {
        self.forced_cmd = index;
    }

    /// `ForceBcmEntry` (0x1401f7d90).
    pub fn force_bcm_entry(&mut self, entry_index: usize, skill_slot: Option<u8>) {
        let slot = skill_slot.map_or(BcmSlot::Base, BcmSlot::Skill);
        let Some(file) = self.bcm.file(slot) else {
            return;
        };
        if let Some(entry) = file.get(entry_index) {
            self.buffered_result = CommandResult {
                flags: 0x8000_0000,
                node: Some(NodeRef {
                    slot,
                    index: entry_index,
                }),
                resolved: Some(*entry),
                ..Default::default()
            };
        }
        if let Some(s) = skill_slot {
            if let Some(resolved) = self.buffered_result.resolved.as_mut() {
                patch_bcm_skill_offsets(resolved, self.bcm.skill_bac_base[s as usize]);
                resolved.button_mask = SKILL_INPUT_MASKS[s as usize];
            }
            self.buffered_result.flags |= ((s as u32) + 1) << 8;
            self.cur_slot = self.buffered_result.node.map(|n| n.slot);
            self.cur_node = self.buffered_result.node;
            self.cur_trigger_mask = self.buffered_result.resolved.map_or(0, |r| r.button_mask);
        }
    }

    /// `ForceBcmEntryIfAllowed` (0x1401f7f30).
    pub fn force_bcm_entry_if_allowed(
        &mut self,
        entry_index: usize,
        skill_slot: Option<u8>,
        mob: &dyn CommandMob,
    ) {
        if mob.is_flag_0d02d0() {
            self.force_bcm_entry(entry_index, skill_slot);
        }
    }

    // ------------------------------------------------------------------
    // Input injection (AI, scripted events)
    // ------------------------------------------------------------------

    /// `vf38` (0x1401f7bc0) InjectButtons.
    pub fn inject_buttons(&mut self, buttons: u32) {
        self.inject_input(buttons, 0);
    }

    /// `vf39` (0x1401f7c40) InjectInput: writes a frame and advances now.
    pub fn inject_input(&mut self, buttons: u32, dir_flags: u32) {
        self.ring[self.ring_next] = InputFrame {
            buttons,
            dir: dir_flags,
            stick: Vec3::ZERO,
            hitstop: false,
        };
        self.ring_head = self.ring_next;
        self.ring_next = (self.ring_next + 1) & RING_MASK;
        self.has_injected_input = true;
        self.ai_injected = true;
    }

    /// `vf40` (0x1401f7d00) SetStickInput: overrides the pad stick.
    pub fn set_stick_input(&mut self, x: f32, z: f32) {
        let v = Vec3::new(x, 0.0, z);
        let len_sq = v.y * v.y + v.x * v.x + v.z * v.z;
        self.pad_stick = if len_sq > 1.0 {
            let len = len_sq.sqrt();
            if len != 0.0 { v * (1.0 / len) } else { v }
        } else {
            v
        };
    }

    /// `vf41` (0x1401f7cc0) QueueInputOverride: applied in the next `vf04`.
    pub fn queue_input_override(&mut self, buttons: u32, dir_flags: u32, x: f32, z: f32) {
        if !self.override_pending {
            self.override_stick = (x, z);
            self.override_pending = true;
            self.override_buttons = buttons;
            self.override_dir = dir_flags;
        }
    }

    // ------------------------------------------------------------------
    // vf02 / vf03 / vf04: sampling
    // ------------------------------------------------------------------

    /// `vf02` (0x1401f77b0) PreUpdateInput.
    fn pre_update_input(&mut self, mob: &dyn CommandMob) {
        if self.input_mode_18 == 0 && !self.enabled {
            return;
        }
        self.move_stick = self.pad_stick;
        self.prev_stick_tilt = self.stick_tilt;
        if self.input_mode_18 != 0 {
            return;
        }
        let tr = mob.training();
        if (tr == 1 || tr == 3) && self.mode_14 == 0 {
            self.mode_14 = 1;
            return;
        }
        let tr2 = mob.training();
        if (tr2 == 0 || tr2 == 2) && self.mode_14 != 0 {
            self.mode_14 = 0;
        }
    }

    /// `vf03` (0x1401f8110) SamplePadInput: fills `ring[next]`.
    fn sample_pad_input(&mut self, input: &PlayerInput, mob: &dyn CommandMob) {
        if self.input_mode_18 == 0 && !self.enabled {
            return;
        }
        let next = self.ring_next;
        self.ring[next] = InputFrame::default();

        let st = self.pad_stick;
        self.stick_tilt = st.y * st.y + st.x * st.x + st.z * st.z;
        if self.mode_14 != 0 {
            return;
        }
        self.ring[next].stick = st;

        let mut buttons = self.pad_out.buttons & btn::PAD_MASK;
        let mut dir_flags = 0u32;

        if self.stick_tilt > 0.6 {
            // Pad slots 16..19 are the stick's digital directions. The pad
            // driver is not ported; a component past 0.5 counts as pressed.
            let mut dir_z = 0.0f32;
            let mut dir_x = 0.0f32;
            if st.z > 0.5 {
                dir_z = 1.0;
            }
            if st.z < -0.5 {
                dir_z = -1.0;
            }
            if st.x > 0.5 {
                dir_x = 1.0;
            }
            if st.x < -0.5 {
                dir_x = -1.0;
            }
            let len = (dir_z * dir_z + dir_x * dir_x).sqrt();
            if len != 0.0 {
                let inv = 1.0 / len;
                dir_x *= inv;
                dir_z *= inv;
            }

            if dir_z > 0.5 {
                dir_flags |= dir::CAM_UP;
            }
            if dir_z < -0.5 {
                dir_flags |= dir::CAM_DOWN;
            }
            if dir_x < -0.5 {
                dir_flags |= dir::CAM_LEFT;
            }
            if dir_x > 0.5 {
                dir_flags |= dir::CAM_RIGHT;
            }

            // Camera space -> world -> character space. The game multiplies
            // through the camera view matrix and the body transform; here the
            // camera yaw travels in the input and the body is its facing.
            let (s, c) = math::sin_cos(math::bam16_to_radians(input.camera_yaw));
            let cam_fwd = Vec3::new(s, 0.0, c);
            let cam_right = Vec3::new(c, 0.0, -s);
            let world = cam_right * dir_x + cam_fwd * dir_z;
            let facing = Vec3::new(mob.facing().x, 0.0, mob.facing().z).normalize_or(Vec3::Z);
            // Character-local Z points away from the facing in XV2, so
            // "forward" is local Z < -0.5. The body transform is a rotation,
            // so local +X is `facing x Y` (local -Z x Y).
            let facing_right = facing.cross(Vec3::Y);
            let mut local_x = world.dot(facing_right);
            let mut local_z = -world.dot(facing);
            let llen = (local_x * local_x + local_z * local_z).sqrt();
            if llen != 0.0 {
                let inv = 1.0 / llen;
                local_x *= inv;
                local_z *= inv;
                dir_x = local_x;
                dir_z = local_z;
            }

            if dir_z < -0.5 {
                dir_flags |= dir::CHARA_FWD;
            }
            if dir_z > 0.5 {
                dir_flags |= dir::CHARA_BACK;
            }
            if dir_x < -0.5 {
                dir_flags |= dir::CHARA_LEFT;
            }
            if dir_x > 0.5 {
                dir_flags |= dir::CHARA_RIGHT;
            }

            let (flick_scan, flick_neutral) = match self.flick_assist {
                FlickAssist::Original | FlickAssist::Off => {
                    (self.timing.flick_scan, self.timing.flick_neutral)
                }
                FlickAssist::Lenient => (LENIENT_FLICK_SCAN, LENIENT_FLICK_NEUTRAL),
            };
            if dir_flags & 0x0f != 0 {
                let mut scan = prev_idx(next);
                for _ in 0..flick_scan {
                    if self.ring[scan].dir & 0x0f == 0 {
                        break;
                    }
                    scan = prev_idx(scan);
                }
                let mut had_neutral = true;
                for _ in 0..flick_neutral {
                    if self.ring[scan].dir & 0x0f != 0 {
                        had_neutral = false;
                        break;
                    }
                    scan = prev_idx(scan);
                }
                if had_neutral {
                    dir_flags |= dir::FLICK;
                }
            }
        }
        // Not in the game: the flick-forward button replaces the stick's
        // character-relative direction with a forward flick.
        if (1..=FLICK_BUTTON_FRAMES).contains(&self.flick_button_frames) {
            dir_flags = (dir_flags & !0x0f) | dir::CHARA_FWD | dir::FLICK | dir::BUTTON_FLICK;
        }

        let hitstop = (mob.flags_54() >> 13) & 1 != 0 || mob.action_id() == 0xcc;
        if mob.flags_78() & 0x80 != 0 {
            // kPadBlockTable remapping is not ported (see module docs).
            buttons &= btn::PAD_MASK;
        }
        let frame = &mut self.ring[next];
        frame.buttons = buttons;
        frame.dir = dir_flags;
        frame.hitstop = hitstop;
    }

    /// `vf04` (0x1401f74c0) PostUpdateInput.
    fn post_update_input(&mut self, mob: &dyn CommandMob) {
        for i in 0..32 {
            if self.check_edge(self.ring_head, 1u32 << i, false, Edge::Stand) {
                self.last_press_ticks[i] = self.clock;
            }
        }

        self.advance_input_ring(mob);

        self.mash_meter = 0.0;
        if self.override_pending {
            self.inject_input(self.override_buttons, self.override_dir);
            let (x, z) = self.override_stick;
            self.set_stick_input(x, z);
            self.override_pending = false;
        }

        if self.mode_14 == 0 {
            for b in [btn::LIGHT, btn::HEAVY, btn::KIBLAST, btn::JUMP] {
                if self.check_edge(self.ring_head, b, false, Edge::Stand) {
                    self.mash_meter += 1.0;
                }
            }
            // The D-pad presses the game also counts are not in PlayerInput.
            self.mash_meter = (self.mash_meter * (1.0 / 7.0)).clamp(0.0, 1.0);
        }
    }

    /// `AdvanceInputRing` (0x1401fa9b0).
    fn advance_input_ring(&mut self, mob: &dyn CommandMob) {
        self.since_commit_frames += 1.0;
        if let Some(consumed) = self.consumed_ring_idx {
            let mut idx = self.ring_head;
            for _ in 0..RING_LEN {
                self.ring[idx].buttons |= CONSUMED_FRAME;
                if consumed == idx {
                    break;
                }
                idx = prev_idx(idx);
            }
            // The game also skips this for GFR at level class 1 in training;
            // character-specific training hooks are not ported.
        }
        self.consumed_ring_idx = None;
        if mob.flags_78() & 0x40 != 0 {
            self.ring[self.ring_next].buttons = 0;
        }
        if !self.has_injected_input {
            self.ring_ticks[self.ring_next] = self.clock;
            self.ring_head = self.ring_next;
            self.ring_next = (self.ring_next + 1) & RING_MASK;
        }
        self.has_injected_input = false;
    }

    // ------------------------------------------------------------------
    // Button queries (vf05..vf30)
    // ------------------------------------------------------------------

    fn stand_edge(&self, idx: usize, mask: u32, ignore_disabled: bool) -> bool {
        self.check_edge(idx, mask, ignore_disabled, Edge::Stand)
    }

    fn release_edge(&self, idx: usize, mask: u32, ignore_disabled: bool) -> bool {
        self.check_edge(idx, mask, ignore_disabled, Edge::Release)
    }

    fn held(&self, idx: usize, mask: u32, ignore_disabled: bool) -> bool {
        self.is_button_held(idx, mask, ignore_disabled, -1)
    }

    /// Any stand edge of `mask` within the input buffer window.
    fn pressed_buffered(&self, mask: u32) -> bool {
        let mut idx = self.ring_head;
        for _ in 0..self.input_buffer_window() {
            if self.stand_edge(idx, mask, false) {
                return true;
            }
            idx = prev_idx(idx);
        }
        false
    }

    /// `vf05` (0x1401f7010) IsButtonPressedNow.
    pub fn is_pressed(&self, mask: u32) -> bool {
        self.stand_edge(self.ring_head, mask, false)
    }

    /// `vf06` (0x1401f6fa0) IsButtonHeldNow.
    pub fn is_held(&self, mask: u32) -> bool {
        self.held(self.ring_head, mask, false)
    }

    /// `vf07` (0x1401f6fd0) IsButtonReleasedNow.
    pub fn is_released(&self, mask: u32) -> bool {
        self.release_edge(self.ring_head, mask, false)
    }

    /// `vf08` (0x1401f6c80), decomp `IsStepPressed`: guard (`0x40`) pressed.
    pub fn is_guard_pressed(&self) -> bool {
        self.stand_edge(self.ring_head, btn::GUARD, false)
    }

    /// `vf09` (0x1401f6c50), decomp `IsStepHeld`: guard held
    /// (`CanEnterGuard` and `MobShareStateGuard` read it).
    pub fn is_guard_held(&self) -> bool {
        self.held(self.ring_head, btn::GUARD, false)
    }

    /// `vf10` (0x1401f6850) IsKiBlastPressed.
    pub fn is_ki_blast_pressed(&self) -> bool {
        self.stand_edge(self.ring_head, btn::KIBLAST, false)
    }

    /// `vf11` (0x1401f6800) IsKiBlastReleased.
    pub fn is_ki_blast_released(&self) -> bool {
        self.release_edge(self.ring_head, btn::KIBLAST, false)
    }

    /// `vf12` (0x1401f67d0) IsKiBlastHeld.
    pub fn is_ki_blast_held(&self) -> bool {
        self.held(self.ring_head, btn::KIBLAST, false)
    }

    /// `vf13` (0x1401f7050), decomp `IsStepPressedBuffered`: guard pressed
    /// within the input buffer.
    pub fn is_guard_pressed_buffered(&self, mob: &dyn CommandMob) -> bool {
        let mode = mob.mode_40();
        if mode != 0 && mode != 3 {
            return self.stand_edge(self.ring_head, btn::GUARD, false);
        }
        self.pressed_buffered(btn::GUARD)
    }

    /// `vf14` (0x1401f6d00) IsAscendPressed.
    pub fn is_ascend_pressed(&self) -> bool {
        self.stand_edge(self.ring_head, btn::ASCEND, false)
    }

    /// Whether one of the vanishes that follow the current command may start
    /// (order 98 of `AIBehaviorAttack`).
    pub(crate) fn can_vanish(&self, mob: &dyn CommandMob) -> bool {
        const VANISHES: [i16; 4] = [0x19a, 0x19f, 0x1a5, 0x1aa];
        let Some(node) = self.cur_node else {
            return false;
        };
        let Some(file) = self.bcm.file(node.slot) else {
            return false;
        };
        !self.is_ascend_pressed()
            && file.children_of(node.index).any(|e| {
                VANISHES.contains(&e.bac_id)
                    && mob.check_bcm_bac_entry(e.bac_entry_id_1c, e)
                    && mob.check_bcm_resources(node.slot, e, true)
            })
    }

    /// `vf15` (0x1401f6cd0) IsAscendHeld.
    pub fn is_ascend_held(&self) -> bool {
        self.held(self.ring_head, btn::ASCEND, true)
    }

    /// Second ascend press within the double-tap window (shared by vf16/vf18).
    fn double_tap_ascend(&self) -> bool {
        let mut idx = self.ring_head;
        if !self.stand_edge(idx, btn::ASCEND, false) {
            return false;
        }
        idx = prev_idx(idx);
        for _ in 0..self.time_window_frames(self.timing.double_tap_ascend) {
            if self.stand_edge(idx, btn::ASCEND, true) {
                return true;
            }
            idx = prev_idx(idx);
        }
        false
    }

    /// `vf16` (0x1401f6a90), decomp `IsBoostDashTriggered`: descend pressed,
    /// or guard + ascend held (the pad's descend chord), or a double tap of
    /// ascend. `CanEnterFall` reads it.
    pub fn is_descend_triggered(&self) -> bool {
        if self.stand_edge(self.ring_head, btn::DESCEND, false) {
            return true;
        }
        if self.held(self.ring_head, btn::GUARD, true)
            && self.held(self.ring_head, btn::ASCEND, true)
        {
            return true;
        }
        self.double_tap_ascend()
    }

    /// `vf17` (0x1401f6a00), decomp `IsBoostDashHeld`: descend held.
    pub fn is_descend_held(&self) -> bool {
        self.held(self.ring_head, btn::DESCEND, true)
            || (self.held(self.ring_head, btn::GUARD, true)
                && self.held(self.ring_head, btn::ASCEND, true))
    }

    /// `vf18` (0x1401f7120) IsDoubleTapAscend.
    pub fn is_double_tap_ascend(&self) -> bool {
        self.double_tap_ascend()
    }

    /// `vf19` (0x1401f6740), decomp `IsGuardPressedBuffered`: boost (`0x20`)
    /// pressed within the input buffer.
    pub fn is_boost_pressed_buffered(&self) -> bool {
        self.pressed_buffered(btn::BOOST)
    }

    /// `vf20` (0x1401f6710), decomp `IsGuardHeld`: boost held
    /// (`CanEnterBoostDash` reads it).
    pub fn is_boost_held(&self) -> bool {
        self.held(self.ring_head, btn::BOOST, false)
    }

    /// `vf35`: how much the buttons were mashed this frame, up to 1. The game
    /// counts the commands and, once more, the four buttons that they are on
    /// by default.
    pub(crate) fn mashed(&self) -> f32 {
        let commands = [btn::LIGHT, btn::HEAVY, btn::KIBLAST, btn::ASCEND];
        let pressed = commands.iter().filter(|b| self.is_pressed(**b)).count();
        (2.0 * pressed as f32 / 7.0).min(1.0)
    }

    /// `vf21` (0x1401f68a0) IsAnyActionPressedBuffered.
    pub fn is_any_action_pressed_buffered(&self) -> bool {
        let mut idx = self.ring_head;
        for _ in 0..self.input_buffer_window() {
            for b in [btn::ASCEND, btn::KIBLAST, btn::LIGHT, btn::HEAVY] {
                if self.stand_edge(idx, b, false) {
                    return true;
                }
            }
            idx = prev_idx(idx);
        }
        false
    }

    /// `vf22` (0x1401f69b0), decomp `IsDashReleased`: bit `0x400000` released.
    pub fn is_radar_released(&self) -> bool {
        self.release_edge(self.ring_head, btn::RADAR, false)
    }

    /// `vf23` (0x1401f6bd0), decomp `IsStepLightTriggered`: guard held and
    /// light pressed.
    pub fn is_guard_light_triggered(&self) -> bool {
        self.held(self.ring_head, btn::GUARD, true)
            && self.stand_edge(self.ring_head, btn::LIGHT, true)
    }

    /// `vf24` (0x1401f7350), decomp `IsStepAndSwitchTargetHeld`.
    pub fn is_guard_and_lock_on_held(&self) -> bool {
        self.held(self.ring_head, btn::GUARD, false)
            && self.held(self.ring_head, btn::LOCK_ON, false)
    }

    /// `vf25` (0x1401f71f0), decomp `IsLockOnTriggered`.
    pub fn is_switch_target_triggered(&self) -> bool {
        !self.held(self.ring_head, btn::LOCK_ON, false)
            && self.stand_edge(self.ring_head, btn::SWITCH_TARGET, false)
    }

    /// `vf26` (0x1401f72a0), decomp `IsSwitchTargetTriggered`.
    pub fn is_lock_on_triggered(&self) -> bool {
        !self.held(self.ring_head, btn::SWITCH_TARGET, false)
            && self.stand_edge(self.ring_head, btn::LOCK_ON, false)
    }

    /// `vf27` (0x1401f7270), decomp `IsLockOnHeld`.
    pub fn is_switch_target_held(&self) -> bool {
        self.held(self.ring_head, btn::SWITCH_TARGET, false)
    }

    /// `vf28` (0x1401f7320), decomp `IsSwitchTargetHeld`.
    pub fn is_lock_on_held(&self) -> bool {
        self.held(self.ring_head, btn::LOCK_ON, false)
    }

    /// `vf29` (0x1401f6d50) IsStickTilted (threshold on the squared tilt).
    pub fn is_stick_tilted(&self, threshold: f32) -> bool {
        threshold <= self.stick_tilt
    }

    /// `vf30` (0x1401f6d60) IsStickTiltEdge.
    pub fn is_stick_tilt_edge(&self, threshold: f32) -> bool {
        threshold <= self.stick_tilt && threshold > self.prev_stick_tilt
    }

    /// `IsAnyFaceButtonTappedRecently` (0x1401f7400).
    pub fn is_any_face_button_tapped_recently(&self) -> bool {
        let w = self.timing.tap_window;
        [btn::LIGHT, btn::HEAVY, btn::KIBLAST, btn::JUMP]
            .into_iter()
            .any(|b| self.buttons_tapped_within(w, b))
    }

    // ------------------------------------------------------------------
    // Hold loops (vf32..vf34), used by MobAction
    // ------------------------------------------------------------------

    /// `vf32` (0x1401f6180) UpdateHoldReleaseCancel. Returns the cancel
    /// state and whether the alternate frame was hit.
    pub fn update_hold_release_cancel(
        &mut self,
        use_alt: bool,
        min_frame: i32,
        alt_frame: i32,
        mob: &dyn CommandMob,
    ) -> (bool, bool) {
        let mut alt_hit = false;
        'body: {
            if !(self.hold_cancel_active || !self.hold_cancel_used) || min_frame == -1 {
                break 'body;
            }
            if !mob.is_flag_0d02d0() {
                if self.cur_node.is_none() || self.cur_trigger_mask == 0 {
                    break 'body;
                }
                if !self.is_button_held(
                    self.ring_head,
                    self.cur_trigger_mask,
                    self.mode_14 != 0,
                    -1,
                ) {
                    self.hold_cancel_used = true;
                    break 'body;
                }
            }
            let cur_frame = mob.action_frame();
            if cur_frame >= min_frame as u32 {
                if use_alt && self.hold_cancel_used && cur_frame >= alt_frame as u32 {
                    alt_hit = true;
                    break 'body;
                }
                self.hold_cancel_used = true;
                self.hold_cancel_active = true;
                return (true, false);
            }
        }
        self.hold_cancel_active = false;
        (false, alt_hit)
    }

    /// `vf33` (0x1401f6d80) UpdateHoldLoop: whether a looping action should
    /// keep looping this tick.
    pub fn update_hold_loop(&mut self, min_frame: i32, mob: &dyn CommandMob) -> bool {
        let Some(node) = self.current_entry().copied() else {
            return false;
        };
        if self.hold_loop_ended {
            return false;
        }
        if mob.is_flag_0d02d0() {
            return true;
        }
        if min_frame == -1 {
            return false;
        }
        if mob.action_frame() < min_frame as u32 {
            return true;
        }
        match node.loop_mode as i16 {
            2 => {
                if !self.is_button_held(self.ring_head, self.cur_trigger_mask, false, -1) {
                    self.hold_loop_ended = true;
                }
            }
            3 => {
                if !self.buttons_tapped_within(self.timing.tap_window, self.cur_trigger_mask) {
                    self.hold_loop_ended = true;
                }
            }
            6 => {
                if !self.check_bcm_direction(&node, self.ring_head, mob) {
                    self.hold_loop_ended = true;
                }
                if !self.is_button_held(self.ring_head, self.cur_trigger_mask, false, -1) {
                    self.hold_loop_ended = true;
                }
            }
            _ => {}
        }
        if self.hold_loop_ended {
            return false;
        }
        self.hold_loop_frames += 1.0;
        if self.max_loop_frames > 0 && self.hold_loop_frames > self.max_loop_frames as f32 {
            self.hold_loop_ended = true;
        } else if node.cancel_flags & (1 << 13) != 0 {
            if mob.hold_loop_end_vf32() {
                self.hold_loop_ended = true;
            }
        } else if node.cancel_flags & (1 << 15) != 0 {
            if mob.hold_loop_end_0cffc0() {
                self.hold_loop_ended = true;
            }
        } else if node.cancel_flags & (1 << 14) != 0 {
            if mob.hold_loop_end_0cffd0() {
                self.hold_loop_ended = true;
            }
        } else if node.extra_flags & 0x40 != 0
            && mob.hold_loop_end_0cffd0()
            && mob.hold_loop_end_vf33()
        {
            self.hold_loop_ended = true;
        }
        !self.hold_loop_ended
    }

    /// `vf34` (0x1401f6f60) IsRapidTapActive.
    pub fn is_rapid_tap_active(&self) -> bool {
        match self.current_entry() {
            Some(e) if e.loop_mode == 5 => {
                self.buttons_tapped_within(self.timing.tap_window, self.cur_trigger_mask)
            }
            _ => false,
        }
    }

    // ------------------------------------------------------------------
    // vf37: cancel categories from the current action
    // ------------------------------------------------------------------

    /// `vf37` (0x1401f63e0) CanCancelCategory.
    pub fn can_cancel_category(
        &self,
        cancel_mask: u32,
        ignore_root: bool,
        mob: &dyn CommandMob,
    ) -> bool {
        if self.cur_node.is_none() {
            return false;
        }
        let st = mob.action_state();
        if (st.wrapping_sub(0x2b) as u32) <= 2 {
            return false;
        }
        let tr = mob.training();
        if (tr == 1 || tr == 3) && mob.status_hook_214() != 0 {
            let state = mob.action_state();
            let mut skip = matches!(state, 0x2e | 0x34 | 0x41 | 0x4f);
            if !skip && state == 0x12 {
                let v = mob.func_120030();
                skip = matches!(v, 0x1b8 | 0x1b9 | 0x1bd | 0x1be);
            }
            if !skip && cancel_mask & 0xc0004 == 0 {
                return true;
            }
        }

        let frame = (mob.command_frame() >> 16) as i16 as i32;
        if !mob.check_cancel_flag(8, frame)
            && !ignore_root
            && cancel_mask & 0x781 != 0
            && self.bcm.root(BcmSlot::Base) == self.cur_node
        {
            return true;
        }

        let any_category = || {
            ALL_CANCEL_CATEGORIES
                .iter()
                .any(|&c| mob.check_cancel_flag(c, frame))
        };
        if mob.flags_54() & 0x100 != 0 {
            if mob.action_state() == 9 {
                return false;
            }
            return match cancel_mask {
                1 => {
                    mob.check_cancel_flag(4, frame)
                        && !mob.check_cancel_flag(0x40000, frame)
                        && any_category()
                }
                4 => any_category(),
                0x4000 => !mob.check_cancel_flag(0x80000, frame) && any_category(),
                _ => false,
            };
        }

        if mob.flags_60() & 0x100000 != 0 && mob.check_cancel_flag(0x40000, frame) {
            return false;
        }
        mob.has_cancel_mask(cancel_mask) > 0 && mob.check_cancel_flag(cancel_mask, frame)
    }

    // ------------------------------------------------------------------
    // BCM evaluation
    // ------------------------------------------------------------------

    /// `EvaluateBcm` (0x1401f8800).
    fn evaluate_bcm(&mut self, mob: &dyn CommandMob) {
        self.result = CommandResult::default();
        let (Some(cur_slot), Some(cur_node)) = (self.cur_slot, self.cur_node) else {
            return;
        };
        if mob.flags_78() & 0x20 != 0 {
            return;
        }
        let bcm = Arc::clone(&self.bcm);
        let mut without_press = WithoutPress::default();

        for (i, &b) in HOLD_TRACK_BUTTONS.iter().enumerate() {
            if self.stand_edge(self.ring_head, b, false) {
                self.hold_durations[i] = 1.0;
            } else if self.hold_durations[i] > 0.0 && self.held(self.ring_head, b, false) {
                self.hold_durations[i] += 1.0;
            }
        }

        if self.active_hold_btn != 0
            && !self.is_button_held(
                self.ring_head,
                self.active_hold_btn,
                self.ai_injected,
                self.active_hold_slot,
            )
        {
            let slot = self.hold_slot_index(self.active_hold_btn);
            self.hold_durations[slot] = 0.0;
            self.active_hold_btn = 0;
            self.active_hold_slot = -1;
            self.hold_lock_active = false;
            self.hold_allowed = false;
            self.clear_input_ring();
            return;
        }

        let mut active = 0u32;
        for &c in &EVALUATED_CANCEL_CATEGORIES {
            if self.can_cancel_category(c, false, mob) {
                active |= c;
            }
        }
        self.active_cancel_mask = active;
        let chain_only = active & 0x4 != 0;
        let Some(cur_entry) = bcm.entry(cur_node).copied() else {
            return;
        };

        // Priority chain/continuation search at the current frame.
        for pass in 0..2 {
            if let Some(loop_ref) = NodeRef::link(cur_slot, cur_entry.loop_node) {
                let first = bcm
                    .entry(loop_ref)
                    .and_then(|l| NodeRef::link(cur_slot, l.child));
                if self.search_bcm_branch(
                    &bcm,
                    &mut without_press,
                    cur_slot,
                    first,
                    self.ring_head,
                    pass,
                    true,
                    0,
                    mob,
                ) {
                    return;
                }
            }
            if !chain_only && let Some(root) = bcm.root(BcmSlot::Base).and_then(|r| bcm.entry(r)) {
                // The game resolves the base root's child offset inside the
                // *current* file; kept as is.
                let first = NodeRef::link(cur_slot, root.child);
                if self.search_bcm_branch(
                    &bcm,
                    &mut without_press,
                    cur_slot,
                    first,
                    self.ring_head,
                    pass,
                    true,
                    0,
                    mob,
                ) {
                    return;
                }
            }
        }

        // Scripted / forced command.
        if self.forced_cmd >= 0 {
            self.execute_forced_command(&bcm, self.forced_cmd, mob);
            self.forced_cmd = -1;
            return;
        }

        if self.active_cancel_mask == 0 {
            return;
        }
        let at_root = bcm.root(cur_slot) == Some(cur_node);
        let mut ring_idx = self.ring_head;
        let window = self.input_buffer_window();

        if chain_only {
            for _ in 0..window {
                for pass in 0..2 {
                    if !at_root {
                        let child = NodeRef::link(cur_slot, cur_entry.child);
                        if self.search_bcm_branch(
                            &bcm,
                            &mut without_press,
                            cur_slot,
                            child,
                            ring_idx,
                            pass,
                            false,
                            0,
                            mob,
                        ) {
                            return;
                        }
                    }
                }
                ring_idx = prev_idx(ring_idx);
            }
            return;
        }

        for _ in 0..window {
            'pass: for pass in 0..2 {
                // 1) Current combo node's children.
                if !at_root {
                    let child = NodeRef::link(cur_slot, cur_entry.child);
                    if self.search_bcm_branch(
                        &bcm,
                        &mut without_press,
                        cur_slot,
                        child,
                        ring_idx,
                        pass,
                        false,
                        0,
                        mob,
                    ) {
                        return;
                    }
                }

                // 2) Equipped skill BCMs in priority order.
                for &slot in &SKILL_SLOT_PRIORITY {
                    if slot < 0 || self.disabled_skill_mask & (1 << slot) != 0 {
                        continue;
                    }
                    let mask = SKILL_INPUT_MASKS[slot as usize];
                    let sslot = BcmSlot::Skill(slot as u8);
                    if let Some(sroot) = bcm.root(sslot).and_then(|r| bcm.entry(r)) {
                        let child = NodeRef::link(sslot, sroot.child);
                        if self.search_bcm_branch(
                            &bcm,
                            &mut without_press,
                            sslot,
                            child,
                            ring_idx,
                            pass,
                            false,
                            mask,
                            mob,
                        ) {
                            return;
                        }
                    }
                    if self.held(ring_idx, mask, false) {
                        continue 'pass;
                    }
                }

                // 3) Base character BCM.
                if let Some(broot) = bcm.root(BcmSlot::Base).and_then(|r| bcm.entry(r)) {
                    let child = NodeRef::link(BcmSlot::Base, broot.child);
                    if self.search_bcm_branch(
                        &bcm,
                        &mut without_press,
                        BcmSlot::Base,
                        child,
                        ring_idx,
                        pass,
                        false,
                        0,
                        mob,
                    ) {
                        return;
                    }
                }

                // 4) Ki blast skill BCM (slot 7) when the skill modifier is up.
                if !self.held(ring_idx, btn::SKILL_MOD, false)
                    && self.disabled_skill_mask & 0x80 == 0
                    && let Some(broot) = bcm.root(BcmSlot::Skill(7)).and_then(|r| bcm.entry(r))
                {
                    let child = NodeRef::link(BcmSlot::Skill(7), broot.child);
                    if self.search_bcm_branch(
                        &bcm,
                        &mut without_press,
                        BcmSlot::Skill(7),
                        child,
                        ring_idx,
                        pass,
                        false,
                        btn::KIBLAST,
                        mob,
                    ) {
                        return;
                    }
                }
            }
            ring_idx = prev_idx(ring_idx);
        }
    }

    /// Entry copy for matching, with the trigger mask and skill BAC offset
    /// applied (the `resolved` local in `SearchBcmBranch`).
    fn resolve(entry: &BcmEntry, mask: u32, bac_base: i32) -> BcmEntry {
        let mut r = *entry;
        r.button_mask = mask;
        patch_bcm_skill_offsets(&mut r, bac_base);
        r
    }

    fn bac_base_for(&self, bcm: &BcmSet, slot: BcmSlot) -> (i32, i32) {
        match slot {
            BcmSlot::Base => (0, 0),
            BcmSlot::Skill(i) => (bcm.skill_bac_base[i as usize], i as i32),
        }
    }

    /// `SearchBcmBranch` (0x1401f9d50): first executable sibling, committed.
    #[allow(clippy::too_many_arguments)]
    fn search_bcm_branch(
        &mut self,
        bcm: &BcmSet,
        without_press: &mut WithoutPress,
        slot: BcmSlot,
        first: Option<NodeRef>,
        ring_idx: usize,
        pass: i32,
        is_chain: bool,
        override_mask: u32,
        mob: &dyn CommandMob,
    ) -> bool {
        let (bac_base, skill_slot) = self.bac_base_for(bcm, slot);
        // Nearly every command wants a button that goes down in this very frame, and in most
        // frames none does. The game asks about each one all the same.
        let others = match first {
            Some(first) if !is_chain && !self.is_any_pressed(ring_idx) => {
                Some(without_press.of(bcm, first, override_mask))
            }
            _ => None,
        };
        let mut others = others.map(|o| o.iter());
        // The answer for the last button that was asked about: neighbours often share one.
        let mut pressed = None;
        let mut next = first;
        let (node, entry, mask) = loop {
            let node = match &mut others {
                Some(others) => others.next().copied(),
                None => next,
            };
            let Some(node) = node else { return false };
            let Some(entry) = bcm.entry(node) else {
                return false;
            };
            next = NodeRef::link(slot, entry.sibling);
            if pass >= 0 && entry.activator_state as i32 != pass {
                continue;
            }
            let mask = if override_mask != 0 {
                override_mask
            } else {
                entry.button_mask
            };
            if !is_chain && entry.hold_type == BcmHoldType::PressEdge {
                let button = Self::rise_button(mask);
                let is_pressed = match pressed {
                    Some((last, answer)) if last == button => answer,
                    _ => self.stand_edge(ring_idx, button, false),
                };
                pressed = Some((button, is_pressed));
                if !is_pressed {
                    continue;
                }
            }
            if self.can_execute_bcm_entry(
                bcm,
                slot,
                node,
                entry,
                bac_base,
                Some(ring_idx),
                pass,
                is_chain,
                mask,
                mob,
            ) {
                break (node, entry, mask);
            }
        };
        let resolved = Self::resolve(entry, mask, bac_base);

        let mut out = CommandResult::default();
        let ok = self.commit_result(
            &mut out,
            bcm,
            slot,
            node,
            entry,
            &resolved,
            Some(ring_idx),
            mask,
            override_mask,
            skill_slot,
            mob,
        );
        self.result = out;
        ok
    }

    /// Whether [`Self::stand_edge`] can hold in this frame for a command that
    /// [`WithoutPress`] leaves out.
    fn is_any_pressed(&self, idx: usize) -> bool {
        let cur = self.ring[idx].buttons;
        let prev = self.ring[prev_idx(idx)].buttons;
        let rise = if cur & btn::ASCEND != 0 { btn::JUMP } else { 0 };
        (cur | prev) & CONSUMED_FRAME == 0 && (cur | rise) & !prev != 0
    }

    /// Commands for the jump button are for the rise that it starts.
    fn rise_button(mask: u32) -> u32 {
        if mask & btn::JUMP != 0 {
            (mask & !btn::JUMP) | btn::ASCEND
        } else {
            mask
        }
    }

    /// `CanExecuteBcmEntry` (0x1401f9230).
    #[allow(clippy::too_many_arguments)]
    fn can_execute_bcm_entry(
        &mut self,
        bcm: &BcmSet,
        slot: BcmSlot,
        node: NodeRef,
        entry: &BcmEntry,
        bac_base: i32,
        ring_idx: Option<usize>,
        pass: i32,
        is_chain: bool,
        mut mask: u32,
        mob: &dyn CommandMob,
    ) -> bool {
        if pass >= 0 && entry.activator_state as i32 != pass {
            return false;
        }
        let resolved_mask = mask;
        mask = Self::rise_button(mask);
        let has_loop = entry.loop_node.is_some();
        if is_chain {
            if self.cur_node == Some(node) {
                return false;
            }
            if !is_multi_bit(mask) {
                return false;
            }
            if has_loop && self.cur_trigger_mask & mask == 0 {
                return false;
            }
            if !has_loop
                && let Some(cur) = self.current_entry()
                && ((entry.receiver_type == 5 && cur.receiver_type == 5)
                    || (entry.receiver_type == 12 && cur.receiver_type == 12))
            {
                return false;
            }
        }

        if !mob.check_bcm_mob_cond(entry.mob_cond) {
            return false;
        }

        let mut cancel_ok = false;
        if is_chain && self.timing.multi_button as f32 >= self.since_commit_frames {
            let slot_code = (self.buffered_result.flags >> 8) & 0xf;
            if slot_code == 0
                && let Some(prev) = self.buffered_result.node.and_then(|n| bcm.entry(n))
                && prev.receiver_type == 1
            {
                let prev_mask = prev.button_mask;
                if (prev_mask == 1 || prev_mask == 2) && entry.button_mask & prev_mask != 0 {
                    cancel_ok = true;
                }
            }
        }

        if !cancel_ok {
            let cm = self.active_cancel_mask;
            let same_file = self.buffered_result.node.map(|n| n.slot) == Some(slot);
            cancel_ok = if cm & 1 != 0 {
                true
            } else {
                match entry.receiver_type {
                    1 | 10 => cm & 0x100 != 0,
                    2 => cm & 0x200 != 0 || (cm & 0x10000 != 0 && same_file),
                    3 | 4 | 11 => {
                        cm & 0x400 != 0
                            || (cm & 0x20000 != 0 && same_file)
                            || (cm & 0x200000 != 0 && mask == 0x4000)
                    }
                    5 | 6 => true,
                    7 => cm & 0x800 != 0,
                    8 => cm & 0x1000 != 0,
                    9 => cm & 0x80 != 0,
                    _ => true,
                }
            };
        }
        if !cancel_ok {
            return false;
        }

        if mob.flags_54() & 0x100 != 0 && (entry.button_mask != 0 || entry.dir_condition != 0) {
            return false;
        }

        if let Some(ring_idx) = ring_idx {
            if !self.check_bcm_direction(entry, ring_idx, mob) {
                return false;
            }
            if !self.check_bcm_button_trigger(entry, ring_idx, is_chain, mask) {
                return false;
            }
            let allowed = if entry.hold_type == BcmHoldType::HeldDuration {
                let held_frames = self.hold_durations[self.hold_slot_index(mask)] as i32;
                if self.held(ring_idx, mask, false) && held_frames >= entry.hold_frames as i32 {
                    if !self.hold_lock_active && held_frames > 0 {
                        self.active_hold_btn = mask;
                        self.hold_lock_active = true;
                        !(!has_loop && held_frames > 1)
                    } else {
                        false
                    }
                } else {
                    true
                }
            } else {
                !self.hold_lock_active
            };
            self.hold_allowed = allowed;
            if !allowed {
                return false;
            }
        }

        let hold_flag = self.hold_allowed && self.hold_lock_active;
        let resolved = Self::resolve(entry, resolved_mask, bac_base);
        mob.check_bcm_resources(slot, &resolved, hold_flag)
            && mob.check_bcm_bac_entry(entry.bac_entry_id_1c, entry)
    }

    /// `CheckBcmButtonTrigger` (0x1401f8ff0).
    fn check_bcm_button_trigger(
        &self,
        entry: &BcmEntry,
        ring_idx: usize,
        allow_multi: bool,
        mask: u32,
    ) -> bool {
        let hold_frames = || self.hold_durations[self.hold_slot_index(mask)] as i32;
        match entry.hold_type {
            BcmHoldType::ReleaseAfter => {
                !self.held(ring_idx, mask, false)
                    && self.held(prev_idx(ring_idx), mask, false)
                    && hold_frames() >= entry.hold_frames as i32
            }
            BcmHoldType::HeldDuration => {
                self.held(ring_idx, mask, false) && hold_frames() >= entry.hold_frames as i32
            }
            BcmHoldType::ReleaseEdge => self.release_edge(ring_idx, mask, false),
            BcmHoldType::NotHeldNow => {
                ring_idx == self.ring_head && !self.held(ring_idx, mask, false)
            }
            BcmHoldType::PressEdge | BcmHoldType::Unknown(_) => {
                if allow_multi && is_multi_bit(mask) {
                    let mut matched = 0u32;
                    let mut idx = ring_idx;
                    for _ in 0..self.timing.multi_button {
                        for b in 0..32 {
                            let bit = 1u32 << b;
                            if mask & bit != 0 && self.stand_edge(idx, bit, true) {
                                matched |= bit;
                            }
                        }
                        idx = prev_idx(idx);
                    }
                    matched == mask
                } else {
                    self.stand_edge(ring_idx, mask, false)
                }
            }
        }
    }

    /// `CheckEdge` (0x1401f9610).
    fn check_edge(&self, idx: usize, mask: u32, ignore_disabled: bool, edge: Edge) -> bool {
        let check = |m: u32| self.check_edge(idx, m, ignore_disabled, edge);
        let active_face = self.skill_slot_face_button(-1);
        // With no active skill slot the face mask is 0, which the bit test
        // accepts; the game behaves the same way.
        if mask & btn::ACTIVE_FACE != 0 && check(active_face) {
            return true;
        }
        if mask & btn::ACTIVE_SUPER != 0
            && self.is_button_held(idx, btn::SKILL_MOD, ignore_disabled, -1)
            && check(active_face)
        {
            return true;
        }
        if mask & btn::ACTIVE_ULT != 0
            && self.ult_modifier_held(idx, ignore_disabled)
            && check(active_face)
        {
            return true;
        }
        let jump_frame = self.ring[idx].buttons & btn::JUMP != 0;
        if mask & 0xf00 != 0 && self.is_button_held(idx, btn::SKILL_MOD, ignore_disabled, -1) {
            if (mask & btn::SUPER1 != 0 && check(btn::LIGHT))
                || (mask & btn::SUPER2 != 0 && check(btn::HEAVY))
                || (mask & btn::SUPER3 != 0 && check(btn::KIBLAST))
                || (mask & btn::SUPER4 != 0 && check(btn::JUMP) && jump_frame)
            {
                return true;
            }
        } else if mask & 0xf000 != 0
            && self.ult_modifier_held(idx, ignore_disabled)
            && ((mask & btn::ULT1 != 0 && check(btn::LIGHT))
                || (mask & btn::ULT2 != 0 && check(btn::HEAVY))
                || (mask & btn::AWOKEN != 0 && check(btn::KIBLAST))
                || (mask & btn::EVASIVE != 0 && check(btn::JUMP) && jump_frame))
        {
            return true;
        }

        if is_multi_bit(mask) {
            return (0..32)
                .map(|b| 1u32 << b)
                .filter(|bit| mask & bit != 0)
                .all(check);
        }

        let cur = self.ring[idx].buttons;
        if !ignore_disabled && cur & CONSUMED_FRAME != 0 {
            return false;
        }
        let prev = self.ring[prev_idx(idx)].buttons;
        if !ignore_disabled && prev & CONSUMED_FRAME != 0 {
            return false;
        }
        let cur_eff = if cur & btn::ASCEND != 0 {
            cur | btn::JUMP
        } else {
            cur
        };
        edge.test_bits(cur_eff, prev, mask)
    }

    /// Ultimate modifier test shared by `CheckEdge` and `IsButtonHeld`. The
    /// game also wants the Super modifier on a pad and not on a keyboard
    /// (`GetControlType()`). Here [`crate::pad::ButtonMap::layout`] sees to
    /// that, so the sim need not know the device.
    fn ult_modifier_held(&self, idx: usize, ignore_disabled: bool) -> bool {
        self.is_button_held(idx, btn::ULT_MOD, ignore_disabled, -1)
    }

    /// `CheckBcmDirection` (0x1401f9a60).
    fn check_bcm_direction(&self, entry: &BcmEntry, ring_idx: usize, mob: &dyn CommandMob) -> bool {
        let cond = entry.dir_condition;
        if cond == 0 {
            return true;
        }
        if !mob.has_lock_target() && cond & 0x0f != 0 && cond != 0x0f {
            return false;
        }
        let d = self.ring[ring_idx].dir;
        // Not in the game. Only the stamina breaks want a flick forward; one
        // skill wants flicks relative to the camera, which stay.
        if self.flick_assist == FlickAssist::Off
            && cond & dir::FLICK != 0
            && cond & dir::CHARA_FWD != 0
            && d & dir::BUTTON_FLICK == 0
        {
            return false;
        }
        if cond & dir::FLICK != 0 {
            return d & dir::FLICK != 0 && d & (cond ^ dir::FLICK) != 0;
        }
        d & cond != 0
    }

    /// `ExecuteForcedCommand` (0x1401f9b00).
    fn execute_forced_command(&mut self, bcm: &BcmSet, delta: i32, mob: &dyn CommandMob) {
        let Some(buffered) = self.buffered_result.node else {
            return;
        };
        let slot = buffered.slot;
        let Some(resolved_child) = self.buffered_result.resolved.and_then(|r| r.child) else {
            return;
        };
        let mut node = NodeRef {
            slot,
            index: resolved_child,
        };
        let Some(mut entry) = bcm.entry(node).copied() else {
            return;
        };
        let target_bac = self.buffered_result.resolved.map_or(0, |r| r.bac_id as i32) + delta + 1;
        let mut trig = if self.cur_trigger_mask != 0 {
            self.cur_trigger_mask
        } else {
            entry.button_mask
        };
        let mut resolved = entry;
        let (mut bac_base, mut skill_slot) = (0, 0);
        if let BcmSlot::Skill(i) = slot {
            skill_slot = i as i32;
            bac_base = bcm.skill_bac_base[i as usize];
            resolved = Self::resolve(&entry, trig, bac_base);
        }
        while entry.bac_id as i32 + bac_base != target_bac {
            let Some(next) = NodeRef::link(slot, entry.sibling) else {
                return;
            };
            let Some(next_entry) = bcm.entry(next).copied() else {
                return;
            };
            node = next;
            entry = next_entry;
            trig = if self.cur_trigger_mask != 0 {
                self.cur_trigger_mask
            } else {
                entry.button_mask
            };
            resolved = Self::resolve(&entry, trig, bac_base);
        }
        let mut out = CommandResult::default();
        let skill_mask = self.cur_trigger_mask;
        self.commit_result(
            &mut out, bcm, slot, node, &entry, &resolved, None, trig, skill_mask, skill_slot, mob,
        );
        self.result = out;
    }

    /// `CommitRingResult` (0x1401faed0), and `CommitForcedResult`
    /// (0x1401fabf0) when `ring_idx` is `None` (identical except that the
    /// forced variant does not consume ring frames).
    #[allow(clippy::too_many_arguments)]
    fn commit_result(
        &mut self,
        out: &mut CommandResult,
        bcm: &BcmSet,
        slot: BcmSlot,
        node: NodeRef,
        entry: &BcmEntry,
        resolved: &BcmEntry,
        ring_idx: Option<usize>,
        trigger_mask: u32,
        skill_mask: u32,
        skill_slot: i32,
        mob: &dyn CommandMob,
    ) -> bool {
        if bcm.file(slot).is_none() {
            return false;
        }
        if slot != BcmSlot::Base {
            let f58 = mob.flags_58();
            // Returning `true` without writing a result: the slot is locked,
            // the search stops, but nothing is committed.
            match skill_slot {
                0..=3 if f58 & 0x1000 != 0 => return true,
                4 | 5 if f58 & 0x2000 != 0 || !mob.can_use_ult_slot(skill_slot) => return true,
                6 if f58 & 0x4000 != 0
                    || (mob.is_state_120650(mob.action_state())
                        && mob.flags_1df8() & 0x100_0000 != 0) =>
                {
                    return true;
                }
                7 if f58 & 0x8000 != 0 => return true,
                7 if (f58 as i32) < 0 => return false,
                8 if f58 & 0x0800_0000 != 0 || f58 & 0x0001_0000 != 0 => return true,
                8 if !mob.is_gbb_mode() && mob.flags_68() & 0x20 != 0 => return false,
                _ => {}
            }
            if !mob.can_use_skill(skill_slot) || mob.is_skill_sealed(skill_slot) {
                return false;
            }
        }

        out.hold_frames = 0;
        out.flags = 0x8000_0000;
        out.node = Some(node);
        if entry.hold_type == BcmHoldType::ReleaseAfter {
            out.hold_frames = self.hold_durations[self.hold_slot_index(entry.button_mask)] as i32;
        }
        out.mob_unk10c = mob.unk_10c();
        out.resolved = Some(*entry);
        if slot != BcmSlot::Base {
            out.resolved = Some(*resolved);
            out.flags = (((skill_slot + 1) as u32) << 8) | 0x8000_0000;
        }
        self.set_active_skill_slot_from_mask(skill_mask);
        if self.hold_lock_active {
            self.active_hold_slot = self.cur_skill_slot;
        }
        self.cur_trigger_mask = trigger_mask;
        self.cur_slot = Some(slot);
        self.cur_node = Some(node);
        self.since_commit_frames = 0.0;
        self.hold_cancel_used = false;
        self.hold_cancel_active = false;
        self.hold_loop_ended = false;
        self.hold_loop_frames = 0.0;
        self.max_loop_frames = entry.max_loop_frames as i32;
        if matches!(
            entry.hold_type,
            BcmHoldType::ReleaseAfter | BcmHoldType::HeldDuration
        ) {
            let i = self.hold_slot_index(entry.button_mask);
            self.hold_durations[i] = 0.0;
        }
        if let Some(idx) = ring_idx {
            self.consumed_ring_idx = Some(prev_idx(idx));
        }
        true
    }

    // ------------------------------------------------------------------
    // Small helpers
    // ------------------------------------------------------------------

    /// `SetActiveSkillSlotFromMask` (0x1401fab60).
    fn set_active_skill_slot_from_mask(&mut self, mask: u32) {
        self.cur_skill_slot = match mask {
            btn::SUPER1 => 0,
            btn::SUPER2 => 1,
            btn::SUPER3 => 2,
            btn::SUPER4 => 3,
            btn::ULT1 => 4,
            btn::ULT2 => 5,
            btn::EVASIVE => 6,
            _ => self.cur_skill_slot,
        };
    }

    /// `GetSkillSlotFaceButton` (0x1401f9fd0); `-1` means the active slot.
    fn skill_slot_face_button(&self, slot: i32) -> u32 {
        let slot = if slot == -1 {
            self.cur_skill_slot
        } else {
            slot
        };
        match slot {
            0 | 4 => btn::LIGHT,
            1 | 5 => btn::HEAVY,
            2 => btn::KIBLAST,
            3 | 6 => btn::JUMP,
            _ => 0,
        }
    }

    /// `GetTimeWindowFrames` (0x1401fa040): frames back from the head that
    /// fall within `min_frames` ticks, but at least `min_frames`.
    fn time_window_frames(&self, min_frames: i32) -> i32 {
        let mut idx = self.ring_head;
        let mut count = 0i32;
        while count < RING_LEN as i32 {
            if self.clock - self.ring_ticks[idx] > min_frames as i64 {
                break;
            }
            count += 1;
            idx = prev_idx(idx);
        }
        let res = if count < RING_LEN as i32 {
            count + 1
        } else {
            count
        };
        res.max(min_frames)
    }

    /// `GetInputBufferWindow` (0x1401fa100): the base window, extended over
    /// frames that were in hitstop.
    pub fn input_buffer_window(&self) -> i32 {
        let win = self.timing.input_buffer;
        let mut idx = self.ring_head.wrapping_sub(win as usize) & RING_MASK;
        if self.ring[idx].hitstop {
            let mut extra = win + 1;
            for _ in 0..(RING_LEN as i32 - win) {
                idx = prev_idx(idx);
                if !self.ring[idx].hitstop {
                    break;
                }
                extra += 1;
            }
            return extra;
        }
        win
    }

    /// `GetHoldSlotIndex` (0x1401fa170).
    fn hold_slot_index(&self, mut mask: u32) -> usize {
        if mask & 0x70000 != 0 {
            mask = self.skill_slot_face_button(-1);
        }
        if mask & 0xf00 != 0 {
            mask = if mask & 0x100 != 0 {
                1
            } else if mask & 0x200 != 0 {
                2
            } else if mask & 0x400 != 0 {
                4
            } else {
                8
            };
        } else if mask & 0xf000 != 0 {
            // Retail bug kept: tests bit 8 (0x100) instead of bit 12.
            mask = if mask & 0x100 != 0 {
                1
            } else if mask & 0x2000 != 0 {
                2
            } else if mask & 0x4000 != 0 {
                4
            } else if mask & 0x8000 != 0 {
                8
            } else {
                mask
            };
        }
        HOLD_TRACK_BUTTONS
            .iter()
            .position(|&b| b == mask)
            .unwrap_or(0)
    }

    /// `CheckButtonsTappedWithin` (0x1401fa280): every bit in `mask` was
    /// pressed within the last `frames` ticks.
    fn buttons_tapped_within(&self, frames: i32, mask: u32) -> bool {
        (0..32)
            .filter(|i| mask & (1u32 << i) != 0)
            .all(|i| self.clock - self.last_press_ticks[i] <= frames as i64)
    }

    /// `IsButtonHeld` (0x1401fa5c0).
    fn is_button_held(
        &self,
        idx: usize,
        mask: u32,
        ignore_disabled: bool,
        skill_slot: i32,
    ) -> bool {
        if is_multi_bit(mask) {
            return (0..32)
                .map(|b| 1u32 << b)
                .filter(|bit| mask & bit != 0)
                .all(|bit| self.is_button_held(idx, bit, ignore_disabled, -1));
        }
        let raw = self.ring[idx].buttons;
        if !ignore_disabled && raw & CONSUMED_FRAME != 0 {
            return false;
        }
        let eff = if raw & btn::ASCEND != 0 {
            raw | btn::JUMP
        } else {
            raw
        };
        if eff & mask == mask {
            return true;
        }

        let held = |m: u32| self.is_button_held(idx, m, ignore_disabled, -1);
        let face = self.skill_slot_face_button(skill_slot);
        if mask & btn::ACTIVE_FACE != 0 && held(face) {
            return true;
        }
        if mask & btn::ACTIVE_SUPER != 0 && held(btn::SKILL_MOD) && held(face) {
            return true;
        }
        if mask & btn::ACTIVE_ULT != 0 && self.ult_modifier_held(idx, ignore_disabled) && held(face)
        {
            return true;
        }
        let jump_frame = raw & btn::JUMP != 0;
        if mask & 0xf00 != 0 && held(btn::SKILL_MOD) {
            return (mask & btn::SUPER1 != 0 && held(btn::LIGHT))
                || (mask & btn::SUPER2 != 0 && held(btn::HEAVY))
                || (mask & btn::SUPER3 != 0 && held(btn::KIBLAST))
                || (mask & btn::SUPER4 != 0 && held(btn::JUMP) && jump_frame);
        } else if mask & 0xf000 != 0 && self.ult_modifier_held(idx, ignore_disabled) {
            return (mask & btn::ULT1 != 0 && held(btn::LIGHT))
                || (mask & btn::ULT2 != 0 && held(btn::HEAVY))
                || (mask & btn::AWOKEN != 0 && held(btn::KIBLAST))
                || (mask & btn::EVASIVE != 0 && held(btn::JUMP) && jump_frame);
        }
        false
    }
}

// ----------------------------------------------------------------------
// Checksums
// ----------------------------------------------------------------------

impl Checksum for BcmSlot {
    fn checksum(&self, h: &mut StateHasher) {
        match self {
            BcmSlot::Base => 0xffu8.checksum(h),
            BcmSlot::Skill(i) => i.checksum(h),
        }
    }
}

impl Checksum for NodeRef {
    fn checksum(&self, h: &mut StateHasher) {
        self.slot.checksum(h);
        self.index.checksum(h);
    }
}

impl Checksum for InputFrame {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            buttons,
            dir,
            stick,
            hitstop,
        } = self;
        buttons.checksum(h);
        dir.checksum(h);
        stick.checksum(h);
        hitstop.checksum(h);
    }
}

impl Checksum for CommandResult {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            flags,
            node,
            hold_frames,
            mob_unk10c,
            resolved,
        } = self;
        flags.checksum(h);
        node.checksum(h);
        hold_frames.checksum(h);
        mob_unk10c.checksum(h);
        // The resolved entry is a copy of static data except for the fields
        // matching rewrites.
        match resolved {
            None => 0u8.checksum(h),
            Some(r) => {
                1u8.checksum(h);
                r.button_mask.checksum(h);
                r.bac_id.checksum(h);
            }
        }
    }
}

impl Checksum for CommandTiming {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            input_buffer,
            multi_button,
            tap_window,
            flick_neutral,
            double_tap_ascend,
            flick_scan,
        } = self;
        for v in [
            input_buffer,
            multi_button,
            tap_window,
            flick_neutral,
            double_tap_ascend,
            flick_scan,
        ] {
            v.checksum(h);
        }
    }
}

impl Checksum for Command {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            timing,
            bcm: _, // static data
            clock,
            enabled,
            mode_14,
            input_mode_18,
            ring,
            ring_head,
            ring_next,
            consumed_ring_idx,
            ring_ticks,
            move_stick,
            stick_tilt,
            prev_stick_tilt,
            pad_stick,
            cur_slot,
            cur_node,
            cur_trigger_mask,
            cur_skill_slot,
            since_commit_frames,
            hold_cancel_used,
            hold_cancel_active,
            hold_loop_ended,
            hold_loop_frames,
            max_loop_frames,
            disabled_skill_mask,
            hold_durations,
            mash_meter,
            override_pending,
            override_buttons,
            override_dir,
            override_stick,
            result,
            buffered_result,
            active_cancel_mask,
            has_injected_input,
            ai_injected,
            active_hold_btn,
            active_hold_slot,
            hold_lock_active,
            hold_allowed,
            forced_cmd,
            last_press_ticks,
            pad,
            pad_out,
            flick_assist,
            flick_button_frames,
        } = self;
        timing.checksum(h);
        clock.checksum(h);
        enabled.checksum(h);
        mode_14.checksum(h);
        input_mode_18.checksum(h);
        ring.as_slice().checksum(h);
        ring_head.checksum(h);
        ring_next.checksum(h);
        consumed_ring_idx.checksum(h);
        ring_ticks.as_slice().checksum(h);
        move_stick.checksum(h);
        stick_tilt.checksum(h);
        prev_stick_tilt.checksum(h);
        pad_stick.checksum(h);
        cur_slot.checksum(h);
        cur_node.checksum(h);
        cur_trigger_mask.checksum(h);
        cur_skill_slot.checksum(h);
        since_commit_frames.checksum(h);
        hold_cancel_used.checksum(h);
        hold_cancel_active.checksum(h);
        hold_loop_ended.checksum(h);
        hold_loop_frames.checksum(h);
        max_loop_frames.checksum(h);
        disabled_skill_mask.checksum(h);
        hold_durations.as_slice().checksum(h);
        mash_meter.checksum(h);
        override_pending.checksum(h);
        override_buttons.checksum(h);
        override_dir.checksum(h);
        override_stick.0.checksum(h);
        override_stick.1.checksum(h);
        result.checksum(h);
        buffered_result.checksum(h);
        active_cancel_mask.checksum(h);
        has_injected_input.checksum(h);
        ai_injected.checksum(h);
        active_hold_btn.checksum(h);
        active_hold_slot.checksum(h);
        hold_lock_active.checksum(h);
        hold_allowed.checksum(h);
        forced_cmd.checksum(h);
        last_press_ticks.as_slice().checksum(h);
        pad.checksum(h);
        pad_out.buttons.checksum(h);
        pad_out.flick_forward.checksum(h);
        pad_out.flick_started.checksum(h);
        pad_out.scouter.checksum(h);
        (*flick_assist as u8).checksum(h);
        flick_button_frames.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fighter::{Fighter, Team};
    use crate::mob_action::BacSet;
    use crate::scenario::{DEMO_ACTION_LENGTH, DEMO_CANCEL_FROM, demo_bac};

    use crate::scenario::{BcmSpec as Spec, build_bcm as bcm};

    /// Root -> [fwd+heavy (30), light (10) -> light (11), heavy (20)].
    fn combo_tree() -> BcmFile {
        bcm(&[
            Spec {
                child: Some(1),
                ..Default::default()
            },
            Spec {
                buttons: btn::HEAVY,
                dir: dir::CHARA_FWD,
                receiver: 1,
                bac: 30,
                sibling: Some(2),
                ..Default::default()
            },
            Spec {
                buttons: btn::LIGHT,
                receiver: 1,
                bac: 10,
                sibling: Some(4),
                child: Some(3),
                ..Default::default()
            },
            Spec {
                buttons: btn::LIGHT,
                receiver: 1,
                bac: 11,
                ..Default::default()
            },
            Spec {
                buttons: btn::HEAVY,
                receiver: 1,
                bac: 20,
                ..Default::default()
            },
        ])
    }

    fn fighter(tree: BcmFile) -> Fighter {
        let mut f = Fighter::new(0, "test", Team::Alpha, Vec3::ZERO);
        f.facing = Vec3::Z;
        f.set_bcm(Arc::new(BcmSet::with_base(tree)));
        f.set_bac(Arc::new(BacSet::with_chara(demo_bac())));
        // These tests write BCM bits straight into the input.
        f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        f
    }

    fn press(buttons: u32) -> PlayerInput {
        PlayerInput {
            buttons,
            ..Default::default()
        }
    }

    fn tick(f: &mut Fighter, input: PlayerInput) -> Option<i16> {
        f.update_command(&input, Some(Vec3::new(0.0, 0.0, 10.0).into()));
        f.command
            .result()
            .is_valid()
            .then(|| f.command.result().bac_id().unwrap())
    }

    #[test]
    fn light_press_at_root_starts_first_attack() {
        let mut f = fighter(combo_tree());
        assert_eq!(tick(&mut f, press(0)), None);
        assert_eq!(tick(&mut f, press(btn::LIGHT)), Some(10));
        assert_eq!(f.command.current_node().map(|n| n.index), Some(2));
        // Holding the button is not a new press.
        assert_eq!(tick(&mut f, press(btn::LIGHT)), None);
    }

    #[test]
    fn combo_continues_only_inside_the_cancel_window() {
        let mut f = fighter(combo_tree());
        tick(&mut f, press(0));
        assert_eq!(tick(&mut f, press(btn::LIGHT)), Some(10));
        // Release, then press again at action frame 2: too early, and the
        // press falls out of the 8-frame buffer before frame 12.
        tick(&mut f, press(0));
        assert_eq!(tick(&mut f, press(btn::LIGHT)), None);
        let mut got = None;
        for _ in 0..DEMO_CANCEL_FROM + 2 {
            got = got.or(tick(&mut f, press(0)));
        }
        assert_eq!(got, None, "an early press must not leak into the window");
        // Inside the window a fresh press continues the string.
        assert_eq!(tick(&mut f, press(btn::LIGHT)), Some(11));
    }

    #[test]
    fn buffered_press_carries_into_the_window() {
        let mut f = fighter(combo_tree());
        tick(&mut f, press(0));
        assert_eq!(tick(&mut f, press(btn::LIGHT)), Some(10));
        // Idle until 4 frames before the window, then tap.
        while (f.mob_action.frame() >> 16) + 4 < DEMO_CANCEL_FROM as i32 {
            tick(&mut f, press(0));
        }
        assert_eq!(tick(&mut f, press(btn::LIGHT)), None);
        let mut got = None;
        for _ in 0..6 {
            got = got.or(tick(&mut f, press(0)));
        }
        assert_eq!(got, Some(11));
    }

    /// Commands go by the frame of the last tick, so the frame that opens the
    /// window plays, and its hit lands, before the next action takes over.
    #[test]
    fn the_first_frame_of_the_window_still_plays() {
        let mut f = fighter(combo_tree());
        tick(&mut f, press(0));
        assert_eq!(tick(&mut f, press(btn::LIGHT)), Some(10));
        while f.mob_action.frame() >> 16 < DEMO_CANCEL_FROM as i32 - 2 {
            assert_eq!(tick(&mut f, press(0)), None);
        }
        assert_eq!(tick(&mut f, press(btn::LIGHT)), None);
        assert_eq!(tick(&mut f, press(0)), None);
        assert_eq!(f.mob_action.frame() >> 16, DEMO_CANCEL_FROM as i32);
        assert_eq!(tick(&mut f, press(0)), Some(11));
    }

    /// The timed last blow of a Super Saiyan God's combo: the usual one has
    /// the windows before and after, the strong one (`receiver_type` 8) its own.
    #[test]
    fn a_timed_press_gets_the_strong_blow() {
        use toki_formats::bac::BacTypeItems;
        const TIMED: std::ops::Range<i32> = 20..28;
        let heavy = |receiver, bac| Spec {
            buttons: btn::HEAVY,
            receiver,
            bac,
            ..Default::default()
        };
        let tree = bcm(&[
            Spec {
                child: Some(1),
                ..Default::default()
            },
            Spec {
                child: Some(2),
                ..heavy(1, 20)
            },
            Spec {
                sibling: Some(3),
                ..heavy(1, 21)
            },
            heavy(8, 22),
        ]);
        let mut bac = demo_bac();
        for types in bac.entries.iter_mut().map(|e| &mut e.types) {
            for t in types {
                let BacTypeItems::BcmCallback(windows) = t else {
                    continue;
                };
                let end = windows[0].hdr.start_time + windows[0].hdr.duration;
                let starts = [windows[0].hdr.start_time, 20, 28, end];
                let mut window = windows[0];
                windows.clear();
                for (part, flags) in starts.windows(2).zip([0x100, 0x1004, 0x100]) {
                    window.hdr.start_time = part[0];
                    window.hdr.duration = part[1] - part[0];
                    window.cancel_flags = flags;
                    windows.push(window);
                }
            }
        }
        for pressed in 13..36 {
            let mut f = fighter(tree.clone());
            f.set_bac(Arc::new(BacSet::with_chara(bac.clone())));
            tick(&mut f, press(0));
            assert_eq!(tick(&mut f, press(btn::HEAVY)), Some(20));
            while f.mob_action.frame() >> 16 < pressed {
                assert_eq!(tick(&mut f, press(0)), None);
            }
            let wanted = if TIMED.contains(&pressed) { 22 } else { 21 };
            let got = tick(&mut f, press(btn::HEAVY));
            assert_eq!(got, Some(wanted), "pressed at frame {pressed}");
        }
    }

    #[test]
    fn action_end_returns_to_root() {
        let mut f = fighter(combo_tree());
        tick(&mut f, press(0));
        tick(&mut f, press(btn::LIGHT));
        for _ in 0..DEMO_ACTION_LENGTH + 1 {
            tick(&mut f, press(0));
        }
        // The attack ended and the fighter went back to a share state.
        assert_ne!(f.state.id, crate::mob_state::MobStateId::Skill);
        assert_eq!(f.command.current_node().map(|n| n.index), Some(0));
        assert_eq!(tick(&mut f, press(btn::HEAVY)), Some(20));
    }

    #[test]
    fn forward_plus_heavy_picks_the_directional_entry() {
        let mut f = fighter(combo_tree());
        let fwd = PlayerInput {
            stick_y: 127,
            ..Default::default()
        };
        tick(&mut f, fwd);
        assert_eq!(f.command.head_frame().dir & dir::CHARA_FWD, dir::CHARA_FWD);
        assert_eq!(f.command.head_frame().dir & dir::CAM_UP, dir::CAM_UP);
        assert_eq!(
            tick(
                &mut f,
                PlayerInput {
                    buttons: btn::HEAVY,
                    ..fwd
                }
            ),
            Some(30)
        );
    }

    #[test]
    fn camera_yaw_rotates_character_directions() {
        let mut f = fighter(combo_tree());
        // Camera turned to face +X; the fighter faces +Z. Stick "up" points
        // along +X, which is `-(facing x Y)`: the fighter's local -X.
        let input = PlayerInput {
            stick_y: 127,
            camera_yaw: 0x4000,
            ..Default::default()
        };
        tick(&mut f, input);
        let d = f.command.head_frame().dir;
        assert_eq!(d & 0x0f, dir::CHARA_LEFT, "dir flags {d:#x}");
    }

    /// Heavy pressed after the stick has been forward for 7 frames: too late
    /// for the game's flick, inside the lenient window.
    fn late_flick_heavy(assist: FlickAssist) -> Option<i16> {
        let mut f = fighter(crate::scenario::demo_bcm());
        f.command.set_flick_assist(assist);
        let fwd = PlayerInput {
            stick_y: 127,
            ..Default::default()
        };
        for _ in 0..8 {
            tick(&mut f, press(0));
        }
        for _ in 0..7 {
            tick(&mut f, fwd);
        }
        tick(
            &mut f,
            PlayerInput {
                buttons: btn::HEAVY,
                ..fwd
            },
        )
    }

    #[test]
    fn lenient_flick_assist_widens_the_window() {
        assert_ne!(late_flick_heavy(FlickAssist::Original), Some(30));
        assert_eq!(late_flick_heavy(FlickAssist::Lenient), Some(30));
    }

    /// Heavy pressed along with a flick of the stick.
    fn flick_heavy(assist: FlickAssist) -> Option<i16> {
        let mut f = fighter(crate::scenario::demo_bcm());
        f.command.set_flick_assist(assist);
        for _ in 0..8 {
            tick(&mut f, press(0));
        }
        let input = PlayerInput {
            stick_y: 127,
            ..press(btn::HEAVY)
        };
        tick(&mut f, input)
    }

    #[test]
    fn a_flick_that_is_off_leaves_the_attack() {
        assert_eq!(flick_heavy(FlickAssist::Original), Some(30));
        let attack = flick_heavy(FlickAssist::Off);
        assert!(attack.is_some() && attack != Some(30), "{attack:?}");
    }

    #[test]
    fn stamina_break_modifier_works_with_the_flick_off() {
        use crate::input::pad;
        let map = crate::pad::ButtonMap {
            stamina_break_modifier: pad::RS,
            ..Default::default()
        };
        for (held, is_break) in [(pad::RS, true), (0, false)] {
            let mut f = fighter(crate::scenario::demo_bcm());
            f.set_controls(Arc::new(map.layout()), FlickAssist::Off);
            for _ in 0..20 {
                tick(&mut f, press(held));
            }
            let action = tick(&mut f, press(held | pad::NORTH));
            assert_eq!(action == Some(30), is_break, "{action:?}");
        }
    }

    #[test]
    fn stamina_break_button_needs_no_stick() {
        let mut f = fighter(crate::scenario::demo_bcm());
        f.set_controls(Arc::new(PadLayout::xv2_default()), FlickAssist::Original);
        tick(&mut f, press(0));
        assert_eq!(tick(&mut f, press(crate::input::pad::EXTRA2)), Some(30));
    }

    #[test]
    fn flick_needs_neutral_first() {
        let mut f = fighter(combo_tree());
        let fwd = PlayerInput {
            stick_y: 127,
            ..Default::default()
        };
        for _ in 0..4 {
            tick(&mut f, press(0));
        }
        tick(&mut f, fwd);
        assert_ne!(f.command.head_frame().dir & dir::FLICK, 0);
        tick(&mut f, fwd);
        // Still a flick while the direction has been held for fewer frames
        // than the scan length; then it stops.
        for _ in 0..CommandTiming::DEFAULT.flick_scan + 1 {
            tick(&mut f, fwd);
        }
        assert_eq!(f.command.head_frame().dir & dir::FLICK, 0);
    }

    /// `CanExecuteBcmEntry` only lets a held-duration entry without a loop
    /// node fire on its first held frame, so charge entries carry a loop.
    #[test]
    fn held_duration_entry_waits_for_hold_frames() {
        let tree = bcm(&[
            Spec {
                child: Some(1),
                ..Default::default()
            },
            Spec {
                buttons: btn::HEAVY,
                hold_type: 2,
                hold_frames: 15,
                receiver: 1,
                bac: 40,
                looped: Some(2),
                ..Default::default()
            },
            Spec::default(),
        ]);
        let mut f = fighter(tree);
        tick(&mut f, press(0));
        let mut fired_at = None;
        for i in 1..=20 {
            if tick(&mut f, press(btn::HEAVY)).is_some() {
                fired_at = Some(i);
                break;
            }
        }
        assert_eq!(fired_at, Some(15));
    }

    #[test]
    fn super_needs_the_skill_modifier() {
        let mut cmd = Command::new(Arc::new(BcmSet::default()));
        let mob = IdleMob;
        cmd.update_input(&press(btn::SKILL_MOD), &mob);
        cmd.update_input(&press(btn::SKILL_MOD | btn::LIGHT), &mob);
        assert!(cmd.is_pressed(btn::SUPER1));
        assert!(!cmd.is_pressed(btn::SUPER2));
        assert!(cmd.is_held(btn::SUPER1));
        cmd.update_input(&press(btn::LIGHT), &mob);
        assert!(!cmd.is_held(btn::SUPER1));
    }

    #[test]
    fn ascend_counts_as_jump_and_double_tap_boosts() {
        let mut cmd = Command::new(Arc::new(BcmSet::default()));
        let mob = IdleMob;
        cmd.update_input(&press(0), &mob);
        cmd.update_input(&press(btn::ASCEND), &mob);
        assert!(cmd.is_held(btn::JUMP));
        assert!(!cmd.is_descend_triggered());
        cmd.update_input(&press(0), &mob);
        cmd.update_input(&press(btn::ASCEND), &mob);
        assert!(cmd.is_double_tap_ascend());
        assert!(cmd.is_descend_triggered());
    }

    #[test]
    fn hold_slot_index_keeps_the_retail_bug() {
        let cmd = Command::new(Arc::new(BcmSet::default()));
        // ULT2 maps to Heavy's slot; ULT1 (bit 12) falls through to slot 0
        // because the game tests bit 8 instead.
        assert_eq!(cmd.hold_slot_index(btn::ULT2), 2);
        assert_eq!(cmd.hold_slot_index(btn::ULT1), 0);
        assert_eq!(cmd.hold_slot_index(btn::SUPER3), 3);
    }

    /// Holds an attack's button for `held` ticks; returns the actions played,
    /// numbered as in the attack's own BAC file. The attack is the
    /// character's heavy, or a skill's when `skill` names its slot.
    fn charge(skill: Option<u8>, held: usize) -> Vec<i32> {
        use toki_formats::bac::{BacCharge, BacItemHeader, BacTypeItems};

        let mut tree = combo_tree();
        // Entry 4: heavy, action 20, charged up to 22.
        tree.entries[4].aux_22[0] = 22;
        let mut bac = demo_bac();
        bac.entries[20]
            .types
            .push(BacTypeItems::ChargeA(vec![BacCharge {
                hdr: BacItemHeader {
                    start_time: 4,
                    duration: 2,
                    unk04: 0,
                    cond_flags: 0,
                },
                mode: 0,
                param: 0,
                loop_frame: 30,
                unk0e: 0,
            }]));
        let (mut f, button, base) = match skill {
            None => {
                let mut f = fighter(tree);
                f.set_bac(Arc::new(BacSet::with_chara(bac)));
                (f, btn::HEAVY, 0)
            }
            Some(s) => {
                // The heavy is the skill's only move.
                tree.entries[0].child = Some(4);
                (
                    skill_fighter(s, tree, bac),
                    skill_buttons(s),
                    SKILL_BAC_BASE[s as usize],
                )
            }
        };
        let mut seen = Vec::new();
        for tick in 0..60 {
            let input = PlayerInput {
                buttons: if tick < held { button } else { 0 },
                ..Default::default()
            };
            f.update_command(&input, None);
            let id = f.mob_action.action_id() - base;
            if (20..=22).contains(&id) && seen.last() != Some(&id) {
                seen.push(id);
            }
        }
        seen
    }

    #[test]
    fn holding_an_attack_charges_it_in_two_steps() {
        for skill in [None, Some(0), Some(SKILL)] {
            assert_eq!(charge(skill, 1), [20], "{skill:?}: a tap");
            assert_eq!(charge(skill, 12), [20], "{skill:?}: let go early");
            assert_eq!(charge(skill, 25), [20, 21], "{skill:?}: past half");
            assert_eq!(charge(skill, 60), [20, 22], "{skill:?}: held all the way");
        }
    }

    /// As [`charge`], of a skill whose charge (type 0x19) leads to one of the
    /// commands after it (actions 21 to 23).
    fn command_charge(held: usize) -> Vec<i32> {
        use toki_formats::bac::{BacCharge, BacItemHeader, BacTypeItems};

        let next = |bac, sibling| Spec {
            receiver: 1,
            bac,
            sibling,
            ..Default::default()
        };
        let mut tree = bcm(&[
            Spec {
                child: Some(1),
                ..Default::default()
            },
            Spec {
                child: Some(2),
                ..next(20, None)
            },
            next(21, Some(3)),
            next(22, Some(4)),
            next(23, None),
        ]);
        // One more than the action at full charge.
        tree.entries[1].aux_22[0] = 23;
        let mut bac = demo_bac();
        bac.entries[20]
            .types
            .push(BacTypeItems::ChargeB(vec![BacCharge {
                hdr: BacItemHeader {
                    start_time: 4,
                    duration: 6,
                    unk04: 0,
                    cond_flags: 0,
                },
                mode: 0,
                param: 0,
                loop_frame: 30,
                unk0e: 0,
            }]));
        let mut f = skill_fighter(SKILL, tree, bac);
        let mut seen = Vec::new();
        for tick in 0..60 {
            let on = tick < held;
            f.update_command(&press(if on { skill_buttons(SKILL) } else { 0 }), None);
            let id = f.mob_action.action_id() - SKILL_BASE;
            if (20..=23).contains(&id) && seen.last() != Some(&id) {
                seen.push(id);
            }
        }
        seen
    }

    #[test]
    fn some_skills_charge_up_to_the_command_that_follows() {
        assert_eq!(command_charge(1), [20, 21], "a tap");
        assert_eq!(command_charge(12), [20, 21], "let go early");
        assert_eq!(command_charge(28), [20, 22], "past half");
        assert_eq!(command_charge(60), [20, 23], "held all the way");
    }

    /// The slot of the made-up skill, and where its actions start.
    const SKILL: u8 = 2;
    const SKILL_BASE: i32 = 1700;

    /// The buttons that use super `s`.
    fn skill_buttons(s: u8) -> u32 {
        btn::SKILL_MOD | [btn::LIGHT, btn::HEAVY, btn::KIBLAST, btn::JUMP][s as usize]
    }

    /// A fighter with a skill in super slot `s`.
    fn skill_fighter(s: u8, tree: BcmFile, bac: toki_formats::bac::BacFile) -> Fighter {
        let mut f = fighter(combo_tree());
        let mut bcm = BcmSet::with_base(combo_tree());
        bcm.skills[s as usize] = Some(tree);
        f.set_bcm(Arc::new(bcm));
        let mut set = BacSet::with_chara(demo_bac());
        set.slots[slot::SKILL0 + s as usize] = Some(bac);
        f.set_bac(Arc::new(set));
        f
    }

    /// Uses a one-move skill (action 10) with these `+0x22..+0x2f` fields.
    fn use_skill(aux_22: [u16; 7], airborne: bool, target: bool) -> Fighter {
        let mut tree = bcm(&[
            Spec {
                child: Some(1),
                ..Default::default()
            },
            Spec {
                receiver: 1,
                bac: 10,
                ..Default::default()
            },
        ]);
        tree.entries[1].aux_22 = aux_22;
        let mut f = skill_fighter(SKILL, tree, demo_bac());
        if airborne {
            f.position.y += 5.0;
            f.airborne = true;
        }
        let target = target.then(|| Vec3::new(0.0, 0.0, 10.0).into());
        f.update_command(&press(0), target);
        f.update_command(&press(skill_buttons(SKILL)), target);
        assert_eq!(f.command.result().skill_slot(), Some(SKILL));
        f
    }

    #[test]
    fn a_skill_is_usable_with_enough_ki_and_outside_other_skills() {
        let mut tree = bcm(&[
            Spec {
                child: Some(1),
                ..Default::default()
            },
            Spec {
                receiver: 2,
                bac: 10,
                ..Default::default()
            },
        ]);
        tree.entries[1].aux_3c[1] = 100;
        let mut f = skill_fighter(SKILL, tree, demo_bac());
        f.update_command(&press(0), None);
        let slot = SKILL as usize;
        f.ki = 99.0;
        assert!(!f.can_use_skill(slot));
        f.ki = 100.0;
        assert!(f.can_use_skill(slot));
        assert!(!f.can_use_skill(slot + 1), "no skill in that slot");
        f.update_command(&press(skill_buttons(SKILL)), None);
        assert!(f.is_in_skill());
        assert!(!f.can_follow_with_awoken());
    }

    #[test]
    fn a_skill_plays_the_actions_of_its_own_file() {
        const NONE: u16 = u16::MAX;
        // One action for the air (12) and one for a locked-on target (13).
        let aux = |air, target| [0, 0, 0, 0, air, target, 0];
        let play = |aux, airborne, target| {
            use_skill(aux, airborne, target).mob_action.action_id() - SKILL_BASE
        };
        assert_eq!(play(aux(12, NONE), false, false), 10, "ground");
        assert_eq!(play(aux(12, NONE), true, false), 12, "air");
        assert_eq!(play(aux(12, 13), false, true), 13, "locked on");
        assert_eq!(play(aux(12, 13), true, true), 13, "locked on in the air");
        assert_eq!(play(aux(12, 13), false, false), 10, "nobody locked on");
        // Action 0 is a real one for these two; only a negative id is none.
        assert_eq!(play(aux(0, NONE), true, false), 0, "action 0 in the air");
        assert_eq!(play(aux(NONE, 0), false, true), 0, "action 0 locked on");
        assert_eq!(play(aux(NONE, NONE), true, true), 10, "no other actions");
    }

    /// Turn Retreat has a move for the ground and one for the air, each with
    /// its own entry. Flying just off the floor takes the one for the ground.
    #[test]
    fn a_move_just_off_the_floor_is_the_one_for_the_ground() {
        let play = |height: f32, target_height: f32| {
            let entry = |bac, sibling| Spec {
                receiver: 1,
                bac,
                sibling,
                ..Default::default()
            };
            let mut tree = bcm(&[
                Spec {
                    child: Some(1),
                    ..Default::default()
                },
                entry(10, Some(2)),
                entry(12, None),
            ]);
            for (i, id) in [(1, 10), (2, 12)] {
                tree.entries[i].cancel_flags = i as u32;
                tree.entries[i].aux_22 = [0, 0, 0, 0, id, u16::MAX, 0];
            }
            let mut f = skill_fighter(SKILL, tree, demo_bac());
            f.position.y += height;
            f.airborne = true;
            let mut target = crate::mob_move::LockTarget::from(Vec3::new(0.0, 0.0, 10.0));
            target.airborne = true;
            target.altitude = target_height;
            f.update_command(&press(0), Some(target));
            f.update_command(&press(skill_buttons(SKILL)), Some(target));
            (f.mob_action.action_id() - SKILL_BASE, f.in_air())
        };
        assert_eq!(play(0.199, 0.199), (10, false), "both just off the floor");
        assert_eq!(play(5.0, 0.199), (12, true), "high up");
        assert_eq!(play(0.199, 5.0), (12, true), "the target is high up");
    }

    #[test]
    fn a_skill_grab_goes_on_with_the_actions_of_its_own_file() {
        let grab = |attacker, victim| {
            use_skill(
                [0, 0, attacker, victim, u16::MAX, u16::MAX, 0],
                false,
                false,
            )
            .state
            .skill_grab_actions
        };
        assert_eq!(grab(14, 15), Some((SKILL_BASE + 14, SKILL_BASE + 15)));
        assert_eq!(grab(0, 0), None);
        assert_eq!(grab(u16::MAX, u16::MAX), None);
    }

    #[test]
    fn skill_offsets_move_all_seven_ids_and_keep_none() {
        const NONE: u16 = u16::MAX;
        let patched = |bac_id, aux_22, base| {
            let mut e = combo_tree().entries[1];
            e.bac_id = bac_id;
            e.aux_22 = aux_22;
            patch_bcm_skill_offsets(&mut e, base);
            (e.bac_id, e.aux_22)
        };
        // The last field (`+0x2e`) is not an action.
        assert_eq!(
            patched(10, [1, 2, 3, 4, 5, 6, 7], 1700),
            (1710, [1701, 1702, 1703, 1704, 1705, 1706, 7])
        );
        assert_eq!(
            patched(0, [0; 7], 1700),
            (1700, [0, 0, 0, 0, 1700, 1700, 0])
        );
        // The game moves the first id whatever it is.
        assert_eq!(patched(-1, [NONE; 7], 1700), (1699, [NONE; 7]));
        assert_eq!(patched(10, [1; 7], 0), (10, [1; 7]));
    }
}

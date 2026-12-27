//! `#BSA` (Battle Shot Action) parser: what a projectile does once it is out.
//!
//! A skill that shoots has a `.bsa` file, and a BAC item of type 0x09 names one
//! of its entries. An entry is a timeline of up to 15 kinds of items: how the
//! shot moves, what it hits, which effects it shows, and under which conditions
//! another entry takes over.
//!
//! The layout comes from the decomp's `Shot/ShotVfxOwner.h`, the meaning of the
//! fields from the `BsaRunner::Run*` functions there. Fields without a reader in
//! the decomp keep their offset in the name (`unk06`).
//!
//! Two small files in `data.cpk`, `shot/cmn/cmn.bsa` and `511_GGT_BRK.bsa`, are
//! in an older layout: entry headers of 0x28 bytes and moves of 0x14. The game
//! has no case for it and reads them like the others, and so does this parser.
//! Their `offset` is then next to 0 and their second move does nothing.

use crate::bin_util::*;
use crate::{FormatError, Result};

/// `sizeof(BsaFileHeader)`.
const FILE_HEADER_SIZE: usize = 0x18;
/// `sizeof(BsaEntryHeader)`.
const ENTRY_HEADER_SIZE: usize = 0x34;
/// `sizeof(BsaSectionHeader)`.
const SECTION_HEADER_SIZE: usize = 0x10;
/// `sizeof(BsaStageEffectItem)`.
const STAGE_EFFECT_SIZE: usize = 0x18;
/// `sizeof(BsaStageSoundItem)`.
const STAGE_SOUND_SIZE: usize = 0x08;

/// Bytes of an item, by section type. `None` for type 5, which does nothing
/// (`BsaRunner::RunNothing`), and for types that the game never looks for.
fn item_size(type_id: i8) -> Option<usize> {
    Some(match type_id {
        0 => 0x10,
        1 => 0x30,
        2 => 0x08,
        3 => 0x40,
        4 => 0x38,
        6 => 0x18,
        7 => 0x08,
        8 => 0x18,
        9 => 0x08,
        10 => 0x08,
        11 => 0x10,
        12 => 0x14,
        13 => 0x20,
        14 => 0x58,
        _ => return None,
    })
}

/// [`BsaEntry::flags`] (`BsaRunner::m_entryFlags1c`).
pub mod entry_flags {
    /// Begins again at [`super::BsaEntry::loop_start`] at its last frame.
    pub const LOOP: u32 = 1 << 0;
    /// Ends when one attribute has no hits left. Without it the shot flies on
    /// and hits no more.
    pub const END_ON_HIT: u32 = 1 << 1;
    /// Ends at any contact with the stage.
    pub const END_ON_STAGE: u32 = 1 << 2;
    /// Ends at the ground.
    pub const END_ON_GROUND: u32 = 1 << 3;
    /// Stays where it is at a hit instead of going back to the contact.
    pub const NO_CONTACT_SNAP: u32 = 1 << 4;
    /// Ends when the fighter changes state.
    pub const END_WITH_STATE: u32 = 1 << 5;
    /// Moves with the fighter.
    pub const FOLLOW_OWNER: u32 = 1 << 8;
    /// Runs at the time of the fighter.
    pub const OWNER_TIME: u32 = 1 << 9;
    /// Is not ended by an action that absorbs it.
    pub const NOT_ABSORBED: u32 = 1 << 11;
    /// With [`FOLLOW_OWNER`]: not while the fighter takes damage.
    pub const NO_FOLLOW_DAMAGE: u32 = 1 << 12;
    /// With [`FOLLOW_OWNER`]: not while the fighter has 1 health or less.
    pub const NO_FOLLOW_KO: u32 = 1 << 13;
    /// With [`FOLLOW_OWNER`]: not while `Mob::vf62` holds.
    pub const NO_FOLLOW_VF62: u32 = 1 << 14;
}

/// [`BsaMove::flags`]. The first five do only this and end the item; the rest
/// pick the direction, applied in the order of `BsaRunner::RunMove`.
pub mod move_flags {
    /// Comes back to the fighter.
    pub const RETURN: u16 = 0x1000;
    pub const HOMING_START: u16 = 0x0002;
    pub const HOMING_END: u16 = 0x0004;
    /// Sets and clears `BsaRunner::m_speed3c`, which nothing reads.
    pub const SPEED_SET: u16 = 0x0008;
    pub const SPEED_CLEAR: u16 = 0x0010;
    /// Looks for the target again first.
    pub const REFRESH_TARGET: u16 = 0x0800;
    /// `dir` is a direction of the stage.
    pub const DIR_STAGE: u16 = 0x0001;
    /// `dir` is a direction of the shot.
    pub const DIR_SHOT: u16 = 0x0020;
    /// The way the fighter faces.
    pub const DIR_OWNER: u16 = 0x0400;
    /// Spread by a random angle, less for a near target.
    pub const SPREAD_BY_DISTANCE: u16 = 0x0040;
    /// Spread by a random angle, also downwards.
    pub const SPREAD: u16 = 0x0080;
    /// Stands and turns to the target.
    pub const LOOK_START: u16 = 0x0100;
    pub const LOOK_END: u16 = 0x0200;
}

/// [`BsaCondition::flags`].
pub mod condition_flags {
    /// Starts no other entry.
    pub const KEEP_ENTRY: u16 = 0x01;
    /// Does not jump to [`super::BsaCondition::frame`].
    pub const KEEP_FRAME: u16 = 0x02;
    /// Marks the fighter (kinds 4 and 9).
    pub const MARK_OWNER: u16 = 0x04;
    /// Kind 5: only at the speed [`super::BsaCondition::value`].
    pub const EXACT_SPEED: u16 = 0x08;
    /// Moves the shot to the second list of the fighter.
    pub const SECOND_LIST: u16 = 0x20;
    /// Kind 8, any of these: takes damage, state 0x15 or 0x16, 1 health or
    /// less, `Mob::vf62`, no shot of the skill, bit 24 of the runner.
    pub const OWNER_DAMAGED: u16 = 0x40;
    pub const OWNER_STATE_15: u16 = 0x80;
    pub const OWNER_KO: u16 = 0x100;
    pub const OWNER_VF62: u16 = 0x200;
    pub const OWNER_NO_SHOT: u16 = 0x400;
    pub const RUNNER_BIT_24: u16 = 0x800;
}

/// [`BsaVolume::flags`].
pub mod volume_flags {
    /// The capsule reaches from the start of the shot: a beam.
    pub const FROM_START: u32 = 1 << 0;
    /// [`super::BsaHit`]: hits every fighter of another side, wherever they are.
    pub const HITS_ALL: u32 = 1 << 1;
    /// Does not turn with the shot.
    pub const NO_TURN: u32 = 1 << 2;
    /// [`super::BsaHit`]: counts as a shot of the other side.
    pub const OTHER_SIDE: u32 = 1 << 17;
    /// [`super::BsaHit`]: also pushes and breaks objects of the stage.
    pub const STAGE_OBJECTS: u32 = 1 << 19;
}

/// When an item runs, in frames of the entry (`BsaFrames`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BsaFrames {
    pub first: i16,
    /// The item runs before this frame. Without meaning for the kinds that run
    /// once ([`BsaItems::runs_once`]).
    pub last: i16,
}

/// An item with its frames.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timed<T> {
    pub frames: BsaFrames,
    pub item: T,
}

/// Type 0: starts another entry or jumps to a frame when something holds
/// (`BsaRunner::RunCondition`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaCondition {
    /// 0 always, 1 and 2 the shot has hit, 3 the stage is in its way, 4 the
    /// target is within `value`, 5 its time runs at another speed, 6 it has not
    /// hit, 7 only names the next entry, 8 the state of the fighter (`flags`),
    /// 9 the fighter is within `value`, 10 and 11 bits 25 and 26 of the runner.
    /// -1 is in a few files and never holds.
    pub kind: i16,
    /// See [`condition_flags`].
    pub flags: u16,
    /// Entry to start.
    pub next: i16,
    /// Frame to go to.
    pub frame: i16,
    pub value: f32,
    /// Kind 5 with flag 0x10: `Shot::Actor` looks up the largest one for a speed
    /// (what for is not known).
    pub metric: f32,
}

/// Type 1: moves the shot (`BsaRunner::RunMove`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaMove {
    /// 0 sets the velocity, 1 adds to it, 2 and 3 do so with the acceleration,
    /// 4 stops.
    pub mode: u8,
    /// Bone to aim at, 1 for the first one.
    pub node: i8,
    /// See [`move_flags`].
    pub flags: u16,
    /// Units per second. For homing and return the largest angle in degrees,
    /// for a look the share of a turn per frame.
    pub speed: f32,
    pub dir: [f32; 3],
    /// Homing, per axis and 1/60 second.
    pub turn_rate: [f32; 3],
    /// Spread by distance: the full angle from here on.
    pub far_distance: f32,
    /// Spread by distance: none up to here.
    pub near_distance: f32,
    /// Degrees.
    pub max_angle: f32,
    pub min_angle: f32,
}

/// Type 2: plays a part of an animation (`BsaRunner::RunMotion`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaMotion {
    pub id: i16,
    pub start: i16,
    pub end: i16,
    pub unk06: u16,
}

/// Shape of a [`BsaVolume`], read by `BsaRunner::GetItemShape`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BsaShape {
    Sphere {
        radius: f32,
    },
    /// With [`volume_flags::FROM_START`] the ends are ignored.
    Capsule {
        radius: f32,
        from: [f32; 3],
        to: [f32; 3],
    },
    Box {
        half_size: [f32; 3],
        angles: [f32; 3],
    },
    /// A kind that the game has no case for, so it gets no size.
    Unknown(i16),
}

/// What the items with a volume begin with (`BsaVolumeItem`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaVolume {
    pub shape: BsaShape,
    pub unk02: u16,
    /// See [`volume_flags`]. The upper half is the hit's flags (`m_hitFlags06`).
    pub flags: u32,
    /// From the shot.
    pub offset: [f32; 3],
}

/// Type 3: a volume that hits (`BsaRunner::RunHit`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaHit {
    pub volume: BsaVolume,
    /// How often the attribute may hit; 0 or less for no limit.
    pub hits: i8,
    /// Attribute that counts the hits, -1 for none.
    pub attribute: i8,
    /// Strength against other shots and reflecting skills.
    pub power: i16,
    /// Bit 0: hits the target only, and nobody without one.
    pub target_flags: u8,
    pub unk35: [u8; 5],
    /// Entry in the skill's BDM file.
    pub damage: i16,
    /// The one after the first hit, -1 for the same.
    pub next_damage: i16,
    /// The one of the last hit, -1 for the same.
    pub last_damage: i16,
}

impl BsaHit {
    pub const TARGET_ONLY: u8 = 1;
}

/// Type 4: a volume that meets other shots and actions (`BsaRunner::RunClash`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaClash {
    pub volume: BsaVolume,
    pub unk30: u16,
    /// From 100 on nothing deflects or stops the shot.
    pub power: i16,
    /// BDM entry with the effects of the clash.
    pub damage: i16,
    pub unk36: u16,
}

/// Type 6: starts an effect (`BsaRunner::RunEffectStart`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaEffectStart {
    /// Bank of the package, as in the BAC effects.
    pub bank: i16,
    pub package_id: i16,
    pub effect_id: i16,
    pub node: i16,
    /// Bit 0: stops the effect instead. Bit 8: belongs to the fighter.
    pub flags: u32,
    pub offset: [f32; 3],
}

/// Type 7: plays or stops a sound (`BsaRunner::RunSound`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaSound {
    pub bank: u16,
    /// 0x1000 passes the flags on, 0x2000 stops the sound.
    pub flags: u16,
    pub cue: i32,
}

/// Type 8: starts an effect of the screen (`BsaRunner::RunScreen`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaScreen {
    pub id: i16,
    pub node: i16,
    pub unk04: [u32; 2],
    pub offset: [f32; 3],
}

/// Type 9: changes the strength of the shot (`BsaRunner::RunHp`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaHp {
    pub value: f32,
    /// 1 adds to the value, 2 is for the limit, 4 takes percent of the limit.
    pub flags: u32,
}

/// Type 10: raises the level of a skill (`BsaRunner::RunLevel`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaLevel {
    pub id: i16,
    pub kind: i16,
    pub amount: i16,
    /// Not 0: clears the level instead.
    pub clear: u8,
    pub unk07: u8,
}

/// Type 11: keeps an effect of the shot from following it (`BsaRunner::RunEffectEnd`), as
/// [`crate::bac::BacEffectHold`] does for those of a fighter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaEffectHold {
    pub package_id: i16,
    pub bank: i16,
    /// -1 for all of the package.
    pub effect_id: i16,
    pub frames: i16,
    pub flags: u32,
    pub unk0c: u32,
}

impl BsaEffectHold {
    /// What `Effect::vf09` gets: its flags (1 the place, 2 the rotation) and for how long.
    pub fn hold(&self) -> (u32, i16) {
        if self.flags & 1 == 0 {
            return (0, 0);
        }
        ((self.flags >> 2) & 7, self.frames)
    }
}

/// Type 12: slows other shots of the fighter down (`BsaRunner::RunTime`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaTime {
    pub scale: f32,
    /// Kind and number of the skill whose shots it is for.
    pub category: i32,
    pub id: i32,
    /// 1 and above scale the speed, else the time.
    pub mode: i32,
    pub duration: f32,
}

/// Type 13: lets the fighter reflect shots (`BsaRunner::RunReflect`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaReflect {
    /// 0 starts, 1 stops.
    pub mode: u16,
    pub unk02: u16,
    pub level: f32,
    /// Not 0: reflects supers.
    pub supers: f32,
    /// 1 ultimates, 2 awoken skills, 3 both.
    pub kind: f32,
    pub scale: f32,
    pub value14: f32,
    pub unk18: [f32; 2],
}

/// Type 14: plays an effect on every fighter who stands in a volume
/// (`BsaRunner::RunSpecial`). No damage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaSpecial {
    pub volume: BsaVolume,
    pub bank: i16,
    pub node: i16,
    pub package_id: i32,
    pub effect_id: i32,
    /// From the bone, or a place in the stage (flag 0x10).
    pub offset: [f32; 3],
    /// Angles from the way the fighter faces, or a direction in the stage
    /// (flag 0x20).
    pub direction: [f32; 3],
    /// 1 plays again before it ends, 2 adds the slope of the fighter, 4 only if
    /// a camera shows them, 8 only the player's own, 0x40 never a second one.
    pub flags: u32,
}

/// The items of one section, by type (`BsaSectionHeader::m_sectionType00`).
#[derive(Debug, Clone, PartialEq)]
pub enum BsaItems {
    Condition(Vec<Timed<BsaCondition>>),
    Move(Vec<Timed<BsaMove>>),
    Motion(Vec<Timed<BsaMotion>>),
    Hit(Vec<Timed<BsaHit>>),
    Clash(Vec<Timed<BsaClash>>),
    EffectStart(Vec<Timed<BsaEffectStart>>),
    Sound(Vec<Timed<BsaSound>>),
    Screen(Vec<Timed<BsaScreen>>),
    Hp(Vec<Timed<BsaHp>>),
    Level(Vec<Timed<BsaLevel>>),
    EffectHold(Vec<Timed<BsaEffectHold>>),
    Time(Vec<Timed<BsaTime>>),
    Reflect(Vec<Timed<BsaReflect>>),
    Special(Vec<Timed<BsaSpecial>>),
    /// Type 5, which does nothing (`BsaRunner::RunNothing`), and types that the
    /// game never looks for.
    Ignored {
        type_id: i8,
        count: usize,
    },
}

impl BsaItems {
    pub fn type_id(&self) -> i8 {
        match self {
            Self::Condition(_) => 0,
            Self::Move(_) => 1,
            Self::Motion(_) => 2,
            Self::Hit(_) => 3,
            Self::Clash(_) => 4,
            Self::EffectStart(_) => 6,
            Self::Sound(_) => 7,
            Self::Screen(_) => 8,
            Self::Hp(_) => 9,
            Self::Level(_) => 10,
            Self::EffectHold(_) => 11,
            Self::Time(_) => 12,
            Self::Reflect(_) => 13,
            Self::Special(_) => 14,
            Self::Ignored { type_id, .. } => *type_id,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Self::Condition(v) => v.len(),
            Self::Move(v) => v.len(),
            Self::Motion(v) => v.len(),
            Self::Hit(v) => v.len(),
            Self::Clash(v) => v.len(),
            Self::EffectStart(v) => v.len(),
            Self::Sound(v) => v.len(),
            Self::Screen(v) => v.len(),
            Self::Hp(v) => v.len(),
            Self::Level(v) => v.len(),
            Self::EffectHold(v) => v.len(),
            Self::Time(v) => v.len(),
            Self::Reflect(v) => v.len(),
            Self::Special(v) => v.len(),
            Self::Ignored { count, .. } => *count,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether items run only in the step that reaches their first frame, not
    /// in every step until the last (`isOnce` in `BsaRunner::RunItems`).
    pub fn runs_once(&self) -> bool {
        matches!(self.type_id(), 1 | 5..=8 | 10 | 12 | 13)
    }
}

/// An effect where the shot meets the stage (`BsaStageEffectItem`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaStageEffect {
    pub bank: i16,
    pub package_id: i16,
    /// -1 for none.
    pub effect_id: i16,
    pub unk06: [u8; 0x12],
}

/// A sound where the shot meets the stage (`BsaStageSoundItem`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BsaStageSound {
    pub bank: u16,
    pub unk02: u16,
    /// -1 for none.
    pub cue: i32,
}

/// One entry (`BsaEntryHeader`). A shot plays one at a time.
#[derive(Debug, Clone, PartialEq)]
pub struct BsaEntry {
    pub unk00: u32,
    /// See [`entry_flags`].
    pub flags: u32,
    pub unk14: u16,
    /// Frame at which the entry ends or begins again.
    pub end: i16,
    pub loop_start: i16,
    /// Entry that follows this one, -1 for none, as are the next three: after a
    /// contact with the stage, a hit, and the ground. See [`Self::next_entry`].
    pub next: i16,
    pub next_stage: i16,
    pub next_hit: i16,
    pub next_ground: i16,
    pub offset: [f32; 3],
    pub stage_effects: Vec<BsaStageEffect>,
    pub stage_sounds: Vec<BsaStageSound>,
    /// In file order. The game uses the first section of each type.
    pub sections: Vec<BsaItems>,
}

macro_rules! first_section {
    ($($(#[$doc:meta])* $name:ident: $variant:ident($item:ty);)*) => {$(
        $(#[$doc])*
        pub fn $name(&self) -> &[Timed<$item>] {
            self.sections
                .iter()
                .find_map(|s| match s {
                    BsaItems::$variant(v) => Some(v.as_slice()),
                    _ => None,
                })
                .unwrap_or_default()
        }
    )*};
}

/// `BsaEntryHeader::FindSection`: the items of the first section of a type.
impl BsaEntry {
    first_section! {
        conditions: Condition(BsaCondition);
        moves: Move(BsaMove);
        motions: Motion(BsaMotion);
        hits: Hit(BsaHit);
        clashes: Clash(BsaClash);
        effect_starts: EffectStart(BsaEffectStart);
        sounds: Sound(BsaSound);
        screens: Screen(BsaScreen);
        hps: Hp(BsaHp);
        levels: Level(BsaLevel);
        effect_holds: EffectHold(BsaEffectHold);
        times: Time(BsaTime);
        reflects: Reflect(BsaReflect);
        specials: Special(BsaSpecial);
    }

    /// `BsaRunner::GetNextEntry` without an override: the entry after this one.
    pub fn next_entry(&self, has_hit: bool, met_stage: bool, met_ground: bool) -> Option<usize> {
        let ends = |flag| self.flags & flag != 0;
        [
            (has_hit && ends(entry_flags::END_ON_HIT), self.next_hit),
            (
                met_stage && ends(entry_flags::END_ON_STAGE),
                self.next_stage,
            ),
            (
                met_ground && ends(entry_flags::END_ON_GROUND),
                self.next_ground,
            ),
            (true, self.next),
        ]
        .into_iter()
        .find_map(|(holds, next)| holds.then(|| usize::try_from(next).ok()).flatten())
    }

    /// `BsaEntryHeader::GetStageSound`. As in the game, the number of effects
    /// limits the sounds too.
    pub fn stage_sound(&self, index: usize) -> Option<&BsaStageSound> {
        if index >= self.stage_effects.len() {
            return None;
        }
        self.stage_sounds.get(index)
    }

    fn parse(d: &[u8], o: usize) -> Result<Self> {
        check(d, o, ENTRY_HEADER_SIZE)?;
        let stage_effects = table(
            d,
            o,
            u32_at(d, o + 0x08)?,
            u16_at(d, o + 0x04)? as usize,
            STAGE_EFFECT_SIZE,
            |d, o| {
                Ok(BsaStageEffect {
                    bank: i16_at(d, o)?,
                    package_id: i16_at(d, o + 2)?,
                    effect_id: i16_at(d, o + 4)?,
                    unk06: bytes_at(d, o + 6)?,
                })
            },
        )?;
        let stage_sounds = table(
            d,
            o,
            u32_at(d, o + 0x0C)?,
            u16_at(d, o + 0x06)? as usize,
            STAGE_SOUND_SIZE,
            |d, o| {
                Ok(BsaStageSound {
                    bank: u16_at(d, o)?,
                    unk02: u16_at(d, o + 2)?,
                    cue: i32_at(d, o + 4)?,
                })
            },
        )?;
        let sections = table(
            d,
            o,
            u32_at(d, o + 0x24)?,
            u16_at(d, o + 0x22)? as usize,
            SECTION_HEADER_SIZE,
            parse_section,
        )?;
        Ok(Self {
            unk00: u32_at(d, o)?,
            flags: u32_at(d, o + 0x10)?,
            unk14: u16_at(d, o + 0x14)?,
            end: i16_at(d, o + 0x16)?,
            loop_start: i16_at(d, o + 0x18)?,
            next: i16_at(d, o + 0x1A)?,
            next_stage: i16_at(d, o + 0x1C)?,
            next_hit: i16_at(d, o + 0x1E)?,
            next_ground: i16_at(d, o + 0x20)?,
            offset: f32s_at(d, o + 0x28)?,
            stage_effects,
            stage_sounds,
            sections,
        })
    }
}

/// Parsed `#BSA` file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BsaFile {
    /// By entry id; ids that the file leaves out are `None`.
    pub entries: Vec<Option<BsaEntry>>,
}

impl BsaFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#BSA")?;
        check(d, 0, FILE_HEADER_SIZE)?;
        let count = u16_at(d, 0x12)? as usize;
        let base = u32_at(d, 0x14)?;
        let entries = table(d, 0, base, count, 4, |d, o| match u32_at(d, o)? as usize {
            0 => Ok(None),
            entry => BsaEntry::parse(d, entry).map(Some),
        })?;
        Ok(Self { entries })
    }

    /// Compares the file with the layout: the bytes that two tables claim, and
    /// the bytes other than 0 that none claims. Both are 0 when every size
    /// here is right and nothing in the file is unknown.
    pub fn unexplained_bytes(d: &[u8]) -> Result<(usize, usize)> {
        Self::parse(d)?;
        let mut claims = vec![0u8; d.len()];
        let mut claim = |start: usize, len: usize| {
            for c in &mut claims[start..start + len] {
                *c = c.saturating_add(1);
            }
        };
        claim(0, FILE_HEADER_SIZE);
        let count = u16_at(d, 0x12)? as usize;
        let base = u32_at(d, 0x14)? as usize;
        if base != 0 {
            claim(base, count * 4);
        }
        for i in (0..count).filter(|_| base != 0) {
            let entry = u32_at(d, base + i * 4)? as usize;
            if entry == 0 {
                continue;
            }
            claim(entry, ENTRY_HEADER_SIZE);
            for (offset, count, size) in [
                (0x08, 0x04, STAGE_EFFECT_SIZE),
                (0x0C, 0x06, STAGE_SOUND_SIZE),
                (0x24, 0x22, SECTION_HEADER_SIZE),
            ] {
                let table = u32_at(d, entry + offset)? as usize;
                let count = u16_at(d, entry + count)? as usize;
                if table == 0 {
                    continue;
                }
                claim(entry + table, count * size);
                for k in (0..count).filter(|_| offset == 0x24) {
                    let section = entry + table + k * SECTION_HEADER_SIZE;
                    let items = u16_at(d, section + 0x06)? as usize;
                    if let Some(size) = item_size(u8_at(d, section)? as i8).filter(|_| items > 0) {
                        claim(section + u32_at(d, section + 0x08)? as usize, items * 4);
                        claim(section + u32_at(d, section + 0x0C)? as usize, items * size);
                    }
                }
            }
        }
        let twice = claims.iter().filter(|&&c| c > 1).count();
        let unknown = claims.iter().zip(d).filter(|&(&c, &b)| c == 0 && b != 0);
        Ok((twice, unknown.count()))
    }

    /// `BsaFileHeader::GetEntry`.
    pub fn entry(&self, id: usize) -> Option<&BsaEntry> {
        self.entries.get(id)?.as_ref()
    }
}

fn bytes_at<const N: usize>(d: &[u8], o: usize) -> Result<[u8; N]> {
    Ok(slice_at(d, o, N)?.try_into().unwrap())
}

/// Reads `count` records of `size` bytes, `offset` bytes after `base`. The
/// game reads nothing from a table whose offset is 0.
fn table<T>(
    d: &[u8],
    base: usize,
    offset: u32,
    count: usize,
    size: usize,
    read: impl Fn(&[u8], usize) -> Result<T>,
) -> Result<Vec<T>> {
    if offset == 0 || count == 0 {
        return Ok(Vec::new());
    }
    let start = base.saturating_add(offset as usize);
    check(d, start, count * size)?;
    (0..count).map(|i| read(d, start + i * size)).collect()
}

fn parse_section(d: &[u8], o: usize) -> Result<BsaItems> {
    let type_id = u8_at(d, o)? as i8;
    let count = u16_at(d, o + 0x06)? as usize;
    let (frames_off, items_off) = (u32_at(d, o + 0x08)?, u32_at(d, o + 0x0C)?);
    let Some(size) = item_size(type_id) else {
        return Ok(BsaItems::Ignored { type_id, count });
    };
    if count > 0 && (frames_off == 0 || items_off == 0) {
        return Err(FormatError::Unsupported(
            "BSA section without frames or items",
        ));
    }
    let frames = table(d, o, frames_off, count, 4, |d, o| {
        Ok(BsaFrames {
            first: i16_at(d, o)?,
            last: i16_at(d, o + 2)?,
        })
    })?;

    macro_rules! items {
        ($variant:ident, $read:expr) => {{
            let items = table(d, o, items_off, count, size, $read)?;
            BsaItems::$variant(
                frames
                    .into_iter()
                    .zip(items)
                    .map(|(frames, item)| Timed { frames, item })
                    .collect(),
            )
        }};
    }
    Ok(match type_id {
        0 => items!(Condition, |d, o| Ok(BsaCondition {
            kind: i16_at(d, o)?,
            flags: u16_at(d, o + 2)?,
            next: i16_at(d, o + 4)?,
            frame: i16_at(d, o + 6)?,
            value: f32_at(d, o + 8)?,
            metric: f32_at(d, o + 0x0C)?,
        })),
        1 => items!(Move, |d, o| Ok(BsaMove {
            mode: u8_at(d, o)?,
            node: u8_at(d, o + 1)? as i8,
            flags: u16_at(d, o + 2)?,
            speed: f32_at(d, o + 4)?,
            dir: f32s_at(d, o + 8)?,
            turn_rate: f32s_at(d, o + 0x14)?,
            far_distance: f32_at(d, o + 0x20)?,
            near_distance: f32_at(d, o + 0x24)?,
            max_angle: f32_at(d, o + 0x28)?,
            min_angle: f32_at(d, o + 0x2C)?,
        })),
        2 => items!(Motion, |d, o| Ok(BsaMotion {
            id: i16_at(d, o)?,
            start: i16_at(d, o + 2)?,
            end: i16_at(d, o + 4)?,
            unk06: u16_at(d, o + 6)?,
        })),
        3 => items!(Hit, |d, o| Ok(BsaHit {
            volume: parse_volume(d, o)?,
            hits: u8_at(d, o + 0x30)? as i8,
            attribute: u8_at(d, o + 0x31)? as i8,
            power: i16_at(d, o + 0x32)?,
            target_flags: u8_at(d, o + 0x34)?,
            unk35: bytes_at(d, o + 0x35)?,
            damage: i16_at(d, o + 0x3A)?,
            next_damage: i16_at(d, o + 0x3C)?,
            last_damage: i16_at(d, o + 0x3E)?,
        })),
        4 => items!(Clash, |d, o| Ok(BsaClash {
            volume: parse_volume(d, o)?,
            unk30: u16_at(d, o + 0x30)?,
            power: i16_at(d, o + 0x32)?,
            damage: i16_at(d, o + 0x34)?,
            unk36: u16_at(d, o + 0x36)?,
        })),
        6 => items!(EffectStart, |d, o| Ok(BsaEffectStart {
            bank: i16_at(d, o)?,
            package_id: i16_at(d, o + 2)?,
            effect_id: i16_at(d, o + 4)?,
            node: i16_at(d, o + 6)?,
            flags: u32_at(d, o + 8)?,
            offset: f32s_at(d, o + 0x0C)?,
        })),
        7 => items!(Sound, |d, o| Ok(BsaSound {
            bank: u16_at(d, o)?,
            flags: u16_at(d, o + 2)?,
            cue: i32_at(d, o + 4)?,
        })),
        8 => items!(Screen, |d, o| Ok(BsaScreen {
            id: i16_at(d, o)?,
            node: i16_at(d, o + 2)?,
            unk04: [u32_at(d, o + 4)?, u32_at(d, o + 8)?],
            offset: f32s_at(d, o + 0x0C)?,
        })),
        9 => items!(Hp, |d, o| Ok(BsaHp {
            value: f32_at(d, o)?,
            flags: u32_at(d, o + 4)?,
        })),
        10 => items!(Level, |d, o| Ok(BsaLevel {
            id: i16_at(d, o)?,
            kind: i16_at(d, o + 2)?,
            amount: i16_at(d, o + 4)?,
            clear: u8_at(d, o + 6)?,
            unk07: u8_at(d, o + 7)?,
        })),
        11 => items!(EffectHold, |d, o| Ok(BsaEffectHold {
            package_id: i16_at(d, o)?,
            bank: i16_at(d, o + 2)?,
            effect_id: i16_at(d, o + 4)?,
            frames: i16_at(d, o + 6)?,
            flags: u32_at(d, o + 8)?,
            unk0c: u32_at(d, o + 0x0C)?,
        })),
        12 => items!(Time, |d, o| Ok(BsaTime {
            scale: f32_at(d, o)?,
            category: i32_at(d, o + 4)?,
            id: i32_at(d, o + 8)?,
            mode: i32_at(d, o + 0x0C)?,
            duration: f32_at(d, o + 0x10)?,
        })),
        13 => items!(Reflect, |d, o| Ok(BsaReflect {
            mode: u16_at(d, o)?,
            unk02: u16_at(d, o + 2)?,
            level: f32_at(d, o + 4)?,
            supers: f32_at(d, o + 8)?,
            kind: f32_at(d, o + 0x0C)?,
            scale: f32_at(d, o + 0x10)?,
            value14: f32_at(d, o + 0x14)?,
            unk18: f32s_at(d, o + 0x18)?,
        })),
        _ => items!(Special, |d, o| Ok(BsaSpecial {
            volume: parse_volume(d, o)?,
            bank: i16_at(d, o + 0x30)?,
            node: i16_at(d, o + 0x32)?,
            package_id: i32_at(d, o + 0x34)?,
            effect_id: i32_at(d, o + 0x38)?,
            offset: f32s_at(d, o + 0x3C)?,
            direction: f32s_at(d, o + 0x48)?,
            flags: u32_at(d, o + 0x54)?,
        })),
    })
}

fn parse_volume(d: &[u8], o: usize) -> Result<BsaVolume> {
    let radius = f32_at(d, o + 0x14)?;
    let shape = match i16_at(d, o)? {
        0 => BsaShape::Sphere { radius },
        1 => BsaShape::Capsule {
            radius,
            from: f32s_at(d, o + 0x18)?,
            to: f32s_at(d, o + 0x24)?,
        },
        2 => BsaShape::Box {
            half_size: f32s_at(d, o + 0x14)?,
            angles: f32s_at(d, o + 0x20)?,
        },
        other => BsaShape::Unknown(other),
    };
    Ok(BsaVolume {
        shape,
        unk02: u16_at(d, o + 2)?,
        flags: u32_at(d, o + 4)?,
        offset: f32s_at(d, o + 8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put<const N: usize>(d: &mut [u8], o: usize, bytes: [u8; N]) {
        d[o..o + N].copy_from_slice(&bytes);
    }

    /// One entry with id 1 of 2, holding the given sections: type, items.
    fn file(sections: &[(i8, Vec<Vec<u8>>)]) -> Vec<u8> {
        const ENTRY: usize = 0x20;
        const EFFECTS: usize = ENTRY + ENTRY_HEADER_SIZE;
        const SOUNDS: usize = EFFECTS + STAGE_EFFECT_SIZE;
        const SECTIONS: usize = SOUNDS + 2 * STAGE_SOUND_SIZE;
        let mut d = vec![0u8; SECTIONS + sections.len() * SECTION_HEADER_SIZE];
        put(&mut d, 0, *b"#BSA");
        put(&mut d, 0x12, 2u16.to_le_bytes());
        put(&mut d, 0x14, 0x18u32.to_le_bytes());
        put(&mut d, 0x1C, (ENTRY as u32).to_le_bytes());
        let e = ENTRY;
        put(&mut d, e + 0x04, 1u16.to_le_bytes());
        put(&mut d, e + 0x06, 2u16.to_le_bytes());
        put(&mut d, e + 0x08, ((EFFECTS - e) as u32).to_le_bytes());
        put(&mut d, e + 0x0C, ((SOUNDS - e) as u32).to_le_bytes());
        put(&mut d, e + 0x10, 0x0Eu32.to_le_bytes());
        for (o, v) in [(0x16, 90i16), (0x18, 30), (0x1A, 2), (0x1C, 3), (0x1E, 4)] {
            put(&mut d, e + o, v.to_le_bytes());
        }
        put(&mut d, e + 0x20, (-1i16).to_le_bytes());
        put(&mut d, e + 0x22, (sections.len() as u16).to_le_bytes());
        put(&mut d, e + 0x24, ((SECTIONS - e) as u32).to_le_bytes());
        put(&mut d, e + 0x30, 1.5f32.to_le_bytes());
        put(&mut d, EFFECTS + 4, (-1i16).to_le_bytes());
        put(&mut d, SOUNDS + 4, 11i32.to_le_bytes());
        put(&mut d, SOUNDS + 12, 12i32.to_le_bytes());
        for (i, (type_id, items)) in sections.iter().enumerate() {
            let o = SECTIONS + i * SECTION_HEADER_SIZE;
            d[o] = *type_id as u8;
            put(&mut d, o + 6, (items.len() as u16).to_le_bytes());
            let frames = (d.len() - o) as u32;
            put(&mut d, o + 8, frames.to_le_bytes());
            for k in 0..items.len() as i16 {
                d.extend((k * 10).to_le_bytes());
                d.extend((k * 10 + 5).to_le_bytes());
            }
            let start = (d.len() - o) as u32;
            put(&mut d, o + 0x0C, start.to_le_bytes());
            d.extend(items.concat());
        }
        d
    }

    fn hit(shape: i16, damage: i16) -> Vec<u8> {
        let mut d = vec![0u8; 0x40];
        put(&mut d, 0, shape.to_le_bytes());
        put(&mut d, 4, volume_flags::FROM_START.to_le_bytes());
        for i in 0..9 {
            put(&mut d, 0x0C + i * 4, (i as f32).to_le_bytes());
        }
        d[0x30] = 3;
        d[0x31] = 0xFF;
        put(&mut d, 0x32, 100i16.to_le_bytes());
        put(&mut d, 0x3A, damage.to_le_bytes());
        put(&mut d, 0x3E, (-1i16).to_le_bytes());
        d
    }

    #[test]
    fn parses_an_entry_with_its_tables() {
        let bsa = BsaFile::parse(&file(&[])).unwrap();
        assert_eq!(bsa.entries.len(), 2);
        assert!(bsa.entry(0).is_none() && bsa.entry(2).is_none());
        let e = bsa.entry(1).unwrap();
        assert_eq!((e.end, e.loop_start), (90, 30));
        assert_eq!(e.offset, [0.0, 0.0, 1.5]);
        assert_eq!(e.stage_effects[0].effect_id, -1);
        assert_eq!(e.stage_sounds.len(), 2);
        // The game stops at the number of effects.
        assert_eq!(e.stage_sound(0).unwrap().cue, 11);
        assert!(e.stage_sound(1).is_none());
    }

    #[test]
    fn picks_the_next_entry_as_the_game_does() {
        let mut bsa = BsaFile::parse(&file(&[])).unwrap();
        let e = bsa.entries[1].as_mut().unwrap();
        assert_eq!(e.next_entry(true, true, true), Some(4));
        assert_eq!(e.next_entry(false, true, true), Some(3));
        // No entry for the ground, so the usual one follows.
        assert_eq!(e.next_entry(false, false, true), Some(2));
        e.flags = 0;
        assert_eq!(e.next_entry(true, true, true), Some(2));
        e.next = -1;
        assert_eq!(e.next_entry(true, true, true), None);
    }

    #[test]
    fn parses_items_with_their_frames() {
        let bsa = BsaFile::parse(&file(&[
            (3, vec![hit(0, 7), hit(1, 8), hit(2, 9), hit(5, 10)]),
            (3, vec![hit(0, 99)]),
            (5, vec![vec![0; 4]]),
        ]))
        .unwrap();
        let e = bsa.entry(1).unwrap();
        // Only the first section of a type counts.
        let hits = e.hits();
        assert_eq!(hits.len(), 4);
        assert_eq!((hits[1].frames.first, hits[1].frames.last), (10, 15));
        assert_eq!(hits[3].item.damage, 10);
        let h = hits[1].item;
        assert_eq!((h.hits, h.attribute, h.power), (3, -1, 100));
        assert_eq!((h.next_damage, h.last_damage), (0, -1));
        assert_eq!(h.volume.offset, [0.0, 0.0, 1.0]);
        let shapes: Vec<_> = hits.iter().map(|h| h.item.volume.shape).collect();
        assert_eq!(
            shapes,
            [
                BsaShape::Sphere { radius: 2.0 },
                BsaShape::Capsule {
                    radius: 2.0,
                    from: [3.0, 4.0, 5.0],
                    to: [6.0, 7.0, 8.0],
                },
                BsaShape::Box {
                    half_size: [2.0, 3.0, 4.0],
                    angles: [5.0, 6.0, 7.0],
                },
                BsaShape::Unknown(5),
            ]
        );
        assert!(e.moves().is_empty());
        assert_eq!(
            e.sections[2],
            BsaItems::Ignored {
                type_id: 5,
                count: 1
            }
        );
        assert!(e.sections[2].runs_once() && !e.sections[0].runs_once());
    }

    #[test]
    fn reads_every_type_at_its_size() {
        let sections: Vec<_> = (0..15)
            .filter_map(|t| Some((t, vec![vec![0; item_size(t)?]; 2])))
            .collect();
        let mut d = file(&sections);
        let bsa = BsaFile::parse(&d).unwrap();
        for ((type_id, _), s) in sections.iter().zip(&bsa.entry(1).unwrap().sections) {
            assert_eq!((s.type_id(), s.len()), (*type_id, 2));
        }
        assert_eq!(BsaFile::unexplained_bytes(&d).unwrap(), (0, 0));
        d.extend([0, 1]);
        assert_eq!(BsaFile::unexplained_bytes(&d).unwrap(), (0, 1));
    }

    #[test]
    fn rejects_broken_files_and_accepts_empty_ones() {
        let d = file(&[(3, vec![hit(0, 7)])]);
        assert!(BsaFile::parse(&d[..d.len() - 1]).is_err());
        assert!(BsaFile::parse(&d[..0x17]).is_err());
        assert!(BsaFile::parse(b"#BDM").is_err());
        let mut far = d.clone();
        put(&mut far, 0x1C, u32::MAX.to_le_bytes());
        assert!(BsaFile::parse(&far).is_err());
        let mut empty = d;
        put(&mut empty, 0x12, 0u16.to_le_bytes());
        assert!(BsaFile::parse(&empty).unwrap().entries.is_empty());
    }
}

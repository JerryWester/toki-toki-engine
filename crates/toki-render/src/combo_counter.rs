//! The number of hits in a combo, next to the lock-on cursor, drawn with the
//! game's own art (`HUD.ems`).
//!
//! From the decomp: `HudSub_02::SetCount`, `Update` and `Draw`. The caller,
//! read from `DBXV2.exe` (0x1401bce20), gives it the hits that the locked-on
//! target has taken, and 0 without a target or for an ally.

use glam::Vec2;
use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Ems, Pose, Sprite, sort_sprites};
use toki_sim::BattleWorld;

use crate::hud;
use crate::quest_hud::{self, ClockNodes};

/// From the middle of the lock-on cursor, in pixels of the game's layout.
const OFFSET: Vec2 = Vec2::new(50.0, -50.0);

/// Each hit starts these frames, which end at `HIT_END`.
const HIT_START: f32 = 0.0;
const HIT_END: f32 = 49.0;
/// The first hit that shows starts these for the word, which slides in.
const APPEAR_START: f32 = 50.0;
const APPEAR_END: f32 = 99.0;
const LEAVE_START: f32 = 100.0;
const LEAVE_END: f32 = 110.0;

/// From this many hits on, one picture takes the place of the digits.
const MANY: u32 = 99;

/// More ticks than this since the last picture, and the counter starts afresh.
const LONGEST_GAP: u64 = 120;

/// The sprite trees and textures of the counter.
#[derive(Debug, Clone)]
pub struct ComboCounterArt {
    ems: Ems,
    pub textures: Vec<RgbaImage>,
    word: usize,
    ones: usize,
    tens: usize,
    many: usize,
    /// The clock of quests, which is in the same files.
    clock: Option<ClockNodes>,
}

impl ComboCounterArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 2] = ["data/ui/sprite/HUD.ems", "data/ui/sprite/HUD_en.emb"];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(ems: &[u8], emb: &[u8]) -> Result<Self, String> {
        let ems = Ems::parse(ems).map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[1]);
        let textures = Emb::parse(emb).map_err(failed)?.entries;
        // Some places in the file can be empty.
        let textures = textures.iter().map(|t| match t.data.len() {
            0 => Ok(RgbaImage {
                width: 1,
                height: 1,
                mips: vec![vec![0; 4]],
            }),
            _ => decode_dds(&t.data),
        });
        let textures = textures.collect::<Result<_, _>>().map_err(failed)?;
        Self::new(ems, textures)
    }

    fn new(ems: Ems, textures: Vec<RgbaImage>) -> Result<Self, String> {
        let find = |name: &str| {
            ems.find(name)
                .ok_or_else(|| format!("{}: no node {name}", Self::PATHS[0]))
        };
        Ok(Self {
            word: find("HITS")?,
            ones: find("HITS_1")?,
            tens: find("HITS_10")?,
            many: find("HITS_Z")?,
            clock: ClockNodes::find(&ems),
            ems,
            textures,
        })
    }
}

/// One of the game's sprites.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Part {
    frame: f32,
    is_shown: bool,
    is_running: bool,
}

impl Part {
    fn play(frame: f32) -> Self {
        Self {
            frame,
            is_shown: true,
            is_running: true,
        }
    }

    fn hold(&mut self, frame: f32) {
        (self.frame, self.is_running) = (frame, false);
    }

    fn step(&mut self) {
        if self.is_running {
            self.frame += 1.0;
        }
    }
}

/// The counter. It stays where the cursor was when the target is let go.
pub struct ComboCounter {
    art: ComboCounterArt,
    sizes: Vec<[u32; 2]>,
    tick: u64,
    count: u32,
    /// What the digits show, also while they leave.
    digits: u32,
    word: Part,
    ones: Part,
    tens: Part,
}

impl ComboCounter {
    pub fn new(art: ComboCounterArt) -> Self {
        Self {
            sizes: art.textures.iter().map(|t| [t.width, t.height]).collect(),
            art,
            tick: 0,
            count: 0,
            digits: 0,
            word: Part::default(),
            ones: Part::default(),
            tens: Part::default(),
        }
    }

    /// The battle starts over: the next update shows nothing of the last one.
    pub fn restart(&mut self) {
        // Far from every tick, which update takes for another battle.
        self.tick = u64::MAX;
    }

    /// Brings the counter to the battle as it is now. `player` is the fighter
    /// that this screen belongs to.
    pub fn update(&mut self, world: &BattleWorld, player: usize) {
        // A rollback can step back a little; the counter waits until it caught up.
        let gap = world.tick.abs_diff(self.tick);
        let ticks = if gap > LONGEST_GAP {
            (self.count, self.digits) = (0, 0);
            [self.word, self.ones, self.tens] = Default::default();
            0
        } else {
            world.tick.saturating_sub(self.tick)
        };
        self.tick = world.tick;
        self.set_count(hits(world, player));
        for _ in 0..ticks {
            self.step();
        }
    }

    /// The clock of a quest, if this is one and the art has it.
    pub fn clock(&self, world: &BattleWorld, size: (u32, u32)) -> Option<Vec<Sprite>> {
        let (quest, nodes) = (world.quest.as_ref()?, self.art.clock?);
        let ems = &self.art.ems;
        Some(quest_hud::clock(quest, ems, nodes, &self.sizes, size))
    }

    /// `HudSub_02::SetCount`.
    fn set_count(&mut self, count: u32) {
        let old = std::mem::replace(&mut self.count, count);
        if count == old {
            return;
        }
        if count <= 1 {
            // A single hit does not show.
            let leaves = old > 1;
            let part = |is_shown| Part {
                is_shown,
                is_running: is_shown,
                frame: LEAVE_START,
            };
            self.word = part(leaves);
            self.ones = part(leaves);
            self.tens = part(leaves && (10..MANY).contains(&old));
            return;
        }
        let was_many = old >= MANY;
        self.digits = count;
        self.word = Part::play(if self.word.is_shown && (count < MANY || was_many) {
            HIT_START
        } else {
            APPEAR_START
        });
        self.ones = Part::play(if count >= MANY && !was_many {
            APPEAR_START
        } else {
            HIT_START
        });
        self.tens = if (10..MANY).contains(&count) {
            Part::play(HIT_START)
        } else {
            Part::default()
        };
    }

    /// One tick of `HudSub_02::Update`.
    fn step(&mut self) {
        let mut parts = [&mut self.word, &mut self.ones, &mut self.tens];
        let frame = parts[0].frame;
        if self.count == 0 {
            if frame >= LEAVE_END {
                parts.iter_mut().for_each(|p| **p = Part::default());
            }
        } else if frame >= APPEAR_END {
            parts.iter_mut().for_each(|p| p.hold(APPEAR_END));
        } else if (HIT_END - 1.0..APPEAR_START).contains(&frame) {
            parts.iter_mut().for_each(|p| p.hold(HIT_END));
        }
        parts.iter_mut().for_each(|p| p.step());
    }

    /// The sprites in drawing order, in pixels of a screen of this size.
    /// `cursor` is the middle of the lock-on cursor.
    pub fn sprites(&self, cursor: Vec2, size: (u32, u32)) -> Vec<Sprite> {
        let is_many = self.digits >= MANY;
        let ones = if is_many {
            (self.art.many, None)
        } else {
            (self.art.ones, Some(self.digits % 10))
        };
        let mut all = Vec::new();
        for (part, (node, digit)) in [
            (self.word, (self.art.word, None)),
            (self.ones, ones),
            (self.tens, (self.art.tens, Some(self.digits / 10))),
        ] {
            if !part.is_shown {
                continue;
            }
            // `Sprite::ApplyFrames` draws the frame before the counted one:
            // footage shows the invisible first frame of a hit too.
            let pose = Pose {
                cell_frame: digit.map(|d| d as f32),
                ..Pose::at(part.frame - 1.0)
            };
            self.art.ems.draw(node, &pose, &self.sizes, &mut all);
        }
        let scale = hud::layout_scale(size);
        for corner in all.iter_mut().flat_map(|s| &mut s.corners) {
            *corner = (cursor + (OFFSET + Vec2::from(*corner)) * scale).to_array();
        }
        sort_sprites(&mut all);
        all
    }
}

/// The hits of the combo on the enemy that `player` is locked on to.
fn hits(world: &BattleWorld, player: usize) -> u32 {
    let target = world.lock_target_of(player);
    let target = target.and_then(|i| world.fighters.get(i));
    target
        .filter(|t| t.team != world.fighters[player].team)
        .map_or(0, |t| t.stats.combo_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Art with the four nodes and nothing on them.
    fn empty_art() -> ComboCounterArt {
        let names = ["HITS", "HITS_1", "HITS_10", "HITS_Z"];
        let mut file = vec![0u8; 0x20];
        file[..4].copy_from_slice(b"#EMS");
        file[0xC] = names.len() as u8;
        file[0x14] = 0x20;
        let nodes = 0x20 + names.len() * 4;
        for i in 0..names.len() {
            file.extend(((nodes + i * 0x40) as u32).to_le_bytes());
        }
        for name in names {
            let mut node = [0u8; 0x40];
            node[0x20..][..name.len()].copy_from_slice(name.as_bytes());
            file.extend(node);
        }
        ComboCounterArt::new(Ems::parse(&file).unwrap(), Vec::new()).unwrap()
    }

    struct Battle {
        world: BattleWorld,
        counter: ComboCounter,
    }

    impl Battle {
        fn new() -> Self {
            let mut battle = Self {
                world: BattleWorld::new_training_arena(),
                counter: ComboCounter::new(empty_art()),
            };
            battle.after(1, 0);
            battle
        }

        /// The frames of the word, the ones and the tens that show.
        fn after(&mut self, ticks: u64, hits: u32) -> [Option<f32>; 3] {
            self.world.tick += ticks;
            self.world.fighters[1].stats.combo_count = hits;
            self.counter.update(&self.world, 0);
            let c = &self.counter;
            [c.word, c.ones, c.tens].map(|p| p.is_shown.then_some(p.frame))
        }
    }

    #[test]
    fn it_appears_with_the_second_hit() {
        let mut b = Battle::new();
        assert_eq!(b.after(1, 1), [None; 3]);
        assert_eq!(b.after(1, 2), [Some(51.0), Some(1.0), None]);
        assert_eq!(b.after(90, 2), [Some(99.0), Some(99.0), None]);
        // The word only jumps from now on.
        assert_eq!(b.after(1, 3), [Some(1.0), Some(1.0), None]);
        assert_eq!(b.after(90, 3), [Some(49.0), Some(49.0), None]);
        assert_eq!(b.after(1, 10), [Some(1.0); 3]);
        // The same tick again changes nothing.
        assert_eq!(b.after(0, 10), [Some(1.0); 3]);
    }

    #[test]
    fn it_leaves_with_its_last_number() {
        let mut b = Battle::new();
        b.after(1, 12);
        b.after(60, 12);
        assert_eq!(b.after(1, 0), [Some(101.0); 3]);
        assert_eq!(b.counter.digits, 12);
        assert_eq!(b.after(9, 0), [Some(110.0); 3]);
        assert_eq!(b.after(1, 0), [None; 3]);
        // A new combo comes in like the first.
        assert_eq!(b.after(1, 2), [Some(51.0), Some(1.0), None]);
    }

    #[test]
    fn it_leaves_when_the_target_is_let_go() {
        let mut b = Battle::new();
        b.after(1, 5);
        b.world.fighters[0].lock_on = None;
        assert_eq!(b.after(1, 5), [Some(101.0), Some(101.0), None]);
    }

    #[test]
    fn one_picture_stands_for_99_hits_and_more() {
        let mut b = Battle::new();
        b.after(1, 98);
        assert_eq!(b.after(1, 99), [Some(51.0), Some(51.0), None]);
        assert_eq!(b.after(1, 100), [Some(1.0), Some(1.0), None]);
        assert_eq!(b.after(1, 0), [Some(101.0), Some(101.0), None]);
    }
}

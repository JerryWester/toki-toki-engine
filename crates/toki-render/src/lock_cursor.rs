//! The cursor on the fighter that the player is locked on to, and the arrows
//! between the two, drawn with the game's own art (`CURSOR.ems`).
//!
//! From the decomp: `HudSub_02` (the frames and the fading). Where the parts
//! go is read from `DBXV2.exe`, because the decomp lacks it: 0x1401bce40 calls
//! `HudSub_02`, 0x140365900 projects a point and 0x1401c6710 places an arrow.

use glam::{Mat4, Vec2, Vec3, Vec4};
use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Ems, Pose, Sprite, sort_sprites};
use toki_sim::BattleWorld;

use crate::hud;

/// Once shown, the cursor repeats these frames.
const LOOP_START: f32 = 50.0;
const LOOP_END: f32 = 99.0;
/// The last frame of its disappearing, which starts at `LOOP_END`.
const LAST_FRAME: f32 = 149.0;

/// The alphas count to this.
const MAX_ALPHA: i32 = 255;
const ALPHA_STEP: i32 = 10;
/// The cursor's alpha some time after locking on, unless the target is near.
const FAR_ALPHA: i32 = 96;
/// Up to this distance the cursor gets fainter, until `HIDDEN_DISTANCE`.
const NEAR_DISTANCE: f32 = 15.0;
const HIDDEN_DISTANCE: f32 = 3.0;
const ALPHA_PER_METER: f32 = 8.0;
/// Ticks before the cursor starts to fade: 0.7 seconds.
const FADE_WAIT: i32 = 42;

/// More ticks than this since the last picture, and the cursor starts afresh.
const LONGEST_GAP: u64 = 120;

/// The sprite trees and textures of the cursor.
#[derive(Debug, Clone)]
pub struct LockCursorArt {
    ems: Ems,
    pub textures: Vec<RgbaImage>,
    cursor: usize,
    /// Points from the player to its target.
    to_target: usize,
    /// For each enemy that aims at the player.
    from_enemy: usize,
}

impl LockCursorArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 2] = ["data/ui/sprite/CURSOR.ems", "data/ui/sprite/CURSOR.emb"];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(ems: &[u8], emb: &[u8]) -> Result<Self, String> {
        let ems = Ems::parse(ems).map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[1]);
        let textures = Emb::parse(emb).map_err(failed)?.entries;
        let textures = textures.iter().map(|t| decode_dds(&t.data));
        let textures = textures.collect::<Result<_, _>>().map_err(failed)?;
        Self::new(ems, textures)
    }

    fn new(ems: Ems, textures: Vec<RgbaImage>) -> Result<Self, String> {
        let find = |name: &str| {
            ems.find(name)
                .ok_or_else(|| format!("{}: no node {name}", Self::PATHS[0]))
        };
        Ok(Self {
            cursor: find("csr_lock")?,
            to_target: find("csr_ring_lock")?,
            from_enemy: find("csr_ring_tar")?,
            ems,
            textures,
        })
    }
}

/// An arrow between the player and another fighter.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Arrow {
    node: usize,
    place: Vec2,
    /// Clockwise from up, in radians.
    angle: f32,
}

/// The cursor and the arrows. All places are in pixels of the screen.
pub struct LockCursor {
    art: LockCursorArt,
    sizes: Vec<[u32; 2]>,
    tick: u64,
    target: Option<usize>,
    frame: f32,
    is_shown: bool,
    /// Behind the camera: not drawn, but it goes on.
    is_behind: bool,
    place: Vec2,
    alpha: i32,
    goal: i32,
    wait: i32,
    arrows: Vec<Arrow>,
    arrow_frame: f32,
}

impl LockCursor {
    pub fn new(art: LockCursorArt) -> Self {
        Self {
            sizes: art.textures.iter().map(|t| [t.width, t.height]).collect(),
            art,
            tick: 0,
            target: None,
            frame: 0.0,
            is_shown: false,
            is_behind: false,
            place: Vec2::ZERO,
            alpha: MAX_ALPHA,
            goal: MAX_ALPHA,
            wait: FADE_WAIT,
            arrows: Vec::new(),
            arrow_frame: 0.0,
        }
    }

    /// The battle starts over: the next update shows nothing of the last one.
    pub fn restart(&mut self) {
        // Far from every tick, which update takes for another battle.
        self.tick = u64::MAX;
    }

    /// Brings the cursor to the battle as it is now. `chests` has the place of
    /// each fighter's chest, `player` is the fighter that this screen belongs
    /// to, and `size` is that of the screen.
    pub fn update(
        &mut self,
        world: &BattleWorld,
        player: usize,
        chests: &[Vec3],
        view_proj: Mat4,
        size: (u32, u32),
    ) {
        // A rollback can step back a little; the cursor waits until it caught up.
        let gap = world.tick.abs_diff(self.tick);
        if gap > LONGEST_GAP {
            (self.target, self.is_shown) = (None, false);
        }
        let ticks = if gap > LONGEST_GAP {
            0
        } else {
            world.tick.saturating_sub(self.tick)
        };
        self.tick = world.tick;

        let own = chests.get(player).copied();
        let lock = world.lock_target_of(player);
        let target = lock.and_then(|i| Some((i, *chests.get(i)?)));
        if let Some((index, chest)) = target {
            if self.target != Some(index) {
                self.frame = 0.0;
                (self.alpha, self.wait) = (MAX_ALPHA, FADE_WAIT);
            }
            self.is_shown = true;
            let (place, depth) = project(chest, view_proj, size);
            (self.place, self.is_behind) = (place, depth > 1.0);
            if let Some(own) = own {
                self.goal = goal_alpha(own.distance(chest));
            }
        }
        self.target = target.map(|(index, _)| index);

        for _ in 0..ticks {
            self.step();
        }
        self.arrow_frame += ticks as f32;
        self.arrows.clear();
        let Some(own) = own else { return };
        let mut point_at = |node: usize, chest: Vec3| {
            self.arrows.extend(arrow(node, own, chest, view_proj, size));
        };
        if let Some((_, chest)) = target {
            point_at(self.art.to_target, chest);
        }
        for (i, &chest) in chests.iter().enumerate() {
            let is_enemy = world.fighters[i].team != world.fighters[player].team;
            if is_enemy && world.lock_target_of(i) == Some(player) {
                point_at(self.art.from_enemy, chest);
            }
        }
    }

    /// The middle of the cursor, or where it was last. `None` behind the camera.
    pub fn place(&self) -> Option<Vec2> {
        (!self.is_behind).then_some(self.place)
    }

    /// One tick of `HudSub_02::SetCursor` and `Update`.
    fn step(&mut self) {
        if self.target.is_some() {
            if self.frame >= LOOP_END {
                self.frame = LOOP_START;
            }
        } else if self.frame < LOOP_END {
            self.frame = LOOP_END;
        } else if self.frame > LAST_FRAME {
            self.is_shown = false;
        }
        self.frame += 1.0;

        self.wait -= 1;
        if self.alpha > self.goal {
            if self.wait <= 0 {
                self.alpha = (self.alpha - ALPHA_STEP).max(self.goal);
            }
        } else {
            self.alpha = (self.alpha + ALPHA_STEP).min(self.goal);
        }
    }

    /// The sprites in drawing order, in pixels of a screen of this size.
    pub fn sprites(&self, size: (u32, u32)) -> Vec<Sprite> {
        let mut all = Vec::new();
        let mut draw = |node: usize, pose: Pose, place: Vec2, angle: f32| {
            let start = all.len();
            self.art.ems.draw(node, &pose, &self.sizes, &mut all);
            let turn = Vec2::from_angle(angle) * hud::layout_scale(size);
            for corner in all[start..].iter_mut().flat_map(|s| &mut s.corners) {
                *corner = (place + turn.rotate(Vec2::from(*corner))).to_array();
            }
        };
        if self.is_shown && !self.is_behind && self.alpha > 0 {
            let pose = Pose {
                alpha: self.alpha as f32 / MAX_ALPHA as f32,
                ..Pose::at(self.frame)
            };
            draw(self.art.cursor, pose, self.place, 0.0);
        }
        for arrow in &self.arrows {
            let pose = Pose::at(self.arrow_frame);
            draw(arrow.node, pose, arrow.place, arrow.angle);
        }
        sort_sprites(&mut all);
        all
    }
}

/// How visible the cursor is at this distance to the target (`SetMark`).
fn goal_alpha(distance: f32) -> i32 {
    if distance > NEAR_DISTANCE {
        return FAR_ALPHA;
    }
    ((distance - HIDDEN_DISTANCE) * ALPHA_PER_METER).max(0.0) as i32
}

/// The place of a point on the screen, and its depth. Behind the camera, where
/// the depth is above 1, the game turns the sign of the place (0x140365900).
pub(crate) fn project(point: Vec3, view_proj: Mat4, (width, height): (u32, u32)) -> (Vec2, f32) {
    let p = view_proj.project_point3(point);
    let place = Vec2::new(p.x + 1.0, 1.0 - p.y) / 2.0 * Vec2::new(width as f32, height as f32);
    (if p.z > 1.0 { -place } else { place }, p.z)
}

/// The arrow at the player that points to another fighter.
fn arrow(node: usize, own: Vec3, other: Vec3, view_proj: Mat4, size: (u32, u32)) -> Option<Arrow> {
    let (from, _) = project(own, view_proj, size);
    let (to, _) = project(other, view_proj, size);
    let is_behind = (view_proj * Vec4::from((other, 1.0))).w < 0.0;
    let place = arrow_place(from, to, is_behind, size);
    let way = place - from;
    let is_usable = place.is_finite() && way != Vec2::ZERO;
    is_usable.then(|| Arrow {
        node,
        place,
        angle: way.x.atan2(-way.y),
    })
}

/// Half way to the other fighter, but never beyond half way to the edge of the
/// screen (0x1401c6710).
fn arrow_place(from: Vec2, to: Vec2, is_behind: bool, (width, height): (u32, u32)) -> Vec2 {
    let screen = Vec2::new(width as f32, height as f32);
    let edge = Vec2::splat(hud::layout_scale((width, height)));
    let low = from / 2.0 - edge;
    let high = (from + screen) / 2.0 + edge;
    // Behind the camera the game takes the turned place itself as the way.
    let way = if is_behind { to } else { (to - from) / 2.0 };
    // An edge that the player is beyond does not count.
    let edges = [
        (from.y > 0.0, low.y - from.y, way.y),
        (from.x > 0.0, low.x - from.x, way.x),
        (from.x < screen.x, high.x - from.x, way.x),
        (from.y < screen.y, high.y - from.y, way.y),
    ];
    let share = edges
        .iter()
        .filter(|(counts, _, way)| *counts && *way != 0.0)
        .map(|(_, distance, way)| distance / way)
        .filter(|share| *share >= 0.0)
        .fold(f32::INFINITY, f32::min);
    if share.is_infinite() {
        return from + way;
    }
    from + way * if is_behind { share } else { share.min(1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1280, 720);

    /// Art with the three nodes and nothing on them.
    fn empty_art() -> LockCursorArt {
        let names = ["csr_lock", "csr_ring_lock", "csr_ring_tar"];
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
        LockCursorArt::new(Ems::parse(&file).unwrap(), Vec::new()).unwrap()
    }

    fn view_proj() -> Mat4 {
        let eye = Vec3::new(0.0, 2.0, 12.0);
        let view = glam::camera::lh::view::look_at_mat4(eye, Vec3::Y, Vec3::Y);
        glam::camera::lh::proj::directx::perspective(0.8, 16.0 / 9.0, 0.1, 1000.0) * view
    }

    #[test]
    fn the_cursor_fades_away_close_to_the_target() {
        assert_eq!(goal_alpha(100.0), 96);
        assert_eq!(goal_alpha(15.0), 96);
        assert_eq!(goal_alpha(9.0), 48);
        assert_eq!(goal_alpha(3.0), 0);
        assert_eq!(goal_alpha(0.5), 0);
    }

    #[test]
    fn the_cursor_appears_repeats_and_leaves() {
        let mut world = BattleWorld::new_training_arena();
        let mut cursor = LockCursor::new(empty_art());
        let chests = [Vec3::new(0.0, 1.0, 6.0), Vec3::new(0.0, 1.0, -9.0)];
        let mut after = |ticks, lock| {
            world.tick += ticks;
            world.fighters[0].lock_on = lock;
            cursor.update(&world, 0, &chests, view_proj(), SIZE);
            (cursor.is_shown, cursor.frame, cursor.alpha)
        };
        assert_eq!(after(0, Some(1)), (true, 0.0, 255));
        assert_eq!(after(41, Some(1)), (true, 41.0, 255));
        assert_eq!(after(1, Some(1)), (true, 42.0, 245));
        assert_eq!(after(57, Some(1)), (true, 99.0, 96));
        assert_eq!(after(1, Some(1)), (true, 51.0, 96));
        // The same tick again changes nothing.
        assert_eq!(after(0, Some(1)), (true, 51.0, 96));
        assert_eq!(after(1, None), (true, 100.0, 96));
        assert!(!after(51, None).0);
        assert_eq!(after(1, Some(1)), (true, 1.0, 255));
    }

    #[test]
    fn arrows_lie_half_way_to_the_other_fighter() {
        let place = |from: [f32; 2], to: [f32; 2]| {
            arrow_place(from.into(), to.into(), false, SIZE).to_array()
        };
        assert_eq!(place([400.0, 400.0], [800.0, 200.0]), [600.0, 300.0]);
        // Far off the screen: half way to the edge, and one pixel.
        assert_eq!(place([400.0, 400.0], [9000.0, 400.0]), [841.0, 400.0]);
        assert_eq!(place([400.0, 400.0], [400.0, -9000.0]), [400.0, 199.0]);
    }

    #[test]
    fn arrows_point_to_the_other_fighter() {
        let own = Vec3::new(0.0, 1.0, 0.0);
        let angle = |other: Vec3| arrow(0, own, other, view_proj(), SIZE).unwrap().angle;
        assert!(angle(Vec3::new(0.0, 3.0, 0.0)).abs() < 1e-3);
        // The camera looks along -Z, with the left hand rule.
        let side = angle(Vec3::new(-3.0, 1.0, 0.0));
        assert!((side - std::f32::consts::FRAC_PI_2).abs() < 0.1, "{side}");
    }

    #[test]
    fn a_target_behind_the_camera_has_an_arrow_but_no_cursor() {
        let world = BattleWorld::new_training_arena();
        let mut cursor = LockCursor::new(empty_art());
        let chests = [Vec3::new(0.0, 1.0, 0.0), Vec3::new(2.0, 1.0, 30.0)];
        cursor.update(&world, 0, &chests, view_proj(), SIZE);
        assert!(cursor.is_shown && cursor.is_behind);
        // One for the target, and one because it aims at the player.
        assert_eq!(cursor.arrows.len(), 2);
        for arrow in &cursor.arrows {
            assert!(arrow.place.cmpge(Vec2::ZERO).all());
            assert!(arrow.place.cmple(Vec2::new(1280.0, 720.0)).all());
        }
    }
}

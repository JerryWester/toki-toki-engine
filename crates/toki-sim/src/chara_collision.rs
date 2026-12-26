//! Character-on-character capsule collision (`XG::Game::Battle::PhysChar` /
//! `PhysVarChar`).
//!
//! In the game, each fighter owns a Havok `hknpCharacterRigidBody`
//! (`PhysChar::m_proxy78`) with a compound shape (`m_filter68`):
//! - Part 0 (layer `Chara`, `0x0E`): capsule from the `.bcs` header
//!   (`height` / `radius`, same axis as [`crate::stage_mesh::Body::axis`]).
//!   Collides with stage solids and other `Chara` capsules regardless of team.
//!   Toggled by `PhysChar::SetFirstPart` (`0x140140210`: grabs, Dual Ultimates,
//!   and BAC type `0x0F` functions `0x48` / `0x49`).
//! - Part 1 (layer `FieldOnly`, `0x14`): stage-only hull, so disabling Part 0
//!   lets fighters pass through each other without leaving the stage.
//!
//! Fighters spawn as equal-mass dynamic bodies (`m_value88 = 70.0`,
//! `m_friction = 0.0`), so moving into a stationary fighter pushes them along
//! the contact normal (50/50 split for equal mass) while sliding cleanly off
//! the sides. BAC type `0x0F` function `0x21` (`Mob::ClearRadius` ->
//! `PhysChar::SetRadius(99999.0)`, actually `hknpWorld::setBodyMass`) raises
//! a fighter's mass to `99999.0` while active so immovable actions (items,
//! evasives, Drain Field, etc.) cannot be shoved aside; `Mob::StartAction`
//! restores `70.0`.
//!
//! Everything here uses only `+ - * /` and `sqrt` in fixed slot order so
//! native and WASM builds produce bit-identical results.

use glam::Vec3;

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::Fighter;
use crate::terrain::Terrain;
use crate::{BattleWorld, FIGHTER_HALF_HEIGHT};

/// Default character rigid-body mass (`PhysChar::m_value88`, `PhysCharProxyInfo +0x50`).
pub const DEFAULT_PHYS_MASS: f32 = 70.0;

/// Immovable rigid-body mass set by BAC type `0x0F` function `0x21`
/// (`Mob::ClearRadius`, `Mob.cpp:6358`).
pub const HEAVY_PHYS_MASS: f32 = 99_999.0;

/// Outer Jacobi + stage re-projection passes. An isolated 1v1 overlap resolves
/// on pass 1 and exits early; 12 passes converge tightly even when one fighter
/// is pinned against a stage wall or sandwiched in a multi-fighter pile-up.
const MAX_SOLVER_ITERS: usize = 12;

const EPSILON: f32 = 1e-4;

/// Gap up to which two fighters still count as touching. A guess: in the game Havok says when a
/// contact begins and ends.
const TOUCH_GAP: f32 = 0.01;

/// Length of the push per frame that a contact builds up to (`PhysChar::StartContact`).
const CONTACT_PUSH: f32 = 0.5;

/// Frames after which a contact no longer pushes.
const CONTACT_FRAMES: f32 = 90.0;

/// The soft push between fighters that touch (`Mob +0x1b20` to `+0x1b60`), on top of the bodies
/// being solid.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ContactPush {
    /// The push while touching, set as the contact begins.
    push: Vec3,
    /// The part of it that moves the fighter in this frame.
    step: Vec3,
    /// One bit for each fighter that touches this one.
    touching: u32,
    /// The ones among them that still push.
    pushing: u32,
    frames: f32,
}

impl ContactPush {
    /// `PhysChar::StartContact`: `away` leads from the other fighter to this one.
    fn start(&mut self, other: usize, away: Vec3) {
        self.push = Vec3::new(away.x, 0.0, away.z).normalize_or_zero() * CONTACT_PUSH;
        self.pushing |= 1 << other;
        self.frames = CONTACT_FRAMES;
    }

    fn set_touching(&mut self, other: usize, touches: bool, away: Vec3) {
        let bit = 1 << other;
        if touches && self.touching & bit == 0 {
            self.touching |= bit;
            self.start(other, away);
        } else if !touches {
            self.touching &= !bit;
            self.pushing &= !bit;
        }
    }

    /// `Mob::Func0E04D0`: the way of a frame with the push in it. Moving against the push gets
    /// slower, down to nothing when it is head-on. `held` fighters are not pushed.
    pub(crate) fn step(&mut self, delta: Vec3, held: bool) -> Vec3 {
        self.frames -= 1.0;
        if self.frames < 0.0 {
            self.frames = 0.0;
            self.pushing = 0;
        }
        if held {
            self.step = Vec3::ZERO;
            return delta;
        }
        let push = if self.pushing != 0 {
            self.push
        } else {
            Vec3::ZERO
        };
        self.step = self.step * 0.8 + push * 0.2;
        if self.step.length_squared() < EPSILON * EPSILON {
            self.step = Vec3::ZERO;
            return delta;
        }
        let along = delta.normalize_or_zero().dot(self.step.normalize_or_zero());
        self.step + delta * (1.0 + along.min(0.0))
    }
}

impl Checksum for ContactPush {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            push,
            step,
            touching,
            pushing,
            frames,
        } = self;
        push.checksum(h);
        step.checksum(h);
        touching.checksum(h);
        pushing.checksum(h);
        frames.checksum(h);
    }
}

/// Whether the bodies of two fighters touch.
fn touches(a: &Fighter, b: &Fighter) -> bool {
    if !a.chara_collision || !b.chara_collision {
        return false;
    }
    let to_feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
    let (a_bot, a_top) = a.body.axis(a.position - to_feet);
    let (b_bot, b_top) = b.body.axis(b.position - to_feet);
    let dy = (b_bot.y - a_top.y).max(a_bot.y - b_top.y).max(0.0);
    let reach = a.body.radius + b.body.radius + TOUCH_GAP;
    Vec3::new(b_bot.x - a_bot.x, dy, b_bot.z - a_bot.z).length_squared() < reach * reach
}

/// Pairwise capsule push-out `(push_a, push_b)` for two fighters, or `None` if
/// either has Part 0 disabled or their capsules do not overlap.
fn capsule_separation(
    a: &Fighter,
    b: &Fighter,
    from_a: Vec3,
    from_b: Vec3,
) -> Option<(Vec3, Vec3)> {
    if !a.chara_collision || !b.chara_collision {
        return None;
    }

    let inv_a = if a.phys_mass > 0.0 {
        1.0 / a.phys_mass
    } else {
        0.0
    };
    let inv_b = if b.phys_mass > 0.0 {
        1.0 / b.phys_mass
    } else {
        0.0
    };
    let inv_sum = inv_a + inv_b;
    if inv_sum <= 0.0 {
        return None;
    }
    let w_a = inv_a / inv_sum;
    let w_b = inv_b / inv_sum;

    let to_feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
    let (a_bot, a_top) = a.body.axis(a.position - to_feet);
    let (b_bot, b_top) = b.body.axis(b.position - to_feet);
    let min_dist = a.body.radius + b.body.radius;

    // Both capsules have vertical axes, so the closest vector from A's segment
    // to B's segment decouples cleanly into XZ plus the vertical interval gap.
    let dx = b_bot.x - a_bot.x;
    let dz = b_bot.z - a_bot.z;
    let dy = if a_top.y < b_bot.y {
        b_bot.y - a_top.y
    } else if b_top.y < a_bot.y {
        b_top.y - a_bot.y
    } else {
        0.0
    };
    let diff = Vec3::new(dx, dy, dz);
    let dist_sq = diff.length_squared();
    if dist_sq >= min_dist * min_dist {
        return None;
    }

    let a_air = a.in_air() || a.path.is_some();
    let b_air = b.in_air() || b.path.is_some();

    if !a_air && !b_air {
        // Both on foot: the floor fixes each fighter's Y, so separate sideways
        // until the 3D capsule clearance is restored (same rule as `stage_mesh`).
        let flat = Vec3::new(dx, 0.0, dz);
        let flat_dist = flat.length();
        let wanted = (min_dist * min_dist - dy * dy).max(0.0).sqrt();
        let depth = wanted - flat_dist;
        if depth <= EPSILON {
            return None;
        }
        let dir = if flat_dist > EPSILON {
            flat / flat_dist
        } else {
            fallback_horizontal(from_b - from_a, a.facing, b.facing)
        };
        let sep = dir * depth;
        return Some((-sep * w_a, sep * w_b));
    }

    let dist = dist_sq.sqrt();
    let depth = min_dist - dist;
    if depth <= EPSILON {
        return None;
    }
    let normal = if dist > EPSILON {
        diff / dist
    } else {
        let prev = from_b - from_a;
        if a_air && b_air && prev.length_squared() > EPSILON * EPSILON {
            prev / prev.length()
        } else {
            fallback_horizontal(prev, a.facing, b.facing)
        }
    };

    let mut push_a = -normal * (depth * w_a);
    let mut push_b = normal * (depth * w_b);

    // A grounded fighter's Y is pinned by the floor in `Fighter::constrain`;
    // transfer its vertical share to the airborne fighter so hovering onto a
    // standing fighter's head resolves cleanly in one pass.
    if !a_air && push_a.y != 0.0 {
        push_b.y -= push_a.y;
        push_a.y = 0.0;
    } else if !b_air && push_b.y != 0.0 {
        push_a.y -= push_b.y;
        push_b.y = 0.0;
    }

    Some((push_a, push_b))
}

/// Deterministic horizontal fallback direction when two capsule axes coincide.
fn fallback_horizontal(prev_diff: Vec3, facing_a: Vec3, facing_b: Vec3) -> Vec3 {
    let flat_prev = Vec3::new(prev_diff.x, 0.0, prev_diff.z);
    if flat_prev.length_squared() > EPSILON * EPSILON {
        return flat_prev / flat_prev.length();
    }
    let face_diff = Vec3::new(facing_a.x - facing_b.x, 0.0, facing_a.z - facing_b.z);
    if face_diff.length_squared() > EPSILON * EPSILON {
        return face_diff / face_diff.length();
    }
    Vec3::X
}

impl BattleWorld {
    /// Separates overlapping fighter capsules (team-agnostic, matching `#FMP`
    /// layer `Chara`) and re-projects any displaced fighter against the stage.
    pub(crate) fn resolve_chara_collisions(&mut self, from_positions: &[Vec3], terrain: &Terrain) {
        let n = self.fighters.len();
        if n < 2 {
            return;
        }
        for i in 0..n {
            for j in (i + 1)..n {
                let touch = touches(&self.fighters[i], &self.fighters[j]);
                let away = self.fighters[j].position - self.fighters[i].position;
                self.fighters[i].contact.set_touching(j, touch, -away);
                self.fighters[j].contact.set_touching(i, touch, away);
            }
        }
        let mut deltas = vec![Vec3::ZERO; n];
        let mut counts = vec![0u32; n];
        for _ in 0..MAX_SOLVER_ITERS {
            deltas.fill(Vec3::ZERO);
            counts.fill(0);
            let mut any_overlap = false;
            for i in 0..n {
                for j in (i + 1)..n {
                    if let Some((pa, pb)) = capsule_separation(
                        &self.fighters[i],
                        &self.fighters[j],
                        from_positions[i],
                        from_positions[j],
                    ) {
                        deltas[i] += pa;
                        deltas[j] += pb;
                        counts[i] += 1;
                        counts[j] += 1;
                        any_overlap = true;
                    }
                }
            }
            if !any_overlap {
                break;
            }
            for i in 0..n {
                if counts[i] == 0 {
                    continue;
                }
                let push = if counts[i] > 1 {
                    deltas[i] / counts[i] as f32
                } else {
                    deltas[i]
                };
                if push.length_squared() <= EPSILON * EPSILON {
                    continue;
                }
                let before = self.fighters[i].position;
                self.fighters[i].position = before + push;
                self.fighters[i].constrain(before, terrain, self.arena_radius, self.ceiling);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::bac::{
        BacAnimation, BacEntry, BacFile, BacFunction, BacItemHeader, BacTypeItems,
    };

    use super::*;
    use crate::fighter::Team;
    use crate::mob_action::{BacSet, slot};
    use crate::rollback::SyncTest;
    use crate::scenario::demo_bac_set;
    use crate::stage_mesh::{StageMesh, tests::quad};
    use crate::{PlayerInput, pad_buttons};

    fn bac_with_functions(actions: &[(usize, Vec<BacFunction>)]) -> Arc<BacSet> {
        let mut entries: Vec<BacEntry> = (0..64)
            .map(|i| BacEntry {
                index: i,
                flags: 0,
                unk06: 0,
                types: vec![BacTypeItems::Animation(vec![BacAnimation {
                    hdr: BacItemHeader {
                        start_time: 0,
                        duration: 40,
                        unk04: 0,
                        cond_flags: 0,
                    },
                    ean_type: 5,
                    ean_index: 0,
                    flags: 0,
                    frame_start: 0,
                    frame_end: 40,
                    frame_loop: -1,
                    unk16: 0,
                    speed: 1.0,
                    blend_weight: 1.0,
                    blend_time: 0.0,
                }])],
            })
            .collect();
        for (id, funcs) in actions {
            entries[*id]
                .types
                .push(BacTypeItems::Function(funcs.clone()));
        }
        let mut set = demo_bac_set();
        set.slots[slot::CHARA] = Some(BacFile {
            header_floats: [0.0; 12],
            entries,
        });
        Arc::new(set)
    }

    fn func_item(start: i16, duration: i16, func_type: u16) -> BacFunction {
        BacFunction {
            hdr: BacItemHeader {
                start_time: start,
                duration,
                unk04: 0,
                cond_flags: 0,
            },
            func_type,
            unk0a: 0,
            params: [0.0; 5],
        }
    }

    fn two_fighters(pos_a: Vec3, pos_b: Vec3, airborne: bool) -> BattleWorld {
        let mut w = BattleWorld::new_training_arena();
        w.fighters[0].position = pos_a;
        w.fighters[0].facing = Vec3::X;
        w.fighters[0].airborne = airborne;
        w.fighters[1].position = pos_b;
        w.fighters[1].facing = Vec3::NEG_X;
        w.fighters[1].airborne = airborne;
        w
    }

    #[test]
    fn equal_mass_push_splits_50_50() {
        for airborne in [false, true] {
            let y = if airborne { 5.0 } else { FIGHTER_HALF_HEIGHT };
            let mut w = two_fighters(Vec3::new(0.0, y, 0.0), Vec3::new(1.3, y, 0.0), airborne);
            let from = [w.fighters[0].position, w.fighters[1].position];
            // Goku moves +0.4 into stationary Vegeta (min_dist = 1.3).
            w.fighters[0].position.x += 0.4;
            let terrain = Arc::clone(&w.terrain);
            w.resolve_chara_collisions(&from, &terrain);

            assert!(
                (w.fighters[0].position.x - 0.2).abs() < 1e-4,
                "goku: {}",
                w.fighters[0].position
            );
            assert!(
                (w.fighters[1].position.x - 1.5).abs() < 1e-4,
                "vegeta: {}",
                w.fighters[1].position
            );
            assert!((w.fighters[0].position.y - y).abs() < 1e-4);
            assert!((w.fighters[1].position.y - y).abs() < 1e-4);
        }
    }

    #[test]
    fn touching_fighters_drift_apart() {
        let y = FIGHTER_HALF_HEIGHT;
        let mut w = two_fighters(Vec3::new(0.0, y, 0.0), Vec3::new(1.3, y, 0.0), false);
        let mut last = 0.0;
        for tick in 0..40 {
            w.step(&[PlayerInput::default(); 2]);
            let gap = w.fighters[1].position.x - w.fighters[0].position.x;
            assert!(gap >= last - 1e-4, "tick {tick}: {gap} after {last}");
            last = gap;
        }
        // One frame of contact: 0.1 m, then four fifths of that and so on.
        assert!((last - 2.3).abs() < 0.02, "{last}");
        assert_eq!(w.fighters[0].contact.step, Vec3::ZERO);
    }

    #[test]
    fn the_push_slows_movement_against_it() {
        let mut contact = ContactPush::default();
        contact.set_touching(1, true, Vec3::NEG_X);
        // Head-on: only the push is left. Sideways: both. Along: both.
        let mut c = contact;
        assert!((c.step(Vec3::X * 0.3, false) - Vec3::X * -0.1).length() < 1e-6);
        let mut c = contact;
        assert!((c.step(Vec3::Z * 0.3, false) - Vec3::new(-0.1, 0.0, 0.3)).length() < 1e-6);
        let mut c = contact;
        assert!((c.step(Vec3::X * -0.3, false) - Vec3::X * -0.4).length() < 1e-6);
        let mut c = contact;
        assert_eq!(c.step(Vec3::X, true), Vec3::X);
        // Contacts stop pushing after a while even if the fighters stay together.
        for _ in 0..90 {
            contact.step(Vec3::ZERO, false);
        }
        assert!((contact.step - Vec3::X * -0.5).length() < 1e-3);
        for _ in 0..60 {
            contact.step(Vec3::ZERO, false);
        }
        assert_eq!(contact.step, Vec3::ZERO);
    }

    #[test]
    fn glancing_contact_slides_around_side() {
        let mut w = two_fighters(Vec3::new(0.0, 4.0, 0.0), Vec3::new(1.0, 4.0, 0.6), true);
        let from = [w.fighters[0].position, w.fighters[1].position];
        let terrain = Arc::clone(&w.terrain);
        w.resolve_chara_collisions(&from, &terrain);

        let diff = w.fighters[1].position - w.fighters[0].position;
        assert!(
            (diff.length() - 1.3).abs() < 1e-3,
            "separated to r_a+r_b: {diff}"
        );
        assert!(
            w.fighters[0].position.z < 0.0,
            "slides off to -Z: {}",
            w.fighters[0].position
        );
        assert!(
            w.fighters[1].position.z > 0.6,
            "pushed toward +Z: {}",
            w.fighters[1].position
        );
    }

    #[test]
    fn airborne_above_grounded_does_not_sink_into_floor() {
        let mut w = two_fighters(
            Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 0.0),
            Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 1.1, 0.0),
            false,
        );
        w.fighters[1].airborne = true;
        let from = [w.fighters[0].position, w.fighters[1].position];
        let terrain = Arc::clone(&w.terrain);
        w.resolve_chara_collisions(&from, &terrain);

        // Grounded fighter stays at floor height; airborne fighter sits on top of the capsule.
        assert!((w.fighters[0].position.y - FIGHTER_HALF_HEIGHT).abs() < 1e-4);
        let to_feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
        let (_, a_top) = w.fighters[0].body.axis(w.fighters[0].position - to_feet);
        let (b_bot, _) = w.fighters[1].body.axis(w.fighters[1].position - to_feet);
        assert!(
            b_bot.y - a_top.y >= 1.3 - 1e-3,
            "airborne capsule cleared grounded head: a_top={} b_bot={}",
            a_top.y,
            b_bot.y
        );
    }

    #[test]
    fn heavy_mass_func_0x21_resists_push_and_resets() {
        let bac = bac_with_functions(&[(10, vec![func_item(0, 5, 0x21)]), (11, vec![])]);
        let mut w = two_fighters(Vec3::new(0.0, 5.0, 0.0), Vec3::new(1.3, 5.0, 0.0), true);
        w.fighters[1].set_bac(Arc::clone(&bac));
        w.fighters[1].enter_skill(10, &Default::default());

        // Tick 1: func 0x21 enters -> Vegeta becomes 99999 kg.
        w.step(&[PlayerInput::default(); 2]);
        assert_eq!(w.fighters[1].phys_mass, HEAVY_PHYS_MASS);

        // Goku pushes +0.4 into heavy Vegeta: Vegeta barely budges, Goku takes ~99.93%.
        let from = [w.fighters[0].position, w.fighters[1].position];
        w.fighters[0].position.x += 0.4;
        let terrain = Arc::clone(&w.terrain);
        w.resolve_chara_collisions(&from, &terrain);
        assert!(
            (w.fighters[1].position.x - 1.3).abs() < 0.001,
            "heavy Vegeta stays planted: {}",
            w.fighters[1].position
        );
        assert!(
            w.fighters[0].position.x < 0.002,
            "Goku takes pushback: {}",
            w.fighters[0].position
        );

        // Starting a new action restores default mass (Mob::StartAction).
        w.fighters[1].enter_skill(11, &Default::default());
        assert_eq!(w.fighters[1].phys_mass, DEFAULT_PHYS_MASS);

        // Re-enter 0x21 and let its 5-frame window exit naturally.
        w.fighters[1].enter_skill(10, &Default::default());
        for _ in 0..7 {
            w.step(&[PlayerInput::default(); 2]);
        }
        assert_eq!(w.fighters[1].phys_mass, DEFAULT_PHYS_MASS);
    }

    #[test]
    fn func_0x49_and_0x48_toggle_chara_collision_while_keeping_stage_walls() {
        let bac = bac_with_functions(&[
            (10, vec![func_item(0, 1, 0x49)]),
            (11, vec![func_item(0, 1, 0x48)]),
        ]);
        let ground = quad(Vec3::new(-20.0, 0.0, -20.0), Vec3::Z * 40.0, Vec3::X * 40.0);
        let wall = quad(Vec3::new(3.0, 0.0, -20.0), Vec3::Y * 10.0, Vec3::Z * 40.0);
        let mesh = StageMesh::new(ground.into_iter().chain(wall)).unwrap();
        let mut w = two_fighters(
            Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 0.0),
            Vec3::new(1.5, FIGHTER_HALF_HEIGHT, 0.0),
            false,
        );
        w.terrain = Arc::new(Terrain::Mesh(mesh));
        w.fighters[0].set_bac(Arc::clone(&bac));

        // 0x49 disables Part 0 (Chara).
        w.fighters[0].enter_skill(10, &Default::default());
        w.step(&[PlayerInput::default(); 2]);
        assert!(!w.fighters[0].chara_collision);

        // Goku can overlap Vegeta freely while Part 0 is off...
        let from = [w.fighters[0].position, w.fighters[1].position];
        w.fighters[0].position.x = 1.5;
        let terrain = Arc::clone(&w.terrain);
        w.resolve_chara_collisions(&from, &terrain);
        assert!((w.fighters[0].position.x - 1.5).abs() < 1e-4);
        assert!((w.fighters[1].position.x - 1.5).abs() < 1e-4);

        // ...but Part 1 (FieldOnly) stage wall still stops Goku at x = 3.0 - 0.65.
        let before = w.fighters[0].position;
        w.fighters[0].position.x = 5.0;
        w.fighters[0].constrain(before, &terrain, w.arena_radius, w.ceiling);
        assert!((w.fighters[0].position.x - 2.35).abs() < 0.01);

        // 1-frame 0x48 impulse turns Part 0 back on and keeps it on.
        w.fighters[0].enter_skill(11, &Default::default());
        w.step(&[PlayerInput::default(); 2]);
        assert!(w.fighters[0].chara_collision);
        w.step(&[PlayerInput::default(); 2]);
        assert!(w.fighters[0].chara_collision);
    }

    #[test]
    fn same_team_fighters_still_collide() {
        let mut w = two_fighters(
            Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 0.0),
            Vec3::new(0.9, FIGHTER_HALF_HEIGHT, 0.0),
            false,
        );
        w.fighters[1].team = Team::Alpha;
        let from = [w.fighters[0].position, w.fighters[1].position];
        let terrain = Arc::clone(&w.terrain);
        w.resolve_chara_collisions(&from, &terrain);

        let dist = (w.fighters[1].position.x - w.fighters[0].position.x).abs();
        assert!((dist - 1.3).abs() < 1e-3, "dist={dist}");
    }

    #[test]
    fn pushing_into_stage_wall_neither_escapes_nor_overlaps() {
        let ground = quad(Vec3::new(-20.0, 0.0, -20.0), Vec3::Z * 40.0, Vec3::X * 40.0);
        let wall = quad(Vec3::new(5.0, 0.0, -20.0), Vec3::Y * 10.0, Vec3::Z * 40.0);
        let mesh = StageMesh::new(ground.into_iter().chain(wall)).unwrap();
        let mut w = two_fighters(
            Vec3::new(3.05, FIGHTER_HALF_HEIGHT, 0.0),
            Vec3::new(4.35, FIGHTER_HALF_HEIGHT, 0.0),
            false,
        );
        w.terrain = Arc::new(Terrain::Mesh(mesh));
        let terrain = Arc::clone(&w.terrain);

        for _ in 0..10 {
            let from = [w.fighters[0].position, w.fighters[1].position];
            w.fighters[0].position.x += 0.35;
            w.fighters[0].constrain(from[0], &terrain, w.arena_radius, w.ceiling);
            w.resolve_chara_collisions(&from, &terrain);
        }

        assert!(
            w.fighters[1].position.x <= 4.36,
            "Vegeta stayed inside wall: {}",
            w.fighters[1].position
        );
        let gap = w.fighters[1].position.x - w.fighters[0].position.x;
        assert!(
            gap >= 1.29,
            "Goku did not phase into pinned Vegeta: gap={gap}"
        );
    }

    #[test]
    fn three_fighter_pileup_is_symmetric_and_coincident_separates() {
        let mut w = BattleWorld::new_training_arena();
        let third = Fighter::new(2, "Piccolo", Team::Alpha, Vec3::new(0.5, 4.0, 0.0));
        w.fighters[0].position = Vec3::new(-0.5, 4.0, 0.0);
        w.fighters[1].position = Vec3::new(0.0, 4.0, 0.0);
        w.fighters.push(third);
        for f in &mut w.fighters {
            f.airborne = true;
        }
        let from: Vec<Vec3> = w.fighters.iter().map(|f| f.position).collect();
        let terrain = Arc::clone(&w.terrain);
        w.resolve_chara_collisions(&from, &terrain);

        assert!(
            w.fighters[1].position.x.abs() < 1e-4,
            "middle fighter stays centered: {}",
            w.fighters[1].position
        );
        assert!(
            (w.fighters[0].position.x + w.fighters[2].position.x).abs() < 1e-4,
            "outer fighters separate symmetrically: {} vs {}",
            w.fighters[0].position,
            w.fighters[2].position
        );

        // Coincident spawn separates deterministically without NaN.
        let mut stacked = two_fighters(Vec3::new(2.0, 3.0, 2.0), Vec3::new(2.0, 3.0, 2.0), true);
        let from = [stacked.fighters[0].position, stacked.fighters[1].position];
        let terrain = Arc::clone(&stacked.terrain);
        stacked.resolve_chara_collisions(&from, &terrain);
        let sep = stacked.fighters[1]
            .position
            .distance(stacked.fighters[0].position);
        assert!(sep.is_finite() && (sep - 1.3).abs() < 1e-3, "sep={sep}");
    }

    #[test]
    fn sync_test_passes_under_character_collisions() {
        let mut w = two_fighters(
            Vec3::new(-1.0, FIGHTER_HALF_HEIGHT, 0.0),
            Vec3::new(1.0, FIGHTER_HALF_HEIGHT, 0.0),
            false,
        );
        let mut sync = SyncTest::new(w.clone(), 8);
        let toward_p2 = PlayerInput {
            stick_y: 127,
            buttons: pad_buttons::LT,
            ..Default::default()
        };
        let toward_p1 = PlayerInput {
            stick_y: -127,
            buttons: pad_buttons::LT,
            ..Default::default()
        };
        for _ in 0..120 {
            sync.advance(&[toward_p2, toward_p1])
                .expect("character collisions must roll back identically");
            w.step(&[toward_p2, toward_p1]);
        }
        assert_eq!(sync.state().fighters[0].position, w.fighters[0].position);
        assert_eq!(sync.state().fighters[1].position, w.fighters[1].position);
    }
}

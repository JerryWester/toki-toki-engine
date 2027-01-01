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
//! Havok keeps moving bodies from entering each other, but an overlap that is there at the
//! start of a step is only taken back by a share ([`OVERLAP_RECOVERY`]). A fighter on a homing
//! path is not moved but placed (`Mob::Teleport` -> `PhysChar::SetPos`), so it does get into
//! its target, and is shoved out of it over the next few steps.
//!
//! Everything here uses only `+ - * /` and `sqrt` in fixed slot order so
//! native and WASM builds produce bit-identical results.

use glam::Vec3;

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

/// The share of an overlap that one step takes back (`hknpWorldCinfo` solver tau, set by the
/// solver type 5 that the game picks at `0x1403036bf`).
const OVERLAP_RECOVERY: f32 = 0.6;

const EPSILON: f32 = 1e-4;
/// Two axes this close to each other count as one: what is left is rounding, and says nothing
/// about the way from one to the other.
const SAME_SPOT: f32 = 0.02;

/// The way from the axis of `a`'s capsule to that of `b`, with each at the position given.
fn axis_gap(a: &Fighter, b: &Fighter, at_a: Vec3, at_b: Vec3) -> Vec3 {
    let to_feet = Vec3::Y * FIGHTER_HALF_HEIGHT;
    let (a_bot, a_top) = a.body.axis(at_a - to_feet);
    let (b_bot, b_top) = b.body.axis(at_b - to_feet);
    // Both axes are vertical, so the closest points decouple into the level part and the gap
    // between the two heights.
    let dy = if a_top.y < b_bot.y {
        b_bot.y - a_top.y
    } else if b_top.y < a_bot.y {
        b_top.y - a_bot.y
    } else {
        0.0
    };
    Vec3::new(b_bot.x - a_bot.x, dy, b_bot.z - a_bot.z)
}

/// How far apart the axes of two capsules have to be after a step that began at `from_a` and
/// `from_b`. Movement never takes one into the other, but an overlap that is already there,
/// because a path or a warp put one of them inside the other, only goes away bit by bit.
fn wanted_distance(a: &Fighter, b: &Fighter, from_a: Vec3, from_b: Vec3) -> f32 {
    let clear = a.body.radius + b.body.radius;
    let overlap = (clear - axis_gap(a, b, from_a, from_b).length()).max(0.0);
    clear - overlap * (1.0 - OVERLAP_RECOVERY)
}

/// The way from `a` to `b` where the two met, if this step took one past the other's middle.
/// Havok stops a body where it meets the other, so however fast a rush is, it does not come out
/// on the far side.
fn passed_through(a: &Fighter, b: &Fighter, from_a: Vec3, from_b: Vec3) -> Option<Vec3> {
    const SAMPLES: usize = 16;
    let clear = a.body.radius + b.body.radius;
    let (move_a, move_b) = (a.position - from_a, b.position - from_b);
    // It takes at least their clearance to get from one side to the other.
    if (move_b - move_a).length_squared() <= clear * clear {
        return None;
    }
    let met = (0..SAMPLES).find_map(|i| {
        let share = i as f32 / SAMPLES as f32;
        let gap = axis_gap(a, b, from_a + move_a * share, from_b + move_b * share);
        (gap.length_squared() <= clear * clear).then_some(gap)
    })?;
    let distance = met.length();
    if distance <= EPSILON || axis_gap(a, b, a.position, b.position).dot(met) >= 0.0 {
        return None;
    }
    Some(met / distance)
}

/// Pairwise capsule push-out `(push_a, push_b)` for two fighters, or `None` if
/// either has Part 0 disabled or their capsules do not overlap.
///
/// `came` is the way from `a` to `b` before the step. It decides where they go when a path ends
/// in the very middle of its target: the attacker stays on the side that it came from.
fn capsule_separation(
    a: &Fighter,
    b: &Fighter,
    from_a: Vec3,
    from_b: Vec3,
    came: Vec3,
) -> Option<(Vec3, Vec3)> {
    if !a.chara_collision || !b.chara_collision || a.is_away() || b.is_away() {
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

    let min_dist = wanted_distance(a, b, from_a, from_b);
    let mut diff = axis_gap(a, b, a.position, b.position);
    if diff.length_squared() < SAME_SPOT * SAME_SPOT {
        diff = Vec3::ZERO;
    }
    if let Some(normal) = passed_through(a, b, from_a, from_b) {
        let sep = normal * (min_dist - normal.dot(diff));
        return Some((-sep * w_a, sep * w_b));
    }
    let Vec3 {
        x: dx,
        y: dy,
        z: dz,
    } = diff;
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
            fallback_horizontal(came, a.facing, b.facing)
        };
        let sep = dir * depth;
        return Some((-sep * w_a, sep * w_b));
    }

    // Havok finds where two bodies touch at the start of a step, and keeps to that direction for
    // all of it. So a rush that comes in a little too high does not climb over its target.
    let met = axis_gap(a, b, from_a, from_b);
    let dist = dist_sq.sqrt();
    if min_dist - dist <= EPSILON {
        return None;
    }
    let normal = if met.length_squared() > SAME_SPOT * SAME_SPOT {
        met / met.length()
    } else if dist > EPSILON {
        diff / dist
    } else {
        // Both axes are vertical, so the shortest way out is a level one.
        fallback_horizontal(came, a.facing, b.facing)
    };

    let depth = min_dist - normal.dot(diff);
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
    ///
    /// `from_positions` are where the fighters began to move. One that was placed this tick
    /// ([`Fighter::placed`]) did not move there, so nothing stopped it on the way.
    pub(crate) fn resolve_chara_collisions(&mut self, from_positions: &[Vec3], terrain: &Terrain) {
        let n = self.fighters.len();
        // In a scene both stand on one spot, and their poses take them apart.
        if n < 2 || self.is_in_scene() {
            return;
        }
        let placed: Vec<bool> = self.fighters.iter().map(|f| f.placed).collect();
        let placed_at: Vec<Vec3> = self.fighters.iter().map(|f| f.position).collect();
        let mut deltas = vec![Vec3::ZERO; n];
        let mut counts = vec![0u32; n];
        for _ in 0..MAX_SOLVER_ITERS {
            deltas.fill(Vec3::ZERO);
            counts.fill(0);
            let mut any_overlap = false;
            for i in 0..n {
                for j in (i + 1)..n {
                    // Where one was placed says how the two meet, not the way there.
                    let starts = if placed[i] || placed[j] {
                        &placed_at
                    } else {
                        from_positions
                    };
                    if let Some((pa, pb)) = capsule_separation(
                        &self.fighters[i],
                        &self.fighters[j],
                        starts[i],
                        starts[j],
                        from_positions[j] - from_positions[i],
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

    /// Lets the fighters stand where they are until they are clear of each other.
    fn settle(w: &mut BattleWorld) {
        let terrain = Arc::clone(&w.terrain);
        for _ in 0..12 {
            let from: Vec<Vec3> = w.fighters.iter().map(|f| f.position).collect();
            w.resolve_chara_collisions(&from, &terrain);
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
    fn glancing_contact_slides_around_side() {
        let mut w = two_fighters(Vec3::new(0.0, 4.0, 0.0), Vec3::new(1.0, 4.0, 0.6), true);
        settle(&mut w);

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
    fn a_fighter_put_inside_another_is_pushed_out_bit_by_bit() {
        let mut w = two_fighters(Vec3::Y * 4.0, Vec3::new(2.0, 4.0, 0.0), true);
        let from = [w.fighters[0].position, w.fighters[1].position];
        let terrain = Arc::clone(&w.terrain);
        w.fighters[0].position.x = 1.7;
        w.fighters[0].placed = true;
        w.resolve_chara_collisions(&from, &terrain);
        // An overlap of 1.0, of which 0.6 goes in the first step.
        let gap = w.fighters[1].position.x - w.fighters[0].position.x;
        assert!((gap - 0.9).abs() < 1e-3, "gap={gap}");
        w.fighters[0].placed = false;
        settle(&mut w);
        let gap = w.fighters[1].position.x - w.fighters[0].position.x;
        assert!((gap - 1.3).abs() < 1e-3, "gap={gap}");
    }

    #[test]
    fn a_rush_does_not_come_out_on_the_far_side() {
        for airborne in [false, true] {
            let y = if airborne { 4.0 } else { FIGHTER_HALF_HEIGHT };
            let mut w = two_fighters(Vec3::Y * y, Vec3::new(1.5, y, 0.1), airborne);
            let from = [w.fighters[0].position, w.fighters[1].position];
            let terrain = Arc::clone(&w.terrain);
            w.fighters[0].position.x = 4.0;
            w.resolve_chara_collisions(&from, &terrain);
            let way = w.fighters[1].position - w.fighters[0].position;
            assert!(way.x > 1.2 && way.length() > 1.3 - 1e-3, "{way}");
        }
    }

    #[test]
    fn a_path_into_the_middle_of_the_target_ends_on_the_near_side() {
        let mut w = two_fighters(Vec3::new(3.0, 5.0, 0.0), Vec3::new(3.0, 5.0, 0.001), true);
        w.fighters[0].placed = true;
        let from = [Vec3::new(1.0, 5.0, 0.0), Vec3::new(2.6, 5.0, 0.0)];
        let terrain = Arc::clone(&w.terrain);
        w.resolve_chara_collisions(&from, &terrain);
        let way = w.fighters[1].position - w.fighters[0].position;
        assert!(way.x > 0.7, "{way}");
    }

    #[test]
    fn airborne_above_grounded_does_not_sink_into_floor() {
        let mut w = two_fighters(
            Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 0.0),
            Vec3::new(0.0, FIGHTER_HALF_HEIGHT + 1.1, 0.0),
            false,
        );
        w.fighters[1].airborne = true;
        settle(&mut w);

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
    fn a_rush_that_comes_in_a_little_high_does_not_climb_over_its_target() {
        // Nail's 320 and 340 against Goku, high in the air.
        let feet = |y: f32, z: f32| Vec3::new(0.0, y + 10.0 + FIGHTER_HALF_HEIGHT, z);
        let mut w = two_fighters(feet(0.83, -1.3), feet(0.0, 0.0), true);
        w.fighters[0].body.height = 2.5;
        let terrain = Arc::clone(&w.terrain);
        for _ in 0..3 {
            let from = [w.fighters[0].position, w.fighters[1].position];
            w.fighters[0].position.z += 0.5;
            w.resolve_chara_collisions(&from, &terrain);
        }
        let gap = w.fighters[1].position - w.fighters[0].position;
        assert!(gap.z > 0.85, "still in front of it: {gap}");
        assert!(gap.y > -1.45, "not over it: {gap}");
    }

    #[test]
    fn same_team_fighters_still_collide() {
        let mut w = two_fighters(
            Vec3::new(0.0, FIGHTER_HALF_HEIGHT, 0.0),
            Vec3::new(0.9, FIGHTER_HALF_HEIGHT, 0.0),
            false,
        );
        w.fighters[1].team = Team::Alpha;
        settle(&mut w);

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
        settle(&mut w);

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
        settle(&mut stacked);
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

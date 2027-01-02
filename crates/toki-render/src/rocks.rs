//! Loose rocks: what comes off the ground around a charging fighter, rises and is blown away.
//!
//! The rules are those of `DBXV2.exe` (0x14026b6c3, 0x140275060, 0x140277850, 0x140277aa0): which
//! rocks, where, how long, and the wind on them. The game has Havok for the bodies; here it is
//! Rapier, so how they tumble can differ.
//!
//! They are only for the eye. Nothing in the simulation of a battle depends on them, and each
//! player of an online battle sees others.

use std::collections::{HashMap, HashSet};

use glam::{Mat4, Quat, Vec3};
use rapier3d::prelude as rapier;
use toki_formats::bdm::damage_type;
use toki_formats::collision::layer;
use toki_formats::stage::{StageAsset, StageRock};
use toki_sim::mob_action::LooseRocks;
use toki_sim::{BattleWorld, EmRandom, Fighter};

use crate::camera::box_in_view;
use crate::secondary::{GRAVITY, RATE, from_rapier, to_rapier};

/// How many rocks there can be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    /// With more than this, rocks are removed at the end of their time, in view or not.
    many: usize,
    /// No more come loose from this many on.
    most: usize,
}

impl Limits {
    /// With the game's "Enhanced Graphics" on.
    const ENHANCED: Self = Self {
        many: 375,
        most: 750,
    };
    const PLAIN: Self = Self {
        many: 250,
        most: 500,
    };

    /// The enhanced ones; `TOKI_ENHANCED_ROCKS=0` brings back the others until there is a
    /// setting for it.
    pub fn chosen() -> Self {
        if std::env::var("TOKI_ENHANCED_ROCKS").is_ok_and(|v| v == "0") {
            Self::PLAIN
        } else {
            Self::ENHANCED
        }
    }
}

/// The top speed of a rock (the motion properties in the `.map`).
const TOP_SPEED: f32 = 200.0;
/// Fighters this high above the ground or higher lift nothing.
const REACH: f32 = 3.0;
/// How far from the fighter rocks come loose, along x and z.
const SPREAD: f32 = 4.0;

/// The box that the updraft fills, from its middle.
const UPDRAFT_BOX: Vec3 = Vec3::new(5.0, 6.0, 5.0);
const UPDRAFT_RADIUS: f32 = 5.0;
const UPDRAFT_SPEED: f32 = 50.0;
/// How much of a rock's own speed counts against the wind.
const UPDRAFT_DRAG: f32 = 4.0;
/// How much bigger rocks count than they are.
const UPDRAFT_SCALE: f32 = 7.0;
/// The updraft follows once the fighter is this far from its middle.
const UPDRAFT_LEASH: f32 = 3.0;

const BLAST_BOX: Vec3 = Vec3::splat(5.0);
const BLAST_SPEED: f32 = 20.0;
const BLAST_UPDATES: u32 = 30;
const BLAST_SCALE: f32 = 15.0;
/// The same in some forms ([`is_violent`]).
const VIOLENT_BLAST_SCALE: f32 = 80.0;

/// The loose rocks of a stage.
pub struct Rocks {
    kinds: Vec<Kind>,
    /// The rocks of each ground by their number, in [`Self::kinds`].
    by_ground: HashMap<(u32, usize), usize>,
    world: rapier::PhysicsWorld,
    live: Vec<Rock>,
    limits: Limits,
    /// The middle of the updraft around each fighter that has one.
    updrafts: HashMap<u32, Vec3>,
    blasts: Vec<Blast>,
    /// The fighters whose action is at a blast.
    blowing: HashSet<u32>,
    random: EmRandom,
    /// The last update of the battle that the rocks have seen.
    tick: Option<u64>,
}

struct Kind {
    shape: rapier::SharedShape,
    body: rapier::RigidBodyBuilder,
    friction: f32,
    restitution: f32,
    bounds: Bounds,
}

/// The box around a rock with its margin, in its own space.
#[derive(Debug, Clone, Copy)]
struct Bounds {
    center: Vec3,
    half: Vec3,
}

struct Rock {
    kind: usize,
    handle: rapier::RigidBodyHandle,
    /// Updates until its time is over.
    left: u32,
    may_vanish: bool,
}

struct Blast {
    center: Vec3,
    left: u32,
    scale: f32,
}

/// A wind at one place, and how it takes hold of a rock there.
#[derive(Debug, Clone, Copy)]
struct Wind {
    velocity: Vec3,
    drag: f32,
    scale: f32,
}

impl Rocks {
    /// `None` if nothing can come loose on the stage.
    pub fn new(stage: &StageAsset, limits: Limits) -> Option<Self> {
        let mut kinds = Vec::new();
        let mut by_ground = HashMap::new();
        for (i, rock) in stage.rocks.iter().enumerate() {
            let kind = Kind::new(rock)?;
            by_ground.insert((rock.ground, rock.number), i);
            kinds.push(kind);
        }
        if kinds.is_empty() {
            return None;
        }
        let corners: Vec<rapier::Vector> = (stage.collision.on_layers(layer::is_solid))
            .flatten()
            .map(to_rapier)
            .collect();
        let triangles = (0..corners.len() as u32 / 3).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]);
        let ground = rapier::ColliderBuilder::trimesh(corners, triangles.collect())
            .inspect_err(|e| log::warn!("no loose rocks on this stage: {e}"))
            .ok()?;

        let mut world = rapier::PhysicsWorld::new();
        world.gravity = to_rapier(Vec3::Y * GRAVITY);
        world.integration_parameters.dt = 1.0 / RATE;
        world.insert_collider(ground, None);
        Some(Self {
            kinds,
            by_ground,
            world,
            live: Vec::new(),
            limits,
            updrafts: HashMap::new(),
            blasts: Vec::new(),
            blowing: HashSet::new(),
            random: EmRandom::new(0),
            tick: None,
        })
    }

    /// Takes all rocks away and ends all winds.
    pub fn clear(&mut self) {
        for rock in std::mem::take(&mut self.live) {
            self.world.remove_body(rock.handle);
        }
        self.updrafts.clear();
        self.blasts.clear();
        self.blowing.clear();
        self.tick = None;
    }

    /// Moves the rocks on by one update of the battle, unless a rollback repeats it.
    pub fn note_tick(&mut self, world: &BattleWorld) {
        if self.tick.is_some_and(|tick| world.tick <= tick) {
            return;
        }
        self.tick = Some(world.tick);
        for fighter in &world.fighters {
            self.note_fighter(world, fighter);
        }
        for hit in &world.resolved_hits {
            let Some(victim) = world.fighters.get(hit.victim) else {
                continue;
            };
            let is_hard = || {
                let source = world.hits.iter().find(|h| {
                    h.hit_id == hit.hit_id && h.attacker == hit.attacker && h.victim == hit.victim
                })?;
                let entry = world.hit_bdm(source)?.find(hit.bdm_entry_id)?;
                let data = entry.sub_entries.get(usize::from(source.bdm_state))?;
                Some(blows_rocks(data.damage_type))
            };
            if !(hit.guarded || hit.super_armored || hit.reflected) && is_hard() == Some(true) {
                self.start_blast(victim.middle(), BLAST_SCALE);
            }
        }
        self.step();
    }

    fn note_fighter(&mut self, world: &BattleWorld, fighter: &Fighter) {
        let (id, middle) = (fighter.id, fighter.middle());
        if fighter.mob_action.blows_rocks() {
            if self.blowing.insert(id) {
                let is_violent = fighter.form().is_some_and(|form| is_violent(form.kind()));
                let scale = if is_violent {
                    VIOLENT_BLAST_SCALE
                } else {
                    BLAST_SCALE
                };
                self.start_blast(middle, scale);
            }
        } else {
            self.blowing.remove(&id);
        }

        let Some(loose) = fighter.mob_action.lifts_rocks() else {
            self.updrafts.remove(&id);
            return;
        };
        let center = self.updrafts.entry(id).or_insert(middle);
        if center.distance(middle) > UPDRAFT_LEASH {
            *center = middle;
        }
        if fighter.altitude() >= REACH || fighter.is_away() || fighter.mob_action.is_hidden() {
            return;
        }
        let feet = fighter.feet();
        let hits = world.terrain.ray_hits(
            feet + Vec3::Y * 0.5,
            feet - Vec3::Y * (REACH + 0.5),
            layer::is_solid,
        );
        if let Some(ground) = hits.first() {
            let place = Vec3::new(middle.x, feet.y - fighter.altitude(), middle.z);
            self.try_spawn(ground.material, place, loose);
        }
    }

    fn start_blast(&mut self, center: Vec3, scale: f32) {
        self.blasts.push(Blast {
            center,
            left: BLAST_UPDATES,
            scale,
        });
    }

    /// Has a rock of this ground come loose around `place`, by chance (0x140275060).
    fn try_spawn(&mut self, ground: u32, place: Vec3, loose: LooseRocks) {
        let Some(number) = rock_for(self.random.next_f32(), loose.chance) else {
            return;
        };
        let Some(&kind) = self.by_ground.get(&(ground, number)) else {
            return;
        };
        if self.live.len() >= self.limits.most {
            return;
        }
        let mut offset = || (self.random.next_f32() * 2.0 - 1.0) * SPREAD;
        let beside = Vec3::new(offset(), 0.0, offset());
        let mut angle = || self.random.next_f32() * std::f32::consts::TAU;
        let turn = Quat::from_euler(glam::EulerRot::XYZ, angle(), angle(), angle()).normalize();
        let lift = 0.05 + self.kinds[kind].bounds.half.length() + 0.1;
        self.spawn(kind, place + beside + Vec3::Y * lift, turn, loose);
    }

    fn spawn(&mut self, kind: usize, position: Vec3, turn: Quat, loose: LooseRocks) {
        let Kind {
            shape,
            body,
            friction,
            restitution,
            ..
        } = &self.kinds[kind];
        let turn = rapier::Rotation::from_array(turn.to_array());
        let pose = rapier::Pose::from_parts(to_rapier(position), turn);
        let collider = rapier::ColliderBuilder::new(shape.clone())
            .density(0.0)
            .friction(*friction)
            .restitution(*restitution)
            // They meet the stage, but not one another.
            .collision_groups(rapier::InteractionGroups::new(
                rapier::Group::GROUP_2,
                rapier::Group::GROUP_1,
                rapier::InteractionTestMode::And,
            ));
        let handle = self.world.insert_body(body.clone().pose(pose));
        self.world.insert_collider(collider, Some(handle));
        self.live.push(Rock {
            kind,
            handle,
            left: (loose.life * RATE) as u32,
            may_vanish: loose.may_vanish,
        });
    }

    fn step(&mut self) {
        if !self.live.is_empty() {
            for rock in &self.live {
                let bounds = self.kinds[rock.kind].bounds;
                let body = &mut self.world.bodies[rock.handle];
                let turn = Quat::from_array(body.rotation().to_array());
                let center = from_rapier(body.translation()) + turn * bounds.center;
                let updrafts = (self.updrafts.values()).filter_map(|&at| updraft(center - at));
                let blasts = (self.blasts.iter()).filter_map(|b| blast(center - b.center, b.scale));
                for wind in updrafts.chain(blasts) {
                    let speed = from_rapier(body.velocity_at_point(to_rapier(center)));
                    let force = wind.force(speed, turn, bounds.half);
                    body.apply_impulse_at_point(to_rapier(force / RATE), to_rapier(center), true);
                }
                let speed = from_rapier(body.linvel());
                if speed.length() > TOP_SPEED {
                    body.set_linvel(to_rapier(speed.clamp_length_max(TOP_SPEED)), true);
                }
            }
            self.world.step();
            for rock in &mut self.live {
                rock.left = rock.left.saturating_sub(1);
            }
        }
        for blast in &mut self.blasts {
            blast.left -= 1;
        }
        self.blasts.retain(|blast| blast.left > 0);
    }

    /// Removes the rocks whose time is over, mostly once they are out of view.
    pub fn retire(&mut self, view_proj: Mat4) {
        let (mut count, many) = (self.live.len(), self.limits.many);
        let (world, kinds) = (&mut self.world, &self.kinds);
        self.live.retain(|rock| {
            if rock.left > 0 {
                return true;
            }
            let place = from_rapier(world.bodies[rock.handle].translation());
            let bounds = kinds[rock.kind].bounds;
            let reach = Vec3::splat(bounds.center.length() + bounds.half.length());
            if !rock.may_vanish
                && count <= many
                && place.is_finite()
                && box_in_view(view_proj, place - reach, place + reach)
            {
                return true;
            }
            count -= 1;
            world.remove_body(rock.handle);
            false
        });
    }

    /// Each rock: its kind, as an index of [`StageAsset::rocks`], and where it is.
    pub fn places(&self) -> impl Iterator<Item = (usize, Mat4)> + '_ {
        self.live.iter().map(|rock| {
            let body = &self.world.bodies[rock.handle];
            let turn = Quat::from_array(body.rotation().to_array());
            let place = from_rapier(body.translation());
            (rock.kind, Mat4::from_rotation_translation(turn, place))
        })
    }
}

impl Kind {
    fn new(rock: &StageRock) -> Option<Self> {
        let body = &rock.body;
        let points: Vec<_> = body.points.iter().copied().map(to_rapier).collect();
        let shape = rapier::SharedShape::round_convex_hull(&points, body.margin)?;
        let low = body.points.iter().copied().reduce(Vec3::min)?;
        let high = body.points.iter().copied().reduce(Vec3::max)?;
        let mass = rapier::MassProperties::with_principal_inertia_frame(
            to_rapier(body.center_of_mass),
            body.mass,
            to_rapier(body.unit_inertia * body.mass),
            rapier::Rotation::from_array(body.inertia_rotation.to_array()),
        );
        Some(Self {
            shape,
            body: rapier::RigidBodyBuilder::dynamic()
                .additional_mass_properties(mass)
                .linear_damping(body.linear_damping)
                .angular_damping(body.angular_damping)
                // They are small and fast, and the ground has no thickness.
                .ccd_enabled(true),
            friction: body.friction,
            restitution: body.restitution,
            bounds: Bounds {
                center: (low + high) * 0.5,
                half: (high - low) * 0.5 + body.margin,
            },
        })
    }
}

/// Which rock comes loose for a random number from 0 to 1, if any.
fn rock_for(random: f32, chance: f32) -> Option<usize> {
    if random > 1.0 - 0.07 * chance {
        Some(0)
    } else if random > 1.0 - 0.145 * chance {
        Some(1)
    } else if random < 0.085 * chance {
        Some(2)
    } else {
        None
    }
}

/// Whether a hit of this kind blows rocks away from who takes it.
fn blows_rocks(kind: u16) -> bool {
    use damage_type::*;
    matches!(
        kind,
        GUARD_BREAK | YOROKE | BLOW_DOWN | SPIN_DOWN | LARGE_SHOT | BLOW_A | BLOW_B | BLOW_C
    )
}

/// The kinds of forms with a much stronger blast.
fn is_violent(form: i16) -> bool {
    matches!(form, 0..=3 | 8 | 9)
}

/// The wind of a charging fighter at a place, seen from the updraft's middle (0x140263600).
fn updraft(from_middle: Vec3) -> Option<Wind> {
    let share = 1.0 - from_middle.length_squared() / (UPDRAFT_RADIUS * UPDRAFT_RADIUS);
    is_inside(from_middle, UPDRAFT_BOX).then(|| Wind {
        velocity: Vec3::Y * UPDRAFT_SPEED * share.max(0.0),
        drag: UPDRAFT_DRAG,
        scale: UPDRAFT_SCALE,
    })
}

/// That of a blast.
fn blast(from_middle: Vec3, scale: f32) -> Option<Wind> {
    is_inside(from_middle, BLAST_BOX).then(|| Wind {
        velocity: (from_middle.normalize_or_zero() + Vec3::Y) * BLAST_SPEED,
        drag: 0.0,
        scale,
    })
}

fn is_inside(place: Vec3, half: Vec3) -> bool {
    place.abs().cmple(half).all()
}

impl Wind {
    /// How hard it pushes a box that moves at `speed` (0x1402636a0): each pair of faces takes the
    /// wind that goes straight at it.
    fn force(&self, speed: Vec3, turn: Quat, half: Vec3) -> Vec3 {
        let wind = self.velocity - speed * self.drag;
        let half = half * self.scale;
        let areas = 4.0 * Vec3::new(half.y * half.z, half.z * half.x, half.x * half.y);
        turn * (turn.conjugate() * wind * areas)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use toki_formats::collision::{CollisionMesh, CollisionTriangle, LooseBody};
    use toki_formats::stage::StageDef;

    use super::*;

    /// A flat floor with a rock like the game's for ground 10, by its number 0.
    fn rocks() -> Rocks {
        let def = StageDef {
            code: String::new(),
            instances: Vec::new(),
            markers: HashMap::new(),
            collision: Arc::new(CollisionMesh {
                triangles: vec![CollisionTriangle {
                    vertices: [[-99.0, -99.0], [0.0, 99.0], [99.0, -99.0]]
                        .map(|[x, z]| Vec3::new(x, 0.0, z)),
                    layer: layer::GROUND,
                    material: 10,
                }],
                warnings: Vec::new(),
            }),
            particles: None,
            effects: Vec::new(),
            rocks: Vec::new(),
        };
        let mut stage = toki_formats::stage::build_stage(&def, &|_| None).unwrap();
        assert!(Rocks::new(&stage, Limits::PLAIN).is_none());
        let corner = |i: u32| {
            let side = |bit: u32| if i & bit == 0 { -0.06 } else { 0.06 };
            Vec3::new(side(1), side(2), side(4))
        };
        stage.rocks.push(StageRock {
            ground: 10,
            number: 0,
            body: LooseBody {
                points: (0..8).map(corner).collect(),
                margin: 0.01,
                mass: 1.0,
                center_of_mass: Vec3::ZERO,
                unit_inertia: Vec3::splat(0.0024),
                inertia_rotation: Quat::IDENTITY,
                friction: 0.5,
                restitution: 0.4,
                linear_damping: 0.0,
                angular_damping: 0.05,
            },
            draws: Vec::new(),
        });
        Rocks::new(&stage, Limits::PLAIN).unwrap()
    }

    fn height(rocks: &Rocks) -> f32 {
        rocks.places().next().unwrap().1.w_axis.y
    }

    #[test]
    fn chances_are_those_of_the_game() {
        let count = |chance: f32| {
            let mut counts = [0; 3];
            for i in 0..1000 {
                if let Some(rock) = rock_for((i as f32 + 0.5) / 1000.0, chance) {
                    counts[rock] += 1;
                }
            }
            counts
        };
        assert_eq!(count(1.0), [70, 75, 85]);
        assert_eq!(count(0.0), [0; 3]);
    }

    #[test]
    fn rocks_lie_still_without_wind_and_rise_in_an_updraft() {
        let mut rocks = rocks();
        rocks.spawn(0, Vec3::Y * 0.3, Quat::IDENTITY, LooseRocks::default());
        for _ in 0..60 {
            rocks.step();
        }
        assert!((height(&rocks) - 0.06).abs() < 0.02, "{}", height(&rocks));
        rocks.updrafts.insert(1, Vec3::Y);
        for _ in 0..30 {
            rocks.step();
        }
        assert!(height(&rocks) > 0.5, "{}", height(&rocks));
    }

    /// The wind takes hold of the margin too, which is a good part of a small rock.
    #[test]
    fn the_margin_counts_for_the_wind() {
        let mut rocks = rocks();
        assert!((rocks.kinds[0].bounds.half - 0.07).abs().max_element() < 1e-6);
        rocks.kinds[0].bounds.half = Vec3::new(0.030, 0.018, 0.028) + 0.01;
        rocks.spawn(0, Vec3::Y * 0.3, Quat::IDENTITY, LooseRocks::default());
        rocks.updrafts.insert(1, Vec3::Y);
        for _ in 0..30 {
            rocks.step();
        }
        assert!(height(&rocks) > 0.3, "{}", height(&rocks));
    }

    #[test]
    fn a_blast_ends_and_throws_rocks_outwards() {
        let mut rocks = rocks();
        let place = Vec3::new(2.0, 0.3, 0.0);
        rocks.spawn(0, place, Quat::IDENTITY, LooseRocks::default());
        rocks.start_blast(Vec3::Y, BLAST_SCALE);
        for _ in 0..BLAST_UPDATES {
            rocks.step();
        }
        assert!(rocks.blasts.is_empty());
        let after = rocks.places().next().unwrap().1.w_axis;
        assert!(after.x > 4.0 && after.y > 1.0, "{after}");
    }

    #[test]
    fn rocks_go_out_of_view_once_their_time_is_over() {
        let mut rocks = rocks();
        // Nothing is in this view, and everything around the origin in the other.
        let (away, whole) = (
            Mat4::from_translation(Vec3::X * 9.0),
            Mat4::from_scale(Vec3::splat(0.1)) * Mat4::from_translation(Vec3::Z * 5.0),
        );
        let brief = LooseRocks {
            life: 2.0 / RATE,
            ..Default::default()
        };
        rocks.spawn(0, Vec3::Y, Quat::IDENTITY, brief);
        rocks.step();
        rocks.retire(away);
        assert_eq!(rocks.live.len(), 1);
        rocks.step();
        rocks.retire(whole);
        assert_eq!(rocks.live.len(), 1);
        rocks.retire(away);
        assert_eq!(rocks.live.len(), 0);
        rocks.spawn(
            0,
            Vec3::Y,
            Quat::IDENTITY,
            LooseRocks {
                life: 0.0,
                may_vanish: true,
                ..brief
            },
        );
        rocks.retire(whole);
        assert_eq!(rocks.live.len(), 0);
    }

    #[test]
    fn there_are_never_more_rocks_than_the_limits_allow() {
        let mut rocks = rocks();
        let whole = Mat4::from_scale(Vec3::splat(0.05)) * Mat4::from_translation(Vec3::Z * 9.0);
        let brief = LooseRocks {
            life: 0.0,
            ..Default::default()
        };
        for _ in 0..20_000 {
            rocks.try_spawn(10, Vec3::ZERO, brief);
        }
        assert_eq!(rocks.live.len(), 500);
        // All are in view, so those within the first limit stay.
        rocks.retire(whole);
        assert_eq!(rocks.live.len(), 250);
        assert_eq!(rocks.world.bodies.len(), 250);
    }

    #[test]
    fn only_some_ground_has_rocks() {
        let mut rocks = rocks();
        for _ in 0..1000 {
            rocks.try_spawn(3, Vec3::ZERO, LooseRocks::default());
        }
        assert_eq!(rocks.live.len(), 0);
        for _ in 0..1000 {
            rocks.try_spawn(10, Vec3::ZERO, LooseRocks::default());
        }
        assert!(
            (40..100).contains(&rocks.live.len()),
            "{}",
            rocks.live.len()
        );
        for (_, place) in rocks.places() {
            let place = place.w_axis;
            assert!(place.x.abs() <= SPREAD && place.z.abs() <= SPREAD && place.y > 0.15);
        }
        rocks.clear();
        assert_eq!(rocks.places().count(), 0);
    }
}

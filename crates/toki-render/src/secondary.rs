//! Secondary physics: what makes hair, belts, skirts and capes swing.
//!
//! The rules around the physics library are those of `CharaAttachPhysics` in
//! the decomp: the drag, how much of the model's motion the bodies get, and how
//! a body turns its bone. The game has Havok for the bodies and joints; here it
//! is Rapier, so how stiff they are and how fast they settle can differ. See
//! `docs/SECONDARY_PHYSICS.md`.
//!
//! It is only for the eye. Nothing in the simulation of a battle depends on it.

use glam::{EulerRot, Mat4, Quat, Vec3};
use rapier3d::prelude as rapier;
use toki_formats::esk::Esk;
use toki_formats::scd::{Body, Joint, Motion, Scd, Shape, Spring, Turn};

/// Updates a second.
const RATE: f32 = 60.0;
/// `m_gravity` in the settings of the stages (`#FMP`).
const GRAVITY: f32 = -9.8;
/// From this speed of the model on the drag works against it, not against that
/// of the body.
const FAST: f32 = 3.0;
/// The bodies start anew after more updates than this at once, or if the model
/// moves farther than this in one. Both are the engine's own.
const MAX_STEPS: u64 = 10;
const MAX_MOVE: f32 = 3.0;
/// Which layers collide, from the table that all stages share. All others only
/// meet the stage or nothing, and those of hair and belts meet nothing.
const COLLIDING_LAYERS: [(i32, u32, u32); 3] = [
    (16, 1 << 16, 1 << 18),
    (18, 1 << 18, 1 << 16 | 1 << 19),
    (19, 1 << 19, 1 << 18 | 1 << 19),
];

/// The parts that were looked at with Rapier so far. The others hang still.
const TRIED: [&str; 2] = ["GOK_000_hair_scd", "GOK_000_obi_scd"];

/// Whether a part swings. `TOKI_CLOTH=all` has all of them swing, and
/// `TOKI_CLOTH=0` none.
pub fn is_on(part: &str) -> bool {
    match std::env::var("TOKI_CLOTH").as_deref() {
        Ok("all") => true,
        Ok("0") => false,
        _ => TRIED.iter().any(|name| name.eq_ignore_ascii_case(part)),
    }
}

/// The bodies of one part, such as a belt.
pub struct Secondary {
    scd: Scd,
    /// The bone that the part hangs from.
    root: usize,
    /// In the order of `Scd::bodies`, `None` for those without a bone.
    links: Vec<Option<Link>>,
    /// The indexes in `links` of the free ones, parents first.
    free: Vec<usize>,
    /// The bones that move with the free bodies, each after its parent.
    followers: Vec<Follower>,
    sim: Option<Sim>,
}

/// A body and its bone.
struct Link {
    bone: usize,
    parent: Option<usize>,
    /// The body of the parent bone, in [`Secondary::links`].
    parent_link: Option<usize>,
    /// The bone under its parent when nothing moves it.
    rest_rotation: Quat,
    rest_position: Vec3,
    rest_scale: Vec3,
}

struct Follower {
    bone: usize,
    parent: Option<usize>,
    /// In [`Secondary::links`], if a body moves it.
    link: Option<usize>,
}

/// A place without a scale.
#[derive(Clone, Copy)]
struct Place {
    rotation: Quat,
    position: Vec3,
}

struct Sim {
    world: rapier::PhysicsWorld,
    /// Of the model.
    scale: f32,
    /// In the order of [`Secondary::links`].
    bodies: Vec<Option<SimBody>>,
    springs: Vec<SimSpring>,
    /// The update that it is at.
    tick: u64,
    /// Where the bones of the bodies were then, and the root.
    bones: Vec<Option<Place>>,
    root: Place,
    velocity: Vec3,
    /// The turn of the root in one update.
    turn: Quat,
    /// The bones of the free bodies under their parents.
    locals: Vec<Option<Place>>,
}

struct SimBody {
    handle: rapier::RigidBodyHandle,
    /// From the bone to the body, which has the place of its shape.
    local: Place,
}

struct SimSpring {
    bodies: [rapier::RigidBodyHandle; 2],
    points: [Vec3; 2],
    length: f32,
    strength: f32,
    damping: f32,
    pushes: bool,
    pulls: bool,
}

impl Place {
    fn new(rotation: Quat, position: Vec3) -> Self {
        Self { rotation, position }
    }

    fn of(m: &Mat4) -> Self {
        let (_, rotation, position) = m.to_scale_rotation_translation();
        Self { rotation, position }
    }

    fn times(&self, inner: &Self) -> Self {
        Self {
            rotation: (self.rotation * inner.rotation).normalize(),
            position: self.point(inner.position),
        }
    }

    fn inverse(&self) -> Self {
        let rotation = self.rotation.conjugate();
        Self {
            rotation,
            position: rotation * -self.position,
        }
    }

    fn point(&self, p: Vec3) -> Vec3 {
        self.rotation * p + self.position
    }

    fn between(&self, next: &Self, share: f32) -> Self {
        Self {
            rotation: self.rotation.slerp(next.rotation, share),
            position: self.position.lerp(next.position, share),
        }
    }

    fn to_rapier(self) -> rapier::Pose {
        let rotation = rapier::Rotation::from_array(self.rotation.to_array());
        rapier::Pose::from_parts(to_rapier(self.position), rotation)
    }

    fn from_rapier(pose: &rapier::Pose) -> Self {
        Self {
            rotation: Quat::from_array(pose.rotation.to_array()),
            position: from_rapier(pose.translation),
        }
    }
}

// Rapier has another version of glam.
fn to_rapier(v: Vec3) -> rapier::Vector {
    rapier::Vector::from_array(v.to_array())
}

fn from_rapier(v: rapier::Vector) -> Vec3 {
    Vec3::from_array(v.to_array())
}

impl Secondary {
    /// `root` is the bone that the part hangs from. `None` if no body would
    /// move a bone of the skeleton.
    pub fn new(scd: &Scd, skeleton: &Esk, root: &str) -> Option<Self> {
        let root = skeleton.find_bone_index(root)?;
        let bone_of = |b: &Body| skeleton.find_bone_index(&b.bone);
        let mut links: Vec<Option<Link>> = Vec::new();
        for (i, body) in scd.bodies.iter().enumerate() {
            // A later body with the same bone takes the place of this one.
            let replaced = scd.bodies[i + 1..].iter().any(|b| b.bone == body.bone);
            links.push(bone_of(body).filter(|_| !replaced).map(|bone| {
                let parent = skeleton.bones[bone].parent;
                let rest = skeleton.bones[bone].relative;
                Link {
                    bone,
                    parent,
                    parent_link: None,
                    rest_rotation: rest.rot_quat().normalize(),
                    rest_position: rest.pos_vec3(),
                    rest_scale: rest.scale_vec3(),
                }
            }));
        }
        let link_of = |bone: usize| {
            links
                .iter()
                .position(|l| l.as_ref().is_some_and(|l| l.bone == bone))
        };
        let parent_links: Vec<_> = links
            .iter()
            .map(|l| l.as_ref().and_then(|l| l.parent).and_then(link_of))
            .collect();

        let is_free = |link: usize| scd.bodies[link].motion == Motion::Free;
        // Bones by their distance from the root of the skeleton, so that each
        // comes after its parent.
        let depth = |mut bone: usize| {
            let mut depth = 0;
            while let Some(parent) = skeleton.bones[bone].parent {
                (bone, depth) = (parent, depth + 1);
            }
            depth
        };
        let mut order: Vec<usize> = (0..skeleton.bones.len()).collect();
        order.sort_by_cached_key(|&bone| depth(bone));
        let mut followers: Vec<Follower> = Vec::new();
        let mut free = Vec::new();
        for bone in order {
            let link = link_of(bone).filter(|&link| is_free(link));
            let parent = skeleton.bones[bone].parent;
            // An animated body stays where the animation has it (`SetNodeMatrix`
            // passes over the bones of bodies, and only free ones are set).
            let is_animated = link.is_none() && link_of(bone).is_some();
            let follows = followers.iter().any(|f| Some(f.bone) == parent);
            if link.is_some() || (follows && !is_animated) {
                free.extend(link);
                followers.push(Follower { bone, parent, link });
            }
        }
        if free.is_empty() {
            return None;
        }
        for (link, parent) in links.iter_mut().zip(parent_links) {
            if let Some(link) = link {
                link.parent_link = parent;
            }
        }
        Some(Self {
            scd: scd.clone(),
            root,
            links,
            free,
            followers,
            sim: None,
        })
    }

    /// Moves the bodies on to an update of the battle. `globals` are the bones
    /// under the model.
    pub fn run_to(&mut self, tick: u64, model: Mat4, globals: &[Mat4]) {
        let place = |bone: usize| Place::of(&(model * globals[bone]));
        let root = place(self.root);
        let (scale, ..) = (model * globals[self.root]).to_scale_rotation_translation();
        let scale = (scale.x + scale.y + scale.z) / 3.0;
        let bones: Vec<_> = (self.links.iter())
            .map(|link| link.as_ref().map(|link| place(link.bone)))
            .collect();
        let parents: Vec<_> = (self.links.iter())
            .map(|link| Some(place(link.as_ref()?.parent?)))
            .collect();
        if !(root.position.is_finite() && root.rotation.is_finite() && scale > 0.0) {
            return;
        }

        if let Some(sim) = &mut self.sim {
            // A rollback only takes the battle back for a moment.
            sim.tick = sim.tick.min(tick);
            let steps = tick - sim.tick;
            if steps == 0 {
                return;
            }
            let moved = root.position.distance(sim.root.position);
            let is_same_size = (sim.scale - scale).abs() < 0.01 * scale;
            if steps <= MAX_STEPS && moved <= MAX_MOVE * steps as f32 && is_same_size {
                let (from, from_root) = (sim.bones.clone(), sim.root);
                for step in 1..=steps {
                    let share = step as f32 / steps as f32;
                    let bones = (from.iter().zip(&bones))
                        .map(|(from, to)| Some(from.as_ref()?.between(to.as_ref()?, share)))
                        .collect();
                    sim.step(&self.scd, bones, from_root.between(&root, share));
                }
                sim.tick = tick;
                sim.read(&self.scd, &self.links, &self.free, &parents);
                if sim.is_sound() {
                    return;
                }
                log::warn!("a part's physics went wrong, starting it anew");
            }
        }
        let mut sim = Sim::new(&self.scd, scale, tick, bones, root);
        sim.read(&self.scd, &self.links, &self.free, &parents);
        self.sim = Some(sim);
    }

    /// Puts the bones where the bodies have them.
    pub fn apply(&self, globals: &mut [Mat4]) {
        let Some(sim) = &self.sim else {
            return;
        };
        let before: Vec<Mat4> = (self.followers.iter())
            .map(|f| {
                let parent = f.parent.map_or(Mat4::IDENTITY, |p| globals[p]);
                parent.inverse() * globals[f.bone]
            })
            .collect();
        for (follower, mut local) in self.followers.iter().zip(before) {
            if let Some(i) = follower.link
                && let (Some(link), Some(place)) = (&self.links[i], &sim.locals[i])
            {
                local = Mat4::from_scale_rotation_translation(
                    link.rest_scale,
                    place.rotation,
                    place.position,
                );
            }
            let parent = follower.parent.map_or(Mat4::IDENTITY, |p| globals[p]);
            globals[follower.bone] = parent * local;
        }
    }
}

impl Sim {
    fn new(scd: &Scd, scale: f32, tick: u64, bones: Vec<Option<Place>>, root: Place) -> Self {
        let mut world = rapier::PhysicsWorld::new();
        world.gravity = to_rapier(Vec3::Y * GRAVITY);
        world.integration_parameters.dt = 1.0 / RATE;
        let bodies: Vec<_> = (scd.bodies.iter().zip(&bones))
            .map(|(body, bone)| Some(add_body(&mut world, body, scale, bone.as_ref()?)))
            .collect();
        let find = |name: &str| {
            let of_name = |(body, _): &(&Body, &Option<SimBody>)| body.bone == name;
            let all = scd.bodies.iter().zip(&bodies);
            all.rev().find(of_name)?.1.as_ref()
        };
        for joint in &scd.joints {
            let [a, b] = &joint.ends;
            if let (Some(a), Some(b)) = (find(&a.bone), find(&b.bone)) {
                // Rapier has the angles of the second body as seen from the
                // first, the game those of the first as seen from the second.
                world.insert_impulse_joint(b.handle, a.handle, joint_data(joint, scale));
            }
        }
        let springs = (scd.springs.iter())
            .filter_map(|spring| {
                let bodies = [
                    find(&spring.bones[0])?.handle,
                    find(&spring.bones[1])?.handle,
                ];
                Some(SimSpring::new(&world, spring, bodies, scale))
            })
            .collect();
        Self {
            world,
            scale,
            locals: bodies.iter().map(|_| None).collect(),
            bodies,
            springs,
            tick,
            bones,
            root,
            velocity: Vec3::ZERO,
            turn: Quat::IDENTITY,
        }
    }

    /// `CharaAttachPhysics::Update` and the physics library's step.
    fn step(&mut self, scd: &Scd, bones: Vec<Option<Place>>, root: Place) {
        let velocity = (root.position - self.root.position) * RATE;
        let turn = (root.rotation * self.root.rotation.conjugate()).normalize();
        let push = (velocity - self.velocity) * scd.inertia;
        let (x, y, z) = (turn * self.turn.conjugate()).to_euler(EulerRot::XYZ);
        let spin = Vec3::new(x, y, z) * scd.inertia * RATE;

        let speed = velocity.length();
        let is_fast = speed >= FAST;
        let drag = if speed <= scd.max_drag_speed {
            -velocity
        } else {
            -velocity * (scd.max_drag_speed.max(0.0) / speed)
        };
        for ((body, sim), bone) in scd.bodies.iter().zip(&self.bodies).zip(&bones) {
            let (Some(sim), Some(bone)) = (sim, bone) else {
                continue;
            };
            let handle = &mut self.world.bodies[sim.handle];
            if body.motion != Motion::Free {
                if body.motion == Motion::Animated {
                    handle.set_next_kinematic_position(bone.times(&sim.local).to_rapier());
                }
                continue;
            }
            if push != Vec3::ZERO || spin != Vec3::ZERO {
                handle.set_linvel(handle.linvel() + to_rapier(push), true);
                handle.set_angvel(handle.angvel() + to_rapier(spin), true);
            }
            let own = from_rapier(handle.linvel());
            let pull = if is_fast {
                drag * body.model_drag.max(0.0)
            } else if own.length() >= FAST {
                -own * body.own_drag.max(0.0)
            } else {
                Vec3::ZERO
            };
            handle.apply_impulse(to_rapier(pull * handle.mass() * 30.0 / RATE), true);
        }
        for spring in &self.springs {
            spring.pull(&mut self.world);
        }
        self.world.step();

        self.bones = bones;
        self.root = root;
        self.velocity = velocity;
        self.turn = turn;
    }

    /// `CharaAttachPhysics::UpdateNodes`: how the free bodies turn their bones.
    ///
    /// `parents` are the bones that those of the bodies hang from.
    fn read(
        &mut self,
        scd: &Scd,
        links: &[Option<Link>],
        free: &[usize],
        parents: &[Option<Place>],
    ) {
        let bone_of = |i: usize| {
            let sim = self.bodies[i].as_ref()?;
            let body = Place::from_rapier(self.world.bodies[sim.handle].position());
            Some(body.times(&sim.local.inverse()))
        };
        for &i in free {
            let (Some(link), Some(bone)) = (&links[i], bone_of(i)) else {
                continue;
            };
            let body = &scd.bodies[i];
            let parent = link.parent_link.and_then(bone_of).or(parents[i]);
            let parent = parent.unwrap_or(self.root);
            let mut local = parent.inverse().times(&bone);
            let rest = link.rest_rotation;
            local.rotation =
                (rest * limit_turn(rest.conjugate() * local.rotation, body.turn)).normalize();
            local.position = if body.keeps_center {
                let center = body.center * link.rest_scale;
                link.rest_position + rest * center - local.rotation * center
            } else {
                local.position / self.scale
            };
            self.locals[i] = Some(local);
        }
    }

    fn is_sound(&self) -> bool {
        (self.locals.iter().flatten()).all(|l| l.position.is_finite() && l.rotation.is_finite())
    }
}

/// The turn that is left of one, away from the place at rest.
fn limit_turn(turn: Quat, allowed: Turn) -> Quat {
    match allowed {
        Turn::Free => turn,
        Turn::Swing { axis } => {
            let axis = axis.normalize_or(Vec3::X);
            Quat::from_rotation_arc(axis, (turn * axis).normalize())
        }
        Turn::Twist { axis, min, max } => {
            let axis = axis.normalize_or(Vec3::X);
            let back = Quat::from_rotation_arc((turn * axis).normalize(), axis);
            let twist = (back * turn).normalize();
            let angle = 2.0 * twist.xyz().dot(axis).atan2(twist.w);
            let angle = (angle + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
                - std::f32::consts::PI;
            let (min, max) = (min.min(max).to_radians(), max.max(min).to_radians());
            Quat::from_axis_angle(axis, angle.clamp(min, max))
        }
    }
}

fn add_body(world: &mut rapier::PhysicsWorld, body: &Body, scale: f32, bone: &Place) -> SimBody {
    let turn = body.shape_rotation * (std::f32::consts::PI / 180.0);
    let rotation = Quat::from_euler(EulerRot::ZYX, turn.z, turn.y, turn.x);
    let local = Place::new(rotation, body.shape_offset * scale);
    let shape = match body.shape {
        Shape::Box { half, .. } => {
            let half = (half * scale).max(Vec3::splat(1e-4));
            rapier::SharedShape::cuboid(half.x, half.y, half.z)
        }
        Shape::Sphere { radius } => rapier::SharedShape::ball((radius * scale).max(1e-4)),
        // Its numbers look like those of a capsule. No free body has one.
        Shape::Convex { size, .. } => capsule(size[0], [size[2], size[5]], scale),
        Shape::Capsule { radius, ends } => capsule(radius, ends, scale),
    };

    let builder = match body.motion {
        Motion::Fixed => rapier::RigidBodyBuilder::fixed(),
        Motion::Animated => rapier::RigidBodyBuilder::kinematic_position_based(),
        Motion::Free => {
            // `XG::SecondaryBody::Create`. A negative mass is a density.
            let solid = shape.mass_properties(1.0);
            let mass = if body.mass > 0.0 {
                body.mass * scale.powi(3)
            } else {
                -body.mass * solid.mass()
            };
            let center = from_rapier(solid.local_com) + body.center_offset * scale;
            let inertia = from_rapier(solid.principal_inertia()) * (mass / solid.mass());
            rapier::RigidBodyBuilder::dynamic()
                .additional_mass_properties(rapier::MassProperties::new(
                    to_rapier(center),
                    mass,
                    to_rapier(inertia * body.inertia_factor),
                ))
                .gravity_scale(body.gravity)
                .linear_damping(body.damping)
                .angular_damping(body.turn_damping)
                .can_sleep(false)
        }
    };
    let handle = world.insert_body(builder.pose(bone.times(&local).to_rapier()));
    if let Some((_, own, others)) = COLLIDING_LAYERS.iter().find(|l| l.0 == body.filter) {
        let group = rapier::Group::from_bits_truncate;
        let groups = rapier::InteractionGroups::new(
            group(*own),
            group(*others),
            rapier::InteractionTestMode::And,
        );
        let collider = rapier::ColliderBuilder::new(shape)
            .density(0.0)
            .friction(body.friction)
            .restitution(body.restitution)
            .collision_groups(groups);
        world.insert_collider(collider, Some(handle));
    }
    SimBody { handle, local }
}

fn capsule(radius: f32, ends: [f32; 2], scale: f32) -> rapier::SharedShape {
    let [a, b] = ends.map(|y| to_rapier(Vec3::Y * y * scale));
    rapier::SharedShape::capsule(a, b, (radius * scale).max(1e-4))
}

/// `XG::SecondaryConstraint`: a hinge or a ragdoll joint, from the second end
/// to the first.
fn joint_data(joint: &Joint, scale: f32) -> rapier::GenericJoint {
    use rapier::JointAxis::{AngX, AngY, AngZ};
    // x is the axis of the hinge or the twist, y the second one.
    let frame = |i: usize| {
        let end = &joint.ends[i];
        let x = end.axis.normalize_or(Vec3::X);
        let y =
            (end.second_axis - x * x.dot(end.second_axis)).normalize_or(x.any_orthonormal_vector());
        let rotation = Quat::from_mat3(&glam::Mat3::from_cols(x, y, x.cross(y)));
        Place::new(rotation, end.pivot * scale).to_rapier()
    };
    let limits = |min: f32, max: f32| [min.min(max).to_radians(), max.max(min).to_radians()];
    let mut locked = rapier::JointAxesMask::LIN_AXES;
    if joint.swing.is_none() {
        locked |= rapier::JointAxesMask::ANG_Y | rapier::JointAxesMask::ANG_Z;
    }
    let mut data = rapier::GenericJoint::new(locked);
    data.set_local_frame1(frame(1));
    data.set_local_frame2(frame(0));
    data.set_contacts_enabled(false);
    data.set_limits(AngX, limits(joint.min_angle, joint.max_angle));
    let mut axes = vec![AngX];
    if let Some(swing) = joint.swing {
        // Rapier has no cone, so this is a pyramid around it.
        let cone = swing.cone_max.abs();
        data.set_limits(AngY, limits(-cone, cone));
        let (min, max) = (swing.plane_min.max(-cone), swing.plane_max.min(cone));
        data.set_limits(AngZ, limits(min, max));
        axes.extend([AngY, AngZ]);
    }
    if joint.friction > 0.0 {
        for axis in axes {
            // Holds the joint still, as far as the friction can.
            data.set_motor_velocity(axis, 0.0, 1e3);
            data.set_motor_model(axis, rapier::MotorModel::ForceBased);
            data.set_motor_max_force(axis, joint.friction);
        }
    }
    data
}

impl SimSpring {
    fn new(
        world: &rapier::PhysicsWorld,
        spring: &Spring,
        bodies: [rapier::RigidBodyHandle; 2],
        scale: f32,
    ) -> Self {
        let points = spring.points.map(|p| p * scale);
        let [a, b] =
            [0, 1].map(|i| Place::from_rapier(world.bodies[bodies[i]].position()).point(points[i]));
        Self {
            bodies,
            points,
            // For the distance at first the game seems to mix up two spaces,
            // which is left out.
            length: spring.length.map_or(a.distance(b), |length| length * scale),
            strength: spring.strength * scale.powi(3),
            damping: spring.damping * scale.powi(3),
            pushes: spring.pushes,
            pulls: spring.pulls,
        }
    }

    fn pull(&self, world: &mut rapier::PhysicsWorld) {
        let [a, b] = [0, 1].map(|i| {
            let body = &world.bodies[self.bodies[i]];
            let point = Place::from_rapier(body.position()).point(self.points[i]);
            let velocity = from_rapier(body.velocity_at_point(to_rapier(point)));
            let mass = if body.is_dynamic() { body.mass() } else { 0.0 };
            (point, velocity, mass)
        });
        let way = b.0 - a.0;
        let distance = way.length();
        let stretch = distance - self.length;
        if distance < 1e-6
            || !(if stretch > 0.0 {
                self.pulls
            } else {
                self.pushes
            })
        {
            return;
        }
        let way = way / distance;
        let inverse_mass = [a.2, b.2]
            .iter()
            .filter(|m| **m > 0.0)
            .map(|m| 1.0 / m)
            .sum::<f32>();
        // With the speed that it will have after the update, or strong springs
        // on light bodies would shake.
        let dt = 1.0 / RATE;
        let damping = self.damping + self.strength * dt;
        let force = self.strength * stretch + damping * (b.1 - a.1).dot(way);
        let impulse = way * force * dt / (1.0 + dt * damping * inverse_mass);
        for (i, sign) in [(0, 1.0), (1, -1.0)] {
            let point = to_rapier([a.0, b.0][i]);
            let body = &mut world.bodies[self.bodies[i]];
            if body.is_dynamic() {
                body.apply_impulse_at_point(to_rapier(impulse * sign), point, true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::esk::{Bone, BoneTransform};
    use toki_formats::scd::{JointEnd, Swing};

    const LENGTH: f32 = 0.1;

    /// A bone at (0, 1, 0) with two under it, each 0.2 further along x.
    fn skeleton() -> Esk {
        let bone = |name: &str, parent, x, y| Bone {
            name: name.into(),
            parent,
            child: None,
            sibling: None,
            relative: BoneTransform {
                position: [x, y, 0.0, 1.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0; 4],
            },
            inv_bind: None,
        };
        let bones = vec![
            bone("root", None, 0.0, 1.0),
            bone("a", Some(0), 0.0, 0.0),
            bone("b", Some(1), 2.0 * LENGTH, 0.0),
        ];
        Esk {
            bones,
            ..Default::default()
        }
    }

    fn body(bone: &str, motion: Motion) -> Body {
        Body {
            bone: bone.into(),
            motion,
            shape: Shape::Box {
                half: Vec3::new(LENGTH, 0.01, 0.01),
                rounding: 0.0,
            },
            // The body's middle.
            shape_offset: Vec3::X * if motion == Motion::Free { LENGTH } else { 0.0 },
            shape_rotation: Vec3::ZERO,
            turn: Turn::Free,
            keeps_center: true,
            center: Vec3::ZERO,
            filter: 16,
            mass: 1.0,
            center_offset: Vec3::ZERO,
            inertia_factor: Vec3::ONE,
            friction: 0.0,
            resting_friction: 0.0,
            restitution: 0.0,
            damping: 3.0,
            turn_damping: 3.0,
            gravity: 1.0,
            model_drag: 0.0,
            own_drag: 0.0,
        }
    }

    /// Joins the start of `a` to the end of `b`, about z.
    fn joint(a: &str, b: &str, b_end: f32, limits: [f32; 2], swing: Option<Swing>) -> Joint {
        let end = |bone: &str, x| JointEnd {
            bone: bone.into(),
            pivot: Vec3::X * x,
            axis: Vec3::Z,
            second_axis: Vec3::X,
        };
        Joint {
            ends: [end(a, -LENGTH), end(b, b_end)],
            stabilization: 1.0,
            break_limit: 0.0,
            min_angle: limits[0],
            max_angle: limits[1],
            friction: 0.0,
            limit_strength: 1.0,
            swing,
        }
    }

    fn chain(limits: [f32; 2]) -> Scd {
        Scd {
            max_drag_speed: 10.0,
            inertia: 0.0,
            bodies: vec![
                body("root", Motion::Animated),
                body("a", Motion::Free),
                body("b", Motion::Free),
            ],
            joints: vec![
                joint("a", "root", 0.0, limits, None),
                joint("b", "a", LENGTH, limits, None),
            ],
            springs: Vec::new(),
        }
    }

    /// Runs it with the model at `x(tick)` and gives the bones in the world.
    fn run(scd: &Scd, ticks: u64, x: impl Fn(u64) -> f32) -> Vec<Mat4> {
        let skeleton = skeleton();
        let mut part = Secondary::new(scd, &skeleton, "root").unwrap();
        let mut globals = Vec::new();
        let mut model = Mat4::IDENTITY;
        for tick in 0..=ticks {
            globals = skeleton.bind_world_matrices();
            model = Mat4::from_translation(Vec3::X * x(tick));
            part.run_to(tick, model, &globals);
            part.apply(&mut globals);
        }
        globals.iter().map(|m| model * *m).collect()
    }

    fn way(m: &Mat4) -> Vec3 {
        m.transform_vector3(Vec3::X)
    }

    #[test]
    fn a_chain_falls_until_it_hangs() {
        let bones = run(&chain([-180.0, 180.0]), 600, |_| 0.0);
        for bone in &bones[1..] {
            assert!(way(bone).distance(Vec3::NEG_Y) < 0.02, "{}", way(bone));
        }
        // The second one still starts where the first one ends.
        let end = bones[1].transform_point3(Vec3::X * 2.0 * LENGTH);
        assert!(end.distance(bones[2].w_axis.truncate()) < 1e-4);
    }

    /// The angle is that of the first body of a joint as seen from the second:
    /// falling from x to -y is a turn about z by a negative angle.
    #[test]
    fn limits_hold_on_the_right_side() {
        let angle = |bone: &Mat4| way(bone).y.asin().to_degrees();
        let bones = run(&chain([-30.0, 180.0]), 600, |_| 0.0);
        assert!(
            (angle(&bones[1]) + 30.0).abs() < 2.0,
            "{}",
            angle(&bones[1])
        );
        let bones = run(&chain([0.0, 180.0]), 600, |_| 0.0);
        assert!(angle(&bones[1]).abs() < 2.0, "{}", angle(&bones[1]));

        // Those of a ragdoll joint, whose twist is about z here.
        let mut scd = chain([-20.0, 90.0]);
        for joint in &mut scd.joints {
            joint.swing = Some(Swing {
                plane_min: -60.0,
                plane_max: 60.0,
                cone_max: 5.0,
            });
        }
        let bones = run(&scd, 600, |_| 0.0);
        assert!(
            (angle(&bones[1]) + 20.0).abs() < 2.0,
            "{}",
            angle(&bones[1])
        );
    }

    #[test]
    fn a_chain_trails_behind_a_moving_model() {
        let mut scd = chain([-180.0, 180.0]);
        for body in &mut scd.bodies {
            body.model_drag = 1.0;
        }
        let bones = run(&scd, 600, |tick| tick as f32 * 0.1);
        assert!(way(&bones[1]).x < -0.5, "{}", way(&bones[1]));
    }

    #[test]
    fn a_strong_spring_on_a_light_body_does_not_shake() {
        let mut scd = chain([-180.0, 180.0]);
        scd.bodies[1].mass = 0.1;
        scd.springs.push(Spring {
            bones: ["root".into(), "a".into()],
            points: [Vec3::X * 0.2, Vec3::X * LENGTH],
            length: Some(0.0),
            strength: 1000.0,
            damping: 0.0,
            pushes: true,
            pulls: true,
        });
        let bones = run(&scd, 600, |_| 0.0);
        let later = run(&scd, 601, |_| 0.0);
        assert!(way(&bones[1]).x > 0.95, "{}", way(&bones[1]));
        assert!(way(&bones[1]).distance(way(&later[1])) < 1e-3);
        // One that neither pushes nor pulls does nothing.
        (scd.springs[0].pushes, scd.springs[0].pulls) = (false, false);
        let bones = run(&scd, 600, |_| 0.0);
        assert!(way(&bones[1]).y < -0.99, "{}", way(&bones[1]));
    }

    #[test]
    fn it_starts_anew_after_a_jump_and_waits_during_a_rollback() {
        let skeleton = skeleton();
        let scd = chain([-180.0, 180.0]);
        let mut part = Secondary::new(&scd, &skeleton, "root").unwrap();
        let rest = skeleton.bind_world_matrices();
        let mut at = |tick, x| {
            let mut globals = rest.clone();
            part.run_to(tick, Mat4::from_translation(Vec3::X * x), &globals);
            part.apply(&mut globals);
            way(&globals[1])
        };
        for tick in 0..60 {
            at(tick, 0.0);
        }
        let hanging = at(60, 0.0);
        assert!(hanging.y < -0.5);
        assert_eq!(at(55, 0.0), hanging);
        assert!(at(56, 0.0).distance(hanging) < 0.1);
        // As the animation has it, before anything falls.
        assert!(at(57, 50.0).distance(Vec3::X) < 1e-4);
    }

    #[test]
    fn turns_are_limited_about_an_axis() {
        let turn = Quat::from_rotation_y(0.3) * Quat::from_rotation_x(1.0);
        let swing = limit_turn(turn, Turn::Swing { axis: Vec3::X });
        assert!((swing * Vec3::X).distance(turn * Vec3::X) < 1e-5);
        assert!(swing.angle_between(Quat::from_rotation_y(0.3)) < 1e-3);
        let twist = |min, max| {
            let axis = Vec3::X;
            limit_turn(turn, Turn::Twist { axis, min, max })
        };
        assert!(twist(-90.0, 90.0).angle_between(Quat::from_rotation_x(1.0)) < 1e-3);
        let least = Quat::from_rotation_x(20f32.to_radians());
        assert!(twist(0.0, 20.0).angle_between(least) < 1e-3);
    }

    /// Every part in the game files stands still, runs, dashes, turns around
    /// and stands still again, in the pose of its skeleton. Run it with
    /// `TOKI_CPK`, `--ignored` and `--nocapture`; `TOKI_PART` picks some by a
    /// part of their paths.
    #[test]
    #[ignore = "needs the game files"]
    fn parts_of_the_game_come_to_rest() {
        use toki_formats::cpk::CpkReader;
        let cpk = std::env::var("TOKI_CPK").expect("TOKI_CPK names data.cpk");
        let wanted = std::env::var("TOKI_PART").unwrap_or_default();
        let file = std::io::BufReader::new(std::fs::File::open(cpk).unwrap());
        let mut cpk = CpkReader::open(file).unwrap();
        let paths: Vec<String> = (cpk.toc.with_prefix("data/"))
            .filter(|e| e.path.ends_with(".scd") && e.path.contains(&wanted))
            .map(|e| e.path.clone())
            .collect();
        let (mut parts, mut restless) = (0, 0);
        for path in &paths {
            let stem = path.trim_end_matches(".scd");
            let scd = Scd::parse(&cpk.read(path).unwrap()).unwrap();
            let skeleton = (cpk.read(&format!("{stem}_scd.esk")).ok())
                .or_else(|| cpk.read(&format!("{stem}.esk")).ok())
                .and_then(|bytes| Esk::parse(&bytes).ok());
            let Some(skeleton) = skeleton else { continue };
            let root = skeleton.bones[0].name.clone();
            let Some(mut part) = Secondary::new(&scd, &skeleton, &root) else {
                continue;
            };
            parts += 1;
            let rest = skeleton.bind_world_matrices();
            let (mut place, mut yaw) = (Vec3::ZERO, 0.0f32);
            let (mut last, mut shake, mut turned) = (rest.clone(), [0.0f32; 2], [0.0f32; 2]);
            let start = std::time::Instant::now();
            for tick in 0..700 {
                let speed = match tick {
                    200..260 => 0.185,
                    260..300 => 0.4,
                    _ => 0.0,
                };
                place += Quat::from_rotation_y(yaw) * Vec3::NEG_Z * speed;
                if (300..310).contains(&tick) {
                    yaw += std::f32::consts::PI / 10.0;
                }
                let model = Mat4::from_rotation_translation(Quat::from_rotation_y(yaw), place);
                let mut globals = rest.clone();
                part.run_to(tick, model, &globals);
                part.apply(&mut globals);
                assert!(globals.iter().all(Mat4::is_finite), "{path} at {tick}");
                let most = |other: &[Mat4]| {
                    let angle = |(a, b): (&Mat4, &Mat4)| {
                        Place::of(a).rotation.angle_between(Place::of(b).rotation)
                    };
                    let angles = globals.iter().zip(other).map(angle);
                    angles.fold(0.0, f32::max).to_degrees()
                };
                match tick {
                    180..200 => shake[0] = shake[0].max(most(&last)),
                    680..700 => shake[1] = shake[1].max(most(&last)),
                    _ => {}
                }
                match tick {
                    199 => turned[0] = most(&rest),
                    299 => turned[1] = most(&rest),
                    _ => {}
                }
                last = globals;
            }
            let cost = start.elapsed().as_secs_f64() / 700.0 * 1e6;
            let is_restless = shake[0].max(shake[1]) > 0.5;
            restless += usize::from(is_restless);
            println!(
                "{}{stem}: {} bodies, {cost:.0} us an update; turned {:.0} still, {:.0} in a dash; \
                 shakes {:.2} and {:.2} degrees",
                if is_restless { "RESTLESS " } else { "" },
                scd.bodies.len(),
                turned[0],
                turned[1],
                shake[0],
                shake[1],
            );
        }
        println!("{parts} parts, {restless} do not come to rest");
        assert!(parts > 0);
    }
}

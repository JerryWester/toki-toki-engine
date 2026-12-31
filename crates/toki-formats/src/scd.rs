//! `.scd` (`#SCD`): what makes hair, belts, skirts and capes swing. Rigid
//! bodies on the `SCD_*` bones of a part, joints between them, and springs.
//!
//! The layout is that of `ScdFile.h` in the decomp, and what the numbers do is
//! from its `CharaAttachPhysics` and `XG::Secondary*`. The six kinds of bodies
//! in the files are brought to one form here, with the values that the game
//! takes for what a kind lacks. See `docs/SECONDARY_PHYSICS.md`.
//!
//! Lengths are for a model of scale 1. The game multiplies them by its scale,
//! and masses by the third power of it. All angles are in degrees.

use glam::Vec3;

use crate::bin_util::*;
use crate::{FormatError, Result};

const CHUNKS_START: usize = 0x10;

#[derive(Debug, Clone, PartialEq)]
pub struct Scd {
    /// Above this speed of the model, [`Body::model_drag`] does not grow.
    pub max_drag_speed: f32,
    /// The share of the model's change of speed and turn that all free bodies
    /// get.
    pub inertia: f32,
    /// In the order of the file. If two have the same bone, the later one
    /// replaces the other.
    pub bodies: Vec<Body>,
    pub joints: Vec<Joint>,
    pub springs: Vec<Spring>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Body {
    pub bone: String,
    pub motion: Motion,
    pub shape: Shape,
    /// Place of the shape under the bone. The rotation is about x first, then
    /// y, then z.
    pub shape_offset: Vec3,
    pub shape_rotation: Vec3,
    pub turn: Turn,
    /// Keeps `center`, a point of the bone, at its place under the parent bone.
    pub keeps_center: bool,
    pub center: Vec3,
    /// Tells which bodies collide. What the values mean is not known.
    pub filter: i32,
    /// A negative one is a density.
    pub mass: f32,
    /// Moves the center of mass.
    pub center_offset: Vec3,
    /// Multiplies the moments of inertia about x, y and z.
    pub inertia_factor: Vec3,
    /// The two frictions, damping and gravity: which number is which is a guess
    /// of the decomp.
    pub friction: f32,
    pub resting_friction: f32,
    pub restitution: f32,
    pub damping: f32,
    pub turn_damping: f32,
    pub gravity: f32,
    /// Factor of the drag against the speed of the model, from 3 units a second
    /// on.
    pub model_drag: f32,
    /// Below that, factor of the drag against the body's own speed, if that is
    /// 3 or more.
    pub own_drag: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Fixed,
    /// Goes where the animation puts its bone.
    Animated,
    Free,
}

/// How a body may turn its bone, away from its place at rest.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Turn {
    Free,
    /// Not about the axis.
    Swing {
        axis: Vec3,
    },
    /// Only about the axis, and between two angles.
    Twist {
        axis: Vec3,
        min: f32,
        max: f32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// `rounding` does not grow with the model.
    Box {
        half: Vec3,
        rounding: f32,
    },
    Sphere {
        radius: f32,
    },
    /// Made by the physics library from the heights of two ends. The decomp does
    /// not understand it yet.
    Convex {
        size: [f32; 7],
        rounding: f32,
    },
    /// Along the y axis, with the heights of the centers of its two ends.
    Capsule {
        radius: f32,
        ends: [f32; 2],
    },
}

/// Holds a point of one body at a point of another.
#[derive(Debug, Clone, PartialEq)]
pub struct Joint {
    pub ends: [JointEnd; 2],
    /// A guess of the decomp: how much the solver steadies the joint.
    pub stabilization: f32,
    /// The joint breaks above it; 0 for never.
    pub break_limit: f32,
    /// About `axis`: the angle of a hinge, or the twist of a ragdoll joint.
    pub min_angle: f32,
    pub max_angle: f32,
    /// A guess of the decomp.
    pub friction: f32,
    /// A guess of the decomp: how fast the joint goes back between its limits.
    pub limit_strength: f32,
    /// Limits of a ragdoll joint. A hinge has none, as it only turns about
    /// `axis`.
    pub swing: Option<Swing>,
}

/// In the space of the body.
#[derive(Debug, Clone, PartialEq)]
pub struct JointEnd {
    pub bone: String,
    pub pivot: Vec3,
    pub axis: Vec3,
    /// At right angles to `axis`. Neither has to be of length 1.
    pub second_axis: Vec3,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swing {
    /// Angle to the plane.
    pub plane_min: f32,
    pub plane_max: f32,
    pub cone_max: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Spring {
    pub bones: [String; 2],
    /// A point of each body.
    pub points: [Vec3; 2],
    /// Without force. `None` for the distance that the points have at first.
    pub length: Option<f32>,
    /// For each unit of mass. The names of the last four are guesses of the
    /// decomp.
    pub strength: f32,
    pub damping: f32,
    pub pushes: bool,
    pub pulls: bool,
}

impl Scd {
    pub fn parse(data: &[u8]) -> Result<Self> {
        expect_magic(data, b"#SCD")?;
        let version = u8_at(data, 0x06)?;
        if u8_at(data, 0x08)? & 1 != 0 {
            return Err(FormatError::Unsupported("big-endian .scd"));
        }
        let mut scd = Self {
            max_drag_speed: 10.0,
            inertia: 0.0,
            bodies: Vec::new(),
            joints: Vec::new(),
            springs: Vec::new(),
        };
        let mut start = CHUNKS_START;
        loop {
            let tag = slice_at(data, start, 4)?;
            if tag == b"END0" {
                return Ok(scd);
            }
            // The size counts from the tag.
            let size = u32_at(data, start + 4)? as usize;
            if size < 8 {
                return Err(FormatError::Unsupported(".scd chunk without a size"));
            }
            let mut chunk = Chunk {
                data: slice_at(data, start, size)?,
                at: 8,
            };
            match (tag, version) {
                (b"CFG0", _) => {
                    scd.max_drag_speed = chunk.float()?;
                    scd.inertia = 0.0;
                }
                (b"CFG1", _) => {
                    scd.max_drag_speed = chunk.float()?;
                    scd.inertia = chunk.float()?;
                }
                (b"BDY0" | b"BDY1" | b"BDY2" | b"BDY3" | b"BDY4" | b"BDY5", 1) => {
                    scd.bodies.push(Body::parse_v1(&mut chunk, tag[3] - b'0')?);
                }
                (b"BDY0" | b"BDY1", _) => scd.bodies.push(Body::parse_v2(&mut chunk)?),
                (b"CSR0" | b"CSR1" | b"CSR2", _) => {
                    scd.joints.push(Joint::parse(&mut chunk, tag[3] - b'0')?);
                }
                (b"ACT0", _) => scd.springs.push(Spring::parse(&mut chunk)?),
                // The game passes over all others too.
                _ => {}
            }
            start += size;
        }
    }
}

/// Reads the fields of a chunk in order.
struct Chunk<'a> {
    data: &'a [u8],
    at: usize,
}

impl Chunk<'_> {
    fn next(&mut self) -> usize {
        self.at += 4;
        self.at - 4
    }

    fn int(&mut self) -> Result<i32> {
        let at = self.next();
        i32_at(self.data, at)
    }

    fn float(&mut self) -> Result<f32> {
        let at = self.next();
        f32_at(self.data, at)
    }

    fn floats<const N: usize>(&mut self) -> Result<[f32; N]> {
        let at = self.at;
        self.at += N * 4;
        f32s_at(self.data, at)
    }

    fn vec3(&mut self) -> Result<Vec3> {
        self.floats().map(Vec3::from_array)
    }

    /// The offset of a name counts from the tag.
    fn name(&mut self) -> Result<String> {
        let at = self.next();
        cstr_at(self.data, u32_at(self.data, at)? as usize)
    }
}

impl Body {
    /// Version 1. Each kind adds fields to the one before.
    fn parse_v1(c: &mut Chunk, kind: u8) -> Result<Self> {
        let bone = c.name()?;
        let flags = if kind >= 2 { Some(c.int()?) } else { None };
        let center = if kind >= 5 { c.vec3()? } else { Vec3::ZERO };
        let axis = c.vec3()?;
        let [max, min] = if kind >= 3 {
            c.floats()?
        } else {
            [180.0, -180.0]
        };
        // Without flags, an axis is one that the body does not turn about.
        let flags = flags.unwrap_or(i32::from(axis != Vec3::ZERO));
        let (shape, shape_offset, shape_rotation) = parse_shape(c, kind >= 4)?;
        let motion = match c.int()? {
            4 => Motion::Animated,
            5 => Motion::Fixed,
            _ => Motion::Free,
        };
        let filter = c.int()?;
        let [mass, friction, restitution, _unread] = c.floats()?;
        let [damping, turn_damping, gravity] = c.floats()?;
        let model_drag = if kind >= 1 { c.float()? } else { 0.0 };
        let own_drag = if kind >= 4 { c.float()? } else { 0.0 };
        Ok(Self {
            bone,
            motion,
            shape,
            shape_offset,
            shape_rotation,
            turn: Turn::new(flags, axis, min, max),
            keeps_center: flags & 4 != 0,
            center,
            filter,
            mass,
            friction,
            resting_friction: friction,
            restitution,
            damping,
            turn_damping,
            gravity,
            model_drag,
            own_drag,
            center_offset: c.vec3()?,
            inertia_factor: c.vec3()?,
        })
    }

    /// The other versions, in which both kinds have the same fields.
    fn parse_v2(c: &mut Chunk) -> Result<Self> {
        let bone = c.name()?;
        let flags = c.int()?;
        let center = c.vec3()?;
        let axis = c.vec3()?;
        let [max, min] = c.floats()?;
        let (shape, shape_offset, shape_rotation) = parse_shape(c, true)?;
        let motion = match c.int()? {
            0 => Motion::Fixed,
            1 => Motion::Animated,
            2 => Motion::Free,
            _ => return Err(FormatError::Unsupported(".scd kind of motion")),
        };
        // For the physics library (a guess of the decomp).
        let _quality = c.int()?;
        let filter = c.int()?;
        let mass = c.float()?;
        let [friction, resting_friction, restitution, damping] = c.floats()?;
        let [turn_damping, gravity] = c.floats()?;
        // Goes beside gravity to the physics library. Always 1 in version 1.
        let _time_factor = c.float()?;
        let [model_drag, own_drag] = c.floats()?;
        Ok(Self {
            bone,
            motion,
            shape,
            shape_offset,
            shape_rotation,
            turn: Turn::new(flags, axis, min, max),
            keeps_center: flags & 4 != 0,
            center,
            filter,
            mass,
            friction,
            resting_friction,
            restitution,
            damping,
            turn_damping,
            gravity,
            model_drag,
            own_drag,
            center_offset: c.vec3()?,
            inertia_factor: c.vec3()?,
        })
    }
}

impl Turn {
    fn new(flags: i32, axis: Vec3, min: f32, max: f32) -> Self {
        match flags & 3 {
            0 => Self::Free,
            1 => Self::Swing { axis },
            _ => Self::Twist { axis, min, max },
        }
    }
}

/// The shape, its offset and its rotation.
fn parse_shape(c: &mut Chunk, has_rounding: bool) -> Result<(Shape, Vec3, Vec3)> {
    let kind = c.int()?;
    let rounding = if has_rounding { c.float()? } else { 0.05 };
    let offset = c.vec3()?;
    let rotation = c.vec3()?;
    let size: [f32; 7] = c.floats()?;
    let shape = match kind {
        1 => Shape::Box {
            half: Vec3::new(size[0], size[1], size[2]),
            rounding,
        },
        2 => Shape::Sphere { radius: size[0] },
        3 => Shape::Convex { size, rounding },
        4 => Shape::Capsule {
            radius: size[0],
            ends: [size[2], size[5]],
        },
        _ => return Err(FormatError::Unsupported(".scd kind of shape")),
    };
    Ok((shape, offset, rotation))
}

impl Joint {
    fn parse(c: &mut Chunk, version: u8) -> Result<Self> {
        let bones = [c.name()?, c.name()?];
        let kind = c.int()?;
        // The game also knows 0 to 2, which no file uses.
        if kind != 3 && kind != 6 {
            return Err(FormatError::Unsupported(".scd kind of joint"));
        }
        let pivots = [c.vec3()?, c.vec3()?];
        let [stabilization, break_limit] = c.floats()?;
        let axes = [c.vec3()?, c.vec3()?];
        let second_axes = [c.vec3()?, c.vec3()?];
        let [max_angle, min_angle] = c.floats()?;
        let [friction, limit_strength] = if version >= 1 {
            c.floats()?
        } else {
            [0.0, 0.15]
        };
        // The game reads more fields after these, but does not use them for a
        // hinge. For a ragdoll joint it uses one, whose meaning is not known.
        let swing = if kind == 6 {
            let [plane_max, plane_min, cone_max] = c.floats()?;
            Some(Swing {
                plane_min,
                plane_max,
                cone_max,
            })
        } else {
            None
        };
        let mut i = 0;
        let ends = bones.map(|bone| {
            let axis = axes[i];
            let end = JointEnd {
                bone,
                pivot: pivots[i],
                axis,
                second_axis: axis.cross(second_axes[i]).cross(axis),
            };
            i += 1;
            end
        });
        Ok(Self {
            ends,
            stabilization,
            break_limit,
            min_angle,
            max_angle,
            friction,
            limit_strength,
            swing,
        })
    }
}

impl Spring {
    fn parse(c: &mut Chunk) -> Result<Self> {
        let bones = [c.name()?, c.name()?];
        if c.int()? != 0 {
            return Err(FormatError::Unsupported(".scd kind of force"));
        }
        let points = [c.vec3()?, c.vec3()?];
        let [length, strength, damping] = c.floats()?;
        let flags = c.int()?;
        Ok(Self {
            bones,
            points,
            length: (length >= 0.0).then_some(length),
            strength,
            damping,
            pushes: flags & 1 != 0,
            pulls: flags & 2 != 0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT_A: &[u8] = b"SCD_a\0\0\0";
    const TEXT_B: &[u8] = b"b_C_Head\0\0\0\0";

    enum F {
        /// A name, by its offset behind the fields.
        Name(u32),
        Int(i32),
        Floats(Vec<f32>),
    }
    use F::*;

    fn chunk(tag: &[u8; 4], fields: &[F]) -> Vec<u8> {
        let len: usize = fields
            .iter()
            .map(|f| if let Floats(v) = f { v.len() * 4 } else { 4 })
            .sum();
        let names = 8 + len as u32;
        let mut d = tag.to_vec();
        d.extend((names + (TEXT_A.len() + TEXT_B.len()) as u32).to_le_bytes());
        for field in fields {
            match field {
                Name(offset) => d.extend((names + offset).to_le_bytes()),
                Int(i) => d.extend(i.to_le_bytes()),
                Floats(v) => v.iter().for_each(|f| d.extend(f.to_le_bytes())),
            }
        }
        d.extend(TEXT_A);
        d.extend(TEXT_B);
        d
    }

    fn file(version: u8, chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut d = b"#SCD\xFE\xFF".to_vec();
        d.push(version);
        d.resize(CHUNKS_START, 0);
        d.extend(chunks.concat());
        d.extend(b"END0\x08\0\0\0");
        d
    }

    /// `n` numbers from `first` on, so that each field has its own.
    fn count(first: u32, n: u32) -> F {
        Floats((first..first + n).map(|i| i as f32).collect())
    }

    #[test]
    fn a_body_of_version_1_with_all_fields() {
        let body = chunk(
            b"BDY5",
            &[
                Name(0),
                Int(6),
                count(1, 3),
                Floats(vec![0.0, 1.0, 0.0, 30.0, -20.0]),
                Int(1),
                count(10, 14),
                Int(4),
                Int(16),
                count(30, 15),
            ],
        );
        let scd = Scd::parse(&file(1, &[body])).unwrap();
        let expected = Body {
            bone: "SCD_a".into(),
            motion: Motion::Animated,
            shape: Shape::Box {
                half: Vec3::new(17.0, 18.0, 19.0),
                rounding: 10.0,
            },
            shape_offset: Vec3::new(11.0, 12.0, 13.0),
            shape_rotation: Vec3::new(14.0, 15.0, 16.0),
            turn: Turn::Twist {
                axis: Vec3::Y,
                min: -20.0,
                max: 30.0,
            },
            keeps_center: true,
            center: Vec3::new(1.0, 2.0, 3.0),
            filter: 16,
            mass: 30.0,
            friction: 31.0,
            resting_friction: 31.0,
            restitution: 32.0,
            damping: 34.0,
            turn_damping: 35.0,
            gravity: 36.0,
            model_drag: 37.0,
            own_drag: 38.0,
            center_offset: Vec3::new(39.0, 40.0, 41.0),
            inertia_factor: Vec3::new(42.0, 43.0, 44.0),
        };
        assert_eq!(scd.bodies, [expected]);
        assert_eq!((scd.max_drag_speed, scd.inertia), (10.0, 0.0));
    }

    /// Fields come in one after the other from kind to kind, so the last one is
    /// right only if all before it are.
    #[test]
    fn older_kinds_of_bodies_lack_fields() {
        for kind in 0..6u8 {
            let mut fields = vec![Name(0)];
            if kind >= 2 {
                fields.push(Int(1));
            }
            if kind >= 5 {
                fields.push(count(0, 3));
            }
            fields.push(Floats(vec![1.0, 0.0, 0.0]));
            if kind >= 3 {
                fields.push(count(0, 2));
            }
            fields.push(Int(4));
            if kind >= 4 {
                fields.push(count(9, 1));
            }
            fields.extend([count(10, 13), Int(0), Int(19), count(30, 7)]);
            fields.push(count(50, u32::from(kind >= 1) + u32::from(kind >= 4)));
            fields.push(count(60, 6));
            let tag = [b'B', b'D', b'Y', b'0' + kind];
            let scd = Scd::parse(&file(1, &[chunk(&tag, &fields)])).unwrap();
            let body = &scd.bodies[0];
            assert_eq!(body.turn, Turn::Swing { axis: Vec3::X }, "kind {kind}");
            assert_eq!(body.motion, Motion::Free);
            let capsule = Shape::Capsule {
                radius: 16.0,
                ends: [18.0, 21.0],
            };
            assert_eq!(body.shape, capsule);
            assert_eq!((body.filter, body.mass, body.gravity), (19, 30.0, 36.0));
            assert_eq!(body.model_drag, if kind >= 1 { 50.0 } else { 0.0 });
            assert_eq!(body.own_drag, if kind >= 4 { 51.0 } else { 0.0 });
            assert_eq!(body.inertia_factor, Vec3::new(63.0, 64.0, 65.0));
        }
    }

    #[test]
    fn a_body_of_version_2() {
        let fields = [
            Name(0),
            Int(0),
            count(1, 8),
            Int(2),
            count(10, 14),
            Int(2),
            Int(3),
            Int(25),
            count(30, 16),
        ];
        let body = &Scd::parse(&file(2, &[chunk(b"BDY0", &fields)]))
            .unwrap()
            .bodies[0];
        assert_eq!(body.shape, Shape::Sphere { radius: 17.0 });
        assert_eq!((body.motion, body.turn), (Motion::Free, Turn::Free));
        assert_eq!((body.filter, body.mass), (25, 30.0));
        assert_eq!((body.friction, body.resting_friction), (31.0, 32.0));
        assert_eq!((body.damping, body.turn_damping), (34.0, 35.0));
        assert_eq!(body.gravity, 36.0);
        assert_eq!((body.model_drag, body.own_drag), (38.0, 39.0));
        assert_eq!(body.inertia_factor, Vec3::new(43.0, 44.0, 45.0));
    }

    #[test]
    fn joints_springs_and_settings() {
        let joint = |tag, kind, limits| {
            let fields = [
                Name(0),
                Name(TEXT_A.len() as u32),
                Int(kind),
                count(1, 8),
                Floats([Vec3::X, Vec3::Y].map(|v| v.to_array()).concat()),
                // Not at right angles to the first ones.
                Floats([Vec3::ONE, Vec3::ONE].map(|v| v.to_array()).concat()),
                count(20, limits),
            ];
            chunk(tag, &fields)
        };
        let spring = |length| {
            let fields = [
                Name(0),
                Name(TEXT_A.len() as u32),
                Int(0),
                count(1, 6),
                Floats(vec![length, 7.0, 8.0]),
                Int(2),
            ];
            chunk(b"ACT0", &fields)
        };
        let scd = Scd::parse(&file(
            2,
            &[
                chunk(b"CFG1", &[Floats(vec![5.0, 0.5])]),
                joint(b"CSR0", 3, 2),
                joint(b"CSR2", 6, 7),
                chunk(b"NEW0", &[]),
                spring(-1.0),
                spring(0.25),
            ],
        ))
        .unwrap();
        assert_eq!((scd.max_drag_speed, scd.inertia), (5.0, 0.5));

        let [hinge, ragdoll] = &scd.joints[..] else {
            panic!()
        };
        let [a, b] = &hinge.ends;
        assert_eq!((a.bone.as_str(), b.bone.as_str()), ("SCD_a", "b_C_Head"));
        assert_eq!(b.pivot, Vec3::new(4.0, 5.0, 6.0));
        assert_eq!(a.second_axis, Vec3::new(0.0, 1.0, 1.0));
        assert_eq!(b.second_axis, Vec3::new(1.0, 0.0, 1.0));
        assert_eq!((hinge.stabilization, hinge.break_limit), (7.0, 8.0));
        assert_eq!((hinge.max_angle, hinge.min_angle), (20.0, 21.0));
        assert_eq!((hinge.friction, hinge.limit_strength), (0.0, 0.15));
        assert_eq!(hinge.swing, None);
        assert_eq!((ragdoll.friction, ragdoll.limit_strength), (22.0, 23.0));
        let swing = Swing {
            plane_max: 24.0,
            plane_min: 25.0,
            cone_max: 26.0,
        };
        assert_eq!(ragdoll.swing, Some(swing));

        assert_eq!(scd.springs[0].length, None);
        assert_eq!(scd.springs[1].length, Some(0.25));
        assert_eq!(scd.springs[1].points[1], Vec3::new(4.0, 5.0, 6.0));
        assert!(!scd.springs[1].pushes && scd.springs[1].pulls);
    }

    #[test]
    fn broken_files_are_errors() {
        let good = file(1, &[chunk(b"CFG0", &[count(5, 1)])]);
        assert!(Scd::parse(&good).is_ok());
        // Without the end, and with a chunk that would never end.
        assert!(Scd::parse(&good[..good.len() - 8]).is_err());
        let mut endless = good.clone();
        endless[CHUNKS_START + 4..CHUNKS_START + 8].fill(0);
        assert!(Scd::parse(&endless).is_err());
        let mut big_endian = good;
        big_endian[8] = 1;
        assert!(Scd::parse(&big_endian).is_err());
    }
}

//! Which fighter the player means when locking on: the part of the game's
//! `MobTarget` that looks at the screen. The simulation gets the answer with
//! the buttons ([`PlayerInput::with_pick`]), and checks it.

use glam::{Mat4, Vec2, Vec3};
use toki_sim::{BattleWorld, PlayerInput};

use crate::controls;

/// Within this many metres a fighter counts as near (`.lcp` `+0xe0`).
const NEAR: f32 = 10.0;
/// How far the stick has to be tilted, squared.
const TILTED: f32 = 0.0025;

/// What the player does besides the buttons.
#[derive(Debug, Clone, Copy, Default)]
pub struct Hints {
    /// The stick that turns the camera: `+x` right, `+y` up.
    pub stick: (f32, f32),
    /// Where the mouse wheel turned.
    pub wheel: f32,
}

/// How the player sees the battle.
#[derive(Debug, Clone, Copy)]
pub struct Sight {
    pub view_proj: Mat4,
    /// Width by height.
    pub aspect: f32,
}

impl Sight {
    /// The place on the screen from its middle, `+y` up, in halves of its
    /// height. None beyond its edges.
    fn place(&self, point: Vec3) -> Option<Vec2> {
        let p = self.view_proj * point.extend(1.0);
        let place = Vec2::new(p.x, p.y) / p.w;
        (p.w > 0.0 && place.abs().max_element() <= 1.0)
            .then(|| place * Vec2::new(self.aspect, 1.0))
    }
}

/// Remembers what has to be let go of before it counts again.
#[derive(Debug, Clone, Copy, Default)]
pub struct TargetPicker {
    is_tilted: bool,
    is_pressed: bool,
}

impl TargetPicker {
    /// Adds to `input` whom the fighter `me` means, if it is another one than
    /// it aims at now.
    pub fn add_to(
        &mut self,
        input: PlayerInput,
        world: &BattleWorld,
        me: usize,
        hints: Hints,
        sight: Sight,
    ) -> PlayerInput {
        let map = controls::sim_buttons();
        let stick = Vec2::from(hints.stick);
        let is_tilted = stick.length_squared() >= TILTED;
        let is_pressed = input.buttons & (map.lock_on | map.switch_target) != 0;
        let flick = (is_tilted && !self.is_tilted).then_some(stick);
        let press = is_pressed && !self.is_pressed;
        *self = Self {
            is_tilted,
            is_pressed,
        };
        let Some(own) = world.fighters.get(me) else {
            return input;
        };
        let targets = world.targets_of(me);
        let wheel = (hints.wheel != 0.0).then_some(hints.wheel > 0.0);
        let pick = match own.lock_on {
            // It lies there, so that the next one follows by itself.
            Some(now) if !world.is_ally(me, now) && world.fighters[now].needs_help() => {
                nearest(world, me, &targets, sight)
            }
            Some(now) => match (flick, wheel) {
                (Some(way), _) => by_stick(world, now, &targets, way, sight),
                (_, Some(is_back)) => next(now, &targets, is_back),
                // Its commands stand still.
                _ if own.stats.ko && press => next(now, &targets, false),
                _ => None,
            },
            None if is_pressed => nearest(world, me, &targets, sight),
            None => None,
        };
        input.with_pick(pick)
    }
}

/// The one after this in the list, or before it (`MobTarget::UpdateButton`).
fn next(now: usize, targets: &[usize], is_back: bool) -> Option<usize> {
    let next = match is_back {
        true => targets.iter().rev().find(|&&t| t < now).or(targets.last()),
        false => targets.iter().find(|&&t| t > now).or(targets.first()),
    };
    next.copied().filter(|&next| next != now)
}

/// The best one to begin with (`MobTarget::Select`): near and on the screen,
/// near, on the screen, any. Of several the nearest, and enemies first.
fn nearest(world: &BattleWorld, me: usize, targets: &[usize], sight: Sight) -> Option<usize> {
    let own = world.fighters[me].center();
    let rank = |&target: &usize| {
        let center = world.fighters[target].center();
        let distance = center.distance(own);
        let is_seen = sight.place(center).is_some();
        let kind = match (distance < NEAR, is_seen) {
            (true, true) => 0,
            (true, false) => 1,
            (false, true) => 2,
            (false, false) => 3,
        };
        (world.is_ally(me, target), kind, distance)
    };
    let mut targets: Vec<_> = targets.iter().map(|t| (rank(t), *t)).collect();
    targets.sort_by(|((a, b, c), _), ((x, y, z), _)| (a, b).cmp(&(x, y)).then(c.total_cmp(z)));
    targets.first().map(|(_, target)| *target)
}

/// The one that the stick points to from the target on the screen
/// (`MobTarget::SelectByStick`), else the nearest to that target.
fn by_stick(
    world: &BattleWorld,
    now: usize,
    targets: &[usize],
    way: Vec2,
    sight: Sight,
) -> Option<usize> {
    let widest = std::f32::consts::FRAC_PI_2;
    let half_diagonal = Vec2::new(sight.aspect, 1.0).length();
    let center = |target: usize| world.fighters[target].center();
    let others = || targets.iter().copied().filter(|&target| target != now);
    let from = sight.place(center(now)).unwrap_or(Vec2::ZERO);
    let score = |target: usize| {
        let to = sight.place(center(target))? - from;
        let angle = way.angle_to(to).abs();
        // The better, the straighter and the nearer.
        (angle <= widest).then(|| {
            let straight = (1.0 - angle / widest) * 0.5;
            (straight + 0.5 - 0.5 * to.length() / half_diagonal, target)
        })
    };
    let best = others()
        .filter_map(score)
        .max_by(|(a, _), (b, _)| a.total_cmp(b));
    best.map(|(_, target)| target).or_else(|| {
        let distance = |target: usize| center(target).distance_squared(center(now));
        others().min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
    })
}

#[cfg(test)]
mod tests {
    use toki_sim::{BattleCamera, Team};

    use super::*;

    const ASPECT: f32 = 16.0 / 9.0;

    /// The player at the origin looks along +Z at three opponents: 1 in the
    /// middle, 2 on the left, 3 on the right and farther away.
    fn world() -> BattleWorld {
        use Team::{Alpha, Beta};
        let mut world = BattleWorld::new_battle(&[Alpha, Beta, Beta, Beta]);
        let places = [[0.0, 0.0], [0.0, 12.0], [-4.0, 12.0], [6.0, 16.0]];
        for (fighter, [x, z]) in world.fighters.iter_mut().zip(places) {
            fighter.position = Vec3::new(x, 1.0, z);
        }
        world
    }

    fn sight() -> Sight {
        let mut camera = BattleCamera::default();
        camera.look_at(Vec3::new(0.0, 2.0, -5.0), Vec3::new(0.0, 1.0, 12.0));
        Sight {
            view_proj: camera.view_projection(ASPECT),
            aspect: ASPECT,
        }
    }

    fn pick(
        picker: &mut TargetPicker,
        world: &BattleWorld,
        buttons: u32,
        hints: Hints,
    ) -> Option<usize> {
        let input = PlayerInput {
            buttons,
            ..Default::default()
        };
        picker.add_to(input, world, 0, hints, sight()).pick()
    }

    #[test]
    fn a_flick_of_the_stick_goes_that_way_once() {
        let mut world = world();
        let mut picker = TargetPicker::default();
        let flick = |x| Hints {
            stick: (x, 0.0),
            ..Hints::default()
        };
        world.fighters[0].lock_on = Some(1);
        assert_eq!(pick(&mut picker, &world, 0, flick(-0.8)), Some(2));
        assert_eq!(pick(&mut picker, &world, 0, flick(-0.8)), None);
        assert_eq!(pick(&mut picker, &world, 0, flick(0.0)), None);
        assert_eq!(pick(&mut picker, &world, 0, flick(0.8)), Some(3));
        pick(&mut picker, &world, 0, flick(0.0));
        // Nobody is there: the nearest to the target.
        world.fighters[0].lock_on = Some(3);
        assert_eq!(pick(&mut picker, &world, 0, flick(1.0)), Some(1));
    }

    #[test]
    fn the_wheel_goes_through_the_list() {
        let mut world = world();
        let mut picker = TargetPicker::default();
        world.fighters[0].lock_on = Some(1);
        let mut turn = |wheel| {
            let hints = Hints {
                wheel,
                ..Hints::default()
            };
            pick(&mut picker, &world, 0, hints)
        };
        assert_eq!([turn(-1.0), turn(1.0), turn(0.0)], [Some(2), Some(3), None]);
    }

    #[test]
    fn begins_with_who_is_in_view() {
        let mut world = world();
        let mut picker = TargetPicker::default();
        world.fighters[0].lock_on = None;
        // Closer than the others, but not near, and behind the camera.
        world.fighters[2].position = Vec3::new(0.0, 1.0, -11.0);
        let lock = controls::sim_buttons().lock_on;
        assert_eq!(pick(&mut picker, &world, 0, Hints::default()), None);
        assert_eq!(pick(&mut picker, &world, lock, Hints::default()), Some(1));
        world.fighters[2].position.z = -6.0;
        assert_eq!(pick(&mut picker, &world, lock, Hints::default()), Some(2));
    }

    #[test]
    fn alone_with_an_opponent_there_is_no_other() {
        let mut world = BattleWorld::new_training_arena();
        let mut picker = TargetPicker::default();
        world.fighters[0].lock_on = Some(1);
        let hints = Hints {
            stick: (1.0, 0.0),
            wheel: 1.0,
        };
        assert_eq!(pick(&mut picker, &world, 0, hints), None);
    }
}

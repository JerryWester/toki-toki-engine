//! What comes before and after a fight: `DemoBegining` and `DemoResult` of the
//! decomp (`src/DBXV2/Game/Battle/`), with the lengths of their steps.
//!
//! It is part of the battle, because it decides when the controls count and
//! when time stands still. A battle in training mode has neither, as in the
//! game. What the steps look like is up to the cameras and the renderer.

use glam::Vec3;

use crate::checksum::{Checksum, StateHasher};
use crate::fighter::{Fighter, Team};
use crate::mob_state::MobStateId;
use crate::{BattleWorld, DamageState, FIGHTER_HALF_HEIGHT};

/// Entry of `<CODE>_PLAYER.bac` with a fighter's pose before the fight and
/// the camera around it.
const ENTRANCE: i32 = 0xd2;
/// Actions of the losers after the fight: lying on the ground and in the air.
const LIES: i32 = 0x51;
const FLOATS: i32 = 0xc8;

/// Ticks before the controls count.
pub const INTRO_TICKS: usize =
    (Step::Entrance.ticks() + Step::Ready.ticks() + Step::Go.ticks()) as usize;
/// The game's entrance has gone on for this long before the picture shows.
pub const INTRO_LEAD: u32 = 30;
/// Ticks into the entrance after which the view goes over to that of the
/// fight, and for how long (`CameraSystem::FLAG_LEAVE_DEFAULT`).
pub(crate) const VIEW_LEAVES: u32 = 168;
pub(crate) const VIEW_LEAVE_TICKS: u32 = 36;

/// Ticks of the last step after which it says who won.
const VERDICT: u16 = 60;
/// Ticks that the screen takes to turn white, and to clear up again.
const TO_WHITE: f32 = 30.0;
const FROM_WHITE: f32 = 60.0;
/// The speed of slow motion, in tenths (`KoSlow`).
const SLOW: u16 = 3;

/// The steps of both sequences, with the fight in between.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    /// Each fighter in a pose, seen by a camera that goes around them. The game
    /// begins half a second earlier, behind its loading screen.
    Entrance,
    /// "READY?"
    Ready,
    /// "FIGHT!!!"
    Go,
    Fight,
    /// The hit that decided the fight.
    Ko,
    /// Time stands still.
    KoStop,
    KoSlow,
    /// The screen turns white.
    FadeOut,
    White,
    /// Still white, with the fighters back where they started.
    Placed,
    FadeIn,
    /// Shows the winner, or the loser to themselves.
    Result,
    Over,
}

impl Step {
    const fn ticks(self) -> u16 {
        match self {
            Self::Entrance => 102,
            Self::Ready => 96,
            Self::Go => 42,
            Self::Fight | Self::Over => 0,
            Self::Ko => 6,
            Self::KoStop => 60,
            Self::KoSlow | Self::FadeOut => 42,
            Self::White => 12,
            Self::Placed => 30,
            Self::FadeIn => 60,
            Self::Result => 183,
        }
    }

    fn next(self) -> Self {
        match self {
            Self::Entrance => Self::Ready,
            Self::Ready => Self::Go,
            Self::Go => Self::Fight,
            Self::Fight => Self::Ko,
            Self::Ko => Self::KoStop,
            Self::KoStop => Self::KoSlow,
            Self::KoSlow => Self::FadeOut,
            Self::FadeOut => Self::White,
            Self::White => Self::Placed,
            Self::Placed => Self::FadeIn,
            Self::FadeIn => Self::Result,
            Self::Result | Self::Over => Self::Over,
        }
    }
}

/// How the fight went for one player.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Won,
    Lost,
    Draw,
}

/// Who is in control after the hit that decided the fight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// The players, until the screen is white, as in the game.
    Full,
    /// Nobody. The game online only lets the fight go on for two seconds;
    /// Jerry wants to see the full ending there too. Without controls, no late
    /// input can take back a step of it.
    Online,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Demo {
    ending: Ending,
    step: Step,
    /// The tick of the step, from 1. 0 before its first.
    ticks: u16,
    /// Nobody in a draw. Counts from [`Step::KoStop`] on.
    winner: Option<Team>,
    /// Where the fighters started, and which way they faced.
    starts: Vec<(Vec3, Vec3)>,
}

impl Demo {
    pub fn step(&self) -> Step {
        self.step
    }

    /// Ticks of the step before this one.
    pub fn frame(&self) -> u16 {
        self.ticks.saturating_sub(1)
    }

    pub fn is_intro(&self) -> bool {
        self.step < Step::Fight
    }

    pub fn is_over(&self) -> bool {
        self.step == Step::Over
    }

    /// Whether the gauges and all that show.
    pub fn shows_hud(&self) -> bool {
        self.step == Step::Fight
    }

    /// Whether the controls move the fighters.
    fn has_controls(&self) -> bool {
        let end = match self.ending {
            Ending::Full => Step::White,
            Ending::Online => Step::Ko,
        };
        !self.is_intro() && self.step < end
    }

    /// How white the screen is, 0 to 1.
    pub fn white(&self) -> f32 {
        let frame = f32::from(self.frame());
        match self.step {
            Step::FadeOut => (frame / TO_WHITE).min(1.0),
            Step::White | Step::Placed => 1.0,
            Step::FadeIn => 1.0 - frame / FROM_WHITE,
            _ => 0.0,
        }
    }

    /// Ticks since it says who won, once it does.
    pub fn verdict_frame(&self) -> Option<u16> {
        match self.step {
            Step::Result => self.frame().checked_sub(VERDICT),
            _ => None,
        }
    }

    pub fn verdict(&self, team: Team) -> Verdict {
        match self.winner {
            None => Verdict::Draw,
            Some(winner) if winner == team => Verdict::Won,
            Some(_) => Verdict::Lost,
        }
    }

    /// In slow motion, how much of the last tick's way the picture has gone.
    pub fn slow_share(&self) -> Option<f32> {
        (self.step == Step::KoSlow)
            .then(|| 1.0 - f32::from((10 - self.ticks * SLOW % 10) % 10) / 10.0)
    }

    /// Ticks since the entrance began, while the fight has yet to.
    pub(crate) fn intro_tick(&self) -> Option<u32> {
        let before = match self.step {
            Step::Entrance => 0,
            Step::Ready => Step::Entrance.ticks(),
            Step::Go => Step::Entrance.ticks() + Step::Ready.ticks(),
            _ => return None,
        };
        Some(u32::from(before + self.frame()))
    }

    /// Whether the screen is white, with the fighters where the fight left them.
    pub(crate) fn is_white(&self) -> bool {
        self.step == Step::White
    }

    /// Whether this is the tick in which all that is left of the fight ends,
    /// behind the white screen (`MainSystem::ResetRound`): attacks, effects,
    /// and the sounds of the fighters.
    pub fn clears_the_stage(&self) -> bool {
        self.step == Step::White && self.ticks == 1
    }

    /// Whether this is the tick that puts the fighters back.
    pub(crate) fn places(&self) -> bool {
        self.step == Step::Placed && self.ticks == 1
    }

    /// Goes on by a tick. Says whether the fighters do too.
    fn advance(&mut self) -> bool {
        if matches!(self.step, Step::Fight | Step::Over) {
            return true;
        }
        self.ticks += 1;
        if self.ticks > self.step.ticks() {
            self.step = self.step.next();
            self.ticks = 1;
        }
        match self.step {
            Step::KoStop => false,
            Step::KoSlow => {
                let gone = |ticks: u16| (ticks * SLOW).div_ceil(10);
                gone(self.ticks) > gone(self.ticks - 1)
            }
            _ => true,
        }
    }
}

impl BattleWorld {
    /// Gives this battle its beginning and end. Call it once the fighters are
    /// in place and before the first tick.
    pub fn begin_demo(&mut self, ending: Ending) {
        for fighter in &mut self.fighters {
            // The players lock on themselves once they can.
            fighter.lock_on = None;
            fighter.is_played |= ending == Ending::Online;
        }
        self.demo = Some(Demo {
            ending,
            step: Step::Entrance,
            ticks: 0,
            winner: None,
            starts: (self.fighters.iter())
                .map(|f| (f.position, f.facing))
                .collect(),
        });
    }

    /// Whether the fight has yet to begin, so that no input counts.
    pub fn is_in_intro(&self) -> bool {
        self.demo.as_ref().is_some_and(Demo::is_intro)
            || self.quest.as_ref().is_some_and(|q| q.is_intro())
    }

    /// Whether it is known how the battle ends.
    pub fn is_decided(&self) -> bool {
        self.demo.as_ref().is_some_and(|d| d.step() > Step::Fight)
            || self.quest.as_ref().is_some_and(|q| q.outcome().is_some())
    }

    /// Whether the gauges and all that show.
    pub fn shows_hud(&self) -> bool {
        self.demo.as_ref().is_none_or(Demo::shows_hud)
            && self.quest.as_ref().is_none_or(|q| q.shows_hud())
    }

    /// Whether there is nothing left to see.
    pub fn is_over(&self) -> bool {
        self.demo.as_ref().is_some_and(Demo::is_over)
            || self.quest.as_ref().is_some_and(|q| q.is_over())
    }

    /// In slow motion, the battle on its way from `before`, one tick ago, to
    /// this one. Only for the picture.
    pub fn in_slow_motion(&self, before: &Self) -> Option<Self> {
        let share = self.demo.as_ref()?.slow_share()?;
        let mut shown = self.clone();
        for (fighter, old) in shown.fighters.iter_mut().zip(&before.fighters) {
            fighter.move_back(old, share);
        }
        for shot in &mut shown.shots {
            if let Some(old) = before.shots.iter().find(|old| old.id == shot.id) {
                shot.position = old.position.lerp(shot.position, share);
                shot.base = old.base.lerp(shot.base, share);
            }
        }
        Some(shown)
    }

    /// One tick of the sequences, before the fighters move. Says whether they
    /// do, and whether the controls count.
    pub(crate) fn update_demo(&mut self) -> (bool, bool) {
        let Some(mut demo) = self.demo.take() else {
            return (true, true);
        };
        let before = demo.step;
        let moves = demo.advance();
        if demo.step == Step::Entrance && demo.ticks == 1 {
            self.fighters.iter_mut().for_each(Fighter::enter_stage);
        }
        if before == Step::Ko && demo.step != Step::Ko {
            demo.winner = self.last_team_standing();
        }
        if demo.clears_the_stage() {
            self.shots.clear();
            for fighter in &mut self.fighters {
                fighter.statuses.barrier = None;
                fighter.change_state(MobStateId::Fw);
            }
        }
        if demo.places() {
            self.place_for_result(&demo);
        }
        let has_controls = demo.has_controls();
        self.demo = Some(demo);
        (moves, has_controls)
    }

    /// Ends the fight once no more than one team has anyone standing.
    pub(crate) fn watch_for_ko(&mut self) {
        let is_one_left = {
            let mut standing = self.fighters.iter().filter(|f| !f.stats.ko);
            let first = standing.next().map(|f| f.team);
            standing.all(|f| Some(f.team) == first)
        };
        let has_opponents = self.fighters.windows(2).any(|f| f[0].team != f[1].team);
        let is_decided = has_opponents && is_one_left;
        if let Some(demo) = &mut self.demo
            && demo.step == Step::Fight
            && is_decided
        {
            (demo.step, demo.ticks) = (Step::Ko, 0);
        }
    }

    fn last_team_standing(&self) -> Option<Team> {
        let mut standing = self.fighters.iter().filter(|f| !f.stats.ko);
        let team = standing.next()?.team;
        standing.all(|f| f.team == team).then_some(team)
    }

    /// `DemoResult::PlaceTeams`: everyone back to where they started, the
    /// losers down.
    fn place_for_result(&mut self, demo: &Demo) {
        self.shots.clear();
        for (fighter, &(position, facing)) in self.fighters.iter_mut().zip(&demo.starts) {
            fighter.statuses.barrier = None;
            let feet = position - Vec3::Y * FIGHTER_HALF_HEIGHT;
            fighter.floor = (self.terrain)
                .move_body(feet, feet, fighter.body, false)
                .floor;
            // `DrPlaceChara`: on the ground, if there is any within 1.
            let position = if (feet.y - fighter.floor).abs() <= 1.0 {
                position.with_y(fighter.floor + FIGHTER_HALF_HEIGHT)
            } else {
                position
            };
            fighter.place_for_result(position, facing, demo.winner == Some(fighter.team));
        }
    }
}

impl Fighter {
    /// Shows this fighter `share` of the way from where it was a tick ago.
    fn move_back(&mut self, old: &Self, share: f32) {
        let between = |a: f32, b: f32| a + (b - a) * share;
        self.position = old.position.lerp(self.position, share);
        self.facing = (old.facing.lerp(self.facing, share)).normalize_or(self.facing);
        self.pitch = between(old.pitch, self.pitch);
        self.lean = between(old.lean, self.lean);
        self.floor = between(old.floor, self.floor);
        self.mob_action.move_back(&old.mob_action, share);
    }

    /// Strikes the pose before the fight.
    fn enter_stage(&mut self) {
        self.perform(ENTRANCE);
    }

    /// Does something by itself, if it can.
    pub(crate) fn perform(&mut self, action: i32) {
        if self.mob_action.has_action(action) {
            self.change_state(MobStateId::Skill);
            self.start_action(action);
        }
    }

    fn place_for_result(&mut self, position: Vec3, facing: Vec3, has_won: bool) {
        // Where the fight left the target no longer counts: hovering, this
        // fighter would tilt to it, and stay that way.
        self.target = None;
        // Whatever held the body ends with its state.
        self.change_state(MobStateId::Fw);
        self.damage = DamageState::new(self.id);
        self.stats.reset_combo();
        self.position = position;
        self.facing = facing;
        self.velocity = Vec3::ZERO;
        self.path = None;
        (self.turn, self.lean) = (0.0, 0.0);
        (self.pitch, self.pitch_to) = (0.0, 0.0);
        self.air_lock = false;
        // There is ground where it starts, unless the stage has none.
        self.airborne = self.altitude() > 1.0;
        if has_won {
            self.change_state(MobStateId::Fw);
        } else {
            self.change_state(MobStateId::Dead);
            self.play_or_finish(if self.airborne { FLOATS } else { LIES });
        }
    }
}

impl Checksum for Demo {
    fn checksum(&self, h: &mut StateHasher) {
        let Self {
            ending,
            step,
            ticks,
            winner,
            // Known since before the first tick.
            starts: _,
        } = self;
        (*ending as u8).checksum(h);
        (*step as u8).checksum(h);
        ticks.checksum(h);
        winner.checksum(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlayerInput;
    use crate::camera_system::CameraSystem;
    use crate::checksum::checksum_of;
    use crate::scenario::{ScriptedInputs, demo_world};

    /// A world whose fight has just begun.
    fn fight(ending: Ending) -> BattleWorld {
        let mut world = demo_world(false);
        world.begin_demo(ending);
        for _ in 0..INTRO_TICKS {
            world.step(&[]);
        }
        world
    }

    fn step(world: &BattleWorld) -> Step {
        world.demo.as_ref().unwrap().step()
    }

    fn knock_out(world: &mut BattleWorld, index: usize) {
        world.fighters[index].health = 0.0;
        world.fighters[index].change_state(MobStateId::Dead);
    }

    /// The steps from here on, with their lengths in ticks.
    fn steps(world: &mut BattleWorld) -> Vec<(Step, usize)> {
        let mut steps: Vec<(Step, usize)> = Vec::new();
        while !world.is_over() {
            world.step(&[]);
            match steps.last_mut() {
                Some((last, ticks)) if *last == step(world) => *ticks += 1,
                _ => steps.push((step(world), 1)),
            }
        }
        steps.pop();
        steps
    }

    #[test]
    fn controls_count_once_the_intro_is_over() {
        let mut inputs = ScriptedInputs::new(3, 2);
        let mut mashed = demo_world(false);
        mashed.begin_demo(Ending::Full);
        for tick in 0..INTRO_TICKS {
            assert!(mashed.is_in_intro(), "tick {tick}");
            mashed.step(&inputs.next_tick());
        }
        assert_eq!(step(&mashed), Step::Go);
        // Nothing of the mashing is left, not even in the input buffer.
        assert_eq!(checksum_of(&mashed), checksum_of(&fight(Ending::Full)));

        let start = mashed.fighters[0].position;
        let forward = PlayerInput {
            stick_y: 127,
            ..Default::default()
        };
        for _ in 0..30 {
            mashed.step(&[forward]);
        }
        assert_eq!(step(&mashed), Step::Fight);
        assert_ne!(mashed.fighters[0].position, start);
    }

    #[test]
    fn a_ko_freezes_then_slows_the_fight() {
        let mut world = fight(Ending::Full);
        world.step(&[]);
        knock_out(&mut world, 1);
        let mut moved = Vec::new();
        while step(&world) < Step::FadeOut {
            let (tick, before) = (world.tick, step(&world));
            world.step(&[]);
            moved.push((step(&world), world.tick > tick));
            if before == Step::KoStop && step(&world) == Step::KoStop {
                assert_eq!(world.tick, tick);
            }
        }
        let count = |of| moved.iter().filter(|m| **m == (of, true)).count();
        assert_eq!(count(Step::KoStop), 0);
        // 0.7 s at 0.3 of the speed.
        assert_eq!(count(Step::KoSlow), 13);
    }

    #[test]
    fn slow_motion_goes_on_evenly() {
        let mut world = fight(Ending::Full);
        world.step(&[]);
        knock_out(&mut world, 1);
        while step(&world) != Step::KoStop {
            world.step(&[]);
        }
        let start = world.tick as f32;
        while step(&world) != Step::KoSlow {
            world.step(&[]);
        }
        for ticks in 1..=42 {
            let share = world.demo.as_ref().unwrap().slow_share().unwrap();
            let shown = world.tick as f32 - 1.0 + share - start;
            assert!(
                (shown - ticks as f32 * 0.3).abs() < 1e-3,
                "{ticks}: {shown}"
            );
            world.step(&[]);
        }
    }

    #[test]
    fn the_endings_last_as_long_as_in_the_game() {
        let mut world = fight(Ending::Full);
        world.step(&[]);
        let starts = demo_world(false).fighters.into_iter().map(|f| f.position);
        world.fighters[0].position += Vec3::new(3.0, 2.0, 1.0);
        knock_out(&mut world, 1);
        world.step(&[]);
        let expected = [
            (Step::Ko, 6),
            (Step::KoStop, 60),
            (Step::KoSlow, 42),
            (Step::FadeOut, 42),
            (Step::White, 12),
            (Step::Placed, 30),
            (Step::FadeIn, 60),
            (Step::Result, 183),
        ];
        assert_eq!(steps(&mut world), expected);
        let demo = world.demo.as_ref().unwrap();
        assert_eq!(demo.verdict(Team::Alpha), Verdict::Won);
        assert_eq!(demo.verdict(Team::Beta), Verdict::Lost);
        for (f, start) in world.fighters.iter().zip(starts) {
            // They start the fight above the ground, but end it on it.
            assert!(f.altitude().abs() < 1e-3, "{}: {}", f.name, f.altitude());
            let off = f.position - start;
            assert!(off.x.abs() + off.z.abs() < 1e-3, "{}: {off}", f.name);
        }
        assert!(world.fighters[0].state.id.is_idle());
        assert_eq!(world.fighters[1].state.id, MobStateId::Dead);

        let mut online = fight(Ending::Online);
        online.step(&[]);
        knock_out(&mut online, 0);
        online.step(&[]);
        assert_eq!(steps(&mut online), expected);
        let demo = online.demo.as_ref().unwrap();
        assert_eq!(demo.verdict(Team::Beta), Verdict::Won);
    }

    #[test]
    fn a_hovering_winner_does_not_tilt_to_where_the_target_was() {
        let mut world = fight(Ending::Full);
        let demo = world.demo.as_mut().unwrap();
        // A stage without ground.
        for start in &mut demo.starts {
            start.0.y += 30.0;
        }
        let starts = demo.starts.clone();
        world.step(&[]);
        knock_out(&mut world, 1);
        world.step(&[]);
        // The lock-on of the last hit lasts until the end.
        world.fighters[0].lock_on = Some(1);
        while step(&world) != Step::Result {
            if step(&world) < Step::Placed {
                // High above the beaten one.
                world.fighters[0].position = Vec3::Y * 30.0;
                world.fighters[1].position = Vec3::X * 20.0;
            }
            world.step(&[]);
        }
        let winner = &world.fighters[0];
        assert!(winner.airborne && winner.target.is_some());
        assert_eq!((winner.pitch, winner.pitch_to), (0.0, 0.0));
        assert!(winner.facing.distance(starts[0].1) < 1e-3);
    }

    #[test]
    fn online_nobody_moves_after_the_last_hit() {
        let after_ko = |ending, stick_y| {
            let mut world = fight(ending);
            world.step(&[]);
            knock_out(&mut world, 1);
            let input = PlayerInput {
                stick_y,
                ..Default::default()
            };
            while step(&world) < Step::White {
                world.step(&[input]);
            }
            world.fighters[0].position
        };
        let moves = |ending| after_ko(ending, 127) != after_ko(ending, 0);
        assert!(moves(Ending::Full));
        assert!(!moves(Ending::Online));
    }

    #[test]
    fn the_view_of_the_winner_stays_a_little_behind() {
        let view = |moved: Vec3| {
            let mut world = fight(Ending::Full);
            let mut cameras = CameraSystem::new(Default::default());
            cameras.reset(&world);
            world.step(&[]);
            world.fighters[0].position += moved;
            knock_out(&mut world, 1);
            while step(&world) != Step::Result {
                world.step(&[]);
                cameras.update(&world, &Default::default());
            }
            cameras.pose()
        };
        let (near, far) = (view(Vec3::ZERO), view(Vec3::X * 8.0));
        for off in [far.position - near.position, far.interest - near.interest] {
            assert!((off.length() - 0.12).abs() < 0.02 && off.x > 0.1, "{off}");
        }
    }

    #[test]
    fn the_white_screen_ends_what_the_winner_was_doing() {
        let mut world = fight(Ending::Full);
        world.step(&[]);
        world.fighters[0].change_state(MobStateId::Guard);
        knock_out(&mut world, 1);
        while step(&world) != Step::White {
            assert!(!world.demo.as_ref().unwrap().clears_the_stage());
            world.step(&[]);
        }
        assert!(world.demo.as_ref().unwrap().clears_the_stage());
        // The button is still held, but it no longer counts.
        let guard = PlayerInput {
            buttons: crate::pad_buttons::LB,
            ..Default::default()
        };
        while step(&world) < Step::Result {
            let state = world.fighters[0].state.id;
            let is_idle = matches!(state, MobStateId::Fw | MobStateId::ShootingFw);
            assert!(is_idle, "{state:?}");
            world.step(&[guard; 2]);
        }
    }

    #[test]
    fn both_out_at_once_is_a_draw() {
        let mut world = fight(Ending::Full);
        world.step(&[]);
        knock_out(&mut world, 0);
        knock_out(&mut world, 1);
        steps(&mut world);
        let demo = world.demo.as_ref().unwrap();
        assert_eq!(demo.verdict(Team::Alpha), Verdict::Draw);
    }

    #[test]
    fn the_last_of_many_teams_wins() {
        let mut world =
            BattleWorld::new_battle(&[Team::Alpha, Team::Beta, Team::Beta, Team::Gamma]);
        world.begin_demo(Ending::Full);
        while step(&world) != Step::Fight {
            world.step(&[]);
        }
        knock_out(&mut world, 0);
        world.step(&[]);
        assert_eq!(step(&world), Step::Fight, "two teams are left");
        knock_out(&mut world, 3);
        world.step(&[]);
        assert_eq!(step(&world), Step::Ko);
        while step(&world) != Step::Result {
            world.step(&[]);
        }
        let demo = world.demo.as_ref().unwrap();
        let verdicts = [Team::Alpha, Team::Beta, Team::Gamma].map(|t| demo.verdict(t));
        assert_eq!(verdicts, [Verdict::Lost, Verdict::Won, Verdict::Lost]);
    }
}

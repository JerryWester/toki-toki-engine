//! Whom a fighter aims at (`MobTarget`), and who helps up whom.
//!
//! The game looks at the screen to choose between several fighters. The sim
//! has no screen, so the machine of the player works out that choice and sends
//! it along with the buttons ([`PlayerInput::pick`]); the sim only checks that
//! it is allowed. Everything else here is the same on every machine.

use crate::camera_effects::BONE_HEAD;
use crate::checksum::{Checksum, StateHasher};
use crate::demo::Step;
use crate::input::PlayerInput;
use crate::mob_state::MobStateId;
use crate::status::UNSEEN_BIT;
use crate::{BattleWorld, Fighter, Presence};

/// How far away a fighter can be aimed at (`.lcp` `+0xd8`).
pub const RANGE: f32 = 50.0;

/// Ticks out of range until a target is lost (`MobTarget::UpdateSeen`).
const FORGET_TICKS: u8 = 60;

/// How near an ally has to be to help, squared (`.lcp` `+0xf4`).
pub(crate) const HELP_RANGE_SQUARED: f32 = 5.0;

/// What a fighter remembers of its target.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TargetWatch {
    /// Ticks for which the target has been out of range.
    unseen: u8,
}

impl Checksum for TargetWatch {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { unseen } = *self;
        unseen.checksum(h);
    }
}

impl Fighter {
    /// Whether an ally can help it up: it lies there knocked out.
    pub fn needs_help(&self) -> bool {
        self.stats.ko && !self.gets_up() && self.presence == Presence::Here
    }

    /// How full the gauge is that allies fill, up to 1.
    pub fn revival_share(&self) -> f32 {
        if self.stats.ko && self.stats.revive_energy > 0.0 {
            (self.stats.revival / self.stats.revive_energy).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Knocks it out without a blow, to try what comes after.
    pub fn knock_out(&mut self) {
        self.stats.ko = true;
        self.health = 0.0;
        self.lose_all();
        self.change_state(MobStateId::Down);
    }

    pub fn is_down(&self) -> bool {
        matches!(self.state.id, MobStateId::Down | MobStateId::Dead)
    }
}

impl BattleWorld {
    /// Whether the fight is on: neither before its beginning nor after its end.
    pub(crate) fn is_fighting(&self) -> bool {
        (self.demo.as_ref()).is_none_or(|demo| demo.step() == Step::Fight)
    }

    /// Whether the fighters `a` and `b` are on the same side.
    pub fn is_ally(&self, a: usize, b: usize) -> bool {
        self.fighters[a].team == self.fighters[b].team
    }

    /// Whom the fighter `me` can aim at now, in the order that the button goes
    /// through them (`MobTarget::Collect`): standing enemies, and allies that
    /// are down. A fighter that is out itself can only watch its allies.
    pub fn targets_of(&self, me: usize) -> Vec<usize> {
        (0..self.fighters.len())
            .filter(|&other| self.can_target(me, other))
            .collect()
    }

    fn can_target(&self, me: usize, other: usize) -> bool {
        let (own, theirs) = (&self.fighters[me], &self.fighters[other]);
        if me == other || theirs.is_away() || theirs.statuses.forbids(UNSEEN_BIT) {
            return false;
        }
        let is_wanted = if self.is_ally(me, other) {
            if own.stats.ko {
                !theirs.stats.ko
            } else {
                theirs.stats.ko || theirs.state.id == MobStateId::Down
            }
        } else {
            !own.stats.ko && !theirs.stats.ko
        };
        let is_near = own.center().distance_squared(theirs.center()) < RANGE * RANGE;
        if !is_wanted || !is_near {
            return false;
        }
        // An ally that is out shows through the scenery, and nothing hides the
        // target that one already has.
        self.is_ally(me, other) && theirs.stats.ko
            || own.lock_on == Some(other)
            || !self
                .terrain
                .blocks_ray(own.camera_bone(BONE_HEAD), theirs.camera_bone(BONE_HEAD))
    }

    /// The closest enemy that the fighter `me` can aim at.
    pub(crate) fn nearest_target(&self, me: usize) -> Option<usize> {
        let targets = self.targets_of(me).into_iter();
        self.nearest(me, targets.filter(|&t| !self.is_ally(me, t)))
    }

    /// The closest standing enemy, wherever it is. The AI knows where everyone is.
    pub(crate) fn nearest_enemy(&self, me: usize) -> Option<usize> {
        self.nearest(me, self.standing_enemies(me))
    }

    /// The closest ally that needs help (kind 34 of `ai_target_table.ata`).
    pub(crate) fn nearest_fallen_ally(&self, me: usize) -> Option<usize> {
        self.nearest(
            me,
            (0..self.fighters.len()).filter(move |&other| {
                other != me && self.is_ally(me, other) && self.fighters[other].needs_help()
            }),
        )
    }

    pub(crate) fn standing_enemies(&self, me: usize) -> impl Iterator<Item = usize> {
        (0..self.fighters.len()).filter(move |&other| {
            let theirs = &self.fighters[other];
            !self.is_ally(me, other) && !theirs.stats.ko && !theirs.statuses.forbids(UNSEEN_BIT)
        })
    }

    fn nearest(&self, me: usize, others: impl Iterator<Item = usize>) -> Option<usize> {
        let own = self.fighters[me].center();
        let distance = |i: &usize| self.fighters[*i].center().distance_squared(own);
        others.min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    /// Lets everyone's lock-on follow the controls and the battle
    /// (`MobTarget::Search`).
    pub(crate) fn update_lock_on(&mut self, inputs: &[PlayerInput]) {
        for me in 0..self.fighters.len() {
            if self.fighters[me].statuses.is_provoked() {
                continue;
            }
            let pick = inputs.get(me).and_then(PlayerInput::pick);
            let pick = pick.filter(|&p| p < self.fighters.len() && self.can_target(me, p));
            self.check_lost(me, pick);
            // The AI looks for its own.
            if self.fighters[me].ai.is_none() {
                self.follow_buttons(me, pick);
            }
        }
    }

    /// Lets go of a target that is gone (`MobTarget::CheckLost`).
    fn check_lost(&mut self, me: usize, pick: Option<usize>) {
        let Some(target) = self.lock_target_of(me) else {
            self.fighters[me].target_watch.unseen = 0;
            return;
        };
        let (own, theirs) = (&self.fighters[me], &self.fighters[target]);
        if theirs.is_away() || theirs.statuses.forbids(UNSEEN_BIT) {
            self.fighters[me].lock_on = None;
            return;
        }
        let is_ai = own.ai.is_some();
        // The last fighter that falls stays in the picture.
        if is_ai || !self.is_fighting() {
            return;
        }
        if self.is_ally(me, target) {
            let is_wanted = if own.stats.ko {
                !theirs.stats.ko
            } else {
                theirs.stats.ko || theirs.is_down()
            };
            if !is_wanted {
                self.fighters[me].lock_on = None;
            }
            return;
        }
        // Nobody can aim at an enemy that lies knocked out, also in training: the next one takes
        // its place, if there is any.
        let has_fallen = theirs.stats.ko && theirs.is_down();
        let is_out = own.needs_help() && own.is_down();
        if has_fallen || is_out {
            let next = if is_out {
                None
            } else {
                let enemy = pick.filter(|&p| !self.is_ally(me, p));
                enemy.or_else(|| self.nearest_target(me))
            };
            self.fighters[me].lock_on = next;
            return;
        }
        let is_far = own.center().distance_squared(theirs.center()) >= RANGE * RANGE;
        let own = &mut self.fighters[me];
        if !is_far {
            own.target_watch.unseen = 0;
        } else if own.target_watch.unseen < FORGET_TICKS {
            own.target_watch.unseen += 1;
        } else if !own.keeps_target() {
            own.lock_on = None;
        }
    }

    /// The lock-on button takes a target or lets go of it, and the other one
    /// goes on to the next (`MobTarget::UpdateButton`, `SelectByStick`).
    fn follow_buttons(&mut self, me: usize, pick: Option<usize>) {
        let own = &self.fighters[me];
        if own.keeps_target() || own.is_taunted() {
            return;
        }
        let pressed = own.command.is_lock_on_triggered();
        // A fighter that nobody controls takes a new target once it has
        // recovered from the hit that cost it the last one.
        let by_itself = me != self.player_index
            && !own.is_played
            && own.lock_on.is_none()
            && !own.state.id.is_damage_state();
        let next = match own.lock_on {
            Some(_) if pressed => None,
            Some(now) if own.command.is_switch_target_triggered() => {
                let targets = self.targets_of(me);
                let after = targets.iter().find(|&&t| t > now);
                after.or(targets.first()).copied().or(Some(now))
            }
            Some(now) => pick.or(Some(now)),
            // Whoever is out only has allies to aim at.
            None if pressed && own.stats.ko => {
                pick.or_else(|| self.targets_of(me).first().copied())
            }
            None if pressed || by_itself => pick.or_else(|| self.nearest_target(me)),
            None => return,
        };
        if next != own.lock_on {
            self.fighters[me].lock_on = next;
            self.fighters[me].target_watch.unseen = 0;
        }
    }

    /// Fills the gauge of each fighter that is out, for every ally that stands
    /// over it and aims at it (0x1400eb3b0).
    /// A Flash Revive fills it at once (`Mob::Revive`, 0x1400d4a20).
    pub(crate) fn help_up(&mut self) {
        let is_fighting = self.is_fighting();
        for helper in 0..self.fighters.len() {
            let revives = std::mem::take(&mut self.fighters[helper].revives_target);
            if revives
                && is_fighting
                && let Some(fallen) = self.lock_target_of(helper)
                && self.is_ally(helper, fallen)
                && self.fighters[fallen].needs_help()
            {
                let stats = &mut self.fighters[fallen].stats;
                stats.revival = stats.revive_energy;
            }
        }
        if !is_fighting {
            return;
        }
        for fallen in 0..self.fighters.len() {
            if !self.fighters[fallen].needs_help() {
                continue;
            }
            let gained: f32 = (self.fighters.iter().enumerate())
                .filter(|&(i, helper)| {
                    let way = helper.position - self.fighters[fallen].position;
                    i != fallen
                        && self.is_ally(i, fallen)
                        && !helper.stats.ko
                        && !helper.is_down()
                        && helper.lock_on == Some(fallen)
                        && way.length_squared() <= HELP_RANGE_SQUARED
                })
                .map(|(_, helper)| helper.stats.revive_speed)
                .sum();
            let stats = &mut self.fighters[fallen].stats;
            stats.revival = (stats.revival + gained).min(stats.revive_energy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checksum::checksum_of;
    use crate::command::BcmSet;
    use crate::input::buttons;
    use crate::mob_action::slot;
    use crate::mob_state::{LIGHT_ATTACK, cmn};
    use crate::scenario::{BcmSpec, build_bcm, demo_bac_set};
    use crate::{PadLayout, Team};
    use glam::Vec3;
    use std::sync::Arc;
    use toki_formats::bac::{BacFunction, BacItemHeader, BacTypeItems};

    /// Own side: 0 at the origin, 1 beside it. Opponents: 2 near, 3 farther.
    fn two_on_two() -> BattleWorld {
        let mut world =
            BattleWorld::new_battle(&[Team::Alpha, Team::Alpha, Team::Beta, Team::Beta]);
        world.arena_radius = 1000.0;
        let places = [[0.0, 0.0], [3.0, 0.0], [0.0, -6.0], [2.0, -12.0]];
        for (fighter, [x, z]) in world.fighters.iter_mut().zip(places) {
            fighter.position = Vec3::new(x, fighter.position.y, z);
            fighter
                .command
                .set_pad_layout(Arc::new(PadLayout::passthrough()));
            fighter.is_played = true;
        }
        world
    }

    fn run(world: &mut BattleWorld, ticks: usize) {
        for _ in 0..ticks {
            world.step(&[]);
        }
    }

    fn press(world: &mut BattleWorld, buttons: u32, pick: Option<usize>) -> Option<usize> {
        let mut inputs = [PlayerInput::default(); 4];
        world.step(&inputs);
        inputs[0] = PlayerInput {
            buttons,
            ..Default::default()
        }
        .with_pick(pick);
        world.step(&inputs);
        world.fighters[0].lock_on
    }

    fn knock_out(world: &mut BattleWorld, index: usize) {
        let fighter = &mut world.fighters[index];
        fighter.stats.ko = true;
        fighter.health = 0.0;
        fighter.change_state(MobStateId::Dead);
    }

    #[test]
    fn a_pick_keeps_the_buttons() {
        let input = PlayerInput {
            buttons: buttons::LOCK_ON,
            ..Default::default()
        };
        assert_eq!(input.pick(), None);
        let picked = input.with_pick(Some(5));
        assert_eq!(picked.pick(), Some(5));
        assert_eq!(picked.with_pick(None), input);
        assert_eq!(input.with_pick(Some(15)).pick(), None);
    }

    #[test]
    fn goes_through_the_standing_enemies() {
        let mut world = two_on_two();
        run(&mut world, 5);
        assert_eq!(world.targets_of(0), [2, 3]);
        assert_eq!(world.fighters[0].lock_on, Some(2));
        assert_eq!(press(&mut world, buttons::SWITCH_TARGET, None), Some(3));
        assert_eq!(press(&mut world, buttons::SWITCH_TARGET, None), Some(2));
        assert_eq!(press(&mut world, buttons::LOCK_ON, None), None);
        assert_eq!(press(&mut world, buttons::LOCK_ON, None), Some(2));
    }

    #[test]
    fn takes_only_an_allowed_pick() {
        let mut world = two_on_two();
        run(&mut world, 5);
        assert_eq!(press(&mut world, 0, Some(3)), Some(3));
        // Itself, a standing ally and nobody.
        for wrong in [0, 1, 9] {
            assert_eq!(press(&mut world, 0, Some(wrong)), Some(3));
        }
        world.fighters[0].lock_on = None;
        assert_eq!(press(&mut world, 0, Some(3)), None);
        assert_eq!(press(&mut world, buttons::LOCK_ON, Some(3)), Some(3));
    }

    #[test]
    fn a_target_out_of_range_is_lost_after_a_second() {
        let mut world = two_on_two();
        world.fighters[0].lock_on = Some(3);
        world.fighters[3].position.z = -RANGE - 5.0;
        run(&mut world, 60);
        assert_eq!(world.fighters[0].lock_on, Some(3));
        run(&mut world, 1);
        assert_eq!(world.fighters[0].lock_on, None);
        assert_eq!(world.targets_of(0), [2]);
    }

    #[test]
    fn a_knocked_out_target_makes_way_for_the_next() {
        let mut world = two_on_two();
        knock_out(&mut world, 2);
        run(&mut world, 1);
        assert_eq!(world.fighters[0].lock_on, Some(3));
        knock_out(&mut world, 3);
        run(&mut world, 1);
        assert_eq!(world.fighters[0].lock_on, None);
    }

    #[test]
    fn nobody_aims_at_a_fallen_enemy_in_training() {
        let mut world = BattleWorld::new_training_arena();
        world.fighters[0].lock_on = Some(1);
        world.fighters[1].perks.gets_up = true;
        world.fighters[1].knock_out();
        world.step(&[]);
        assert_eq!(world.fighters[0].lock_on, None);
        assert!(world.targets_of(0).is_empty());
        world.fighters[1].revive();
        world.step(&[]);
        assert_eq!(world.targets_of(0), [1]);
    }

    #[test]
    fn an_ally_helps_up_whom_it_aims_at() {
        let mut world = two_on_two();
        knock_out(&mut world, 1);
        run(&mut world, 30);
        assert_eq!(world.fighters[1].stats.revival, 0.0);
        assert_eq!(world.targets_of(0), [1, 2, 3]);

        world.fighters[0].lock_on = Some(1);
        run(&mut world, 30);
        assert_eq!(world.fighters[1].stats.revival, 0.0, "too far away");
        world.fighters[0].position = world.fighters[1].position + Vec3::X;
        run(&mut world, 240);
        let share = world.fighters[1].revival_share();
        assert!((0.49..=0.51).contains(&share), "{share}");
        run(&mut world, 600);
        assert!(!world.fighters[1].stats.ko);
        let share = world.fighters[1].health / world.fighters[1].max_health;
        assert!((0.29..=0.31).contains(&share), "{share}");
        assert_eq!(world.fighters[0].lock_on, None);
    }

    /// The made-up moves, with the parts of the real Flash Revive that matter.
    fn with_flash_revive(mut world: BattleWorld) -> BattleWorld {
        let mut set = demo_bac_set();
        let entries = &mut set.slots[slot::CMN].as_mut().unwrap().entries;
        let filler = entries[0].clone();
        entries.resize(cmn::FLASH_REVIVE as usize + 1, filler);
        let function = |func_type, param| BacFunction {
            hdr: BacItemHeader {
                start_time: 10,
                duration: 1,
                unk04: 0,
                cond_flags: 0,
            },
            func_type,
            unk0a: 0,
            params: [param, 0.0, 0.0, 0.0, 0.0],
        };
        let animation = entries[cmn::HELP_UP as usize].types[0].clone();
        let revive = entries.last_mut().unwrap();
        revive.types = vec![
            animation,
            BacTypeItems::Function(vec![function(0x44, -30.0), function(0x41, 0.0)]),
        ];
        let attacks = &mut set.slots[slot::CHARA].as_mut().unwrap().entries;
        attacks.resize(LIGHT_ATTACK as usize + 1, attacks[10].clone());
        let set = Arc::new(set);
        let light = BcmSpec {
            buttons: buttons::LIGHT,
            receiver: 1,
            bac: LIGHT_ATTACK as i16,
            ..Default::default()
        };
        let root = BcmSpec {
            child: Some(1),
            ..Default::default()
        };
        let commands = Arc::new(BcmSet::with_base(build_bcm(&[root, light])));
        for fighter in &mut world.fighters {
            fighter.set_bac(Arc::clone(&set));
            fighter.set_bcm(Arc::clone(&commands));
        }
        world
    }

    /// Fighter 0 aims at the fallen fighter 1, far away, and holds guard for
    /// `lead` ticks before it presses a light attack.
    fn flash_revive(world: &mut BattleWorld, lead: usize) {
        knock_out(world, 1);
        world.fighters[1].position.x = 30.0;
        run(world, 2);
        world.fighters[0].lock_on = Some(1);
        run(world, 1);
        let guard = PlayerInput {
            buttons: buttons::GUARD,
            ..Default::default()
        };
        let both = PlayerInput {
            buttons: buttons::GUARD | buttons::LIGHT,
            ..Default::default()
        };
        for _ in 0..lead {
            world.step(&[guard]);
        }
        for _ in 0..3 {
            world.step(&[both]);
        }
        run(world, 40);
    }

    #[test]
    fn a_flash_revive_costs_health_and_works_from_afar() {
        for lead in [0, 1, 10] {
            let mut world = with_flash_revive(two_on_two());
            flash_revive(&mut world, lead);
            assert!(!world.fighters[1].stats.ko, "guard {lead} ticks before");
            let share = |f: &Fighter| f.health / f.max_health;
            assert!((share(&world.fighters[0]) - 0.7).abs() < 0.01);
            assert!((share(&world.fighters[1]) - 0.3).abs() < 0.01);
        }
    }

    #[test]
    fn a_flash_revive_needs_enough_health_and_a_fallen_ally() {
        let mut world = with_flash_revive(two_on_two());
        let max_health = world.fighters[0].max_health;
        world.fighters[0].health = max_health * 0.3;
        flash_revive(&mut world, 10);
        assert!(world.fighters[1].stats.ko);
        assert_eq!(world.fighters[0].health, max_health * 0.3);

        // Aimed at an enemy.
        let mut world = with_flash_revive(two_on_two());
        run(&mut world, 2);
        assert_eq!(world.fighters[0].lock_on, Some(2));
        let both = PlayerInput {
            buttons: buttons::GUARD | buttons::LIGHT,
            ..Default::default()
        };
        for _ in 0..10 {
            world.step(&[both]);
            assert_ne!(world.fighters[0].state.id, MobStateId::FlashRevive);
        }
    }

    #[test]
    fn a_helper_beside_the_fallen_holds_out_a_hand() {
        let mut world = with_flash_revive(two_on_two());
        knock_out(&mut world, 1);
        run(&mut world, 1);
        world.fighters[0].lock_on = Some(1);
        run(&mut world, 60);
        let pose = |w: &BattleWorld| w.fighters[0].cur_action() == cmn::HELP_UP;
        assert!(!pose(&world), "too far away");
        world.fighters[0].position = world.fighters[1].position + Vec3::X;
        run(&mut world, 30);
        assert!(pose(&world));
        world.fighters[1].revive();
        run(&mut world, 3);
        assert!(!pose(&world));
    }

    #[test]
    fn who_is_out_watches_the_allies() {
        let mut world = two_on_two();
        knock_out(&mut world, 0);
        run(&mut world, 1);
        assert_eq!(world.fighters[0].lock_on, None);
        assert_eq!(world.targets_of(0), [1]);
        assert_eq!(press(&mut world, 0, Some(1)), None, "only by the button");
        assert_eq!(press(&mut world, buttons::LOCK_ON, Some(2)), Some(1));
    }

    #[test]
    fn two_can_fight_three() {
        use crate::Simulation;
        use crate::Team::{Alpha, Beta};
        use crate::demo::{Ending, Verdict};
        let mut world = BattleWorld::new_battle(&[Alpha, Alpha, Beta, Beta, Beta]);
        world.init_positions(false, |_| None);
        let places: Vec<_> = world.fighters.iter().map(|f| f.position).collect();
        for (i, place) in places.iter().enumerate() {
            assert!(places[..i].iter().all(|p| p.distance(*place) > 1.0));
        }
        world.begin_demo(Ending::Full);
        let inputs = [PlayerInput::default(); 5];
        while !world.is_fighting() {
            world.advance(&inputs);
        }
        for (count, index) in [1, 2, 3, 4].into_iter().enumerate() {
            assert!(world.is_fighting(), "{count} are out");
            world.fighters[index].knock_out();
            world.advance(&inputs);
        }
        assert!(!world.is_fighting());
        while !world.is_over() {
            world.advance(&inputs);
        }
        let demo = world.demo.as_ref().unwrap();
        assert_eq!(demo.verdict(Alpha), Verdict::Won);
        assert_eq!(demo.verdict(Beta), Verdict::Lost);
    }

    #[test]
    fn the_watch_is_part_of_the_state() {
        let mut world = two_on_two();
        let before = checksum_of(&world);
        world.fighters[0].target_watch.unseen = 1;
        assert_ne!(before, checksum_of(&world));
    }
}

//! The sounds a fighter makes: `XG::Game::Battle::MobSound` in the decomp.
//!
//! Depending on its flags a sound goes into one of seven lists, each of which
//! holds four and has its own rules for when the same sound may start again
//! and when it stops.

use std::sync::Arc;

use glam::Vec3;
use toki_formats::lips::LipFile;
use toki_formats::skill::SLOT_COUNT;

use crate::bank::Bank;
use crate::lips::Lips;
use crate::mixer::{Handle, Player};

/// `MobSound::Play` flags.
pub mod flag {
    /// Moves the mouth with a voice.
    pub const SPEAK: u32 = 0x1;
    /// Moves with the fighter, and stops with the action.
    pub const FOLLOW: u32 = 0x2;
    pub const ONCE_08: u32 = 0x8;
    pub const HOLD: u32 = 0x10;
    pub const ONCE_40: u32 = 0x40;
    pub const ONCE_100: u32 = 0x100;
    pub const ONCE_800: u32 = 0x800;
    /// Belongs to a skill and stops with its shots.
    pub const SKILL: u32 = 0x1000;
}

/// Which bank a cue is in.
pub mod kind {
    pub const BATTLE: i32 = 0;
    pub const FIGHTER: i32 = 2;
    pub const VOICE: i32 = 3;
    pub const GROUND: i32 = 4;
    pub const SYSTEM: i32 = 5;
    pub const SKILL: i32 = 10;
    pub const SKILL_VOICE: i32 = 11;
    pub const ULTIMATE_VOICE: i32 = 12;
}

/// Milliseconds a sound takes to fade out when it is stopped.
pub const RELEASE: f32 = 500.0;
const SLOTS: usize = 4;

/// Banks that all fighters share.
#[derive(Debug, Clone, Default)]
pub struct CommonBanks {
    pub battle: Option<Arc<Bank>>,
    pub ground: Option<Arc<Bank>>,
    pub system: Option<Arc<Bank>>,
}

/// Banks of one fighter.
#[derive(Debug, Clone, Default)]
pub struct FighterBanks {
    pub sound: Option<Arc<Bank>>,
    pub voice: Option<Arc<Bank>>,
    /// Sound and voice of each equipped skill.
    pub skills: [[Option<Arc<Bank>>; 2]; SLOT_COUNT],
    /// How the mouth moves with each cue of the voice.
    pub lips: Option<Arc<LipFile>>,
}

/// One place of a list.
#[derive(Debug, Default)]
struct Slot {
    /// A sound that starts again in its place leaves the last one to end.
    handles: Vec<Handle>,
    kind: i32,
    cue: Option<u32>,
    skill_slot: i32,
}

impl Slot {
    fn is_free(&self) -> bool {
        self.handles.is_empty()
    }

    fn holds(&self, kind: i32, cue: u32) -> bool {
        self.kind == kind && self.cue == Some(cue)
    }

    fn has_ended(&self) -> bool {
        self.handles.iter().all(Handle::is_over)
    }

    fn stop(&self) {
        for handle in &self.handles {
            handle.stop(RELEASE);
        }
    }

    /// Lets the same sound start again in another slot.
    fn stop_and_forget(&mut self) {
        if !self.is_free() {
            self.stop();
            self.cue = None;
        }
    }
}

type List = [Slot; SLOTS];

#[derive(Debug)]
pub struct MobSound {
    pub banks: FighterBanks,
    lent: Option<(usize, [Option<Arc<Bank>>; 2])>,
    /// Who makes the sounds, for [`Player::play`].
    source: u32,
    following: List,
    once_08: List,
    once_40: List,
    once_100: List,
    once_800: List,
    holds: List,
    skills: List,
    pub lips: Lips,
}

/// What [`MobSound::play`] needs to know of the moment.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub player: &'a Player,
    pub common: &'a CommonBanks,
    pub place: Vec3,
    /// Of the action that plays, or -1.
    pub skill_slot: i32,
    /// What the ground is made of (see [`ground_cue`]).
    pub ground: Option<u32>,
}

/// The cues of steps come in fives, one for each kind of ground.
fn ground_cue(cue: u32, material: Option<u32>) -> Option<u32> {
    let shift = match material? {
        1 => 0,
        3 => 1,
        4 => 3,
        7 => 4,
        16 => return None,
        _ => 2,
    };
    Some(cue + shift)
}

fn is_hold_cue(cue: u32) -> bool {
    matches!(cue, 0x36 | 0x3d)
}

fn is_hold_end_cue(cue: u32) -> bool {
    matches!(cue, 0x37 | 0x3e)
}

impl MobSound {
    pub fn new(source: u32, banks: FighterBanks) -> Self {
        Self {
            lips: Lips::new(banks.lips.clone()),
            banks,
            lent: None,
            source,
            following: List::default(),
            once_08: List::default(),
            once_40: List::default(),
            once_100: List::default(),
            once_800: List::default(),
            holds: List::default(),
            skills: List::default(),
        }
    }

    /// The fighter turns into another character. What plays goes on.
    pub fn change_banks(&mut self, banks: FighterBanks) {
        self.lips = Lips::new(banks.lips.clone());
        self.banks = banks;
    }

    /// In a DUAL ultimate the skill is that of the one who began it.
    pub fn lend_skill(&mut self, lent: Option<(usize, [Option<Arc<Bank>>; 2])>) {
        self.lent = lent;
    }

    /// Who makes the sounds.
    pub fn source(&self) -> u32 {
        self.source
    }

    /// `GetBank` (0x140117a60). Banks 0x140, 0x13f and 0x1a2 (kinds 6 to 8)
    /// and those of kind 12 are not loaded.
    fn bank<'a>(&'a self, kind: i32, scene: &Scene<'a>) -> Option<&'a Arc<Bank>> {
        let skill = || {
            let slot = usize::try_from(scene.skill_slot).ok()?;
            match &self.lent {
                Some((lent, banks)) if *lent == slot => Some(banks),
                _ => self.banks.skills.get(slot),
            }
        };
        match kind {
            kind::BATTLE => scene.common.battle.as_ref(),
            kind::FIGHTER => self.banks.sound.as_ref(),
            kind::VOICE => self.banks.voice.as_ref(),
            kind::GROUND => scene.common.ground.as_ref(),
            kind::SYSTEM => scene.common.system.as_ref(),
            kind::SKILL => skill()?[0].as_ref(),
            kind::SKILL_VOICE => skill()?[1].as_ref(),
            _ => None,
        }
    }

    fn start(&self, kind: i32, cue: u32, scene: &Scene) -> Option<Handle> {
        let bank = self.bank(kind, scene)?;
        let place = Some(scene.place);
        Some(scene.player.play(bank, cue, place, self.source))
    }

    /// `PlayAt` (0x140116350).
    pub fn play(&mut self, kind: i32, cue: i32, flags: u32, scene: &Scene) {
        let Ok(mut cue) = u32::try_from(cue) else {
            return;
        };
        if kind == kind::GROUND {
            match ground_cue(cue, scene.ground) {
                Some(shifted) => cue = shifted,
                None => return,
            }
        }
        let list = |of: fn(&mut Self) -> &mut List| Some(of);
        let once = if flags & flag::FOLLOW != 0 {
            self.play_following(kind, cue, scene);
            return;
        } else if flags & flag::ONCE_08 != 0 {
            list(|s| &mut s.once_08)
        } else if flags & flag::ONCE_100 != 0 {
            list(|s| &mut s.once_100)
        } else if flags & flag::SKILL != 0 {
            list(|s| &mut s.skills)
        } else if flags & flag::HOLD != 0 {
            list(|s| &mut s.holds)
        } else if flags & flag::ONCE_40 != 0 {
            list(|s| &mut s.once_40)
        } else if flags & flag::ONCE_800 != 0 {
            list(|s| &mut s.once_800)
        } else {
            None
        };
        let Some(list) = once else {
            let speaks = matches!(kind, kind::VOICE | kind::SKILL_VOICE | kind::ULTIMATE_VOICE);
            if speaks && flags & flag::SPEAK != 0 {
                self.lips.speak(cue);
            }
            self.start(kind, cue, scene);
            return;
        };
        let of_skill = flags & flag::SKILL != 0 && flags & (flag::ONCE_08 | flag::ONCE_100) == 0;
        let skill_slot = if of_skill { scene.skill_slot } else { -1 };
        let slots = list(self);
        if slots
            .iter()
            .any(|s| s.holds(kind, cue) && s.skill_slot == skill_slot)
        {
            return;
        }
        let Some(free) = slots.iter().position(Slot::is_free) else {
            return;
        };
        if let Some(handle) = self.start(kind, cue, scene) {
            list(self)[free] = Slot {
                handles: vec![handle],
                kind,
                cue: Some(cue),
                skill_slot,
            };
        }
    }

    fn play_following(&mut self, kind: i32, cue: u32, scene: &Scene) {
        let place = (self.following.iter()).position(|s| s.holds(kind, cue) || s.is_free());
        let Some(place) = place else {
            return;
        };
        if let Some(handle) = self.start(kind, cue, scene) {
            let slot = &mut self.following[place];
            slot.handles.push(handle);
            slot.kind = kind;
            slot.cue = Some(cue);
        }
    }

    /// `PlayHitAt` (0x140116030): the sound of a hit.
    pub fn play_hit(&mut self, kind: i32, cue: u32, scene: &Scene) {
        if is_hold_end_cue(cue) {
            self.stop_holds();
        }
        let flags = if is_hold_cue(cue) { flag::HOLD } else { 0 };
        self.play(kind, cue as i32, flags, scene);
    }

    /// `PlayHoldEnd` (0x140116210): the end of a sound that is held.
    pub fn play_hold_end(&mut self, scene: &Scene) {
        let held = |s: &Slot| (!s.is_free() && s.kind == kind::BATTLE).then_some(s.cue)?;
        let cue = self.holds.iter().filter_map(held).find(|c| is_hold_cue(*c));
        if let Some(cue) = cue {
            self.play(kind::BATTLE, cue as i32 + 1, 0, scene);
        }
    }

    /// `EndHold` (0x140117270).
    pub fn end_hold(&mut self, kind: i32, cue: u32, scene: &Scene) {
        for i in 0..SLOTS {
            if !self.holds[i].is_free() && self.holds[i].holds(kind, cue) {
                self.play(kind::BATTLE, cue as i32 + 1, 0, scene);
                self.let_go(i);
            }
        }
    }

    pub fn stop_holds(&mut self) {
        for i in 0..SLOTS {
            self.let_go(i);
        }
    }

    /// A hold makes room as soon as it is stopped, not when it has faded out.
    fn let_go(&mut self, i: usize) {
        self.holds[i].stop();
        self.holds[i] = Slot::default();
    }

    pub fn stop_following(&mut self, kind: i32, cue: u32) {
        for slot in self.following.iter().filter(|s| s.holds(kind, cue)) {
            slot.stop();
        }
    }

    pub fn stop_all_following(&mut self) {
        self.following.iter().for_each(Slot::stop);
    }

    /// Stops everything it can still reach.
    pub fn silence(&self) {
        let lists = [
            &self.following,
            &self.once_08,
            &self.once_40,
            &self.once_100,
            &self.once_800,
            &self.holds,
            &self.skills,
        ];
        lists.into_iter().flatten().for_each(Slot::stop);
    }

    pub fn stop_all_08(&mut self) {
        self.once_08.iter_mut().for_each(Slot::stop_and_forget);
    }

    pub fn stop_all_40(&mut self) {
        self.once_40.iter_mut().for_each(Slot::stop_and_forget);
    }

    pub fn stop_all_100(&mut self) {
        self.once_100.iter_mut().for_each(Slot::stop_and_forget);
    }

    pub fn stop_all_800(&mut self) {
        self.once_800.iter_mut().for_each(Slot::stop_and_forget);
    }

    pub fn stop_100(&mut self, kind: i32, cue: u32) {
        let slots = self.once_100.iter_mut();
        slots
            .filter(|s| s.holds(kind, cue))
            .for_each(Slot::stop_and_forget);
    }

    pub fn stop_skill(&mut self, kind: i32, cue: u32, skill_slot: i32) {
        let slots = self.skills.iter_mut();
        slots
            .filter(|s| s.holds(kind, cue) && s.skill_slot == skill_slot)
            .for_each(Slot::stop_and_forget);
    }

    pub fn stop_skill_slot(&mut self, skill_slot: i32) {
        let slots = self.skills.iter_mut();
        slots
            .filter(|s| s.skill_slot == skill_slot)
            .for_each(Slot::stop_and_forget);
    }

    /// `Update` (0x140117760): moves the sounds that follow the fighter and
    /// lets go of those that ended.
    pub fn update(&mut self, place: Vec3) {
        for slot in &mut self.following {
            slot.handles.retain(|h| !h.is_over());
            for handle in &slot.handles {
                handle.move_to(place);
            }
            if slot.is_free() {
                *slot = Slot::default();
            }
        }
        // In these the same sound cannot start again until it was stopped,
        // even after its end.
        for list in [&mut self.once_08, &mut self.once_40, &mut self.once_800] {
            for slot in list {
                if slot.cue.is_none() && slot.has_ended() {
                    *slot = Slot::default();
                }
            }
        }
        for list in [&mut self.once_100, &mut self.holds, &mut self.skills] {
            for slot in list {
                if slot.has_ended() {
                    *slot = Slot::default();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_sound_like_the_ground() {
        assert_eq!(ground_cue(10, Some(1)), Some(10));
        assert_eq!(ground_cue(10, Some(4)), Some(13));
        assert_eq!(ground_cue(10, Some(0)), Some(12));
        assert_eq!(ground_cue(10, Some(16)), None);
        assert_eq!(ground_cue(10, None), None);
    }
}

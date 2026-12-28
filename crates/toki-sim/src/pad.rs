//! The pad layer between a player's buttons and `Command`'s BCM bits.
//!
//! In the game, `Command::vf03` reads 25 `CommandPadButton` objects
//! (`Command::m_padD48->m_buttons00[]`) and ORs one BCM bit per slot that
//! reports `IsPressed()`: slot 4 sets boost (`0x20`), slot 7 guard (`0x40`),
//! slot 22 `ULT_MOD`, and so on. Those objects are where one physical
//! trigger can become different game buttons depending on context. XV2's
//! left trigger:
//!
//! - LT held while RT (the super menu) is held: ultimate menu (`ULT_MOD`);
//! - LT held without RT: boost (`BOOST`).
//!
//! A keyboard has a key of its own for each of the two, so there the ultimate
//! menu needs no second key and boost is only boost.
//!
//! Boost dash versus step is not a pad rule: `MobShareStateBoostDash`
//! starts the dash on boost + stick and turns it into a step if boost is
//! let go during the start animation (see [`crate::mob_state`]).
//!
//! The `CommandPadButton` subclasses are not decompiled yet, so this module
//! models them as data: a [`PadLayout`] is a list of [`Binding`]s, each
//! turning a pad button (plus optional modifier conditions and a press kind:
//! held, held for N frames, or tapped) into one [`Action`]. [`CommandPad`]
//! evaluates the layout once per tick and keeps the per-binding timers.
//!
//! Rollback: the layout is part of each player's match setup, so both peers
//! must use the same layouts. [`PlayerInput`] carries only the [`pad`] bits a
//! device reports, and the tap/hold timing is resolved here, inside the sim,
//! from those bits. Rebinding keys or pad buttons on one machine (the app's
//! job) needs no agreement; changing the layout itself does.
//!
//! [`PlayerInput`]: crate::input::PlayerInput
//! [`pad`]: crate::input::pad

use crate::checksum::{Checksum, StateHasher};
use crate::input::{buttons as btn, pad};

/// What a binding produces: one of `Command::vf03`'s pad slots, or an input
/// assist that the game does not have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    /// Slot 0.
    Light,
    /// Slot 1.
    Heavy,
    /// Slot 2.
    KiBlast,
    /// Slot 3: super attack menu.
    SkillMod,
    /// Slot 4 (bit `0x20`): boost. Held with the stick it starts a boost
    /// dash; let go during the dash's start animation, it becomes a step.
    Boost,
    /// Slot 5.
    Jump,
    /// Slot 6 (bit `0x200000`): descend.
    Descend,
    /// Slot 7 (bit `0x40`).
    Guard,
    /// Slot 10.
    LockOn,
    /// Slot 9.
    SwitchTarget,
    /// Slot 21.
    Ascend,
    /// Slot 22: ultimate attack menu.
    UltMod,
    /// Not in the game: counts as a flick of the stick toward the character's
    /// facing (the stamina-break input) for a few frames. See
    /// [`crate::command::FlickAssist`].
    FlickForward,
    /// Slot 12, a button that `Command` does not read ([`crate::scouter`]).
    Scouter,
}

impl Action {
    pub const ALL: [Action; 14] = [
        Action::Light,
        Action::Heavy,
        Action::KiBlast,
        Action::SkillMod,
        Action::Boost,
        Action::Jump,
        Action::Descend,
        Action::Guard,
        Action::LockOn,
        Action::SwitchTarget,
        Action::Ascend,
        Action::UltMod,
        Action::FlickForward,
        Action::Scouter,
    ];

    /// The BCM button bit this action sets, or 0 if it has none.
    pub fn bcm_bit(self) -> u32 {
        match self {
            Action::Light => btn::LIGHT,
            Action::Heavy => btn::HEAVY,
            Action::KiBlast => btn::KIBLAST,
            Action::SkillMod => btn::SKILL_MOD,
            Action::Boost => btn::BOOST,
            Action::Jump => btn::JUMP,
            Action::Descend => btn::DESCEND,
            Action::Guard => btn::GUARD,
            Action::LockOn => btn::LOCK_ON,
            Action::SwitchTarget => btn::SWITCH_TARGET,
            Action::Ascend => btn::ASCEND,
            Action::UltMod => btn::ULT_MOD,
            Action::FlickForward | Action::Scouter => 0,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Action::Light => "light attack",
            Action::Heavy => "heavy attack",
            Action::KiBlast => "ki blast",
            Action::SkillMod => "super menu",
            Action::Boost => "boost dash / step",
            Action::Jump => "jump",
            Action::Descend => "descend",
            Action::Guard => "guard",
            Action::LockOn => "lock on",
            Action::SwitchTarget => "switch target",
            Action::Ascend => "ascend",
            Action::UltMod => "ultimate menu",
            Action::FlickForward => "flick forward",
            Action::Scouter => "scouter",
        }
    }
}

/// How a binding's pad button has to be pressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Press {
    /// Active every frame the button is held.
    Held,
    /// Active once the button has been held for this many frames, until it
    /// is released.
    HeldFor(u16),
    /// Active for the one frame the button is released on, if it was held
    /// for at most this many frames and the binding's conditions held for
    /// the whole press.
    Tap(u16),
}

/// One pad button (or chord) to one action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Binding {
    pub action: Action,
    /// [`pad`] bits that must all be held. Never 0.
    ///
    /// [`pad`]: crate::input::pad
    pub pad: u32,
    /// Bits that must also all be held (0 = no condition).
    pub with: u32,
    /// Bits none of which may be held.
    pub without: u32,
    pub press: Press,
}

impl Binding {
    pub const fn held(action: Action, pad: u32) -> Self {
        Self {
            action,
            pad,
            with: 0,
            without: 0,
            press: Press::Held,
        }
    }
}

/// At most this many bindings per layout (fixed per-binding state keeps
/// [`CommandPad`] a plain value for rollback snapshots).
pub const MAX_BINDINGS: usize = 32;

/// A player's button layout: which pad buttons produce which actions.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PadLayout {
    bindings: Vec<Binding>,
}

impl PadLayout {
    /// Builds a layout, dropping bindings past [`MAX_BINDINGS`] and any with
    /// no pad bits.
    pub fn new(bindings: impl IntoIterator<Item = Binding>) -> Self {
        Self {
            bindings: bindings
                .into_iter()
                .filter(|b| b.pad != 0)
                .take(MAX_BINDINGS)
                .collect(),
        }
    }

    pub fn bindings(&self) -> &[Binding] {
        &self.bindings
    }

    /// XV2's default controller layout. See [`ButtonMap::default`].
    pub fn xv2_default() -> Self {
        ButtonMap::default().layout()
    }

    /// Each BCM pad bit maps to itself. For scripted input, AI and tests
    /// that write BCM bits straight into [`crate::PlayerInput::buttons`].
    pub fn passthrough() -> Self {
        Self::new(
            Action::ALL
                .into_iter()
                .filter(|a| a.bcm_bit() != 0)
                .map(|a| Binding::held(a, a.bcm_bit()))
                .chain([Binding::held(Action::Scouter, btn::SCOUTER)]),
        )
    }
}

impl Default for PadLayout {
    fn default() -> Self {
        Self::xv2_default()
    }
}

/// The rebindable view of a layout: one pad button per game function, in
/// the shape XV2's own button config uses. [`ButtonMap::layout`] expands it
/// into bindings, including the left trigger's context rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ButtonMap {
    pub light: u32,
    pub heavy: u32,
    pub ki_blast: u32,
    pub jump: u32,
    pub guard: u32,
    /// Super attack menu (RT). Held together with `boost_step`, it becomes
    /// the ultimate menu instead.
    pub skill_menu: u32,
    /// Boost (LT): boost dash when held with the stick, step when tapped,
    /// ultimate menu with `skill_menu`.
    pub boost_step: u32,
    /// Boost alone, whatever `skill_menu` does: the keyboard's boost key.
    pub boost: u32,
    /// Ultimate menu alone: the keyboard's key for it.
    pub ultimate_menu: u32,
    pub descend: u32,
    pub lock_on: u32,
    pub switch_target: u32,
    /// Opens and closes the scouter.
    pub scouter: u32,
    /// Optional assist buttons (0 = unbound): each one counts as a forward
    /// flick plus the attack, so a stamina break is one press.
    pub stamina_break_light: u32,
    pub stamina_break_heavy: u32,
    /// Optional: while it is held, `light` and `heavy` are the stamina breaks.
    pub stamina_break_modifier: u32,
    /// Optional: counts as a forward flick on its own.
    pub flick_forward: u32,
}

impl Default for ButtonMap {
    /// XV2's default controller layout, from the exe (first preset of the
    /// table at 0x140f8a4b0): X light, Y heavy, B ki blast, A jump/ascend,
    /// LB guard, RT super menu, LT boost dash / step / (with RT) ultimate
    /// menu, left stick click descend, RB lock on, D-pad left scouter. No
    /// button switches the target. Tap versus hold on LT is not decided here:
    /// the boost dash state turns into a step if boost is let go during its
    /// start animation. The extra buttons are for the keyboard: the
    /// stamina-break assists and what the pad has on LT.
    fn default() -> Self {
        Self {
            light: pad::WEST,
            heavy: pad::NORTH,
            ki_blast: pad::EAST,
            jump: pad::SOUTH,
            guard: pad::LB,
            skill_menu: pad::RT,
            boost_step: pad::LT,
            boost: pad::EXTRA4,
            ultimate_menu: pad::EXTRA3,
            descend: pad::LS,
            lock_on: pad::RB,
            switch_target: 0,
            scouter: pad::DPAD_LEFT,
            stamina_break_light: pad::EXTRA1,
            stamina_break_heavy: pad::EXTRA2,
            stamina_break_modifier: 0,
            flick_forward: 0,
        }
    }
}

impl ButtonMap {
    pub fn layout(&self) -> PadLayout {
        let held = Binding::held;
        let mut b = vec![
            held(Action::Light, self.light),
            held(Action::Heavy, self.heavy),
            held(Action::KiBlast, self.ki_blast),
            // The game sets both the jump and the ascend slot from one button.
            held(Action::Jump, self.jump),
            held(Action::Ascend, self.jump),
            held(Action::Guard, self.guard),
            held(Action::SkillMod, self.skill_menu),
            held(Action::Descend, self.descend),
            held(Action::LockOn, self.lock_on),
            held(Action::SwitchTarget, self.switch_target),
            held(Action::Scouter, self.scouter),
            Binding {
                with: self.skill_menu,
                ..held(Action::UltMod, self.boost_step)
            },
            Binding {
                without: self.skill_menu,
                ..held(Action::Boost, self.boost_step)
            },
            held(Action::UltMod, self.ultimate_menu),
            held(Action::Boost, self.boost),
            held(Action::FlickForward, self.flick_forward),
            held(Action::FlickForward, self.stamina_break_light),
            held(Action::Light, self.stamina_break_light),
            held(Action::FlickForward, self.stamina_break_heavy),
            held(Action::Heavy, self.stamina_break_heavy),
        ];
        if self.stamina_break_modifier != 0 {
            b.extend([self.light, self.heavy].map(|attack| Binding {
                with: self.stamina_break_modifier,
                ..held(Action::FlickForward, attack)
            }));
        }
        b.retain(|b| b.pad != 0);
        PadLayout::new(b)
    }
}

/// What [`CommandPad::update`] produces for one tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PadOutput {
    /// BCM button bits.
    pub buttons: u32,
    /// [`Action::FlickForward`] is active.
    pub flick_forward: bool,
    /// A binding of it became active this tick, maybe while another is held.
    pub flick_started: bool,
    /// [`Action::Scouter`] is active.
    pub scouter: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct BindingState {
    /// Frames the binding's pad bits have been held (saturating). For
    /// [`Press::Held`], frames with its conditions met.
    held_frames: u16,
    /// A tap's conditions failed during this press.
    spoiled: bool,
}

/// Per-player pad state (`Command::m_padD48`).
#[derive(Debug, Clone, PartialEq)]
pub struct CommandPad {
    layout: std::sync::Arc<PadLayout>,
    state: [BindingState; MAX_BINDINGS],
}

impl CommandPad {
    pub fn new(layout: std::sync::Arc<PadLayout>) -> Self {
        Self {
            layout,
            state: [BindingState::default(); MAX_BINDINGS],
        }
    }

    pub fn layout(&self) -> &std::sync::Arc<PadLayout> {
        &self.layout
    }

    /// Swaps the layout and clears every press timer.
    pub fn set_layout(&mut self, layout: std::sync::Arc<PadLayout>) {
        *self = Self::new(layout);
    }

    /// Evaluates every binding against this tick's pad bits.
    pub fn update(&mut self, pad_bits: u32) -> PadOutput {
        let mut out = PadOutput::default();
        for (b, st) in self.layout.bindings.iter().zip(self.state.iter_mut()) {
            let down = pad_bits & b.pad == b.pad;
            let cond = pad_bits & b.with == b.with && pad_bits & b.without == 0;
            let active = match b.press {
                Press::Held => {
                    let active = down && cond;
                    st.held_frames = if active {
                        st.held_frames.saturating_add(1)
                    } else {
                        0
                    };
                    active
                }
                Press::HeldFor(n) => {
                    st.held_frames = if down {
                        st.held_frames.saturating_add(1)
                    } else {
                        0
                    };
                    down && cond && st.held_frames >= n
                }
                Press::Tap(max) => {
                    if down {
                        st.held_frames = st.held_frames.saturating_add(1);
                        if !cond || st.held_frames > max {
                            st.spoiled = true;
                        }
                        false
                    } else {
                        let fired = st.held_frames > 0 && !st.spoiled && cond;
                        *st = BindingState::default();
                        fired
                    }
                }
            };
            if active {
                out.buttons |= b.action.bcm_bit();
                if b.action == Action::FlickForward {
                    out.flick_forward = true;
                    out.flick_started |= match b.press {
                        Press::Held => st.held_frames == 1,
                        Press::HeldFor(n) => st.held_frames == n.max(1),
                        Press::Tap(_) => true,
                    };
                }
                out.scouter |= b.action == Action::Scouter;
            }
        }
        out
    }
}

impl Checksum for PadLayout {
    fn checksum(&self, h: &mut StateHasher) {
        self.bindings.len().checksum(h);
        for b in &self.bindings {
            let (kind, n) = match b.press {
                Press::Held => (0u8, 0u16),
                Press::HeldFor(n) => (1, n),
                Press::Tap(n) => (2, n),
            };
            (b.action as u8).checksum(h);
            b.pad.checksum(h);
            b.with.checksum(h);
            b.without.checksum(h);
            kind.checksum(h);
            n.checksum(h);
        }
    }
}

impl Checksum for CommandPad {
    fn checksum(&self, h: &mut StateHasher) {
        let Self { layout, state } = self;
        layout.checksum(h);
        for s in state {
            s.held_frames.checksum(h);
            s.spoiled.checksum(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn run(pad: &mut CommandPad, bits: u32, frames: usize) -> Vec<PadOutput> {
        (0..frames).map(|_| pad.update(bits)).collect()
    }

    #[test]
    fn default_buttons_are_the_games() {
        let mut p = CommandPad::new(Arc::new(PadLayout::xv2_default()));
        assert!(
            run(&mut p, pad::LT, 30)
                .iter()
                .all(|o| o.buttons == btn::BOOST)
        );
        assert_eq!(p.update(pad::LB).buttons, btn::GUARD);
        assert_eq!(p.update(pad::RB).buttons, btn::LOCK_ON);
        assert_eq!(p.update(pad::LS).buttons, btn::DESCEND);
    }

    #[test]
    fn keyboard_has_a_key_each_for_boost_and_the_ultimate_menu() {
        let mut p = CommandPad::new(Arc::new(PadLayout::xv2_default()));
        assert_eq!(p.update(pad::EXTRA3).buttons, btn::ULT_MOD);
        assert_eq!(
            p.update(pad::EXTRA4 | pad::RT).buttons,
            btn::BOOST | btn::SKILL_MOD
        );
    }

    #[test]
    fn lt_with_rt_is_the_ultimate_menu() {
        let mut p = CommandPad::new(Arc::new(PadLayout::xv2_default()));
        let out = run(&mut p, pad::LT | pad::RT, 30);
        assert!(
            out.iter()
                .all(|o| o.buttons == btn::SKILL_MOD | btn::ULT_MOD)
        );
        // Letting go of both quickly is not a step: RT was held.
        let mut p = CommandPad::new(Arc::new(PadLayout::xv2_default()));
        p.update(pad::RT);
        p.update(pad::LT | pad::RT);
        assert_eq!(p.update(0).buttons, 0);
    }

    #[test]
    fn rebinding_moves_the_context_rules() {
        let map = ButtonMap {
            boost_step: pad::LB,
            descend: pad::LT,
            guard: pad::LS,
            ..Default::default()
        };
        let mut p = CommandPad::new(Arc::new(map.layout()));
        assert_eq!(p.update(pad::LT).buttons, btn::DESCEND);
        assert_eq!(p.update(pad::LB).buttons, btn::BOOST);
        assert_eq!(
            p.update(pad::LB | pad::RT).buttons,
            btn::SKILL_MOD | btn::ULT_MOD
        );
    }

    #[test]
    fn stamina_break_button_flicks_and_attacks() {
        let mut p = CommandPad::new(Arc::new(PadLayout::xv2_default()));
        let o = p.update(pad::EXTRA2);
        assert_eq!(o.buttons, btn::HEAVY);
        assert!(o.flick_forward);
    }

    #[test]
    fn stamina_break_modifier_changes_light_and_heavy() {
        let map = ButtonMap {
            stamina_break_modifier: pad::RS,
            ..Default::default()
        };
        let mut p = CommandPad::new(Arc::new(map.layout()));
        let mut update = |bits| {
            let out = p.update(bits);
            (out.buttons, out.flick_forward, out.flick_started)
        };
        assert_eq!(update(pad::RS), (0, false, false));
        assert_eq!(update(pad::RS | pad::WEST), (btn::LIGHT, true, true));
        assert_eq!(update(pad::RS | pad::WEST), (btn::LIGHT, true, false));
        // The other attack before the first is let go is a flick of its own.
        let both = pad::RS | pad::WEST | pad::NORTH;
        assert_eq!(update(both), (btn::LIGHT | btn::HEAVY, true, true));
        assert_eq!(update(pad::NORTH), (btn::HEAVY, false, false));
        assert_eq!(update(pad::RS | pad::EAST), (btn::KIBLAST, false, false));
    }

    #[test]
    fn passthrough_keeps_bcm_bits() {
        let mut p = CommandPad::new(Arc::new(PadLayout::passthrough()));
        let bits = btn::LIGHT | btn::GUARD | btn::ULT_MOD | btn::ASCEND;
        assert_eq!(p.update(bits).buttons, bits);
    }
}

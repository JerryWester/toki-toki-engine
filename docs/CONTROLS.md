# Controls and rebinding

Input goes through two layers:

1. **Device to pad** (`crates/toki-app/src/controls.rs`). Keyboard keys and
   gamepad buttons set *pad* bits (`toki_sim::input::pad`: south/east/west/north,
   LB/RB/LT/RT, stick clicks, D-pad, start/select, and four extra buttons for
   keys or back paddles). Only these bits go into `PlayerInput`, which is what
   rollback netcode sends. This layer is local to your machine.
   Pads go through gilrs, whose mapping table can be wrong for a pad on
   Windows (`misnumbered_right_stick`). The log names the pad in use.
2. **Pad to game** (`crates/toki-sim/src/pad.rs`). The player's `PadLayout`
   turns pad bits into the BCM buttons `Command` reads, the way the game's
   `CommandPadButton` objects (`Command::m_padD48`) do. This is where the left
   trigger's context rule (with RT it is the ultimate menu) lives, inside the
   deterministic sim. A layout is part of match setup: online, both peers must
   use the same layouts.

## Skills

Hold RT and press a button. The skills on them are listed in the bottom right
corner while RT is held, and change while LT is held too:

| Button | RT | RT + LT |
| --- | --- | --- |
| Y (heavy) | Super 2 | Ultimate 2 |
| X (light) | Super 1 | Ultimate 1 |
| B (ki blast) | Super 3 | Awoken skill |
| A (jump) | Super 4 | Evasive skill |

On the keyboard RT is `U`, LT is left Shift, and Y, X, B and A are `K`, `J`, `L`
and Space. Fighters start without ki, which most supers need: hold RT and A for
Goku's and Vegeta's Energy Charge. Evasives cost stamina and also work while
being hit.

## Scouter

D-pad left, or `1` on the keyboard, looks through the scouter: the view goes
into your fighter's head and shows the level, health and ki of the others, and
the skills of the one you are locked on to. Press it again to go back. You can
walk, fly and jump meanwhile, but not attack or boost dash. Guarding or being
hit closes it. Without a lock-on the mouse or the right stick turns the view. It
only opens in the control mode with the fighter's own camera.

## Sound

`M` turns the sound off and on. These environment variables set it up before
the start:

| Variable | Meaning | Default |
| --- | --- | --- |
| `TOKI_VOLUME` | Everything, 0 to 100 | 100 |
| `TOKI_MUSIC` | Music, 0 to 100 | 100 |
| `TOKI_VOICE_VOLUME` | Voices, 0 to 100 | 100 |
| `TOKI_VOICES` | `en` or `ja` | `en` |

Voices are read from `data0.cpk` beside `data.cpk`.

## Left trigger

With the default `ButtonMap`:

| Press | Result |
| --- | --- |
| LT held while RT (super menu) is held | Ultimate menu (`ULT_MOD`, with RT's `SKILL_MOD`) |
| LT held without RT | Boost (`BOOST`, bit `0x20`) |

What boost does is up to the fighter's state, as in the game
(`MobShareStateBoostDash`): boost plus a tilted stick starts a boost dash
with its start action (`CMN.bac` 0x07). If boost is let go before that action
ends, the dash becomes a step (forward, back or to a side, relative to the
lock-on target). Held through it, the dash continues until the stick returns
to neutral. So the tap/hold threshold is the length of the start animation,
not a setting.

Rebinding `boost_step` moves both rules to the new button, and the ultimate
menu follows `skill_menu`.

## Stamina break

A stamina break is a BCM entry that needs `CHARA_FWD | FLICK` plus light or
heavy. The game marks a frame as a flick only if the stick left neutral (after
6 neutral frames) at most 3 frames earlier, so the flick and the press must
land within about 4 frames. Two assists, both off by default:

- `flick_assist = lenient`: the flick counts for 10 frames after the stick
  leaves neutral, and needs only 3 neutral frames before it.
- `stamina_break_light` / `stamina_break_heavy` buttons (keyboard `Y` / `H`,
  pad `extra1` / `extra2`): one press is a forward flick plus the attack. The
  flick points at the character's facing, so it needs a lock-on target like
  the stick version. `flick_forward` binds a flick on its own, to combine
  with any attack button.

Online, the assists are part of each player's settings that both peers
agree on; a lobby can later decide whether to allow them.

## Homebrew options

Changes to the game's own rules, for your own fighter. Off by default, and set with
environment variables for now (`1` turns one on; the web build has no
environment, so it always plays by the game's rules):

- `TOKI_NO_TURN_AROUND=1`: no turn-around animation before running or
  attacking with the back to the target. An attack faces the target at once
  instead, then starts.
- `TOKI_KEEP_STRAFING=1`: in the air, the fighter keeps facing its target and
  strafing at any distance. The game switches to flying freely beyond 5 m.

In the sim they are `Homebrew` on each `Fighter`. Online, each player's options
are sent along with their controls (`toki_net::Controls`), and apply to that
player's fighter on both machines.

## `controls.cfg`

Native builds read `controls.cfg` from the working directory; the web build
reads the same text from the `toki-controls` localStorage entry. `#` starts a
comment. Unknown lines are logged and skipped.

```
# Game functions to pad buttons
# (none, a/south, b/east, x/west, y/north, lb, rb, lt, rt, ls, rs,
#  dpad_up/down/left/right, start, select, extra1..extra4)
light = x
heavy = y
ki_blast = b
jump = a
guard = rb
skill_menu = rt
boost_step = lt
descend = lb
lock_on = rs
switch_target = dpad_up
stamina_break_light = extra1
stamina_break_heavy = extra2
flick_forward = none
scouter = dpad_left

# original | lenient
flick_assist = original

# Turning the camera without a lock-on: 1 (slow) to 10 (fast), in the game's
# steps, and yes | no
camera_speed = 5
camera_invert_x = no
camera_invert_y = no

# Keyboard keys to pad buttons (winit KeyCode names). The first `key` line
# replaces the whole default keyboard map.
key KeyJ = x
key KeyK = y
key KeyL = b
key Space = a
key KeyQ = rb
key KeyU = rt
key ShiftLeft = lt
key KeyC = lb
key KeyF = rs
key KeyG = dpad_up
key KeyH = extra2
key KeyY = extra1
key Digit1 = dpad_left
```

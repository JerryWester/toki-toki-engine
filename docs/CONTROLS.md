# Controls and rebinding

Input goes through two layers:

1. **Device to function** (`crates/toki-app/src/controls.rs`). Keyboard keys,
   mouse buttons and pad buttons are bound to functions such as "jump". This
   is the layer you change, in the options or in `controls.cfg`. It is local to
   your machine and can change in the middle of a battle, also online.
   [sdl3-cc-rs](https://github.com/JerryWester/sdl3-cc-rs) reads the pads on all
   systems, with [grip buttons](#grip-buttons) where a pad has them
   (`gamepads.rs`). The log names the pad in use. In a game started from Steam,
   the pads that Steam Input takes care of are Steam's virtual Xbox pads. What
   each system can't do, such as Xbox pads with a cable on macOS, is in the
   [port's README](https://github.com/JerryWester/sdl3-cc-rs#what-works).
2. **Function to game** (`crates/toki-sim/src/pad.rs`). Each function has a fixed
   *pad* bit (`toki_sim::input::pad`), and only these bits go into `PlayerInput`,
   which is what rollback netcode sends. A `PadLayout`, the same for everyone,
   turns them into the BCM buttons `Command` reads, the way the game's
   `CommandPadButton` objects (`Command::m_padD48`) do. This is where the left
   trigger's context rule (with RT it is the ultimate menu) lives, inside the
   deterministic sim.

## Defaults

The game's own, read from the exe: the pad from the first preset of the table
at 0x140f8a4b0, the keys from `s_default_scan_keys` in the decomp's
`InputMgr.cpp`.

| Action | Pad | Keyboard and mouse |
| --- | --- | --- |
| Light / heavy | X / Y | Left / right mouse button |
| Ki blast | B | `Q` |
| Jump, ascend | A | `Space` |
| Descend | Left stick click | `Left Alt` |
| Boost, step | LT | `Left Shift` |
| Guard | LB | `E` |
| Lock on | RB | Middle mouse button |
| Super menu | RT | `F` |
| Ultimate menu | RT + LT | `R` |
| Scouter | D-pad left | `1` |
| Stamina break, light / heavy | none | `Y` / `H` (not in the game) |
| Stamina break modifier | none | none (not in the game) |

The game also has keys for what the engine lacks: mouse wheel (next target),
`Z` or right stick click (Dragon Radar), `2` or D-pad up (quest info), `Tab` or
D-pad right (battle items) and `Left Ctrl` or D-pad down (chat). In the engine
`Tab` changes the camera.

In a battle the window holds the mouse and moving it turns the camera. `Tab` to
the free camera, the pause menu or another window lets it go.

## Pause menu

`Esc` or Start opens it, and closes it again. From a page of the options `Esc`
goes back one page and Start closes everything. The battle and its sounds stand
still meanwhile; the music and the menu's own sounds play on.

| | Move | Change a value | Confirm | Return | Default | Clear a binding |
| --- | --- | --- | --- | --- | --- | --- |
| Mouse | Point at an item, wheel for long lists | Click its arrows or its bar | Left click | Right click | Click the hint | Click the hint |
| Keyboard | `W` / `S`, up / down arrows | `A` / `D`, left / right arrows | `Enter`, `Space` | `Esc`, `Backspace` | `X` | `Delete` |
| Pad | D-pad, left stick | D-pad, left stick | A | B | X | Y |

All hints at the bottom right can be clicked.

- **Restart** puts the fighters back to where they started, with the health, ki
  and stamina they started with. It is grey online and while a replay is
  recorded or played back.
- **Training Settings** sets how health, stamina and ki fill, what the opponent
  does (**CPU Status**), and whether it recovers when it is knocked down. The
  last five have the computer fight: with the game's four strengths, or the way
  it plays the character in the Festival of Universes. As in the game, all
  gauges start on Auto-Recovery. The settings count once the page closes and
  stay until the game is closed. Grey whenever Restart is.
- **Options** has four of the game's pages. The camera's direction and speed,
  the volumes of music, effects and voices, [**Vibration**](#vibration) (on by
  default), the flick for a
  [stamina break](#stamina-break), **Exact HUD Values** (numbers on the
  health, ki and stamina bars, off by default) and **Physics Effects** (hair,
  belts, skirts and capes swing and rocks fly around charging fighters, on by default) work at once and are saved
  (see [Saved options](#saved-options)). **Record Replays** (off by default, not
  in the browser) is saved too and counts from the next match on. It writes each
  match to [a file](REPLAYS.md). For the controls, see
  [Changing the controls](#changing-the-controls).
  **Graphics Settings** has Display Mode (`F11` changes it too) and Vsync, both
  not in the browser, Anti-Aliasing (OFF, FXAA or SMAA), HDR Filter, Shadow Quality, Glare Level, Massive Particles (snow,
  embers, confetti) and Enhanced Graphics (better water and reflections, more
  loose rocks; counts from the next battle on). They are saved as well.
- **Close Game** is only in the desktop build.

The hints at the bottom right show the Xbox pad's buttons, whichever device you
use.

These keys and buttons are fixed. Online the battle goes on behind the menu, and your fighter
stands still. In a browser, `Esc` first makes the browser let go of the mouse,
which opens the menu.

## Changing the controls

Options, Control Settings has a page for the keyboard and the mouse and one for
the controller. Confirm an action, then press the key or button that it should
have:

- If another action has it, the menu asks first. After Yes that action has none.
- Clear (Y or `Delete`) leaves an action without a key or button. The game does
  not allow that.
- Default puts the page back to the game's own controls, after a question.
- `Esc` cancels. So does Start for a controller button, and B for a key.
- The keys for moving and for menus and views can't be assigned: `W` `A` `S` `D`,
  the arrows, `Esc`, `M`, `Tab`, `Home` and `PageUp` / `PageDown`. Nor
  can Start on a controller.

Light and heavy stamina breaks in one press are at the end of the list, with a
modifier that turns the attacks into them while it is held. The two have no
controller button at first, and the modifier has no key either. All three suit a
[grip button](#grip-buttons). Actions that the engine lacks are not listed.

## Grip buttons

The buttons on the back of a controller can be bound like any other on the
controller page. Nothing is on them at first. The menu calls them `L4`, `R4`,
`L5` and `R5`, as on the Steam Deck:

| Controller | L4, R4 | L5, R5 | What it needs |
| --- | --- | --- | --- |
| 8BitDo Ultimate 2 | L4, R4 beside the bumpers | PL, PR on the back | Bluetooth, or DInput mode: hold B and Home while turning it on. In XInput mode the system does not see them. |
| 8BitDo Pro 3 | The upper pair | The lower pair | Not in XInput mode. Not tried. |
| 8BitDo Ultimate 2C, Pro 2 | The only pair | | Not in XInput mode. Not tried. |

The game has no pictures of these buttons, so the menu and the skill list show
[our own drawings](../crates/toki-render/assets/buttons/README.md).

Only the Ultimate 2 on Windows was tried. Many others that sdl3-cc-rs knows have
them too, such as the Steam Controllers and the DualSense Edge. On Linux the
system may have to allow reading such a controller directly, with the udev rules
that come with Steam (often a package called `steam-devices`); without them it
works, but may lack its grip buttons.

For the Steam Deck, and for any other controller that Steam knows, put a keyboard
key on the grip button in Steam's controller layout for the engine, and bind that
key on the keyboard page. Steam shows games a plain Xbox controller, so a grip
button can't reach the engine as one.

## Skills

Hold RT and press a button. The skills on them are listed in the bottom right
corner while RT is held, and change while LT is held too. On the keyboard hold
`F` or, for the second column, only `R`:

| Button | RT | RT + LT |
| --- | --- | --- |
| Y (heavy) | Super 2 | Ultimate 2 |
| X (light) | Super 1 | Ultimate 1 |
| B (ki blast) | Super 3 | Awoken skill |
| A (jump) | Super 4 | Evasive skill |

Fighters start without ki, which most supers need: hold RT and A (`F` and
`Space`) for Goku's and Vegeta's Energy Charge. Evasives cost stamina and also work while
being hit.

"DUAL" ultimates need an ally. Their first blow costs 300 ki. If it hits, every
ally who can help sees a banner and can join with guard and a heavy attack
(LB and Y) while its gauge fills, for 100 stamina.

## Vibration

The gamepad shakes as in the game: with the camera in hits and moves, where a
move asks for it, in a guard break, against a wall, in a hard landing and in a
knockout. It stops while the battle is paused and while another window is in
front. As in the game it only shakes while the gamepad is what you play with: a
key or a mouse button ends that, and the gamepad's next input starts it again.
Replays do not shake it.

**Vibration** in Options, Game Settings switches it off. Switching it on shakes the gamepad
at half strength for half a second, to show that it works. The log says whether the
pad in use can vibrate. What some pads need for it, such as newer firmware, is in
the [port's README](https://github.com/JerryWester/sdl3-cc-rs#what-works).

## Saved options

What you change in the options is saved at once, and is still there the next
time. It is a text file, `toki-toki-engine/settings.cfg` in `%APPDATA%` on
Windows and in `~/.config` elsewhere. In a browser it is the `toki-settings`
localStorage entry. `TOKI_SETTINGS` names another file; empty saves nothing.

```
camera_speed = 5       # 1 to 10
camera_invert_x = no   # yes | no
camera_invert_y = no
music_volume = 50%     # 0% to 100%, the menu has steps of 10%
sfx_volume = 50%
voice_volume = 50%
exact_hud_values = no  # yes | no
physics_effects = yes  # yes | no
record_replays = no    # yes | no
vibration = yes        # yes | no
display_mode = windowed # windowed | borderless
vsync = yes            # yes | no
anti_aliasing = fxaa   # off | fxaa | smaa
hdr_filter = yes       # yes | no
shadow_quality = low   # off | low | medium | high
glare_level = low      # off | low | high
massive_particles = yes # yes | no
enhanced_graphics = yes # yes | no
jump = a               # a pad button, or none
jump_key = Space       # a key, several with commas, or none
```

The names of the actions, buttons and keys are those of
[`controls.cfg`](#controlscfg).

It only has the options you changed, and they win over `controls.cfg`. The
variables under [Sound](#sound) win over both, for that run. Delete the file to
start over.

## Scouter

D-pad left, or `1` on the keyboard, looks through the scouter: the view goes
into your fighter's head and shows the level, health and ki of the others, and
the skills of the one you are locked on to. Press it again to go back. You can
walk, fly and jump meanwhile, but not attack or boost dash. Guarding or being
hit closes it. Without a lock-on the mouse or the right stick turns the view. It
only opens in the control mode with the fighter's own camera.

## Sound

`M` turns the sound off and on. Music, effects and voices start at half volume,
5 of 10 in the options. These environment variables set it up before
the start:

| Variable | Meaning | Default |
| --- | --- | --- |
| `TOKI_VOLUME` | Everything, 0 to 100 | 100 |
| `TOKI_MUSIC` | Music, 0 to 100 | as in the options |
| `TOKI_VOICE_VOLUME` | Voices, 0 to 100 | as in the options |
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

The dash takes 9.6 stamina a second, and the stamina breaks when none is left.
While it is broken there is no step and no dash, as in the game.

A new button for `boost_step` takes both rules with it, and the ultimate menu
follows `skill_menu`.

The keyboard has a key for each, as in the game: `boost` (left Shift) is only
ever boost and `ultimate_menu` (`R`) works without `skill_menu`.

## Stamina break

A stamina break is a BCM entry that needs `CHARA_FWD | FLICK` plus light or
heavy. The game marks a frame as a flick only if the stick left neutral (after
6 neutral frames) at most 3 frames earlier, so the flick and the press must
land within about 4 frames. Options for that, which the game does not have:

- `flick_assist = lenient`: the flick counts for 10 frames after the stick
  leaves neutral, and needs only 3 neutral frames before it.
- `flick_assist = off`: the stick never does a stamina break, so a flick with
  light or heavy is the plain attack. The buttons below still work. The one
  skill that uses flicks otherwise (`1200_GG1_PDV`) is not affected.
- `stamina_break_modifier`: while it is held, light and heavy are the stamina
  breaks. It is on nothing until you choose a key or button.
- `stamina_break_light` / `stamina_break_heavy` buttons (keyboard `Y` / `H`,
  none on a pad until you choose one): one press is a forward flick plus the attack. The
  flick points at the character's facing, so it needs a lock-on target like
  the stick version. `flick_forward` binds a flick on its own, to combine
  with any attack button.

`flick_assist` is "Stamina Break Flick" in the Game Settings (Default, Lenient,
OFF). Each player has their own. Online, both machines learn both players'
choices when they connect, and a replay keeps them, so a change made during such
a battle counts from the next one on. Bindings, the modifier included, change at
once everywhere. A lobby can later decide whether to allow these options.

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
#  dpad_up/down/left/right, start, select, l4, r4, l5, r5, extra1..extra4)
light = x
heavy = y
ki_blast = b
jump = a
guard = lb
skill_menu = rt
boost_step = lt
boost = extra4
ultimate_menu = extra3
descend = ls
lock_on = rb
switch_target = none
stamina_break_light = extra1   # like none: no real pad has it
stamina_break_heavy = extra2
stamina_break_modifier = none
flick_forward = none
scouter = dpad_left

# original | lenient | off
flick_assist = original

# Turning the camera without a lock-on, until you change it in the options: 1 (slow) to 10 (fast), in the game's
# steps, and yes | no
camera_speed = 5
camera_invert_x = no
camera_invert_y = no

# A key for a function, or several with commas, or none
jump_key = Space

# Or keys for whatever is on a pad button above (winit KeyCode names, or MouseLeft, MouseRight,
# MouseMiddle, MouseBack, MouseForward). The first `key` line
# replaces the whole default keyboard map.
key MouseLeft = x
key MouseRight = y
key KeyQ = b
key Space = a
key KeyE = lb
key AltLeft = ls
key ShiftLeft = extra4
key MouseMiddle = rb
key KeyF = rt
key KeyR = extra3
key Digit1 = dpad_left
key KeyY = extra1
key KeyH = extra2
```

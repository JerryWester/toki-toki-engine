# Replays

The desktop build can record battles to files and play them back.

## Recording every match

**Record Replays** in Options, Game Settings is off by default. While it is on,
each match gets a file named after the time at which it started, such as
`2026-12-30_04-25-13.replay` (local time), in this folder:

- Windows: `%APPDATA%\toki-toki-engine\replays`
- Elsewhere: `$XDG_CONFIG_HOME/toki-toki-engine/replays`, or
  `~/.config/toki-toki-engine/replays`

`TOKI_REPLAYS` names another folder. If a file of that name is there already, as
with two windows on one machine, `_2` is added.

- Matches are the battles against the computer and all online ones. Training is
  not recorded, as its settings can change at any time.
- The option counts from the next match on. Restart starts another match, with
  its own file.
- A match that is left before "FIGHT!!!" disappears has no file.
- While a match is recorded, a change of Stamina Break Flick counts from the next
  one on.

There is no menu to play them yet. Until then, `TOKI_REPLAY` with the path of a
file does it, as below.

## One file with TOKI_REPLAY

This environment variable records one battle or plays one back. Record Replays
does nothing meanwhile.

```powershell
$env:TOKI_REPLAY = "fight.replay"; cargo run -p toki-app --bin toki-desktop
```

- If the file does not exist, the battle is recorded to it, from the moment
  "FIGHT!!!" disappears and the controls count until the battle is over.
- If the file exists, it is played back. The same command run twice records and
  then shows the recording. The game never writes over a file, so delete it or
  pick another name to record again.

The window title shows which of the two is happening, and the time.

| Key in a playback | Effect |
| --- | --- |
| Left arrow | Jumps to the start of the current 30-second part, or of the part before it during a part's first second |
| Right arrow (hold) | Three times the speed: two ticks are only simulated, the third is also shown |
| Tab | Changes the camera as usual. The free camera can fly around the replay (WASD, mouse) |

Online battles can be recorded too ([NETCODE.md](NETCODE.md)). Each player sets
`TOKI_REPLAY` on their own machine. To play it back, leave `TOKI_PLAYER` unset; it shows the view of the
player who recorded it. With `TOKI_PLAYER` set, a file that exists is neither
played back nor written over, and the battle is not recorded. Two windows on
one machine need two file names.

The stage and the fighters come from the file, so `TOKI_STAGE` only matters for
recording, and so do `TOKI_SUPERS`, `TOKI_ULTIMATES`, `TOKI_AWOKEN` and `TOKI_SUPER_SOUL`.
PageUp and PageDown do nothing while `TOKI_REPLAY` is set.

## Who fights

The file says who fights (`ReplayFighter`), and nothing else is asked for it:

- A character of the cast is there with its costume, the ids of all its skills and
  the number of its Super Soul, not only with the number of a skill set. So a
  replay will stay right when players can change these. Goku and Vegeta in a
  battle that was started without the select screen have those of their costume.
- A created character is there as a whole, with the preset that it wore: looks,
  attribute points, clothes, Super Soul and skills. Its `.excac` file can be
  changed or deleted afterwards. The packet is the one that goes to an online
  opponent ([MATCHMAKING.md](MATCHMAKING.md)), so a replay does not hold what
  nobody has identified in that file.

There can be any number of fighters. Files from before format version 7 have two.

Files from before format version 6 don't say who fights. They play with Goku
against Vegeta in their first costumes, whoever it was.

## How it works

The sim is deterministic ([DETERMINISM.md](DETERMINISM.md)), so a replay is the
match setup (stage, fighters, their teams, random seed, whose view it is, each fighter's `toki_net::Controls`,
and which fighters a computer plays) and each tick's inputs. A computer player decides again in a playback;
its own inputs are not used. Playing it back runs the battle again. That is 41 bytes a tick
with two fighters, about 9 MB an hour, in `toki_net::replay`. Each tick has:

- the `PlayerInput` of every fighter, with the target that its player picked;
- how the player turned the camera, so that the playback shows the same view;
- a checksum of the world after the tick.

The entrance is not in the file. It takes no input, so a playback runs it
anyway, and does not count its time. Files from before battles had an entrance
(format version 3) still open and play without one, and those from before there
were computer players (version 4) play with an opponent that does nothing.

The 30-second snapshots are copies of the battle and its cameras in memory,
taken as the playback reaches them. They are not in the file, so one can only
jump to parts that have been played.

The checksums tell when a playback stops being the recorded battle. The log and
the title then say from what time on. It happens when the sim or `data.cpk` has
changed since. A replay by a build with another sim also gets a warning at the
start, but is still played. This makes a recording a test for changes that
should not affect the sim.

Online, a tick is written down once no rollback can change it
(`Session::take_final_ticks`), 8 ticks after it was played. So the last 8 ticks
before the game closes are not recorded.

A crash loses at most the last second of a recording.

## Missing

- The web build has no replays.
- Jumping forward past what has been played. That needs the snapshots in the
  file, and so a way to save `BattleWorld`.
- After a jump, only the effects of the actions under way and of the shots in
  flight start again, from their beginning. Others
  that were on screen are missing until they would have ended.
- The control mode (Tab) of the recording is not saved. A playback starts with
  the normal battle camera.

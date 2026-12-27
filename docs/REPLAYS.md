# Replays

The desktop build can record a battle to a file and play it back. There is no
menu yet, so one environment variable does both:

```powershell
$env:TOKI_REPLAY = "fight.replay"; cargo run -p toki-app --bin toki-desktop
```

- If the file does not exist, the battle is recorded to it, from the moment the
  stage has loaded until the game closes.
- If the file exists, it is played back. The same command run twice records and
  then shows the recording. The game never writes over a file, so delete it or
  pick another name to record again.

The window title shows which of the two is happening, and the time.

| Key in a playback | Effect |
| --- | --- |
| Left arrow | Jumps to the start of the current 30-second part, or of the part before it during a part's first second |
| Right arrow (hold) | Three times the speed: two ticks are only simulated, the third is also shown |
| Tab | Changes the camera as usual. The free camera can fly around the replay (WASD, mouse) |

The stage comes from the file, so `TOKI_STAGE` only matters for recording.
PageUp and PageDown do nothing while `TOKI_REPLAY` is set.

## How it works

The sim is deterministic ([DETERMINISM.md](DETERMINISM.md)), so a replay is the
match setup (stage, random seed, both players' `toki_net::Controls`) and each
tick's inputs. Playing it back runs the battle again. That is 41 bytes a tick,
about 9 MB an hour, in `toki_net::replay`. Each tick has:

- both players' `PlayerInput`;
- how the player turned the camera, so that the playback shows the same view;
- a checksum of the world after the tick.

The 30-second snapshots are copies of the battle and its cameras in memory,
taken as the playback reaches them. They are not in the file, so one can only
jump to parts that have been played.

The checksums tell when a playback stops being the recorded battle. The log and
the title then say from what time on. It happens when the sim or `data.cpk` has
changed since. A replay by a build with another sim also gets a warning at the
start, but is still played. This makes a recording a test for changes that
should not affect the sim.

A crash loses at most the last second of a recording.

## Missing

- Online battles are not recorded. The session would have to hand out each
  tick's inputs once no rollback can change them any more.
- The web build has no replays.
- Jumping forward past what has been played. That needs the snapshots in the
  file, and so a way to save `BattleWorld`.
- After a jump, only the effects of the actions under way start again. Others
  that were on screen are missing until they would have ended.
- The control mode (Tab) of the recording is not saved. A playback starts with
  the normal battle camera.

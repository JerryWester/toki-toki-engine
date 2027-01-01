# Combo sweep

`toki-combo-sweep` plays every string of light and heavy attacks of every
character on Goku, and of a fresh created character of each race. It lists the
strings that miss or let go of him. It needs the game's files and is not part of
the tests: run it by hand after work on hits, movement or damage states.

```
cargo run --release -p toki-app --bin toki-combo-sweep -- data.cpk sweep.tsv
python3 tools/combo_report.py sweep.tsv > report.md
```

The whole roster takes about nine minutes on four cores, nearly all of it for
steps of the battles. `--only GOK,VGT` plays
some of it (the created characters have codes such as `HUM`), and `--part 1/16`
a sixteenth.

Created characters play in the height that their race begins with in the creator.
`--heights 1,2,3,4` plays each of them in all four, which changes the size of their
hitboxes, their reach and their speed. They are then called `SYM-1` to `SYM-4`;
`--only SYM` plays all four. A line in `tools/combo_known_misses.tsv` for `SYM` is
for every height, and one for `SYM-4` only for that one.

## What it does

- Nothing is drawn. Each step covers 1/60 second of battle time, as in the game,
  and they run as fast as the machine can: some 300 times real time per core.
- The fighters start 3 m apart (`--distance`), or 2 m or 1 m where the first attack
  does not reach from there. `start` has the distance. Goku stands with the default
  settings of training mode: he recovers from every knockdown.
- Two stages (`--stages`): BFsei is flat, and in BFtok the floor is 43 m below.
- The strings come from the commands of the character: after each attack it tries
  light and heavy, each in a copy of the battle, until neither does anything.
- Every button is pressed as early as the game takes it. If an attack misses that
  way it is pressed up to 34 frames later.
- A string that still fails is tried with five other seeds: how the target staggers
  is a matter of chance.
- A string that fails all the same is listed with the timing that gets the furthest, so
  its first `MISS` is the attack that no timing saves.

## Reading the file

| Verdict | Meaning |
| --- | --- |
| `ok` | Every attack hits, and the target never gets free. |
| `timing` | The same, but some presses had to wait. `delays` has the frames. |
| `chance` | It works only with another seed. |
| `FAIL` | No timing and no seed that was tried works. |

`MISS` is an attack that hits nothing. `DROP` is one that hits after the target
got out of its damage state. `hits` has the attacks with their actions and the
hits of each hitbox: `L[435:>300:1]` is a light attack that rushes in with action
435 and hits once with 300. A `-` is a hitbox that was out only while the target
could not be hit.

The report puts failures on the way through 9L, 5H, 5L3H, LHH and HLHLH first. Players
use these the most, so a failure there is more likely to be a mistake of the engine.

Misses that were seen in the real game too go into `tools/combo_known_misses.tsv`:
character, action, stages, how the string ends, and why. The report lists them apart
and does not count them.

## What it leaves out

- Strings with directions, held or charged buttons, jumps, steps and skills.
- The strings of awoken forms that are not characters of their own.
- Whether the game itself fails in the same way.
- `FAIL` tries delays only for the attack that misses and the three before it.
- A string that works with the first seed is not tried with others, though it may
  fail by chance (`--seeds` plays more of them).

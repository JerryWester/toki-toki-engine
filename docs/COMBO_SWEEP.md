# Combo sweep

`toki-combo-sweep` plays every string of light and heavy attacks of every
character on Goku, and of a fresh created character of each race. It lists the
strings that miss or let go of him. It needs the game's files and is not part of
the tests: run it by hand after work on hits, movement or damage states.

```
cargo run --release -p toki-app --bin toki-combo-sweep -- data.cpk sweep.tsv
python3 tools/combo_report.py sweep.tsv > report.md
```

The whole roster takes about eleven minutes on four cores, nearly all of it for
steps of the battles. `--only GOK,VGT` plays
some of it (the created characters have codes such as `HUM`), and `--part 1/16`
a sixteenth.

## What it does

- Nothing is drawn. Each step covers 1/60 second of battle time, as in the game,
  and they run as fast as the machine can: some 200 times real time per core.
- The fighters start 3 m apart (`--distance`). Goku stands with the default
  settings of training mode: he recovers from every knockdown.
- Two stages (`--stages`): BFsei is flat, and in BFtok the floor is 43 m below.
- The strings come from the commands of the character: after each attack it tries
  light and heavy, each in a copy of the battle, until neither does anything.
- Every button is pressed as early as the game takes it. If an attack misses that
  way it is pressed up to 34 frames later.

## Reading the file

| Verdict | Meaning |
| --- | --- |
| `ok` | Every attack hits, and the target never gets free. |
| `timing` | The same, but some presses had to wait. `delays` has the frames. |
| `FAIL` | No timing that was tried works. |

`MISS` is an attack that hits nothing. `DROP` is one that hits after the target
got out of its damage state. `hits` has the attacks with their actions and the
hits of each hitbox: `L[435:>300:1]` is a light attack that rushes in with action
435 and hits once with 300. A `-` is a hitbox that was out only while the target
could not be hit.

## What it leaves out

- Strings with directions, held or charged buttons, jumps, steps and skills.
- The strings of awoken forms that are not characters of their own.
- Whether the game itself fails in the same way.
- `FAIL` tries delays only for the attack that misses and the two before it.

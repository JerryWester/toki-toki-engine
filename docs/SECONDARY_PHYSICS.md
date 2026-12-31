# Secondary physics (plan item 2E): findings

How the game moves hair, belts, skirts and capes, what is known about its
`.scd` files, and what is still missing. The files are read
(`crates/toki-formats/src/scd.rs`), but nothing moves yet. Findings come from
`DBXV2.exe` (Steam v1.27.00), every `.scd` file in `data.cpk`, and the decomp,
which has the loader, the physics model and the joints (written, not all
byte-exact).

Each claim is marked:

- **[exe]** read in the disassembly.
- **[data]** counted or seen in the files.
- **[decomp]** from the decomp's source, whose names are partly guesses.
- **[guess]** inferred from values; check it before relying on it.

## How it works

It is not a cloth simulation. Each `.scd` file describes small rigid bodies on
the `SCD_*` bones of a part, linked by joints and springs, which the game
simulates with Havok (`hknp`). [exe]

- 285 files in 105 character folders. On average 9 bodies and 7 joints per
  file, at most 28 bodies and 27 joints. [data]
- Every joint names bodies that exist in its own file. [data]
- Havok is out of scope for the decomp, so the goal is motion that looks the
  same, not an identical result.

## The files

`Scd::parse` reads all 285 files. The layout is that of the decomp's
`include/DBXV2/Game/Common/ScdFile.h`, and each field is explained in `scd.rs`.
`toki-cpk scd` checks all files and `toki-cpk scd PATH` prints one. [data]

- The header is 16 bytes: `#SCD`, the version at `+6` (183 files are 1, 102 are
  2), and bit 0 of `+8` for big-endian, which no file is. Chunks follow, each
  with a tag and a size that includes these 8 bytes, up to `END0`.
- In all 2498 bodies, the names start right where the decomp's fields end, so
  no field is missing or too many. Joints are shorter if they are hinges, and
  springs have 4 more bytes at the end, which the game does not read.
- No number is infinite or not a number, and all joint axes have length 1.
- `BDY2`, `CSR0` and the joint kinds 0 to 2 exist in the loader, but no file has
  them. The parser reads the first two and reports the others as an error.

| What | Count |
|---|---|
| Bodies | 1830 free, 668 that follow the animation |
| Shapes | 2355 boxes, 99 spheres, 44 convex |
| Joints | 1646 hinges, 334 ragdoll joints |
| Springs | 520 |

What this means for a simulation: [data]

- All free bodies are boxes, there are no capsules, and only animated bodies are
  convex (the shape that is not fully understood).
- Nearly all bodies keep their bone's centre at its place under the parent, so
  bones only turn. Only 4 free bodies limit the axis that they turn about.
- Gravity is a factor for each body: 3 in the middle, up to 50.
- 258 of the 520 springs, all in version 1, have both flags off (pushing and
  pulling). By the decomp they then do nothing. Not checked in the game.
- 16 files have no skeleton under the usual name beside them (such as
  `VGT_hair_scd.scd`). Whether a costume uses them was not checked.
- `HUF_303_obi.scd` has three bodies and `OSB_000_skirt_scd.scd` one without a
  bone in the skeleton. The game leaves such bodies out, with their joints and
  springs. [decomp]

## Frame update

`CharaAttach::Update` (decompiled) places the part, applies wind, then calls
the physics model at `0x1403553c0`, which does this: [exe]

1. Takes the attachment's velocity and turning speed from its change since the
   last frame.
2. Bodies that follow the skeleton are driven to the animated pose.
3. The other bodies get part of the attachment's motion added, plus a drag of
   their own (`+0x260` in the body object while the attachment moves, `+0x264`
   while it is still). `CFG`'s first value caps the first of these.
4. If a reset was asked for (`SetPhysicsRate`), it skips all this and runs
   `0x140354e20` instead. The lobby code does this on teleports.

## Code map

| Address | What |
|---|---|
| `0x14034fba0` | Physics model constructor |
| `0x1403544f0` | `.scd` loader, dispatches on the tag |
| `0x140353c90`, `0x1403540c0` | `BDY0`, `BDY1` when the version is not 1 |
| `0x140350a70`, `0x140350ec0`, `0x1403512b0`, `0x1403516f0`, `0x140351b30`, `0x140351f90` | `BDY0` to `BDY5`, version 1 |
| `0x1403523a0`, `0x140352c30`, `0x140353450` | `CSR0` to `CSR2` |
| `0x140350750` | `ACT0` |
| `0x140357cd0`-`0x14035cc80` | `XG::SecondaryAction`, `SecondaryBody`, `SecondaryConstraint` |
| `0x140302110` and nearby | `XG::HavokWorld` |

In the decomp, all of these are written: `CharaAttach`, `CharaAttachPhysics` (the
physics model), `CharaAttachPhysicsFile` (the loader) and the `Secondary*`
classes. `HavokWorld` is written in part.

In this engine, `bcs.rs` reads each part's `.scd` name, `scd.rs` reads the file
and `chara.rs` merges the bones at rest. Nothing loads the file for a battle.
The simulation would hook into `update_pose` in `crates/toki-render/src/chara.rs`.

## Unknowns

- Gravity, time step and solver settings (`HavokWorld` in the decomp, not read for
  this yet).
- Which collision layers touch each other, and whether parts hit the body,
  the stage or the other fighter.
- The fields that `ScdFile.h` still calls `unknown`, and shape 3.

## Suggested order

1. Done: the `.scd` reader and `toki-cpk scd`.
2. Read gravity, time step and the layer table from the decomp's `HavokWorld`.
3. Simulate Goku's belt and hair (`GOK_000_obi.scd`, `GOK_000_hair.scd`).
   An existing library such as Rapier should save writing a solver; nobody has
   tried it here or measured what it adds to the web build.
4. Add body collision, wind and resets on teleports, then compare capes, coats
   and skirts with footage of the game.

This is visual only: keep it out of `toki-sim` and the rollback state.

`.fpf` files are not part of this. They hold whole-body poses and eye values
(`FpfFile` and `FpfOperator` in the decomp).

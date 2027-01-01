# Secondary physics (plan item 2E): findings

How the game moves hair, belts, skirts and capes, what is known about its
`.scd` files, and what is still missing. The files are read
(`crates/toki-formats/src/scd.rs`), and a first port with Rapier
(`crates/toki-render/src/secondary.rs`) swings every part in battles. Findings
come from `DBXV2.exe` (Steam v1.27.00), every `.scd` file in `data.cpk`, and the decomp,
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

The world is stepped once a frame (`HavokWorld::Step`). [decomp]

## Places, angles and layers

- Gravity is -9.8, at `+0x18` of the settings in a stage's `#FMP` header. The
  same table that says which attacks meet which bodies has the layers of the
  parts, too: 16 meets only 18; 18 meets 16 and 19; 19 meets 18 and 19; 25
  meets nothing. None of them meets the stage. 14 stages were read, and all say
  the same. Goku's belt has 16 and 25, so it swings through his legs. [data]
- The points of a joint are in the space of the body's shape, not of its bone.
  Read that way, the two points of a joint fall together at rest (0.14 mm apart
  in the middle, 31 mm otherwise). [data]
- A shape turns about x, then y, then z. [data]
- A joint's angle is that of its first body as seen from the second. Read that
  way, the limits of Goku's belt (-15 to 60 degrees) let it swing away from the
  body; the other way they would let it swing into it. [guess]
- Which way round the plane limits of a ragdoll joint count is open, but those
  that this can be told from are the same on both sides. [guess]

## The port with Rapier

`secondary.rs` follows `CharaAttachPhysics` in the decomp for the drag, the
motion that the bodies get from the model, and how a body turns its bone. Rapier
solves the joints and moves the bodies, one update for each of the battle, 60 a
second. After a rollback it waits until the battle is past where it was.

**Physics Effects** in the Game Settings turns it on and off for all parts, also
during a battle, and the loose rocks around charging fighters with them (by
Jerry's wish). It is on at first.

What differs from the game or is not known:

- How hard the joints hold is the engine's own (`JOINT_FREQUENCY`, `ITERATIONS`),
  chosen so that every part comes to rest: with Rapier's own values 47 of 269
  kept shaking, one by 23 degrees an update. The file's fields for it
  (`stabilization`, `limit_strength`) and the time factor of some bodies are not
  used.
- A ragdoll joint's cone is a pyramid here, since Rapier has no cone.
- Springs count the speed after the update, or strong ones would shake.
- The bodies start anew if the model moves more than 3 m in an update, or after
  more than 10 updates at once. The game does it when it is told to.
- Wind is left out. No caller of it was found in the battle code.
- Nothing swings where time does not pass in the battle's updates, such as in
  the character select.

Checked with every file that has a skeleton beside it (269 parts), standing,
running, dashing and turning around in the pose of the skeleton
(`parts_of_the_game_come_to_rest` in `secondary.rs`): none goes wrong, and all
come to rest. An update took about 0.09 ms for each part, 0.35 ms at most, on
Jerry's PC. Goku's belt and hair, Piccolo's cape, Whis' robe and Vegeta's armor
look right in pictures, running, stopping and standing. None of it was compared
with footage of the game.

Rapier makes the web version's `.wasm` 2.1 MB larger (7.6 to 9.7 MB), or 0.7 MB
when compressed (2.1 to 2.8 MB), before `wasm-opt`.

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

In this engine, `bcs.rs` reads each part's `.scd` name, `scd.rs` reads the file,
`chara.rs` in `toki-formats` merges the bones and loads the file, and
`update_pose` in `crates/toki-render/src/chara.rs` runs the simulation.

## Unknowns

- The solver settings of the attachments, and how stiff the game's joints look.
- The fields that `ScdFile.h` still calls `unknown`, and shape 3.

## Suggested order

1. Done: the `.scd` reader and `toki-cpk scd`.
2. Done: gravity, time step and the layer table.
3. Done: all parts swing, with a switch in the options.
4. Compare hair, belts, skirts, capes and coats with footage of the game.
5. Find the wind, if battles have any.

This is visual only: keep it out of `toki-sim` and the rollback state.

`.fpf` files are not part of this. They hold whole-body poses and eye values
(`FpfFile` and `FpfOperator` in the decomp).

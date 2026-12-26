# Secondary physics (plan item 2E): findings

How the game moves hair, belts, skirts and capes, what is known about its
`.scd` files, and what is still missing. Nothing here is implemented yet.
Findings come from reading `DBXV2.exe` (Steam v1.27.00) and every `.scd` file
in `data.cpk` on 2026-12-23.

**Update, December 26, 2026:** the decomp now has the loader, the physics model
and the joints (written, not all byte-exact). Its
`include/DBXV2/Game/Common/ScdFile.h` maps every body, joint and spring chunk
and says what the numbers do. Where it differs from the tables below, trust
the decomp. The marks below show what was known before that.

Each claim is marked:

- **[exe]** read in the disassembly.
- **[data]** counted or seen in the files.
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

## `.scd` layout

All values are little-endian in the shipped files. Offsets are in bytes.

Header, 16 bytes: magic `#SCD`; `+6` version byte (183 files are 1, 102 are
2); bit 0 of `+8` means big-endian (never set in the files). [exe] [data]

Chunks follow from `0x10`: a 4-byte tag, a `u32` size that **includes** these
8 bytes, then the data. `END0` ends the file. Walking the chunks this way
reaches `END0` in all 285 files. [data]

| Tag | Count | Meaning |
|---|---|---|
| `CFG0`, `CFG1` | 82, 203 | Settings |
| `BDY0`, `BDY1`, `BDY3`, `BDY4`, `BDY5` | 1141, 65, 9, 107, 1176 | Bodies |
| `CSR1`, `CSR2` | 492, 1488 | Joints |
| `ACT0` | 520 | Springs [guess] |

The loader also accepts `BDY2` and `CSR0`, which no file uses. The version
matters: `BDY0` and `BDY1` have different loaders in version 1 and in other
versions, and `BDY2` to `BDY5` are only read in version 1. [exe]

All offsets below count from the start of the chunk (its tag). Name offsets
stored in a chunk also count from there, and names end with a zero byte. The
attached part's scale multiplies lengths. [exe]

### `CFG0` / `CFG1`

- `+0x08` f32: cap on the carried motion (see the frame update). Usually 5,
  10 or 20.
- `+0x0C` f32, `CFG1` only: factor for the turning motion. 0 in all but two
  files.

### `BDY5`

The other body chunks are mapped in the decomp's `ScdFile.h`. It also corrects
three guesses in this table: `+0x10` is the centre, `+0x1C` the axis of the
angle limits, and the shapes 1, 2, 3 and 4 are box, sphere, convex and capsule
(3 is not fully understood).

| Offset | Meaning |
|---|---|
| `+0x08` | Name offset; the bone the body drives [exe] |
| `+0x0C` | Flags: the low 2 bits and bit 2 are read separately; meaning unknown [exe] |
| `+0x10`, `+0x1C` | Two 3-float vectors: offset and rotation [guess] |
| `+0x28`, `+0x2C` | Usually 180 and -180: angle limits [guess] |
| `+0x30` | Shape: 1 takes three sizes (1119 bodies), 2 takes one (31), 3 takes more (26) [exe] [data]. Probably box, sphere, and capsule or cylinder [guess] |
| `+0x34`, `+0x40` | Shape offset, scaled, and rotation [guess] |
| `+0x50` | Shape sizes, scaled [exe] |
| `+0x6C` | Motion kind, 1 or 4. 4 looks like "follows the animated bone" [guess] |
| `+0x70` | 16, 19 or 25; probably the collision layer [guess] |
| `+0x74` | Mass, multiplied by the scale cubed [guess from the scaling] |
| `+0x78` onwards | Friction, damping and drag style values, not told apart |

### `CSR1` / `CSR2`

| Offset | Meaning |
|---|---|
| `+0x08`, `+0x0C` | Name offsets of the two bodies [exe] |
| `+0x10` | Kind. Only 3 (1646 joints) and 6 (334) are used [data] |
| `+0x14`, `+0x20` | Joint position in each body, scaled [exe] |
| `+0x34`, `+0x40`, `+0x4C`, `+0x58` | Axes, two per body; the loader makes each pair perpendicular (read in `CSR2` only) [exe] |
| `+0x64` onwards | Limits and strengths. The first is 10 or 40 in the samples, so probably degrees [guess] |

Kind 3 is a limited hinge (one axis, between two angles) and kind 6 a ragdoll
joint (limits for twist and swing), from `XG::SecondaryConstraint` in the decomp.

### `ACT0`

Only kind 0 is used. Offsets are from one sample. It looks like a spring
between two points, like `XG::MapSpring` in the decomp [guess]:

`+0x08`, `+0x0C` body names; `+0x10` kind; `+0x14`, `+0x20` a point in each
body; `+0x2C` rest length; `+0x30` strength; `+0x34` damping; `+0x38` bits for
pushing and pulling.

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

In this engine, `bcs.rs` reads each part's `.scd` name and `chara.rs` merges
the bones at rest. Nothing loads the file. The simulation would hook into
`update_pose` in `crates/toki-render/src/chara.rs`.

## Unknowns

- Gravity, time step and solver settings (`HavokWorld` in the decomp, not read for
  this yet).
- Which collision layers touch each other, and whether parts hit the body,
  the stage or the other fighter.
- The fields that `ScdFile.h` still calls `unknown`, and shape 3.

## Suggested order

1. Write the `.scd` reader in `toki-formats`, with a `toki-cpk` check over all
   285 files.
2. Read gravity, time step and the layer table from the decomp's `HavokWorld`.
   This can run in parallel with step 1. (The `Secondary*` classes, once part
   of this step, are done.)
3. Simulate Goku's belt and hair (`GOK_000_obi.scd`, `GOK_000_hair.scd`).
   An existing library such as Rapier should save writing a solver; nobody has
   tried it here or measured what it adds to the web build.
4. Add body collision, wind and resets on teleports, then compare capes, coats
   and skirts with footage of the game.

This is visual only: keep it out of `toki-sim` and the rollback state.

`.fpf` files are not part of this. They hold whole-body poses and eye values
(`FpfFile` and `FpfOperator` in the decomp).

# Movable stage props (for plan item 3F): findings

Some stages have floating objects that fighters can knock about: the "beans" in
Hell and the asteroids in the two space stages. This is how the game moves
them. Nothing here is implemented yet; the engine loads these objects as solid,
unmoving scenery. They wait for stage destruction (3F), because they are the
same system.

Findings come from the 67 main stage maps in `data.cpk`, from `DBXV2.exe`
(Steam v1.27.00) and from the
[decomp](https://github.com/JerryWester/dbxv2_slop_decomp), on 2026-12-27.
Nothing was compared with the running game.

Each claim is marked:

- **[exe]** read in the disassembly.
- **[decomp]** read in the decomp's source.
- **[data]** seen in the map files.
- **[guess]** inferred; check it before relying on it.

## In short

The props use the records of destructible scenery. Normal scenery is a fixed
body until it breaks. A prop is a free-moving body from the start, and all but
one of them have no gravity. [data]

## Which stages

| Stage | Objects | Mass | Gravity | Damping (linear / angular) | Friction | Restitution | Break limit |
|---|---|---|---|---|---|---|---|
| `BFhel` | 26 `hnBeans_H200_00`..`H209_01` (10 models) | 20 | 0 | 0.1 / 0.7 | 0 | about 0.9 | 1 |
| `BFspe` | 1 `hn47_meteoA00` | 100 | 0 | 0.5 / 1.0 | about 0.9 | 0.1 or less | 10000 |
| `BFspe` | 3 `hn48_meteoB*`, 4 `hn49_meteoC*` | 100 | 0 | 0 / 1.5 | about 0.9 | 0.1 or less | 10000 |
| `BFspv` | the same 8 asteroids | 100 | 0 | 0 / 1.5 | about 0.9 | 0.1 or less | 10000 |
| `BFsei` | 1 `BFseih89_jar`, breaks into pieces | 7.6 | normal | 1.5 / 0.8 | 0.7 | 0.2 | 10 |

All of this is [data].

- `meteoA` has a shattered model of 64 pieces. The other asteroids are one
  piece.
- `GBB_BREAK_*` and `XAS_BREAK_*` objects in several stages are free-moving
  too, but they carry lock-on and hit actions, so they are targets of other
  modes, not props. [guess]
- Not scanned: `DMtwh03` (older map version) and the side maps
  (`_QST`, `_GBB`, `_EVE`, `_CMB`, `_BTL`).

## Where the numbers are in `#FMP`

The offsets are [data], and the engine's `collision.rs` reads the same collider
instances for their shapes.

| Place | Contents |
|---|---|
| Header `+0x18` count, `+0x1C` offset | Materials, 24 bytes each: name, trigger type, friction (twice), restitution, a large constant |
| Header `+0x20` count, `+0x24` offset | Motion properties, 28 bytes each: name, gravity factor, time factor, max linear speed, max angular speed, linear damping, angular damping |
| Collider instance `+0x08` | Body record of the piece |
| Collider instance `+0x0C` | Body record of the intact object |
| Collider instance `+0x18` | Break limit, an impulse. Goes to `MapNode` `+0x78` [exe], which the decomp calls `m_unknown078` |
| Collider instance `+0x1C` | Break time in seconds [decomp] |

A body record starts with `u16` material index, `u16` motion properties index
(`0xFFFF` for none), `u16` unknown (7), `u16` motion type (0 fixed, 1
keyframed, 2 dynamic), `i32` layer, `f32` mass. Velocities, centre of mass,
volume and inertia follow.

## How one breaks loose

1. **By contact.** When two bodies meet, the game multiplies the closing speed
   by the mass and breaks the object if that reaches the break limit
   (`MapBreakOffModifier::OnManifold`). [decomp] With a limit of 1, almost any
   touch frees a bean. The asteroids and most of the ordinary scenery that was
   looked at have 10000.
2. **By a "Breaker" volume.** Some moves carry one: BAC type `0x01` items with
   hitbox flag `0x8` (`MobAction::vf05`, `Hit::AddSensor`). Whatever breakable
   object it overlaps breaks, whatever its limit, and a free-moving one also
   gets a push away from the volume. The impulse is the mass, up to 100, so
   both beans and asteroids change speed by about 1 unit per second. Several
   volumes in one frame give one push (`Hit::DispatchHavokOverlap`,
   `0x14014a0a0`). [decomp]
   - They are rare: 7 in `CMN.bac` (entries 168-170 and 195-198, which work
     only on a fighter with status flag `0x400`, set by certain hits taken) and 3 each in Goku's and Vegeta's own
     files (498, 499, 603). [data] Skill files were not scanned.

Once loose, Havok does the drifting, bouncing and collisions. Fighters
probably push props by plain body contact, through Havok. [guess]

## Beans (Hell)

All [exe]. The class is `Stage`, which the decomp does not have.

- At stage load, objects whose name starts with `hnBeans` go into a list of at
  most 50 (`Stage` `+0xA70`), each with a random spin of 0 to 0.5 per axis and a
  random bobbing rate.
- Until it is touched, a bean gets a vertical speed of 0.5 times a sine wave
  and its random spin, every frame.
- The first touch "breaks" it, which swaps it for the same-looking loose body
  and stops the bobbing.
- A loose bean lasts 30 seconds and fades out during the last one. The time is
  in the map, in the object action `SET BREAK PARTS INVISIBLE`; without the
  action it is 2 seconds.
- Hell does not use the usual callback that throws broken pieces outward (7
  times their mass), so beans are not flung away when they break loose.

## Asteroids (space)

- No bobbing. [exe]
- `meteoB` and `meteoC` have no shattered model, so once loose they stay, with
  no time limit. `meteoA` really breaks, and its pieces are thrown and vanish
  after the default 2 seconds. [guess, from the code and data together]

## Leaving the stage

A loose prop more than 230 units from the stage centre on any axis loses its
physics, coasts on and fades out. [exe] The map asks for this with the object
action `LIMIT MOVE INVISIBLE`, which also gives the fade time: 2 seconds for
beans, 5 for `meteoB` and `meteoC` in `BFspe`. `meteoA` and all of `BFspv` lack
it. [data]

## Functions in `DBXV2.exe`

| Address | What it does | In the decomp |
|---|---|---|
| `0x14014a0a0` `Hit::DispatchHavokOverlap` | Breaker volume against the map | Yes |
| `0x140146520` `Hit::FlushImpulses` | Applies the queued pushes | Yes |
| `MapBreakOffModifier::OnManifold`, `MapNode::Break`, `MapNode::UpdateOne` | Break by contact, swap to the pieces, count down and fade | Yes |
| `0x140268590` | Stage load; finds the beans and sets the callbacks | No |
| `0x140267030` | Stage update; bobbing from `0x140267807`, distance limit from `0x140267912` | No |
| `0x14026ce10`, `0x14026ceb0` | A bean's first touch, and the common break callback (effect, sound, network) | No |
| `0x14026c850` | Lifetime of loose pieces, as Hell uses it | No |
| `0x14026c9a0` | The usual version, which also throws the pieces | No |
| `0x14026ae80` | Stores the time from `SET BREAK PARTS INVISIBLE` | No |
| `0x14026d850` | Part of the distance limit | No |

`MapNode::SetVelocity` in the decomp sets the *angular* velocity, despite its
name.

## When this is built

- Positions, speeds, spin, time left and "touched or not" have to be sim state,
  and the random spin has to come from something both machines share (see
  [DETERMINISM.md](DETERMINISM.md)).
- The stage's triangles are fixed in world space today. Props need theirs apart
  from the rest, to move with the object.
- Havok is out of scope for the decomp, so the goal is motion that looks the
  same, not an identical result.

## Not known

- Whether plain body contact really pushes them, and how hard.
- Whether ki blasts and beams push or break them.
- Whether a vanished bean comes back. No code for it was seen, but it was not
  searched for.

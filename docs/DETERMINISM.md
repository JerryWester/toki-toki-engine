# Determinism rules for `toki-sim`

The end goal is rollback netcode for online 1v1. Rollback sends only inputs,
predicts the remote player's next inputs, and when a real input arrives late it
restores an older snapshot and re-simulates the frames since. That works only if
the battle sim is **bit-for-bit deterministic**: the same snapshot plus the same
inputs must give the same state on every machine, native or browser, debug or
release. A desync is silent (the two players just see different fights), so the
rules below are enforced by tests and lints rather than by review.

## What is rolled-back state

- Everything in `toki_sim::BattleWorld`. It is cloned each tick (`Clone` is the
  snapshot), so it must be plain data: no `Rc`/`RefCell`, no handles into the
  renderer, no pointers to things outside it.
- Static data loaded from the game files (stage collision, parsed
  BAC/BCM/EAN) sits behind an `Arc` and is never mutated mid-battle, so
  snapshots stay cheap.
- Rendering, VFX, audio and the camera are **not** sim state. They read the
  world after each tick and must cope with the sim jumping back a few frames.
  The free camera (`BattleCamera`) lives in the app; the only camera fact the
  sim sees is the yaw each player's stick is relative to, inside `PlayerInput`.

## Inputs

`toki_sim::PlayerInput` is the only thing that crosses the network: 8 bytes per
player per tick (BCM button bits, an `i8` stick, a 16-bit binary camera yaw).
Analog values are quantized before they reach the sim. Never pass `f32` input,
wall-clock time or frame-rate-dependent values into `BattleWorld::step`.

## Math

- `+ - * /`, `sqrt`, `abs`, `floor`, `ceil`, `round`, `min`, `max` and
  comparisons are exact under IEEE 754 and safe to use directly. Rust never
  fuses `a * b + c` into an FMA unless you call `mul_add`.
- Trig, `exp`, `ln`, `powf` and `powi` differ between platform libms. Use
  `toki_sim::math` (pure-Rust `libm`). `crates/toki-sim/clippy.toml` bans the
  `std` versions.
- glam is built with `scalar-math` (no SSE2/simd128 paths, whose dot products
  and quaternion products can round differently) and `libm`. Cargo unifies
  features, so the renderer uses the same glam build.
- Upgrading `libm` or `glam` can change results. `math::tests::libm_bits_are_pinned`
  catches the libm case; the CI trace catches everything else. Treat a changed
  trace as a breaking netcode change (old replays and peers on older builds
  will desync).

## Other rules

- No `HashMap`/`HashSet` in sim state or anywhere iteration order matters
  (their seed is random per process). Use `Vec`, `BTreeMap` or `BTreeSet`.
- Randomness comes only from `toki_sim::EmRandom` (a port of the game's
  `XG::Eva::EmRandom`) stored inside the state. Peers agree on the seed before
  the match (`BattleWorld::reseed`).
- No threads inside a tick, and no reading clocks.
- Every new state type implements `toki_sim::Checksum` covering **all** its
  fields. Destructure `self` in the impl, as `Fighter` and `BattleWorld` do, so
  that adding a field without hashing it fails to compile.

## How it is checked

- `SyncTest` (`toki_sim::rollback`) rolls back 8 frames after every tick and
  re-simulates them, comparing checksums; it catches state missing from
  snapshots and order-dependent bugs. `tests/determinism.rs` runs it over
  20 seconds of scripted mashing for both fighters, in the open arena and
  in a walled stage with triangle collision.
- `examples/sim_trace.rs` prints one checksum per frame for a scripted
  60-second fight in each of the two, and in a small ring where hits keep
  landing. CI (`.github/workflows/determinism.yml`) runs it native and
  on `wasm32-wasip1` under wasmtime, in debug and release, and fails on any
  difference.

Run everything locally:

```sh
cargo clippy -p toki-sim --no-deps --all-targets -- -D warnings
cargo test -p toki-sim
CARGO_TARGET_WASM32_WASIP1_RUNNER=wasmtime cargo test -p toki-sim --target wasm32-wasip1
cargo run -q -p toki-sim --example sim_trace > native.txt
CARGO_TARGET_WASM32_WASIP1_RUNNER=wasmtime \
  cargo run -q -p toki-sim --example sim_trace --target wasm32-wasip1 > wasm.txt
diff native.txt wasm.txt
```

## Known limits

- The scripted scenarios use made-up actions and commands (`scenario.rs`), so
  code that only real game files reach (most damage reactions, for example) is
  covered by unit tests but not by the native and wasm comparison.
- x86-64 and wasm32 are the checked targets. ARM (Apple Silicon, phones) is
  expected to match under these rules but is not in CI yet.
- `toki-net` runs sessions over this sim (`docs/NETCODE.md`). Only native
  builds can connect so far.

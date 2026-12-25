# Planning: next steps

This is a handoff plan for whoever picks up toki-toki-engine next. It
groups the next pieces of work into **tiers**:

- Work items in the same tier don't depend on each other, so several
  agents (or one agent, in any order) can take them at the same time.
- A tier depends only on earlier tiers, and only where an item says so.
  Items with no listed dependency can start right away.

`docs/PLACEHOLDERS.md` is the detailed "what exists and what is fake"
audit. This file says what to do next and in which order. Update both
when an item lands.

## Ground rules (read first)

- **Goal and accuracy bar.** Reimplement Xenoverse 2's battle system as
  close to the decomp (`JerryWester/dbxv2_slop_decomp`) as possible. For
  now "feels right" is good enough; frame-exact is not required yet.
  eternity_common and XV2-Tools are useful references but not gospel:
  on conflict, the decomp and the exe win.
- **End goal: rollback netcode for online 1v1.** `toki-sim` must stay
  deterministic. See `docs/DETERMINISM.md`: no platform trig, no
  `HashMap` iteration, RNG in state, new state fields go in `Checksum`,
  sim/render split. CI compares native, release and wasm traces.
- **Don't assume two sides.** More fighters and more teams (2v2, 2v2v2,
  free-for-all with one fighter per team) may come later. New lock-on,
  damage and targeting code should ask "is this fighter an enemy of that
  one?" (today `a.team != b.team`), not look for "the other side" or "the
  other fighter". Two-team battles must still match the game exactly.
  This is a rule for new code, not a task: nobody needs to build these
  modes now. What assumes two today:
  - `Team` (`toki-sim/src/fighter.rs`) is only `Alpha` or `Beta`.
  - `hit.rs` gives each team the game's own collision layers, and the game
    has only a friend and a rival set. With more teams, compare the
    attacker's and the victim's team, then apply the game's ally or enemy
    rule.
  - `BattleWorld::init_positions` has spawn markers for sides A and B only.
  - Lock-on takes the first fighter of another team, and there is one
    `lock_on_target` for the whole battle (`PLACEHOLDERS.md` 1.7).
  - `toki_net::PLAYERS` is 2, and a session has one remote player.
- **No game data in the repo.** Each contributor supplies their own
  copy. Jerry's copy (exe, `data.cpk`, reference videos) is in his local
  `orig/` folder. Read it only on his machine (the device VM). Never
  copy game bytes, decrypted code, extracted assets or videos into the
  cloud container or a commit. Report derived values only (ids, speeds,
  flags, offsets). Follow the decomp repo's `AGENTS.md` for decomp work
  (claims, toolchain, no pasted disassembly).
- **Formatting.** `cargo fmt` reformats unrelated files in this repo.
  Run `rustfmt --edition 2024` on the files you changed only.
- **Each PR:** `cargo test --workspace`, clippy on the crates you
  touched, and `cargo check -p toki-app` for wasm32 and windows-msvc.
  Compare debug and release `sim_trace` output if the sim changed.

## Where things stand (Dec 21, 2026)

- Done: determinism foundation (PR 1), `Command` (PR 3), `MobAction`
  (PR 4), the movement share states with EAN root motion and model
  animation playback (PR 5, merged as "good enough for now"). The
  renderer runs the game's own shaders, translated to WGSL at load
  (PR 6). Stage lighting, stage materials on the game's shaders and the
  shader cache are in (1D).
- The known gaps in the share states are listed under "Unfinished" in
  `PLACEHOLDERS.md` section 1.1. Jerry recorded reference videos of each
  case in `orig/`.

---

## Tier 1: start now, all in parallel

### 1A. Movement share states (ported, waiting for a playtest)
- Done: ground vs. air while locked on, the real jump, step vanish, burst
  dash and reverse burst dash with homing, rush-in distance, Guard + Heavy
  and the heavy stamina-break hop (`PLACEHOLDERS.md` 1.1).
- **Done when** Jerry's videos and the engine look alike for each case.
- Next: fighters must push each other apart (the `Chara` / `CharaBody`
  layers), or dashes and lunges pass through a close target. 2A needs it.
- Decomp side: `Command.h` still calls the activator-condition mask
  `m_cancelFlags18` and the activator-state mask `m_bacEntryId1c`. The
  rename touches `Command.cpp` and `Mob.cpp`, so it needs their claims.

### 1B. `#BDM` parser and hitbox queries (start of `Hit`) (done, with follow-ups)
- Done: `#BDM` parser, bones posed in the sim, and bone-attached hitboxes
  tested against the other fighters every tick. Results are in
  `BattleWorld::hits`; 2A starts there. Nothing reacts yet.
- Checked on the real `data.cpk` with `toki-cpk hitboxes <CODE>...`.
- First follow-up: fighters must block each other. Today lunging attacks
  slide through a close target and miss. Find how the game does it (the
  `Chara` and `CharaBody` layers) before 2A.
- Decomp side: `Hit` is written but not finished; 0x140149390 is still
  missing there (the engine's port of it was read from the exe).
- Skill `.bdm` files parse, but come in with 2B.

### 1C. Battle camera (started)
- Done: `CameraDefault` drives the view (`toki-sim/src/default_camera.rs`),
  the stick is relative to it, and the flycam is a debug toggle (`Tab`).
- Framing values come from the game's `camera.cam`, per character.
- `CameraLocal`, the camera of two players on one screen, is ported and can
  be tried with `Tab`. A local two-player mode has to select it.
- `CameraSystem` holds the cameras and blends from one to the next. A new
  camera goes in there.
- Moves and hits start their recorded cameras (`CameraMotion`), shakes and
  timed views. Other cameras (`CameraEvent`, `CameraScouter`, `CameraSsp`)
  come later.
- Lock-on needs the game's target search (`MobTarget`).
- The camera lives in app state, not in the rollback sim, except for the
  yaw that goes into `PlayerInput`.

### 1D. Stage lighting and look (done, with follow-ups)
- Done: `.spm` light, ambient, rim, fog and the environment toon texture;
  stage materials on the game's own shaders with their culling, depth and
  address modes; translated WGSL cached on disk and in IndexedDB.
- `toki-snap --stage CODE` renders a stage offscreen for comparisons.
- Per-stage colour correction in a post-processing pass
  (`PLACEHOLDERS.md` 3.4).
- Shadow maps for fighters and stage, floor reflections and water
  (`PLACEHOLDERS.md` 3.2).
- Follow-ups (`PLACEHOLDERS.md` 3.2 and 3.4): YEBIS glare and depth of field, instanced grass, skinned stage parts.

### 1E. Character assembly (`.bcs`) (mostly done)
- Costumes are assembled from `<CODE>.bcs` part sets. This fixed Goku's
  belt and Vegeta's skirt, which borrow the pants' toon ramp.
- Left: colour selectors, body scales, accessories and scouter overlays
  (PLACEHOLDERS.md 4.2). Only avatars and a few other characters need them.

### 1F. Stage collision (`#FMP` collision section)
- Done: fighters collide with the ground, walls, invisible walls and
  intact objects of every battle stage. What is simplified is listed in
  PLACEHOLDERS.md 5.
- Left for other items: camera clamping, and destruction (3F). The parsed
  triangles keep their layer, so both can use them.

### 1G. Rollback session layer (native done, web left)
- Done: `toki-net`, a session on GGRS with input delay, prediction,
  rollback, time sync and desync detection; a handshake that swaps both
  players' controls; and a UDP transport. Two desktop windows can fight each
  other. See `docs/NETCODE.md`, which also lists what is missing.
- Next: a WebRTC transport for the web build (`matchbox_socket`). Browsers
  need a small signaling server to find each other, so somebody has to host
  one.
- Every later sim feature has to keep passing `SyncTest`. A new per-player
  option that the sim reads also has to go into `toki_net::Controls`.

---

## Tier 2: after the Tier 1 item each one names

### 2A. Damage and reactions (done, with follow-ups)
- Done: `Mob::vf70`/`vf74`/`vf75`/`vf76` hit resolution (`damage.rs`),
  `MobStateUtil::CalcDamage`, combo counters & damage tracking, push/launch/pull
  knockback physics, hitstun, blockstun, hitstop freeze frames, Ki and stamina
  awards, and BAC Type `0x03` invulnerability / super armor.
- Done: damage, guard, and recovery share states (`Damage`, `DamageAir`,
  `DamageGuard`, `JustGuard`, `JustGuardDamage`, `GuardBreak`, `YorokeDamage`,
  `FloatDown`, `BlowDown`, `WallDown`, `KuzureDown`, `Bound`, `Down`,
  `DownRecovery`, `Wakeup`, `Stun`, `Dead`).
- Done: `MobStats` (`mob_stats.rs`) for HP, recoverable HP, Ki, stamina,
  stamina-break countdown/linear refill, and passive stamina regen.
- Done: re-enabled BCM hit/block (`0x8`/`0x10`/`0x18`), damage-state (`0x10`),
  target air-damage (`0x100000`), stamina-break (`0x2000000`), and
  Ki/HP/stamina cost & threshold checks (with cost deduction on commit).
- Follow-ups: `.psc` per-character base stats, grabs (`damage_type == 0x0a`),
  attack-vs-attack clashes / Dokabaki, and status-effect states (`Taiyou`,
  `Shock`, `Sleep`, `Paralysis`, `TimeStop`).

### 2B. Skills and projectiles (needs 1B; skills alone need only 1A)
- Load skill BCM / BAC / EAN banks per equipped slot (CUS skill table
  and skill folders). Skill BAC ids are `1500 + 100 * slot` (read from
  the exe). This also brings basic ki blasts, which are a skill BCM.
- `#BSA` parser and `Shot::Manager` / `Runtime` / `Actor`: spawning
  from bones, homing, beams, multi-hit, clashes.

### 2C. Camera events (needs 1C)
- `.cam.ean` playback works for `CMN` and the characters' own moves. Left:
  the skills' files (kind 5, needs 2B), and an `#EMA` parser for the cameras
  of finishers.

### 2D. Minimal VFX (done, with follow-ups)
- Done: generic `#ERS` / `#AUR` / `#EPK` / `#EMP` / `#ETR` / `#ECF` parsers
  and in-place Native + WASM package loading (`BTL_CMN`, `BTL_AURA`,
  `BTL_CMN2`, stage `BG_*`).
- Done: render-side WebGPU particle (`#EMP`) and ribbon/trace (`#ETR`)
  simulator & batched renderer wired to auras (boost dash, burst dash,
  `BacType13AuraEffect`), vanish & action effects (`BacType08Effect`),
  hit/guard/Just Guard/stamina-break effects (`BdmSubEntry::effects()`),
  and speed lines. Strictly outside `BattleWorld` (rollback-safe).
- Follow-ups: `EepkAssetKind::Object` (`#EMO`/`#EMA` 3D aura/beam meshes),
  `LightMotion`, `ColorFade` overlays, `0x204` `EMP_MESH` geometry,
  `MassPtcl` GPU particles, and per-skill `.eepk` loading (with 2B).

### 2E. Secondary physics (needs 1E)
- `.scd` cloth and hair simulation for `SCD_*` bones. Render-side only,
  so it doesn't need to be deterministic.
- Scoped, not started. File layout, unknowns and build order:
  [SECONDARY_PHYSICS.md](SECONDARY_PHYSICS.md).

---

## Tier 3: needs most of Tier 2

- **3A. Battle flow:** `DemoBegining` (intro, Ready/Go),
  `DemoLoading`, `DemoResult`, round end.
- **3B. CPU opponent:** `.bai` / `.amk` AI and skill selection (needs
  2A, 2B).
- **3C. Battle HUD:** HP/Ki/stamina gauges, lock-on indicator, skill
  palette, combo counter (needs 2A).
- **3D. Audio:** CRIWARE `.acb` / `.awb` / HCA for sound effects, voices
  and music.
- **3E. Online 1v1:** run real battles over the 1G session layer (needs
  1G and the 2A/2B gameplay).
- **3F. Stage destruction:** `NeStageBreak` (needs 1F, 2A). Includes the
  ground-impact debris chunks, hidden until then (PLACEHOLDERS.md section 5).

---

## Tools left on Jerry's machine (device VM)

Working scripts from earlier sessions are in `$HOME/work` on the device
VM. They may not survive, so recreate them if they are gone:

- `cpkx.py`: CPK/UTF/CRILAYLA extractor.
- `rm.py`: BAC/EAN analyser.
- `dis.sh` / `xref.py`: objdump over the decrypted `.text` section.

The game data is at `$HOME/mnt/toki-toki-engine/orig/` (read-only).
The VM has no Rust and no GPU. Build in the cloud container and run only
static binaries there.

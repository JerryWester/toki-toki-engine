# Placeholders & Accuracy Audit

> **Current state:** `toki-toki-engine` is presently a cross-platform (Native + WebGPU/WASM) stage and character model viewer reading assets in place from `orig/data.cpk`. Nearly all gameplay, rendering, physics, and audio subsystems are placeholders that need full reimplementation and accuracy verification against Dragon Ball Xenoverse 2 (referencing [`dbxv2_slop_decomp`](https://github.com/JerryWester/dbxv2_slop_decomp)).

## Subsystem Overview

| Subsystem | Current State | Engine Location | XV2 Decomp Reference |
| --- | --- | --- | --- |
| CPK / `@UTF` / CRILAYLA | Working (in-place random access) | `crates/toki-formats/src/{cpk,utf,crilayla}.rs` | CRIWARE filesystem |
| Stage Layout (`#FMP`) | Partial (objects + spawn markers) | `crates/toki-formats/src/fmp.rs` | `XG::MapFile`, `SceneCtrlStage` |
| Meshes / Skeletons / Textures | Partial (`#EMD`, `#ESK`, `#EMB`, `#EMM`, DDS) | `crates/toki-formats/src/{emd,esk,emb,dds}.rs` | `xgcore/Eva/*` |
| Character Assembly | Partial (`.bcs` part sets; no colour selectors, body scales or accessories) | `crates/toki-formats/src/{bcs,chara}.rs` | `CharacterFileTable`, `.bcs` |
| Animation (`#EAN` / `#EMA`) | Partial (full `#EAN` bank, `AnimationSequencer`, `Lerp`/`Overwrite`/`Add`, mirror, merge solvers; no `#EMA` file parser yet) | `crates/toki-formats/src/{ean,esk}.rs` | `xgcore/Eva/{Animation,Skeleton,SkeletonMotioner,EmMotion}` |
| **Combat: Mobs** | **Partly ported** (movement share states: idle, run, rise, fall, boost dash/step, guard, skill; stats and damage pending) | `crates/toki-sim/src/fighter.rs`, `crates/toki-sim/src/mob_state.rs` | `XG::Game::Battle::Mob`, `MobStatsB0`, `MobShareState*` |
| **Combat: Mob Actions** | **Partly ported** (timeline, slot resolution, trigger windows, cancel windows, time scale, movement, EAN root motion, hitboxes; camera items run beside the sim; effects/sound pending) | `crates/toki-formats/src/bac.rs`, `crates/toki-sim/src/mob_action.rs` | `XG::Game::Battle::MobAction` |
| **Combat: Command** | **Ported** (input ring, edge/hold/flick tracking, BCM tree evaluation; Mob-side checks stubbed; timing windows read from DBXV2.exe) | `crates/toki-sim/src/command.rs`, `crates/toki-sim/src/pad.rs`, `crates/toki-app/src/controls.rs` | `XG::Game::Battle::Command` |
| **Combat: Hit** | **Detection only** (`#BDM` parser, bone-attached hitboxes against body capsules; no damage or reactions) | `crates/toki-formats/src/bdm.rs`, `crates/toki-sim/src/{hit,pose}.rs` | `XG::Game::Battle::Hit` |
| **Combat: Shot** | **Not implemented** (no `#BSA` / projectiles) | — | `XG::Game::Battle::Shot::{Manager,Runtime,Actor}` |
| **Camera System** | **Partly ported** (`CameraDefault`: lock-on framing, free look, walls, ground, hover sway, the game's framing values; `CameraLocal` for a shared screen, recorded cameras, shakes and timed views of moves and hits; not those of skills and scenes) | `crates/toki-sim/src/{camera_system,default_camera,default_camera/local,camera}.rs` | `CameraBase`, `CameraDefault`, `CameraLocal`, `CameraEvent` |
| **Toon Shader** | **Game shaders at runtime** (the game's own `TOON_UNIF_*` shaders, translated from `data.cpk` to WGSL at load; constants filled from decomp-recovered producers; scene light textures and `.spm` lighting still defaults). Hand-written `chara.wgsl` remains the fallback | `crates/toki-formats/src/dxbc/wgsl.rs`, `crates/toki-render/src/game_shader.rs`, `crates/toki-render/src/shaders/chara.wgsl` | `render_pass_x64/DynToon/*`, `xgcore/Eva/EmShaderDriverParam.cpp` |
| Stage Shader & Reflections | Partial (game shaders, shadows, floor reflections and water) | `crates/toki-render/src/{stage,reflection,scene_depth,screen_reflection}.rs`, `crates/toki-render/src/shaders/stage.wgsl` | `render_pass_x64/Game/Common/*` |
| **Loading Screen** | **Placeholder** (procedural fullscreen WebGPU spinner) | `crates/toki-render/src/{loading.rs,shaders/loading.wgsl}`, `web/` | `XG::Game::Battle::DemoLoading` |
| Stage Collision & Destruction | Collision from the `#FMP` map (fighters only); no destruction | `crates/toki-formats/src/{collision,havok}.rs`, `crates/toki-sim/src/stage_mesh.rs` | `#FMP` collision section, `NeStageBreak` |
| Cloth / Hair / Face Physics | Not implemented (rigid rest pose) | — | `.scd`, `FpfFile` / `FpfOperator` |
| VFX / Particles / Audio / HUD | Not implemented | — | `MassPtcl`, `HudCockpit`, CRIWARE ADX2 |
| Online Netcode (rollback) | Sessions on GGRS over UDP (native only): input delay, prediction, rollback, desync detection, setup handshake. No WebRTC, matchmaking or menu; player 2 cannot change the lock-on | `crates/toki-net`, `crates/toki-app/src/online.rs`, `crates/toki-sim/src/{rollback,checksum,input,math,rng}.rs`, `docs/NETCODE.md`, `docs/DETERMINISM.md` | Original is host-authoritative (`CPacketMobState*`); rollback is a deliberate departure |

---

## 1. Combat System (`crates/toki-sim`) — Partly Ported

`Command`, `MobAction` and the movement share states are ported from the decomp; hits, damage, stats and projectiles are not implemented yet. Every subsystem below should be reimplemented as close to the original engine as possible:

### 1.1 Mobs (`XG::Game::Battle::Mob`)
- **Current state:** `Fighter` (`crates/toki-sim/src/fighter.rs`) runs `Mob`'s update order: advance the action, sample input, evaluate the BCM tree (a match enters the skill state), else run the current share state. `crates/toki-sim/src/mob_state.rs` ports `MobStateShareBase` (`CheckMovementTransition`, `CheckCancelTransition`, `CheckMovementOrIdle`, the `CanEnter*` checks) and the Fw, Run, Rise, Fall, BoostDash (with the tap-to-step branch), Guard and Skill states. States play their actions from the character's `<CODE>_PLAYER.bac` (slot 0, ids from 0; `BacSet::share_base`), where the game keeps idle, run, fly, boost, step, rise, fall and guard; bodies move mainly by those actions' BAC movement items (per frame), plus EAN root motion on the step clips and the few velocities the states set in code. The move direction is the stick in world space (camera yaw applied); locked on, the fighter faces the target, plays the forward / back / side flight clip and moves along the stick (`Fighter::move_heading`). The renderer poses the model with the clip the action's main animation item names, at the sim's frame, and pins `b_C_Base` on the axes the sim already moves along. `ClassifyRelativeDir4` was read from the exe.
- **Stand-ins in the share states:** Jump (landing tables and jump parameters are not decompiled) lifts off with the rise action; Rise/Fall fall back to Run's 0.125-per-frame vertical speed when their actions carry no vertical motion; turning toward the stick blends at the states' turn rates and locked states face the target at once; lock-on distance rules, hover tilt, deflects, guard dash/run, ki-blast idle, suite height, Limit Burst, Flash Revive, stamina drain/break, transformations and remote/replay modes are not modeled. `HP`/`Ki`/stamina stay flat values.
- **Unfinished: playtest of PR 5 (Dec 21, 2026).** Jerry accepted the share states as "good enough for now", not finished. Compared with the real game, these are wrong. Reference videos of each case are in Jerry's local `orig/` (game captures: never commit them).
  - **Movement is always airborne.** Ground and air are detected correctly, but `run_select_move_bac` puts a locked-on fighter in flight whenever it moves (a stand-in for `SelectMoveBac`'s lock-on distance rules, which are not ported), so it never runs on the ground while locked on.
  - **Guard + Heavy fires an attack.** Most characters' base BCM has no Guard + Heavy move for this situation (Ultra Instinct uses the chord for a charge skill). Here it starts BAC 476 (Goku: the Heavy + Ki rush animation) and the fighter snaps back to where it started when the action ends. Likely an activator condition or BCM field the port does not check yet, and a position hand-off at the action's end.
  - **Jump, step vanish, burst dash and reverse burst dash are missing or incomplete.** Jump plays the aerial ascend animation (the jump state is a stand-in; its landing tables and parameters are not decompiled). Step vanish (Jump during a step) drops to the idle pose and freezes briefly. Burst dash (Jump + Light) plays its animation but does not home in on the lock-on target, and neither does reverse burst dash (Jump during a burst dash).
  - **Rush-ins cover too much ground.** Light's and Heavy + Ki's rush-in seem to travel further than in the game. The close range is the exe's default 4.0, not the character's own value (`Mob +0x1218` params), and the rush has no homing stop or body collision with the target.
  - **Heavy stamina break leaps.** Goku jumps into the air before the forward-flick Heavy (Goku: BCM entry 566, BAC 461); the game does it on the spot. Cause not found yet.
- **Needs reimplementation & accuracy check:**
  - Slot & team architecture (`Core::MainSystem` up to 14 battle slots, teams, lock-on target resolution, ally/enemy queries).
  - Stat calculations and resource rules (`MobStatsB0`: HP, Ki, Stamina, stamina-break state & recovery rates, passive/active Ki gain, Super Soul / buff modifiers).
  - The rest of the shared state machine (`Step`, `Jump`, `JustGuard`, `GuardBreak`, `Damage`, `DamageAir`, `DamageGuard`, `BlowDown`, `Down`, `Wakeup`, and the full `Skill` state).
  - Grounded vs. airborne movement physics (flight acceleration, inertia, step-dash, burst dash, ascend/descend curves, vertical/horizontal lock-on tracking).
  - Transformations / Awoken skills (part-set swaps, stat multipliers, aura/hair changes, drain rules).

### 1.2 Mob Actions (`XG::Game::Battle::MobAction`, `#BAC`)
- **Current state:** `#BAC` binary parser (`crates/toki-formats/src/bac.rs`) decodes `CMN.bac`, `<CODE>_PLAYER.bac`, and skill `.bac` files (`BacType00Animation` through `BacType1EMobParam`). `crates/toki-sim/src/mob_action.rs` ports `MobAction`'s timeline: `StartAction` / `ResolveBacFile` over the 15 BAC slots (`InitBacSlotTable` bases 0/1000/1100/1500..2400), the 16.16 frame cursor, `CheckBacEntryCondition`'s window test (`sub_1400bdc10`, read from the exe), `vf12` cancel windows feeding `Command`, type 0x04 time scale, type 0x02 movement, and root motion: `b_C_Base`'s translation in the playing EAN clip (`CMN.ean` for EAN type 0, the character's `.ean` for type 5), applied per tick on the axes the animation's `MOVE_X/Y/Z` flags allow, wrapping at the loop frame. Each fighter loads `<CODE>_PLAYER.bac`, `CMN.bac` and `CMN.ean`; the share states (1.1) decide what plays.
- **Stand-ins and gaps:**
  - The frame advances by the tick (the game reads it back from the animation sequencer); animations with `frame_end = -1` use the clip length when its EAN is loaded, else their item duration; items with EAN type 9 or 10 (face layers) are not the main layer (`MobBody::IsMainAnimLayer` is not decompiled; the rule follows XV2-Tools), so they never drive the timeline or root motion. An action whose last main item has a loop frame wraps its timeline back to it. `IsCurrentAnimFinished` treats a last item with a loop frame as never finishing.
  - The code that applies root motion (`MobGetFrameMove`, `XG::Game::Common::Chara`) is not decompiled; the flag rules follow XV2-Tools' XenoKit. Skill EAN banks (types other than 0 and 5) are not loaded.
  - Movement applies `vel + accel * t` per frame in character space (`t` in frames); the real `sub_1400d2470` is not decompiled. The game's run is 0.185 and its boost dash 0.4 a frame. The renderer's cross-fade between action clips is a fixed 0.1 s; the items' own blend times are not read yet.
  - Slot 0 is the character's `_PLAYER.bac` and slot 1 `CMN.bac`: BCM action ids and the share states' ids are `_PLAYER.bac` entries (the exe compares `m_actionIdB8` with 0x0e for a forward step, and `ResolveBacFile` falls back to slot 0, entry 0). Which slot `CMN.bac` really loads into is not confirmed.
  - Item condition flags (`m_flagsB0`, throw partner, camera focus) pass unconditionally.
  - Not run yet: invulnerability, tracking, charge, effects, projectiles, sound, part invisibility, status flags, type 0x0f functions, throws, physics, homing, eye movement, and the share states beyond 1.1.

### 1.3 Command & Input Routing (`XG::Game::Battle::Command`, `#BCM`)
- **Current state:** `crates/toki-sim/src/command.rs` ports `Command` from the decomp function by function: the 64-frame `CommandInputFrame` ring, `vf02`/`vf03`/`vf04` sampling (camera- and character-relative directions, flicks, hitstop-extended buffering), the `vf05`..`vf30` button queries, hold loops (`vf32`..`vf34`), `vf37` cancel categories, and `EvaluateBcm` / `SearchBcmBranch` / `CanExecuteBcmEntry` / `CommitRingResult`. Each fighter loads `<CODE>_PLAYER.bcm` from `data.cpk`. Keyboard and gamepad map to `PlayerInput` in `crates/toki-app/src/controls.rs` (`Tab` switches the keyboard between player 1 and the free camera).
- **Remaining gaps:**
  - `Command` asks its `Mob` through the `CommandMob` trait. Cancel windows come from the ported `MobAction`. `vf58` (the entry's `+0x1c` state mask, XV2-Tools' `ActivatorState`) and the condition part of `vf57` (the resolved entry's `+0x18` mask, XV2-Tools' `PrimaryActivatorConditions`) were read from the exe and are ported in `mob_state.rs` for the states and conditions the sim has (ground/air, target distance with the exe's default 4.0, base form, lock target); conditions it cannot evaluate yet (hits, blocks, damage, projectiles, health) fail. Costs, `vf56` mob-condition flags and skill locks are stubbed. The decomp names these fields `m_cancelFlags18` and `m_bacEntryId1c`; `toki-formats` keeps `cancel_flags` and `bac_entry_id_1c`.
  - Timing globals `g_141581800..g_141581814` (6, 6, 24, 6, 12, 3 frames) and the skill BAC bases `g_14157f99c` (1500 + 100 per slot) were read from DBXV2.exe 1.27.00 (static initializers and battle setup). `PatchBcmSkillOffsets` (0x140195db0) is not decompiled.
  - No skill BCMs are loaded yet (only the base `_PLAYER.bcm`), so ki blasts (a skill BCM) do nothing; pad remapping (`kPadBlockTable`), D-pad mash inputs and the system-UI blanking are not ported. Linux desktop builds have no gamepad support.
  - Button bits: the decomp's `Command.h` names `0x20` guard, `0x40` step, `0x200000` boost dash and `0x400000` dash, but the share states read `0x40` for guard, `0x20` for boost and `0x200000` for descend, matching XV2-Tools' `ButtonInput`. The sim follows the states; the `vf08`..`vf24` query names were renamed to match.
  - The pad layer (`crates/toki-sim/src/pad.rs`) models the game's `CommandPadButton` slots as data: LT = boost, LT with RT = ultimate menu. Tap versus hold is not a pad rule: the boost dash state turns into a step when boost is let go during its start action (`CMN` 0x07). Keyboard keys are placeholders, not XV2's PC defaults. See `docs/CONTROLS.md`.
  - Character-relative left/right now use `facing x Y` as local `+X` (the body transform is a rotation with local `-Z` forward); the earlier `Y x facing` swapped `CHARA_LEFT` and `CHARA_RIGHT`.
  - Not in the game: the optional stamina-break assists (`FlickAssist::Lenient`, one-button stamina break).

### 1.4 Hit Detection & Damage (`XG::Game::Battle::Hit`, `#BDM`)
- **Current state:** detection only; nothing reacts to a hit. `crates/toki-formats/src/bdm.rs` parses `#BDM`, and each fighter loads `CMN.bdm` and `<CODE>_PLAYER.bdm`. After the fighters have moved, `crates/toki-sim/src/hit.rs` turns the live BAC type 0x01 items into world-space spheres, capsules and boxes on the posed bones (`pose.rs`), tests them against the other fighters and lists the results in `BattleWorld::hits` with the BDM version that applies (`Mob::vf74`). One swing hits a target once. The app logs each hit. `toki-cpk bdm` and `toki-cpk hitboxes` inspect the real files.
- **How complete the decomp is:** all 41 functions listed for `Hit` are written, but only 24 match byte for byte (2,785 of 9,384 bytes); the rest are functional equivalents. The function that resolves a contact (0x140149390, about 3.3 KB) is not decompiled. What it does was read from the exe and is ported: who may hit whom, the contact point and the hit direction. (0x14014a0a0, next to it, handles hits on stage objects.)
- **Checked on real files:** every `.bdm` of the characters tried parses, including the older layout 25 characters use, and every damage id their moves name exists. `toki-cpk hitboxes CODE` also plays each attack at a second fighter 1, 2 and 4 m away.
- **Read from the exe or game files:** the layer filter (each `#FMP` stage lists which layers meet: attacks 0x20 / 0x22 meet the other side's bodies, attacks and projectiles; layers 0x2a to 0x33 meet only projectiles), the bone names of all 35 body slots, the default body spheres (pelvis 0.5 m, head 0.2 m, head wins), the box angles, and the 105 degree limit for hits from behind.
- **For the damage formula:** the base damage is in the hitbox item (BAC type 0x01: `+0x0C`, or `+0x0E` when guarded). The chosen `#BDM` version only adds its own amount (`+0x04`) to that (`Mob::vf70`). The log and `toki-cpk bdm` show the added part alone.
- **Stand-ins and gaps:**
  - **Fighters pass through each other.** Many attacks lunge 1 to 3 m, so up close the attacker slides through the target before the hitbox starts and misses. In Goku's file 22 of 55 attacks hit from 1 m and 30 from 2 m.
  - Shapes are intersected directly instead of through Havok. A body is the collision capsule plus the two default spheres; the game uses its physics body's shapes, and other spheres or scales for some characters (`Mob::vf16`).
  - Two attacks meeting (layers 0x20 and 0x22) is not reported yet.
  - Hitboxes on slot 0 skip the game's extra turn around the pelvis, because the sim does not tilt fighters.
  - The pose snaps to the new clip: no cross-fade, face layers or helper-bone solvers. Per-character hitbox scale (0x14085c850) is not applied.
  - Skill BDMs are not loaded, so skill hitboxes do nothing. As in the game, an item whose BDM file is missing also stops the items after it.
  - Sensor items, items that need a grabbed victim, and invincibility (BAC type 0x03) are not run.
- **Needs reimplementation & accuracy check:**
  - Hit confirmation, multi-hit intervals, priority/clashes, and Dokabaki / throw-tech resolution.
  - Guard, Just Guard, Guard Break, and Super Armor checks.
  - Damage formulas, combo scaling, knockback vectors, hitstun / blockstun / blowdown durations, hitstop freeze frames, and Ki/Stamina awards on hit or guard.

### 1.5 Shot / Projectiles & Skills (`XG::Game::Battle::Shot::*`, `#BSA`)
- **Current placeholder:** None.
- **Needs reimplementation & accuracy check:**
  - `#BSA` (Battle Skill Action) binary parser for basic ki blasts, charged ki blasts, supers, and ultimates.
  - `Shot::Manager`, `Shot::Runtime`, and `Shot::Actor` lifecycle: spawning from bone sockets, homing/steering curves, beam growth & persistence, multi-hit volumes, AoE detonations, stage-collision termination, and projectile-vs-projectile clashes/deflection.

### 1.6 Battle Flow & AI
- **Current placeholder:** `BattleWorld::init_positions` reproduces `DemoBegining::InitPositions` marker placement (`VS_INIT_POS_A/B_*`), but skips the rest of the intro sequence (`DemoBegining::UpdateMain`, intro motions, Ready/Go) and leaves P2 completely idle.
- **Needs reimplementation & accuracy check:**
  - `DemoBegining` / `DemoLoading` / `DemoResult` battle state flow.
  - AI controller parsing `.bai` / `.amk` / skill selection for CPU opponents.

### 1.7 Lock-on & Targeting (`XG::Game::Battle::MobTarget`)
- **Current state:** a stand-in. `BattleWorld::lock_on_target` is the only lock-on, and it belongs to the fighter at `player_index` (player 1). Its button lets go of the target or takes the first opponent (`update_lock_on`). The other fighter locks back on to player 1 (`lock_target_of`), so player 2's lock-on button does nothing online, and player 2 loses the target whenever player 1 lets go.
- **In the game:** every `Mob` has its own `MobTarget` (`Mob +0x1fd0`, 0x230 bytes). The decomp has all of its functions written (`src/DBXV2/Game/Battle/MobTarget.cpp` and `MobTargetList.cpp`), though not all match exactly yet; class and member names are guesses.
  - `UpdateButton`: the lock-on button toggles the lock.
  - `Collect`: lists what can be aimed at: in range, and with nothing of the stage between the two fighters (a ray from body point 2 to body point 2, probably the heads, against the layers that stop the camera; `sub_1401441f0` with 0x16). This is why a fighter behind cover cannot be locked on to.
  - `Select`: takes the nearest of them, preferring enemies that are both within 10 m and on the screen, then near ones, then ones on the screen, then any. Downed allies can come first (within 15 m).
  - An attack without a target (BAC 300 to 409, or 435) locks on by itself, but only to an enemy within 10 m and on the screen (`Search`).
  - `SelectByStick`: changes to the target the stick points at.
  - `CheckLost`: drops a target that can no longer be kept, such as one that has been out of range for more than a second (60 frames). Nothing found in it drops a target that goes behind cover.
  - Targets are enemies, allies, stage markers (gates), quest objects and points, and single parts of a giant.
- **To port:** first a target per fighter, each with their own button; that is enough for a 1v1. The search itself matters once there are more than two fighters.
- **Rollback:** the cover check is safe. It needs only positions, poses and the stage, which both machines have. The sim has to get the stage's camera-stopping triangles (`layer::stops_camera`), which only the camera has now, and once stages can be destroyed (3F), what is destroyed has to be sim state.
- **The screen check is not.** `IsOnScreen` reads the player's camera and window size, which differ per machine and are not in `PlayerInput` (only the yaw is). In a 1v1 it decides only the automatic lock of an attack, since the button takes the one opponent either way. Fix: each machine tests its own screen and sends the answer in one of the 12 unused bits of `PlayerInput::buttons`; the sim reads the bit and never the camera. `SelectByStick` works on screen positions too; with more than two fighters, the machine should send the chosen target instead.
- **On hold** since Dec 22, 2026 (Jerry's call).

---

## 2. Camera System (`crates/toki-sim/src/default_camera.rs`) — Partial

- **Ported:** `DefaultCamera` follows the decomp's `CameraDefault` and `CameraBase::vf02`/`vf30`-`vf34`: the near and far view sets blended by distance and height, the angle kept to the target line (with the swing-out while attacking and the mirroring when fighters pass each other), pitch limits, lock-on and release, stick and mouse look without a target, walls (side switch, sliding along them), ground and hover sway. It is local to each machine; only its yaw reaches the sim, in `PlayerInput`. `Tab` goes on to the shared-screen camera and the debug flycam (`BattleCamera`).
- **Shared screen:** `LocalCamera` (`crates/toki-sim/src/default_camera/local.rs`) ports `CameraLocal`, which the game uses instead of `CameraDefault` when two local players share one screen (battle `+0xa8`, `0x14015b5eb`), and in one more mode (`+0xac`) that looks like watching a match. It takes no input, ignores the lock-on, turns to a free angle at walls and can look from the target's side during a throw. The engine has no local two-player mode yet, so it is only a view on `Tab`; that mode should select it with `CameraSystem::set_camera`. Not ported: the change of side when only one fighter is in a hit reaction (the sim has no such states) and the giant records.
- **Changing cameras:** `CameraSystem` (`crates/toki-sim/src/camera_system.rs`) ports the part of the decomp's `CameraSystem` for these two cameras: only the one in use is updated, the view blends over in 15 frames (16.16 fixed point, direction and distance apart as in `EmCamera::Interpolate`), and the stick does nothing meanwhile. It also has the game's ten steps for the camera speed and the axis inversion (`controls.cfg`); which step the game starts with is not known. Missing: the extra views of `AddViews`.
- **Cameras of moves:** BAC type 0x0a items start and stop them (`StartEvent`, `Play`; `0x1400f7d50`). `CameraSystem` reads them from the fighters' actions after each sim step, so nothing of this is in the sim's state. Only the player's own items count, except those with flag 1.
  - Kinds 3 and 4 play a recorded camera from `CMN.cam.ean` or `<CODE>.cam.ean` (`MotionCamera` in `camera_motion.rs`, from `CameraMotion`), relative to a bone and with roll and FOV. It ends with the action or its item, and kind 4 also at walls; the view then blends back.
  - Shakes (0-2, 14, 15, 21-23) and timed views (6-8, 10, 12, 13, 17-19) are in `camera_effects.rs`, from `CameraBase::vf37`-`vf56`, as are the nine tracks that move, turn and zoom any camera (`UpdateTracks`).
  - Hits start the shake or view of their `.bdm` entry (`+0x68` kind, `+0x6a` frames) for both sides, as `Mob::vf75` does.
  - While `CameraLocal` is in use none of these run, as in the game.
- **From the game's files** (`crates/toki-formats/src/camera.rs`): framing comes from `data/system/camera.cam` (0x194-byte records, looked up by `0x14085c620`). `parameter_spec_char.psc` gives each costume its record ids (`+0x08` usual, `+0x0C` against size class 5, `+0x10` against transformed giants, `+0x14` against size class 6), record 999 is the camera without a target, and `char_model_spec.cms` `+0x10` is the size class. The camera follows a point 1.2 times the `.bcs` header's `+0x34` above the feet (2.2 times for a giant target). `CameraParams::STAND_IN` is only used when these files cannot be read.
- **Read from the exe:** the camera keeps 0.2 from walls (0.4 on `BFsei`; `GetWallDistance` `0x140098e10`), and is stopped by the map's `Camera` layers: ground, walls, objects and camera-only walls, but not the fighters' invisible walls. `SnapRates` (`0x140098560`) sets both follow rates to 1 for good. Every battle stage's map asks for a 45 degree FOV without a target.
- **Stand-ins:**
  - A combo ends 60 frames after its last hit (some items need 10 hits), and view 6 follows whoever was hit for as long as it lasts: the sim has no hit reactions yet.
  - The game's camera rays are thin sphere casts. A timed view that ends in a jump back does so one frame later.
  - The followed point ignores the pelvis bone, which the game uses when it is higher (some flips and throws).
  - The mouse's pitch factor is the yaw's 0.005; the decomp has 0.05, and the unit of the game's mouse movement is not known.
  - After a reset the camera starts at half the angle limit, to one side of the target line.
  - The lock-on button takes the first opponent (1.7).
- **Not ported:** kind 5 (skill cameras, with 2B), kinds 9, 11, 16, 20 and 24-31, flags 0x100 and 0x1000, the recorded cameras' adjustments for unusual body sizes, camera scenes (`CameraScene`), records 1000 and 1001 and the `+0x10` one for giant transformations, other look-at objects, `IsAnyCommandKind7`, hiding fighters near the camera (`HideNearMobs`), fog and shadows below the ground.
- **Other cameras:** Ssp attacks (`CameraSsp`), one set of cameras per screen (`CameraManager`), events (`CameraEvent`) and scouter (`CameraScouter`).

---

## 3. Rendering & Shaders (`crates/toki-render`)

### 3.1 Character & Stage Shaders — Game shaders at runtime, engine shader as fallback
- **The game's own shaders.** When the user's `data.cpk` holds `adam_shader/*.emz`, the loader reads them in place and each character and stage material runs its `.emm` technique (`TOON_UNIF_STAIN3_DFD`, `AGE_TOON_UNIF_HAIR_DFD`, `TOON_UNIF_EYE_MUT2_DFD`, ...): the Direct3D 11 bytecode is translated to WGSL on first use (`toki_formats::dxbc::wgsl`) and validated with naga. Nothing from the game ships with the engine. Set `TOKI_GAME_SHADERS=0` to use the engine shader instead. On the reference install 2302/2313 shaders and 3012/3024 technique pairs translate and validate (`toki-shaders`); the failures are GPU-particle shaders (structured buffers), compute shaders and one shader with an immediate constant buffer.
- **Translations are cached** (`toki_formats::wgsl_cache`), keyed by a hash of the bytecode and translation options, and dropped when `TRANSLATOR_VERSION` changes (raise it with any change to the generated WGSL). Native: `toki-toki-engine/shaders.wgslcache` in the user's cache folder (`TOKI_SHADER_CACHE` names another file; empty turns it off). Web: one IndexedDB record. First-use translation still runs on the main thread.
- **Lighting** comes from the stage's `.spm` (`toki_formats::spm`, `toki-render/src/lighting.rs`): fighter light, ambient and rim, stage light and ambient, fog, shadow settings. The fighters' light direction is stored in view space and turned by the inverse of the camera's view matrix every frame (`Scene::UpdateLightMatrix`), so fighters are lit from the camera's side whichever way they face. The light vector and eye position are given to the shaders in object space.
- **Constants** are filled by reflected variable name in `crates/toki-render/src/game_shader.rs`, from the decomp: matrices and a bone palette resized to the whole skeleton (`EmModel`), `.emm` `MatCol*` / `MatScale*` / `MatOffset*` over the driver defaults, the DynToon light (`DynToonLightInterface::ApplyShaderConstants`, `DynToonLightSourceBasic` defaults), colour customisation off (`DynToonRenderingUnitEmtc::SetShaderParameter`), fade defaults (`EmShaderContext`).
- **Still defaults / unknown:**
  - Texture slots: `t0`-`t3` are the submesh's own textures in order, with their address modes and tiling (`EmMeshGroup::SetTexture`); `t1` is the DATA map, and `t2` of the hair shaders a mask that scales light, rim and specular. `t4` is the DYT, and `t14` (sampled with the same layout) is bound to the DYT too. `t15` is the stage's environment toon texture (`SceneEnvToonManager`: `data/lighting/environment/<CODE>.emb`, else `cmn.emb`).
  - Constants with no producer found yet keep their stored default or zero: `g_vColor4_PS` and `g_vParam8-10_PS` (chara sub-buffer draws), `g_vParam11-13_PS` (figure draws; `Param11.w` is set to 1 to avoid a divide by zero), `g_vColor12_PS` (glare colour; the glare MRT output is dropped).
  - `g_vUserFlag0_VS` is given the camera position, inferred from how the toon shaders use it; its producer is not found.
  - `.spm` fields with no known consumer: height fog, glare and depth of field. Only the first `.spm` entry is used. DynToon point lights (effects) and DYT blending / `DynToonCustomColor` palettes.
  - The game renders in gamma space: textures are read without sRGB decoding, the scene image holds gamma-space colour, and the post pass (3.4) decodes it for an sRGB swapchain. Outlines are the DATA ink lines only (no separate edge pass yet).
- **Engine shader (`shaders/chara.wgsl`)**, used when a technique is missing or cannot be translated: decomp-backed inputs (DYT 8×4 layout, key light, rim light, `MatDif/MatSpc/SpcCoeff/SpcPower/RimCoeff/RimPower`) with an approximated combine.
- Bone palette: `MAX_BONES = 192` in a uniform buffer for both paths; verify whether any giant boss / merged costume exceeds 192 bones.

### 3.2 Stage Renderer (`crates/toki-render/src/stage.rs`, `stage.wgsl`) — Partial
- **Current state:** Above-ground stage materials run the game's own techniques with `.spm` light, ambient and fog, normal maps, the stage's environment cubemap, per-slot address modes and tiling, and the material state from `Eva::EmMaterial::BeginContext` (`AlphaBlend*`, `BackFace` / `TwoSidedRender`, `ZTestMask`, `ZWriteMask`, `AlphaTest`). The `U2_*` and `T1_*` techniques have no N·L term: light is baked into lightmaps and vertex colours.
- **Engine shader (`stage.wgsl`)** draws techniques that cannot run:
  - Instanced grass and props (`GI_*`, input `INSTDATA`) need instance data the loader does not build.
  - Skinned stage parts (`T1_C_W4_S_MTN`, `T1_C_L_SM_W`) need bone weights in the stage vertex and stage animation.
- **Needs reimplementation & accuracy check (`render_pass_x64/Game/Common/*`):**
  - Post-processing beyond colour correction (3.4): glare/bloom, depth of field, radial blur.
  - Per-texture filter and mip LOD bias; all textures use trilinear with 8x anisotropy.
  - Draws whose bounds are out of view are skipped, for the camera, the shadow map and the reflection alike; the reflection images are only made when something in view reads them. The game's own visibility rules are not traced. `toki-snap --profile N` times each part of a frame, and `--no-culling` turns this off to compare.
  - Draw order within the blended layers is by distance to the draw's centre, not the game's order.

- **Floor reflections and water (`crates/toki-render/src/reflection.rs`, `scene_depth.rs`) — Partial.** The stage's mirror scenery is drawn from a flipped camera into its own image, which the game's `Plane_Reflect_*`, `Step_Reflect_*`, `U2_MUV_L_S_Reflect` and `Plane_Water_*` shaders read at slot 8.
  - From the game: map objects named `REF*` are drawn only into the reflection, and only when the map has `WATER*` objects (`DBXV2.exe` `0x140268640`, `0x1402680c0`). The view is flipped across `y = 0` with fog off (`render_pass_x64` `0x180033850`).
  - Water also reads the depth of the solid scene (`SamplerAlphaDepth`), to fade out at the shore. `g_vParam0` / `g_vParam1` are worked out from the shader's own maths; the code that sets them is not traced.
  - Not covered: the refraction image (`SamplerProjectionMap`, canvas `PlaneRefract`). Water reads only its alpha, and an empty image leaves the colour alone.
  - The buildings and props on screen are added to that image by a screen-space step (`screen_reflection.rs`), after `SSReflectionScreen` and `CarrotBlur` (`render_pass_x64` `0x180027fe0`). What is off screen or hidden is not mirrored. Measured in a video of the Hyperbolic Time Chamber, not traced: half strength, no fighters, no distant backdrop (cut at 200 units here).
  - Not traced: the game's reflection image size and clear colour (1920x1080 and black here), whether water casts shadows (it does not here), and where water is drawn among the other blended layers.
  - Checked on `BFsei` against a video of the camera orbiting the fighter with the unmodded game: the open floor is within about 8 of 255 of the video at the same screen heights, and the mirrored roof and dome are within 2 to 5 from a matching camera position. The water stages (`BFlnd`, `BFnmc` and `BFund`) were only looked at.
- **Shadows (`crates/toki-render/src/shadow.rs`, `shadow.wgsl`) — Partial.** Fighters and solid stage geometry are drawn from the stage light into one 2048x2048 depth map (the game's default quality), which the game's own shaders read.
  - From the game: `.spm` colour (0x2a0), distance (0x170), fade start (0x178), bias (0xec) and filter width (0xe8), the shader constants, the extra bias for a close camera, and alpha-tested casters at 0x80. As in the game, the toon techniques seen so far do not read the map, so fighters cast shadows but receive none.
  - Approximated: the map is fitted with the published light space perspective method. `XG::MapShadow` (`DBXV2.exe` `0x14033f560`, `0x140340030`) uses the same method with extra tuning terms, so texel sizes differ a little. A slope-scaled bias is the engine's own, against striping on stages with a tiny `.spm` bias.
  - Not covered: the scene-box fit of `CommonSceneShadow` (`.spm` 0x16c, 0x368-0x380, for stages that set a scene box); blended materials cast nothing here, while the game's rule for them is not traced; draws on the engine's fallback shaders do not receive shadows.
  - Checked on `BFcel` against the reference videos: shadowed arena floor has about the same brightness (132 to 155 of 255), and against a video of the camera orbiting the fighter with the unmodded game: the lit floor brightens and darkens over the same range with the view direction (199 to 234 here, 201 to 239 in the game) and shadowed floor sits at 0.65 to 0.75 of it in both. The earlier videos were recorded with a mod that changes character models, so use the orbit videos for fighters.

### 3.3 VFX & Particles — Not Implemented
- No parser or renderer yet for `.eepk`, `.emp`, `.etr`, `.ecf` (auras, ki blasts, hit sparks, speed lines, dust, destruction debris; `MassPtcl`).

### 3.4 Post-processing (`crates/toki-render/src/post.rs`, `post.wgsl`) — Partial
- **Ported:** the scene is drawn into an offscreen gamma-space image (so blending is in gamma space, like the game's), then a fullscreen pass applies the stage's colour matrix from its `.spm` (0x11c-0x15c): saturation, scale, contrast, offset, colour temperature and tint, in the order of `sub_1800706d0` in `render_pass_x64.dll`.
- **Tone curve:** the game asks YEBIS for "premapped" extended Reinhard with exposure 1 and white point 32. Premapped means the curve is undone and redone around glare and depth of field, so at exposure 1 it changes nothing and is not drawn. Porting glare or depth of field needs it.
- **Checked** against the reference videos, which are on the Cell Games Arena (`BFcel`), with similar views but not the same camera: the lit arena floor and the 75th to 98th percentiles of each channel are within about 7 of 255.
- **Missing:** glare/bloom (`.spm` 0x17c), depth of field (0x160), radial blur, output dithering, and the colour filter that events can set (`PostFxColorFilterState_Yebis`; off by default). The hue shift (0x118) is 0 in every stage and is not read.

---

## 4. Character Assets, Animation & Physics (`crates/toki-formats`)

### 4.1 Animation (`crates/toki-formats/src/{ean,esk}.rs`) — Partial
- **Current state:** Full `#EAN` bank parser (`Ean::parse`, all clips & frame/value formats `u8`/`u16`/`u32` and `u8`/`f16`/`f32`, `Translate`/`Rotate`/`Scale`/`Euler`), `AnimationSequencer` (looping/clamping, `EskMirror` mirroring, root-motion queries), `AnimationPose` blending (`Lerp`/`Overwrite`/`Add`), `AnimLayerBlender` cross-fading, `SkeletonAnimator::Visit` direct channel replacement, `ESK_SOLVER_MERGE` twist solvers, and `EmMotion` curve evaluators (`Constant`/`Linear`/`Hermite`) are implemented and verified against `xgcore/Eva` and `GOK.ean`/`CMN.ean`.
- **Still needed:**
  - Wire `CMN.ean` shared clips and character/skill `.ean` banks into `MobBody` / `MobAction` playback (currently `CharaGpu` loops clip `[0]`).
  - `#EMA` binary container parser for camera/light/object animations (`EmMotion::Create`), IK solvers (`ESK_SOLVER_IK`), and facial/lip-sync animations (`.fce.ean`, `.fce.lip.ean`).

### 4.2 Character Costume Assembly (`crates/toki-formats/src/{bcs,chara}.rs`) — Partial
- **Ported:** `<CODE>.bcs` part sets decide each costume's meshes, materials, texture banks and toon ramps, including parts reused from other costumes or characters, the DYT entry, slots and `hide_*` meshes that other parts hide, and physics parts (belts, skirts, capes, hair) that share their parent's ramp. The rules come from the loaders in `DBXV2.exe` (`0x14029c130`, `0x14029aef0`, `0x140288930`, `0x140289ae0`).
- **Parsed but not applied:**
  - Colour selectors (`PartColors`): needs the shader's colour-customize constants. Avatar (`HUM`, `FRI`, ...) and some NPC parts render grey or white without them.
  - Bodies (bone scales), which avatars pick by body type.
- **Not implemented:**
  - Accessory part sets (physics parts with flag `0x4`), and the per-part exceptions to material hiding (part `+0x52`), which only avatars use.
  - Scouter overlays (part flags `0x8`-`0x40`, `0x200`): the scouters ship without a toon ramp and render with the white fallback.
  - Whether hiding a slot also hides its physics parts is unverified; they stay visible.

### 4.3 Secondary Physics (`.scd`, `.fpf`) — Not Implemented
- `SCD_*` bones (hair strands, Goku's obi, Vegeta's armor skirt, capes) are merged into the skeleton at their rest transforms (`compute_scd_bind_offset`) but do not simulate dynamic cloth/hair physics from `.scd` files yet. What is known about them: [SECONDARY_PHYSICS.md](SECONDARY_PHYSICS.md).
- `.fpf` (`FpfFile`, `FpfOperator`) is not parsed yet. It holds whole-body poses and eye values, not physics.

---

## 5. Stage Collision & Destruction (`crates/toki-formats/src/{collision,havok}.rs`, `crates/toki-sim/src/{stage_mesh,terrain}.rs`) — Collision done, destruction missing

- **Current state:** The `#FMP` collision section (collider trees, layers, Havok tagfile shapes, primitives) is read into world-space triangles. Fighters are capsules of the size in their `.bcs` (header `+0x3C` height, `+0x40` radius), pushed out of walls and ceilings, with the game's floor ray (mid-body to 200 m below the feet), 0.2 m ground contact and 60° slope limit. Solid means the layers the game's `CheckBg` filter hits. Every battle stage was checked by pushing a body in 32 directions on foot, level, up and down: none gets out (`toki-cpk collision [CODE]...`).
- **Stand-ins:**
  - The push-out is our own (deepest contact first), not Havok's character proxy. Walking up steps, corners and slopes may feel slightly different.
  - Fighters do not collide with each other, and the per-character size scales are not applied.
  - Walking off a ledge leaves the fighter in the air; the game's own ledge handling is not decompiled.
  - Split-screen and raid walls (`LOCALBATTLE`, `GBBBATTLE`, `ORERAID`) are always off, and so are quest objects (`GATE_*`, `GBBGATE_*`, `QUEST_DB_COLLECT`, `hRISAN_Worm_Hole_*`), which are not drawn either. Water surfaces and event triggers are ignored.
  - Debris templates (`FragmentsF*`) are not drawn until destruction exists; see below. They have no solid collision here.
  - The lobby maps `BFlbn` and `BFlby` have no versus spawn markers, so fighters start outside their walls.
  - Stages without collision data, and the training arena, still use the 1 m `Heightfield` and the arena cylinder. Maps older than `#FMP` version `0x20900` (a few `_EVE` and lobby maps) are not read.
- **Needs reimplementation:**
  - Stage destruction (`NeStageBreak`): health/impact triggers on destructible `#FMP` objects, swapping intact entity `1` (`*s.nsk`) → fractured entity `0` (`*hNN.nsk`), piece physics, and `.ema` break animations.
  - Debris chunks: 28 stages stack small rock models named `FragmentsF00`–`F05_<soil|grass|conc|rock|ice>NN` at the map's origin. They are templates to copy, not scenery, so `is_debris_template` (`fmp.rs`) skips them. When destruction is built, load them as templates instead:
    - The `#FMP` group table (header `+0x28` count, `+0x2C` offset; 12-byte entries of name, object count, offset of `i16` object indexes) sorts them into groups `Fragments_0`–`Fragments_16`. The number is probably the floor's surface type.
    - At stage load the exe collects the groups (`0x1402775e0`). To spawn, it picks random members of one group and throws copies out as Havok bodies (`0x140275b10`, `0x140274e80`, class `FieldFragment`), then removes them later (`0x140277850`). Fighters hitting the ground use it too (`MobShareStateBound::SpawnGroundImpact`, `0x1401249f0`), so it is not only for breaking objects.
    - Breakable floor tiles, such as the Cell Games Arena's 36 `hn41_tile*`, are separate and carry their own fractured model (entity `0`).
    - Not traced: how the game hides the originals, and the spawn counts and speeds.

---

## 6. Audio, HUD & App Shell (`crates/toki-app`, `web/`)

- **Loading Screen:** Procedural fullscreen WebGPU spinner (`crates/toki-render/src/loading.rs`, `shaders/loading.wgsl`) plus a browser file-picker card (`web/index.html`) shown while awaiting CPK assets. Needs replacement with real loading UI / `DemoLoading` flow once UI asset parsing (`.iggy` / `.emb` portraits & tips) is implemented.
- **Audio:** Not started (CRIWARE `.acb` / `.awb` / HCA decoding for SFX, voices, and BGM).
- **Battle HUD (`HudCockpit`):** Not started (HP/Ki/Stamina gauges, character portraits, lock-on target indicator, skill palette, combo/damage counter, timer, Ready/Go).
- **Web & Native UX:** Loads a hardcoded matchup (`GOK_000` vs `VGT_000`) with a minimal dev HUD. The stage can be picked from a plain dropdown (web) or stepped through with PageUp/PageDown (desktop); it starts on the Cell Games Arena (`BFcel`). Stage names are a table in `toki-formats/src/stage_list.rs`, because the game's name files are not in `data.cpk`. A real stage select screen, character/costume selection and an input remapping screen are not implemented yet.

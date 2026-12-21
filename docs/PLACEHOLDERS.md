# Placeholders & Accuracy Audit

> **Current state:** `toki-toki-engine` is presently a cross-platform (Native + WebGPU/WASM) stage and character model viewer reading assets in place from `orig/data.cpk`. Nearly all gameplay, rendering, physics, and audio subsystems are placeholders that need full reimplementation and accuracy verification against Dragon Ball Xenoverse 2 (referencing [`dbxv2_slop_decomp`](https://github.com/JerryWester/dbxv2_slop_decomp)).

## Subsystem Overview

| Subsystem | Current State | Engine Location | XV2 Decomp Reference |
| --- | --- | --- | --- |
| CPK / `@UTF` / CRILAYLA | Working (in-place random access) | `crates/toki-formats/src/{cpk,utf,crilayla}.rs` | CRIWARE filesystem |
| Stage Layout (`#FMP`) | Partial (objects + spawn markers) | `crates/toki-formats/src/fmp.rs` | `XG::MapFile`, `SceneCtrlStage` |
| Meshes / Skeletons / Textures | Partial (`#EMD`, `#ESK`, `#EMB`, `#EMM`, DDS) | `crates/toki-formats/src/{emd,esk,emb,dds}.rs` | `xgcore/Eva/*` |
| Character Assembly | Placeholder (filename globbing; no `.bcs`) | `crates/toki-formats/src/chara.rs` | `CharacterFileTable`, `.bcs` |
| Animation (`#EAN` / `#EMA`) | Partial (full `#EAN` bank, `AnimationSequencer`, `Lerp`/`Overwrite`/`Add`, mirror, merge solvers; no `#EMA` file parser yet) | `crates/toki-formats/src/{ean,esk}.rs` | `xgcore/Eva/{Animation,Skeleton,SkeletonMotioner,EmMotion}` |
| **Combat: Mobs** | **Placeholder** (`Fighter` struct) | `crates/toki-sim/src/fighter.rs` | `XG::Game::Battle::Mob`, `MobStatsB0`, `MobShareState*` |
| **Combat: Mob Actions** | **Partly ported** (timeline, slot resolution, trigger windows, cancel windows, time scale, movement; hitboxes/effects/camera/sound pending) | `crates/toki-formats/src/bac.rs`, `crates/toki-sim/src/mob_action.rs` | `XG::Game::Battle::MobAction` |
| **Combat: Command** | **Ported** (input ring, edge/hold/flick tracking, BCM tree evaluation; Mob-side checks stubbed; timing windows read from DBXV2.exe) | `crates/toki-sim/src/command.rs`, `crates/toki-sim/src/pad.rs`, `crates/toki-app/src/controls.rs` | `XG::Game::Battle::Command` |
| **Combat: Hit** | **Not implemented** (no `#BDM` / hitboxes) | — | `XG::Game::Battle::Hit` |
| **Combat: Shot** | **Not implemented** (no `#BSA` / projectiles) | — | `XG::Game::Battle::Shot::{Manager,Runtime,Actor}` |
| **Camera System** | **Placeholder** (free-moving flycam for map/model inspection) | `crates/toki-sim/src/camera.rs` | `CameraBase`, `CameraDefault`, `CameraLocal`, `CameraEvent` |
| **Toon Shader** | **Game shaders at runtime** (the game's own `TOON_UNIF_*` shaders, translated from `data.cpk` to WGSL at load; constants filled from decomp-recovered producers; scene light textures and `.spm` lighting still defaults). Hand-written `chara.wgsl` remains the fallback | `crates/toki-formats/src/dxbc/wgsl.rs`, `crates/toki-render/src/game_shader.rs`, `crates/toki-render/src/shaders/chara.wgsl` | `render_pass_x64/DynToon/*`, `xgcore/Eva/EmShaderDriverParam.cpp` |
| Stage Shader & Reflections | Placeholder (mirrored pass + mist veil, no `.spm`) | `crates/toki-render/src/{stage.rs,shaders/stage.wgsl}` | `render_pass_x64/Game/Common/*` |
| **Loading Screen** | **Placeholder** (procedural fullscreen WebGPU spinner) | `crates/toki-render/src/{loading.rs,shaders/loading.wgsl}`, `web/` | `XG::Game::Battle::DemoLoading` |
| Stage Collision & Destruction | Placeholder (1m heightfield, static cylinder) | `crates/toki-sim/src/terrain.rs` | `#FMP` collision section, `NeStageBreak` |
| Cloth / Hair / Face Physics | Not implemented (rigid rest pose) | — | `.scd`, `FpfFile` / `FpfOperator` |
| VFX / Particles / Audio / HUD | Not implemented | — | `MassPtcl`, `HudCockpit`, CRIWARE ADX2 |
| Online Netcode (rollback) | Groundwork only (deterministic sim rules, snapshot/checksum, `SyncTest`, native-vs-wasm CI trace; no networking) | `crates/toki-sim/src/{rollback,checksum,input,math,rng}.rs`, `docs/DETERMINISM.md` | Original is host-authoritative (`CPacketMobState*`); rollback is a deliberate departure |

---

## 1. Combat System (`crates/toki-sim`) — Entirely Placeholder

The current simulation (`BattleWorld`, `Fighter`, `InputState`) is a minimal movement sandbox with arbitrary speeds and stamina drain rates. None of Xenoverse 2's actual battle mechanics are implemented yet. Every subsystem below should be reimplemented as close to the original engine as possible:

### 1.1 Mobs (`XG::Game::Battle::Mob`)
- **Current placeholder:** `Fighter` in `crates/toki-sim/src/fighter.rs` holds flat `health`, `ki`, `stamina`, `position`, `velocity`, `facing`, and a 4-variant `FighterAction` enum (`Idle`, `Moving`, `BoostDash`, `Guard`).
- **Needs reimplementation & accuracy check:**
  - Slot & team architecture (`Core::MainSystem` up to 14 battle slots, teams, lock-on target resolution, ally/enemy queries).
  - Stat calculations and resource rules (`MobStatsB0`: HP, Ki, Stamina, stamina-break state & recovery rates, passive/active Ki gain, Super Soul / buff modifiers).
  - Shared state machine (`MobStateShareBase` and `MobShareState*`: `BoostDash`, `Step`, `Guard`, `JustGuard`, `GuardBreak`, `Damage`, `DamageAir`, `DamageGuard`, `BlowDown`, `Down`, `Fall`, `Rise`, `Wakeup`, `Skill`, `Fw`).
  - Grounded vs. airborne movement physics (flight acceleration, inertia, step-dash, burst dash, ascend/descend curves, vertical/horizontal lock-on tracking).
  - Transformations / Awoken skills (part-set swaps, stat multipliers, aura/hair changes, drain rules).

### 1.2 Mob Actions (`XG::Game::Battle::MobAction`, `#BAC`)
- **Current state:** `#BAC` binary parser (`crates/toki-formats/src/bac.rs`) decodes `CMN.bac`, `<CODE>_PLAYER.bac`, and skill `.bac` files (`BacType00Animation` through `BacType1EMobParam`). `crates/toki-sim/src/mob_action.rs` ports `MobAction`'s timeline: `StartAction` / `ResolveBacFile` over the 15 BAC slots (`InitBacSlotTable` bases 0/1000/1100/1500..2400), the 16.16 frame cursor, `CheckBacEntryCondition`'s window test (`sub_1400bdc10`, read from the exe), `vf12` cancel windows feeding `Command`, type 0x04 time scale and type 0x02 movement. Each fighter loads `<CODE>_PLAYER.bac` and `CMN.bac`; a committed command starts its BAC entry and the fighter returns to neutral when it ends.
- **Stand-ins and gaps:**
  - The frame advances by the tick (the game reads it back from the animation sequencer); animations with `frame_end = -1` use their item duration instead of the EAN clip length; every animation item counts as the main layer (`MobBody::IsMainAnimLayer` is not decompiled).
  - Movement applies `vel + accel * t` in character space; the real `sub_1400d2470` is not decompiled.
  - Base-BCM BAC ids are offset by the character slot base (1000); the `Mob` code that does this is not decompiled.
  - Item condition flags (`m_flagsB0`, throw partner, camera focus) pass unconditionally.
  - Not run yet: hitboxes (needs `Hit` / `#BDM`), invulnerability, tracking, charge, effects, projectiles, camera, sound, part invisibility, status flags, type 0x0f functions, throws, physics, homing, eye movement, and the `Mob` state machine that decides what happens when an action ends.

### 1.3 Command & Input Routing (`XG::Game::Battle::Command`, `#BCM`)
- **Current state:** `crates/toki-sim/src/command.rs` ports `Command` from the decomp function by function: the 64-frame `CommandInputFrame` ring, `vf02`/`vf03`/`vf04` sampling (camera- and character-relative directions, flicks, hitstop-extended buffering), the `vf05`..`vf30` button queries, hold loops (`vf32`..`vf34`), `vf37` cancel categories, and `EvaluateBcm` / `SearchBcmBranch` / `CanExecuteBcmEntry` / `CommitRingResult`. Each fighter loads `<CODE>_PLAYER.bcm` from `data.cpk`. Keyboard and gamepad map to `PlayerInput` in `crates/toki-app/src/controls.rs` (`Tab` switches the keyboard between the free camera and player 1).
- **Remaining gaps:**
  - Everything `Command` asks its `Mob` (`CommandMob` trait: flags, `MobAction` cancel windows, `CheckBcmMobCond`/`CheckBcmResources`/`CheckBcmBacEntry`, skill locks) is stubbed. Cancel windows come from the ported `MobAction`.
  - Timing globals `g_141581800..g_141581814` (6, 6, 24, 6, 12, 3 frames) and the skill BAC bases `g_14157f99c` (1500 + 100 per slot) were read from DBXV2.exe 1.27.00 (static initializers and battle setup). `PatchBcmSkillOffsets` (0x140195db0) is not decompiled.
  - No skill BCMs are loaded yet (only the base `_PLAYER.bcm`); pad remapping (`kPadBlockTable`), D-pad mash inputs and the system-UI blanking are not ported. Linux desktop builds have no gamepad support.
  - The pad layer (`crates/toki-sim/src/pad.rs`) models the game's `CommandPadButton` slots as data: LT tap = step, LT hold = boost dash, LT with RT = ultimate menu. The `CommandPadButton` subclasses are not decompiled, so the 12-frame boost threshold and whether a held LT also steps first are unconfirmed. Keyboard keys are placeholders, not XV2's PC defaults. See `docs/CONTROLS.md`.
  - Not in the game: the optional stamina-break assists (`FlickAssist::Lenient`, one-button stamina break).

### 1.4 Hit Detection & Damage (`XG::Game::Battle::Hit`, `#BDM`)
- **Current placeholder:** None.
- **Needs reimplementation & accuracy check:**
  - `#BDM` (Battle Damage) binary parser (`CMN.bdm`, character/skill `.bdm`).
  - Bone-attached hitbox and hurtbox capsule/sphere queries per tick (`Hit`).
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

---

## 2. Camera System (`crates/toki-sim/src/camera.rs`) — Placeholder

- **Current placeholder:** `BattleCamera` is a free-moving 3D flycam (`WASD`, `Space`/`E`/`C`/`Q`, mouse drag / arrow keys, `Shift`/`Alt` speed, scroll dolly, `R` reset) initialized behind P1 on stage load for inspecting stages and characters.
- **Needs reimplementation & accuracy check (`CameraBase`, `CameraDefault`, `CameraLocal`, `CameraEvent`, `EmCamera`):**
  - Dynamic lock-on framing (distance, pitch, lateral shoulder offset, and FOV scaling based on separation, elevation delta, and combat state such as Boost Dash, knockback, or close-quarters combos).
  - Free-camera vs. lock-on transitions, target-switch smoothing, and camera roll (`EmCamera::m_roll`).
  - Stage collision clamping so the camera never clips behind walls or beneath the ground.
  - `.cam.ean` animation playback (`EmCamera::AssignMotion`) for intros, throws, ultimates, and finishers.
  - Local VS shared camera (`CameraLocal`) and scouter camera (`CameraScouter`).

---

## 3. Rendering & Shaders (`crates/toki-render`)

### 3.1 Character Toon Shader — Game shaders at runtime, engine shader as fallback
- **The game's own shaders.** When the user's `data.cpk` holds `adam_shader/*.emz`, the loader reads them in place and each character material runs its `.emm` technique (`TOON_UNIF_STAIN3_DFD`, `AGE_TOON_UNIF_HAIR_DFD`, `TOON_UNIF_EYE_MUT2_DFD`, ...): the Direct3D 11 bytecode is translated to WGSL on first use (`toki_formats::dxbc::wgsl`) and validated with naga. Nothing from the game ships with the engine. Set `TOKI_GAME_SHADERS=0` to use the engine shader instead. On the reference install 2302/2313 shaders and 3012/3024 technique pairs translate and validate (`toki-shaders`); the failures are GPU-particle shaders (structured buffers), compute shaders and one shader with an immediate constant buffer.
- **Constants** are filled by reflected variable name in `crates/toki-render/src/game_shader.rs`, from the decomp: matrices and a bone palette resized to the whole skeleton (`EmModel`), `.emm` `MatCol*` / `MatScale*` / `MatOffset*` over the driver defaults, the DynToon light (`DynToonLightInterface::ApplyShaderConstants`, `DynToonLightSourceBasic` defaults), colour customisation off (`DynToonRenderingUnitEmtc::SetShaderParameter`), fade defaults (`EmShaderContext`).
- **Still defaults / unknown:**
  - Texture slots: `t1` DATA, `t4` DYT and `t14` (sampled with the same layout; bound to the DYT) are known. `t15` is a two-row lookup indexed by the view-space normal and added to the toon colour, probably a scene light texture; it is bound to black until its producer is found.
  - Constants with no producer found yet keep their stored default or zero: `g_vColor4_PS` and `g_vParam8-10_PS` (chara sub-buffer draws), `g_vParam7_PS` (`DfdAaParam`, off), `g_vParam11-13_PS` (figure draws; `Param11.w` is set to 1 to avoid a divide by zero), `g_vColor12_PS` (glare colour; the glare MRT output is dropped).
  - Stage `.spm` lighting (`LightingInterface`), the DynToon light position (placed along the key light, 1000 units away) and DYT blending / `DynToonCustomColor` palettes.
  - The game renders in gamma space: textures are read without sRGB decoding and the output is decoded before the sRGB swapchain. Outlines are the DATA ink lines only (no separate edge pass yet).
- **Engine shader (`shaders/chara.wgsl`)**, used when a technique is missing or cannot be translated: decomp-backed inputs (DYT 8×4 layout, key light, rim light, `MatDif/MatSpc/SpcCoeff/SpcPower/RimCoeff/RimPower`) with an approximated combine.
- Bone palette: `MAX_BONES = 192` in a uniform buffer for both paths; verify whether any giant boss / merged costume exceeds 192 bones.

### 3.2 Stage Renderer & Shaders (`crates/toki-render/src/stage.rs`, `stage.wgsl`) — Placeholder / Simplified
- **Current placeholder:** Three passes (opaque, alpha-blend, additive) with albedo, linear 2× `U2_MUV` lightmap, vertex color, UV scroll, and an approximated planar reflection (mirrored geometry clipped at `y = -0.02` beneath a translucent `floorCloud` veil).
- **Ported from the decomp (`Eva::EmMaterial::BeginContext`):** the `AlphaTest` reference (`alpha >= AlphaTest/255`; `_PT` shaders without it keep 0.5) and `AlphaBlendType` 2 as subtractive blending (`dst − src·src_alpha`).
- **Needs reimplementation & accuracy check (`render_pass_x64/Game/Common/*`):**
  - Stage lighting equation (still `0.76 + 0.24·N·L`, or `0.90 + 0.14·N·L` with a lightmap). The decomp has the hemisphere ambient producer (`MatAmb`: coefficients `(L+U−2M)/4`, `(U−L)/2`, `(2M+L+U)/4`) but not the shader that consumes it.
  - `ZTestMask` / `ZWriteMask`, `BackFace` / `TwoSidedRender` culling, per-texture filter and mip LOD context parameters.
  - `.spm` (`#SPX`) stage lighting, fog, sun direction, shadow color, glare thresholds, and character light tinting.
  - Tangent-space normal/bump mapping for `U2_MUV_BUMP_*` (preserve `TANGENT` from `#EMD` instead of skipping it in `emd.rs`).
  - Real planar reflection render-to-texture for `WATER` (`Plane_Reflect_BM_S` / `Step_Reflect_BM_S`) with ripple distortion maps (`BFsei02.emb`) and proper Fresnel blending, plus stage reflections of live fighters.
  - Environment cubemap support in `dds.rs` and `stage.wgsl` (`BFseiENV.emb`, `Glass_TransTex`, `T2_ENVMAP`).
  - Per-texture sampler address modes from `EmdTextureDef` (`address_mode_u` / `address_mode_v`: wrap vs. mirror vs. clamp — currently hardcoded to `Repeat`).
  - Real-time shadow mapping (`CommonSceneShadow` / `PB_LISPSM`) and post-processing (`PostFx`: glare/bloom, tone mapping, depth-of-field, radial blur).

### 3.3 VFX & Particles — Not Implemented
- No parser or renderer yet for `.eepk`, `.emp`, `.etr`, `.ecf` (auras, ki blasts, hit sparks, speed lines, dust, destruction debris; `MassPtcl`).

---

## 4. Character Assets, Animation & Physics (`crates/toki-formats`)

### 4.1 Animation (`crates/toki-formats/src/{ean,esk}.rs`) — Partial
- **Current state:** Full `#EAN` bank parser (`Ean::parse`, all clips & frame/value formats `u8`/`u16`/`u32` and `u8`/`f16`/`f32`, `Translate`/`Rotate`/`Scale`/`Euler`), `AnimationSequencer` (looping/clamping, `EskMirror` mirroring, root-motion queries), `AnimationPose` blending (`Lerp`/`Overwrite`/`Add`), `AnimLayerBlender` cross-fading, `SkeletonAnimator::Visit` direct channel replacement, `ESK_SOLVER_MERGE` twist solvers, and `EmMotion` curve evaluators (`Constant`/`Linear`/`Hermite`) are implemented and verified against `xgcore/Eva` and `GOK.ean`/`CMN.ean`.
- **Still needed:**
  - Wire `CMN.ean` shared clips and character/skill `.ean` banks into `MobBody` / `MobAction` playback (currently `CharaGpu` loops clip `[0]`).
  - `#EMA` binary container parser for camera/light/object animations (`EmMotion::Create`), IK solvers (`ESK_SOLVER_IK`), and facial/lip-sync animations (`.fce.ean`, `.fce.lip.ean`).

### 4.2 Character Costume Assembly (`crates/toki-formats/src/chara.rs`) — Placeholder
- **Current placeholder:** Discovers costume parts by matching `data/chara/<CODE>/<CODE>_<COSTUME>_*.emd` in the CPK TOC and defaults `dyt.emb` to entry `[0]`.
- **Needs reimplementation:**
  - Parse `<CODE>.bcs` (`#BCS` PartSets, ColorSelectors, Bodies/bone scaling, PhysicsParts) so costumes that reuse parts from other costume indices, hide body regions, apply body-scale overrides, or select alternate DYT entries assemble identically to the game.

### 4.3 Secondary Physics (`.scd`, `.fpf`) — Not Implemented
- `SCD_*` bones (hair strands, Goku's obi, Vegeta's armor skirt, capes) are merged into the skeleton at their rest transforms (`compute_scd_bind_offset`) but do not simulate dynamic cloth/hair physics from `.scd` files yet.
- `.fpf` (`FpfFile`, `FpfOperator`) facial/part data is not parsed yet.

---

## 5. Stage Collision & Destruction (`crates/toki-sim/src/terrain.rs`, `crates/toki-formats/src/fmp.rs`) — Placeholder

- **Current placeholder:** Samples a 128×128 (1m cell) `Heightfield` from opaque visual triangles and clamps fighters to a hardcoded `arena_radius = 250m`, `ceiling = 200m` cylinder. Only entity `1` (`*s.nsk`, intact mesh) of `#FMP` destructibles is loaded.
- **Needs reimplementation:**
  - Parse the `#FMP` collision section (`+0x38` in `BFsei.map`: `Ground`, `Wall`, `InvisibleWall`, `BgObject`, `WaterSurface`, `COL_*` collision meshes/BVH) instead of raycasting visual meshes.
  - Enforce stage walls, ceilings, and interior building collision (currently fighters can walk straight through building walls and climb onto rooftops via heightfield snapping).
  - Stage destruction (`NeStageBreak`): health/impact triggers on destructible `#FMP` objects, swapping intact entity `1` (`*s.nsk`) → fractured entity `0` (`*hNN.nsk`), piece physics, and `.ema` break animations.

---

## 6. Audio, HUD & App Shell (`crates/toki-app`, `web/`)

- **Loading Screen:** Procedural fullscreen WebGPU spinner (`crates/toki-render/src/loading.rs`, `shaders/loading.wgsl`) plus a browser file-picker card (`web/index.html`) shown while awaiting CPK assets. Needs replacement with real loading UI / `DemoLoading` flow once UI asset parsing (`.iggy` / `.emb` portraits & tips) is implemented.
- **Audio:** Not started (CRIWARE `.acb` / `.awb` / HCA decoding for SFX, voices, and BGM).
- **Battle HUD (`HudCockpit`):** Not started (HP/Ki/Stamina gauges, character portraits, lock-on target indicator, skill palette, combo/damage counter, timer, Ready/Go).
- **Web & Native UX:** Currently loads a hardcoded matchup (`BFsei`, `GOK_000`, `VGT_000`) with a minimal dev HUD; stage/character/costume selection and input remapping are not implemented yet.

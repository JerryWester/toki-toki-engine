# Placeholders & Accuracy Audit

What the engine has, what is a stand-in, and what is missing, compared with
Dragon Ball Xenoverse 2 (Steam v1.27.00) and its decompilation
([`dbxv2_slop_decomp`](https://github.com/JerryWester/dbxv2_slop_decomp)).
What to do next, and in which order, is in [PLANNING.md](PLANNING.md).

**Last audited: December 26, 2026** (engine `2e8d190`, decomp `2b970ba9`),
by reading the source and running the tests. Nothing was played or compared
with the game for this audit.

> **Current state:** two characters can fight a 1v1 with their real melee
> moves, hits, guards, grabs and reactions, on the game's stages, with the game's shaders,
> from `orig/data.cpk`, on desktop, in the browser, and between two desktop builds online.
> Skills are loaded, and their blows, ki blasts and beams work, with their
> effects. There are no transformations, sound, HUD graphics, CPU opponent or round flow. Characters have their own stats, at level 199.

**Written does not mean checked.** The hit reactions (1.1, 1.4) and effects
(3.3) were merged on December 25 and then compared with the decomp by reading
both sources, which found contradictions. Those are corrected (PR 45), but
nobody has compared the result with the running game yet.

## Subsystem Overview

| Subsystem | Current State | Engine Location | XV2 Decomp Reference |
| --- | --- | --- | --- |
| CPK / `@UTF` / CRILAYLA | Working (in-place random access) | `crates/toki-formats/src/{cpk,utf,crilayla}.rs` | CRIWARE filesystem |
| Stage Layout (`#FMP`) | Partial (objects, spawn markers, collision; no object animation or destruction) | `crates/toki-formats/src/fmp.rs` | `XG::MapFile`, `SceneCtrlStage` |
| Meshes / Skeletons / Textures | Partial (`#EMD`, `#ESK`, `#EMB`, `#EMM`, DDS) | `crates/toki-formats/src/{emd,esk,emb,dds}.rs` | `xgcore/Eva/*` |
| Character Assembly | Partial (`.bcs` part sets; no colour selectors, body scales or accessories) | `crates/toki-formats/src/{bcs,chara}.rs` | `CharacterFileTable`, `.bcs` |
| Animation (`#EAN` / `#EMA`) | Partial (full `#EAN` bank, `AnimationSequencer`, `Lerp`/`Overwrite`/`Add`, mirror, merge solvers, driven by the BAC timeline; `#EMA` for effects only; no IK, face or lip clips) | `crates/toki-formats/src/{ean,esk,ema}.rs` | `xgcore/Eva/{Animation,Skeleton,SkeletonMotioner,EmMotion}` |
| **Combat: Mobs** | **Partly ported** (movement, guard/Just Guard, guard break, damage, knockback, bound/wall-down/down/recovery/wakeup/stun/dead share states, grabs, `MobStatsB0` HP/Ki/stamina & stamina break) | `crates/toki-sim/src/{fighter,mob_state,mob_stats,damage,grab}.rs` | `XG::Game::Battle::Mob`, `MobStatsB0`, `MobShareState*` |
| **Combat: Mob Actions** | **Partly ported** (timeline, slot resolution, trigger windows, cancel windows, time scale, rate override, invulnerability/super armor type `0x03`, movement, EAN root motion, hitboxes; throws; projectiles; camera and effect items run beside the sim; sound and most type 0x0f functions pending) | `crates/toki-formats/src/bac.rs`, `crates/toki-sim/src/mob_action.rs` | `XG::Game::Battle::MobAction` |
| **Combat: Command** | **Ported** (input ring, edge/hold/flick tracking, BCM tree evaluation, hit/block/damage/resource/stamina-break conditions & cost deduction; timing windows read from DBXV2.exe) | `crates/toki-sim/src/command.rs`, `crates/toki-sim/src/pad.rs`, `crates/toki-app/src/controls.rs` | `XG::Game::Battle::Command` |
| **Combat: Hit** | **Detection + damage/reactions** (`#BDM` parser, bone-attached hitboxes against body capsules, `Mob::vf70`/`vf74`/`vf75`/`vf76` hit confirmation, damage formula, hitstop, knockback, guard/Just Guard/Guard Break, armour kinds, invincibility) | `crates/toki-formats/src/bdm.rs`, `crates/toki-sim/src/{hit,damage,pose}.rs` | `XG::Game::Battle::Hit`, `Mob::vf70` |
| **Combat: Shot** | **Ported** (ki blasts, homing, beams, multi-hit volumes, stage contact, clashes, deflection and absorption, with their effects; no sound; gaps in 1.5) | `crates/toki-formats/src/bsa.rs`, `crates/toki-sim/src/shot.rs` | `XG::Game::Battle::Shot::{Manager,Runtime,Actor,BsaRunner}` (all written in the decomp) |
| **Camera System** | **Partly ported** (`CameraDefault`: lock-on framing, free look, walls, ground, hover sway, the game's framing values; `CameraLocal` for a shared screen, recorded cameras, shakes and timed views of moves and hits; not those of skills and scenes) | `crates/toki-sim/src/{camera_system,default_camera,default_camera/local,camera}.rs` | `CameraBase`, `CameraDefault`, `CameraLocal`, `CameraEvent` |
| **Toon Shader** | **Game shaders at runtime** (the game's own `TOON_UNIF_*` shaders, translated from `data.cpk` to WGSL at load; constants filled from decomp-recovered producers; lit from the stage's `.spm` and from effect lights). Hand-written `chara.wgsl` remains the fallback | `crates/toki-formats/src/dxbc/wgsl.rs`, `crates/toki-render/src/{game_shader,lighting}.rs`, `crates/toki-render/src/shaders/chara.wgsl` | `render_pass_x64/DynToon/*`, `LightingInterface.cpp`, `xgcore/Eva/EmShaderDriverParam.cpp` |
| Stage Shader & Reflections | Partial (game shaders, shadows, floor reflections, water and effect lights) | `crates/toki-render/src/{stage,reflection,scene_depth,screen_reflection,sspl}.rs`, `crates/toki-render/src/shaders/{stage,sspl}.wgsl` | `render_pass_x64/Game/Common/*` |
| **Loading Screen** | **Placeholder** (procedural fullscreen WebGPU spinner) | `crates/toki-render/src/{loading.rs,shaders/loading.wgsl}`, `web/` | `XG::Game::Battle::DemoLoading` |
| Stage Collision & Destruction | Collision from the `#FMP` map (fighters only); no destruction | `crates/toki-formats/src/{collision,havok}.rs`, `crates/toki-sim/src/stage_mesh.rs` | `#FMP` collision section, `NeStageBreak` |
| Cloth / Hair Physics, Face Poses | Not implemented (rigid rest pose) | — | `CharaAttachPhysics`, `XG::Secondary*` (`.scd`); `FpfFile` / `FpfOperator` |
| VFX & Particles | **Partly ported (2D)** (`#ERS`, `#AUR`, `#EPK`, `#EMP`, `#ETR`, `#EMO`, `#EMA`, `#ECF` parsers; game-shader VFX runtime with live `SceneColor` refraction, `#ECF` character color fades, point lights on fighters and stage, and a rollback-safe battle observer for auras and the effects of moves, skills, shots, hits, Just Guard and guard breaks; no speed lines) | `crates/toki-formats/src/{ers,aur,eepk,emp,etr,emo,ema,ecf}.rs`, `crates/toki-render/src/vfx/*` | `DBXV2/Game/Vfx/*`, `xgcore/Eva/EmParticle*`, `EmTrace*`, `EmObject*`, `IEmColorFadeEngine` |
| Audio / HUD | HP, ki and stamina as text; no audio | `crates/toki-render/src/hud.rs` | `HudCockpit`, CRIWARE ADX2 |
| Online Netcode (rollback) | Sessions on GGRS over UDP (native only): input delay, prediction, rollback, desync detection, setup handshake. No WebRTC, matchmaking or menu; player 2 cannot change the lock-on | `crates/toki-net`, `crates/toki-app/src/online.rs`, `crates/toki-sim/src/{rollback,checksum,input,math,rng}.rs`, `docs/NETCODE.md`, `docs/DETERMINISM.md` | Original is host-authoritative (`CPacketMobState*`); rollback is a deliberate departure |

---

## 1. Combat System (`crates/toki-sim`) — Partly Ported

`Command`, `MobAction`, movement/damage/guard/recovery share states, `MobStatsB0`, and `Hit` detection + damage resolution are ported from the decomp; melee grabs are too. Skills and projectiles are too (1.5); transformations are not implemented yet.

### 1.1 Mobs (`XG::Game::Battle::Mob`)
- **Current state:** `Fighter` (`crates/toki-sim/src/fighter.rs`) runs `Mob`'s update order: advance the action, sample input, evaluate the BCM tree (a match enters the skill state), else run the current share state; then run the action's body items, ease the turn, and move. `mob_state.rs` ports `MobStateShareBase` and the Fw, Run, Jump, Rise, Fall, BoostDash (with the tap-to-step branch), Guard and Skill states from the decomp. `mob_move.rs` ports how the body moves: `Mob::ApplyMovement` (local, world, stick and warp movement), the homing path (`Mob::StartPath` and 0x1400e8ec0), warps (0x1400e2f80), target tracking, and the eased yaw and pitch. States play their actions from the character's `<CODE>_PLAYER.bac` (slot 0, ids from 0; `BacSet::share_base`).
  - **Ground vs. air:** a locked-on fighter flies around its target within 5 m and runs on the ground beyond that (`SelectMoveBac`).
  - **Speed:** movement items are scaled by the fighter's own speeds on the ground, in the air and in a boost dash: the costume's rate in the `.psc` plus one, times the factor of its level in `data/system/level_character_parameter.lcp` (`SpecParamSystem::SetupStats`, `Mob::ApplyMovement`). Not covered: what Super Souls add, and the linked attacks (`IsLinkedMove`, `0x140120d30`) that use these speeds outside a run.
  - **Stats:** health, ki, stamina, their recovery, attack, defence and the stamina break are the game's (`SpecParamSystem::SetupStats`, `crates/toki-formats/src/chara_stats.rs`): the costume's rates in the `.psc` plus one, times the values of the level in the `.lcp`. How much longer a stamina break lasts with more stamina is in `data/system/setting.stg`. `toki-cpk stats` prints them, and `toki-cpk hitboxes` what each attack takes off. Every fighter is level 199 (`FIGHTER_LEVEL`), the last in the file. Health and damage are kept in the game's own units and shown times ten (`HEALTH_SHOWN`), as its HUD does, so a bar of 1000 reads as 10,000. Read from the exe: basic attack 100 and defence 0 for everyone before those rates. An attack that costs nothing gives a little ki when it starts (`Mob::ChangeState`). Stamina comes back fastest while standing still, slower while moving, slowest while hovering still, and not at all in attacks or while guarding (`Mob::Func0EA5A0`).
    - The health and ki of Goku (49,950 and 1194) and Vegeta (44,100 and 1500) at level 199 are exactly what the game's scouter shows (Jerry, December 26). So is the damage of Goku's light string (221, 221, 443, 443, 665), and the stamina segments in a screenshot fit 1295 for Goku and 1130 for Vegeta.
    - The `.psc` has two groups of values. The game picks one by the battle mode (0x140850b50), and only the second fits those numbers, so the engine always uses it (`PSC_GROUP`). Which modes use the first is not known.
    - Ki and stamina stop at 1500 (`EventMobSpec::ApplyStats`).
    - Fighters start without ki, because Jerry sees that in most of the game's battles. `SetupStats` fills it, and what empties it was not found, nor when it stays full.
    - Left out: Super Souls (each costume has a default one, `.psc` `+0xb8`), and attribute points and equipment, which only created fighters have. Both add to the costume's rates.
    - A costume that is not in the `.psc` gets the character's first one; the game gives it a rate of 1 for everything.
    - Attacks of skills count as strike supers, those of skills with a kind of 1 or 10 as ki blast supers (`Mob::vf28`).
  - **Lean:** a running or dashing body leans into its turns, by up to 10 degrees in the air, 25 on the ground and 45 in a boost dash (`Mob +0x1cc0`).
  - **Jump:** the real jump actions (`_PLAYER.bac` 24..38: on the spot, forward, back), with the speeds and gravity from the BAC header. Held for 0.3 s it becomes a rise. Attacks started in a jump ride on it.
  - **Step vanish, burst dash, reverse burst dash:** ordinary BCM entries that need a step or an attack; their actions warp or home in on the target.
  - **Ranges** (close, touching) come from the BAC header (`Mob +0x1218` is that header; 4.5 m and 1.75 m on Goku, Vegeta and Frieza).
  - **Turn-around** (`Mob::DelayState`, `Mob::UpdateDelayedState`): with its back to the target, a fighter plays `CMN.bac` 204 before it runs toward the target or attacks out of a run or from idle. (With a target, the game idles in `ShootingFw`, 0x0d, which `DelayState` treats like Run; Fw stands in for it here.) Moving on away from the target, or attacking while the stick points at it, does not turn. The target must be more than 105 degrees off the facing, as in the exe.
  - **Guarding** keeps the facing the fighter had.
  - **Tracking** (type 0x05, exe 0x1400f6c80) leaves a target behind the body alone unless flag 0x4 is set, and with flag 0x8 turns only for one behind. A backhit (BAC 360, flags 0x3c) so strikes behind the fighter: at the target if it is there, else away from it. Its follow-ups go the way the backhit has turned the body, and turn to the target only within 105 degrees of that. An attack that carries a jump on tracks behind the body too (`Mob +0x1880`).
  - **Turns of a clip** (`Mob::TurnToRoot`): the next action faces the way the last clip left `b_C_Base`. A backhit ends half a turn around.
  - **Homebrew options** (not in the game, off by default): no turn-around, and no switch to free flight; see `docs/CONTROLS.md`.
  - **Guard + Heavy** (BAC 476) is an attack with a partner (`receiver_type` 12), so it never starts in a 1v1.
  - In the air, a clip that moves the fighter along any axis moves it up and down too (`MobAction::vf04`), so Turn Retreat arcs there as on the ground.
  - The heavy stamina break (BAC 461) no longer leaps: its clip carries the body up 2 m (Goku), but its animation flags 0x400/0x800/0x1000 tell the game to draw the body without that travel (exe 0x14028b1ac); the renderer ignored them. Flag 0x20 is ported too: the game puts it on every clip of the main layer (`MobAction::vf03`), which holds the clip by its root bone while it blends in and then keeps that shift. Without it Goku's strafing clips, whose `b_C_Base` lies 0.65 m down, drew him into the ground. Flags 0x10 and 0x40 (hold the body by its pelvis) and 0x8000 (`Chara::vf59`) are not; the decomp now has both functions (`Chara::CalcRootOffset`, `0x14028b040`). The action's movement items still lift the body a little (0.35 m on Goku, 0.7 m on Vegeta), as `Mob::ApplyMovement` does.
- **Checked** with `toki-cpk moves CODE DISTANCE SCRIPT...`, which plays a button script with a character's real files and prints every action, position and speed. Not compared by eye with Jerry's reference videos yet (in his local `orig/`; never commit them).
- **Stand-ins and gaps in the share states:**
  - The game's `ShootingFw` and Run updates return at once while action 204 plays, so no guard, jump or boost cuts it short. Only a backhit does, or an attack once the target is no longer behind. Another attack replaces one that waits, and is dropped if a run waits.
  - Holding forward next to a target circles it, as in the game: a held direction turns with the camera. Measured against Jerry's `orig/holding_forward_2.mkv` (game capped at 60 fps): once settled, the view turns 161 degrees a second in the video and 170 in the engine, with the fighters at the same places on the screen (328 and 106 of 480 pixels across, 332 and 105 in the engine). Left over: the turn speeds up and slows down a little more in the engine (143 to 201 degrees a second, 141 to 175 in the video), about every 60 ticks instead of 48. Those figures predate the fighters' own movement speeds and blends. With them, Goku circles at a steady 176 degrees a second, so the average is a little further from the video than before. `orig/holding_forward.mkv` looks different (swings with pauses) because it was recorded above 60 fps; see section 2.
  - Fighters push each other via team-agnostic Part 0 (`Chara`) capsule collision (`crates/toki-sim/src/chara_collision.rs`), with inverse-mass weighting (`70.0` default vs `99999.0` while BAC `0x0F` function `0x21` is active) and Part 0 toggling via BAC `0x0F` functions `0x48`/`0x49` (`PhysChar::SetFirstPart`). Not ported: giant/boss `PhysVarChar` parts (`0x2C`/`0x2D`/`0x2E`). The game also has a soft push (`PhysChar::StartContact`, `Mob::Func0E04D0`), but the exe registers it only for the extra bone bodies a character's `.bcs` lists (`PhysVarChar::MakeBody`, `PhysBoneChar`), never for the main capsule. Of the 177 `.bcs` files only `NMC`, `TG3` and `ZMD` list any. For everyone else touching is just two solid capsules, so the push is left out until those bodies are ported.
  - `CMN.bac` answers for ids the character's file leaves empty (700..717, the step-vanish follow-ups). The game's slots 3 and 4 both start at id 0, which fits, but which file goes in which slot is inferred.
  - Homing: bone-to-bone paths, quest goals and paths of kind 3 are not ported. `StartPath`'s body cast to where the target will be sweeps a sphere of the body's radius instead of the body's own shape, and `CalcThrow` (used when the target has no velocity of its own) lacks its last step, which changes the climb near water and ceilings.
  - Pitch tilts the drawn body about its middle; the hit detection pose does not tilt.
  - Guard deflects, guard dash/run, ki-blast idle, suite height, Limit Burst, Flash Revive, transformations and remote/replay modes are not modeled.
  - **Damage, guard & recovery states (2A):** `Damage`, `DamageAir`, `DamageGuard`, `JustGuard`, `JustGuardDamage`, `GuardBreak`, `YorokeDamage`, `FloatDown`, `BlowDown`, `WallDown`, `KuzureDown`, `Bound`, `Down`, `DownRecovery` (ukemi), `Wakeup`, `Stun`, and `Dead` are ported in `mob_state.rs`, backed by `MobStats` (`mob_stats.rs`) and `DamageState` (`damage.rs`). `HP`, `Ki`, `Stamina`, recoverable HP, stamina-break timers/refill, passive stamina regen, combo counters, and BCM resource costs are active state.
  - States 0x18, 0x24, 0x25, 0x27 to 0x2c, 0x2e to 0x30 and 0x51 do not exist here; see 1.4 for what their hit codes do.
  - **Grabs** (`grab.rs`): `LockSkill` and `LockSkillDamage` with bone attachment, the attacker's victim clips, throw damage, escapes and wall avoidance, from `MobGrab` and `HitCheck`. Missing: the second hold, giants, lifting taller victims, throw techs.
- **Needs reimplementation & accuracy check:**
  - Slot & team architecture (`Core::MainSystem` up to 14 battle slots, teams, lock-on target resolution, ally/enemy queries).
  - Dokabaki clashes (`MobShareStateDokabaki`), status-effect states (`Taiyou`, `Shock`, `Sleep`, `Paralysis`, `TimeStop`), and full `Skill` state features.
  - Transformations / Awoken skills (part-set swaps, stat multipliers, aura/hair changes, drain rules).

### 1.2 Mob Actions (`XG::Game::Battle::MobAction`, `#BAC`)
- **Current state:** `#BAC` binary parser (`crates/toki-formats/src/bac.rs`) decodes `CMN.bac`, `<CODE>_PLAYER.bac`, and skill `.bac` files (`BacType00Animation` through `BacType1EMobParam`). `crates/toki-sim/src/mob_action.rs` ports `MobAction`'s timeline: `StartAction` / `ResolveBacFile` over the 15 BAC slots (`InitBacSlotTable` bases 0/1000/1100/1500..2400), the 16.16 frame cursor, `CheckBacEntryCondition`'s window test (`sub_1400bdc10`, read from the exe), `vf12` cancel windows feeding `Command`, type 0x04 time scale, type 0x02 movement, and root motion: `b_C_Base`'s translation in the playing EAN clip (`CMN.ean` for EAN type 0, the character's `.ean` for type 5), applied per tick on the axes the animation's `MOVE_X/Y/Z` flags allow, wrapping at the loop frame. Each fighter loads `<CODE>_PLAYER.bac`, `CMN.bac` and `CMN.ean`; the share states (1.1) decide what plays.
- **Hiding** (type 0x0f, function 6, `Mob +0x74 & 1`): the body and its shadow are not drawn, as in a step vanish. The fighter's effects stay (`MobVfxOwner::IsVisible`); the flags that hide those too (`Mob +0x74 & 0x30f4`, most of them set by a few type 0x0f functions) are not ported. In Jerry's reference clip the hidden time of a forward step vanish matches action 700 leading into 701, but there the body also blinks out for three single frames within about ten frames of reappearing, which is not traced.
- **Vanish slicing** (type 0x17): ported from `MobAction::vf33` (`0x140100b70`, read from the exe) in `crates/toki-sim/src/sub_buffer.rs`. Every update steps the current values toward the item's, floored to whole pixels, and a state change switches it off (`Chara::vf134`). Drawing is in 3.1. Gaps: figure mode (5) draws normally, and nothing steps while hitstop freezes the fighter, which is not checked in the game.
- **Charging** (`MobCharge`, type 0x06 items): an attack whose button stays down is held back for 30 frames. Let go past half, it goes on as the next action (330 becomes 331), and at full charge as the one its BCM entry names (`+0x22`, 332). Six frames into the charge, common effect 8 shows at the item's bone (`MobCharge::Step`), once for each charge. Type 0x19 (charge B) is not ported; Goku and Vegeta do not use it.
- **Stand-ins and gaps:**
  - The frame advances by the tick (the game reads it back from the animation sequencer); animations with `frame_end = -1` use the clip length when its EAN is loaded, else their item duration; items with EAN type 9, 10, 11 (faces, tails), 21 or 22 are not the main layer (`Chara::vf105`, `0x140281880`). Layers that are not main never drive the timeline or root motion. An action whose last main item has a loop frame wraps its timeline back to it. `IsCurrentAnimFinished` treats a last item with a loop frame as never finishing.
  - The flag rules for root motion follow XV2-Tools' XenoKit. The decomp has since gained `XG::Game::Common::Chara` (`Chara.cpp`, about 5,000 lines) and `Mob::GetFrameMove` (`0x1400c9290`), so they can now be checked against the game. Face and tail banks (types other than 0, 5, 12 to 20 and -2) are not loaded.
  - The slow motion of a hit (`Mob +0x1eac`, `+0x1eb0`; `Mob::vf75`, `vf76`, `vf38`) slows the action and the launch, not the push, and ends with the next state. After a fully charged heavy, Goku's victim moves at 5% for 60 frames while he stands still for 28 and is slow for 32.
  - Movement follows the action's own frames (`Mob::ApplyMovement`), so slow motion covers the same distance. Clips blend in at the rate their type 0x00 item gives (start and share per frame), and over 20 frames when a run changes its direction clip (`MobShareStateRun::StartMotionBlend`).
  - Slot 0 is the character's `_PLAYER.bac` and slot 1 `CMN.bac`: BCM action ids and the share states' ids are `_PLAYER.bac` entries (the exe compares `m_actionIdB8` with 0x0e for a forward step, and `ResolveBacFile` falls back to slot 0, entry 0). In the game `CMN.bac` is slot 0 and `_PLAYER.bac` slot 4, both with base 0 (`Mob::SetCharacterFiles`), which finds the same actions.
  - Item condition flags (`m_flagsB0`, throw partner, camera focus) pass unconditionally.
  - **Item types that run:** animation (0x00), hitbox (0x01), movement (0x02), invulnerability (0x03), time scale (0x04), tracking (0x05), charge A (0x06), cancel windows (0x07), air flags (0x0c), throws (0x11) and homing (0x14) and vanish slicing (0x17) in the sim; projectiles (0x09, see 1.5) and aiming up or down (0x0e); camera (0x0a), effects (0x08) and auras (0x13) beside it. Of the type 0x0f functions, only 0x00 (repeats while the button is held), 0x02, 0x04 (ki per frame), 0x06, 0x07, 0x0b, 0x21, 0x48 and 0x49.
  - **Not run:** sound (0x0b), part invisibility (0x0d), the status flags (0x0e) that are not about shots or the target, all other functions, screen effects (0x10), physics (0x12), eye movement (0x15), 0x16, 0x18, charge B (0x19) and 0x1e. Type 0x1b, which holds effects in place, runs beside the sim (3.3).

### 1.3 Command & Input Routing (`XG::Game::Battle::Command`, `#BCM`)
- **Current state:** `crates/toki-sim/src/command.rs` ports `Command` from the decomp function by function: the 64-frame `CommandInputFrame` ring, `vf02`/`vf03`/`vf04` sampling (camera- and character-relative directions, flicks, hitstop-extended buffering), the `vf05`..`vf30` button queries, hold loops (`vf32`..`vf34`), `vf37` cancel categories, and `EvaluateBcm` / `SearchBcmBranch` / `CanExecuteBcmEntry` / `CommitRingResult`. Each fighter loads `<CODE>_PLAYER.bcm` from `data.cpk`. Keyboard and gamepad map to `PlayerInput` in `crates/toki-app/src/controls.rs` (`Tab` switches the keyboard between player 1 and the free camera).
- **Remaining gaps:**
  - `Command` asks its `Mob` through the `CommandMob` trait. Cancel windows come from the ported `MobAction`. `vf58` (`activator_state_allows`, including `0x10` damage states for evasives/vanishes) and `vf57` (`activator_conditions_allow` + `check_bcm_resources`) evaluate ground/air, attack hit/guarded (`0x8`/`0x10`/`0x18`), target distance, target airborne damage (`0x100000`), not stamina-broken (`0x2000000`), base form, lock target, and Ki/HP/stamina costs & limits (and deduct costs on commit). Of projectiles: ki blasts ready (`0x200`), a shot caught (`0x20000`), shots of the skill under way (`0x1000000`) and hits of the entry's own skill (`0x40000000`). Still-unmodeled conditions (once-only skills and the bits `0x1000`, `0x10000`, `0x200000`, `0x10000000`, `0x20000000` and `0x80000000`), `vf56` mob-condition flags, and skill locks remain stubbed. The decomp names these fields `m_cancelFlags18` and `m_bacEntryId1c`; `toki-formats` keeps `cancel_flags` and `bac_entry_id_1c`.
  - Timing globals `g_141581800..g_141581814` (6, 6, 24, 6, 12, 3 frames) and the skill BAC bases `g_14157f99c` (1500 + 100 per slot) were read from DBXV2.exe 1.27.00 (static initializers and battle setup). `patch_bcm_skill_offsets` in `command.rs` follows `PatchBcmSkillOffsets` (0x140195db0, `BcmSkillOffsets.cpp`) and shifts all seven action ids of an entry, but it has only run on made-up skills so far.
  - The BCMs of skills are loaded, those of ki blasts too. Pad remapping (`kPadBlockTable`), D-pad mash inputs and the system-UI blanking are not ported. Linux desktop builds have no gamepad support.
  - Button bits: the decomp's `Command.h` names `0x20` guard, `0x40` step, `0x200000` boost dash and `0x400000` dash, but the share states read `0x40` for guard, `0x20` for boost and `0x200000` for descend, matching XV2-Tools' `ButtonInput`. The sim follows the states; the `vf08`..`vf24` query names were renamed to match.
  - The pad layer (`crates/toki-sim/src/pad.rs`) models the game's `CommandPadButton` slots as data: LT = boost, LT with RT = ultimate menu. Tap versus hold is not a pad rule: the boost dash state turns into a step when boost is let go during its start action (`CMN` 0x07). Keyboard keys are placeholders, not XV2's PC defaults. See `docs/CONTROLS.md`.
  - Character-relative left/right now use `facing x Y` as local `+X` (the body transform is a rotation with local `-Z` forward); the earlier `Y x facing` swapped `CHARA_LEFT` and `CHARA_RIGHT`.
  - Not in the game: the optional stamina-break assists (`FlickAssist::Lenient`, one-button stamina break).

### 1.4 Hit Detection & Damage (`XG::Game::Battle::Hit`, `#BDM`)
- **Current state:** detection (`hit.rs`) and damage/reaction resolution (`damage.rs`). `crates/toki-formats/src/bdm.rs` parses `#BDM` (including `recover_rate`, knockback/recovery/down/bounce lock timers, `last_hit_table`, `break_table`, and slow-motion fields), and each fighter loads `CMN.bdm` and `<CODE>_PLAYER.bdm`. After fighters move and resolve capsule collision, `hit.rs` turns live BAC type 0x01 items into world-space shapes on the posed bones (`pose.rs`), skips invincible victims, selects the BDM sub-entry via all 10 `Mob::vf74` cases (`GUARD`, `BOUND`, `DOWN`, `DISABLED`, `KNOCKED_AWAY`, `KNOCKED_AWAY_TYPE_6`, `SKILL`, `SKILL_FROM_BEHIND`, `FROM_BEHIND`, `DEFAULT`, `IGNORE_GUARD_STATUS` for the armour kinds 5 and 0x15 only), and populates `BattleWorld::hits`. `damage.rs` then resolves `Mob::vf70` / `vf75` / `vf76`: priority hit selection (`best < code`), `CalcDamage`, recoverable HP, guard stamina drain & `GuardBreak`, `JustGuard` (12-frame guard-start window: `+100` Ki, 20f invuln, attacker `0.25x` slow/pushback/`-100` stamina), what each armour kind of BAC type `0x03` does to a hit (`Mob::Func0DF7B0`), attacker/victim Ki awards, hitstop freeze frames (extending `Command`'s input buffer), push/launch/pull physics, ceiling clamp & wall splat (`WallDown`), combo tracking, and KO -> `Dead`. Outcomes are recorded in `BattleWorld::resolved_hits` and logged by `toki-app`.
- **How complete the decomp is:** `Hit` is written in full, but not all of it matches byte for byte. That now includes the function that resolves a contact (`ResolveHitOverlap`, 0x140149390), which was read from the exe before the port; compare the port with it. `Hit.cpp` also has 0x14014a0a0, for hits on stage objects, which is not ported.
- **Checked on real files:** every `.bdm` of the characters tried parses, including the older layout 25 characters use, and every damage id their moves name exists. `toki-cpk hitboxes CODE` also plays each attack at a second fighter 1, 2 and 4 m away.
- **Read from the exe or game files:** the layer filter (each `#FMP` stage lists which layers meet: attacks 0x20 / 0x22 meet the other side's bodies, attacks and projectiles; layers 0x2a to 0x33 meet only projectiles), the bone names of all 35 body slots, the default body spheres (pelvis 0.5 m, head 0.2 m, head wins), the box angles, and the 105 degree limit for hits from behind.
- **For the damage formula:** the base damage is in the hitbox item (BAC type 0x01: `+0x0C`, or `+0x0E` when guarded). The chosen `#BDM` version only adds its own amount (`+0x04`) to that (`Mob::vf70`). The log and `toki-cpk bdm` show the added part alone.
- **Stand-ins and gaps:**
  - **Character-on-character capsule collision** is handled in `chara_collision.rs` (`PhysChar` Part 0 `Chara` capsule, `70.0`/`99999.0` mass via BAC `0x0F` `0x21`, Part 0 toggles via `0x48`/`0x49`), stopping close-range lunges from phasing straight through opponents.
  - Shapes are intersected directly instead of through Havok. A body is the collision capsule plus the two default spheres; the game uses its physics body's shapes, and other spheres or scales for some characters (`Mob::vf16`).
  - Two attacks meeting (layers 0x20 and 0x22) is not reported yet.
  - Hitboxes tilt with a flying fighter about its feet; the game tilts about the pelvis (`Chara::vf03`), as the renderer does.
  - The pose snaps to the new clip: no cross-fade, face layers or helper-bone solvers. Per-character hitbox scale (0x14085c850) is not applied.
  - As in the game, an item whose BDM file is missing also stops the items after it.
  - **Damage codes without their state:** 0x18 (state 0x25) launches as `BlowDown`; 0x0c, 0x0e to 0x11 and 0x1f (states 0x27 to 0x2c) stun; 0x0d, 0x12, 0x13, 0x16, 0x17 and 0x1e (states 0x24, 0x2e, 0x2f, 0x18, 0x30, 0x51) do nothing unless the hit is the last one.
  - The armour kinds that answer shots (0x16 to 0x18), the endless hit stop of kind 7, blocking on its own (`MobStateUtil::GuardsByItself`), and throws to a point or to an ally (`CalcThrow` flags 0x1000 to 0x4000) are left out. So are the second hold of a grab and its variants for giants.
  - Sensor items and items that need a grabbed victim are not run; BAC type `0x03` invulnerability and super armor are active in `mob_action.rs` / `damage.rs`.
- **Needs reimplementation & accuracy check:**
  - Multi-hit intervals, attack-vs-attack clashes, Dokabaki and throw techs.
  - Combo damage scaling curves and status-effect states (`Taiyou`, `Shock`, `Sleep`, `Paralysis`, `TimeStop`).

### 1.5 Shot / Projectiles & Skills (`XG::Game::Battle::Shot::*`, `#BSA`)
- **Current state:** skills are loaded and projectiles are ported.
  - `toki-formats/src/skill.rs` reads which skills a costume has (`data/system/custom_skill.cus`) and finds their BCM, BAC, BDM, EAN and camera files the way the game does (read from the exe, since the decomp lacks it). `toki-cpk skills` checks all 273 costumes: a few files that the list names are not in the archive.
  - Names come from the game's English texts (`.msg`), which are in `data1.cpk`. Put it beside `data.cpk`; without it, and in the browser, the short codes of the files are shown.
  - Not loaded: the `AFTER` files of skills, `.shot.eepk` (its only model is never drawn) and `.bas`. Not ported: the special cases of `0x1400f5790`, functions 0x22 (a hold loop that jumps to the end) and 0x23/0x24 (the darkened stage), and presets other than 0.
- **Projectiles** (`crates/toki-sim/src/shot.rs`), ported from `MobAction::vf15`, `Shot::Manager`, `Shot::Actor` and `BsaRunner` in the decomp (not all of these match byte for byte there):
  - A BAC item of type 0x09 starts an entry of the skill's `.bsa`, or of `CMN.bsa` for ki blasts. Starting from bones, aiming where the target will be, homing, beams, following the fighter, conditions and next entries, hits with their own intervals and first, next and last damage, and hit stop.
  - Stage contact follows the filter table in the `#FMP` files, so shots pass the invisible walls.
  - Shots meet each other by strength and wear each other down; attacks and guards erase, absorb, throw off or send them back (hitbox layers 0x2a to 0x33).
  - Damage uses the ki attack and the ki blast rates of the fighter's stats (`Mob::vf29`).
  - Shots are part of the snapshot and the checksum; `tests/determinism.rs` runs GGRS' `SyncTest` with shots in flight.
- **Checked on real files** with `toki-cpk moves` (which prints shots and what they hit; `TOKI_MOVES_SHOTS=1` follows them each tick) and `toki-cpk shots`: Goku's and Vegeta's ki blasts, Goku's Kamehameha, Vegeta's supers and his Final Flash come out, fly and hit. Not compared with the running game.
- **`#BSA` files:** `toki-formats/src/bsa.rs` reads every field that the decomp names. `toki-cpk bsa` checks all 630 files in `data.cpk`: no byte is left over, and only two files, in an older layout, disagree with it (the game reads them wrongly too). `toki-cpk bsa <path> [entry]` prints one.
  - Items of type 5 (nothing) and 9 (strength of the shot) are in no file, so the size of type 9 comes from the decomp alone.
  - Eight files name a next entry that they do not have. Such a change of entry is ignored, as in `Shot::Actor::vf06`.
- **Stand-ins and gaps:**
  - 64 of the 5041 shots in 656 skills are in the file of another skill. It is not loaded, so nothing comes out.
  - The engine's own list keeps one swing from hitting the same target twice; the game relies on the invincible time after a hit.
  - The aim up and down (type 0x0e) turns the shot, but the drawn upper body does not bend with it.
  - A box that something else hits counts as a capsule. Hardly any file has one.
  - Not modeled: sounds, screen effects, skill levels, the effect volumes (item type 14), skills that counter or reflect shots with an answer of their own, and the water surface, which the stage mesh leaves out.

### 1.6 Battle Flow & AI
- **Current state:** `BattleWorld::init_positions` reproduces `DemoBegining::InitPositions` marker placement (`VS_INIT_POS_A/B_*`), but skips the rest of the intro sequence (`DemoBegining::UpdateMain`, intro motions, Ready/Go) and leaves the second fighter idle, unless another player controls it online. A KO leaves the loser in `Dead`; the battle does not end or restart.
- **Needs reimplementation & accuracy check:**
  - `DemoBegining` / `DemoLoading` / `DemoResult` battle state flow.
  - AI controller parsing `.bai` / `.amk` / skill selection for CPU opponents (`BattleAI` and the `AIBehavior*` classes, written in the decomp).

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
- **Teams:** pick targets by asking whether a fighter is an enemy, not by taking the one opposing side, so that more than two teams stay possible (`PLANNING.md`, ground rules).
- **Rollback:** the cover check is safe. It needs only positions, poses and the stage, which both machines have. The sim has to get the stage's camera-stopping triangles (`layer::stops_camera`), which only the camera has now, and once stages can be destroyed (3F), what is destroyed has to be sim state.
- **The screen check is not.** `IsOnScreen` reads the player's camera and window size, which differ per machine and are not in `PlayerInput` (only the yaw is). In a 1v1 it decides only the automatic lock of an attack, since the button takes the one opponent either way. Fix: each machine tests its own screen and sends the answer in one of the 12 unused bits of `PlayerInput::buttons`; the sim reads the bit and never the camera. `SelectByStick` works on screen positions too; with more than two fighters, the machine should send the chosen target instead.
- **On hold** since Dec 22, 2026 (Jerry's call).

---

## 2. Camera System (`crates/toki-sim/src/default_camera.rs`) — Partial

- **Ported:** `DefaultCamera` follows the decomp's `CameraDefault` and `CameraBase::vf02`/`vf30`-`vf34`: the near and far view sets blended by distance and height, the angle kept to the target line (with the swing-out while attacking and the mirroring when fighters pass each other), pitch limits, lock-on and release, stick and mouse look without a target, walls (side switch, sliding along them), ground and hover sway. It is local to each machine; only its yaw reaches the sim, in `PlayerInput`. `Tab` goes on to the shared-screen camera and the debug flycam (`BattleCamera`).
- **Shared screen:** `LocalCamera` (`crates/toki-sim/src/default_camera/local.rs`) ports `CameraLocal`, which the game uses instead of `CameraDefault` when two local players share one screen (battle `+0xa8`, `0x14015b5eb`), and in one more mode (`+0xac`) that looks like watching a match. It takes no input, ignores the lock-on, turns to a free angle at walls and can look from the target's side during a throw. The engine has no local two-player mode yet, so it is only a view on `Tab`; that mode should select it with `CameraSystem::set_camera`. Not ported: the change of side when only one fighter is in a hit reaction (the sim has those states now, so it can be) and the giant records.
- **Changing cameras:** `CameraSystem` (`crates/toki-sim/src/camera_system.rs`) ports the part of the decomp's `CameraSystem` for these two cameras: only the one in use is updated, the view blends over in 15 frames (16.16 fixed point, direction and distance apart as in `EmCamera::Interpolate`), and the stick does nothing meanwhile. It also has the game's ten steps for the camera speed and the axis inversion (`controls.cfg`); which step the game starts with is not known. Missing: the extra views of `AddViews`.
- **Cameras of moves:** BAC type 0x0a items start and stop them (`StartEvent`, `Play`; `0x1400f7d50`). `CameraSystem` reads them from the fighters' actions after each sim step, so nothing of this is in the sim's state. Only the player's own items count, except those with flag 1.
  - Kinds 3 and 4 play a recorded camera from `CMN.cam.ean` or `<CODE>.cam.ean` (`MotionCamera` in `camera_motion.rs`, from `CameraMotion`), relative to a bone and with roll and FOV. It ends with the action or its item, and kind 4 also at walls; the view then blends back.
  - Shakes (0-2, 14, 15, 21-23) and timed views (6-8, 10, 12, 13, 17-19) are in `camera_effects.rs`, from `CameraBase::vf37`-`vf56`, as are the nine tracks that move, turn and zoom any camera (`UpdateTracks`).
  - Hits start the shake or view of their `.bdm` entry (`+0x68` kind, `+0x6a` frames) for both sides, as `Mob::vf75` does.
  - While `CameraLocal` is in use none of these run, as in the game.
- **From the game's files** (`crates/toki-formats/src/camera.rs`): framing comes from `data/system/camera.cam` (0x194-byte records, looked up by `0x14085c620`). `parameter_spec_char.psc` gives each costume its record ids (`+0x08` usual, `+0x0C` against size class 5, `+0x10` against transformed giants, `+0x14` against size class 6), record 999 is the camera without a target, and `char_model_spec.cms` `+0x10` is the size class. The camera follows a point 1.2 times the `.bcs` header's `+0x34` above the feet (2.2 times for a giant target). `CameraParams::STAND_IN` is only used when these files cannot be read.
- **Read from the exe:** the camera keeps 0.2 from walls (0.4 on `BFsei`; `GetWallDistance` `0x140098e10`), and is stopped by the map's `Camera` layers: ground, walls, objects and camera-only walls, but not the fighters' invisible walls. `SnapRates` (`0x140098560`) sets both follow rates to 1 for good. Every battle stage's map asks for a 45 degree FOV without a target.
- **Stand-ins:**
  - A combo ends 60 frames after its last hit (some items need 10 hits), and view 6 follows whoever was hit for as long as it lasts. In the game both end when the victim recovers; `MobStats` counts combos now, so `camera_system.rs` can use that.
  - The game's camera rays are thin sphere casts. A timed view that ends in a jump back does so one frame later.
  - The followed point ignores the pelvis bone, which the game uses when it is higher (some flips and throws).
  - The mouse's pitch factor is the yaw's 0.005; the decomp has 0.05, and the unit of the game's mouse movement is not known.
  - After a reset the camera starts at half the angle limit, to one side of the target line.
  - The engine updates the camera 60 times a second. The game does so once per drawn frame, and most of its steps are not scaled by time: the turn towards the target line, the follow rates, the way back to the angle limit (0.006 rad) and the zoom. So its camera turns and follows faster at a higher frame rate. `orig/holding_forward.mkv` fits about 144 frames a second (uneven steps in a 60 fps recording, and the match at 2.4 updates per tick). With the game capped at 60 fps the swings are gone, as Jerry checked (`orig/holding_forward_2.mkv`). Jerry chose to keep the engine at 60 (Dec 23).
  - The lock-on button takes the first opponent (1.7).
- Kind 5, the recorded cameras of skills, runs but has not been compared with the game.
- **Not ported:** kinds 9, 11, 16, 20 and 24-31, flags 0x100 and 0x1000, the recorded cameras' adjustments for unusual body sizes, camera scenes (`CameraScene`), records 1000 and 1001 and the `+0x10` one for giant transformations, other look-at objects, `IsAnyCommandKind7`, hiding fighters near the camera (`HideNearMobs`), fog and shadows below the ground.
- **Other cameras:** Ssp attacks (`CameraSsp`), one set of cameras per screen (`CameraManager`), events (`CameraEvent`) and scouter (`CameraScouter`).

---

## 3. Rendering & Shaders (`crates/toki-render`)

### 3.1 Character & Stage Shaders — Game shaders at runtime, engine shader as fallback
- **The game's own shaders.** When the user's `data.cpk` holds `adam_shader/*.emz`, the loader reads them in place and each character and stage material runs its `.emm` technique (`TOON_UNIF_STAIN3_DFD`, `AGE_TOON_UNIF_HAIR_DFD`, `TOON_UNIF_EYE_MUT2_DFD`, ...): the Direct3D 11 bytecode is translated to WGSL on first use (`toki_formats::dxbc::wgsl`) and validated with naga. Nothing from the game ships with the engine. Set `TOKI_GAME_SHADERS=0` to use the engine shader instead. On the reference install 2302/2313 shaders and 3012/3024 technique pairs translate and validate (`toki-shaders`); the failures are GPU-particle shaders (structured buffers), compute shaders and one shader with an immediate constant buffer.
- **Translations are cached** (`toki_formats::wgsl_cache`), keyed by a hash of the bytecode and translation options, and dropped when `TRANSLATOR_VERSION` changes (raise it with any change to the generated WGSL). Native: `toki-toki-engine/shaders.wgslcache` in the user's cache folder (`TOKI_SHADER_CACHE` names another file; empty turns it off). Web: one IndexedDB record. First-use translation still runs on the main thread.
- **Lighting** comes from the stage's `.spm` (`toki_formats::spm`, `toki-render/src/lighting.rs`): fighter light, ambient and rim, stage light and ambient, fog, shadow settings. The fighters' light direction is stored in view space and turned by the inverse of the camera's view matrix every frame (`Scene::UpdateLightMatrix`), so fighters are lit from the camera's side whichever way they face. The light vector and eye position are given to the shaders in object space.
- **Constants** are filled by reflected variable name in `crates/toki-render/src/game_shader.rs`, from the decomp: matrices and a bone palette resized to the whole skeleton (`EmModel`), `.emm` `MatCol*` / `MatScale*` / `MatOffset*` over the driver defaults, per-character `DynToon` dynamic point lights (`LightingInterface::assignLightChara` + `DynToonLightInterface::ApplyShaderConstants`: `g_vColor0..2_PS`, `g_vParam3..5_PS`, and key-light direction shift when `max_lum > 0.2`), colour customisation off (`DynToonRenderingUnitEmtc::SetShaderParameter`), and `#ECF` fade colours (`EmShaderContext`).
- **Still defaults / unknown:**
  - Texture slots: `t0`-`t3` are the submesh's own textures in order, with their address modes and tiling (`EmMeshGroup::SetTexture`); `t1` is the DATA map, and `t2` of the hair shaders a mask that scales light, rim and specular. `t4` is the character's DYT. `t14` (`Texture_ImageSamplerTemp14`) is the shared DynToon point-light ramp (`data/lighting/cmn_toon/cmn.emb`, loaded via `LightingInterface::SetLightingResource`). `t15` is the stage's environment toon texture (`SceneEnvToonManager`: `data/lighting/environment/<CODE>.emb`, else `cmn.emb`).
  - Character sub-buffer draws (`g_mWV_VS_padding`, `g_vColor4_PS`, `g_vParam8-10_PS`) follow BAC type 0x17 (1.2, `crates/toki-render/src/sub_buffer.rs`). See-through fighters are drawn apart and laid over the scene: mode 1 before water and effects, mode 4 after them and their lights. Their glow factors go through the same second picture and blend as in the game. Mode 4 is still hidden by scenery in front of it and hides effects behind it; the game's last merge (`taskProcMergeCharaSubBufferFinal`) binds no depth buffer, so it does neither. None of the common, `_PLAYER` or skill `.bac` files uses mode 4. The outline pass (`CharaSubBufferEdgeLine`), figure draws (`g_vParam11-13_PS`; `Param11.w` is set to 1 to avoid a divide by zero), and statues are missing. A costume's own `ToonFlags` (`SetDefaultToonFlags`) are taken as 0; the quality level that sets them in battle is not traced.
  - `g_vColor12_PS` (`sp.glare_chara`), `g_vTone_PS` (`PS_MRT_GLARE`, `sp.glare` / `sp.glare_vfx`), `g_GlareCoeff_VS/PS` (`GlareCol*`), and per-material `g_bOutputGlareMRT_PS` (`Glare` flag) now drive the second MRT glare attachment (`Mrt Scene`).
  - `g_vUserFlag0_VS` is given the camera position, inferred from how the toon shaders use it; its producer is not found.
  - `.spm` fields with no known consumer: height fog and depth of field. Only the first `.spm` entry is used. DYT blending / `DynToonCustomColor` palettes are not ported yet.
  - The game renders in gamma space: textures are read without sRGB decoding, the scene image holds gamma-space colour, and the post pass (3.4) decodes it for an sRGB swapchain. Outlines are the DATA ink lines only (no separate edge pass yet).
- **Engine shader (`shaders/chara.wgsl`)**, used when a technique is missing or cannot be translated: decomp-backed inputs (DYT 8×4 layout, key light, rim light, `MatDif/MatSpc/SpcCoeff/SpcPower/RimCoeff/RimPower`) with an approximated combine.
- Bone palette: `MAX_BONES = 192` in a uniform buffer for both paths; verify whether any giant boss / merged costume exceeds 192 bones.

### 3.2 Stage Renderer (`crates/toki-render/src/stage.rs`, `stage.wgsl`) — Partial
- **Current state:** Above-ground stage materials run the game's own techniques with `.spm` light, ambient and fog, normal maps, the stage's environment cubemap, per-slot address modes and tiling, and the material state from `Eva::EmMaterial::BeginContext` (`AlphaBlend*`, `BackFace` / `TwoSidedRender`, `ZTestMask`, `ZWriteMask`, `AlphaTest`). The `U2_*` and `T1_*` techniques have no N·L term: light is baked into lightmaps and vertex colours.
- **Engine shader (`stage.wgsl`)** draws techniques that cannot run:
  - Instanced grass and props (`GI_*`, input `INSTDATA`) need instance data the loader does not build.
  - Skinned stage parts (`T1_C_W4_S_MTN`, `T1_C_L_SM_W`) need bone weights in the stage vertex and stage animation.
- **Needs reimplementation & accuracy check (`render_pass_x64/Game/Common/*`):**
  - Post-processing beyond bloom and colour correction (3.4): depth of field, radial blur.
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

### 3.3 VFX & Particles (`crates/toki-formats/src/{ers,aur,eepk,emp,etr,emo,ema,ecf}.rs`, `crates/toki-render/src/vfx/*`) — Partial
- **Ported (2D):**
  - Binary parsers reading assets directly in place from `orig/data.cpk`: `vfx_spec.ers` (`#ERS`), `aura_setting.aur` (`#AUR`), `.eepk` (`#EPK`), `.emp` (`#EMP`), `.etr` (`#ETR`), `.emo` (`#EMO`), `.ema` (`#EMA`), and `.ecf` (`#ECF`), plus `BAC Type 0x08` (`BacEffect`) and `Type 0x13` (`BacAuraEffect`).
  - General game-shader VFX renderer (`VfxSystem`) translating and executing the game's own techniques (`ParticleDecal`, `ParticleDecalPT`, `SoftParticleDecal`, `T1_VFX`, `T1_VFX_MTN`, `T1_VFX_MTN_REFRACT`, `T1_VFX_TRC_RI`, `ScreenRefract`, `ParticleRefract`), backed by live `SceneDepth` (`SamplerAlphaDepth`) and `SceneColor` (`SamplerCurrentScene`) captures before the translucent VFX pass.
  - Effect placement (`Effect::vf26` and following): bones, following, delays, the ground check, the end of an effect with its owner, near and far fading.
  - `#EMP` emitters, particles and their curves as in `xgcore/Eva/EmParticle*`; `#ETR` trails; `#EMO` with `.obj.ema` / `.mat.ema`; `#ECF` character color fades for each material. Materials are drawn in the game's order (`EmMaterial::setPriority`): those for the low-resolution picture last, and otherwise by blend type. Among equals particles come first, then objects and trails from far to near.
  - Rollback-safe `BattleVfxObserver` (never changes `toki-sim`): auras (`BTL_AURA`), the effects of moves (BAC types 0x08, 0x13, 0x1b) including the ones that stop or hold others, those of shots (`ShotVfxOwner`: at the head of a beam or along it, and where shots meet the stage), the three effects in the `#BDM` entry of a hit, Just Guard, and guard break. The packages that a fighter's moves, shots and hits name are loaded with the fighter, and so are those of its skills (`.eepk`). A shot that the prediction missed still shows its effects after a rollback.
  - Lights of effects (`PoolKind::Light`): `#EMA` light motions (`crates/toki-render/src/vfx/light.rs`) light the fighters through `DynToon` (`assign_light_chara`, measured at the chest bone, passed to the shaders in model space) and the stage through `SSPL` (`sspl.rs`, up to 15 lights, drawn after the effects, fighters masked out by stencil bit `0x80`). Compared with `Light.cpp`, `LightingInterface.cpp`, `SceneSSPLManager.cpp` and `Chara::ApplyLight`; the falloff also with the shader `SSPL_BB_RANGE_SQUARE_FAST_S2`. Differences from the game:
    - The game draws some materials (`LowRez`, `LowRezSmoke`), such as the ki in the hands of a Kamehameha, into a smaller picture; the engine draws them at full resolution, with sharper edges.
    - The game can light the stage at low resolution and blend the result; the engine always uses full resolution.
    - A light whose entry is still delayed is off. The game keeps it with the last value of a shared motion object, which is normally dark.
    - Distortion and low-resolution particles come after the light pass in the game; the engine draws all effects before it.
    - The filter that lights each half of a divided clash camera separately is left out with that camera.
- **Read from `xgcore.dll`**, because the decomp does not have the functions yet: the particle modifiers (`EmParticleAnimation::Apply`, 0x180048c30), the ribbons of particle type 0x203 (0x18004fe10 to 0x180054670) and the rings and cones of type 0x205 (0x180055ed0 to 0x180057fc0), both with their normals and tangents, and the short methods of type 0 (0x180049b10 to 0x18004a370).
- **Guesses:** the first matrix of children of the root (the game gives them none until the effect moves them), the distance check as an effect starts, and the wrap modes of `#EMP` textures (from XV2-Tools). `EmTraceEngine::animate` is not exact in the decomp yet; its odd extrapolation of looping linear curves is not copied.
- **Not checked** against the running game. The tests use made-up files.
- **Remaining follow-ups:**
  - `MassPtcl` GPU particles, and screen flashes.
  - Speed lines (`BTL_CMN:40/41`), limb trails, effects that last as long as a status, footprints and other decals, grass, the camera effect of a guard break, effects during pauses, and the limit on how many effects of a kind may run.
  - Of shots: the hold that waits for the fighter (`Effect::vf10`), the two skills whose effects take another up direction, and hiding them with their fighter.
  - Of the flags of a BAC effect: tilting (0x2), the versus screen (0x20), and who is in the recorded camera's view (0x10, 0x40). Effects of the stage also play over a void.

### 3.4 Post-processing (`crates/toki-render/src/post.rs`, `post.wgsl`, `glare.wgsl`) — Partial
- **Scene:** drawn into two offscreen gamma-space images, the picture itself and a picture of glow factors, so blending is in gamma space like the game's. A material writes glow factors when its `.emm` sets `Glare` and the pass has a glare target (`EmMaterial::BeginContext`): stage and fighters use `.spm` 0x190, effects 0x1a8, and fighters add 0x1bc. Fighters replace the factors behind them even where their colour blends (`CharaMaterialController`). Draws on the engine's own fallback shaders do not glow.
- **Bloom:** the decomp leaves the middleware (YEBIS) out, so the steps and numbers were read from `render_pass_x64.dll` with the settings the game passes. They are listed at the top of `post.rs`: bright pass with the tone curve undone, times the glow factors; five Gaussian levels from a 480 pixel wide picture; an equal sum times 0.035 and the `.spm` intensity (0x17c); screen blend over the scene. The `.spm` threshold (0x180) is a screen colour and is converted like the scene.
  - Not traced: how the scene is shrunk to 480 pixels (here the average of 16 taps, before the tone curve is undone) and what the blur reads past the edge of the screen (here the edge pixel).
  - Left out: the slight extra blur when the bloom is enlarged to the screen, and the remap factor (0x184), which is 1 in every stage.
  - Looked at with `toki-snap` (`--no-glare` turns bloom off): it lifts the stages `BFcel`, `BFten` and `BFice` by at most 2 of 255 on average and makes the aura `BTL_AURA:31` glow clearly. Not compared with footage of the same moment yet.
- **Colour matrix:** the last pass applies the stage's matrix from its `.spm` (0x11c-0x15c): saturation, scale, contrast, offset, colour temperature and tint, in the order of `sub_1800706d0` in `render_pass_x64.dll`.
- **Tone curve:** the game asks YEBIS for "premapped" extended Reinhard with exposure 1 and white point 32. Premapped means the curve is undone and redone around the effects, so at exposure 1 it shows only in the bright pass.
- **Checked** against the reference videos, which are on the Cell Games Arena (`BFcel`), with similar views but not the same camera: the lit arena floor and the 75th to 98th percentiles of each channel are within about 7 of 255. That was measured without bloom.
- **Missing:** depth of field (0x160), radial blur, output dithering, and the colour filter that events can set (`PostFxColorFilterState_Yebis`; off by default). The hue shift (0x118) is 0 in every stage and is not read.

---

## 4. Character Assets, Animation & Physics (`crates/toki-formats`)

### 4.1 Animation (`crates/toki-formats/src/{ean,esk}.rs`) — Partial
- **Current state:** Full `#EAN` bank parser (`Ean::parse`, all clips & frame/value formats `u8`/`u16`/`u32` and `u8`/`f16`/`f32`, `Translate`/`Rotate`/`Scale`/`Euler`), `AnimationSequencer` (looping/clamping, `EskMirror` mirroring, root-motion queries), `AnimationPose` blending (`Lerp`/`Overwrite`/`Add`), `AnimLayerBlender` cross-fading, `SkeletonAnimator::Visit` direct channel replacement, `ESK_SOLVER_MERGE` twist solvers, and `EmMotion` curve evaluators (`Constant`/`Linear`/`Hermite`) are implemented and verified against `xgcore/Eva` and `GOK.ean`/`CMN.ean`.
- **Playback:** the renderer shows the clip and frame that the sim's `MobAction` is at, from `CMN.ean`, the character's own `.ean`, or for a grab victim the attacker's (`play_action_clip_with_owner`).
- **Still needed:**
  - The layers beside the main one: face, eyes, lips and tail (`.fce.ean`, `.fce.lip.ean`, `CharaGaze`).
  - IK solvers (`ESK_SOLVER_IK`) and feet on the ground (`CharaIkBody` in the decomp).
  - `#EMA` is parsed (`ema.rs`) and used for effects, but not for stage objects or cutscene cameras.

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
- `SCD_*` bones (hair strands, Goku's obi, Vegeta's armor skirt, capes) are merged into the skeleton at their rest transforms (`compute_scd_bind_offset`) but do not simulate dynamic cloth/hair physics from `.scd` files yet. What is known about them: [SECONDARY_PHYSICS.md](SECONDARY_PHYSICS.md). The decomp now covers the loader and the per-frame update.
- `.fpf` (`FpfFile`, `FpfOperator`) is not parsed yet. It holds whole-body poses and eye values, not physics.

---

## 5. Stage Collision & Destruction (`crates/toki-formats/src/{collision,havok}.rs`, `crates/toki-sim/src/{stage_mesh,terrain}.rs`) — Collision done, destruction missing

- **Current state:** The `#FMP` collision section (collider trees, layers, Havok tagfile shapes, primitives) is read into world-space triangles. Fighters are capsules of the size in their `.bcs` (header `+0x3C` height, `+0x40` radius), pushed out of walls and ceilings, with the game's floor ray (mid-body to 200 m below the feet), 0.2 m ground contact and 60° slope limit. Solid means the layers the game's `CheckBg` filter hits. Every battle stage was checked by pushing a body in 32 directions on foot, level, up and down: none gets out (`toki-cpk collision [CODE]...`).
- **Stand-ins:**
  - The push-out is our own (deepest contact first), not Havok's character proxy. Walking up steps, corners and slopes may feel slightly different.
  - Fighter-vs-fighter Part 0 (`Chara`) capsule collision is implemented in `crates/toki-sim/src/chara_collision.rs` (team-agnostic, inverse-mass weighted with stage re-projection); per-character size scales (`0x14085c850`) and giant/alt `PhysVarChar` compound parts are not applied yet.
  - Walking off a ledge leaves the fighter in the air; the game's own ledge handling is not traced.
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
- **Audio:** Not started. BAC sound items are parsed and ignored; the decomp has `MobSound` and `Sound::System` (CRIWARE `.acb` / `.awb` / HCA decoding for SFX, voices, and BGM).
- **Battle HUD (`HudCockpit`):** Plain text only (`toki-render/src/hud.rs`): the player's HP, ki and stamina in the top left, and the target's in the top right while locked on. While the skill button is held, the bottom right shows the skill on each button. The debug text also shows the combo. Not started: the game's look and the rest of its parts (HP/Ki/Stamina gauges, character portraits, lock-on target indicator, skill palette, combo/damage counter, timer, Ready/Go).
- **Web & Native UX:** Loads a hardcoded matchup (`GOK_000` vs `VGT_000`) with a minimal dev HUD. The stage can be picked from a plain dropdown (web) or stepped through with PageUp/PageDown (desktop); it starts on the Cell Games Arena (`BFcel`). Stage names are a table in `toki-formats/src/stage_list.rs`, because the game's name files are not in `data.cpk`. A real stage select screen, character/costume selection and an input remapping screen are not implemented yet.

---

## 7. Tests and tooling

- **What the tests cover:** 379 tests, all passing on `07365e4`. The combat tests use made-up actions, since no game file may be in the repository. They prove that the rules do what their author meant, not that this is what the game does.
- **CI:** pull requests test and lint the whole workspace, build the web bundle and check that the Windows build compiles (`checks.yml`), next to the `toki-sim` and `toki-net` determinism checks (`determinism.yml`). CI has no game files, so it can't catch a wrong picture.
- **Checks with real files** need Jerry's PC: `toki-cpk moves`, `toki-cpk hitboxes`, `toki-cpk collision`, `toki-snap`.
- **No record of a try:** online play between two machines with real game files. ARM is not in CI.
- **Out-of-date source comments:** the header of `mob_action.rs` (which item types run), and the combo note in `camera_system.rs`.

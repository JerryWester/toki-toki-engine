# Planning: next steps

What to do next in toki-toki-engine, and in which order.
[PLACEHOLDERS.md](PLACEHOLDERS.md) has the details of what exists, what is a
stand-in and what is known to be wrong. Update both when an item lands.

Rewritten December 26, 2026, after an audit of engine `2e8d190` and decomp
`2b970ba9`.

## How to read this

- Work is grouped into tiers. Items in one tier don't depend on each other,
  so several agents can take them at the same time. An item says which earlier
  items it needs.
- **Item names are permanent.** 2B stays 2B when it moves to another tier,
  because code comments, PRs and other docs refer to it. New items get new names.
- "Done when" is what has to be true before an item leaves this file.

## Ground rules

- **Accuracy bar.** With the homebrew options off, ideally even the most
  discerning player can't tell the engine from the real game. Where the two
  differ, match the game.
- **Port, don't invent.** Sources, in order: `DBXV2.exe` and the decomp
  (`JerryWester/dbxv2_slop_decomp`), then eternity_common and XV2-Tools. If the
  game's code for something is not available, use the simplest stand-in and list
  it in `PLACEHOLDERS.md` as a guess. "Written" in the decomp does not mean
  byte-exact, so check the unit's notes.
- **Rollback.** The end goal is online 1v1. `toki-sim` must stay deterministic
  ([DETERMINISM.md](DETERMINISM.md)). Every new state field goes into
  `Checksum`. A per-player option that the sim reads goes into
  `toki_net::Controls` ([NETCODE.md](NETCODE.md)). Effects, sound and the HUD
  only read the sim, and must cope with it jumping back a few frames.
- **Don't assume two sides.** More fighters and teams may come later. New
  targeting, damage and lock-on code asks "is this fighter an enemy of that
  one?", not "who is the other fighter?". Two-team battles must still match the
  game. This is a rule for new code, not a task. What assumes two today: `Team`,
  the hit layers in `hit.rs`, the spawn markers in `init_positions`, the single
  `lock_on_target`, and `toki_net::PLAYERS`.
- **No game data in the repo.** Each contributor supplies their own copy.
  Jerry's exe, `data.cpk` and reference videos are in his local `orig/` folder.
  Read them only on his machine, never copy them out, and report derived values
  only (ids, speeds, offsets). Decomp work follows that repo's `AGENTS.md`.
- **Each PR:**
  - `cargo test --workspace`, clippy on the crates you touched, and
    `cargo check -p toki-app` for wasm32 and windows-msvc.
  - If the sim changed, compare debug and release `sim_trace` output.
  - Run `rustfmt --edition 2024` on the files you changed only; `cargo fmt`
    reformats the whole repo.
  - Say what was compared with the decomp, what was compared with the running
    game, and what is a guess.

## Where things stand

The first plan's Tier 1 is done, apart from the leftovers named here.

| Item | State | What is left |
|---|---|---|
| 1A Movement | Merged, playtested once ("very accurate") | Compare with the reference videos; see 1H |
| 1B Hit detection | Merged | Attack-against-attack hits, see 2G |
| 1C Battle camera | Merged, Jerry: "can't tell any difference from in-game" | Skill and scene cameras, see 2C |
| 1D Stage lighting and look | Merged | See 1J |
| 1E Costume assembly | Merged | Colours, body scales, accessories, see 1J |
| 1F Stage collision | Merged | Destruction, see 3F |
| 1G Rollback sessions | Merged for desktop | No record of a try between two machines; web on hold |
| 2A Damage, reactions, grabs | Merged and corrected (PR 45), not playtested | See "Finish first", then 2F and 2G |
| 2D Effects | Merged and reworked (PR 45), not playtested | See "Finish first"; leftovers in `PLACEHOLDERS.md` 3.3 |

The decomp has moved too. The game code behind projectiles (2B), secondary
physics (2E), character stats (2F), the CPU opponent (3B) and the battle intro
(3A) is now written there, so none of them waits for decomp work. Parts of it
are not byte-exact yet.

---

## Finish first

These touch code that most later items build on.

1. **Playtest the corrected 2A and 2D** (PR 45). The damage and effects code
   now follows the decomp. Jerry's first look found one regression, fighters
   pushed out of range in combos, which is fixed.
   - **Done when** Jerry has seen it in play and what he finds is fixed.
2. **The four open PRs.** Each needs the corrections from the review.
   - **38** (ceiling hits and homing) stands alone, but touches the same sim
     files as the corrections, so land it after them.
   - **44** (bloom), **43** (lights from effects) and **42** (vanish slicing)
     conflict with each other and with the 2D rework. Suggested order after the
     rework: 44 first, because it changes the render targets, then 43, then 42.
   - The bloom in 44 follows the middleware in `render_pass_x64.dll`
     (`PLACEHOLDERS.md` 3.4); compare it with footage.
   - The timing in 42 needs `MobAction::vf33` (see the decomp list below).

---

## Tier 1: start now, all in parallel

### 2B-1. Load skills
- Read which skills a costume has (`CustomSkillFile` in the decomp's
  `CharaParamFiles.h`: four supers, two ultimates, evasive, ki blast, awaken).
- Load each skill's BCM, BAC, BDM, EAN and camera files into the empty
  slots of `BcmSet` and `BacSet`. Skill actions start at 1500 + 100 per slot.
- Fix `patch_bcm_skill_offsets` first (`PLACEHOLDERS.md` 1.3): it shifts one of
  the seven action ids the game shifts.
- **Done when** Goku and Vegeta can use their melee supers and evasives in
  play, and `toki-cpk moves` runs them.

### 2B-2. `#BSA` parser
- The layout is in the decomp's `Battle/Shot/ShotVfxOwner.h`.
- **Done when** a `toki-cpk` check reads every `.bsa` file in `data.cpk`.

### 2F. Character stats
- Port `SpecParamSystem::SetupStats`: HP, Ki, stamina, attack, defense and
  regeneration from the `.psc` file. Every fighter has the same made-up numbers today.
- Super Souls and equipment can wait; keep a place for their modifiers.
- **Done when** damage numbers and gauge lengths agree with the game for
  Goku and Vegeta.

### 1H. Movement and animation leftovers
Small and independent of each other. Details in `PLACEHOLDERS.md` 1.1, 1.2 and 4.1.
- Use the blend times that BAC animation items carry, not a fixed 0.1 s.
- Take EAN types 21 and 22 off the main layer.
- Check the root motion flags against the decomp's `Chara.cpp`.
- Idle in `ShootingFw` with a target, guard dash and run, and the remaining
  type 0x0f functions, starting with those that Goku and Vegeta use.

### 2E. Secondary physics
- `.scd` hair, belts, skirts and capes. Drawing only, so it need not be
  deterministic. Layout and build order:
  [SECONDARY_PHYSICS.md](SECONDARY_PHYSICS.md).
- **Done when** Goku's belt and hair move like the game's.

### 3C. Battle HUD
- HP, Ki and stamina gauges, lock-on marker, combo counter; the skill palette
  after 2B-1. The numbers it needs are in the sim since 2A.
- The game's HUD is in `.iggy` files, which need a proprietary player. Start
  with the engine's own drawing that copies the layout.

### 3D. Audio
- Decode CRIWARE `.acb` / `.awb` / HCA, then play BAC sound items, voices and
  music. Nothing else waits for it, but a silent game is hard to judge.
- A rollback must not play a sound twice.

### 1I. Test every crate before merging
- Pull requests only test `toki-sim` and `toki-net` today. Add `toki-formats`,
  `toki-render` and `toki-app`, plus the wasm32 check, to CI.

### 1J. Rendering leftovers
Independent of each other. Details in `PLACEHOLDERS.md` 3.1, 3.2, 3.4 and 4.2.
- Costume colours, body scales, accessories and scouters. Created characters
  need them; most of the roster does not.
- Instanced grass, skinned stage parts, depth of field, face and eye animation.

---

## Tier 2: after the items each one names

### 2B-3. Projectiles (needs 2B-1 and 2B-2)
- Port `Shot::Manager`, `Runtime`, `Actor` and `BsaRunner` as sim state:
  spawning from bones, homing, beams, multi-hit volumes, stage contact,
  clashes, deflection. Basic ki blasts come first, then beams.
- Effect packages of skills come with it (2D).
- **Done when** ki blasts and one beam super work for Goku and Vegeta, and
  `SyncTest` passes with shots in flight.

### 2C. Skill and finisher cameras (needs 2B-1)
- Recorded cameras of skills (kind 5), then camera scenes for finishers.

### 2G. Remaining reactions and clashes (needs the 2A corrections)
- Two attacks meeting, Dokabaki, throw techs, and the missing states
  (`Taiyou`, `Shock`, `Sleep`, `Paralysis`, `TimeStop` and the rest in
  `PLACEHOLDERS.md` 1.1). The status effects can only be tried once 2B-1 gives
  a skill that causes them.

### 3A. Battle flow (Ready/Go and results need 3C)
- `DemoBegining` (intro, Ready/Go), KO, round end, `DemoResult`, rematch. Today
  a KO ends nothing.
- A character and costume select can come with it; the matchup is fixed.

### 3F. Stage destruction (needs the 2A corrections)
- `NeStageBreak`, breakable objects and the debris chunks (`PLACEHOLDERS.md`
  section 5). What is broken has to be sim state.
- The code that throws the debris is not decompiled.

---

## Tier 3: needs most of Tier 2

- **2H. Transformations** (needs 2B-1 and 2F): awoken skills, part swaps, stat
  changes, auras.
- **3B. CPU opponent** (needs 2B-3): `BattleAI` and the `AIBehavior` classes,
  with the `.bai` and `.amk` files.
- **3E. Online 1v1, full battles** (needs 2B-3 and 3A): try it between
  two real machines early, since that needs nothing new. Then rematches,
  comparing both sides' game files in the lobby, and player 2's lock-on (on
  hold, below).

---

## On hold

Jerry put these aside. Don't start them unasked.

- **Lock-on per fighter** (`MobTarget`, `PLACEHOLDERS.md` 1.7). Until then,
  player 2's lock-on button does nothing online.
- **Online play in the browser**, and a server for invite codes and
  matchmaking.
- **A camera step per drawn frame.** The game does this; the engine stays at 60
  steps a second for now.

---

## Decomp targets that would help

Only what is not written there yet and that the engine needs. Everything here is
in `DBXV2.exe` unless noted. Search the claims before starting.

| Function | Needed for |
|---|---|
| `xgcore.dll`: `EmParticleAnimation::Apply` 0x180048c30 | Particle modifiers (2D). The engine follows the DLL already for this row and the three below; writing them in the decomp lets others check it |
| `xgcore.dll`, node type 0: `Initialize` 0x180049b10, `Update` 0x180049cb0, short update 0x180049f10, place 0x18004a070, `Reset` 0x18004a280 | Particles that draw nothing (2D) |
| `xgcore.dll`, ribbons (type 0x203): `Initialize` 0x18004fe10, `Finalize` 0x180050000, `Update` 0x180050010, short update 0x180050470, 0x180050820; `SetVertices` 0x180050910, 0x180050e40, 0x180051520, 0x180051e70, 0x1800526d0, 0x180053010; area 0x1800539c0, points 0x180053b40, 0x180053b80, 0x180053bf0, 0x180054410, normals 0x180054500 | Trails of particles (2D). `config/xgcore/symbols.txt` names many of these `EmRandom::vf...` by mistake |
| `xgcore.dll`, rings (type 0x205): `SetVertices` 0x180055ed0, 0x1800560b0, 0x1800564c0, 0x1800569b0, 0x180056e30, 0x180057380; axes 0x180057940, 0x180057a70, 0x180057c60 | Rings, cones and tubes of particles (2D). Same wrong names in `symbols.txt` |
| `0x140100b70`, `MobAction::vf33` | Timing of vanish slicing (PR 42) |
| `0x1400f5790` | Which skill actions `MobAction` treats specially (2B-1) |
| `0x1402775e0`, `0x140275b10`, `0x140274e80`, `0x140277850` | Debris chunks (3F) |
| `0x140268640`, `0x1402680c0` | When map objects are drawn, such as the mirror scenery |
| `0x1400cfe80`, `Mob::vf44` | Which flags hide the effects of a fighter. The engine follows the exe already |
| `0x1400bdc80`, `0x1400bde60` | How a BAC animation item gives its clip a blend start and rate. The engine follows the exe already |

---

## Needs Jerry

Only checks against the running game can settle these.

- Movement next to the reference videos in `orig/` (1A), and charged heavies
  and turn-arounds in play.
- Hits, guards, grabs, knockback and effects, once the corrections are in.
- The right stick of the 8BitDo pad (fixed in PR 23, not confirmed).
- Online play between two PCs with real game files.

## Tools

- `toki-cpk` (`moves`, `hitboxes`, `collision`, `stages` and more), `toki-snap`
  (draws a stage or effect to an image) and `toki-shaders` (checks the shader
  translation) read `data.cpk` in place.
- Jerry's machine has no Rust in its VM and no GPU there. Build in the cloud
  container and run only static binaries there. The game data is at
  `$HOME/mnt/toki-toki-engine/orig/` in the VM, read-only.

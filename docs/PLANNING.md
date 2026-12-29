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
  the hit layers in `hit.rs`, the spawn markers in `init_positions`, and
  `toki_net::PLAYERS`.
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
| 1A Movement | Merged, playtested once ("very accurate") | Compare with the reference videos; see 1H for small leftovers |
| 1B Hit detection | Merged | Attack-against-attack hits, see 2G |
| 1C Battle camera | Merged, Jerry: "can't tell any difference from in-game" | Skill and scene cameras, see 2C |
| 1D Stage lighting and look | Merged | See 1J |
| 1E Costume assembly | Merged | Colours, body scales, accessories, see 1J |
| 1F Stage collision | Merged | Destruction, see 3F |
| 1G Rollback sessions | Merged for desktop | No record of a try between two machines; web on hold |
| 2A Damage, reactions, grabs | Merged and corrected (PR 45), not playtested | See "Finish first", then 2G |
| 2D Effects | Merged and reworked (PR 45), not playtested | See "Finish first"; leftovers in `PLACEHOLDERS.md` 3.3 |
| 2F Character stats | Ported, level 199 only, matches the game for Goku and Vegeta (Jerry) | Equipment, choosing a level; buffs of skills are in, see `PLACEHOLDERS.md` 1.10, and the simpler Super Souls, see 1.12 |

The decomp has moved too. The game code behind projectiles (2B), secondary
physics (2E), character stats (2F), the CPU opponent (3B, ported) and the
battle intro (3A) is now written there, so none of them waits for decomp work. Parts of it
are not byte-exact yet.

---

## Finish first

These touch code that most later items build on.

1. **Playtest the corrected 2A and 2D** (PR 45). The damage and effects code
   now follows the decomp. Jerry's first look found one regression, fighters
   pushed out of range in combos, which is fixed.
   - **Done when** Jerry has seen it in play and what he finds is fixed.
2. **Playtest 38, 44, 43 and 42** (ceiling hits and homing, bloom, lights from
   effects, vanish slicing). All follow the decomp and the game's binaries, but
   have only been checked with tests and still pictures.
   - The bloom follows the middleware in `render_pass_x64.dll`
     (`PLACEHOLDERS.md` 3.4); compare it with footage.
   - **Done when** they have been seen in play and what turns up is fixed.

---

## Tier 1: start now, all in parallel

### 2B-1. Load skills
- Written: every costume's skills are read and loaded into the slots of
  `BcmSet` and `BacSet`, and the skill menu shows their names
  (`PLACEHOLDERS.md` 1.5). `toki-cpk skills` lists and checks them, and
  `toki-cpk moves` runs them: Goku's and Vegeta's melee supers hit and go on
  into their follow-ups, and their evasives work out of a hit.
- Awoken skills come with 2H.
- **Done when** they have been seen in play.

### 2B-3. Projectiles
- Written: `toki-sim/src/shot.rs` ports the game's shots from the decomp: ki
  blasts, homing, beams, multi-hit volumes, stage contact, clashes and
  deflection, with the effect packages of skills. With the real files Goku's
  and Vegeta's ki blasts, Goku's Kamehameha and Vegeta's Final Flash work, and
  `SyncTest` passes with shots in flight. Gaps are in `PLACEHOLDERS.md` 1.5.
- **Done when** they have been seen in play.

### 2F. Character stats
- Done from the game's files, at level 199: gauges, recovery, attack, defence
  (`PLACEHOLDERS.md` 1.1). Equipment and a level to choose are left; Super Souls
  have the simpler conditions and effects (1.12).
- Buffs that skills give for a while are in (`PLACEHOLDERS.md` 1.10), and are
  what transformations (2H) and Super Souls build on.
- Health, ki, stamina and Goku's light string damage agree with the game
  (Jerry, December 26).

### 1H. Movement and animation leftovers
Small and independent of each other. Details in `PLACEHOLDERS.md` 1.1, 1.2 and 4.1.
- Done: blend times, EAN types 21 and 22, the root motion flags, the
  `ShootingFw` idle, and the type 0x0f functions that Goku and Vegeta use in a
  1v1, apart from three.
- Left: darkening the stage (functions 0x23 and 0x24) and the time scale of
  shots (0x26).
- Guard dash and guard run turned out to belong to one transformation: see 2H.
- **Done when** Jerry has seen idling in the air and side steps in play.

### 2E. Secondary physics
- `.scd` hair, belts, skirts and capes. Drawing only, so it need not be
  deterministic. Layout and build order:
  [SECONDARY_PHYSICS.md](SECONDARY_PHYSICS.md).
- **Done when** Goku's belt and hair move like the game's.

### 3C. Battle HUD
- Done: the health, ki and stamina bars with the game's art, and the exact
  numbers (`toki-render/src/gauge.rs`), the player's portrait, the lock-on
  cursor (`lock_cursor.rs`), the skill palette (`skill_palette.rs`), the
  combo counter (`combo_counter.rs`) and the scouter's readings (`scouter.rs`).
- Next: the battle timer and Ready/Go, which need the rules of a match first.
- The game draws most of its battle HUD from `.ems` sprite layouts and `.emb`
  textures in `data1.cpk`, which `toki-formats/src/ems.rs` reads. `.iggy` files
  are for menus, the result screen, cut-ins and fonts. `toki-cpk ems PATH` lists
  a layout (with `TOKI_CPK` set to `data1.cpk`).

### 3D. Audio
- Done: the sounds, voices and music of a battle (`toki-audio`). A rollback
  plays nothing twice. What is missing: `PLACEHOLDERS.md` 6.
- Next: Jerry compares it with the game, because all recordings in `orig/` are
  silent. Then the reverb of the music, if the difference can be heard, and a
  menu for the volumes (3G).
- Voices need `data0.cpk` beside `data.cpk`. The browser version has none.
- `toki-cpk sounds` checks every sound file, `toki-cpk sounds BANK` lists a bank,
  and `toki-cpk bac` shows when a move plays which cue.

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

### 2C. Skill and finisher cameras (needs 2B-1)
- The recorded cameras of skills (kind 5) are loaded and run since 2B-1; compare
  them with the game. Then camera scenes for finishers.

### 2G. Remaining reactions and clashes (needs the 2A corrections)
- Two attacks meeting, Dokabaki, throw techs, and the missing states
  (`Taiyou`, `Shock`, `Sleep`, `Paralysis`, `TimeStop` and the rest in
  `PLACEHOLDERS.md` 1.1). Skills that cause the status effects can be
  used since 2B-1.

### 3A. Battle flow (Ready/Go and results need 3C)
- Battles have the sequences before and after the fight (`toki-sim/src/demo.rs`),
  and a menu with a rematch after them. Training mode has neither.
- Missing: the battle timer, the results screen, and the sequences that begin
  quests (`PLACEHOLDERS.md` 1.6). Jerry doesn't want the loading screen with
  the portraits.

### 3F. Stage destruction (needs the 2A corrections)
- `NeStageBreak`, breakable objects and the debris chunks (`PLACEHOLDERS.md`
  section 5). What is broken has to be sim state.
- The movable props too: Hell's floating beans and the asteroids in the space
  stages ([STAGE_PROPS.md](STAGE_PROPS.md)). Jerry chose to keep them for this item.
- The code that throws the debris is not decompiled.

---

## Tier 3: needs most of Tier 2

- **2H. Transformations**: in, see `PLACEHOLDERS.md` 1.11 for what is left. Of these
  the largest are the guard dash and guard run (states 0x0b and 0x0c), which
  only the running transformation of kind 11 has.
- **3E. Online 1v1, full battles** (needs 2B-3 and 3A): try it between
  two real machines early, since that needs nothing new. Then rematches
  and comparing both sides' game files in the lobby.

---

## Later, in this order

Jerry wants these eventually. Don't start them unasked.

### 3G. In-engine menu system
- The desktop version starts with the mode select (`toki-app/src/modes.rs`), in
  the panels of the options and over the loading screen, without music (Jerry).
  It only has what works: training, a 1v1 against the computer, a quick match
  ([MATCHMAKING.md](MATCHMAKING.md)), a direct connection to another player,
  options and close.
- Training and the offline battle go on to the game's character and stage select
  (`select.rs` in both crates). What is left out is in `PLACEHOLDERS.md`,
  section 6. The browser version has no `data1.cpk`, so it has none.
- The pause menu (`toki-app/src/pause.rs`, drawn by `toki-render/src/menu.rs`)
  has resume, restart, the training settings, options, the ways back
  to the character select and to the mode select, and close.
  The options (`options.rs` in both crates) have the game's pages for controls,
  camera and volumes, and save them. The homebrew options are set with
  environment variables.
- Needed: screens with lists, buttons, values and text entry, a way to go back,
  and control by pad and keyboard, on the desktop and in the browser.
- Next screens: the rest of the options, and the rest of the modes. Jerry's
  layout for them (Dec 28, 2026):
  - Training.
  - Battle: offline, with teams, who plays each fighter and homebrew settings;
    and online, with a quick match (1v1 with anybody whose connection is good
    enough, no homebrew), creating a lobby and searching for one. Lobbies have
    the settings of offline battles. Unlike in the game, two players on one
    machine can play online against others.
  - Parallel Quests, Expert Missions and so on, without rewards but with the
    game's ranks.
- A battle over a direct connection is Goku against Vegeta on the default stage
  until the two sides can tell each other their choices before they load.
- The options need a choice of which buttons the hints show. They stay with that
  choice, unlike in the game, where they follow the last used device. Until then
  they are the Xbox pad's (`Hint` in `menu.rs`). `COMMAND_en.emb` has the
  pictures of every key, the mouse, and Xbox, PlayStation and other pads.
- Menus stay out of `toki-sim`. What a player picks reaches the sim only when a
  battle is set up, and online both sides must get the same picks.
- The game's own menus are `.iggy` movies with ActionScript in `data1.cpk`.
  `toki-formats/src/iggy.rs` reads their timelines and
  `toki-render/src/movie.rs` plays them; the scripts are not run, so each screen
  repeats in Rust what its script does. The select screens work that way. The
  pause menu and the options are older and draw the pictures of the movies
  themselves (`CMN_MENU_BATTLE_en.iggytex`). The browser version has no
  `data1.cpk`, so it needs plain boxes.
- **Done when** a battle can be set up and started without environment variables.

### 3H. CaC builder (needs 3G, and the costume colours, body scales and accessories of 1J)
- Make created characters (CaCs) and use them in battle. The engine has none yet.
- Looks: race, body type, colours, and costume parts and accessories chosen
  piece by piece. The part sets come from `.bcs` files (1E).
- Fighting: a choice of skills (today they come from the costume, 2B-1), and
  attribute points and equipment, which 2F leaves out.
- HUD portrait: the game draws a CaC's portrait live from the model
  (`0x1402900c0` picks out character numbers 100 to 109). The rest of the roster
  uses pictures from the game's files.
- Online, a CaC has to be sent to the other side before the battle.
- Open: whether it should also read CaCs from the game's save file.
- **Done when** a CaC made in the engine can fight a battle with its own look,
  skills and stats.

---

## On hold

Jerry put these aside. Don't start them unasked.

- **Online play in the browser**, and invite codes.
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
| `0x140100b70`, `MobAction::vf33` | Vanish slicing (ported in `sub_buffer.rs` from the exe; the decomp still lacks it) |
| `0x140262520`, `0x140261050`, `0x1402611b0`, `0x140261260`, `0x140260ba0`, `0x140261310`, `0x1402900c0` | How the files of skills are named. The engine follows the exe already (2B-1) |
| `0x14016caf0`, `0x14016cd30` | Loading the files of skills (2B-1) |
| `0x1400f5790` | Special case for some actions of the skills `HPE` and `HPC` (not in the engine) |
| `0x1402775e0`, `0x140275b10`, `0x140274e80`, `0x140277850` | Debris chunks (3F) |
| `0x140268590`, `0x140267030`, `0x14026ce10`, `0x14026ceb0`, `0x14026c850`, `0x14026c9a0`, `0x14026ae80`, `0x14026d850` | Movable props and what happens when an object breaks (3F) |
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
- `toki-battle-snap` plays a button script with the real fighters, stage and
  effects and saves pictures of the ticks you ask for, without a window:
  `toki-battle-snap orig/data.cpk out.png --script "10:full 8:super1 200" --ticks 75 --distance 20`
  is Goku's Kamehameha 30 frames after the beam appears. With `out.wav` it saves
  what the battle sounds like up to the last tick; `RUST_LOG=toki_audio=debug`
  names every cue.
- Jerry's machine has no Rust in its VM and no GPU there. Build in the cloud
  container and run only static binaries there. The game data is at
  `$HOME/mnt/toki-toki-engine/orig/` in the VM, read-only.

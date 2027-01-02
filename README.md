# Toki-Toki Engine

A Rust + WebGPU + WebAssembly reimplementation of **Dragon Ball Xenoverse 2**'s battle system. Very early in development.

## Disclaimer

This project is primarily being developed by various AI agents. The decompilation this project references as a base is primarily done through prompting AI agents. If these facts bother you, you're free to not engage with this project.

Additionally, this project requires that you supply data files from Xenoverse 2's PC release. As always, [please support the official release](https://store.steampowered.com/app/454650/).

See [docs/PLACEHOLDERS.md](docs/PLACEHOLDERS.md) for a living audit of placeholder subsystems and accuracy gaps relative to Xenoverse 2. [docs/PLANNING.md](docs/PLANNING.md) says what comes next.

## Workspace Layout

```text
toki-toki-engine/
├── crates/
│   ├── toki-formats/   # Pure-Rust XV2 binary parsers (CPK/@UTF/CRILAYLA, NSK/ESK/EMD, EMB/EMM, DDS)
│   ├── toki-sim/       # Deterministic 60Hz battle simulation (rollback-ready; see docs/DETERMINISM.md)
│   ├── toki-matchmaker/ # Server that finds opponents for a quick match (see docs/MATCHMAKING.md)
│   ├── toki-net/       # Rollback sessions for online 1v1, on GGRS (see docs/NETCODE.md)
│   ├── toki-render/    # Cross-platform WebGPU (wgpu) cel-shaded & stage renderer
│   ├── toki-audio/     # Sound decoding, mixing and the sounds of a battle
│   ├── toki-app/       # Native desktop binary + wasm-bindgen browser library
│   ├── toki-tools/     # Read-only CPK inspector (`toki-cpk`, never extracts files)
│   └── toki-updater/   # Downloads the newest build from GitHub and starts it
├── web/                # Vite + TypeScript web shell & in-place `data.cpk` loader
└── orig/               # Local game assets (e.g., data.cpk — gitignored, read in place)
```

## Prerequisites

- **Rust** with the `wasm32-unknown-unknown` target (`rustup target add wasm32-unknown-unknown`)
- **wasm-pack** (`cargo install wasm-pack` or `cargo binstall wasm-pack`)
- **Node.js** (v20+) & **npm**

## Development Commands

### Downloadable content
The character and stage select offers the downloadable characters, costumes and stages that you own on Steam. For that, sign in to Steam's store in a browser, open <https://store.steampowered.com/dynamicstore/userdata/>, and save the page beside `data.cpk`, under any name that ends in `.json`, `.txt` or `.html`. The engine reads only which packs of the game are in it, and sends nothing anywhere. The page lists everything on your account, so don't share it. Without it, only the base game is offered.

### Created characters
"Create Character" in the mode select makes characters of your own: race and gender, name and voice, body, face, colors, equipment, skills and attribute points, on pages beside each other. The first place of the character select switches between the game's characters and yours.

Each one is an `.excac` file, the format that the Xenoverse 2 Save Editor exports, in `%APPDATA%\toki-toki-engine\characters` (Linux: `~/.config/toki-toki-engine/characters`). To bring in a character from the game, export it with the save editor and drop the file on that menu, or copy it to the folder. `TOKI_CHARACTERS` names another folder. There is no limit to how many you can have. New ones start with the game's own defaults for their race.

- **Colors:** `Q` / `E` (LB / RB) go from the game's palette to sliders and back. `X` sets the default color.
- **Attributes:** type a number on a row, or hold left or right.
- **Lists of clothes, Super Souls and skills:** `F` (Y on a controller), or a click on the bar above the list, searches them by name.
- **Skills:** a panel on the right shows the selected skill used once on Goku, with what it does below.
- **Preview battle:** `F` (Y on a controller) on the Skills page starts training against Goku with the character as it is now, saved or not, and all skills of the selected preset. `Escape` (Start) goes straight back to the same place.

Loading a character that was made here into the real game has not been tried. Created characters need `data1.cpk`. They can fight online too, as long as they have nothing that the game does not allow ([docs/MATCHMAKING.md](docs/MATCHMAKING.md)).

### Run native desktop build
Starts with the mode select: training, a battle against the computer or a parallel quest (ten so far), which go on to the game's character and stage select, or a battle against another player ([docs/MATCHMAKING.md](docs/MATCHMAKING.md), [docs/NETCODE.md](docs/NETCODE.md)). Everything is read directly from `data.cpk` and `data1.cpk` in place (without unpacking). They are looked for in `orig/`, then in `../cpk/` and `cpk/`, from the folder that the game is started in; the first folder with a `data.cpk` is used for all files. `TOKI_CPK` names a `data.cpk` anywhere else. Without `data1.cpk` it loads Goku against Vegeta on the Cell Games Arena (`BFcel`). In a battle, `PageUp` / `PageDown` step through the other stages; set `TOKI_STAGE` to a stage code to skip the menus and start there (`cargo run -p toki-tools --bin toki-cpk stages` lists them).
```bash
cargo run -p toki-app --bin toki-desktop
```

On Linux, sound needs the headers of ALSA (`libasound2-dev` on Debian and Ubuntu) and a feature. Without it, the game builds without sound:
```bash
cargo run -p toki-app --features linux-devices --bin toki-desktop
```

The battle has sound; voices need the game's `data0.cpk` beside `data.cpk`. `M` mutes it, and [docs/CONTROLS.md](docs/CONTROLS.md#sound) has the volumes.

Set `TOKI_SUPERS` to numbers of supers, separated by commas, to give your own fighter these from the first slot on, whoever it is. `204,1240` are "Fighting Pose K" and "Do or Die". `TOKI_ULTIMATES` does the same for the ultimates: `303` is "DUAL Dead End Rain", which needs an ally. `TOKI_AWOKEN` is for the awoken skill: `5` is Kaioken, `9` Super Saiyan 3 and `2320` The Power to Overcome (for created characters; `toki-cpk skills forms` lists them with the characters that have looks for them). `TOKI_SUPER_SOUL` gives it another Super Soul: `102` is "Time to go all out!", and `toki-cpk souls` lists all of them. These are ways to try what no character on the select screen has, and do nothing online or with replays. `cargo run -p toki-tools --bin toki-cpk skills CODE` shows the numbers in the file names of a character's skills.

Set `TOKI_REPLAY` to a file name to record the battle, and run it again to play it back ([docs/REPLAYS.md](docs/REPLAYS.md)).

### Download a build
Every push to `main` builds the game for Windows and Linux and puts it into the [nightly release](https://github.com/JerryWester/toki-toki-engine/releases/tag/nightly) ([builds.yml](.github/workflows/builds.yml)). Download `toki-updater` for your system from there and put it in the `bin` folder of the installed Xenoverse 2, or in the folder above. On Linux, make it executable (`chmod +x`) and start it from a terminal to see what it does.

The updater downloads `toki-desktop` into its own folder if there is a newer one, updates itself, and starts the game. If that fails, it says why and waits, and the game stays as it was. `--no-start` only updates. It touches no other files: settings, created characters and replays are in the folders of your user account. It replaces any `toki-desktop` beside it, also one that you built yourself.

The game finds the `cpk` folder of Xenoverse 2 by itself in these places. It can also start from a folder that holds `orig/`, or with `TOKI_CPK` set to the path of `data.cpk`. The Linux build needs glibc 2.35 or newer, and Vulkan or OpenGL drivers.

For any other branch, use **Run workflow** under **Builds** in the Actions tab, signed in to GitHub. Its files are on the page of the run, under **Artifacts**.

### Build WASM and start the Vite web dev server
Click **Select orig/data.cpk** and pick the file, then choose a stage from the **Stage** dropdown in the HUD — only the required byte slices are read in memory via `File.slice()`.
```bash
cd web
npm install
npm run build:wasm
npm run dev
```

Open the local URL shown by Vite in a WebGPU-capable browser, and choose "Open Data Files" in the menu. Select `data.cpk`, `data1.cpk` and, for voices, `data0.cpk`. For your downloadable content, also select the page saved from Steam (see above). Chromium-based browsers remember them for the next visit, and Firefox should too with the extension [File System Access](https://addons.mozilla.org/firefox/addon/file-system-access/).

### Run tests
```bash
cargo test --workspace
```

### Production web bundle
```bash
cd web
npm run build:all
```

Every push to `main` builds this bundle and deploys it to GitHub Pages via `.github/workflows/pages.yml` (it can also be run by hand from the Actions tab). The hosted page still asks you to pick your own `data*.cpk` files; nothing from the game is uploaded.

## Controls (Starter Arena)

| Input | Action |
| --- | --- |
| `W` `A` `S` `D` / left stick | Move relative to battle camera |
| Left / right mouse button, X / Y | Light / Heavy |
| `Q` / B | Ki blast |
| `Space` / A | Jump, ascend |
| `Left Alt` / left stick click | Descend |
| `Left Shift` / LT | Tap: step. Hold: boost dash |
| `E` / LB | Guard |
| Guard + light, locked on to a fallen ally | Flash Revive: gets it up at once for 30% of your health |
| Heavy / light / jump, while knocked out | Watch the next ally / the previous one / yourself |
| Hold ki blast, while knocked out and locked on to an ally | Assist that ally |
| Middle mouse button / RB | Lock on / release |
| Mouse wheel / flick of the right stick | Change the target, while locked on |
| `F` / RT | Super menu |
| `R` / RT + LT | Ultimate menu |
| `1` / D-pad left | Scouter |
| `Y` / `H` | Stamina break (light / heavy) in one press (not in the game) |
| Mouse, arrows, right stick | Turn the camera (without a lock-on) |
| `Home` | Put the camera back behind player 1 |
| `Tab` | Switch between the battle camera, the camera for two players on one screen, and the debug free camera |
| `Alt`+`Enter` or `F11` | Switch between windowed and borderless fullscreen (native) |
| `Esc` / Start | Pause menu: resume, restart, training settings, options, back to the character select or the mode select, close the game (native) |

In the character select, the arrows, `W` `A` `S` `D` or the D-pad choose, `Q` / `E`, LB / RB or `Shift` with the
mouse wheel change the costume, `X` shows the skills, and `R` / Y picks at random. The right stick, or dragging the
character with the mouse, turns it.

Keys and gamepad buttons, [grip buttons](docs/CONTROLS.md#grip-buttons) included, can be changed in the options of the pause menu, and
with the stamina-break assist in `controls.cfg`; see [docs/CONTROLS.md](docs/CONTROLS.md).

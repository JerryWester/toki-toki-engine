# Toki-Toki Engine — Project Rules & Memory

Always read `docs/PLANNING.md`, `docs/PLACEHOLDERS.md`, and `docs/DETERMINISM.md` before starting work on any subsystem.

## Core Accuracy & Sourcing Rules

- **Near-indistinguishable fidelity to Dragon Ball Xenoverse 2.** Everything in this engine should behave and look as close to the original game as possible.
- **Minimal guesswork, limited creativity.** Do not invent mechanics, formulas, timings, or visual approximations except for explicitly documented placeholders. When something is a placeholder or inferred, record it in `docs/PLACEHOLDERS.md`.
- **Translate from the real source of truth.** Code should be translated directly from `orig/DBXV2.exe` and its associated decompilation project (`https://github.com/JerryWester/dbxv2_slop_decomp`). External tools such as `eternity_common` and `XV2-Tools` are secondary references only; on any conflict, `DBXV2.exe` and the decomp win.
- **Read assets in place—never extract or commit game data.** All game assets must be read directly from `orig/data.cpk` in memory at runtime. Never extract files out of `orig/` or commit game assets, decrypted code, or reference videos into the repository. Report derived values only (IDs, offsets, flags, speeds, constants).

## Architecture & Determinism Rules

- **Rollback netcode determinism (`toki-sim`).** Follow `docs/DETERMINISM.md` and `docs/NETCODE.md`: no platform trig (use `toki_sim::math`), no `HashMap`/`HashSet` iteration in sim state, randomness only via `EmRandom` in state, every new state field covered by exhaustive `Checksum`, and any new per-player sim option added to `toki_net::Controls` (bumping `PROTOCOL`).
- **Don't assume two teams.** New lock-on, damage, and targeting code must ask "is this fighter an enemy of that one?" rather than assuming only two sides (`docs/PLANNING.md`).
- **Keep docs current.** Update `docs/PLACEHOLDERS.md` and `docs/PLANNING.md` when landing or changing behavior.

## Workflow & PR Rules

- **One thread, worktree, and PR per feature.** Branch new worktrees off up-to-date `origin/main` rather than editing `main` directly.
- **Link `orig/` into every worktree in advance.** On Windows, create a directory junction from `<worktree>\orig` to `d:\toki-toki-engine\orig` so building and running against `orig/data.cpk` works out of the box without appearing in `git status`.
- **Use `gh` for PRs, never auto-merge.** Open and comment on PRs via `gh`, clearly noting what was verified, what was not tested, and any remaining gaps. Leave merging PRs to the coordinator.
- **Formatting & verification per PR:**
  - Run `rustfmt --edition 2024` only on files you changed (do not run repo-wide `cargo fmt`).
  - Run `cargo test --workspace`, `cargo clippy` on touched crates (`-D warnings` on `toki-sim`/`toki-net`), `cargo check -p toki-app` for both `wasm32-unknown-unknown` and `windows-msvc`, and compare debug vs. release `sim_trace` when changing `toki-sim`.

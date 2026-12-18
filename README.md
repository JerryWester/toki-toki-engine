# Toki-Toki Engine

A Rust + WebGPU + WebAssembly reimplementation of **Dragon Ball Xenoverse 2**'s battle system. Very early in development.

## Disclaimer

This project is primarily being developed by various AI agents. The decompilation this project references as a base is primarily done through prompting AI agents. If these facts bother you, you're free to not engage with this project.

Additionally, this project (will eventually) require that you supply data files from Xenoverse 2's PC release. As always, [please support the official release](https://store.steampowered.com/app/454650/).

## Workspace Layout

```text
toki-toki-engine/
├── crates/
│   ├── toki-formats/   # Pure-Rust XV2 binary parsers (CPK, EMD, EMB, ESK, EAN, BAC, BCM, BSA)
│   ├── toki-sim/       # Deterministic 60Hz battle simulation (fighters, movement, camera)
│   ├── toki-render/    # Cross-platform WebGPU (wgpu) cel-shaded renderer
│   └── toki-app/       # Native desktop binary + wasm-bindgen browser library
├── web/                # Vite + TypeScript web shell & local CPK file-picker
└── orig/               # Local game assets (e.g., data.cpk — gitignored)
```

## Prerequisites

- **Rust** with the `wasm32-unknown-unknown` target (`rustup target add wasm32-unknown-unknown`)
- **wasm-pack** (`cargo install wasm-pack` or `cargo binstall wasm-pack`)
- **Node.js** (v20+) & **npm**

## Development Commands

### Run native desktop build
```bash
cargo run -p toki-app --bin toki-desktop
```

### Run tests
```bash
cargo test --workspace
```

### Build WASM and start the Vite web dev server
```bash
cd web
npm install
npm run build:wasm
npm run dev
```

Open the local URL shown by Vite in a WebGPU-capable browser.

### Production web bundle
```bash
cd web
npm run build:all
```

## Controls (Starter Arena)

| Input | Action |
| --- | --- |
| `W` `A` `S` `D` | Move relative to battle camera |
| `Space` / `C` (`Ctrl`) | Ascend / Descend |
| `Left Shift` | Boost Dash (drains stamina) |
| `F` or `E` | Guard |
| `←` / `→` | Orbit camera yaw |
| `Esc` | Quit (native) |

//! Puts the icon into the Windows executables, and a checksum of the code that
//! battles depend on into the game.

use std::path::{Path, PathBuf};

/// Two games that differ in one of these may not simulate the same battle, so
/// the matchmaking keeps them apart.
const BATTLE_CODE: [&str; 6] = [
    "../../Cargo.lock",
    "../../rust-toolchain.toml",
    "../toki-formats/src",
    "../toki-net/src",
    "../toki-sim/src",
    "src/stage_loader.rs",
];

fn main() {
    println!(
        "cargo::rustc-env=TOKI_SOURCE_CHECKSUM={}",
        source_checksum()
    );
    // Whether there is a way to play sound and read gamepads.
    println!("cargo::rustc-check-cfg=cfg(has_devices)");
    let is_linux = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "linux");
    if !is_linux || std::env::var_os("CARGO_FEATURE_LINUX_DEVICES").is_some() {
        println!("cargo::rustc-cfg=has_devices");
    }
    println!("cargo::rerun-if-changed=assets/icon.ico");
    if std::env::var_os("CARGO_CFG_WINDOWS").is_none() {
        return;
    }
    let mut resource = winresource::WindowsResource::new();
    resource.set_icon_with_id("assets/icon.ico", "1");
    // Only the picture in Explorer is lost without it.
    if let Err(e) = resource.compile() {
        println!("cargo::warning=the executable gets no icon: {e}");
    }
}

/// FNV-1a over the names and the contents.
fn source_checksum() -> u64 {
    let mut files = Vec::new();
    for place in BATTLE_CODE {
        println!("cargo::rerun-if-changed={place}");
        collect(Path::new(place), &mut files);
    }
    files.sort();
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for (name, path) in files {
        let text = std::fs::read(&path).unwrap_or_default();
        // Git may write other line ends on Windows.
        let text = text.into_iter().filter(|&b| b != b'\r');
        for byte in name.into_bytes().into_iter().chain(text) {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

/// Finds the files at this place, with names that are the same on every system.
fn collect(place: &Path, files: &mut Vec<(String, PathBuf)>) {
    match std::fs::read_dir(place) {
        Ok(entries) => {
            for entry in entries.flatten() {
                collect(&entry.path(), files);
            }
        }
        Err(_) => {
            let name = place.to_string_lossy().replace('\\', "/");
            files.push((name, place.to_owned()));
        }
    }
}

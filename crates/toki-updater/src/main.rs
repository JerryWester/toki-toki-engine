//! Brings `toki-desktop` beside this program up to date with the "nightly"
//! release on GitHub, and then starts it. It writes no other files than the
//! game and itself, so settings, characters and replays stay as they are.

mod update;

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use update::{Outcome, Release};

/// Where `.github/workflows/builds.yml` puts the newest build of `main`.
const RELEASE: &str = "https://github.com/JerryWester/toki-toki-engine/releases/download/nightly";

/// The end of the names of this system's files in the release.
const SYSTEM: Option<&str> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some("windows-x64.exe")
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some("linux-x64")
} else {
    None
};

fn main() -> ExitCode {
    let mut start = true;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--no-start" => start = false,
            _ => {
                println!("Usage: toki-updater [--no-start]");
                println!("Updates toki-desktop in the folder of this program and starts it.");
                return ExitCode::from(2);
            }
        }
    }
    let game = match update() {
        Ok(game) => game,
        Err(e) => {
            println!("\nThe update failed: {e}");
            println!(
                "If the game was here before, it still is and can be started without the updater."
            );
            return keep_open();
        }
    };
    if !start {
        return ExitCode::SUCCESS;
    }
    println!("Starting the game.");
    // The game looks for its files from the folder it is started in.
    let folder = game.parent().unwrap_or(Path::new("."));
    match Command::new(&game).current_dir(folder).status() {
        Ok(status) if status.success() => ExitCode::SUCCESS,
        Ok(status) => {
            println!("\nThe game ended with an error ({status}).");
            keep_open()
        }
        Err(e) => {
            println!("\nThe game can't be started: {}: {e}", game.display());
            keep_open()
        }
    }
}

/// Updates the game and this program. Returns where the game is.
fn update() -> Result<PathBuf, String> {
    let system = SYSTEM.ok_or("there are no builds for this system")?;
    let this = std::env::current_exe().map_err(|e| format!("can't find this program: {e}"))?;
    let game = this.with_file_name(format!("toki-desktop{}", std::env::consts::EXE_SUFFIX));
    // Another place to download from, for tests.
    let url = std::env::var("TOKI_UPDATE_URL").unwrap_or_else(|_| RELEASE.to_owned());
    let release = Release::new(url);

    println!("Looking for a new build of toki-toki-engine.");
    let files = [
        ("The game", format!("toki-desktop-{system}"), &game),
        ("The updater", format!("toki-updater-{system}"), &this),
    ];
    for (what, name, path) in files {
        match release.update(&name, path)? {
            Outcome::Current => println!("{what} is up to date."),
            Outcome::Updated => println!("{what} was updated."),
        }
    }
    Ok(game)
}

/// A console that was opened for this program closes with it, so this waits
/// until the player has read what went wrong.
fn keep_open() -> ExitCode {
    if std::io::stdin().is_terminal() {
        print!("Press Enter to close this window.");
        let _ = std::io::stdout().flush();
        let _ = std::io::stdin().read_line(&mut String::new());
    }
    ExitCode::FAILURE
}

//! Files that belong to the player and not to the folder the engine is
//! started from.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Where one of these files goes.
pub struct Place {
    pub name: &'static str,
    /// A variable that names the file itself. Empty means no file.
    pub variable: &'static str,
    /// The system's folder on Windows, and elsewhere.
    pub folders: [&'static str; 2],
    /// Stands in for them in the home folder.
    pub home_folder: &'static str,
}

impl Place {
    pub fn path(&self, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
        if let Some(path) = var(self.variable) {
            return (!path.is_empty()).then(|| path.into());
        }
        let set = |name| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let base = self
            .folders
            .into_iter()
            .find_map(set)
            .or_else(|| set("HOME").map(|h| h.join(self.home_folder)))?;
        Some(base.join("toki-toki-engine").join(self.name))
    }
}

/// Writes beside the target and renames, so a crash or a second copy of
/// the game never leaves half a file.
pub fn write(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, contents)?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLACE: Place = Place {
        name: "file.bin",
        variable: "TOKI_FILE",
        folders: ["LOCALAPPDATA", "XDG_CACHE_HOME"],
        home_folder: ".cache",
    };

    fn path(vars: &[(&str, &str)]) -> Option<PathBuf> {
        PLACE.path(|name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into()))
    }

    #[test]
    fn the_variable_comes_before_the_system_folder() {
        let in_dir = |dir: &str| Some(Path::new(dir).join("toki-toki-engine").join(PLACE.name));
        assert_eq!(
            path(&[("TOKI_FILE", "x.bin"), ("HOME", "h")]),
            Some("x.bin".into())
        );
        assert_eq!(path(&[("TOKI_FILE", ""), ("HOME", "h")]), None);
        assert_eq!(
            path(&[("LOCALAPPDATA", "local"), ("HOME", "h")]),
            in_dir("local")
        );
        assert_eq!(
            path(&[("XDG_CACHE_HOME", ""), ("HOME", "h")]),
            in_dir("h/.cache")
        );
        assert_eq!(path(&[]), None);
    }

    #[test]
    fn write_creates_folders_and_replaces_the_file() {
        let dir = std::env::temp_dir().join(format!("toki-user-files-{}", std::process::id()));
        let file = dir.join("a").join(PLACE.name);
        write(&file, b"one").unwrap();
        write(&file, b"two").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"two");
        assert_eq!(
            std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}

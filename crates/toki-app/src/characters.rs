//! The created characters of the player: a folder with one `.excac` file for
//! each ([`toki_formats::excac`]). A file of the Xenoverse 2 Save Editor that
//! is put there is one of them, and the save editor can read each of them.

use std::path::{Path, PathBuf};

use toki_formats::excac::{Character, EXTENSION};

use crate::user_files::{self, Place};

/// A character with its file.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub path: PathBuf,
    pub character: Character,
}

/// The folder. Without one, nothing is kept.
#[derive(Debug, Clone)]
pub struct Characters {
    folder: Option<PathBuf>,
}

/// The letters of a character's name that its file can have too.
fn file_name(name: &str) -> String {
    let is_fine = |c: &char| c.is_alphanumeric() || " -_".contains(*c);
    let name: String = name.chars().filter(is_fine).collect();
    match name.trim() {
        "" => "character".to_owned(),
        name => name.to_owned(),
    }
}

impl Characters {
    /// The one in the player's folder, or that `TOKI_CHARACTERS` names.
    pub fn of_player() -> Self {
        const PLACE: Place = Place {
            name: "characters",
            variable: "TOKI_CHARACTERS",
            folders: ["APPDATA", "XDG_CONFIG_HOME"],
            home_folder: ".config",
        };
        Self {
            folder: PLACE.path(|name| std::env::var_os(name)),
        }
    }

    #[cfg(test)]
    pub fn at(folder: PathBuf) -> Self {
        Self {
            folder: Some(folder),
        }
    }

    /// All characters, by their names. Files that are something else are left
    /// alone.
    pub fn load(&self) -> Vec<Saved> {
        let Some(folder) = &self.folder else {
            return Vec::new();
        };
        let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let mut all: Vec<_> = files
            .filter(|file| has_extension(&file.path()))
            .filter_map(|file| read(&file.path()).map_err(|e| log::warn!("{e}")).ok())
            .collect();
        let key = |saved: &Saved| (saved.character.name.to_lowercase(), saved.path.clone());
        all.sort_by_cached_key(key);
        all
    }

    /// Writes a character to its file, or to a new one. Returns that file.
    pub fn save(&self, path: Option<&Path>, character: &Character) -> Result<PathBuf, String> {
        let folder = self.folder.as_ref().ok_or("there is no folder for them")?;
        let path = path.map_or_else(|| new_file(folder, &character.name), Path::to_owned);
        user_files::write(&path, &character.to_excac())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(path)
    }

    /// Copies a file from somewhere else into the folder.
    pub fn import(&self, path: &Path) -> Result<Saved, String> {
        let character = read(path)?.character;
        let path = self.save(None, &character)?;
        Ok(Saved { path, character })
    }

    pub fn delete(&self, path: &Path) {
        if let Err(e) = std::fs::remove_file(path) {
            log::warn!("{}: {e}", path.display());
        }
    }
}

fn has_extension(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str());
    extension.is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

fn read(path: &Path) -> Result<Saved, String> {
    let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let file = std::fs::read(path).map_err(|e| failed(&e))?;
    let character = Character::parse(&file).map_err(|e| failed(&e))?;
    let path = path.to_owned();
    Ok(Saved { path, character })
}

/// A file that is not there yet. Two characters can have the same name.
fn new_file(folder: &Path, name: &str) -> PathBuf {
    let name = file_name(name);
    let plain = folder.join(format!("{name}.{EXTENSION}"));
    let numbered = (2..).map(|n| folder.join(format!("{name} {n}.{EXTENSION}")));
    let mut names = std::iter::once(plain).chain(numbered);
    names.find(|path| !path.exists()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use toki_formats::avatar::Race;

    use super::*;

    #[test]
    fn keeps_any_number_of_characters_with_any_name() {
        let folder = std::env::temp_dir().join(format!("toki-characters-{}", std::process::id()));
        let characters = Characters::at(folder.clone());
        assert!(characters.load().is_empty());
        for name in ["Cindy", "a/b:c", "Cindy", "../..", "Zoë"] {
            let character = Character::new(name, Race::HumanFemale);
            let path = characters.save(None, &character).unwrap();
            assert_eq!(path.parent(), Some(&folder as &Path));
        }
        std::fs::write(folder.join("notes.txt"), "").unwrap();
        std::fs::write(folder.join("broken.excac"), "").unwrap();
        let all = characters.load();
        let names: Vec<_> = all.iter().map(|s| s.character.name.as_str()).collect();
        assert_eq!(names, ["../..", "a/b:c", "Cindy", "Cindy", "Zoë"]);

        let mut changed = all[2].character.clone();
        changed.name = "Zelda".to_owned();
        characters.save(Some(&all[2].path), &changed).unwrap();
        characters.delete(&all[3].path);
        let copy = characters.import(&all[2].path).unwrap();
        assert_ne!(copy.path, all[2].path);
        let names: Vec<_> = (characters.load().into_iter())
            .map(|s| s.character.name)
            .collect();
        assert_eq!(names, ["../..", "a/b:c", "Zelda", "Zelda", "Zoë"]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}

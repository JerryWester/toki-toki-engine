//! Where the user's own copy of the game's archives is looked for.

use std::path::{Path, PathBuf};

/// The folders that can hold `data.cpk`, best first, from the folder that the
/// program is started in. The game keeps its archives in `cpk/`, so the last
/// two find them from the game's `bin/` folder and from the game's own folder.
pub const FOLDERS: [&str; 3] = ["orig", "../cpk", "cpk"];

/// The `data.cpk` to read: what `TOKI_CPK` names, else the first of
/// [`FOLDERS`] that has one. The other archives are read from the same folder.
/// None if there is none; what `TOKI_CPK` names might not exist.
pub fn data_cpk() -> Option<PathBuf> {
    match std::env::var_os("TOKI_CPK") {
        Some(path) => Some(path.into()),
        None => find_data_cpk(Path::new("")),
    }
}

fn find_data_cpk(start: &Path) -> Option<PathBuf> {
    (FOLDERS.iter())
        .map(|folder| start.join(folder).join("data.cpk"))
        .find(|path| path.is_file())
}

/// Tells the user where `data.cpk` can go.
pub fn not_found() -> String {
    format!(
        "no data.cpk in {}/ (put it in one of them, or set TOKI_CPK to its path)",
        FOLDERS.join("/, ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_the_first_folder_that_has_the_file() {
        let root = std::env::temp_dir().join(format!("toki-game-files-{}", std::process::id()));
        let start = root.join("bin");
        fs::create_dir_all(&start).unwrap();
        let add = |folder: &str| {
            let path = start.join(folder).join("data.cpk");
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, "").unwrap();
            path
        };

        assert_eq!(find_data_cpk(&start), None);
        let inside = add("cpk");
        assert_eq!(find_data_cpk(&start), Some(inside));
        let beside = add("../cpk");
        assert_eq!(find_data_cpk(&start), Some(beside.clone()));
        // A folder without the file doesn't count.
        fs::create_dir(start.join("orig")).unwrap();
        fs::write(start.join("orig/data1.cpk"), "").unwrap();
        assert_eq!(find_data_cpk(&start), Some(beside));
        let orig = add("orig");
        assert_eq!(find_data_cpk(&start), Some(orig));

        fs::remove_dir_all(&root).unwrap();
    }
}

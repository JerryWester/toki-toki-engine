//! Loads the chosen character of the character select in the background.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

use toki_formats::bcs::Bcs;
use toki_formats::camera::{CHARA_MODEL_PATH, CharaFiles, chara_model_spec};
use toki_formats::chara::{CharaAsset, CharaDef, build_character};
use toki_formats::costume_item::Wardrobe;
use toki_formats::menu_camera::{MENU_CAMERA_PATH, MenuCamera};

use crate::archive::Archive;
use crate::select::Fighter;

/// A character to show, and how the camera sees it.
pub struct Preview {
    pub fighter: Fighter,
    pub asset: CharaAsset,
    pub camera: MenuCamera,
}

/// How far right of the middle the character stands beside the creator's
/// pages, on a screen 1280 pixels wide.
const BESIDE_CREATOR: f32 = 385.0;

impl Preview {
    /// The camera for the menu in which characters are created.
    pub fn beside_creator(&self) -> MenuCamera {
        let [_, down] = self.camera.offset;
        MenuCamera {
            offset: [BESIDE_CREATOR, down],
            ..self.camera
        }
    }
}

/// Reads characters without what only a fight needs.
pub struct PreviewLoader {
    cpk: Archive,
    models: Vec<u8>,
    cameras: Vec<u8>,
    wardrobe: Wardrobe,
    /// Those of the character that was loaded last.
    files: HashMap<String, Vec<u8>>,
}

impl PreviewLoader {
    /// `cpk_path` is `data.cpk`.
    pub fn open(cpk_path: &Path) -> Result<Self, String> {
        let cpk = Archive::open(cpk_path)?;
        let read = |path: &str| cpk.read(path).map_err(|e| format!("{path}: {e}"));
        let (models, cameras) = (read(CHARA_MODEL_PATH)?, read(MENU_CAMERA_PATH)?);
        let wardrobe = Wardrobe::load(|path| read(path).ok()).map_err(|e| e.to_string())?;
        Ok(Self {
            wardrobe,
            cpk,
            models,
            cameras,
            files: HashMap::new(),
        })
    }

    pub fn load(&mut self, fighter: Fighter) -> Result<Preview, String> {
        let code = &fighter.code;
        let model = chara_model_spec(&self.models, code).map_err(|e| e.to_string())?;
        let model = model.ok_or("not in the list of models")?;
        let camera = MenuCamera::of_character_select(&self.cameras, model.id, model.size)
            .map_err(|e| e.to_string())?
            .ok_or("no camera")?;

        let read = |path: &str| self.cpk.read(path).map_err(|e| format!("{path}: {e}"));
        let paths = CharaFiles::find(&self.models, code);
        let bcs = read(&paths.bcs)?;
        let bcs = Bcs::parse(&bcs).map_err(|e| e.to_string())?;
        let toc = &self.cpk.toc;
        let def = match fighter.look(&self.wardrobe) {
            Some(look) => CharaDef::resolve_avatar(toc, code, paths, &look, &bcs),
            None => CharaDef::resolve(toc, code, paths, fighter.costume, &bcs),
        };
        let def = CharaDef {
            bcm: None,
            bac: None,
            cmn_bac: None,
            cmn_ean: None,
            tail_ean: None,
            face_eans: [None, None],
            bdm: None,
            cmn_bdm: None,
            cmn_bsa: None,
            cmn_shot_bdm: None,
            cam_ean: None,
            cmn_cam_ean: None,
            bai: None,
            ..def.ok_or("no such costume")?
        };
        // Most of the last one's are the same while its colours are changed.
        let paths = def.required_paths();
        self.files.retain(|path, _| paths.contains(path));
        let missing = paths.into_iter().filter(|p| !self.files.contains_key(p));
        for (path, file) in self.cpk.read_all(missing.collect::<Vec<_>>()) {
            let file = file.map_err(|e| format!("{path}: {e}"))?;
            self.files.insert(path, file);
        }
        let files = &self.files;
        let asset = build_character(&def, &|path: &str| files.get(path).map(Vec::as_slice))
            .map_err(|e| e.to_string())?;
        Ok(Preview {
            fighter,
            asset,
            camera,
        })
    }
}

/// Loads on a thread of its own. Of several wishes it only fulfils the last.
pub struct PreviewThread {
    wishes: Sender<Fighter>,
}

impl PreviewThread {
    pub fn new(cpk_path: PathBuf, done: impl Fn(Preview) + Send + 'static) -> Self {
        let (wishes, wished) = channel::<Fighter>();
        std::thread::spawn(move || {
            let mut loader = match PreviewLoader::open(&cpk_path) {
                Ok(loader) => loader,
                Err(e) => {
                    log::warn!("the character select shows no characters: {e}");
                    return;
                }
            };
            while let Ok(fighter) = wished.recv() {
                let fighter = wished.try_iter().last().unwrap_or(fighter);
                let name = format!("{}_{:03}", fighter.code, fighter.costume);
                match loader.load(fighter) {
                    Ok(preview) => done(preview),
                    Err(e) => log::warn!("cannot show {name}: {e}"),
                }
            }
        });
        Self { wishes }
    }

    pub fn load(&self, fighter: Fighter) {
        // Fails only if the thread has given up, which it has said.
        let _ = self.wishes.send(fighter);
    }
}

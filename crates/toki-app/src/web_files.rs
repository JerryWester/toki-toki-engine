//! How the browser version gets the game's files: the page opens the browser's
//! file window and remembers what was picked (`web/src/dataFiles.ts`).

use js_sys::Promise;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::{JsFuture, spawn_local};

#[wasm_bindgen]
extern "C" {
    /// What the page does for the engine.
    pub type Page;

    /// The files of an earlier visit, if the browser gives them without asking.
    #[wasm_bindgen(method)]
    fn restore(this: &Page) -> Promise;

    /// Has the player pick files. Only works while a click or key press
    /// counts.
    #[wasm_bindgen(method, js_name = open)]
    fn open_files(this: &Page, is_plain: bool) -> Promise;

    /// Shows why the engine cannot run.
    #[wasm_bindgen(method, js_name = fail)]
    pub fn fail(this: &Page, message: &str);

    type Answer;

    #[wasm_bindgen(method, getter)]
    fn state(this: &Answer) -> String;

    #[wasm_bindgen(method, getter)]
    fn files(this: &Answer) -> Vec<web_sys::File>;
}

/// What came of it.
pub enum Picked {
    Files(Vec<web_sys::File>),
    /// There are remembered files, but the browser wants to ask the player.
    NeedsPermission,
    /// The player closed the file window.
    Cancelled,
    /// The player did not let the browser use the remembered files.
    Denied,
    /// The remembered files are not there any more.
    Moved,
    /// A gamepad was used, which does not count as a press.
    NeedsKey,
    /// Nothing is remembered.
    Nothing,
    Failed(String),
}

impl Picked {
    async fn from(promise: Promise) -> Self {
        let answer = match JsFuture::from(promise).await {
            Ok(answer) => answer.unchecked_into::<Answer>(),
            Err(e) => return Self::Failed(format!("{e:?}")),
        };
        match &answer.state()[..] {
            "files" => Self::Files(answer.files()),
            "permission" => Self::NeedsPermission,
            "cancelled" => Self::Cancelled,
            "denied" => Self::Denied,
            "moved" => Self::Moved,
            "key" => Self::NeedsKey,
            _ => Self::Nothing,
        }
    }
}

impl Page {
    pub fn look_for_remembered(&self, done: impl FnOnce(Picked) + 'static) {
        let promise = self.restore();
        spawn_local(async move { done(Picked::from(promise).await) });
    }

    pub fn open(&self, is_plain: bool, done: impl FnOnce(Picked) + 'static) {
        // The file window opens in this call and not later, or the browser
        // refuses it.
        let promise = self.open_files(is_plain);
        spawn_local(async move { done(Picked::from(promise).await) });
    }
}

/// The game's files that were picked so far, maybe one after another.
#[derive(Default)]
pub struct PickedFiles {
    data: Option<web_sys::File>,
    ui: Option<web_sys::File>,
    voices: Option<web_sys::File>,
}

impl PickedFiles {
    /// Takes those that the engine reads. Says whether there were any.
    pub fn add(&mut self, files: Vec<web_sys::File>) -> bool {
        let mut has_any = false;
        for file in files {
            let place = match &file.name().to_ascii_lowercase()[..] {
                "data.cpk" => &mut self.data,
                "data0.cpk" => &mut self.voices,
                "data1.cpk" => &mut self.ui,
                _ => continue,
            };
            *place = Some(file);
            has_any = true;
        }
        has_any
    }

    /// `data.cpk`, `data1.cpk` and maybe `data0.cpk`, or what to tell the
    /// player.
    pub fn whole(
        &self,
    ) -> Result<(web_sys::File, web_sys::File, Option<web_sys::File>), &'static str> {
        match (&self.data, &self.ui) {
            (Some(data), Some(ui)) => Ok((data.clone(), ui.clone(), self.voices.clone())),
            (Some(_), None) => Err("data1.cpk is still missing. Confirm to select it."),
            (None, Some(_)) => Err("data.cpk is still missing. Confirm to select it."),
            (None, None) => {
                Err("data.cpk and data1.cpk are still missing. Confirm to select them.")
            }
        }
    }
}

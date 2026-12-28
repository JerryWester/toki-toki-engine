//! Where translated shaders are kept between runs: a file on native, one
//! IndexedDB record on the web. Losing it only costs a slower load, so every
//! failure is logged and ignored.
//!
//! The contents are derived from the user's own `data.cpk` and stay on their
//! machine.

pub use platform::{load, save};

#[cfg(not(target_arch = "wasm32"))]
mod platform {
    use std::path::PathBuf;

    use toki_formats::wgsl_cache::WgslCache;

    use crate::user_files::{self, Place};

    fn cache_path() -> Option<PathBuf> {
        const PLACE: Place = Place {
            name: "shaders.wgslcache",
            variable: "TOKI_SHADER_CACHE",
            folders: ["LOCALAPPDATA", "XDG_CACHE_HOME"],
            home_folder: ".cache",
        };
        PLACE.path(|name| std::env::var_os(name))
    }

    pub fn load() -> WgslCache {
        let Some(path) = cache_path() else {
            return WgslCache::default();
        };
        match std::fs::read(&path) {
            Ok(bytes) => {
                let cache = WgslCache::from_bytes(&bytes);
                log::info!("{} translated shaders in {}", cache.len(), path.display());
                cache
            }
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("{}: {e}", path.display());
                }
                WgslCache::default()
            }
        }
    }

    pub fn save(blob: Vec<u8>) {
        let Some(path) = cache_path() else {
            return;
        };
        match user_files::write(&path, &blob) {
            Ok(()) => log::info!("Saved translated shaders to {}", path.display()),
            Err(e) => log::warn!("{}: {e}", path.display()),
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod platform {
    use js_sys::{Promise, Uint8Array};
    use toki_formats::wgsl_cache::WgslCache;
    use wasm_bindgen::prelude::*;
    use wasm_bindgen_futures::JsFuture;
    use web_sys::{IdbDatabase, IdbObjectStore, IdbRequest, IdbTransactionMode};

    const DATABASE: &str = "toki-toki-engine";
    const STORE: &str = "shaders";
    const KEY: &str = "wgsl";

    /// Waits for an IndexedDB request and returns its result.
    async fn finish(request: &IdbRequest) -> Result<JsValue, JsValue> {
        let promise = Promise::new(&mut |resolve, reject| {
            request.set_onsuccess(Some(&resolve));
            request.set_onerror(Some(&reject));
        });
        JsFuture::from(promise).await?;
        request.result()
    }

    async fn open(mode: IdbTransactionMode) -> Result<(IdbDatabase, IdbObjectStore), JsValue> {
        let factory = web_sys::window()
            .and_then(|w| w.indexed_db().ok().flatten())
            .ok_or("IndexedDB is not available")?;
        let request = factory.open_with_u32(DATABASE, 1)?;
        let on_upgrade = {
            let request = request.clone();
            Closure::once(move || {
                if let Ok(db) = request.result().and_then(|r| r.dyn_into::<IdbDatabase>()) {
                    let _ = db.create_object_store(STORE);
                }
            })
        };
        request.set_onupgradeneeded(Some(on_upgrade.as_ref().unchecked_ref()));
        let db: IdbDatabase = finish(&request).await?.dyn_into()?;
        let store = db
            .transaction_with_str_and_mode(STORE, mode)?
            .object_store(STORE)?;
        Ok((db, store))
    }

    async fn read() -> Result<WgslCache, JsValue> {
        let (db, store) = open(IdbTransactionMode::Readonly).await?;
        let value = finish(&store.get(&KEY.into())?).await?;
        db.close();
        Ok(match value.dyn_into::<Uint8Array>() {
            Ok(bytes) => WgslCache::from_bytes(&bytes.to_vec()),
            Err(_) => WgslCache::default(),
        })
    }

    async fn write(blob: Vec<u8>) -> Result<(), JsValue> {
        let (db, store) = open(IdbTransactionMode::Readwrite).await?;
        let bytes = Uint8Array::from(blob.as_slice());
        finish(&store.put_with_key(&bytes, &KEY.into())?).await?;
        db.close();
        Ok(())
    }

    pub async fn load() -> WgslCache {
        let cache = read().await.unwrap_or_else(|e| {
            log::warn!("Reading saved shaders failed: {e:?}");
            WgslCache::default()
        });
        log::info!("{} translated shaders saved in this browser", cache.len());
        cache
    }

    pub fn save(blob: Vec<u8>) {
        wasm_bindgen_futures::spawn_local(async move {
            match write(blob).await {
                Ok(()) => log::info!("Saved translated shaders in this browser"),
                Err(e) => log::warn!("Saving translated shaders failed: {e:?}"),
            }
        });
    }
}

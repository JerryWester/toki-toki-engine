//! Where translated shaders are kept between runs: a file on native, one
//! IndexedDB record on the web. Losing it only costs a slower load, so every
//! failure is logged and ignored.
//!
//! The contents are derived from the user's own `data.cpk` and stay on their
//! machine.

pub use platform::{load, save};

#[cfg(not(target_arch = "wasm32"))]
mod platform {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    use toki_formats::wgsl_cache::WgslCache;

    const FILE_NAME: &str = "shaders.wgslcache";

    /// `TOKI_SHADER_CACHE` names the file (empty turns the cache off);
    /// otherwise it goes in the system's per-user cache folder.
    fn cache_path(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
        if let Some(path) = var("TOKI_SHADER_CACHE") {
            return (!path.is_empty()).then(|| path.into());
        }
        let set = |name| var(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let base = set("LOCALAPPDATA")
            .or_else(|| set("XDG_CACHE_HOME"))
            .or_else(|| set("HOME").map(|h| h.join(".cache")))?;
        Some(base.join("toki-toki-engine").join(FILE_NAME))
    }

    pub fn load() -> WgslCache {
        let Some(path) = cache_path(|name| std::env::var_os(name)) else {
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
        let Some(path) = cache_path(|name| std::env::var_os(name)) else {
            return;
        };
        match write(&path, &blob) {
            Ok(()) => log::info!("Saved translated shaders to {}", path.display()),
            Err(e) => log::warn!("{}: {e}", path.display()),
        }
    }

    /// Writes beside the target and renames, so a crash or a second copy of
    /// the game never leaves half a file.
    fn write(path: &Path, blob: &[u8]) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, blob)?;
        std::fs::rename(&temporary, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn path(vars: &[(&str, &str)]) -> Option<PathBuf> {
            cache_path(|name| vars.iter().find(|(n, _)| *n == name).map(|(_, v)| v.into()))
        }

        #[test]
        fn cache_path_prefers_the_override_then_the_system_folder() {
            let in_dir = |dir: &str| Some(Path::new(dir).join("toki-toki-engine").join(FILE_NAME));
            assert_eq!(
                path(&[("TOKI_SHADER_CACHE", "x.bin"), ("HOME", "h")]),
                Some("x.bin".into())
            );
            assert_eq!(path(&[("TOKI_SHADER_CACHE", ""), ("HOME", "h")]), None);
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
            let dir =
                std::env::temp_dir().join(format!("toki-shader-store-{}", std::process::id()));
            let file = dir.join("a").join(FILE_NAME);
            write(&file, b"one").unwrap();
            write(&file, b"two").unwrap();
            assert_eq!(std::fs::read(&file).unwrap(), b"two");
            assert_eq!(
                std::fs::read_dir(file.parent().unwrap()).unwrap().count(),
                1
            );
            std::fs::remove_dir_all(&dir).unwrap();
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

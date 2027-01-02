//! The game's CPKs in a browser, in the place of `archive.rs`.
//!
//! A page can only read a file with a wait, while the loaders read in the
//! middle of their work. So they begin without the files: [`complete`] lets
//! them note what they miss, reads that, and has them begin again.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

use toki_formats::cpk::{CPK_PROBE_LEN, CpkHeader, CpkToc};
use wasm_bindgen_futures::JsFuture;

use crate::web_log;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// How many files are read at once.
const AT_ONCE: usize = 32;

/// One of the game's CPKs.
pub struct Archive {
    /// What Firefox's extension hands out only looks like a file, so nothing
    /// may ask what it is.
    file: web_sys::File,
    pub toc: Arc<CpkToc>,
    /// What was read for the work that goes on.
    files: RefCell<HashMap<String, Result<Vec<u8>, String>>>,
    missed: RefCell<BTreeSet<String>>,
}

impl Archive {
    pub async fn open(file: web_sys::File) -> Result<Self, String> {
        let name = file.name();
        let toc = read_toc(&file).await.map_err(|e| format!("{name}: {e}"))?;
        Ok(Self::with_toc(file, Arc::new(toc)))
    }

    fn with_toc(file: web_sys::File, toc: Arc<CpkToc>) -> Self {
        Self {
            file,
            toc,
            files: RefCell::default(),
            missed: RefCell::default(),
        }
    }

    /// The same one, for work that goes on at the same time.
    pub fn another(&self) -> Self {
        Self::with_toc(self.file.clone(), self.toc.clone())
    }

    pub fn has(&self, path: &str) -> bool {
        self.toc.find(path).is_some()
    }

    /// Whether files were missed, so that the work is in vain.
    pub fn has_missed(&self) -> bool {
        !self.missed.borrow().is_empty()
    }

    /// A file that was read before. Otherwise it is missed.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        if !self.has(path) {
            return Err(format!("file not found in CPK: {path}").into());
        }
        match self.files.borrow().get(path) {
            Some(file) => Ok(file.clone()?),
            None => {
                self.missed.borrow_mut().insert(path.to_owned());
                Err("not read yet".into())
            }
        }
    }

    pub fn read_all(&self, paths: Vec<String>) -> Vec<(String, Result<Vec<u8>, Error>)> {
        let read = |path: String| {
            let file = self.read(&path);
            (path, file)
        };
        paths.into_iter().map(read).collect()
    }

    /// Reads and unpacks a file.
    pub async fn fetch(&self, path: &str) -> Result<Vec<u8>, String> {
        let entry = self.toc.find(path).ok_or("not in the CPK")?;
        let bytes = self.read_range(entry.offset, entry.stored_size)?.await?;
        entry.decode(bytes).map_err(|e| e.to_string())
    }

    /// Reads a part of a file that is not compressed.
    pub async fn fetch_part(&self, path: &str, part: Range<u64>) -> Result<Vec<u8>, String> {
        let entry = self.toc.find(path).ok_or("not in the CPK")?;
        let (offset, len) = entry.part(part).map_err(|e| e.to_string())?;
        self.read_range(offset, len)?.await
    }

    fn read_range(
        &self,
        offset: u64,
        len: u64,
    ) -> Result<impl Future<Output = Result<Vec<u8>, String>> + use<>, String> {
        read_range(&self.file, offset, len)
    }

    /// Reads what was missed. Says whether that was anything.
    async fn fetch_missed(&self) -> bool {
        let missed: Vec<String> = self.missed.take().into_iter().collect();
        for paths in missed.chunks(AT_ONCE) {
            // The browser begins with all of them at once.
            let begun: Vec<_> = (paths.iter())
                .filter_map(|path| {
                    let entry = self.toc.find(path)?;
                    Some((
                        path,
                        entry,
                        self.read_range(entry.offset, entry.stored_size),
                    ))
                })
                .collect();
            for (path, entry, bytes) in begun {
                let file = match bytes {
                    Ok(bytes) => bytes.await,
                    Err(e) => Err(e),
                };
                let file = file.and_then(|b| entry.decode(b).map_err(|e| e.to_string()));
                self.files.borrow_mut().insert(path.clone(), file);
            }
        }
        !missed.is_empty()
    }
}

/// Does `work`, which reads from these archives, until it has all files it
/// asks for.
pub async fn complete<T>(archives: &[&Archive], mut work: impl FnMut() -> T) -> T {
    loop {
        // What it says about missing files would be wrong.
        let (result, said) = web_log::kept(&mut work);
        let mut has_missed = false;
        for archive in archives {
            has_missed |= archive.fetch_missed().await;
        }
        if !has_missed {
            web_log::say(said);
            for archive in archives {
                archive.files.borrow_mut().clear();
            }
            return result;
        }
    }
}

/// There are no threads in a browser.
pub fn in_parallel<T, R>(items: &[T], work: impl Fn(&T) -> R) -> Vec<R> {
    items.iter().map(work).collect()
}

async fn read_toc(file: &web_sys::File) -> Result<CpkToc, String> {
    let probe = read_range(file, 0, CPK_PROBE_LEN as u64)?.await?;
    let mut header = CpkHeader::parse(&probe).map_err(|e| {
        log::error!("{e}");
        "this is not a CPK file"
    })?;
    if header.toc_offset.is_none() {
        let full = read_range(file, 0, 16 + header.header_packet_size)?.await?;
        header = CpkHeader::parse(&full).map_err(|e| e.to_string())?;
    }
    let (offset, len) = header.toc_range().ok_or("it has no table of contents")?;
    let toc = read_range(file, offset, len)?.await?;
    CpkToc::parse(&header, &toc).map_err(|e| e.to_string())
}

/// Reads a file, but no more than this much of it.
pub async fn read_start(file: &web_sys::File, most: u64) -> Result<Vec<u8>, String> {
    read_range(file, 0, most)?.await
}

/// Begins to read a part of a file.
fn read_range(
    file: &web_sys::File,
    offset: u64,
    len: u64,
) -> Result<impl Future<Output = Result<Vec<u8>, String>> + use<>, String> {
    let blob = file
        .slice_with_f64_and_f64(offset as f64, (offset + len) as f64)
        .map_err(|e| format!("cannot be read at {offset}: {e:?}"))?;
    let bytes = blob.array_buffer();
    Ok(async move {
        let bytes = JsFuture::from(bytes).await;
        let bytes = bytes.map_err(|e| format!("cannot be read at {offset}: {e:?}"))?;
        Ok(js_sys::Uint8Array::new(&bytes).to_vec())
    })
}

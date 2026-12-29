//! The game's CPKs on disk, read by several threads at once.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use toki_formats::cpk::{CpkReader, CpkToc};
use toki_sim::StateHasher;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// One of the game's CPKs.
pub struct Archive {
    file: File,
    pub toc: Arc<CpkToc>,
}

/// The table of contents of each CPK that was opened, and the length and time of the file then.
/// Reading that of `data.cpk` takes longer than reading a character.
type Tocs = HashMap<PathBuf, (u64, Option<SystemTime>, Arc<CpkToc>)>;
static TOCS: Mutex<Option<Tocs>> = Mutex::new(None);

impl Archive {
    pub fn open(path: &Path) -> Result<Self, String> {
        let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let file = File::open(path).map_err(|e| failed(&e))?;
        let state = file.metadata().map_err(|e| failed(&e))?;
        let (len, time) = (state.len(), state.modified().ok());
        // Held while reading, so that no one reads the same table meanwhile.
        let mut tocs = TOCS.lock().unwrap_or_else(PoisonError::into_inner);
        let tocs = tocs.get_or_insert_default();
        let toc = match tocs.get(path) {
            Some((l, t, toc)) if (*l, *t) == (len, time) => toc.clone(),
            _ => {
                let toc = CpkReader::open(BufReader::new(&file)).map_err(|e| failed(&e))?;
                let toc = Arc::new(toc.into_toc());
                tocs.insert(path.to_owned(), (len, time, toc.clone()));
                toc
            }
        };
        Ok(Self { file, toc })
    }

    /// Differs for archives with other files in them.
    pub fn checksum(&self) -> u64 {
        let mut hash = StateHasher::default();
        for entry in &self.toc.entries {
            hash.write(entry.path.as_bytes());
            hash.write(&entry.stored_size.to_le_bytes());
            hash.write(&entry.extract_size.to_le_bytes());
        }
        hash.finish()
    }

    pub fn has(&self, path: &str) -> bool {
        self.toc.find(path).is_some()
    }

    /// Reads and unpacks a file.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, Error> {
        let entry = self.toc.find(path);
        let entry = entry.ok_or_else(|| format!("file not found in CPK: {path}"))?;
        Ok(entry.decode(self.read_range(entry.offset, entry.stored_size)?)?)
    }

    /// Reads a part of a file that is not compressed.
    pub fn read_part(&self, path: &str, part: Range<u64>) -> Result<Vec<u8>, Error> {
        let entry = self.toc.find(path);
        let entry = entry.ok_or_else(|| format!("file not found in CPK: {path}"))?;
        let (offset, len) = entry.part(part)?;
        Ok(self.read_range(offset, len)?)
    }

    /// Reads and unpacks files, several at once.
    pub fn read_all(&self, paths: Vec<String>) -> Vec<(String, Result<Vec<u8>, Error>)> {
        let files = in_parallel(&paths, |path| self.read(path));
        paths.into_iter().zip(files).collect()
    }

    fn read_range(&self, offset: u64, len: u64) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; len as usize];
        read_exact_at(&self.file, &mut bytes, offset)?;
        Ok(bytes)
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, bytes: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, bytes, offset)
}

/// Every read names its place, so threads that share the file do not disturb each other.
#[cfg(windows)]
fn read_exact_at(file: &File, mut bytes: &mut [u8], mut offset: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, bytes, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                bytes = &mut bytes[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Does `work` with every item on nearly all processor cores. The results are in the order of the items.
pub fn in_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    // One core stays free for the frames that are drawn meanwhile.
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = cores.saturating_sub(1).max(1);
    let next = AtomicUsize::new(0);
    let some = || {
        let mut done = Vec::new();
        while let i = next.fetch_add(1, Ordering::Relaxed)
            && let Some(item) = items.get(i)
        {
            done.push((i, work(item)));
        }
        done
    };
    let mut done = std::thread::scope(|scope| {
        // This thread works too.
        let others: Vec<_> = (1..threads.min(items.len()))
            .map(|_| scope.spawn(some))
            .collect();
        let mut done = some();
        for other in others {
            match other.join() {
                Ok(more) => done.extend(more),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        done
    });
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_keep_the_order_of_the_items() {
        let items: Vec<u64> = (0..200).collect();
        let doubled = in_parallel(&items, |i| {
            // The early ones finish last.
            std::thread::sleep(std::time::Duration::from_micros(200 - i));
            i * 2
        });
        assert!(doubled.iter().enumerate().all(|(i, d)| *d == i as u64 * 2));
        assert!(in_parallel(&[0; 0], |i| *i).is_empty());
    }

    #[test]
    fn parts_of_a_file_are_read_in_place() {
        let path = std::env::temp_dir().join(format!("toki-archive-{}", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        let archive = Archive {
            file: File::open(&path).unwrap(),
            toc: Arc::default(),
        };
        let parts = in_parallel(&[0, 3, 6], |at| archive.read_range(*at, 4).unwrap());
        assert_eq!(parts, [b"0123", b"3456", b"6789"]);
        assert!(archive.read_range(8, 4).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}

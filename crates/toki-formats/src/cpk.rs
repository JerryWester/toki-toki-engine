//! CRIWARE CPK archive reader.
//!
//! Designed for **in-place, random-access reads**: the archive is never unpacked.
//! Parsing happens in phases that only need small byte ranges, so the same code
//! drives both native `std::fs::File` access and asynchronous browser `File.slice()`
//! reads:
//!
//! 1. [`CpkHeader::parse`] on the first [`CPK_PROBE_LEN`] bytes → TOC location.
//! 2. [`CpkToc::parse`] on the TOC byte range → file entries with absolute offsets.
//! 3. [`CpkEntry::decode`] on an entry's byte range → decompressed file contents.

use std::collections::HashMap;

use byteorder::{ByteOrder, LittleEndian};

use crate::crilayla;
use crate::utf::UtfTable;
use crate::{FormatError, Result};

/// FourCC magic at the start of a CRIWARE CPK archive.
pub const CPK_MAGIC: [u8; 4] = *b"CPK ";

/// FourCC magic for an unencrypted CRIWARE `@UTF` metadata table.
pub const UTF_MAGIC: [u8; 4] = *b"@UTF";

/// Minimum byte length required to parse the top-level CPK chunk header.
pub const CPK_HEADER_MIN_LEN: usize = 20;

/// Number of leading bytes that comfortably cover the CPK header packet.
pub const CPK_PROBE_LEN: usize = 0x800;

/// Size of the chunk header (`"TOC "`, `"CPK "`, ...) preceding each `@UTF` packet.
const CHUNK_HEADER_LEN: usize = 0x10;

/// Parsed top-level metadata from the start of a `.cpk` archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpkHeader {
    /// Whether the `@UTF` header table is obfuscated (XOR-encrypted).
    pub utf_encrypted: bool,
    /// Size in bytes of the header `@UTF` packet reported at offset `0x08`.
    pub header_packet_size: u64,
    /// Byte offset where the `@UTF` table begins (typically `0x10`).
    pub utf_offset: usize,
    /// Absolute offset of the `"TOC "` chunk, if present.
    pub toc_offset: Option<u64>,
    /// Size of the TOC packet (excluding the 16-byte chunk header).
    pub toc_size: u64,
    /// Absolute offset of the content region, if present.
    pub content_offset: Option<u64>,
    /// Number of files reported by the header.
    pub file_count: u64,
}

impl CpkHeader {
    /// Parses the CPK chunk header. If the full header packet is available in
    /// `bytes`, the `@UTF` header table is decoded too, populating TOC info.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < CPK_HEADER_MIN_LEN {
            return Err(FormatError::UnexpectedEof {
                expected: CPK_HEADER_MIN_LEN,
                actual: bytes.len(),
            });
        }

        let magic: [u8; 4] = bytes[0..4].try_into().unwrap();
        if magic != CPK_MAGIC {
            return Err(FormatError::InvalidMagic {
                expected: CPK_MAGIC,
                actual: magic,
            });
        }

        let header_packet_size = LittleEndian::read_u64(&bytes[8..16]);
        let utf_magic: [u8; 4] = bytes[16..20].try_into().unwrap();
        let utf_encrypted = utf_magic != UTF_MAGIC;

        let mut header = Self {
            utf_encrypted,
            header_packet_size,
            utf_offset: CHUNK_HEADER_LEN,
            toc_offset: None,
            toc_size: 0,
            content_offset: None,
            file_count: 0,
        };

        let packet_end = CHUNK_HEADER_LEN + header_packet_size as usize;
        if bytes.len() >= packet_end {
            let table = UtfTable::parse(&bytes[CHUNK_HEADER_LEN..packet_end])?;
            let nonzero = |v: Option<u64>| v.filter(|&x| x != 0);
            header.toc_offset = nonzero(table.get_u64(0, "TocOffset"));
            header.toc_size = table.get_u64(0, "TocSize").unwrap_or(0);
            header.content_offset = nonzero(table.get_u64(0, "ContentOffset"));
            header.file_count = table.get_u64(0, "Files").unwrap_or(0);
        }

        Ok(header)
    }

    /// Absolute byte range `(offset, len)` of the TOC chunk, including its 16-byte chunk header.
    pub fn toc_range(&self) -> Option<(u64, u64)> {
        self.toc_offset
            .map(|off| (off, self.toc_size + CHUNK_HEADER_LEN as u64))
    }

    /// Base added to each TOC `FileOffset` to obtain an absolute archive offset.
    fn file_offset_base(&self) -> u64 {
        match (self.toc_offset, self.content_offset) {
            (Some(t), Some(c)) => t.min(c),
            (Some(t), None) => t,
            (None, Some(c)) => c,
            (None, None) => 0,
        }
    }
}

/// A single file stored in a CPK archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpkEntry {
    /// Full path using `/` separators, e.g. `data/stage/BFsei.nsk`.
    pub path: String,
    /// Absolute offset in the archive.
    pub offset: u64,
    /// Stored (possibly compressed) size.
    pub stored_size: u64,
    /// Decompressed size.
    pub extract_size: u64,
}

impl CpkEntry {
    pub fn is_compressed(&self) -> bool {
        self.stored_size != self.extract_size
    }

    /// Where the archive has a part of this file, cut to its size, and how
    /// long that is. Only for files that are not compressed.
    pub fn part(&self, part: std::ops::Range<u64>) -> Result<(u64, u64)> {
        if self.is_compressed() {
            return Err(FormatError::Unsupported("part of a compressed file"));
        }
        let start = part.start.min(self.stored_size);
        let end = part.end.clamp(start, self.stored_size);
        Ok((self.offset + start, end - start))
    }

    /// Decodes the raw stored bytes of this entry (decompressing CRILAYLA when needed).
    pub fn decode(&self, raw: Vec<u8>) -> Result<Vec<u8>> {
        if crilayla::is_crilayla(&raw) {
            crilayla::decompress(&raw)
        } else {
            Ok(raw)
        }
    }
}

/// Decoded table of contents with path lookup.
#[derive(Debug, Clone, Default)]
pub struct CpkToc {
    pub entries: Vec<CpkEntry>,
    by_path: HashMap<String, usize>,
}

impl CpkToc {
    /// Parses the TOC chunk bytes (as returned by reading [`CpkHeader::toc_range`]).
    pub fn parse(header: &CpkHeader, toc_chunk: &[u8]) -> Result<Self> {
        if toc_chunk.len() < CHUNK_HEADER_LEN + 8 {
            return Err(FormatError::UnexpectedEof {
                expected: CHUNK_HEADER_LEN + 8,
                actual: toc_chunk.len(),
            });
        }
        if &toc_chunk[0..4] != b"TOC " {
            return Err(FormatError::InvalidMagic {
                expected: *b"TOC ",
                actual: toc_chunk[0..4].try_into().unwrap(),
            });
        }

        let table = UtfTable::parse(&toc_chunk[CHUNK_HEADER_LEN..])?;
        let base = header.file_offset_base();

        let mut entries = Vec::with_capacity(table.rows.len());
        for row in 0..table.rows.len() {
            let dir = table.get_str(row, "DirName").unwrap_or("");
            let name = table.get_str(row, "FileName").unwrap_or("");
            let path = if dir.is_empty() {
                name.to_owned()
            } else {
                format!("{}/{}", dir.trim_end_matches('/'), name)
            }
            .replace('\\', "/");

            let stored_size = table.get_u64(row, "FileSize").unwrap_or(0);
            let extract_size = table.get_u64(row, "ExtractSize").unwrap_or(stored_size);
            let offset = base + table.get_u64(row, "FileOffset").unwrap_or(0);

            entries.push(CpkEntry {
                path,
                offset,
                stored_size,
                extract_size,
            });
        }

        let by_path = entries
            .iter()
            .enumerate()
            .map(|(i, e)| (e.path.to_ascii_lowercase(), i))
            .collect();

        Ok(Self { entries, by_path })
    }

    /// Adds an entry, or replaces the one with the same path.
    pub fn insert(&mut self, entry: CpkEntry) {
        let key = entry.path.to_ascii_lowercase();
        if let Some(&i) = self.by_path.get(&key) {
            self.entries[i] = entry;
        } else {
            self.by_path.insert(key, self.entries.len());
            self.entries.push(entry);
        }
    }

    /// Case-insensitive lookup by full path.
    pub fn find(&self, path: &str) -> Option<&CpkEntry> {
        self.by_path
            .get(&path.replace('\\', "/").to_ascii_lowercase())
            .map(|&i| &self.entries[i])
    }

    /// Entries whose path starts with `prefix` (case-insensitive).
    pub fn with_prefix<'a>(&'a self, prefix: &'a str) -> impl Iterator<Item = &'a CpkEntry> + 'a {
        let prefix = prefix.to_ascii_lowercase();
        self.entries
            .iter()
            .filter(move |e| e.path.to_ascii_lowercase().starts_with(&prefix))
    }
}

/// Synchronous random-access CPK reader for native targets (reads in place; never extracts).
pub struct CpkReader<R> {
    source: R,
    pub header: CpkHeader,
    pub toc: CpkToc,
}

impl<R: std::io::Read + std::io::Seek> CpkReader<R> {
    pub fn open(mut source: R) -> std::result::Result<Self, Box<dyn std::error::Error>> {
        let probe = read_range(&mut source, 0, CPK_PROBE_LEN as u64)?;
        let mut header = CpkHeader::parse(&probe)?;
        if header.toc_offset.is_none() {
            // Header packet larger than the probe; re-read the full packet.
            let full = read_range(
                &mut source,
                0,
                CHUNK_HEADER_LEN as u64 + header.header_packet_size,
            )?;
            header = CpkHeader::parse(&full)?;
        }
        let (toc_off, toc_len) = header
            .toc_range()
            .ok_or(FormatError::Unsupported("CPK archive has no TOC"))?;
        let toc_bytes = read_range(&mut source, toc_off, toc_len)?;
        let toc = CpkToc::parse(&header, &toc_bytes)?;
        Ok(Self {
            source,
            header,
            toc,
        })
    }

    /// The table of contents alone.
    pub fn into_toc(self) -> CpkToc {
        self.toc
    }

    /// Reads and decodes a file directly from the archive into memory.
    pub fn read(&mut self, path: &str) -> std::result::Result<Vec<u8>, Box<dyn std::error::Error>> {
        let entry = self
            .toc
            .find(path)
            .cloned()
            .ok_or_else(|| format!("file not found in CPK: {path}"))?;
        self.read_entry(&entry)
    }

    pub fn read_entry(
        &mut self,
        entry: &CpkEntry,
    ) -> std::result::Result<Vec<u8>, Box<dyn std::error::Error>> {
        let raw = read_range(&mut self.source, entry.offset, entry.stored_size)?;
        Ok(entry.decode(raw)?)
    }

    /// Reads a part of a file that is not compressed.
    pub fn read_part(
        &mut self,
        path: &str,
        part: std::ops::Range<u64>,
    ) -> std::result::Result<Vec<u8>, Box<dyn std::error::Error>> {
        let entry = self
            .toc
            .find(path)
            .ok_or_else(|| format!("file not found in CPK: {path}"))?;
        let (offset, len) = entry.part(part)?;
        Ok(read_range(&mut self.source, offset, len)?)
    }
}

fn read_range<R: std::io::Read + std::io::Seek>(
    source: &mut R,
    offset: u64,
    len: u64,
) -> std::io::Result<Vec<u8>> {
    use std::io::SeekFrom;
    source.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len as usize];
    source.read_exact(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unencrypted_cpk_header() {
        let mut buf = [0u8; 32];
        buf[0..4].copy_from_slice(&CPK_MAGIC);
        LittleEndian::write_u64(&mut buf[8..16], 0x07F0);
        buf[16..20].copy_from_slice(&UTF_MAGIC);

        let header = CpkHeader::parse(&buf).expect("valid CPK header");
        assert!(!header.utf_encrypted);
        assert_eq!(header.header_packet_size, 0x07F0);
        assert_eq!(header.utf_offset, 16);
    }

    #[test]
    fn rejects_invalid_magic() {
        let buf = [0u8; 32];
        let err = CpkHeader::parse(&buf).unwrap_err();
        assert!(matches!(err, FormatError::InvalidMagic { .. }));
    }
}

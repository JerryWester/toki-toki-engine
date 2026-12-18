//! CRIWARE CPK archive header inspection and (planned) TOC extraction.
//!
//! Dragon Ball Xenoverse 2 stores its primary game data inside `data.cpk`
//! (and `data2.cpk`, etc.). The file begins with a 16-byte CPK chunk header
//! (`"CPK "` magic + encryption flag + payload size) followed by a `@UTF` table
//! describing the archive header, TOC, ITOC, and GTOC offsets.

use byteorder::{ByteOrder, LittleEndian};

use crate::{FormatError, Result};

/// FourCC magic at the start of a CRIWARE CPK archive.
pub const CPK_MAGIC: [u8; 4] = *b"CPK ";

/// FourCC magic for an unencrypted CRIWARE `@UTF` metadata table.
pub const UTF_MAGIC: [u8; 4] = *b"@UTF";

/// Minimum byte length required to parse the top-level CPK chunk header.
pub const CPK_HEADER_MIN_LEN: usize = 20;

/// Parsed top-level metadata from the start of a `.cpk` archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpkHeader {
    /// Whether the `@UTF` header table immediately following the 16-byte chunk
    /// header is obfuscated (XOR-encrypted) or stored as plaintext `@UTF`.
    pub utf_encrypted: bool,
    /// Size in bytes of the header `@UTF` packet reported at offset `0x08`.
    pub header_packet_size: u64,
    /// Byte offset where the `@UTF` table begins (typically `0x10`).
    pub utf_offset: usize,
}

impl CpkHeader {
    /// Inspects the leading bytes of a CPK file (at least 20 bytes) and validates
    /// the `"CPK "` container signature.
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

        Ok(Self {
            utf_encrypted,
            header_packet_size,
            utf_offset: 16,
        })
    }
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

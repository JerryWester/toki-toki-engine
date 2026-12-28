//! `#EMZ`: a deflate-compressed wrapper around another XV2 file (the shader
//! archives in `adam_shader/` are `#EMZ`-wrapped `#EMB` packs of compiled
//! shaders, and the technique tables are `#EMZ`-wrapped `#SDS` files).
//!
//! Layout: `"#EMZ"`, CRC-32 of the uncompressed data, uncompressed size, offset
//! of the compressed stream (always `0x10`), then a raw deflate stream.

use crate::bin_util::*;
use crate::{FormatError, Result};

/// Decompresses an `#EMZ` file and checks its size and CRC-32.
pub fn decompress(d: &[u8]) -> Result<Vec<u8>> {
    expect_magic(d, b"#EMZ")?;
    let crc = u32_at(d, 4)?;
    let size = u32_at(d, 8)? as usize;
    let offset = u32_at(d, 12)? as usize;
    check(d, offset, 0)?;
    let out = miniz_oxide::inflate::decompress_to_vec_with_limit(&d[offset..], size)
        .map_err(|_| FormatError::Unsupported("#EMZ: corrupt deflate stream"))?;
    if out.len() != size {
        return Err(FormatError::Unsupported("#EMZ: size mismatch"));
    }
    if crc32(&out) != crc {
        return Err(FormatError::Unsupported("#EMZ: CRC mismatch"));
    }
    Ok(out)
}

/// Returns the payload of an `#EMZ` file, or the bytes unchanged if they are
/// not `#EMZ`-wrapped.
pub fn maybe_decompress(d: &[u8]) -> Result<std::borrow::Cow<'_, [u8]>> {
    if d.starts_with(b"#EMZ") {
        Ok(std::borrow::Cow::Owned(decompress(d)?))
    } else {
        Ok(std::borrow::Cow::Borrowed(d))
    }
}

/// Standard (zlib/PNG) CRC-32.
pub fn crc32(data: &[u8]) -> u32 {
    /// What each value of the lowest byte does to the rest.
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut byte = 0;
        while byte < 256 {
            let mut crc = byte as u32;
            let mut bit = 0;
            while bit < 8 {
                crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
                bit += 1;
            }
            table[byte] = crc;
            byte += 1;
        }
        table
    };
    !data.iter().fold(!0u32, |crc, &b| {
        (crc >> 8) ^ TABLE[usize::from(crc as u8 ^ b)]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wrap(payload: &[u8]) -> Vec<u8> {
        let compressed = miniz_oxide::deflate::compress_to_vec(payload, 6);
        let mut d = b"#EMZ".to_vec();
        d.extend_from_slice(&crc32(payload).to_le_bytes());
        d.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        d.extend_from_slice(&0x10u32.to_le_bytes());
        d.extend_from_slice(&compressed);
        d
    }

    #[test]
    fn crc32_known_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn round_trips() {
        let payload = b"#EMB hello hello hello hello".repeat(10);
        assert_eq!(decompress(&wrap(&payload)).unwrap(), payload);
        assert_eq!(&*maybe_decompress(&payload).unwrap(), &payload[..]);
    }

    #[test]
    fn rejects_bad_crc() {
        let mut d = wrap(b"abc");
        d[4] ^= 1;
        assert!(decompress(&d).is_err());
    }
}

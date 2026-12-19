//! CRILAYLA decompression (CRIWARE's backwards LZ-style codec used inside CPK archives).
//!
//! Layout of a compressed blob:
//! ```text
//! 0x00  "CRILAYLA"
//! 0x08  u32 LE  uncompressed size (excluding the 0x100-byte raw prefix)
//! 0x0C  u32 LE  offset (from 0x10) of the 0x100-byte uncompressed prefix
//! 0x10  compressed bitstream, read backwards from its end
//! ....  0x100-byte uncompressed prefix (written at the start of the output)
//! ```

use byteorder::{ByteOrder, LittleEndian};

use crate::{FormatError, Result};

pub const CRILAYLA_MAGIC: &[u8; 8] = b"CRILAYLA";
const PREFIX_LEN: usize = 0x100;

pub fn is_crilayla(data: &[u8]) -> bool {
    data.len() >= 8 && &data[0..8] == CRILAYLA_MAGIC
}

struct BitReader<'a> {
    data: &'a [u8],
    /// Index of the next byte to fetch (moving backwards). `None` once exhausted.
    pos: isize,
    pool: u8,
    bits_left: u32,
}

impl BitReader<'_> {
    fn bits(&mut self, count: u32) -> Result<u32> {
        let mut out = 0u32;
        let mut produced = 0;
        while produced < count {
            if self.bits_left == 0 {
                if self.pos < 0x10 {
                    return Err(FormatError::Unsupported("CRILAYLA bitstream underrun"));
                }
                self.pool = self.data[self.pos as usize];
                self.bits_left = 8;
                self.pos -= 1;
            }
            let take = self.bits_left.min(count - produced);
            out <<= take;
            out |= ((self.pool as u32) >> (self.bits_left - take)) & ((1 << take) - 1);
            self.bits_left -= take;
            produced += take;
        }
        Ok(out)
    }
}

/// Decompresses a CRILAYLA blob into its original bytes.
pub fn decompress(input: &[u8]) -> Result<Vec<u8>> {
    if !is_crilayla(input) {
        return Err(FormatError::InvalidMagic {
            expected: *b"CRIL",
            actual: input.get(0..4).and_then(|s| s.try_into().ok()).unwrap_or([0; 4]),
        });
    }
    if input.len() < 0x10 + PREFIX_LEN {
        return Err(FormatError::UnexpectedEof {
            expected: 0x10 + PREFIX_LEN,
            actual: input.len(),
        });
    }

    let uncompressed_size = LittleEndian::read_u32(&input[8..12]) as usize;
    let prefix_offset = LittleEndian::read_u32(&input[12..16]) as usize + 0x10;
    let prefix = input
        .get(prefix_offset..prefix_offset + PREFIX_LEN)
        .ok_or(FormatError::UnexpectedEof {
            expected: prefix_offset + PREFIX_LEN,
            actual: input.len(),
        })?;

    let mut out = vec![0u8; PREFIX_LEN + uncompressed_size];
    out[..PREFIX_LEN].copy_from_slice(prefix);

    let mut reader = BitReader {
        data: input,
        pos: (input.len() - PREFIX_LEN - 1) as isize,
        pool: 0,
        bits_left: 0,
    };

    const VLE_LENS: [u32; 4] = [2, 3, 5, 8];
    let output_end = PREFIX_LEN + uncompressed_size - 1;
    let mut written = 0usize;

    while written < uncompressed_size {
        if reader.bits(1)? != 0 {
            let mut src = output_end - written + reader.bits(13)? as usize + 3;
            let mut length = 3usize;

            let mut level = 0;
            while level < VLE_LENS.len() {
                let v = reader.bits(VLE_LENS[level])? as usize;
                length += v;
                if v != (1 << VLE_LENS[level]) - 1 {
                    break;
                }
                level += 1;
            }
            if level == VLE_LENS.len() {
                loop {
                    let v = reader.bits(8)? as usize;
                    length += v;
                    if v != 0xFF {
                        break;
                    }
                }
            }

            for _ in 0..length {
                if written >= uncompressed_size || src > output_end {
                    return Err(FormatError::Unsupported("CRILAYLA back-reference out of range"));
                }
                out[output_end - written] = out[src];
                src -= 1;
                written += 1;
            }
        } else {
            out[output_end - written] = reader.bits(8)? as u8;
            written += 1;
        }
    }

    Ok(out)
}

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
/// Where the compressed bits begin, after the header.
const STREAM_START: usize = 0x10;

pub fn is_crilayla(data: &[u8]) -> bool {
    data.len() >= 8 && &data[0..8] == CRILAYLA_MAGIC
}

/// Reads bits from the end of the data to its start, highest bit first.
struct BitReader<'a> {
    data: &'a [u8],
    /// How many bytes from the start are not in `pool` yet.
    end: usize,
    /// The next bits, from the highest bit down.
    pool: u64,
    bits_left: u32,
}

impl BitReader<'_> {
    /// Tops the pool up to at least 57 bits while there is data.
    fn refill(&mut self) {
        // Little-endian, so the last byte ends up highest.
        if let Some(start) = self.end.checked_sub(8).filter(|&s| s >= STREAM_START) {
            let next = LittleEndian::read_u64(&self.data[start..self.end]);
            // Bits past `bits_left` are the right ones too, and are read again.
            self.pool |= next >> self.bits_left;
            let bytes = (64 - self.bits_left) / 8;
            self.end -= bytes as usize;
            self.bits_left += bytes * 8;
            return;
        }
        while self.bits_left <= 56 && self.end > STREAM_START {
            self.end -= 1;
            self.pool |= u64::from(self.data[self.end]) << (56 - self.bits_left);
            self.bits_left += 8;
        }
    }

    /// The next `count` bits, of which there can be 1 to 13.
    #[inline]
    fn bits(&mut self, count: u32) -> Result<usize> {
        if self.bits_left < count {
            self.refill();
            if self.bits_left < count {
                return Err(FormatError::Unsupported("CRILAYLA bitstream underrun"));
            }
        }
        let out = self.pool >> (64 - count);
        self.pool <<= count;
        self.bits_left -= count;
        Ok(out as usize)
    }
}

/// Decompresses a CRILAYLA blob into its original bytes.
pub fn decompress(input: &[u8]) -> Result<Vec<u8>> {
    if !is_crilayla(input) {
        return Err(FormatError::InvalidMagic {
            expected: *b"CRIL",
            actual: input
                .get(0..4)
                .and_then(|s| s.try_into().ok())
                .unwrap_or([0; 4]),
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
    let prefix =
        input
            .get(prefix_offset..prefix_offset + PREFIX_LEN)
            .ok_or(FormatError::UnexpectedEof {
                expected: prefix_offset + PREFIX_LEN,
                actual: input.len(),
            })?;

    let mut out = vec![0u8; PREFIX_LEN + uncompressed_size];
    out[..PREFIX_LEN].copy_from_slice(prefix);

    let mut reader = BitReader {
        data: input,
        end: input.len() - PREFIX_LEN,
        pool: 0,
        bits_left: 0,
    };

    const VLE_LENS: [u32; 4] = [2, 3, 5, 8];
    let out_of_range = FormatError::Unsupported("CRILAYLA back-reference out of range");
    // Written from the end to the prefix: the next byte goes before `at`.
    let mut at = out.len();
    while at > PREFIX_LEN {
        if reader.bits(1)? == 0 {
            at -= 1;
            out[at] = reader.bits(8)? as u8;
            continue;
        }
        let distance = reader.bits(13)? + 3;
        let mut length = 3;
        let mut lens = VLE_LENS.into_iter();
        // The last size repeats.
        loop {
            let count = lens.next().unwrap_or(8);
            let v = reader.bits(count)?;
            length += v;
            if v != (1 << count) - 1 {
                break;
            }
        }
        if length > at - PREFIX_LEN || at + distance > out.len() {
            return Err(out_of_range);
        }
        let to = at - length;
        if distance >= length {
            out.copy_within(to + distance..at + distance, to);
        } else {
            // It repeats what it writes.
            for i in (to..at).rev() {
                out[i] = out[i + distance];
            }
        }
        at = to;
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Packs `(value, bit count)` pairs into a file, in the order they are read.
    fn packed(size: u32, prefix: &[u8; PREFIX_LEN], codes: &[(u32, u32)]) -> Vec<u8> {
        let bits = codes
            .iter()
            .flat_map(|&(value, count)| (0..count).rev().map(move |i| (value >> i & 1) as u8));
        let bits: Vec<u8> = bits.collect();
        let byte = |bits: &[u8]| (0..8).fold(0, |b, i| b << 1 | bits.get(i).unwrap_or(&0));
        let mut stream: Vec<u8> = bits.chunks(8).map(byte).collect();
        stream.reverse();
        let mut file = CRILAYLA_MAGIC.to_vec();
        file.extend(size.to_le_bytes());
        file.extend((stream.len() as u32).to_le_bytes());
        file.extend(stream);
        file.extend(prefix);
        file
    }

    fn literal(byte: u8) -> [(u32, u32); 2] {
        [(0, 1), (u32::from(byte), 8)]
    }

    #[test]
    fn literals_and_copies_fill_the_file_from_its_end() {
        let prefix = std::array::from_fn(|i| i as u8);
        let mut codes: Vec<_> = b"cba".iter().flat_map(|b| literal(*b)).collect();
        // From 3 bytes on, 3 + 3 + 7 + 31 + 255 + 1 bytes: it repeats what it writes.
        codes.extend([(1, 1), (0, 13), (3, 2), (7, 3), (31, 5), (255, 8), (1, 8)]);
        codes.extend(literal(b'!'));
        // From 4 bytes on, 3 bytes.
        codes.extend([(1, 1), (1, 13), (0, 2)]);
        let out = decompress(&packed(307, &prefix, &codes)).unwrap();
        assert_eq!(out[..PREFIX_LEN], prefix);
        let mut expected = b"abc!".to_vec();
        expected.extend(b"abc".repeat(101));
        assert_eq!(out[PREFIX_LEN..], expected);
    }

    #[test]
    fn broken_files_are_errors() {
        let prefix = [0; PREFIX_LEN];
        let codes: Vec<_> = b"abc".iter().flat_map(|b| literal(*b)).collect();
        // The bits end early, the copy starts behind the end, and the copy is too long.
        assert!(decompress(&packed(9, &prefix, &codes)).is_err());
        let copy = |distance| [&codes[..], &[(1, 1), (distance, 13), (1, 2)]].concat();
        assert!(decompress(&packed(7, &prefix, &copy(1))).is_err());
        assert!(decompress(&packed(7, &prefix, &copy(0))).is_ok());
        assert!(decompress(&packed(6, &prefix, &copy(0))).is_err());
    }
}

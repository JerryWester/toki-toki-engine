//! Small little-endian cursor helpers shared by the XV2 binary parsers.

use byteorder::{ByteOrder, LittleEndian};

use crate::{FormatError, Result};

#[inline]
pub fn check(data: &[u8], offset: usize, len: usize) -> Result<()> {
    match offset.checked_add(len) {
        Some(end) if end <= data.len() => Ok(()),
        _ => Err(FormatError::UnexpectedEof {
            expected: offset.saturating_add(len),
            actual: data.len(),
        }),
    }
}

#[inline]
pub fn u8_at(data: &[u8], offset: usize) -> Result<u8> {
    check(data, offset, 1)?;
    Ok(data[offset])
}

#[inline]
pub fn u16_at(data: &[u8], offset: usize) -> Result<u16> {
    check(data, offset, 2)?;
    Ok(LittleEndian::read_u16(&data[offset..]))
}

#[inline]
pub fn i16_at(data: &[u8], offset: usize) -> Result<i16> {
    check(data, offset, 2)?;
    Ok(LittleEndian::read_i16(&data[offset..]))
}

#[inline]
pub fn u32_at(data: &[u8], offset: usize) -> Result<u32> {
    check(data, offset, 4)?;
    Ok(LittleEndian::read_u32(&data[offset..]))
}

#[inline]
pub fn i32_at(data: &[u8], offset: usize) -> Result<i32> {
    check(data, offset, 4)?;
    Ok(LittleEndian::read_i32(&data[offset..]))
}

#[inline]
pub fn u64_at(data: &[u8], offset: usize) -> Result<u64> {
    check(data, offset, 8)?;
    Ok(LittleEndian::read_u64(&data[offset..]))
}

#[inline]
pub fn slice_at(data: &[u8], offset: usize, len: usize) -> Result<&[u8]> {
    check(data, offset, len)?;
    Ok(&data[offset..offset + len])
}

#[inline]
pub fn f32_at(data: &[u8], offset: usize) -> Result<f32> {
    check(data, offset, 4)?;
    Ok(LittleEndian::read_f32(&data[offset..]))
}

pub fn f32s_at<const N: usize>(data: &[u8], offset: usize) -> Result<[f32; N]> {
    check(data, offset, N * 4)?;
    let mut out = [0.0; N];
    for (i, v) in out.iter_mut().enumerate() {
        *v = LittleEndian::read_f32(&data[offset + i * 4..]);
    }
    Ok(out)
}

/// IEEE 754 half-precision → `f32`.
#[inline]
pub fn half_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) & 1) as u32;
    let exp = ((h >> 10) & 0x1F) as u32;
    let mant = (h & 0x3FF) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign << 31
        } else {
            // Subnormal: normalize.
            let mut e = 127 - 15 + 1;
            let mut m = mant;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            (sign << 31) | ((e as u32) << 23) | ((m & 0x3FF) << 13)
        }
    } else if exp == 0x1F {
        (sign << 31) | (0xFF << 23) | (mant << 13)
    } else {
        (sign << 31) | ((exp + 127 - 15) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

#[inline]
pub fn half_at(data: &[u8], offset: usize) -> Result<f32> {
    Ok(half_to_f32(u16_at(data, offset)?))
}

/// Reads a NUL-terminated string starting at `offset`.
pub fn cstr_at(data: &[u8], offset: usize) -> Result<String> {
    check(data, offset, 0)?;
    let end = data[offset..]
        .iter()
        .position(|&b| b == 0)
        .map(|p| offset + p)
        .unwrap_or(data.len());
    Ok(String::from_utf8_lossy(&data[offset..end]).into_owned())
}

/// Reads a fixed-size, NUL-padded string field.
pub fn fixed_str_at(data: &[u8], offset: usize, len: usize) -> Result<String> {
    check(data, offset, len)?;
    let field = &data[offset..offset + len];
    let end = field.iter().position(|&b| b == 0).unwrap_or(len);
    Ok(String::from_utf8_lossy(&field[..end]).into_owned())
}

pub fn expect_magic(data: &[u8], magic: &[u8; 4]) -> Result<()> {
    check(data, 0, 4)?;
    if &data[0..4] != magic {
        return Err(FormatError::InvalidMagic {
            expected: *magic,
            actual: data[0..4].try_into().unwrap(),
        });
    }
    Ok(())
}

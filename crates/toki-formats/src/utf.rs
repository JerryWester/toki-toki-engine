//! CRIWARE `@UTF` table parser.
//!
//! `@UTF` tables are the columnar metadata containers used throughout CPK
//! archives (header, TOC, ETOC, ITOC, GTOC). All multi-byte values are big-endian.
//! Tables may be obfuscated with a simple multiplicative XOR stream cipher.

use byteorder::{BigEndian, ByteOrder};

use crate::{FormatError, Result};

const STORAGE_MASK: u8 = 0xF0;
const TYPE_MASK: u8 = 0x0F;

const STORAGE_ZERO: u8 = 0x10;
const STORAGE_CONSTANT: u8 = 0x30;
const STORAGE_PER_ROW: u8 = 0x50;

/// A decoded cell value.
#[derive(Debug, Clone, PartialEq)]
pub enum UtfValue {
    U8(u8),
    I8(i8),
    U16(u16),
    I16(i16),
    U32(u32),
    I32(i32),
    U64(u64),
    I64(i64),
    F32(f32),
    F64(f64),
    String(String),
    /// `(offset, size)` into the table's data pool, resolved to bytes.
    Data(Vec<u8>),
    /// Column has zero storage (no value present).
    Empty,
}

impl UtfValue {
    /// Interprets any integral value as `u64`.
    pub fn as_u64(&self) -> Option<u64> {
        Some(match *self {
            UtfValue::U8(v) => v as u64,
            UtfValue::I8(v) => v as u64,
            UtfValue::U16(v) => v as u64,
            UtfValue::I16(v) => v as u64,
            UtfValue::U32(v) => v as u64,
            UtfValue::I32(v) => v as u64,
            UtfValue::U64(v) => v,
            UtfValue::I64(v) => v as u64,
            _ => return None,
        })
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            UtfValue::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            UtfValue::Data(d) => Some(d),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct UtfColumn {
    pub name: String,
    pub flags: u8,
    /// Constant value for `STORAGE_CONSTANT` columns.
    constant: Option<UtfValue>,
}

/// A fully decoded `@UTF` table.
#[derive(Debug, Clone)]
pub struct UtfTable {
    pub name: String,
    pub columns: Vec<UtfColumn>,
    pub rows: Vec<Vec<UtfValue>>,
}

/// Decrypts a CRI-obfuscated `@UTF` packet in place.
pub fn decrypt_utf(data: &mut [u8]) {
    let mut m: u32 = 0x0000_655F;
    let t: u32 = 0x0000_4115;
    for b in data.iter_mut() {
        *b ^= (m & 0xFF) as u8;
        m = m.wrapping_mul(t);
    }
}

fn need(bytes: &[u8], end: usize) -> Result<()> {
    if bytes.len() < end {
        Err(FormatError::UnexpectedEof {
            expected: end,
            actual: bytes.len(),
        })
    } else {
        Ok(())
    }
}

fn read_cstr(pool: &[u8], offset: usize) -> String {
    if offset >= pool.len() {
        return String::new();
    }
    let end = pool[offset..]
        .iter()
        .position(|&b| b == 0)
        .map(|p| offset + p)
        .unwrap_or(pool.len());
    String::from_utf8_lossy(&pool[offset..end]).into_owned()
}

impl UtfTable {
    /// Parses a `@UTF` table, decrypting it first if it is obfuscated.
    pub fn parse(raw: &[u8]) -> Result<Self> {
        need(raw, 8)?;
        let mut owned;
        let bytes: &[u8] = if &raw[0..4] == b"@UTF" {
            raw
        } else {
            owned = raw.to_vec();
            decrypt_utf(&mut owned);
            if &owned[0..4] != b"@UTF" {
                return Err(FormatError::InvalidMagic {
                    expected: *b"@UTF",
                    actual: owned[0..4].try_into().unwrap(),
                });
            }
            &owned
        };

        let table_size = BigEndian::read_u32(&bytes[4..8]) as usize;
        need(bytes, 8 + table_size)?;
        let body = &bytes[8..8 + table_size];
        need(body, 24)?;

        // The first half is a version: 0 in archives, 1 in sound files.
        let rows_offset = BigEndian::read_u16(&body[2..4]) as usize;
        let strings_offset = BigEndian::read_u32(&body[4..8]) as usize;
        let data_offset = BigEndian::read_u32(&body[8..12]) as usize;
        let name_offset = BigEndian::read_u32(&body[12..16]) as usize;
        let num_columns = BigEndian::read_u16(&body[16..18]) as usize;
        let row_length = BigEndian::read_u16(&body[18..20]) as usize;
        let num_rows = BigEndian::read_u32(&body[20..24]) as usize;

        let strings = body
            .get(strings_offset..data_offset.max(strings_offset))
            .unwrap_or(&[]);
        let data_pool = body.get(data_offset..).unwrap_or(&[]);
        let name = read_cstr(strings, name_offset);

        let mut cursor = 24usize;
        let mut columns = Vec::with_capacity(num_columns);
        for _ in 0..num_columns {
            need(body, cursor + 5)?;
            let flags = body[cursor];
            let col_name_off = BigEndian::read_u32(&body[cursor + 1..cursor + 5]) as usize;
            cursor += 5;
            let mut constant = None;
            if flags & STORAGE_MASK == STORAGE_CONSTANT {
                let (value, size) =
                    read_value(body, cursor, flags & TYPE_MASK, strings, data_pool)?;
                constant = Some(value);
                cursor += size;
            }
            columns.push(UtfColumn {
                name: read_cstr(strings, col_name_off),
                flags,
                constant,
            });
        }

        let mut rows = Vec::with_capacity(num_rows);
        for r in 0..num_rows {
            let mut pos = rows_offset + r * row_length;
            let mut row = Vec::with_capacity(num_columns);
            for col in &columns {
                let value = match col.flags & STORAGE_MASK {
                    STORAGE_ZERO => UtfValue::Empty,
                    STORAGE_CONSTANT => col.constant.clone().unwrap_or(UtfValue::Empty),
                    STORAGE_PER_ROW => {
                        let (v, size) =
                            read_value(body, pos, col.flags & TYPE_MASK, strings, data_pool)?;
                        pos += size;
                        v
                    }
                    _ => UtfValue::Empty,
                };
                row.push(value);
            }
            rows.push(row);
        }

        Ok(Self {
            name,
            columns,
            rows,
        })
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }

    pub fn get(&self, row: usize, column: &str) -> Option<&UtfValue> {
        let idx = self.column_index(column)?;
        self.rows.get(row)?.get(idx)
    }

    pub fn get_u64(&self, row: usize, column: &str) -> Option<u64> {
        self.get(row, column)?.as_u64()
    }

    pub fn get_str(&self, row: usize, column: &str) -> Option<&str> {
        self.get(row, column)?.as_str()
    }

    pub fn get_bytes(&self, row: usize, column: &str) -> Option<&[u8]> {
        self.get(row, column)?.as_bytes()
    }

    /// A table inside a cell; `None` if the cell is empty.
    pub fn get_table(&self, row: usize, column: &str) -> Result<Option<UtfTable>> {
        match self.get_bytes(row, column) {
            None | Some([]) => Ok(None),
            Some(bytes) => UtfTable::parse(bytes).map(Some),
        }
    }
}

fn read_value(
    body: &[u8],
    pos: usize,
    ty: u8,
    strings: &[u8],
    data_pool: &[u8],
) -> Result<(UtfValue, usize)> {
    let size = match ty {
        0 | 1 => 1,
        2 | 3 => 2,
        4 | 5 | 8 => 4,
        6 | 7 | 9 => 8,
        0xA => 4,
        0xB => 8,
        _ => return Err(FormatError::Unsupported("unknown @UTF column type")),
    };
    need(body, pos + size)?;
    let b = &body[pos..pos + size];
    let value = match ty {
        0 => UtfValue::U8(b[0]),
        1 => UtfValue::I8(b[0] as i8),
        2 => UtfValue::U16(BigEndian::read_u16(b)),
        3 => UtfValue::I16(BigEndian::read_i16(b)),
        4 => UtfValue::U32(BigEndian::read_u32(b)),
        5 => UtfValue::I32(BigEndian::read_i32(b)),
        6 => UtfValue::U64(BigEndian::read_u64(b)),
        7 => UtfValue::I64(BigEndian::read_i64(b)),
        8 => UtfValue::F32(BigEndian::read_f32(b)),
        9 => UtfValue::F64(BigEndian::read_f64(b)),
        0xA => UtfValue::String(read_cstr(strings, BigEndian::read_u32(b) as usize)),
        0xB => {
            let off = BigEndian::read_u32(&b[0..4]) as usize;
            let len = BigEndian::read_u32(&b[4..8]) as usize;
            UtfValue::Data(data_pool.get(off..off + len).unwrap_or(&[]).to_vec())
        }
        _ => unreachable!(),
    };
    Ok((value, size))
}

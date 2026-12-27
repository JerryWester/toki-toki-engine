//! `.iggytex` packs: the textures of an `.iggy` menu movie.

use crate::bin_util::{check, u32_at};
use crate::{FormatError, Result};

const MAGIC: &[u8] = b"oggytex\0";
/// Id, size, offset and a zero.
const ENTRY_SIZE: usize = 16;

/// The `.dds` files in the pack, in its order.
pub fn iggytex_textures(d: &[u8]) -> Result<Vec<&[u8]>> {
    check(d, 0, MAGIC.len())?;
    if !d.starts_with(MAGIC) {
        return Err(FormatError::InvalidMagic {
            expected: *b"oggy",
            actual: [d[0], d[1], d[2], d[3]],
        });
    }
    let count = u32_at(d, 8)? as usize;
    let table = u32_at(d, 12)? as usize;
    // Also keeps a broken count from asking for too much memory.
    check(d, table, count.saturating_mul(ENTRY_SIZE))?;
    (0..count)
        .map(|index| {
            let entry = table + index * ENTRY_SIZE;
            let size = u32_at(d, entry + 4)? as usize;
            let offset = u32_at(d, entry + 8)? as usize;
            check(d, offset, size)?;
            Ok(&d[offset..offset + size])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pack(textures: &[&[u8]]) -> Vec<u8> {
        let mut d = MAGIC.to_vec();
        let mut words = vec![textures.len() as u32, 16];
        let mut offset = 16 + textures.len() * ENTRY_SIZE;
        for (id, texture) in textures.iter().enumerate() {
            words.extend([id as u32, texture.len() as u32, offset as u32, 0]);
            offset += texture.len();
        }
        d.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        d.extend(textures.concat());
        d
    }

    #[test]
    fn finds_every_texture() {
        let d = pack(&[b"first", b"second one"]);
        let found = iggytex_textures(&d).unwrap();
        assert_eq!(found, [&b"first"[..], b"second one"]);
        assert!(iggytex_textures(&pack(&[])).unwrap().is_empty());
    }

    #[test]
    fn broken_packs_are_errors() {
        let d = pack(&[b"first"]);
        for len in 0..d.len() {
            assert!(iggytex_textures(&d[..len]).is_err(), "{len}");
        }
        let mut many = d.clone();
        many[8..12].fill(0xff);
        assert!(iggytex_textures(&many).is_err());
        assert!(iggytex_textures(b"#EMB\0\0\0\0\0\0\0\0\0\0\0\0").is_err());
    }
}

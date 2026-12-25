//! `#ERS` (`data/vfx/vfx_spec.ers`) master VFX package lookup table.
//!
//! Layout comes from `DBXV2/Game/Vfx/Manager.cpp` (`SpecFile`, `SpecGroup`,
//! `SpecEntry`). Maps `(group/bank, entry_id)` to a relative `.eepk` path
//! under `data/vfx/`.

use crate::bin_util::*;
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#ERS";

/// One entry in a `#ERS` group (`SpecEntry`, `0x10` bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErsEntry {
    pub id: u16,
    pub unk02: u16,
    pub name: String,
    /// Relative path under `data/vfx/` (e.g. `"cmn/BTL_CMN.eepk"`).
    pub path: String,
}

impl ErsEntry {
    /// Full CPK path (`"data/vfx/<path>"`), matching `ResourceContainer::BuildPath`.
    pub fn cpk_path(&self) -> String {
        format!("data/vfx/{}", self.path)
    }
}

/// One bank/group in a `#ERS` file (`SpecGroup`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErsGroup {
    pub index: usize,
    pub entries: Vec<ErsEntry>,
}

/// Parsed `#ERS` file (`SpecFile`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErsFile {
    pub groups: Vec<Option<ErsGroup>>,
}

impl ErsFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        if d.len() < 0x18 {
            return Err(FormatError::UnexpectedEof {
                expected: 0x18,
                actual: d.len(),
            });
        }
        let group_count = u16_at(d, 0x0C)? as usize;
        let groups_off = u32_at(d, 0x14)? as usize;
        let mut groups = Vec::with_capacity(group_count);

        for gi in 0..group_count {
            let g_off = u32_at(d, groups_off + gi * 4)? as usize;
            if g_off == 0 {
                groups.push(None);
                continue;
            }
            let entry_count = u16_at(d, g_off + 0x0A)? as usize;
            let entries_off = u32_at(d, g_off + 0x0C)? as usize;
            let mut entries = Vec::new();
            if entries_off != 0 {
                for ei in 0..entry_count {
                    let rel = u32_at(d, g_off + entries_off + ei * 4)? as usize;
                    if rel == 0 {
                        continue;
                    }
                    let e_off = g_off + rel;
                    let id = u16_at(d, e_off)?;
                    let unk02 = u16_at(d, e_off + 2)?;
                    let name = fixed_str_at(d, e_off + 4, 8)?;
                    let path_rel = u32_at(d, e_off + 0x0C)? as usize;
                    let path = if path_rel != 0 {
                        cstr_at(d, e_off + path_rel)?
                    } else {
                        String::new()
                    };
                    entries.push(ErsEntry {
                        id,
                        unk02,
                        name,
                        path,
                    });
                }
            }
            groups.push(Some(ErsGroup { index: gi, entries }));
        }
        Ok(Self { groups })
    }

    /// Looks up an entry by `(group_index, entry_id)`.
    pub fn find(&self, group: usize, id: u16) -> Option<&ErsEntry> {
        self.groups
            .get(group)?
            .as_ref()?
            .entries
            .iter()
            .find(|e| e.id == id)
    }

    /// Looks up an entry by `(group_index, name)` (case-insensitive).
    pub fn find_by_name(&self, group: usize, name: &str) -> Option<&ErsEntry> {
        self.groups
            .get(group)?
            .as_ref()?
            .entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_magic_and_short_input() {
        assert!(ErsFile::parse(b"NOPE").is_err());
        assert!(ErsFile::parse(b"#ERS\x00\x00").is_err());
    }

    #[test]
    fn parses_minimal_ers_header() {
        let mut buf = vec![0u8; 0x18];
        buf[0..4].copy_from_slice(b"#ERS");
        let ers = ErsFile::parse(&buf).expect("empty ERS");
        assert!(ers.groups.is_empty());
        assert!(ers.find_by_name(0, "CMN").is_none());
    }
}

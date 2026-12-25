//! `#EMB` binary packs (used for texture banks) and `#EMM` material sets.

use crate::Result;
use crate::bin_util::*;

#[derive(Debug, Clone)]
pub struct EmbEntry {
    pub name: Option<String>,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct Emb {
    pub entries: Vec<EmbEntry>,
}

impl Emb {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#EMB")?;
        let count = u32_at(d, 0x0C)? as usize;
        let table = u32_at(d, 0x18)? as usize;
        let names = u32_at(d, 0x1C)? as usize;

        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let e = table + i * 8;
            let off = e + u32_at(d, e)? as usize;
            let size = u32_at(d, e + 4)? as usize;
            check(d, off, size)?;
            let name = if names != 0 {
                let n = u32_at(d, names + i * 4)? as usize;
                (n != 0).then(|| cstr_at(d, n)).transpose()?
            } else {
                None
            };
            entries.push(EmbEntry {
                name,
                data: d[off..off + size].to_vec(),
            });
        }
        Ok(Self { entries })
    }
}

#[derive(Debug, Clone)]
pub struct EmmParam {
    pub name: String,
    pub ty: u32,
    pub raw: u32,
}

impl EmmParam {
    pub fn as_f32(&self) -> f32 {
        if self.ty == 0 {
            f32::from_bits(self.raw)
        } else {
            self.raw as f32
        }
    }
}

#[derive(Debug, Clone)]
pub struct EmmMaterial {
    pub name: String,
    pub shader: String,
    pub params: Vec<EmmParam>,
}

impl EmmMaterial {
    pub fn param(&self, name: &str) -> Option<&EmmParam> {
        self.params
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Debug, Clone, Default)]
pub struct Emm {
    pub materials: Vec<EmmMaterial>,
}

impl Emm {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#EMM")?;
        let section = u32_at(d, 0x0C)? as usize;
        let count = u32_at(d, section)? as usize;
        let mut materials = Vec::with_capacity(count);
        for i in 0..count {
            let off = u32_at(d, section + 4 + i * 4)? as usize;
            if off == 0 {
                continue;
            }
            let m = section + off;
            let name = fixed_str_at(d, m, 32)?;
            let shader = fixed_str_at(d, m + 32, 32)?;
            let param_count = u16_at(d, m + 64)? as usize;
            let mut params = Vec::with_capacity(param_count);
            for p in 0..param_count {
                let po = m + 68 + p * 40;
                params.push(EmmParam {
                    name: fixed_str_at(d, po, 32)?,
                    ty: u32_at(d, po + 32)?,
                    raw: u32_at(d, po + 36)?,
                });
            }
            materials.push(EmmMaterial {
                name,
                shader,
                params,
            });
        }
        Ok(Self { materials })
    }

    pub fn find(&self, name: &str) -> Option<&EmmMaterial> {
        self.materials.iter().find(|m| m.name == name)
    }

    /// Parses `#EMM` preserving slot indices (empty offset slots become `None`),
    /// needed by `#EMP` and `#ETR` material indices.
    pub fn parse_indexed(d: &[u8]) -> Result<Vec<Option<EmmMaterial>>> {
        expect_magic(d, b"#EMM")?;
        let section = u32_at(d, 0x0C)? as usize;
        let count = u32_at(d, section)? as usize;
        let mut materials = Vec::with_capacity(count);
        for i in 0..count {
            let off = u32_at(d, section + 4 + i * 4)? as usize;
            if off == 0 {
                materials.push(None);
                continue;
            }
            let m = section + off;
            let name = fixed_str_at(d, m, 32)?;
            let shader = fixed_str_at(d, m + 32, 32)?;
            let param_count = u16_at(d, m + 64)? as usize;
            let mut params = Vec::with_capacity(param_count);
            for p in 0..param_count {
                let po = m + 68 + p * 40;
                params.push(EmmParam {
                    name: fixed_str_at(d, po, 32)?,
                    ty: u32_at(d, po + 32)?,
                    raw: u32_at(d, po + 36)?,
                });
            }
            materials.push(Some(EmmMaterial {
                name,
                shader,
                params,
            }));
        }
        Ok(materials)
    }
}

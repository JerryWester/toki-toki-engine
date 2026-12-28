//! `#SDS` technique tables (`adam_shader/technique_*_sds.emz`).
//!
//! Each record is one line of text: the technique name (the shader name an
//! `.emm` material uses), its vertex and pixel shader names, then tab-separated
//! driver groups such as `/MtxP W WVP`, `/GblP EyePos_VS LightVec0_VS`,
//! `/VsP TexScrl0_VS`, `/PsP MatCol0_PS MatScale0_PS`. The driver names are the
//! `Eva::EmShaderDriver*` classes the game attaches to the technique.
//!
//! Layout: `"#SDS"`, `u16` byte-order mark, `u16` header size, `u32` 0,
//! `u32` record count, then `count` absolute `u32` offsets of NUL-terminated
//! records.

use std::collections::HashMap;

use crate::Result;
use crate::bin_util::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Technique {
    pub name: String,
    pub vertex_shader: String,
    pub pixel_shader: String,
    /// Driver groups keyed by their tag without the slash (`MtxP`, `GblP`, `VsP`, `PsP`).
    pub drivers: Vec<(String, Vec<String>)>,
}

impl Technique {
    /// The drivers in one group, e.g. `drivers_in("PsP")`.
    pub fn drivers_in(&self, group: &str) -> &[String] {
        self.drivers
            .iter()
            .find(|(g, _)| g == group)
            .map(|(_, d)| d.as_slice())
            .unwrap_or(&[])
    }

    fn parse_record(text: &str) -> Option<Self> {
        let mut fields = text.split('\t');
        let mut head = fields.next()?.split_whitespace();
        let name = head.next()?.to_owned();
        let vertex_shader = head.next()?.to_owned();
        let pixel_shader = head.next()?.to_owned();
        let drivers = fields
            .filter_map(|f| {
                let mut words = f.split_whitespace();
                let tag = words.next()?.strip_prefix('/')?.to_owned();
                Some((tag, words.map(str::to_owned).collect()))
            })
            .collect();
        Some(Self {
            name,
            vertex_shader,
            pixel_shader,
            drivers,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sds {
    pub techniques: Vec<Technique>,
    by_name: HashMap<String, usize>,
}

impl Sds {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"#SDS")?;
        let header = u16_at(d, 6)? as usize;
        let count = u32_at(d, 12)? as usize;
        let mut techniques = Vec::with_capacity(count);
        for i in 0..count {
            let off = u32_at(d, header + i * 4)? as usize;
            if let Some(t) = Technique::parse_record(&cstr_at(d, off)?) {
                techniques.push(t);
            }
        }
        let by_name = techniques
            .iter()
            .enumerate()
            .map(|(i, t)| (t.name.to_ascii_uppercase(), i))
            .collect();
        Ok(Self {
            techniques,
            by_name,
        })
    }

    /// Looks a technique up by the shader name an `.emm` material uses (case-insensitive).
    pub fn find(&self, name: &str) -> Option<&Technique> {
        self.by_name
            .get(&name.to_ascii_uppercase())
            .map(|&i| &self.techniques[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(records: &[&str]) -> Vec<u8> {
        let header = 0x14usize;
        let mut d = b"#SDS".to_vec();
        d.extend_from_slice(&0xFFFEu16.to_le_bytes());
        d.extend_from_slice(&(header as u16).to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        d.extend_from_slice(&(records.len() as u32).to_le_bytes());
        d.extend_from_slice(&0u32.to_le_bytes());
        let mut off = header + records.len() * 4;
        let mut table = Vec::new();
        let mut text = Vec::new();
        for r in records {
            table.extend_from_slice(&(off as u32).to_le_bytes());
            text.extend_from_slice(r.as_bytes());
            text.push(0);
            off += r.len() + 1;
        }
        d.truncate(header);
        d.extend_from_slice(&table);
        d.extend_from_slice(&text);
        d
    }

    #[test]
    fn parses_records() {
        let d = build(&[
            "TOON TOON_W_VS TOON_PS\t/MtxP W WVP\t/PsP MatScale0_PS",
            "TOON_UNIF_EYE TOON_UNIF_EYE_W_VS TOON_UNIF_EYE_PS\t/VsP TexScrl0_VS",
        ]);
        let sds = Sds::parse(&d).unwrap();
        assert_eq!(sds.techniques.len(), 2);
        let t = sds.find("toon_unif_eye").unwrap();
        assert_eq!(t.vertex_shader, "TOON_UNIF_EYE_W_VS");
        assert_eq!(t.pixel_shader, "TOON_UNIF_EYE_PS");
        assert_eq!(t.drivers_in("VsP"), ["TexScrl0_VS"]);
        assert_eq!(sds.find("TOON").unwrap().drivers_in("MtxP"), ["W", "WVP"]);
        assert!(sds.find("TOON").unwrap().drivers_in("GblP").is_empty());
    }
}

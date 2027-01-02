//! The game's shader library: the `adam_shader/*.emz` archives, read in place.
//!
//! Each archive is an [`emz`](crate::emz)-wrapped `#EMB` of compiled shaders
//! (`.xvu` vertex, `.xpu` pixel, `.xcu` compute) or a `#SDS` technique table
//! naming a vertex + pixel shader pair per material shader name (the `shader`
//! field of an `.emm` material).

use std::collections::BTreeMap;

use crate::dxbc::Shader;
use crate::emb::Emb;
use crate::sds::{Sds, Technique};
use crate::{FormatError, Result, emz};

/// The archives the renderer reads, in load order. The `_ngg` variants hold
/// the same names for another configuration and are not needed.
pub const ARCHIVE_FILES: &[&str] = &[
    "shader_age_vs.emz",
    "shader_age_ps.emz",
    "shader_default_vs.emz",
    "shader_default_ps.emz",
    "technique_age_sds.emz",
    "technique_default_sds.emz",
];

/// The water shaders of the game's "Enhanced Graphics" setting. Its other
/// shaders are the same as in the plain archives, so it only has to be added
/// before those.
pub const ENHANCED_WATER_FILE: &str = "shader_age_ps_ngg.emz";

/// Picks the archive paths out of a CPK's file list, in load order. The
/// folder's position in the CPK varies, so files are matched by the end of
/// their path (`.../adam_shader/<file>`, any case).
pub fn archive_paths<'a>(all: impl IntoIterator<Item = &'a str>) -> Vec<&'a str> {
    let mut found = [None; ARCHIVE_FILES.len()];
    for path in all {
        let mut parts = path.rsplit(['/', '\\']);
        let (file, folder) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if folder.to_ascii_lowercase().ends_with("adam_shader")
            && let Some(i) = (ARCHIVE_FILES.iter()).position(|f| f.eq_ignore_ascii_case(file))
        {
            found[i].get_or_insert(path);
        }
    }
    found.into_iter().flatten().collect()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShaderArchive {
    /// Lower-case shader name with extension → DXBC bytecode.
    shaders: BTreeMap<String, Vec<u8>>,
    tables: Vec<Sds>,
    /// Whether [`ENHANCED_WATER_FILE`] is in here.
    pub enhanced: bool,
}

impl ShaderArchive {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds one archive file (compressed or not). Earlier files win on
    /// duplicate shader names.
    pub fn add_file(&mut self, raw: &[u8]) -> Result<()> {
        let data = emz::maybe_decompress(raw)?;
        match data.get(..4) {
            Some(b"#EMB") => {
                let emb = Emb::parse(&data)?;
                for entry in emb.entries {
                    if let Some(name) = entry.name {
                        self.shaders
                            .entry(name.to_ascii_lowercase())
                            .or_insert(entry.data);
                    }
                }
                Ok(())
            }
            Some(b"#SDS") => {
                self.tables.push(Sds::parse(&data)?);
                Ok(())
            }
            _ => Err(FormatError::Unsupported("shader archive: not #EMB or #SDS")),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.shaders.is_empty()
    }

    pub fn shader_count(&self) -> usize {
        self.shaders.len()
    }

    /// Every shader as `(name, bytecode)`, sorted by name.
    pub fn shaders(&self) -> impl Iterator<Item = (&str, &[u8])> {
        self.shaders.iter().map(|(k, v)| (k.as_str(), v.as_slice()))
    }

    /// Every technique of every table, in load order.
    pub fn techniques(&self) -> impl Iterator<Item = &Technique> {
        self.tables.iter().flat_map(|t| t.techniques.iter())
    }

    /// A technique by material shader name (case-insensitive).
    pub fn technique(&self, name: &str) -> Option<&Technique> {
        self.tables.iter().find_map(|t| t.find(name))
    }

    /// Raw bytecode of a shader named as a technique names it (no extension).
    pub fn bytecode(&self, name: &str, extension: &str) -> Option<&[u8]> {
        let lower = name.to_ascii_lowercase();
        self.shaders
            .get(&format!("{lower}.{extension}"))
            .or_else(|| self.shaders.get(&lower))
            .map(Vec::as_slice)
    }

    /// Parses a technique's vertex and pixel shaders.
    pub fn technique_shaders(&self, t: &Technique) -> Result<(Shader, Shader)> {
        let vs = self
            .bytecode(&t.vertex_shader, "xvu")
            .ok_or(FormatError::Unsupported(
                "technique's vertex shader is missing",
            ))?;
        let ps = self
            .bytecode(&t.pixel_shader, "xpu")
            .ok_or(FormatError::Unsupported(
                "technique's pixel shader is missing",
            ))?;
        Ok((Shader::parse(vs)?, Shader::parse(ps)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_paths_match_by_suffix_in_load_order() {
        let toc = [
            "data/ADAM_SHADER/technique_age_sds.emz",
            "data/adam_shader/shader_age_vs_ngg.emz",
            "data/adam_shader/shader_age_vs.emz",
            "chara/GOK/GOK.esk",
        ];
        assert_eq!(
            archive_paths(toc),
            vec![
                "data/adam_shader/shader_age_vs.emz",
                "data/ADAM_SHADER/technique_age_sds.emz"
            ]
        );
    }
}

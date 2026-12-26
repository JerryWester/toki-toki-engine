//! Pure in-memory `.eepk` VFX package assembly (`ResourceContainer.cpp`).
//!
//! Works identically across native CPK reads, WASM `File.slice()` reads, and
//! offline tools without ever extracting files to disk.

use std::sync::Arc;

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::ecf::EcfFile;
use toki_formats::eepk::{EepkFile, PoolKind};
use toki_formats::ema::EmaFile;
use toki_formats::emb::{Emb, Emm};
use toki_formats::emo::EmoFile;
use toki_formats::emp::EmpFile;
use toki_formats::etr::EtrFile;

use crate::vfx::{VfxObjectAsset, VfxPackageAsset};

/// Returns the parent directory prefix (with trailing `/`) of a CPK path.
pub fn dir_of(path: &str) -> String {
    path.rsplit_once('/')
        .map(|(d, _)| format!("{d}/"))
        .unwrap_or_default()
}

/// Lists every companion CPK path referenced by `eepk` (all `.pbind.emb`,
/// `.ptcl.emm`, `.ptcl.emb`, `.tbind.emb`, `.trc.emm`, `.trc.emb`,
/// `.cbind.emb`, `.emo`, `.emm`, `.emb`, `.ema`, loose `.emp`/`.etr`/`.ecf`).
pub fn package_dependency_paths(eepk: &EepkFile, eepk_path: &str) -> Vec<String> {
    let dir = dir_of(eepk_path);
    let mut paths = Vec::new();
    let mut push = |name: &str| {
        if !name.is_empty() {
            let full = format!("{dir}{name}");
            if !paths.contains(&full) {
                paths.push(full);
            }
        }
    };

    for pool in &eepk.pools {
        if let Some(c) = &pool.collection_file {
            push(c);
        }
        if let Some(m) = &pool.material_file {
            push(m);
        }
        if let Some(t) = &pool.texture_file {
            push(t);
        }
        match pool.kind {
            PoolKind::Object => {
                for el in &pool.elements {
                    for f in &el.files {
                        if matches!(f.kind, 0..=3) {
                            push(&f.name);
                        }
                    }
                }
            }
            PoolKind::Particle if pool.collection_file.is_none() => {
                for el in &pool.elements {
                    for f in &el.files {
                        if f.kind == 4 {
                            push(&f.name);
                        }
                    }
                }
            }
            PoolKind::Trace if pool.collection_file.is_none() => {
                for el in &pool.elements {
                    for f in &el.files {
                        if f.kind == 5 {
                            push(&f.name);
                        }
                    }
                }
            }
            PoolKind::ColorFade | PoolKind::Light if pool.collection_file.is_none() => {
                for el in &pool.elements {
                    for f in &el.files {
                        push(&f.name);
                    }
                }
            }
            _ => {}
        }
    }
    paths
}

fn decode_emb_textures(bytes: &[u8]) -> Vec<RgbaImage> {
    let Ok(emb) = Emb::parse(bytes) else {
        return Vec::new();
    };
    emb.entries
        .iter()
        .map(|e| {
            decode_dds(&e.data).unwrap_or_else(|_| RgbaImage {
                width: 1,
                height: 1,
                mips: vec![vec![255, 255, 255, 255]],
            })
        })
        .collect()
}

/// Assembles a [`VfxPackageAsset`] from a parsed [`EepkFile`] and an in-memory
/// lookup closure over its companion files.
pub fn build_vfx_package<'a>(
    key: (i16, i32),
    eepk_path: &str,
    eepk: EepkFile,
    lookup: &dyn Fn(&str) -> Option<&'a [u8]>,
) -> VfxPackageAsset {
    let dir = dir_of(eepk_path);
    let name = eepk_path
        .rsplit('/')
        .next()
        .unwrap_or(eepk_path)
        .trim_end_matches(".eepk")
        .to_owned();
    let read = |rel: &str| lookup(&format!("{dir}{rel}"));

    let mut particles = Vec::new();
    let mut particle_emm = None;
    let mut particle_textures = Vec::new();
    let mut traces = Vec::new();
    let mut trace_emm = None;
    let mut trace_textures = Vec::new();
    let mut objects = Vec::new();
    let mut color_fades = Vec::new();
    let mut lights = Vec::new();

    for pool in &eepk.pools {
        match pool.kind {
            PoolKind::Particle => {
                particle_emm = pool
                    .material_file
                    .as_deref()
                    .and_then(read)
                    .and_then(|b| Emm::parse(b).ok());
                if let Some(tb) = pool.texture_file.as_deref().and_then(read) {
                    particle_textures = decode_emb_textures(tb);
                }
                if let Some(cb) = pool.collection_file.as_deref().and_then(read) {
                    if let Ok(emb) = Emb::parse(cb) {
                        particles = emb
                            .entries
                            .iter()
                            .map(|e| EmpFile::parse(&e.data).ok().map(Arc::new))
                            .collect();
                    }
                } else {
                    particles = pool
                        .elements
                        .iter()
                        .map(|el| {
                            el.files
                                .iter()
                                .find(|f| f.kind == 4)
                                .and_then(|f| read(&f.name))
                                .and_then(|b| EmpFile::parse(b).ok())
                                .map(Arc::new)
                        })
                        .collect();
                }
            }
            PoolKind::Trace => {
                trace_emm = pool
                    .material_file
                    .as_deref()
                    .and_then(read)
                    .and_then(|b| Emm::parse(b).ok());
                if let Some(tb) = pool.texture_file.as_deref().and_then(read) {
                    trace_textures = decode_emb_textures(tb);
                }
                if let Some(cb) = pool.collection_file.as_deref().and_then(read) {
                    if let Ok(emb) = Emb::parse(cb) {
                        traces = emb
                            .entries
                            .iter()
                            .map(|e| EtrFile::parse(&e.data).ok().map(Arc::new))
                            .collect();
                    }
                } else {
                    traces = pool
                        .elements
                        .iter()
                        .map(|el| {
                            el.files
                                .iter()
                                .find(|f| f.kind == 5)
                                .and_then(|f| read(&f.name))
                                .and_then(|b| EtrFile::parse(b).ok())
                                .map(Arc::new)
                        })
                        .collect();
                }
            }
            PoolKind::Object => {
                objects = pool
                    .elements
                    .iter()
                    .map(|el| {
                        let emo = el
                            .files
                            .iter()
                            .find(|f| f.kind == 0)
                            .and_then(|f| read(&f.name))
                            .and_then(|b| EmoFile::parse(b).ok())
                            .map(Arc::new)?;
                        let emm = el
                            .files
                            .iter()
                            .find(|f| f.kind == 1)
                            .and_then(|f| read(&f.name))
                            .and_then(|b| Emm::parse(b).ok());
                        let textures = el
                            .files
                            .iter()
                            .find(|f| f.kind == 2)
                            .and_then(|f| read(&f.name))
                            .map(decode_emb_textures)
                            .unwrap_or_default();
                        let mut obj_motion = None;
                        let mut mat_motion = None;
                        for f in el.files.iter().filter(|f| f.kind == 3) {
                            let Some(ema) = read(&f.name).and_then(|b| EmaFile::parse(b).ok())
                            else {
                                continue;
                            };
                            let is_mat = f.name.to_ascii_lowercase().contains(".mat.")
                                || ema.motions.iter().flatten().any(|m| m.kind == 3);
                            if is_mat {
                                mat_motion = Some(Arc::new(ema));
                            } else {
                                obj_motion = Some(Arc::new(ema));
                            }
                        }
                        Some(VfxObjectAsset {
                            emo,
                            emm,
                            textures,
                            obj_motion,
                            mat_motion,
                        })
                    })
                    .collect();
            }
            PoolKind::ColorFade => {
                if let Some(cb) = pool.collection_file.as_deref().and_then(read) {
                    if let Ok(emb) = Emb::parse(cb) {
                        color_fades = emb
                            .entries
                            .iter()
                            .map(|e| EcfFile::parse(&e.data).ok().map(Arc::new))
                            .collect();
                    }
                } else {
                    color_fades = pool
                        .elements
                        .iter()
                        .map(|el| {
                            el.files
                                .first()
                                .and_then(|f| read(&f.name))
                                .and_then(|b| EcfFile::parse(b).ok())
                                .map(Arc::new)
                        })
                        .collect();
                }
            }
            PoolKind::Light => {
                if let Some(cb) = pool.collection_file.as_deref().and_then(read) {
                    if let Ok(emb) = Emb::parse(cb) {
                        lights = emb
                            .entries
                            .iter()
                            .map(|e| EmaFile::parse(&e.data).ok().map(Arc::new))
                            .collect();
                    }
                } else {
                    lights = pool
                        .elements
                        .iter()
                        .map(|el| {
                            el.files
                                .iter()
                                .find_map(|f| read(&f.name).and_then(|b| EmaFile::parse(b).ok()))
                                .map(Arc::new)
                        })
                        .collect();
                }
            }
        }
    }

    VfxPackageAsset {
        key,
        name,
        eepk,
        particles,
        particle_emm,
        particle_textures,
        traces,
        trace_emm,
        trace_textures,
        objects,
        color_fades,
        lights,
    }
}

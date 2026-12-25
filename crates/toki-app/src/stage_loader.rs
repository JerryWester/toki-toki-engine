//! Battle asset loading: reads the stage and fighter models straight out of a CPK
//! archive in place (never extracting to disk) and prepares simulation terrain.

use toki_formats::camera::{
    CAMERA_PATH, CHARA_MODEL_PATH, CHARA_SPEC_PATH, CameraTable, camera_ids, chara_model_spec,
};
use toki_formats::chara::CharaAsset;
use toki_formats::collision::layer;
use toki_formats::shader_archive::{ShaderArchive, archive_paths};
use toki_formats::stage::StageAsset;
use toki_formats::stage_list::{StageChoice, available_stages};
use toki_formats::vfx::{AurFile, EepkFile, ErsFile, VfxPackage, VfxPackageBlobs, VfxPackagePaths};
use toki_formats::wgsl_cache::WgslCache;
use toki_render::vfx::VfxPackageKey;
use toki_sim::{CameraParams, CameraStage, Heightfield, StageMesh, Terrain};

/// Default 1v1 roster loaded from `data.cpk`: P1 Goku (costume 0) vs P2 Vegeta (costume 0).
pub const DEFAULT_FIGHTERS: &[(u32, &str, u32)] = &[(0, "GOK", 0), (1, "VGT", 0)];

/// Ground level of the mirror void outside the raised courtyard platform.
const VOID_FLOOR: f32 = 0.0;
const GRID_HALF_EXTENT: f32 = 64.0;
const GRID_CELL: f32 = 1.0;

/// Decoded VFX packages and aura tables loaded in-place from `data.cpk`.
#[derive(Default)]
pub struct VfxBundle {
    pub aur: Option<AurFile>,
    pub packages: Vec<(VfxPackageKey, VfxPackage)>,
    pub fighter_auras: Vec<(u32, u32)>,
}

/// Combined stage + character assets assembled in memory from `data.cpk`.
pub struct BattleBundle {
    pub stage: StageAsset,
    pub characters: Vec<(u32, CharaAsset)>,
    /// The game's camera framing; `None` keeps the engine's own.
    pub camera: Option<CameraFiles>,
    /// The game's shader library (`adam_shader/*.emz`), translated to WGSL
    /// when the stage and characters are uploaded. `None` keeps the engine's own shaders.
    pub shaders: Option<ShaderArchive>,
    /// Shader translations saved by an earlier run.
    pub saved_shaders: WgslCache,
    /// Decoded VFX packages (`BTL_CMN`, `BTL_AURA`, stage `BG_*`) and aura tables.
    pub vfx: VfxBundle,
}

/// Whether to run the game's own shaders. On by default; set
/// `TOKI_GAME_SHADERS=0` to compare with the engine's shaders.
#[cfg(not(target_arch = "wasm32"))]
fn game_shaders_enabled() -> bool {
    std::env::var("TOKI_GAME_SHADERS").map_or(true, |v| v != "0")
}

/// Builds the shader library from the archive files read so far; a broken or
/// missing file only means the engine's shaders are used.
fn shader_archive(files: Vec<(&str, Result<Vec<u8>, String>)>) -> Option<ShaderArchive> {
    let mut archive = ShaderArchive::new();
    for (path, bytes) in files {
        match bytes.map(|b| archive.add_file(&b).map_err(|e| e.to_string())) {
            Ok(Ok(())) => {}
            Ok(Err(e)) | Err(e) => log::warn!("{path}: {e}"),
        }
    }
    if archive.is_empty() {
        None
    } else {
        log::info!("Loaded {} game shaders", archive.shader_count());
        Some(archive)
    }
}

/// Files that frame the battle camera for each character.
pub struct CameraFiles {
    table: CameraTable,
    chara_spec: Vec<u8>,
    chara_model: Vec<u8>,
}

impl CameraFiles {
    /// In the order [`CameraFiles::new`] takes them.
    const PATHS: [&str; 3] = [CAMERA_PATH, CHARA_SPEC_PATH, CHARA_MODEL_PATH];

    fn new(files: [Result<Vec<u8>, String>; 3]) -> Option<Self> {
        let load = || {
            let [table, chara_spec, chara_model] = files;
            Ok::<_, String>(Self {
                table: CameraTable::parse(&table?).map_err(|e| format!("{CAMERA_PATH}: {e}"))?,
                chara_spec: chara_spec?,
                chara_model: chara_model?,
            })
        };
        load()
            .inspect_err(|e| log::warn!("no battle camera values: {e}"))
            .ok()
    }

    /// Size class and camera records of a character's costume.
    pub fn chara(&self, code: &str, costume: u32) -> Option<(usize, CameraParams)> {
        let model = chara_model_spec(&self.chara_model, code).ok()??;
        let ids = camera_ids(&self.chara_spec, model.id, costume as i32).ok()??;
        Some((model.size, CameraParams::from_table(&self.table, ids)?))
    }

    /// Numeric CMS character ID (used by `aura_setting.aur`).
    pub fn chara_id(&self, code: &str) -> Option<u32> {
        let model = chara_model_spec(&self.chara_model, code).ok()??;
        u32::try_from(model.id).ok()
    }
}

const VFX_ERS_PATH: &str = "data/vfx/vfx_spec.ers";
const VFX_AUR_PATH: &str = "data/system/aura_setting.aur";

fn stage_vfx_path(ers: Option<&ErsFile>, stage_code: &str) -> Option<String> {
    if let Some(ers) = ers {
        for gid in [1u32, 11u32] {
            if let Some(group) = ers.groups.iter().find(|g| g.group_id == gid)
                && let Some(entry) = group
                    .entries
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case(stage_code))
            {
                return Some(entry.cpk_path());
            }
        }
    }
    let suffix = stage_code
        .strip_prefix("BF")
        .unwrap_or(stage_code)
        .to_ascii_uppercase();
    Some(format!("data/vfx/bg/{suffix}/BG_{suffix}.eepk"))
}

fn resolve_fighter_auras(
    aur: Option<&AurFile>,
    camera: Option<&CameraFiles>,
    characters: &[(u32, CharaAsset)],
) -> Vec<(u32, u32)> {
    let Some(aur) = aur else {
        return Vec::new();
    };
    characters
        .iter()
        .map(|(fid, chara)| {
            let aura_id = camera
                .and_then(|c| c.chara_id(&chara.code))
                .map_or(0, |cid| aur.aura_id_for_chara(cid, chara.costume));
            (*fid, aura_id)
        })
        .collect()
}

/// Simulation parameters derived from a loaded stage.
pub struct StageSetup {
    pub terrain: Terrain,
    pub arena_radius: f32,
    pub ceiling: f32,
    pub camera: CameraStage,
}

pub fn prepare(asset: &StageAsset) -> StageSetup {
    let solid = asset
        .collision
        .triangles
        .iter()
        .filter(|t| layer::is_solid(t.layer))
        .map(|t| (t.vertices, layer::is_splattable(t.layer)));
    let camera = StageMesh::new(asset.collision.on_layers(layer::stops_camera));
    let camera = CameraStage::new(&asset.code, camera);
    if let Some(mesh) = StageMesh::new_with_splat(solid) {
        log::info!("Stage collision: {} triangles", mesh.triangle_count());
        // The map's own walls bound the arena; these only catch escapes.
        let (min, max) = mesh.bounds();
        let corner = min.abs().max(max.abs());
        return StageSetup {
            arena_radius: glam::Vec2::new(corner.x, corner.z).length(),
            ceiling: max.y,
            terrain: Terrain::Mesh(mesh),
            camera,
        };
    }
    log::warn!(
        "stage {} has no collision data; using its visible floor",
        asset.code
    );

    let n = (GRID_HALF_EXTENT * 2.0 / GRID_CELL) as usize;
    let min = -GRID_HALF_EXTENT;
    let heights = asset
        .sample_heights(min, min, GRID_CELL, n, n, 40.0)
        .into_iter()
        .map(|h| h.unwrap_or(VOID_FLOOR))
        .collect();

    StageSetup {
        terrain: Terrain::Heights(Heightfield {
            min_x: min,
            min_z: min,
            cell: GRID_CELL,
            cols: n,
            rows: n,
            heights,
            fallback: VOID_FLOOR,
        }),
        arena_radius: 250.0,
        ceiling: 200.0,
        camera,
    }
}

/// Stages in a local CPK that can be loaded.
#[cfg(not(target_arch = "wasm32"))]
pub fn list_stages_in_cpk(cpk_path: &std::path::Path) -> Result<Vec<StageChoice>, String> {
    let file = std::fs::File::open(cpk_path).map_err(|e| format!("{}: {e}", cpk_path.display()))?;
    let cpk = toki_formats::cpk::CpkReader::open(std::io::BufReader::new(file))
        .map_err(|e| e.to_string())?;
    Ok(available_stages(&cpk.toc))
}

/// Reads and assembles a stage plus default fighters (Goku vs Vegeta) from a local CPK.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_battle_from_cpk(
    cpk_path: &std::path::Path,
    code: &str,
) -> Result<BattleBundle, String> {
    use std::collections::HashMap;
    use std::fs::File;
    use std::io::BufReader;
    use toki_formats::bcs::Bcs;
    use toki_formats::chara::{CharaDef, build_character};
    use toki_formats::cpk::CpkReader;
    use toki_formats::fmp::Fmp;
    use toki_formats::stage::{StageDef, build_stage, eve_map_path, map_path};

    let file = File::open(cpk_path).map_err(|e| format!("{}: {e}", cpk_path.display()))?;
    let mut cpk = CpkReader::open(BufReader::new(file)).map_err(|e| e.to_string())?;

    let mp = map_path(code);
    let mut def = if cpk.toc.find(&mp).is_some() {
        let map_bytes = cpk.read(&mp).map_err(|e| e.to_string())?;
        let fmp = Fmp::parse(&map_bytes).map_err(|e| e.to_string())?;
        StageDef::from_fmp(code, &fmp)
    } else {
        StageDef::resolve(&cpk.toc, code)
            .ok_or_else(|| format!("stage {code} not found in {}", cpk_path.display()))?
    };

    let ep = eve_map_path(code);
    if cpk.toc.find(&ep).is_some() {
        if let Ok(eve_bytes) = cpk.read(&ep) {
            if let Ok(eve_fmp) = Fmp::parse(&eve_bytes) {
                def.add_markers_from_fmp(&eve_fmp);
            }
        }
    }

    let mut stage_files = HashMap::new();
    for path in def.required_paths() {
        let bytes = cpk.read(&path).map_err(|e| format!("{path}: {e}"))?;
        stage_files.insert(path, bytes);
    }
    for path in def.optional_paths() {
        if cpk.toc.find(&path).is_none() {
            continue;
        }
        match cpk.read(&path) {
            Ok(bytes) => _ = stage_files.insert(path, bytes),
            Err(e) => log::warn!("{path}: {e}"),
        }
    }
    let stage_lookup = |p: &str| stage_files.get(p).map(Vec::as_slice);
    let stage = build_stage(&def, &stage_lookup).map_err(|e| e.to_string())?;

    let mut characters = Vec::new();
    for &(fighter_id, chara_code, costume) in DEFAULT_FIGHTERS {
        let bcs_path = CharaDef::bcs_path(chara_code);
        let bcs = match cpk.read(&bcs_path).and_then(|b| Ok(Bcs::parse(&b)?)) {
            Ok(bcs) => bcs,
            Err(err) => {
                log::warn!("{bcs_path}: {err}");
                continue;
            }
        };
        let Some(cdef) = CharaDef::resolve(&cpk.toc, chara_code, costume, &bcs) else {
            log::warn!("Character {chara_code}_{costume:03} not found in CPK");
            continue;
        };
        let mut cfiles = HashMap::new();
        for path in cdef.required_paths() {
            let bytes = cpk.read(&path).map_err(|e| format!("{path}: {e}"))?;
            cfiles.insert(path, bytes);
        }
        let clookup = |p: &str| cfiles.get(p).map(Vec::as_slice);
        match build_character(&cdef, &clookup) {
            Ok(asset) => characters.push((fighter_id, asset)),
            Err(err) => log::warn!("Failed to build {chara_code}_{costume:03}: {err}"),
        }
    }

    let camera =
        CameraFiles::new(CameraFiles::PATHS.map(|p| cpk.read(p).map_err(|e| format!("{p}: {e}"))));

    let shaders = if game_shaders_enabled() {
        let paths: Vec<String> = archive_paths(cpk.toc.entries.iter().map(|e| e.path.as_str()))
            .into_iter()
            .map(str::to_owned)
            .collect();
        shader_archive(
            paths
                .iter()
                .map(|p| (p.as_str(), cpk.read(p).map_err(|e| e.to_string())))
                .collect(),
        )
    } else {
        None
    };

    let vfx = load_vfx_from_cpk(&mut cpk, code, camera.as_ref(), &characters);

    Ok(BattleBundle {
        stage,
        characters,
        camera,
        shaders,
        saved_shaders: crate::shader_store::load(),
        vfx,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn load_vfx_from_cpk<R: std::io::Read + std::io::Seek>(
    cpk: &mut toki_formats::cpk::CpkReader<R>,
    stage_code: &str,
    camera: Option<&CameraFiles>,
    characters: &[(u32, CharaAsset)],
) -> VfxBundle {
    let ers = cpk
        .read(VFX_ERS_PATH)
        .ok()
        .and_then(|b| ErsFile::parse(&b).ok());
    let aur = cpk
        .read(VFX_AUR_PATH)
        .ok()
        .and_then(|b| AurFile::parse(&b).ok());

    let mut targets: Vec<(VfxPackageKey, String)> = vec![
        (
            VfxPackageKey::BTL_CMN,
            "data/vfx/cmn/BTL_CMN.eepk".to_owned(),
        ),
        (
            VfxPackageKey::BTL_AURA,
            "data/vfx/cmn/BTL_AURA.eepk".to_owned(),
        ),
        (
            VfxPackageKey::BTL_KDN,
            "data/vfx/cmn/BTL_KDN.eepk".to_owned(),
        ),
        (
            VfxPackageKey::BTL_CMN2,
            "data/vfx/cmn/BTL_CMN2.eepk".to_owned(),
        ),
    ];
    if let Some(bg_path) = stage_vfx_path(ers.as_ref(), stage_code)
        && cpk.toc.find(&bg_path).is_some()
    {
        targets.push((VfxPackageKey::STAGE, bg_path));
    }

    let mut packages = Vec::new();
    for (key, path) in targets {
        let Ok(eepk_bytes) = cpk.read(&path) else {
            continue;
        };
        let Ok(eepk) = EepkFile::parse(&eepk_bytes) else {
            log::warn!("Failed to parse {path}");
            continue;
        };
        let req = VfxPackagePaths::from_eepk(&eepk, &path);
        let blobs = VfxPackageBlobs {
            pbind: req.pbind.as_deref().and_then(|p| cpk.read(p).ok()),
            ptcl_emm: req.ptcl_emm.as_deref().and_then(|p| cpk.read(p).ok()),
            ptcl_emb: req.ptcl_emb.as_deref().and_then(|p| cpk.read(p).ok()),
            tbind: req.tbind.as_deref().and_then(|p| cpk.read(p).ok()),
            trc_emm: req.trc_emm.as_deref().and_then(|p| cpk.read(p).ok()),
            trc_emb: req.trc_emb.as_deref().and_then(|p| cpk.read(p).ok()),
            cbind: req.cbind.as_deref().and_then(|p| cpk.read(p).ok()),
        };
        let pkg = VfxPackage::from_blobs(&path, eepk, &blobs);
        for w in &pkg.warnings {
            log::warn!("VFX {path}: {w}");
        }
        packages.push((key, pkg));
    }

    let fighter_auras = resolve_fighter_auras(aur.as_ref(), camera, characters);
    VfxBundle {
        aur,
        packages,
        fighter_auras,
    }
}

/// Reads the table of contents of a CPK picked in the browser.
#[cfg(target_arch = "wasm32")]
async fn read_web_toc(file: &web_sys::File) -> Result<toki_formats::cpk::CpkToc, String> {
    use toki_formats::cpk::{CPK_PROBE_LEN, CpkHeader, CpkToc};

    let probe = read_blob_range(file, 0, CPK_PROBE_LEN as u64).await?;
    let mut header = CpkHeader::parse(&probe).map_err(|e| e.to_string())?;
    if header.toc_offset.is_none() {
        let full = read_blob_range(file, 0, 16 + header.header_packet_size).await?;
        header = CpkHeader::parse(&full).map_err(|e| e.to_string())?;
    }

    let (toc_off, toc_len) = header
        .toc_range()
        .ok_or_else(|| "CPK archive has no TOC".to_owned())?;
    let toc_bytes = read_blob_range(file, toc_off, toc_len).await?;
    CpkToc::parse(&header, &toc_bytes).map_err(|e| e.to_string())
}

/// Stages in a CPK picked in the browser that can be loaded.
#[cfg(target_arch = "wasm32")]
pub async fn list_stages_in_web_file(file: &web_sys::File) -> Result<Vec<StageChoice>, String> {
    Ok(available_stages(&read_web_toc(file).await?))
}

/// Reads and assembles a stage plus default fighters directly from a browser `File`
/// via random-access `Blob.slice()` reads — never loads the full CPK or unpacks to disk.
#[cfg(target_arch = "wasm32")]
pub async fn load_battle_from_web_file(
    file: &web_sys::File,
    code: &str,
) -> Result<BattleBundle, String> {
    use std::collections::HashMap;
    use toki_formats::bcs::Bcs;
    use toki_formats::chara::{CharaDef, build_character};
    use toki_formats::fmp::Fmp;
    use toki_formats::stage::{StageDef, build_stage, eve_map_path, map_path};

    let toc = read_web_toc(file).await?;

    let mp = map_path(code);
    let mut def = if let Some(map_entry) = toc.find(&mp) {
        let raw = read_blob_range(file, map_entry.offset, map_entry.stored_size).await?;
        let map_bytes = map_entry.decode(raw).map_err(|e| format!("{mp}: {e}"))?;
        let fmp = Fmp::parse(&map_bytes).map_err(|e| e.to_string())?;
        StageDef::from_fmp(code, &fmp)
    } else {
        StageDef::resolve(&toc, code)
            .ok_or_else(|| format!("stage {code} not found in {}", file.name()))?
    };

    let ep = eve_map_path(code);
    if let Some(eve_entry) = toc.find(&ep) {
        if let Ok(raw) = read_blob_range(file, eve_entry.offset, eve_entry.stored_size).await {
            if let Ok(eve_bytes) = eve_entry.decode(raw) {
                if let Ok(eve_fmp) = Fmp::parse(&eve_bytes) {
                    def.add_markers_from_fmp(&eve_fmp);
                }
            }
        }
    }

    let mut stage_files = HashMap::new();
    for path in def.required_paths() {
        let entry = toc
            .find(&path)
            .ok_or_else(|| format!("missing entry in TOC: {path}"))?;
        let raw = read_blob_range(file, entry.offset, entry.stored_size).await?;
        let decoded = entry.decode(raw).map_err(|e| format!("{path}: {e}"))?;
        stage_files.insert(path, decoded);
    }
    for path in def.optional_paths() {
        let Some(entry) = toc.find(&path) else {
            continue;
        };
        let bytes = match read_blob_range(file, entry.offset, entry.stored_size).await {
            Ok(raw) => entry.decode(raw).map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        match bytes {
            Ok(bytes) => _ = stage_files.insert(path, bytes),
            Err(e) => log::warn!("{path}: {e}"),
        }
    }
    let stage_lookup = |p: &str| stage_files.get(p).map(Vec::as_slice);
    let stage = build_stage(&def, &stage_lookup).map_err(|e| e.to_string())?;

    let mut characters = Vec::new();
    for &(fighter_id, chara_code, costume) in DEFAULT_FIGHTERS {
        let bcs_path = CharaDef::bcs_path(chara_code);
        let Some(entry) = toc.find(&bcs_path) else {
            log::warn!("{bcs_path} not found in CPK");
            continue;
        };
        let raw = read_blob_range(file, entry.offset, entry.stored_size).await?;
        let bcs = match entry.decode(raw).and_then(|b| Bcs::parse(&b)) {
            Ok(bcs) => bcs,
            Err(err) => {
                log::warn!("{bcs_path}: {err}");
                continue;
            }
        };
        let Some(cdef) = CharaDef::resolve(&toc, chara_code, costume, &bcs) else {
            log::warn!("Character {chara_code}_{costume:03} not found in CPK");
            continue;
        };
        let mut cfiles = HashMap::new();
        for path in cdef.required_paths() {
            let entry = toc
                .find(&path)
                .ok_or_else(|| format!("missing entry in TOC: {path}"))?;
            let raw = read_blob_range(file, entry.offset, entry.stored_size).await?;
            let decoded = entry.decode(raw).map_err(|e| format!("{path}: {e}"))?;
            cfiles.insert(path, decoded);
        }
        let clookup = |p: &str| cfiles.get(p).map(Vec::as_slice);
        match build_character(&cdef, &clookup) {
            Ok(asset) => characters.push((fighter_id, asset)),
            Err(err) => log::warn!("Failed to build {chara_code}_{costume:03}: {err}"),
        }
    }

    let [table, chara_spec, chara_model] = CameraFiles::PATHS;
    let camera = CameraFiles::new([
        read_web_entry(file, &toc, table).await,
        read_web_entry(file, &toc, chara_spec).await,
        read_web_entry(file, &toc, chara_model).await,
    ]);

    let mut shader_files = Vec::new();
    for path in archive_paths(toc.entries.iter().map(|e| e.path.as_str())) {
        shader_files.push((path, read_web_entry(file, &toc, path).await));
    }
    let shaders = shader_archive(shader_files);

    let vfx = load_vfx_from_web_file(file, &toc, code, camera.as_ref(), &characters).await;

    Ok(BattleBundle {
        stage,
        characters,
        camera,
        shaders,
        saved_shaders: crate::shader_store::load().await,
        vfx,
    })
}

#[cfg(target_arch = "wasm32")]
async fn load_vfx_from_web_file(
    file: &web_sys::File,
    toc: &toki_formats::cpk::CpkToc,
    stage_code: &str,
    camera: Option<&CameraFiles>,
    characters: &[(u32, CharaAsset)],
) -> VfxBundle {
    let ers = read_web_entry(file, toc, VFX_ERS_PATH)
        .await
        .ok()
        .and_then(|b| ErsFile::parse(&b).ok());
    let aur = read_web_entry(file, toc, VFX_AUR_PATH)
        .await
        .ok()
        .and_then(|b| AurFile::parse(&b).ok());

    let mut targets: Vec<(VfxPackageKey, String)> = vec![
        (
            VfxPackageKey::BTL_CMN,
            "data/vfx/cmn/BTL_CMN.eepk".to_owned(),
        ),
        (
            VfxPackageKey::BTL_AURA,
            "data/vfx/cmn/BTL_AURA.eepk".to_owned(),
        ),
        (
            VfxPackageKey::BTL_KDN,
            "data/vfx/cmn/BTL_KDN.eepk".to_owned(),
        ),
        (
            VfxPackageKey::BTL_CMN2,
            "data/vfx/cmn/BTL_CMN2.eepk".to_owned(),
        ),
    ];
    if let Some(bg_path) = stage_vfx_path(ers.as_ref(), stage_code)
        && toc.find(&bg_path).is_some()
    {
        targets.push((VfxPackageKey::STAGE, bg_path));
    }

    let mut packages = Vec::new();
    for (key, path) in targets {
        let Ok(eepk_bytes) = read_web_entry(file, toc, &path).await else {
            continue;
        };
        let Ok(eepk) = EepkFile::parse(&eepk_bytes) else {
            log::warn!("Failed to parse {path}");
            continue;
        };
        let req = VfxPackagePaths::from_eepk(&eepk, &path);
        let read_opt = |p: Option<String>| async move {
            match p {
                Some(path) => read_web_entry(file, toc, &path).await.ok(),
                None => None,
            }
        };
        let blobs = VfxPackageBlobs {
            pbind: read_opt(req.pbind).await,
            ptcl_emm: read_opt(req.ptcl_emm).await,
            ptcl_emb: read_opt(req.ptcl_emb).await,
            tbind: read_opt(req.tbind).await,
            trc_emm: read_opt(req.trc_emm).await,
            trc_emb: read_opt(req.trc_emb).await,
            cbind: read_opt(req.cbind).await,
        };
        let pkg = VfxPackage::from_blobs(&path, eepk, &blobs);
        for w in &pkg.warnings {
            log::warn!("VFX {path}: {w}");
        }
        packages.push((key, pkg));
    }

    let fighter_auras = resolve_fighter_auras(aur.as_ref(), camera, characters);
    VfxBundle {
        aur,
        packages,
        fighter_auras,
    }
}

/// Reads and unpacks one file of the CPK.
#[cfg(target_arch = "wasm32")]
async fn read_web_entry(
    file: &web_sys::File,
    toc: &toki_formats::cpk::CpkToc,
    path: &str,
) -> Result<Vec<u8>, String> {
    let entry = toc
        .find(path)
        .ok_or_else(|| format!("{path}: not in the CPK"))?;
    let raw = read_blob_range(file, entry.offset, entry.stored_size).await?;
    entry.decode(raw).map_err(|e| format!("{path}: {e}"))
}

#[cfg(target_arch = "wasm32")]
async fn read_blob_range(file: &web_sys::File, offset: u64, len: u64) -> Result<Vec<u8>, String> {
    use wasm_bindgen_futures::JsFuture;

    let blob = file
        .slice_with_f64_and_f64(offset as f64, (offset + len) as f64)
        .map_err(|e| format!("File.slice failed at {offset}+{len}: {e:?}"))?;
    let buf = JsFuture::from(blob.array_buffer())
        .await
        .map_err(|e| format!("Blob.arrayBuffer failed: {e:?}"))?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}

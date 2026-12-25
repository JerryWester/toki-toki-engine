//! `toki-cpk` — read-only CPK inspector.
//!
//! Reads `orig/data.cpk` in place and prints metadata to stdout. It deliberately
//! has **no** extract/write command so game data never leaves `orig/`.
//!
//! ```text
//! toki-cpk info
//! toki-cpk ls [prefix]
//! toki-cpk find <substring>
//! toki-cpk peek <path> [bytes] [offset]
//! toki-cpk strings <path> [minlen]
//! toki-cpk scan <path> <ascii>
//! toki-cpk magic <prefix>
//! toki-cpk nsk <path.nsk>
//! toki-cpk bac <path.bac> [entry_id]...
//! toki-cpk bcm <path.bcm> [parent_idx | plays <bac_id>...]
//! toki-cpk moves <CODE> <distance> <script>...
//! toki-cpk stage [code]
//! toki-cpk collision [CODE]...
//! toki-cpk stages
//! toki-cpk bcs <CODE|path.bcs> [part_set]
//! toki-cpk costumes <CODE>...
//! toki-cpk bdm <path.bdm> [entry_id]
//! toki-cpk hitboxes <CODE>...
//! ```

use std::collections::HashMap;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufReader;

use toki_formats::cpk::CpkReader;

const DEFAULT_CPK: &str = "orig/data.cpk";

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cpk_path = std::env::var("TOKI_CPK").unwrap_or_else(|_| DEFAULT_CPK.to_owned());
    let mut cpk = CpkReader::open(BufReader::new(File::open(&cpk_path)?))?;

    match args.first().map(String::as_str) {
        Some("info") | None => {
            println!("{cpk_path}: {:#?}", cpk.header);
            println!("TOC entries: {}", cpk.toc.entries.len());
        }
        Some("ls") => {
            let prefix = args.get(1).map(String::as_str).unwrap_or("");
            for e in cpk.toc.with_prefix(prefix) {
                println!(
                    "{:>10} {:>10} {}{}",
                    e.stored_size,
                    e.extract_size,
                    e.path,
                    if e.is_compressed() { "  [CRILAYLA]" } else { "" }
                );
            }
        }
        Some("find") => {
            let needle = args
                .get(1)
                .ok_or("usage: find <substring>")?
                .to_ascii_lowercase();
            for e in &cpk.toc.entries {
                if e.path.to_ascii_lowercase().contains(&needle) {
                    println!("{:>10} {}", e.extract_size, e.path);
                }
            }
        }
        Some("peek") => {
            let path = args.get(1).ok_or("usage: peek <path> [bytes] [offset]")?;
            let n: usize = args.get(2).and_then(|s| parse_num(s)).unwrap_or(256);
            let start: usize = args.get(3).and_then(|s| parse_num(s)).unwrap_or(0);
            let data = cpk.read(path)?;
            println!("{path}: {} bytes decoded", data.len());
            let start = start.min(data.len());
            let end = (start + n).min(data.len());
            for (i, chunk) in data[start..end].chunks(16).enumerate() {
                let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02X}")).collect();
                let ascii: String = chunk
                    .iter()
                    .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' })
                    .collect();
                println!("{:08X}  {:<48} {}", start + i * 16, hex.join(" "), ascii);
            }
        }
        Some("strings") => {
            let path = args.get(1).ok_or("usage: strings <path> [minlen]")?;
            let min: usize = args.get(2).and_then(|s| parse_num(s)).unwrap_or(4);
            let data = cpk.read(path)?;
            let mut start = None;
            for (i, &b) in data.iter().enumerate() {
                let printable = (0x20..0x7F).contains(&b);
                match (printable, start) {
                    (true, None) => start = Some(i),
                    (false, Some(s)) => {
                        if i - s >= min {
                            println!("{s:08X}  {}", String::from_utf8_lossy(&data[s..i]));
                        }
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        Some("scan") => {
            let path = args.get(1).ok_or("usage: scan <path> <ascii>")?;
            let needle = args.get(2).ok_or("usage: scan <path> <ascii>")?.as_bytes();
            let data = cpk.read(path)?;
            for (i, w) in data.windows(needle.len()).enumerate() {
                if w == needle {
                    println!("{i:08X}");
                }
            }
        }
        Some("magic") => {
            let prefix = args.get(1).ok_or("usage: magic <prefix>")?.clone();
            let entries: Vec<_> = cpk.toc.with_prefix(&prefix).cloned().collect();
            for e in entries {
                let data = cpk.read_entry(&e)?;
                let magic: String = data
                    .iter()
                    .take(4)
                    .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '.' })
                    .collect();
                println!("{magic:<6} {:>10} {}", data.len(), e.path);
            }
        }
        Some("nsk") => {
            use toki_formats::{dds, emb::Emb, emb::Emm, emd::vertex_stride, esk::Nsk};
            let path = args.get(1).ok_or("usage: nsk <path.nsk>")?.clone();
            let nsk = Nsk::parse(&cpk.read(&path)?)?;
            println!("{path}: {} bones", nsk.skeleton.bones.len());
            for (model, mesh, sub) in nsk.emd.submeshes() {
                let tris: usize = sub.triangle_lists.iter().map(|t| t.indices.len() / 3).sum();
                println!(
                    "  {}/{}/{:<20} flags={:#06X} stride={} verts={} tris={} tex={:?}",
                    model.name,
                    mesh.name,
                    sub.name,
                    sub.vertex_flags,
                    vertex_stride(sub.vertex_flags),
                    sub.vertices.len(),
                    tris,
                    sub.texture_defs.iter().map(|t| t.texture_index).collect::<Vec<_>>(),
                );
            }
            let emm_path = path.replace(".nsk", ".emm");
            if let Ok(bytes) = cpk.read(&emm_path) {
                let emm = Emm::parse(&bytes)?;
                for m in &emm.materials {
                    println!("  material {:<20} shader={}", m.name, m.shader);
                }
            }
            let emb_path = path.replace(".nsk", ".emb");
            if let Ok(bytes) = cpk.read(&emb_path) {
                let emb = Emb::parse(&bytes)?;
                for (i, e) in emb.entries.iter().enumerate() {
                    match dds::decode_dds(&e.data) {
                        Ok(img) => println!("  texture[{i}] {}x{} mips={}", img.width, img.height, img.mips.len()),
                        Err(err) => println!("  texture[{i}] {} bytes: {err}", e.data.len()),
                    }
                }
            }
        }
        Some("fmp") => {
            use toki_formats::fmp::Fmp;
            let path = args.get(1).ok_or("usage: fmp <path.map>")?;
            let fmp = Fmp::parse(&cpk.read(path)?)?;
            println!("{path}: {} objects", fmp.objects.len());
            for (i, o) in fmp.objects.iter().enumerate() {
                let p = o.transform.w_axis;
                let fwd = o.transform.z_axis;
                println!(
                    "  [{i:2}] {:<24} pos=({:7.2},{:6.2},{:7.2}) z_axis=({:5.2},{:5.2},{:5.2}) ent={}",
                    o.name, p.x, p.y, p.z, fwd.x, fwd.y, fwd.z, o.entities.len()
                );
            }
        }
        Some("ean") => {
            use toki_formats::ean::Ean;
            let path = args.get(1).ok_or("usage: ean <path.ean> [clip_index]")?;
            let clip_filter: Option<usize> = args.get(2).and_then(|s| s.parse().ok());
            let ean = Ean::parse(&cpk.read(path)?)?;
            println!(
                "{path}: type={} comps={} bones={} base_node={:?} ik={} merge={} mirrors={} clips={}/{}",
                ean.anim_type,
                ean.component_count,
                ean.skeleton.bones.len(),
                ean.skeleton.base_node_index,
                ean.skeleton.ik_solvers.len(),
                ean.skeleton.merge_solvers.len(),
                ean.skeleton.mirrors.len(),
                ean.non_empty_count(),
                ean.clips.len(),
            );
            if let Some(idx) = clip_filter {
                if let Some(clip) = ean.clip(idx) {
                    println!(
                        "  clip[{idx}] {} frames={} param={:#x} nodes={}",
                        clip.name, clip.frame_count, clip.param, clip.nodes.len()
                    );
                    for n in clip.nodes.iter().take(20) {
                        let bind = ean.skeleton.bones.get(n.bone_index).map(|b| b.relative);
                        let pos0 = n.position.as_ref().and_then(|t| t.first_value());
                        let rot0 = n.rotation.as_ref().and_then(|t| t.first_value());
                        println!(
                            "    [{:3}] {:<18} bind_p={:?} anim_p={:?} bind_r={:?} anim_r={:?}",
                            n.bone_index,
                            n.bone_name,
                            bind.map(|b| [b.position[0], b.position[1], b.position[2]]),
                            pos0.map(|p| [p[0], p[1], p[2]]),
                            bind.map(|b| b.rotation),
                            rot0
                        );
                    }
                } else {
                    println!("  clip[{idx}] <empty>");
                }
            } else {
                for (i, c) in ean.clips.iter().enumerate().take(40) {
                    if let Some(c) = c {
                        println!(
                            "  [{i:3}] {:<28} frames={:<4} nodes={:<3} param={:#x}",
                            c.name, c.frame_count, c.nodes.len(), c.param
                        );
                    }
                }
            }
        }
        Some("bac") => {
            use toki_formats::bac::BacFile;
            let path = args.get(1).ok_or("usage: bac <path.bac> [entry_id]...")?;
            let ids: Vec<usize> = args[2..].iter().filter_map(|s| s.parse().ok()).collect();
            let bac = BacFile::parse(&cpk.read(path)?)?;
            println!(
                "{path}: {} entries ({} active), header floats {:?}",
                bac.entries.len(),
                bac.active_entry_count(),
                bac.header_floats
            );
            for id in &ids {
                match bac.entry(*id) {
                    Some(e) => {
                        println!("  entry[{id}] flags={:#x}", e.flags);
                        for t in &e.types {
                            print_bac_items(t);
                        }
                    }
                    None => println!("  entry[{id}] <empty>"),
                }
            }
            if ids.is_empty() {
                for e in bac.entries.iter().filter(|e| !e.is_empty()) {
                    let summary: Vec<String> = e
                        .types
                        .iter()
                        .map(|t| format!("{:#04x}({})", t.type_id(), t.len()))
                        .collect();
                    println!("  [{:4}] {}", e.index, summary.join(" "));
                }
            }
        }
        Some("bcm") => {
            use toki_formats::bcm::BcmFile;
            let path = args.get(1).ok_or("usage: bcm <path.bcm> [parent_idx | plays <bac_id>...]")?;
            let bcm = BcmFile::parse(&cpk.read(path)?)?;
            println!(
                "{path}: {} entries (offset={:#x})",
                bcm.entries.len(),
                bcm.entries_offset
            );
            if args.get(2).map(String::as_str) == Some("plays") {
                let ids: Vec<i16> = args[3..].iter().filter_map(|s| s.parse().ok()).collect();
                let mut last = String::new();
                for e in &bcm.entries {
                    let hit = ids.contains(&e.bac_id)
                        || e.air_bac_id().is_some_and(|id| ids.contains(&id))
                        || e.target_bac_id().is_some_and(|id| ids.contains(&id));
                    // The tree repeats the same move under every parent.
                    let line = describe_bcm(e);
                    if hit && line != last {
                        println!("  idx={:<6}{line}", e.index);
                        last = line;
                    }
                }
            } else {
                let parent_idx: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
                for e in bcm.children_of(parent_idx) {
                    println!("  idx={:<6}{} child={:?}", e.index, describe_bcm(e), e.child);
                }
            }
        }
        Some("bcs") => {
            use toki_formats::bcs::Bcs;
            let code = args.get(1).ok_or("usage: bcs <CODE|path.bcs> [part_set]")?;
            let path = if code.contains('/') {
                code.clone()
            } else {
                format!("data/chara/{code}/{code}.bcs")
            };
            let set_filter: Option<usize> = args.get(2).and_then(|s| s.parse().ok());
            let bcs = Bcs::parse(&cpk.read(&path)?)?;
            println!(
                "{path}: race={} gender={} part_sets={}/{} part_colors={} bodies={}",
                bcs.race,
                bcs.gender,
                bcs.part_sets.iter().flatten().count(),
                bcs.part_sets.len(),
                bcs.part_colors.len(),
                bcs.bodies.len(),
            );
            for (id, set) in bcs.part_sets.iter().enumerate() {
                let Some(set) = set else { continue };
                if set_filter.is_some_and(|f| f != id) {
                    continue;
                }
                println!("  part set {id}");
                for (ty, p) in set.iter() {
                    println!(
                        "    {ty:?}: {} model={} model2={} texture={} shader={} flags={:#x} hide={:#x} hide_mats={:#x} files={:?} colors={:?}",
                        p.code, p.model, p.model2, p.texture, p.shader, p.flags, p.hide_parts, p.hide_mats, p.files,
                        p.colors.iter().map(|c| (c.group, c.color)).collect::<Vec<_>>(),
                    );
                    for x in &p.physics {
                        println!("      physics: {x:?}");
                    }
                }
            }
            for (id, g) in bcs.part_colors.iter().enumerate() {
                if let Some(g) = g {
                    println!("  colors {id} {:?}: {} choices, first {:?}", g.name, g.colors.len(), g.colors.first());
                }
            }
            for (id, b) in bcs.bodies.iter().enumerate() {
                println!("  body {id}: {:?}", b.iter().map(|s| (s.bone.as_str(), s.scale)).collect::<Vec<_>>());
            }
        }
        Some("chara") => {
            use toki_formats::chara::{CharaDef, build_character};
            use toki_formats::ean::evaluate_skin_matrices;
            use toki_formats::emd::Emd;
            use toki_formats::esk::Esk;
            let code = args.get(1).map(String::as_str).unwrap_or("GOK");
            let costume: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
            let start = std::time::Instant::now();
            let bcs = toki_formats::bcs::Bcs::parse(&cpk.read(&CharaDef::bcs_path(code))?)?;
            let def = CharaDef::resolve(&cpk.toc, code, costume, &bcs).ok_or("character or part set not found")?;
            let mut files = HashMap::new();
            for p in def.required_paths() {
                files.insert(p.clone(), cpk.read(&p)?);
            }
            let main_esk = Esk::parse(&files[&def.esk])?;
            let main_bw = main_esk.bind_world_matrices();
            for name in ["b_C_Pelvis", "b_C_Spine1", "b_C_Chest", "b_C_Head"] {
                if let Some((i, b)) = main_esk.bones.iter().enumerate().find(|(_, b)| b.name == name) {
                    println!("  main {name:<12} bind_pos={:?} inv_bind_t={:?}",
                        main_bw[i].w_axis.truncate(),
                        b.inv_bind.map(|m| m.w_axis.truncate()));
                }
            }
            for part in &def.parts {
                let emd = Emd::parse(&files[&part.emd])?;
                let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
                for (_, _, sub) in emd.submeshes() {
                    for v in &sub.vertices {
                        for k in 0..3 { mn[k] = mn[k].min(v.position[k]); mx[k] = mx[k].max(v.position[k]); }
                    }
                }
                println!("  part {:<22} raw_emd_y=[{:.3}..{:.3}] scd_esk={:?}", part.name, mn[1], mx[1], part.scd_esk.is_some());
                if let Some(sp) = &part.scd_esk {
                    let scd = Esk::parse(&files[sp])?;
                    let sbw = scd.bind_world_matrices();
                    for (i, b) in scd.bones.iter().enumerate().take(8) {
                        println!("    scd[{i:2}] {:<20} p={:?} rel_p={:?} bw={:?} inv_t={:?}",
                            b.name, b.parent, &b.relative.position[..3], sbw[i].w_axis.truncate(), b.inv_bind.map(|m| m.w_axis.truncate()));
                    }
                }
            }
            let lookup = |p: &str| files.get(p).map(Vec::as_slice);
            let chara = build_character(&def, &lookup)?;
            println!(
                "{code}_{costume:03}: {} bones, {} draws, {} tris, {} textures, ean_clips={}, idle={:?} ({} ms)",
                chara.skeleton.bones.len(),
                chara.draws.len(),
                chara.triangle_count(),
                chara.textures.len(),
                chara.ean.as_ref().map(|e| e.non_empty_count()).unwrap_or(0),
                chara.idle_clip().map(|c| (&c.name, c.frame_count, c.nodes.len())),
                start.elapsed().as_millis(),
            );
            let mats = evaluate_skin_matrices(&chara.skeleton, &chara.inv_bind, chara.idle_clip(), 0.0);
            for d in &chara.draws {
                let (mut mn, mut mx) = (f32::MAX, f32::MIN);
                let mut max_w_err = 0.0f32;
                for v in &d.vertices {
                    let p = glam::Vec3::from(v.position);
                    let mut sp = glam::Vec3::ZERO;
                    for k in 0..4 {
                        if v.bone_weights[k] > 0.0 {
                            sp += mats[v.bone_indices[k] as usize].transform_point3(p) * v.bone_weights[k];
                        }
                    }
                    mn = mn.min(sp.y); mx = mx.max(sp.y);
                    let wsum: f32 = v.bone_weights.iter().sum();
                    max_w_err = max_w_err.max((wsum - 1.0).abs());
                }
                println!("  draw {:<38} skinned_y=[{mn:.3}..{mx:.3}] dyt_band={} eye={}", d.name, d.material.dyt_band, d.material.is_eye);
            }
        }
        Some("costumes") => {
            use toki_formats::bcs::Bcs;
            use toki_formats::chara::{CharaDef, build_character};
            // Assembles every part set of the given characters and reports problems.
            for code in &args[1..] {
                let bcs = Bcs::parse(&cpk.read(&CharaDef::bcs_path(code))?)?;
                let (mut built, mut max_bones) = (0, 0);
                for id in 0..bcs.part_sets.len() as u32 {
                    if bcs.part_set(id).is_none() {
                        continue;
                    }
                    let Some(mut def) = CharaDef::resolve(&cpk.toc, code, id, &bcs) else {
                        println!("{code} {id}: no meshes or no skeleton");
                        continue;
                    };
                    // The motion files are the same for every costume.
                    (def.ean, def.bcm, def.bac, def.cmn_bac, def.cmn_ean) = Default::default();
                    (def.bdm, def.cmn_bdm) = Default::default();
                    (def.cam_ean, def.cmn_cam_ean) = Default::default();
                    let mut files = HashMap::new();
                    for p in def.required_paths() {
                        files.insert(p.clone(), cpk.read(&p)?);
                    }
                    let asset = build_character(&def, &|p: &str| files.get(p).map(Vec::as_slice))?;
                    for w in &asset.warnings {
                        println!("{code} {id}: {w}");
                    }
                    max_bones = max_bones.max(asset.skeleton.bones.len());
                    built += 1;
                }
                println!("{code}: {built} costumes assembled, up to {max_bones} bones");
            }
        }
        Some("stages") => {
            for s in toki_formats::stage_list::available_stages(&cpk.toc) {
                println!("{:<10} {}", s.code, s.label);
            }
        }
        Some("stage") => {
            use toki_formats::fmp::Fmp;
            use toki_formats::stage::{
                StageDef, build_stage, eve_map_path, map_path,
            };
            use toki_formats::stage_list::DEFAULT_STAGE;

            let code = args
                .get(1)
                .map(String::as_str)
                .unwrap_or(DEFAULT_STAGE);
            let start = std::time::Instant::now();
            let mp = map_path(code);
            let mut def = if cpk.toc.find(&mp).is_some() {
                let fmp = Fmp::parse(&cpk.read(&mp)?)?;
                StageDef::from_fmp(code, &fmp)
            } else {
                StageDef::resolve(&cpk.toc, code).ok_or("stage not found")?
            };
            let ep = eve_map_path(code);
            if cpk.toc.find(&ep).is_some() {
                let eve = Fmp::parse(&cpk.read(&ep)?)?;
                def.add_markers_from_fmp(&eve);
            }
            for inst in &def.instances {
                let p = inst.transform.w_axis;
                println!(
                    "  {:<18} pos=({:6.1},{:5.1},{:6.1}) {:<9?} {}",
                    inst.name, p.x, p.y, p.z, inst.role, inst.nsk
                );
            }
            let mut files = HashMap::new();
            for p in def.required_paths() {
                files.insert(p.clone(), cpk.read(&p)?);
            }
            let read_ms = start.elapsed().as_millis();
            let lookup = |p: &str| files.get(p).map(Vec::as_slice);
            let stage = build_stage(&def, &lookup)?;
            println!(
                "{}: {} draws, {} triangles, {} textures (read {read_ms} ms, total {} ms)",
                stage.code,
                stage.draws.len(),
                stage.triangle_count(),
                stage.textures.len(),
                start.elapsed().as_millis()
            );
            for w in &stage.warnings {
                println!("  warning: {w}");
            }
            println!(
                "  ground samples: (0,9)={:?} (0,21)={:?} (0,30)={:?} (+17.5,30)={:?} (-17.5,30)={:?}",
                stage.ground_height_at(0.0, 9.0, 50.0),
                stage.ground_height_at(0.0, 21.0, 50.0),
                stage.ground_height_at(0.0, 30.0, 50.0),
                stage.ground_height_at(17.5, 30.0, 50.0),
                stage.ground_height_at(-17.5, 30.0, 50.0),
            );
        }
        Some("bdm") => {
            use toki_formats::bdm::BdmFile;
            let path = args.get(1).ok_or("usage: bdm <path.bdm> [entry_id]")?;
            let bdm = BdmFile::parse(&cpk.read(path)?)?;
            let wanted: Option<i32> = args.get(2).map(|s| s.parse()).transpose()?;
            println!("{path}: {} entries", bdm.entries.len());
            for e in &bdm.entries {
                if wanted.is_some_and(|id| id != e.id) {
                    continue;
                }
                let versions = if wanted.is_some() { e.sub_entries.len() } else { 1 };
                for (k, s) in e.sub_entries[..versions].iter().enumerate() {
                    println!(
                        "{:>5}.{k} type={:#04x} added_damage={} push={}/{} launch={:?} accel_y={} invincible={} status={:#x} flags={:#010x}",
                        e.id, s.damage_type, s.damage_amount, s.push_speed, s.push_decay,
                        s.launch, s.launch_accel_y, s.invincible_time, s.status, s.flags
                    );
                }
            }
        }
        Some("hitboxes") => {
            for code in &args[1..] {
                report_hitboxes(&mut cpk, code)?;
            }
        }
        Some("collision") => {
            let mut codes = args[1..].to_vec();
            if codes.is_empty() {
                // Every battle stage: `data/stage/BFxxx.map`.
                codes = cpk
                    .toc
                    .with_prefix("data/stage/BF")
                    .filter_map(|e| e.path.strip_prefix("data/stage/")?.strip_suffix(".map"))
                    .filter(|c| c.len() == 5)
                    .map(str::to_owned)
                    .collect();
            }
            for code in codes {
                report_collision(&mut cpk, &code)?;
            }
        }
        Some("moves") => {
            let [code, distance, script @ ..] = &args[1..] else {
                return Err(MOVES_USAGE.into());
            };
            for script in script {
                report_moves(&mut cpk, code, distance.parse()?, script)?;
            }
        }
        Some("ers") => {
            use toki_formats::vfx::ErsFile;
            let ers = ErsFile::parse(&cpk.read("data/vfx/vfx_spec.ers")?)?;
            println!("vfx_spec.ers: {} groups", ers.groups.len());
            for g in &ers.groups {
                println!("  group {:>2}: {} entries", g.group_id, g.entries.len());
                for e in g.entries.iter().take(12) {
                    println!("    [{:>4}] {:<10} {}", e.id, e.name, e.cpk_path());
                }
            }
        }
        Some("aur") => {
            use toki_formats::vfx::AurFile;
            let aur = AurFile::parse(&cpk.read("data/system/aura_setting.aur")?)?;
            println!(
                "aura_setting.aur: {} auras, {} types {:?}, {} chara mappings",
                aur.auras.len(),
                aur.effect_types.len(),
                aur.effect_types,
                aur.chara_auras.len()
            );
            for a in aur.auras.iter().take(12) {
                println!("  aura {:>3}: slots={:?}", a.id, a.slots);
            }
            for c in aur.chara_auras.iter().take(12) {
                println!(
                    "  chara {:>3} costume {:>2} -> aura {} (glare={})",
                    c.chara_id, c.costume, c.aura_id, c.glare
                );
            }
        }
        Some("vfx") => {
            use toki_formats::vfx::{EepkFile, VfxPackage, VfxPackageBlobs, VfxPackagePaths};
            let path = args.get(1).ok_or("usage: vfx <path.eepk | all> [effect_id]")?;
            if path == "all" {
                let paths: Vec<String> = cpk
                    .toc
                    .entries
                    .iter()
                    .filter(|e| e.path.ends_with(".eepk"))
                    .map(|e| e.path.clone())
                    .collect();
                let mut ok = 0usize;
                let mut emps = 0usize;
                let mut etrs = 0usize;
                let mut warnings = 0usize;
                for p in &paths {
                    let eepk = EepkFile::parse(&cpk.read(p)?)?;
                    let req = VfxPackagePaths::from_eepk(&eepk, p);
                    let blobs = VfxPackageBlobs {
                        pbind: req.pbind.as_deref().and_then(|s| cpk.read(s).ok()),
                        ptcl_emm: req.ptcl_emm.as_deref().and_then(|s| cpk.read(s).ok()),
                        ptcl_emb: None,
                        tbind: req.tbind.as_deref().and_then(|s| cpk.read(s).ok()),
                        trc_emm: req.trc_emm.as_deref().and_then(|s| cpk.read(s).ok()),
                        trc_emb: None,
                        cbind: req.cbind.as_deref().and_then(|s| cpk.read(s).ok()),
                    };
                    let pkg = VfxPackage::from_blobs(p, eepk, &blobs);
                    ok += 1;
                    emps += pkg.particles.iter().filter(|x| x.is_some()).count();
                    etrs += pkg.traces.iter().filter(|x| x.is_some()).count();
                    warnings += pkg.warnings.len();
                    if !pkg.warnings.is_empty() {
                        println!("  warn {p}: {:?}", &pkg.warnings[..pkg.warnings.len().min(3)]);
                    }
                }
                println!(
                    "Parsed {ok}/{} .eepk packages: {emps} EMPs, {etrs} ETRs, {warnings} warnings",
                    paths.len()
                );
            } else {
                let eepk = EepkFile::parse(&cpk.read(path)?)?;
                let req = VfxPackagePaths::from_eepk(&eepk, path);
                let blobs = VfxPackageBlobs {
                    pbind: req.pbind.as_deref().and_then(|s| cpk.read(s).ok()),
                    ptcl_emm: req.ptcl_emm.as_deref().and_then(|s| cpk.read(s).ok()),
                    ptcl_emb: req.ptcl_emb.as_deref().and_then(|s| cpk.read(s).ok()),
                    tbind: req.tbind.as_deref().and_then(|s| cpk.read(s).ok()),
                    trc_emm: req.trc_emm.as_deref().and_then(|s| cpk.read(s).ok()),
                    trc_emb: req.trc_emb.as_deref().and_then(|s| cpk.read(s).ok()),
                    cbind: req.cbind.as_deref().and_then(|s| cpk.read(s).ok()),
                };
                let pkg = VfxPackage::from_blobs(path, eepk, &blobs);
                println!(
                    "{path}: {} effects, {} EMPs, {} ptcl mats, {} ptcl tex, {} ETRs, {} trc mats, {} trc tex, {} ECFs, {} warnings",
                    pkg.eepk.effects.len(),
                    pkg.particles.len(),
                    pkg.particle_materials.len(),
                    pkg.particle_textures.len(),
                    pkg.traces.len(),
                    pkg.trace_materials.len(),
                    pkg.trace_textures.len(),
                    pkg.color_fades.len(),
                    pkg.warnings.len()
                );
                for w in pkg.warnings.iter().take(10) {
                    println!("  warn: {w}");
                }
                if let Some(id_str) = args.get(2) {
                    let id = parse_num(id_str).ok_or("invalid effect_id")? as u32;
                    if let Some(eff) = pkg.eepk.effect(id) {
                        println!("  effect {id}: {} spawns", eff.spawns.len());
                        for s in &eff.spawns {
                            println!(
                                "    kind={:?} asset={} attach={} orient={} delay={} scale={}..{} bone={:?} pos={:?}",
                                s.asset_kind,
                                s.asset_index,
                                s.attach_type,
                                s.orientation_mode,
                                s.delay_frames,
                                s.scale_min,
                                s.scale_max,
                                s.bone_name,
                                s.pos_offset
                            );
                        }
                    } else {
                        println!("  effect {id} not found");
                    }
                }
            }
        }
        Some(other) => return Err(format!("unknown command: {other}").into()),
    }
    Ok(())
}

/// Counts a character's hitbox items by shape, bone and flags, lists the ones
/// whose damage entry is missing, and plays every attack at a second fighter.
fn report_hitboxes(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::bac::BacFile;
    use toki_formats::bcs::Bcs;
    use toki_formats::bdm::BdmFile;
    use toki_formats::chara::CharaDef;
    use toki_formats::ean::Ean;
    use toki_formats::esk::Esk;
    use toki_sim::hit::item_flags;
    use toki_sim::mob_action::{AnimBank, slot};
    use toki_sim::{BacSet, BattleWorld, PlayerInput, Rig};

    let bcs = Bcs::parse(&cpk.read(&CharaDef::bcs_path(code))?)?;
    let def = CharaDef::resolve(&cpk.toc, code, 0, &bcs).ok_or("character not found")?;
    let mut bdm = |path: &Option<String>| -> Result<_, Box<dyn std::error::Error>> {
        Ok(match path {
            Some(p) => Some(BdmFile::parse(&cpk.read(p)?)?),
            None => None,
        })
    };
    let banks = [bdm(&def.cmn_bdm)?, bdm(&def.bdm)?];
    println!(
        "{code}: CMN.bdm {:?} entries, own .bdm {:?} entries",
        banks[0].as_ref().map(|b| b.entries.len()),
        banks[1].as_ref().map(|b| b.entries.len())
    );
    let rig = Rig::from_esk(&Esk::parse(&cpk.read(&def.esk)?)?);
    for path in [&def.bac, &def.cmn_bac].into_iter().flatten() {
        let bac = BacFile::parse(&cpk.read(path)?)?;
        let mut kinds: BTreeMap<(u8, u16, u16, u8), usize> = BTreeMap::new();
        let mut missing = Vec::new();
        for e in &bac.entries {
            for item in e.hitboxes() {
                let key = (item.shape_flags, item.bone_index, item.hitbox_flags, item.bdm_bank);
                *kinds.entry(key).or_default() += 1;
                let known = match banks.get(item.bdm_bank as usize) {
                    Some(b) => b.as_ref().is_some_and(|b| b.find(item.bdm_entry_id as i32).is_some()),
                    // Skill and later banks are not loaded here.
                    None => true,
                };
                if !known {
                    missing.push((e.index, item.bdm_bank, item.bdm_entry_id));
                }
            }
        }
        println!("  {path}: {} hitbox items", kinds.values().sum::<usize>());
        for ((shape, bone, flags, bank), n) in &kinds {
            let found = if rig.slot(*bone).is_some() { "" } else { " (no such bone)" };
            println!("    {n:>4} x shape={shape:#04x} bone={bone}{found} flags={flags:#06x} bank={bank}");
        }
        println!("    missing (action, bank, damage id): {missing:?}");
    }

    let mut set = BacSet::default();
    for (path, slot) in [(&def.bac, slot::CHARA), (&def.cmn_bac, slot::CMN)] {
        if let Some(p) = path {
            set.slots[slot] = Some(BacFile::parse(&cpk.read(p)?)?);
        }
    }
    for (path, anims) in [(&def.ean, &mut set.chara_anims), (&def.cmn_ean, &mut set.cmn_anims)] {
        if let Some(p) = path {
            *anims = Some(AnimBank::from_ean(&Ean::parse(&cpk.read(p)?)?, Some(&rig)));
        }
    }
    set.rig = Some(rig);
    [set.cmn_bdm, set.chara_bdm] = banks;
    // Attacks on the plain layer; the others hit nothing or their own side.
    let special = item_flags::GRABBED
        | item_flags::OWN_SIDE
        | item_flags::SENSOR
        | item_flags::ERASE_SHOT
        | item_flags::ABSORB_SHOT
        | item_flags::REFLECT_SHOT
        | item_flags::BOUNCE_SHOT
        | item_flags::COUNTER_SHOT;
    let attacks: Vec<i32> = set.slots[slot::CHARA]
        .iter()
        .flat_map(|bac| &bac.entries)
        .filter(|e| e.hitboxes().iter().any(|i| i.hitbox_flags & special == 0))
        .map(|e| e.index as i32)
        .collect();
    let set = std::sync::Arc::new(set);
    for gap in [1.0, 2.0, 4.0] {
        let mut whiffs = Vec::new();
        let (mut hits, mut head) = (0, 0);
        for &action in &attacks {
            let mut world = BattleWorld::new_training_arena();
            for (i, f) in world.fighters.iter_mut().enumerate() {
                f.set_bac(std::sync::Arc::clone(&set));
                f.position = glam::Vec3::new(0.0, toki_sim::FIGHTER_HALF_HEIGHT, -gap * i as f32);
                f.facing = if i == 0 { glam::Vec3::NEG_Z } else { glam::Vec3::Z };
            }
            world.fighters[0].enter_skill(action, &Default::default());
            let mut landed = 0;
            for _ in 0..180 {
                world.step(&[PlayerInput::default(); 2]);
                landed += world.hits.len();
                head += world.hits.iter().filter(|h| h.priority > 0).count();
            }
            hits += landed;
            if landed == 0 {
                whiffs.push(action);
            }
        }
        println!(
            "  {gap} m apart: {} of {} attacks hit ({hits} hits, {head} on the head); missed: {whiffs:?}",
            attacks.len() - whiffs.len(),
            attacks.len()
        );
    }
    Ok(())
}

/// Lists a stage's solid triangles by layer, sends a body off in every
/// direction to see that the walls hold it, then lets two scripted fighters
/// loose in the stage for a minute.
fn report_collision(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::fmp::Fmp;
    use toki_formats::stage::{StageDef, eve_map_path, map_path};
    use toki_sim::scenario::{ScriptedInputs, demo_world};
    use toki_sim::{FIGHTER_HALF_HEIGHT, SpawnTransform, StageMesh, Terrain};

    const TICKS: u32 = 3600;

    let map = cpk.read(&map_path(code))?;
    let start = std::time::Instant::now();
    let fmp = Fmp::parse(&map)?;
    let mut def = StageDef::from_fmp(code, &fmp);
    let mut layers = BTreeMap::new();
    for t in &def.collision.triangles {
        *layers.entry(t.layer).or_insert(0) += 1;
    }
    let mesh = StageMesh::new(def.collision.on_layers(toki_formats::collision::layer::is_solid));
    println!("{code}: triangles by layer {layers:?}, loaded in {:?}", start.elapsed());
    for w in &def.collision.warnings {
        println!("  warning: {w}");
    }
    let Some(mesh) = mesh else { return Ok(()) };
    let (min, max) = mesh.bounds();
    println!("  bounds {min:.1} to {max:.1}");
    if let Ok(eve) = cpk.read(&eve_map_path(code)) {
        def.add_markers_from_fmp(&Fmp::parse(&eve)?);
    }

    let mut world = demo_world(false);
    world.apply_stage(Terrain::Mesh(mesh), 1000.0, 1000.0, |name| {
        def.markers.get(name).map(|m| SpawnTransform {
            position: m.position.into(),
            forward: m.forward.into(),
        })
    });
    probe_walls(&world);
    let feet = |f: &toki_sim::Fighter| f.position - glam::Vec3::Y * FIGHTER_HALF_HEIGHT;
    for f in &world.fighters {
        println!("  {} spawns at {:.2}", f.name, feet(f));
    }
    let mut inputs = ScriptedInputs::new(1, 2);
    let (mut low, mut high) = (glam::Vec3::INFINITY, glam::Vec3::NEG_INFINITY);
    let (mut grounded, mut no_floor) = (0, 0);
    let mut slowest = std::time::Duration::ZERO;
    let start = std::time::Instant::now();
    for _ in 0..TICKS {
        let tick = std::time::Instant::now();
        world.step(&inputs.next_tick());
        slowest = slowest.max(tick.elapsed());
        for f in &world.fighters {
            low = low.min(feet(f));
            high = high.max(feet(f));
            grounded += u32::from(!f.airborne);
            no_floor += u32::from(f.altitude() > 199.0);
        }
    }
    println!(
        "  {TICKS} ticks: feet within {low:.1} to {high:.1}, {}% on foot, {no_floor} without a \
         floor, {:?} per tick (slowest {slowest:?})",
        grounded * 50 / TICKS,
        start.elapsed() / TICKS
    );
    Ok(())
}

/// Pushes a body from the first spawn along 32 headings, on foot and flying
/// level, up and down, and reports how far it got.
fn probe_walls(world: &toki_sim::BattleWorld) {
    use glam::Vec3;

    let toki_sim::Terrain::Mesh(mesh) = &*world.terrain else {
        return;
    };
    let f = &world.fighters[0];
    let start = f.position - Vec3::Y * toki_sim::FIGHTER_HALF_HEIGHT;
    let (min, max) = mesh.bounds();
    for (name, climb, airborne) in [
        ("on foot", 0.0, false),
        ("level", 0.0, true),
        ("up", 0.2, true),
        ("down", -0.2, true),
    ] {
        let (mut low, mut high, mut escaped) = (Vec3::INFINITY, Vec3::NEG_INFINITY, 0);
        for i in 0..32 {
            let angle = i as f32 * std::f32::consts::TAU / 32.0;
            let step = Vec3::new(angle.cos(), climb, angle.sin()) * 0.5;
            let mut feet = start;
            for _ in 0..1500 {
                let next = mesh.move_body(feet, feet + step, f.body, airborne).feet;
                if next.distance(feet) < 0.01 {
                    break;
                }
                feet = next;
            }
            low = low.min(feet);
            high = high.max(feet);
            let outside = feet.cmplt(min - 0.1).any() || feet.cmpgt(max + 0.1).any();
            escaped += u32::from(outside);
        }
        println!("  {name}: stops within {low:.1} to {high:.1}, {escaped}/32 escape");
    }
}

const MOVES_USAGE: &str = "usage: moves <CODE> <distance> <script>...
A script is steps like \"10 3:up+boost 20:up 1:jump+light 60\": frames, then what is held.
Held: up, down, left, right (up is toward the target), light, heavy, ki, jump, descend,
boost, guard; \"away\" turns the back to the target. A negative distance puts the target\nin the air, 0 leaves it out. TOKI_NO_TURN_AROUND=1 and TOKI_KEEP_STRAFING=1 apply.
The camera looks straight at the target; with TOKI_MOVES_CAMERA=1 the stick goes by the battle
camera instead, whose direction is printed after \"camera\", and the movement's on the screen after
\"way\". TOKI_MOVES_EVERY_TICK=1 prints every tick.";

/// Plays a button script with a character's own files on flat ground, and
/// prints every action the fighter goes through: when, where and how fast.
fn report_moves(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
    distance: f32,
    script: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use std::sync::Arc;

    use glam::Vec3;
    use toki_formats::camera::{
        CAMERA_PATH, CHARA_MODEL_PATH, CHARA_SPEC_PATH, CameraTable, camera_ids, chara_model_spec,
    };
    use toki_formats::{bac::BacFile, bcm::BcmFile, ean::Ean};
    use toki_sim::mob_action::{AnimBank, slot};
    use toki_sim::{
        BacSet, BattleWorld, BcmSet, CameraOptions, CameraParams, CameraStage, CameraStick, CameraSystem, FlickAssist,
        Homebrew, PadLayout, PlayerInput, buttons,
    };

    let dir = format!("data/chara/{code}/{code}");
    let bcm = BcmFile::parse(&cpk.read(&format!("{dir}_PLAYER.bcm"))?)?;
    let mut bac = BacSet::with_chara(BacFile::parse(&cpk.read(&format!("{dir}_PLAYER.bac"))?)?);
    bac.slots[slot::CMN] = Some(BacFile::parse(&cpk.read("data/chara/CMN/CMN.bac")?)?);
    bac.cmn_anims = Some(AnimBank::from_ean(&Ean::parse(&cpk.read("data/chara/CMN/CMN.ean")?)?, None));
    bac.chara_anims = Some(AnimBank::from_ean(&Ean::parse(&cpk.read(&format!("{dir}.ean"))?)?, None));

    let mut world = BattleWorld::new_training_arena();
    world.init_positions(false, |_| None);
    world.arena_radius = 1000.0;
    if distance == 0.0 {
        world.lock_on_target = None;
    }
    let (bcm, bac) = (Arc::new(BcmSet::with_base(bcm)), Arc::new(bac));
    for f in &mut world.fighters {
        f.set_bcm(Arc::clone(&bcm));
        f.set_bac(Arc::clone(&bac));
        f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
        f.position = Vec3::Y * f.position.y;
        f.facing = Vec3::Z;
    }
    world.fighters[1].facing = Vec3::NEG_Z;
    world.fighters[1].position.z = distance.abs();
    if distance < 0.0 {
        world.fighters[1].airborne = true;
        world.fighters[1].position.y += 4.0;
    }

    // The options the app reads from the environment work here too.
    let homebrew = Homebrew::from_env(|name| std::env::var(name).ok());
    world.fighters[0].homebrew = homebrew;
    println!("{code}, target {distance} m ahead: {script}");
    let start = world.fighters[0].position;
    let mut last = None;
    let every_tick = std::env::var_os("TOKI_MOVES_EVERY_TICK").is_some();
    let mut camera = None;
    if std::env::var_os("TOKI_MOVES_CAMERA").is_some() {
        let model = chara_model_spec(&cpk.read(CHARA_MODEL_PATH)?, code)?.ok_or("no such character")?;
        let ids = camera_ids(&cpk.read(CHARA_SPEC_PATH)?, model.id, 0)?.ok_or("no camera values")?;
        let table = CameraTable::parse(&cpk.read(CAMERA_PATH)?)?;
        let params = CameraParams::from_table(&table, ids).ok_or("no camera values")?;
        for f in &mut world.fighters {
            f.size_class = model.size;
        }
        let mut c = CameraSystem::new(CameraOptions::default());
        c.set_stage(params, Arc::new(CameraStage::default()));
        c.reset(&world);
        camera = Some(c);
    }
    for step in script.split_whitespace() {
        let (frames, held) = step.split_once(':').unwrap_or((step, ""));
        let mut input = PlayerInput::default();
        for name in held.split('+').filter(|n| !n.is_empty()) {
            match name {
                "up" => input.stick_y = 127,
                "down" => input.stick_y = -127,
                "left" => input.stick_x = -127,
                "right" => input.stick_x = 127,
                "light" => input.buttons |= buttons::LIGHT,
                "heavy" => input.buttons |= buttons::HEAVY,
                "ki" => input.buttons |= buttons::KIBLAST,
                "jump" => input.buttons |= buttons::JUMP | buttons::ASCEND,
                "descend" => input.buttons |= buttons::DESCEND,
                "boost" => input.buttons |= buttons::BOOST,
                "guard" => input.buttons |= buttons::GUARD,
                // Looks away from the target, as after flying off.
                "away" => world.fighters[0].facing = Vec3::NEG_Z,
                _ => return Err(format!("{name}?\n{MOVES_USAGE}").into()),
            }
        }
        for _ in 0..frames.parse::<u32>()? {
            let mut yaw = 0.0;
            if let Some(camera) = &camera {
                let pose = camera.pose();
                let d = pose.interest - pose.position;
                yaw = d.x.atan2(d.z);
                input.camera_yaw = (yaw / std::f32::consts::TAU * 65536.0) as i32 as u16;
            } else if world.lock_on_target.is_some() {
                let d = world.fighters[1].position - world.fighters[0].position;
                if d.x != 0.0 || d.z != 0.0 {
                    let turns = d.x.atan2(d.z) / std::f32::consts::TAU;
                    input.camera_yaw = (turns * 65536.0) as i32 as u16;
                }
            }
            let from = world.fighters[0].position;
            world.step(&[input]);
            let mut way = String::new();
            if let Some(camera) = &mut camera {
                let d = world.fighters[0].position - from;
                camera.update(&world, &CameraStick::default());
                if d.x != 0.0 || d.z != 0.0 {
                    let turn = (d.x.atan2(d.z) - yaw).sin_cos();
                    way = format!(" camera {:.1} way {:.0}", yaw.to_degrees(), turn.0.atan2(turn.1).to_degrees());
                }
            }
            let f = &world.fighters[0];
            let now = (f.state.id, f.mob_action.action_id(), f.in_air());
            if last != Some(now) || every_tick {
                last = Some(now);
                let to = world.fighters[1].position - f.position;
                println!(
                    "  {:4} {:9} {:4} {:6} at {:6.2} speed {:.3} facing {:5.2} {:5.2} pitch {:5.2} \
                     target {:.2} clip {:4.0}{}{way}",
                    world.tick,
                    now.0.name(),
                    now.1,
                    if now.2 { "air" } else { "ground" },
                    f.position - start,
                    f.velocity.length() / 60.0,
                    f.facing.x,
                    f.facing.z,
                    f.pitch,
                    to.length(),
                    f.mob_action.root_yaw().to_degrees(),
                    if f.mob_action.is_hidden() { " hidden" } else { "" },
                );
            }
        }
    }
    let f = &world.fighters[0];
    println!(
        "  {:4} ends at {:.2}, {:.2} off the ground",
        world.tick,
        f.position - start,
        f.altitude()
    );
    Ok(())
}

fn parse_num(s: &str) -> Option<usize> {
    if let Some(hex) = s.strip_prefix("0x") {
        usize::from_str_radix(hex, 16).ok()
    } else {
        s.parse().ok()
    }
}

/// Everything that decides if a command entry starts, and what it plays.
fn describe_bcm(e: &toki_formats::bcm::BcmEntry) -> String {
    format!(
        "btn={:#x} dir={:#x} hold={:?}({}) loop={} act={:#x} cond18={:#x} state1c={:#x} bac={} air={:?} target={:?} charged={} v2e={} recv={} ki={} stamina={} model={}",
        e.button_mask,
        e.dir_condition,
        e.hold_type,
        e.hold_frames,
        e.loop_mode,
        e.activator_state,
        e.cancel_flags,
        e.bac_entry_id_1c,
        e.bac_id,
        e.air_bac_id(),
        e.target_bac_id(),
        e.aux_22[0] as i16,
        e.aux_22[6],
        e.receiver_type,
        e.ki_cost(),
        e.stamina_cost,
        e.model,
    )
}

/// One line per item that moves, turns or animates the fighter; a count for the rest.
fn print_bac_items(t: &toki_formats::bac::BacTypeItems) {
    use toki_formats::bac::BacTypeItems::*;
    let span = |h: &toki_formats::bac::BacItemHeader| format!("{}+{}", h.start_time, h.duration);
    match t {
        Animation(v) => v.iter().for_each(|i| {
            println!(
                "    anim     {} ean={}:{} flags={:#x} frames={}..{} loop={} speed={} blend={}/{}",
                span(&i.hdr), i.ean_type, i.ean_index, i.flags, i.frame_start, i.frame_end,
                i.frame_loop, i.speed, i.blend_weight, i.blend_time
            )
        }),
        Movement(v) => v.iter().for_each(|i| {
            println!("    move     {} flags={:#x} vel={:?} accel={:?}", span(&i.hdr), i.flags, i.vel, i.accel)
        }),
        Tracking(v) => v.iter().for_each(|i| {
            println!("    track    {} rate={} mode={} flags={:#x}", span(&i.hdr), i.rate, i.mode, i.flags)
        }),
        HomingMovement(v) => v.iter().for_each(|i| {
            println!(
                "    homing   {} kind={} flags={:#x} speed={} ({}) lead={} offset={:?} bones={}/{}",
                span(&i.hdr), i.homing_type, i.flags, i.speed, i.speed.to_bits() as i32, i.unk10,
                i.offset, i.unk20, i.unk24
            )
        }),
        TargetColFlags(v) => v.iter().for_each(|i| println!("    colflags {} {:#x}", span(&i.hdr), i.flags)),
        MobStatusFlags(v) => v.iter().for_each(|i| println!("    status   {} {:#x}", span(&i.hdr), i.flags)),
        BcmCallback(v) => v.iter().for_each(|i| println!("    cancel   {} {:#x}", span(&i.hdr), i.cancel_flags)),
        TimeScale(v) => v.iter().for_each(|i| println!("    time     {} {}", span(&i.hdr), i.time_scale)),
        Function(v) => v.iter().for_each(|i| {
            println!("    func     {} {:#x}/{:#x} {:?}", span(&i.hdr), i.func_type, i.unk0a, i.params)
        }),
        Effect(v) => v.iter().for_each(|i| {
            println!(
                "    effect   {} bank={} bone={} skill={} id={} pos={:?} rot={:?} flags={:#x}",
                span(&i.hdr), i.eepk_type, i.bone_link, i.skill_id, i.effect_id, i.pos, i.rot, i.flags
            )
        }),
        AuraEffect(v) => v.iter().for_each(|i| {
            println!(
                "    aura     {} type={} flags={:#x} unk0c={:#x}",
                span(&i.hdr), i.aura_type, i.flags, i.unk0c
            )
        }),
        ChargeA(v) | ChargeB(v) => v.iter().for_each(|i| {
            println!("    charge{} {} mode={} param={} ticks={}", if matches!(t, ChargeA(_)) { "A" } else { "B" }, span(&i.hdr), i.mode, i.param, i.loop_frame)
        }),
        other => println!("    type {:#04x} x{}", other.type_id(), other.len()),
    }
}

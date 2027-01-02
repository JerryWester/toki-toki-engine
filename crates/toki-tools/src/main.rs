//! `toki-cpk` — read-only CPK inspector.
//!
//! Reads the user's `data.cpk` in place, from the folder where the game finds it
//! ([`toki_formats::game_files`]), and prints metadata to stdout. It deliberately
//! has **no** extract/write command so game data never leaves that folder.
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
//! toki-cpk fight <CODE> <CODE> [seconds] [seed] [mode] [mode] [stage]
//! toki-cpk moves <CODE> <distance> <script>...
//! toki-cpk stage [code]
//! toki-cpk collision [CODE]...
//! toki-cpk stages
//! toki-cpk bcs <CODE|path.bcs> [part_set]
//! toki-cpk costumes <CODE>...
//! toki-cpk bdm <path.bdm> [entry_id]
//! toki-cpk statuses
//! toki-cpk bsa [path.bsa] [entry_id]
//! toki-cpk hitboxes <CODE>...   (TOKI_BODY=0..11 for a race)
//! toki-cpk skills [CODE [costume] | NUMBER | named WORD]
//! toki-cpk holds [WORD [distance]]
//! toki-cpk souls [NUMBER | texts]
//! toki-cpk shots [CODE [costume]]
//! toki-cpk stats [level] <CODE>...
//! toki-cpk functions <CODE | path.bac>...
//! toki-cpk sounds [bank]
//! toki-cpk ems <path.ems> [node [frame]]
//! toki-cpk effects <path.eepk> [effect_id]...
//! toki-cpk texts <path.msg> [name_part]
//! toki-cpk craters [path_prefix]
//! toki-cpk scd [path_prefix | path.scd]
//! toki-cpk ai <mode | path.bai | path.bas> [section]
//! toki-cpk ai uses <section>...
//! toki-cpk quest [NAME]        (such as TMQ_0101; all parallel quests without)
//! ```

mod quest;

use std::collections::HashMap;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::BufReader;
use std::sync::Arc;

use toki_formats::ai::{
    AI_SETTING_PATH, AI_TABLE_PATH, AiModes, AiRule, AiRules, AiSettings, COMMON_RULES_PATH,
    COMMON_SECTION,
};
use toki_formats::avatar::Race;
use toki_formats::bcs::{Bcs, BoneScale};
use toki_formats::body_shape::{BODY_SHAPE_PATH, BodyShape};
use toki_formats::bsa::BsaFile;
use toki_formats::camera::{
    CHARA_MODEL_PATH, CHARA_SPEC_PATH, CharaFiles, chara_model_code, chara_model_spec,
};
use toki_formats::chara::{CMN_BSA_PATH, CMN_SHOT_BDM_PATH};
use toki_formats::chara_stats::{
    BATTLE_SETTING_PATH, BattleSetting, CharaStats, FIGHTER_LEVEL, LEVEL_PARAM_PATH,
    SUPER_SOUL_PATH, chara_stats, costumes, unlisted_stats,
};
use toki_formats::costume_item::ItemHead;
use toki_formats::cpk::CpkReader;
use toki_formats::eepk::{EepkEffect, EepkFile, PoolKind, SpawnEntry};
use toki_formats::emb::{Emb, Emm};
use toki_formats::emo::EmoFile;
use toki_formats::ems::{Ems, Pose};
use toki_formats::esk::Esk;
use toki_formats::game_files;
use toki_formats::msg::MsgFile;
use toki_formats::power_up::PowerUps;
use toki_formats::scd::{Motion, Scd, Shape};
use toki_formats::skill::{
    AWOKEN_SLOT, CUSTOM_SKILL_PATH, CustomSkillFile, FormSkillSet, OtherSkills, SLOT_COUNT,
    SkillAsset, SkillChanges, SkillDef, SkillNames, SkillOwner, skill_changes,
};
use toki_formats::soul_text::describe;
use toki_formats::super_soul::SuperSoul;
use toki_render::frame_data::FrameData;
use toki_sim::super_soul::supports;
use toki_sim::{BacSet, BcmSet, Body, FormChara};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cpk_path = game_files::data_cpk().ok_or_else(game_files::not_found)?;
    let cpk_path = cpk_path
        .into_os_string()
        .into_string()
        .map_err(|path| format!("not valid Unicode: {}", path.display()))?;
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
                    if e.is_compressed() {
                        "  [CRILAYLA]"
                    } else {
                        ""
                    }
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
                    .map(|&b| {
                        if (0x20..0x7F).contains(&b) {
                            b as char
                        } else {
                            '.'
                        }
                    })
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
        Some("texts") => {
            let path = args.get(1).ok_or("usage: texts <path.msg> [name]")?;
            let part = args.get(2).map_or("", String::as_str);
            let texts = MsgFile::parse(&cpk.read(path)?)?;
            for (name, text) in texts.iter().filter(|(name, _)| name.contains(part)) {
                println!("{name}: {}", text.unwrap_or("-"));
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
                    .map(|&b| {
                        if (0x20..0x7F).contains(&b) {
                            b as char
                        } else {
                            '.'
                        }
                    })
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
                    sub.texture_defs
                        .iter()
                        .map(|t| t.texture_index)
                        .collect::<Vec<_>>(),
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
                        Ok(img) => println!(
                            "  texture[{i}] {}x{} mips={}",
                            img.width,
                            img.height,
                            img.mips.len()
                        ),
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
                    o.name,
                    p.x,
                    p.y,
                    p.z,
                    fwd.x,
                    fwd.y,
                    fwd.z,
                    o.entities.len()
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
                        clip.name,
                        clip.frame_count,
                        clip.param,
                        clip.nodes.len()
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
                            c.name,
                            c.frame_count,
                            c.nodes.len(),
                            c.param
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
            let path = args
                .get(1)
                .ok_or("usage: bcm <path.bcm> [parent_idx | plays <bac_id>...]")?;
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
                    println!(
                        "  idx={:<6}{} child={:?}",
                        e.index,
                        describe_bcm(e),
                        e.child
                    );
                }
            }
        }
        Some("bcs") => {
            use toki_formats::bcs::Bcs;
            let code = args.get(1).ok_or("usage: bcs <CODE|path.bcs> [part_set]")?;
            let path = if code.contains('/') {
                code.clone()
            } else {
                CharaFiles::find(&cpk.read(CHARA_MODEL_PATH)?, code).bcs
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
                        p.code,
                        p.model,
                        p.model2,
                        p.texture,
                        p.shader,
                        p.flags,
                        p.hide_parts,
                        p.hide_mats,
                        p.files,
                        p.colors
                            .iter()
                            .map(|c| (c.group, c.color))
                            .collect::<Vec<_>>(),
                    );
                    for x in &p.physics {
                        println!("      physics: {x:?}");
                    }
                }
            }
            for (id, g) in bcs.part_colors.iter().enumerate() {
                if let Some(g) = g {
                    println!(
                        "  colors {id} {:?}: {} choices, first {:?}",
                        g.name,
                        g.colors.len(),
                        g.colors.first()
                    );
                }
            }
            for (id, b) in bcs.bodies.iter().enumerate() {
                println!(
                    "  body {id}: {:?}",
                    b.iter()
                        .map(|s| (s.bone.as_str(), s.scale))
                        .collect::<Vec<_>>()
                );
            }
        }
        Some("chara") => {
            use toki_formats::chara::{CharaDef, build_character};
            use toki_formats::ean::evaluate_skin_matrices;
            use toki_formats::emd::Emd;
            let code = args.get(1).map(String::as_str).unwrap_or("GOK");
            let costume: u32 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
            let start = std::time::Instant::now();
            let paths = CharaFiles::find(&cpk.read(CHARA_MODEL_PATH)?, code);
            let bcs = toki_formats::bcs::Bcs::parse(&cpk.read(&paths.bcs)?)?;
            let def = CharaDef::resolve(&cpk.toc, code, paths, costume, &bcs)
                .ok_or("character or part set not found")?;
            let mut files = HashMap::new();
            for p in def.required_paths() {
                files.insert(p.clone(), cpk.read(&p)?);
            }
            let main_esk = Esk::parse(&files[&def.esk])?;
            let main_bw = main_esk.bind_world_matrices();
            for name in ["b_C_Pelvis", "b_C_Spine1", "b_C_Chest", "b_C_Head"] {
                if let Some((i, b)) = main_esk
                    .bones
                    .iter()
                    .enumerate()
                    .find(|(_, b)| b.name == name)
                {
                    println!(
                        "  main {name:<12} bind_pos={:?} inv_bind_t={:?}",
                        main_bw[i].w_axis.truncate(),
                        b.inv_bind.map(|m| m.w_axis.truncate())
                    );
                }
            }
            for part in &def.parts {
                let emd = Emd::parse(&files[&part.emd])?;
                let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
                for (_, _, sub) in emd.submeshes() {
                    for v in &sub.vertices {
                        for k in 0..3 {
                            mn[k] = mn[k].min(v.position[k]);
                            mx[k] = mx[k].max(v.position[k]);
                        }
                    }
                }
                println!(
                    "  part {:<22} raw_emd_y=[{:.3}..{:.3}] scd_esk={:?}",
                    part.name,
                    mn[1],
                    mx[1],
                    part.scd_esk.is_some()
                );
                if let Some(sp) = &part.scd_esk {
                    let scd = Esk::parse(&files[sp])?;
                    let sbw = scd.bind_world_matrices();
                    for (i, b) in scd.bones.iter().enumerate().take(8) {
                        println!(
                            "    scd[{i:2}] {:<20} p={:?} rel_p={:?} bw={:?} inv_t={:?}",
                            b.name,
                            b.parent,
                            &b.relative.position[..3],
                            sbw[i].w_axis.truncate(),
                            b.inv_bind.map(|m| m.w_axis.truncate())
                        );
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
                chara
                    .idle_clip()
                    .map(|c| (&c.name, c.frame_count, c.nodes.len())),
                start.elapsed().as_millis(),
            );
            let mats =
                evaluate_skin_matrices(&chara.skeleton, &chara.inv_bind, chara.idle_clip(), 0.0);
            for d in &chara.draws {
                let (mut mn, mut mx) = (f32::MAX, f32::MIN);
                let mut max_w_err = 0.0f32;
                for v in &d.vertices {
                    let p = glam::Vec3::from(v.position);
                    let mut sp = glam::Vec3::ZERO;
                    for k in 0..4 {
                        if v.bone_weights[k] > 0.0 {
                            sp += mats[v.bone_indices[k] as usize].transform_point3(p)
                                * v.bone_weights[k];
                        }
                    }
                    mn = mn.min(sp.y);
                    mx = mx.max(sp.y);
                    let wsum: f32 = v.bone_weights.iter().sum();
                    max_w_err = max_w_err.max((wsum - 1.0).abs());
                }
                println!(
                    "  draw {:<38} skinned_y=[{mn:.3}..{mx:.3}] dyt_band={} eye={}",
                    d.name, d.material.dyt_band, d.material.is_eye
                );
            }
        }
        Some("costumes") => {
            use toki_formats::bcs::Bcs;
            use toki_formats::chara::{CharaDef, build_character};
            // Assembles every part set of the given characters and reports problems.
            let cms = cpk.read(CHARA_MODEL_PATH)?;
            for code in &args[1..] {
                let paths = CharaFiles::find(&cms, code);
                let bcs = Bcs::parse(&cpk.read(&paths.bcs)?)?;
                let (mut built, mut max_bones) = (0, 0);
                for id in 0..bcs.part_sets.len() as u32 {
                    if bcs.part_set(id).is_none() {
                        continue;
                    }
                    let Some(mut def) = CharaDef::resolve(&cpk.toc, code, paths.clone(), id, &bcs)
                    else {
                        println!("{code} {id}: no meshes or no skeleton");
                        continue;
                    };
                    // The motion files are the same for every costume.
                    if built == 0 {
                        let files = [&def.ean, &def.bcm, &def.bac, &def.bdm];
                        for (kind, file) in ["ean", "bcm", "bac", "bdm"].iter().zip(files) {
                            if file.is_none() {
                                println!("{code}: no .{kind}");
                            }
                        }
                    }
                    (def.ean, def.bcm, def.bac, def.cmn_bac, def.cmn_ean) = Default::default();
                    (def.tail_ean, def.bdm, def.cmn_bdm) = Default::default();
                    def.face_eans = Default::default();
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
            use toki_formats::stage::{StageDef, build_stage, eve_map_path, map_path};
            use toki_formats::stage_list::DEFAULT_STAGE;

            let code = args.get(1).map(String::as_str).unwrap_or(DEFAULT_STAGE);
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
                let versions = if wanted.is_some() {
                    e.sub_entries.len()
                } else {
                    1
                };
                for (k, s) in e.sub_entries[..versions].iter().enumerate() {
                    let fx: Vec<String> = s
                        .hit_effects()
                        .iter()
                        .filter(|e| e.effect_id >= 0)
                        .map(|e| format!("{}:{}:{}", e.bank, e.package_id, e.effect_id))
                        .collect();
                    println!(
                        "{:>5}.{k} stops={}/{} slow={}@{}/{}@{} type={:#04x} added_damage={} push={}/{} launch={:?} accel_y={} invincible={} status={:#x} flags={:#010x} vfx=[{}]",
                        e.id,
                        s.hit_stop,
                        s.remote_time,
                        s.attacker_slow_frames(),
                        s.attacker_slow_rate(),
                        s.victim_slow_frames(),
                        s.victim_slow_rate(),
                        s.damage_type,
                        s.damage_amount,
                        s.push_speed,
                        s.push_decay,
                        s.launch,
                        s.launch_accel_y,
                        s.invincible_time,
                        s.status,
                        s.flags,
                        fx.join(",")
                    );
                }
            }
        }
        Some("statuses") => report_statuses(&mut cpk)?,
        Some("bsa") => match args.get(1) {
            Some(path) => {
                let wanted = args.get(2).map(|s| s.parse()).transpose()?;
                print_bsa(&mut cpk, path, wanted)?;
            }
            None => check_bsa_files(&mut cpk)?,
        },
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
        Some("ai") => print_ai(&mut cpk, &args[1..])?,
        Some("quest") => {
            // The game's texts are in another archive.
            let texts = std::path::Path::new(&cpk_path).with_file_name("data1.cpk");
            let mut texts = CpkReader::open(BufReader::new(File::open(texts)?))?;
            let read_text = |path: &str| texts.read(path).ok();
            quest::report(&mut cpk, read_text, args.get(1).map(String::as_str))?;
        }
        Some("fight") => report_fight(&mut cpk, &args[1..])?,
        Some("moves") => {
            let [code, distance, script @ ..] = &args[1..] else {
                return Err(MOVES_USAGE.into());
            };
            for script in script {
                report_moves(&mut cpk, code, distance.parse()?, script)?;
            }
        }
        Some("sounds") => match args.get(1) {
            Some(bank) => print_bank(&mut cpk, bank)?,
            None => check_sounds(&mut cpk)?,
        },
        Some("skills") => report_skills(&mut cpk, &cpk_path, &args[1..])?,
        Some("holds") => report_holds(&mut cpk, &cpk_path, &args[1..])?,
        Some("souls") => match args.get(1) {
            Some(word) if word == "texts" => report_soul_texts(&mut cpk, &cpk_path)?,
            Some(number) => {
                let idb = cpk.read(SUPER_SOUL_PATH)?;
                let soul = SuperSoul::parse(&idb, number.parse()?, |_| None)?;
                println!("{soul:#?}");
            }
            None => report_souls(&mut cpk, &cpk_path)?,
        },
        Some("shots") => report_shots(&mut cpk, &args[1..])?,
        Some("stats") => report_stats(&mut cpk, &args[1..])?,
        Some("functions") => report_functions(&mut cpk, &args[1..])?,
        Some("ems") => {
            let path = args.get(1).ok_or("usage: ems <path.ems> [node [frame]]")?;
            let ems = Ems::parse(&cpk.read(path)?)?;
            match args.get(2) {
                None => {
                    for root in ems.roots() {
                        print_sprite_tree(&ems, root, 0);
                    }
                }
                Some(name) => {
                    let node = ems.find(name).ok_or("node not found")?;
                    let frame = args.get(3).map_or(Ok(0.0), |f| f.parse())?;
                    print_sprites(&ems, node, frame);
                }
            }
        }
        Some("effects") => {
            let path = args.get(1).ok_or("usage: effects <path.eepk> [id]...")?;
            let ids: Vec<u32> = args[2..].iter().filter_map(|a| a.parse().ok()).collect();
            print_effects(&mut cpk, path, |effect, _| {
                ids.is_empty() || ids.contains(&effect.id)
            })?;
        }
        Some("craters") => {
            use toki_formats::eepk::flags24;
            let prefix = args.get(1).map_or("data/", String::as_str);
            let paths: Vec<String> = (cpk.toc.with_prefix(prefix))
                .filter(|e| e.path.ends_with(".eepk"))
                .map(|e| e.path.clone())
                .collect();
            for path in paths {
                let carves = |s: &SpawnEntry| s.flags24 & flags24::CARVE != 0;
                if let Err(e) = print_effects(&mut cpk, &path, |_, spawn| carves(spawn)) {
                    println!("{path}: {e}");
                }
            }
        }
        Some("scd") => match args.get(1) {
            Some(path) if path.ends_with(".scd") => print_scd(&Scd::parse(&cpk.read(path)?)?),
            prefix => check_scd_files(&mut cpk, prefix.map_or("data/", String::as_str))?,
        },
        Some("ers") => {
            use toki_formats::ers::ErsFile;
            let ers = ErsFile::parse(&cpk.read("data/vfx/vfx_spec.ers")?)?;
            for g in ers.groups.iter().flatten() {
                println!("group[{}]: {} entries", g.index, g.entries.len());
                for e in g.entries.iter().take(20) {
                    println!("  id={:<4} name={:<8} path={}", e.id, e.name, e.path);
                }
            }
        }
        Some("aur") => {
            use toki_formats::aur::AurFile;
            let aur = AurFile::parse(&cpk.read("data/system/aura_setting.aur")?)?;
            println!(
                "aura_setting.aur: {} auras, {} types ({:?}), {} chara mappings",
                aur.auras.len(),
                aur.type_names.len(),
                aur.type_names,
                aur.charas.len()
            );
            for a in aur.auras.iter().take(12) {
                let ids: Vec<String> = a
                    .effects
                    .iter()
                    .map(|e| format!("{}:{}", e.aura_type, e.effect_id))
                    .collect();
                println!("  aura[{:2}] {}", a.id, ids.join(" "));
            }
            for c in aur.charas.iter().take(20) {
                println!(
                    "  chara id={:<3} costume={:<2} aura={:<2} glare={}",
                    c.chara_id, c.costume, c.aura_id, c.is_lasting
                );
            }
        }
        Some("eepk") => {
            use toki_formats::eepk::EepkFile;
            let path = args
                .get(1)
                .ok_or("usage: eepk <path.eepk> [effect_id]...")?;
            let ids: Vec<usize> = args[2..].iter().filter_map(|s| parse_num(s)).collect();
            let eepk = EepkFile::parse(&cpk.read(path)?)?;
            println!(
                "{path}: {} pools, {} effect slots",
                eepk.pools.len(),
                eepk.effects.len()
            );
            for p in &eepk.pools {
                println!(
                    "  pool {:?}: size={} elems={} coll={:?} mat={:?} tex={:?}",
                    p.kind,
                    p.pool_size,
                    p.elements.len(),
                    p.collection_file,
                    p.material_file,
                    p.texture_file
                );
            }
            for id in &ids {
                match eepk.effect(*id) {
                    Some(eff) => {
                        println!(
                            "  effect[{id}] (id={}): {} spawns",
                            eff.id,
                            eff.spawns.len()
                        );
                        for s in &eff.spawns {
                            println!(
                                "    pool={:?} res={} attach={} turn={} rel={} axis={} delay={} mot={} f20={:#x} f24={:#x} off={:?} scale={:?} loop={}..{} bone={:?}",
                                s.pool_kind(),
                                s.resource_index,
                                s.attach_type,
                                s.turn_mode,
                                s.release_mode,
                                s.axis,
                                s.delay_frames,
                                s.motion_id,
                                s.flags20,
                                s.flags24,
                                s.offset,
                                s.scale,
                                s.loop_start,
                                s.loop_end,
                                s.bone_name
                            );
                        }
                    }
                    None => println!("  effect[{id}] <empty>"),
                }
            }
        }
        Some("vfx-audit") => {
            use toki_formats::{
                ecf::EcfFile,
                eepk::{EepkFile, PoolKind},
                ema::EmaFile,
                emb::Emb,
                emo::EmoFile,
                emp::EmpFile,
                etr::EtrFile,
            };
            let target = args
                .get(1)
                .map(String::as_str)
                .unwrap_or("data/vfx/cmn/BTL_CMN.eepk");
            let dir = target
                .rsplit_once('/')
                .map(|(d, _)| format!("{d}/"))
                .unwrap_or_default();
            let eepk = EepkFile::parse(&cpk.read(target)?)?;
            println!(
                "Auditing {target} ({} active effects)...",
                eepk.effects.iter().flatten().count()
            );
            for p in &eepk.pools {
                match p.kind {
                    PoolKind::Particle => {
                        if let Some(c) = &p.collection_file {
                            let emb = Emb::parse(&cpk.read(&format!("{dir}{c}"))?)?;
                            let (mut ok, mut err, mut nodes) = (0, 0, 0);
                            for e in &emb.entries {
                                match EmpFile::parse(&e.data) {
                                    Ok(emp) => {
                                        ok += 1;
                                        nodes += emp.roots.len();
                                    }
                                    Err(ex) => {
                                        err += 1;
                                        println!("  EMP err {:?}: {ex}", e.name);
                                    }
                                }
                            }
                            println!("  Particles ({c}): {ok} ok, {err} err, {nodes} root nodes");
                        }
                    }
                    PoolKind::Trace => {
                        if let Some(c) = &p.collection_file {
                            let emb = Emb::parse(&cpk.read(&format!("{dir}{c}"))?)?;
                            let (mut ok, mut err, mut ems) = (0, 0, 0);
                            for e in &emb.entries {
                                match EtrFile::parse(&e.data) {
                                    Ok(etr) => {
                                        ok += 1;
                                        ems += etr.emitters.len();
                                    }
                                    Err(ex) => {
                                        err += 1;
                                        println!("  ETR err {:?}: {ex}", e.name);
                                    }
                                }
                            }
                            println!("  Traces ({c}): {ok} ok, {err} err, {ems} emitters");
                        }
                    }
                    PoolKind::ColorFade => {
                        if let Some(c) = &p.collection_file {
                            let emb = Emb::parse(&cpk.read(&format!("{dir}{c}"))?)?;
                            let (mut ok, mut err) = (0, 0);
                            for e in &emb.entries {
                                match EcfFile::parse(&e.data) {
                                    Ok(_) => ok += 1,
                                    Err(ex) => {
                                        err += 1;
                                        println!("  ECF err {:?}: {ex}", e.name);
                                    }
                                }
                            }
                            println!("  ColorFades ({c}): {ok} ok, {err} err");
                        }
                    }
                    PoolKind::Object => {
                        let (mut emo_ok, mut ema_ok, mut err) = (0, 0, 0);
                        for el in &p.elements {
                            for f in &el.files {
                                let full = format!("{dir}{}", f.name);
                                if f.kind == 0 {
                                    match cpk.read(&full).and_then(|b| Ok(EmoFile::parse(&b)?)) {
                                        Ok(_) => emo_ok += 1,
                                        Err(ex) => {
                                            err += 1;
                                            println!("  EMO err {full}: {ex}");
                                        }
                                    }
                                } else if f.kind == 3 {
                                    match cpk.read(&full).and_then(|b| Ok(EmaFile::parse(&b)?)) {
                                        Ok(_) => ema_ok += 1,
                                        Err(ex) => {
                                            err += 1;
                                            println!("  EMA err {full}: {ex}");
                                        }
                                    }
                                }
                            }
                        }
                        println!("  Objects: {emo_ok} EMO ok, {ema_ok} EMA ok, {err} err");
                    }
                    PoolKind::Light => {
                        println!("  Lights: {} elements", p.elements.len());
                    }
                }
            }
        }
        Some("vfx-shaders") => {
            use std::collections::BTreeSet;
            use toki_formats::emb::Emm;
            use toki_formats::shader_archive::{ShaderArchive, archive_paths};
            let mut archive = ShaderArchive::new();
            let paths: Vec<String> = archive_paths(cpk.toc.entries.iter().map(|e| e.path.as_str()))
                .into_iter()
                .map(str::to_owned)
                .collect();
            for p in &paths {
                archive.add_file(&cpk.read(p)?)?;
            }
            let mut wanted = BTreeSet::new();
            for name in [
                "T1_VFX",
                "T1_VFX_MTN",
                "T1_VFX_MTN_REFRACT",
                "T1_VFX_TRC_RI",
            ] {
                wanted.insert(name.to_owned());
            }
            for emm_path in [
                "data/vfx/cmn/BTL_AURA.ptcl.emm",
                "data/vfx/cmn/BTL_AURA.trc.emm",
                "data/vfx/cmn/BTL_CMN.ptcl.emm",
                "data/vfx/cmn/BTL_CMN.trc.emm",
            ] {
                if let Ok(bytes) = cpk.read(emm_path)
                    && let Ok(emm) = Emm::parse(&bytes)
                {
                    let mut uniq = BTreeSet::new();
                    for m in &emm.materials {
                        uniq.insert(m.shader.clone());
                        wanted.insert(m.shader.clone());
                    }
                    println!(
                        "{emm_path}: {} mats, shaders={:?}",
                        emm.materials.len(),
                        uniq
                    );
                }
            }
            for tech_name in &wanted {
                if let Some(t) = archive.technique(tech_name)
                    && let Ok((vs, ps)) = archive.technique_shaders(t)
                {
                    let vs_vars: Vec<String> = vs
                        .cbuffers
                        .iter()
                        .flat_map(|cb| {
                            cb.variables
                                .iter()
                                .filter(|v| v.used)
                                .map(|v| v.name.clone())
                        })
                        .collect();
                    let ps_vars: Vec<String> = ps
                        .cbuffers
                        .iter()
                        .flat_map(|cb| {
                            cb.variables
                                .iter()
                                .filter(|v| v.used)
                                .map(|v| v.name.clone())
                        })
                        .collect();
                    let vs_in: Vec<String> = vs
                        .inputs
                        .iter()
                        .map(|i| format!("{}{}", i.semantic, i.semantic_index))
                        .collect();
                    let ps_tex: Vec<String> = ps
                        .bindings
                        .iter()
                        .map(|b| format!("{:?}:{}", b.kind, b.name))
                        .collect();
                    println!("TECH {tech_name}: vs_in={vs_in:?}");
                    println!("  VS vars: {vs_vars:?}");
                    println!("  PS vars: {ps_vars:?}");
                    println!("  PS bind: {ps_tex:?}");
                    if args
                        .get(1)
                        .is_some_and(|a| a.eq_ignore_ascii_case(tech_name))
                    {
                        let opts = toki_formats::dxbc::wgsl::Options {
                            color_targets: 1,
                            min_cbuffer_rows: Vec::new(),
                            linearize_target0: false,
                            ..Default::default()
                        };
                        if let Ok(tr) = toki_formats::dxbc::wgsl::translate_pair(&vs, &ps, &opts) {
                            println!("--- WGSL {tech_name} ---\n{}", tr.source);
                        }
                    }
                }
            }
        }
        Some("vfx-dump") => {
            use toki_formats::{
                eepk::{EepkFile, PoolKind},
                ema::EmaFile,
                emb::{Emb, Emm},
                emo::EmoFile,
                emp::EmpFile,
                esk::Esk,
                etr::EtrFile,
            };
            let target = args
                .get(1)
                .ok_or("usage: vfx-dump <path.eepk> <effect_id>")?;
            let effect_id: usize = args
                .get(2)
                .ok_or("usage: vfx-dump <path.eepk> <effect_id>")?
                .parse()?;
            let dir = target
                .rsplit_once('/')
                .map(|(d, _)| format!("{d}/"))
                .unwrap_or_default();
            let eepk = EepkFile::parse(&cpk.read(target)?)?;
            let eff = eepk.effect(effect_id).ok_or("effect not found")?;
            println!("{target} effect[{effect_id}]: {} spawns", eff.spawns.len());
            for (si, s) in eff.spawns.iter().enumerate() {
                println!(
                    "  spawn[{si}] pool={:?} res={} attach={} turn={} axis={} mot={} f20={:#x} f24={:#x} fade=({},{}) off={:?} off_sc={} rot=({:?},{:?},{:?}) scale={:?} loop={}..{} bone={:?}",
                    s.pool_kind(),
                    s.resource_index,
                    s.attach_type,
                    s.turn_mode,
                    s.axis,
                    s.motion_id,
                    s.flags20,
                    s.flags24,
                    s.fade_near,
                    s.fade_far,
                    s.offset,
                    s.offset_scale,
                    s.rot_x,
                    s.rot_y,
                    s.rot_z,
                    s.scale,
                    s.loop_start,
                    s.loop_end,
                    s.bone_name
                );
                let Some(kind) = s.pool_kind() else { continue };
                let Some(pool) = eepk.pools.iter().find(|p| p.kind == kind) else {
                    continue;
                };
                let res = s.resource_index as usize;
                match kind {
                    PoolKind::Object => {
                        if let Some(el) = pool.elements.get(res) {
                            for f in &el.files {
                                let full = format!("{dir}{}", f.name);
                                println!("    file kind={} {}", f.kind, full);
                                match f.kind {
                                    0 => {
                                        if let Ok(emo) =
                                            cpk.read(&full).and_then(|b| Ok(EmoFile::parse(&b)?))
                                        {
                                            println!("      EMO nodes={}", emo.nodes.len());
                                            for (ni, n) in emo.nodes.iter().enumerate() {
                                                let (sc, q, t) =
                                                    n.local_matrix.to_scale_rotation_translation();
                                                println!(
                                                    "        node[{ni}] {:<16} parent={} flags={:#x} t={:?} q={:?} s={:?} inv_bind={}",
                                                    n.name,
                                                    n.parent,
                                                    n.flags,
                                                    t.to_array(),
                                                    q.to_array(),
                                                    sc.to_array(),
                                                    n.inverse_bind.is_some()
                                                );
                                            }
                                            for (gi, g) in emo.model_groups.iter().enumerate() {
                                                for (mi, m) in g.models.iter().enumerate() {
                                                    if let Some(m) = m {
                                                        for (mgi, mg) in
                                                            m.mesh_groups.iter().enumerate()
                                                        {
                                                            let mut lo = [f32::INFINITY; 3];
                                                            let mut hi = [f32::NEG_INFINITY; 3];
                                                            for v in &mg.vertices {
                                                                for k in 0..3 {
                                                                    lo[k] =
                                                                        lo[k].min(v.position[k]);
                                                                    hi[k] =
                                                                        hi[k].max(v.position[k]);
                                                                }
                                                            }
                                                            println!(
                                                                "        group[{gi}].model[{mi}].mg[{mgi}] node={} vflags={:#x} verts={} bounds={:?}..{:?} tex_groups={:?}",
                                                                m.node_index,
                                                                mg.vertex_flags,
                                                                mg.vertices.len(),
                                                                lo,
                                                                hi,
                                                                mg.texture_groups
                                                                    .iter()
                                                                    .map(|tg| tg
                                                                        .iter()
                                                                        .map(|t| (
                                                                            t.texture_index,
                                                                            t.tile_u,
                                                                            t.tile_v
                                                                        ))
                                                                        .collect::<Vec<_>>())
                                                                    .collect::<Vec<_>>()
                                                            );
                                                            for mesh in &mg.meshes {
                                                                println!(
                                                                    "          mesh mat={} tex_grp={} tris={} bones={:?}",
                                                                    mesh.material_name,
                                                                    mesh.texture_group_index,
                                                                    mesh.indices.len() / 3,
                                                                    mesh.bones
                                                                );
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    1 => {
                                        if let Ok(emm) =
                                            cpk.read(&full).and_then(|b| Ok(Emm::parse(&b)?))
                                        {
                                            for mat in &emm.materials {
                                                let ps: Vec<String> = mat
                                                    .params
                                                    .iter()
                                                    .map(|p| format!("{}={}", p.name, p.as_f32()))
                                                    .collect();
                                                println!(
                                                    "      EMM {} shader={} [{}]",
                                                    mat.name,
                                                    mat.shader,
                                                    ps.join(", ")
                                                );
                                            }
                                        }
                                    }
                                    3 => {
                                        if let Ok(ema) =
                                            cpk.read(&full).and_then(|b| Ok(EmaFile::parse(&b)?))
                                        {
                                            println!(
                                                "      EMA val_cnt={} nodes={:?} motions={}",
                                                ema.value_count,
                                                ema.node_names,
                                                ema.motions.len()
                                            );
                                            for (mi, mot) in ema.motions.iter().enumerate() {
                                                if let Some(mot) = mot {
                                                    println!(
                                                        "        mot[{mi}] name={} frames={} kind={} param={} tracks={}",
                                                        mot.name,
                                                        mot.frame_count,
                                                        mot.kind,
                                                        mot.param,
                                                        mot.tracks.len()
                                                    );
                                                    for tr in mot.tracks.iter().take(40) {
                                                        let k0 = tr
                                                            .keys
                                                            .first()
                                                            .map(|k| (k.frame, k.value));
                                                        let km = tr
                                                            .keys
                                                            .get(tr.keys.len() / 2)
                                                            .map(|k| (k.frame, k.value));
                                                        let kl = tr
                                                            .keys
                                                            .last()
                                                            .map(|k| (k.frame, k.value));
                                                        println!(
                                                            "          tr target={} comp={} axis={} interp={} rel={} keys={} {:?}..{:?}..{:?}",
                                                            tr.target_index,
                                                            tr.component,
                                                            tr.axis,
                                                            tr.interp,
                                                            tr.relative,
                                                            tr.keys.len(),
                                                            k0,
                                                            km,
                                                            kl
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    PoolKind::Light => {
                        for f in pool.elements.get(res).iter().flat_map(|e| &e.files) {
                            let Ok(data) = cpk.read(&format!("{dir}{}", f.name)) else {
                                continue;
                            };
                            let ema = EmaFile::parse(&data)?;
                            for mot in ema.motions.iter().flatten() {
                                println!("    {} {}: {} frames", f.name, mot.name, mot.frame_count);
                                for t in &mot.tracks {
                                    let keys = t.keys.iter().map(|k| (k.frame, k.value));
                                    println!(
                                        "      comp={} axis={} interp={} {:?}",
                                        t.component,
                                        t.axis,
                                        t.interp,
                                        keys.collect::<Vec<_>>()
                                    );
                                }
                            }
                        }
                    }
                    PoolKind::Particle => {
                        let emm = pool
                            .material_file
                            .as_ref()
                            .and_then(|m| cpk.read(&format!("{dir}{m}")).ok())
                            .and_then(|b| Emm::parse(&b).ok());
                        let tex_emb = pool
                            .texture_file
                            .as_ref()
                            .and_then(|t| cpk.read(&format!("{dir}{t}")).ok())
                            .and_then(|b| Emb::parse(&b).ok());
                        if let Some(c) = &pool.collection_file {
                            let emb = Emb::parse(&cpk.read(&format!("{dir}{c}"))?)?;
                            if let Some(entry) = emb.entries.get(res) {
                                let emp = EmpFile::parse(&entry.data)?;
                                println!(
                                    "    EMP[{res}] {:?} roots={}",
                                    entry.name,
                                    emp.roots.len()
                                );
                                fn show_emp(
                                    n: &toki_formats::emp::EmpNode,
                                    emm: Option<&Emm>,
                                    tex_emb: Option<&Emb>,
                                    depth: usize,
                                ) {
                                    let pad = "  ".repeat(depth + 3);
                                    let mat_info = if n.material_index >= 0 {
                                        emm.and_then(|e| e.materials.get(n.material_index as usize))
                                            .map(|m| {
                                                let ps: Vec<String> = m
                                                    .params
                                                    .iter()
                                                    .map(|p| format!("{}={}", p.name, p.as_f32()))
                                                    .collect();
                                                format!(
                                                    "{}({} [{}])",
                                                    m.name,
                                                    m.shader,
                                                    ps.join(", ")
                                                )
                                            })
                                            .unwrap_or_else(|| format!("#{}", n.material_index))
                                    } else {
                                        "-".to_owned()
                                    };
                                    let tex_info: Vec<String> = n
                                        .textures
                                        .iter()
                                        .map(|t| {
                                            let stats = tex_emb
                                                .and_then(|te| {
                                                    te.entries.get(t.texture_index as usize)
                                                })
                                                .and_then(|e| {
                                                    toki_formats::dds::decode_dds(&e.data).ok()
                                                })
                                                .map(|img| {
                                                    let m0 = &img.mips[0];
                                                    let w = img.width as usize;
                                                    let h = img.height as usize;
                                                    let px = |x: usize, y: usize| -> [u8; 4] {
                                                        let i =
                                                            (y.min(h - 1) * w + x.min(w - 1)) * 4;
                                                        [m0[i], m0[i + 1], m0[i + 2], m0[i + 3]]
                                                    };
                                                    format!(
                                                        "{w}x{h} tl={:?} mid={:?} bl={:?}",
                                                        px(0, 0),
                                                        px(w / 2, h / 2),
                                                        px(0, h - 1)
                                                    )
                                                })
                                                .unwrap_or_default();
                                            format!(
                                                "{}({:?} f={:#x} a={:?} mx={} my={} {stats})",
                                                t.texture_index,
                                                t.mode,
                                                t.flags,
                                                t.address,
                                                t.mirror_x,
                                                t.mirror_y
                                            )
                                        })
                                        .collect();
                                    println!(
                                        "{pad}node '{}' kind={:#x} nflags={:#x} life={}+{} start={}+{} iv={}+{} max={} amt={}+{} emit={:?} pos={:?}+{:?} rot={:?}+{:?} size=({},{},{})+({},{},{}) col={:?} col2={:?} ring={:?} mat={mat_info} tex={tex_info:?} ch={}",
                                        n.name,
                                        n.kind,
                                        n.node_flags,
                                        n.life,
                                        n.life_random,
                                        n.start,
                                        n.start_random,
                                        n.interval,
                                        n.interval_random,
                                        n.max_nodes,
                                        n.amount,
                                        n.amount_random,
                                        n.emit,
                                        &n.position[..3],
                                        &n.position_range[..3],
                                        &n.rotation[..3],
                                        &n.rotation_range[..3],
                                        n.size_x,
                                        n.size_y,
                                        n.size_z,
                                        n.size_x_range,
                                        n.size_y_range,
                                        n.size_z_range,
                                        n.color,
                                        n.color2,
                                        n.ring.as_ref().map(|r| (r.facing, r.corners.len())),
                                        n.children.len()
                                    );
                                    for tr in &n.animation.tracks {
                                        let pairs: Vec<_> =
                                            tr.keys.iter().zip(&tr.values).collect();
                                        println!(
                                            "{pad}  tr p={} c={} ip={:?} rnd={} {:?}",
                                            tr.parameter,
                                            tr.component,
                                            tr.interpolation,
                                            tr.random_range,
                                            pairs
                                        );
                                    }
                                    for m in &n.modifiers {
                                        println!("{pad}  mod kind={} flags={:#x}", m.kind, m.flags);
                                        for tr in &m.tracks {
                                            let pairs: Vec<_> =
                                                tr.keys.iter().zip(&tr.values).collect();
                                            println!(
                                                "{pad}    mtr p={} c={} ip={:?} {:?}",
                                                tr.parameter, tr.component, tr.interpolation, pairs
                                            );
                                        }
                                    }
                                    for c in &n.children {
                                        show_emp(c, emm, tex_emb, depth + 1);
                                    }
                                }
                                for r in &emp.roots {
                                    show_emp(r, emm.as_ref(), tex_emb.as_ref(), 0);
                                }
                            }
                        }
                    }
                    PoolKind::Trace => {
                        if let Some(c) = &pool.collection_file {
                            let emb = Emb::parse(&cpk.read(&format!("{dir}{c}"))?)?;
                            if let Some(entry) = emb.entries.get(res) {
                                let etr = EtrFile::parse(&entry.data)?;
                                println!(
                                    "    ETR[{res}] {:?} emitters={}",
                                    entry.name,
                                    etr.emitters.len()
                                );
                                for (ei, e) in etr.emitters.iter().enumerate() {
                                    println!(
                                        "      em[{ei}] bone='{}' flags={:#x} start={} dur={} life={} width={} sides={} div={} mat={} tex={:?} pos={:?} rot={:?} c0={:?} c1={:?} tracks={} elems={}",
                                        e.node_name,
                                        e.flags,
                                        e.start,
                                        e.duration,
                                        e.node.life,
                                        e.node.width,
                                        e.node.sides,
                                        e.divisions,
                                        e.material_index,
                                        e.textures
                                            .iter()
                                            .map(|t| t.texture_index)
                                            .collect::<Vec<_>>(),
                                        e.position,
                                        e.rotation,
                                        e.node.colors[0],
                                        e.node.colors[1],
                                        e.node.animation.tracks.len(),
                                        e.node.elements.len()
                                    );
                                    for t in &e.node.animation.tracks {
                                        println!(
                                            "        tr clock={} row={} c={} keys={:?}",
                                            t.clock,
                                            t.row,
                                            t.component(),
                                            t.times.iter().zip(&t.values).collect::<Vec<_>>()
                                        );
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Ok(esk_bytes) = cpk.read("data/chara/GOK/GOK_000.esk")
                && let Ok(esk) = Esk::parse(&esk_bytes)
            {
                println!("  GOK.esk pelvis/chest/head bones:");
                for (i, b) in esk.bones.iter().enumerate() {
                    if b.name.contains("Pelvis")
                        || b.name.contains("Base")
                        || b.name.contains("Chest")
                        || b.name.contains("Head")
                    {
                        let inv = b.inv_bind.map(|m| m.inverse());
                        let (x, y, z, w) = inv.map_or(
                            (
                                glam::Vec3::X,
                                glam::Vec3::Y,
                                glam::Vec3::Z,
                                glam::Vec3::ZERO,
                            ),
                            |m| {
                                (
                                    m.x_axis.truncate(),
                                    m.y_axis.truncate(),
                                    m.z_axis.truncate(),
                                    m.w_axis.truncate(),
                                )
                            },
                        );
                        println!(
                            "    [{i:3}] {:<16} parent={:?} world_pos={:?} X={:?} Y={:?} Z={:?}",
                            b.name,
                            b.parent,
                            w.to_array(),
                            x.to_array(),
                            y.to_array(),
                            z.to_array()
                        );
                    }
                }
            }
        }
        Some(other) => return Err(format!("unknown command: {other}").into()),
    }
    Ok(())
}

/// Lists the hits of all `.bdm` files that put their victim in a disabling
/// state (blinded, electrocuted, asleep...) or give it a lasting status.
fn report_statuses(cpk: &mut CpkReader<BufReader<File>>) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::bdm::BdmFile;

    let paths: Vec<String> = (cpk.toc.entries.iter())
        .map(|e| e.path.clone())
        .filter(|path| path.to_ascii_lowercase().ends_with(".bdm"))
        .collect();
    for path in paths {
        let bdm = match BdmFile::parse(&cpk.read(&path)?) {
            Ok(bdm) => bdm,
            Err(err) => {
                println!("{path}: {err}");
                continue;
            }
        };
        for e in &bdm.entries {
            // Versions that do the same share a line.
            let mut lines: BTreeMap<String, Vec<usize>> = BTreeMap::new();
            for (version, s) in e.sub_entries.iter().enumerate() {
                let state =
                    matches!(s.damage_type, 0x0C..=0x13 | 0x16..=0x18 | 0x1E..=0x20 | 0x22..);
                if !state && s.status == 0 {
                    continue;
                }
                let effects: Vec<String> = (s.hit_effects().iter())
                    .filter(|e| e.effect_id >= 0)
                    .map(|e| format!("{}:{}:{}", e.bank, e.package_id, e.effect_id))
                    .collect();
                let line = format!(
                    "type {:#04x}, status {:#x}, time {}, mash {}, flags {:#x}, effects [{}]",
                    s.damage_type,
                    s.status,
                    s.status_time,
                    s.mash,
                    s.flags,
                    effects.join(", ")
                );
                lines.entry(line).or_default().push(version);
            }
            for (line, versions) in lines {
                println!("{path} {} {versions:?}: {line}", e.id);
            }
        }
    }
    Ok(())
}

/// Prints the entries of a `.bsa` file, or one of them with all its items.
fn print_bsa(
    cpk: &mut CpkReader<BufReader<File>>,
    path: &str,
    wanted: Option<usize>,
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::bsa::{BsaItems, Timed};

    fn show<T: std::fmt::Debug>(items: &[Timed<T>]) {
        for i in items {
            println!(
                "      {:>4}..{:<4} {:?}",
                i.frames.first, i.frames.last, i.item
            );
        }
    }

    let bsa = BsaFile::parse(&cpk.read(path)?)?;
    let used = bsa.entries.iter().flatten().count();
    println!("{path}: {used} entries, ids below {}", bsa.entries.len());
    for (id, entry) in bsa.entries.iter().enumerate() {
        let Some(e) = entry.as_ref().filter(|_| wanted.is_none_or(|w| w == id)) else {
            continue;
        };
        println!(
            "{id:>4} end={} loop={} flags={:#x} next={} (stage {}, hit {}, ground {}) offset={:?}",
            e.end, e.loop_start, e.flags, e.next, e.next_stage, e.next_hit, e.next_ground, e.offset
        );
        if wanted.is_some() {
            e.stage_effects.iter().for_each(|i| println!("    {i:?}"));
            e.stage_sounds.iter().for_each(|i| println!("    {i:?}"));
        }
        for s in &e.sections {
            println!("    type {} x{}", s.type_id(), s.len());
            if wanted.is_none() {
                continue;
            }
            match s {
                BsaItems::Condition(v) => show(v),
                BsaItems::Move(v) => show(v),
                BsaItems::Motion(v) => show(v),
                BsaItems::Hit(v) => show(v),
                BsaItems::Clash(v) => show(v),
                BsaItems::EffectStart(v) => show(v),
                BsaItems::Sound(v) => show(v),
                BsaItems::Screen(v) => show(v),
                BsaItems::Hp(v) => show(v),
                BsaItems::Level(v) => show(v),
                BsaItems::EffectHold(v) => show(v),
                BsaItems::Time(v) => show(v),
                BsaItems::Reflect(v) => show(v),
                BsaItems::Special(v) => show(v),
                BsaItems::Ignored { .. } => {}
            }
        }
    }
    Ok(())
}

/// Parses every `.bsa` file in the archive and reports what does not fit.
fn check_bsa_files(cpk: &mut CpkReader<BufReader<File>>) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::bsa::BsaShape;

    let paths: Vec<String> = (cpk.toc.with_prefix(""))
        .filter(|e| e.path.to_ascii_lowercase().ends_with(".bsa"))
        .map(|e| e.path.clone())
        .collect();
    let (mut entries, mut failed, mut odd) = (0, 0, 0);
    let mut types: BTreeMap<i8, (usize, usize)> = BTreeMap::new();
    for path in &paths {
        let bytes = cpk.read(path)?;
        let (bsa, (twice, unknown)) = match BsaFile::parse(&bytes)
            .and_then(|bsa| Ok((bsa, BsaFile::unexplained_bytes(&bytes)?)))
        {
            Ok(read) => read,
            Err(e) => {
                println!("{path}: {e}");
                failed += 1;
                continue;
            }
        };
        let mut notes = Vec::new();
        if twice + unknown > 0 {
            notes.push(format!("{twice} bytes used twice, {unknown} unknown"));
        }
        for (id, e) in bsa.entries.iter().enumerate() {
            let Some(e) = e else { continue };
            entries += 1;
            let after = [e.next, e.next_stage, e.next_hit, e.next_ground];
            let conditions = e.conditions().iter().map(|c| c.item);
            let starts = conditions.filter(|c| c.flags & 1 == 0 || c.kind == 7);
            for next in after.into_iter().chain(starts.map(|c| c.next)) {
                if usize::try_from(next).is_ok_and(|n| bsa.entry(n).is_none()) {
                    notes.push(format!("entry {id} leads to {next}, which is missing"));
                }
            }
            let volumes = (e.hits().iter().map(|h| h.item.volume))
                .chain(e.clashes().iter().map(|c| c.item.volume))
                .chain(e.specials().iter().map(|s| s.item.volume));
            for v in volumes {
                if let BsaShape::Unknown(kind) = v.shape {
                    notes.push(format!("entry {id} has a volume of kind {kind}"));
                }
            }
            for kind in e.conditions().iter().map(|c| c.item.kind) {
                if !(-1..=11).contains(&kind) {
                    notes.push(format!("entry {id} has a condition of kind {kind}"));
                }
            }
            for mode in e.moves().iter().map(|m| m.item.mode) {
                if mode > 4 {
                    notes.push(format!("entry {id} has a move of mode {mode}"));
                }
            }
            for s in &e.sections {
                let seen = types.entry(s.type_id()).or_default();
                *seen = (seen.0 + 1, seen.1 + s.len());
            }
        }
        odd += usize::from(!notes.is_empty());
        for note in notes {
            println!("{path}: {note}");
        }
    }
    println!(
        "{} files, {entries} entries: {failed} not read, {odd} with something odd",
        paths.len()
    );
    for (type_id, (sections, items)) in types {
        println!("  type {type_id:>2}: {items:>6} items in {sections} sections");
    }
    if failed > 0 {
        return Err(format!("{failed} files not read").into());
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

    let paths = CharaFiles::find(&cpk.read(CHARA_MODEL_PATH)?, code);
    let bcs = Bcs::parse(&cpk.read(&paths.bcs)?)?;
    let def = CharaDef::resolve(&cpk.toc, code, paths, 0, &bcs).ok_or("character not found")?;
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
    let model = chara_model_spec(&cpk.read(CHARA_MODEL_PATH)?, code)?.ok_or("no such character")?;
    let bones = body_of(cpk, code)?.2;
    let esk = Esk::parse(&cpk.read(&def.esk)?)?;
    let scales = (bones.iter())
        .filter_map(|b| Some((esk.find_bone_index(&b.bone)?, b.scale)))
        .collect::<Vec<_>>();
    let rig = Rig::with_scales(&esk, &scales);
    for path in [&def.bac, &def.cmn_bac].into_iter().flatten() {
        let bac = BacFile::parse(&cpk.read(path)?)?;
        let mut kinds: BTreeMap<(u8, u16, u16, u8), usize> = BTreeMap::new();
        let mut missing = Vec::new();
        for e in &bac.entries {
            for item in e.hitboxes() {
                let key = (
                    item.shape_flags,
                    item.bone_index,
                    item.hitbox_flags,
                    item.bdm_bank,
                );
                *kinds.entry(key).or_default() += 1;
                let known = match banks.get(item.bdm_bank as usize) {
                    Some(b) => b
                        .as_ref()
                        .is_some_and(|b| b.find(item.bdm_entry_id as i32).is_some()),
                    // `moves` loads the skills' banks; this check doesn't.
                    None => true,
                };
                if !known {
                    missing.push((e.index, item.bdm_bank, item.bdm_entry_id));
                }
            }
        }
        println!("  {path}: {} hitbox items", kinds.values().sum::<usize>());
        for ((shape, bone, flags, bank), n) in &kinds {
            let found = if rig.slot(*bone).is_some() {
                ""
            } else {
                " (no such bone)"
            };
            println!(
                "    {n:>4} x shape={shape:#04x} bone={bone}{found} flags={flags:#06x} bank={bank}"
            );
        }
        println!("    missing (action, bank, damage id): {missing:?}");
    }

    let mut set = BacSet {
        created: (100..108).contains(&model.id).then_some(model.id),
        ..BacSet::default()
    };
    for (path, slot) in [(&def.bac, slot::CHARA), (&def.cmn_bac, slot::CMN)] {
        if let Some(p) = path {
            set.slots[slot] = Some(BacFile::parse(&cpk.read(p)?)?);
        }
    }
    let [face, forehead] = &mut set.face_anims;
    for (path, anims) in [
        (&def.ean, &mut set.chara_anims),
        (&def.cmn_ean, &mut set.cmn_anims),
        (&def.tail_ean, &mut set.tail_anims),
        (&def.face_eans[0], face),
        (&def.face_eans[1], forehead),
    ] {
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
    let (stats, setting) = battle_stats(cpk, model.id)?;
    let (body, shape, _) = body_of(cpk, code)?;
    println!("  {body:?} {shape:?}");
    for gap in [1.0, 2.0, 4.0] {
        let mut whiffs = Vec::new();
        let mut damage = Vec::new();
        let (mut hits, mut head) = (0, 0);
        for &action in &attacks {
            let mut world = BattleWorld::new_training_arena();
            for (i, f) in world.fighters.iter_mut().enumerate() {
                f.set_bac(std::sync::Arc::clone(&set));
                f.set_stats(&stats, &setting);
                (f.body, f.shape) = (body, shape);
                f.position = glam::Vec3::new(0.0, toki_sim::FIGHTER_HALF_HEIGHT, -gap * i as f32);
                f.facing = if i == 0 {
                    glam::Vec3::NEG_Z
                } else {
                    glam::Vec3::Z
                };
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
            } else {
                let lost = (stats.health - world.fighters[1].health) * toki_sim::HEALTH_SHOWN;
                // The game shows it without a fraction.
                damage.push(format!("{action}: {:.0}", lost.floor()));
            }
        }
        println!(
            "  {gap} m apart: {} of {} attacks hit ({hits} hits, {head} on the head); missed: {whiffs:?}",
            attacks.len() - whiffs.len(),
            attacks.len()
        );
        println!("    damage: {}", damage.join(", "));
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
    let mut kinds = BTreeMap::new();
    for t in &def.collision.triangles {
        *kinds.entry((t.layer, t.material)).or_insert(0) += 1;
    }
    let solid = (def.collision.triangles.iter())
        .filter(|t| toki_formats::collision::layer::is_solid(t.layer))
        .map(|t| (t.vertices, t.layer, t.material));
    let mesh = StageMesh::with_materials(solid);
    println!(
        "{code}: triangles by (layer, material) {kinds:?}, loaded in {:?}",
        start.elapsed()
    );
    for w in &def.collision.warnings {
        println!("  warning: {w}");
    }
    let Some(mesh) = mesh else { return Ok(()) };
    let mesh = mesh.with_ring_out(toki_formats::stage_list::has_ring_out(code));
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

/// The body slot of `b_C_Pelvis`, whose height above the start is printed.
const PELVIS_SLOT: u16 = 4;

const MOVES_USAGE: &str = "usage: moves <CODE> <distance> <script>...
A script is steps like \"10 3:up+boost 20:up 1:jump+light 60\": frames, then what is held.
Held: up, down, left, right (up is toward the target), light, heavy, jump, descend,
boost, guard, super1 to super4, ult1, ult2, evasive, awoken; \"ki\" is the ki blast. \"foe\"
gives the step's buttons to the target, \"both\" to both, \"full\" fills the ki bar of whoever moves first,
\"broken\" breaks their stamina,
\"weak\" and \"dying\" leave a fifth and one point of the health, \"revived\" gets who is out back up,
\"away\" turns the back to the target. A negative distance puts the target\nin the air, 0 leaves it out. TOKI_NO_TURN_AROUND=1 and TOKI_KEEP_STRAFING=1 apply.
The camera looks straight at the target; with TOKI_MOVES_CAMERA=1 the stick goes by the battle
camera instead, whose direction is printed after \"camera\", and the movement's on the screen after
\"way\". TOKI_MOVES_EVERY_TICK=1 prints every tick,
TOKI_MOVES_STOPS=1 the hitstop, armour and hits of both fighters in each,
TOKI_MOVES_FRAMES=1 the frame data of training mode when it changes, and
TOKI_SUPERS=204,1240 gives both fighters these supers, and TOKI_AWOKEN=20 this awoken skill.
TOKI_SUPER_SOUL=10 gives the first one this Super Soul, and prints its starts and each hit.
TOKI_HEALTH=20 starts it with 20% of its health. Codes of races, such as NMC, have the trait of theirs.
TOKI_FOE_SOUL=58 gives the target one.";

/// The stats of a character's first costume, and the settings of a battle.
fn battle_stats(
    cpk: &mut CpkReader<BufReader<File>>,
    chara: i32,
) -> Result<(CharaStats, BattleSetting), Box<dyn std::error::Error>> {
    let specs = cpk.read(CHARA_SPEC_PATH)?;
    let levels = cpk.read(LEVEL_PARAM_PATH)?;
    let stats = chara_stats(&specs, &levels, chara, 0, FIGHTER_LEVEL)?
        .ok_or_else(|| format!("no stats for character {chara}"))?;
    let setting = BattleSetting::parse(&cpk.read(BATTLE_SETTING_PATH)?)?;
    Ok((stats, setting))
}

/// The size of a character's body, how it scales its hitboxes, and its bones of
/// another size than usual. TOKI_BODY is
/// the body of a created character, 0 to 11.
fn body_of(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
) -> Result<(Body, BodyShape, Vec<BoneScale>), Box<dyn std::error::Error>> {
    let models = cpk.read(CHARA_MODEL_PATH)?;
    let model = chara_model_spec(&models, code)?.ok_or("no such character")?;
    let number = std::env::var("TOKI_BODY").map_or(Ok(0), |body| body.parse::<usize>())?;
    let is_created = (100..108).contains(&model.id);
    let shape = BodyShape::find(&cpk.read(BODY_SHAPE_PATH)?, model.id, number as u32)?;
    let bcs = Bcs::parse(&cpk.read(&CharaFiles::find(&models, code).bcs)?)?;
    let body = Body {
        height: bcs.body_height * shape.height,
        radius: bcs.body_radius * shape.radius,
    };
    let bones = bcs.bodies.into_iter().nth(number).filter(|_| is_created);
    Ok((body, shape, bones.unwrap_or_default()))
}

/// Prints what every costume of some characters starts a battle with.
fn report_stats(
    cpk: &mut CpkReader<BufReader<File>>,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let (level, codes) = match args.first().map(|a| a.parse::<u32>()) {
        Some(Ok(level)) => (level, &args[1..]),
        _ => (FIGHTER_LEVEL, args),
    };
    let models = cpk.read(CHARA_MODEL_PATH)?;
    let specs = cpk.read(CHARA_SPEC_PATH)?;
    let levels = cpk.read(LEVEL_PARAM_PATH)?;
    for code in codes {
        let model = chara_model_spec(&models, code)?.ok_or("no such character")?;
        for costume in costumes(&specs, model.id)? {
            let stats = chara_stats(&specs, &levels, model.id, costume, level)?;
            println!("{code} costume {costume}, level {level}: {stats:#?}");
        }
    }
    Ok(())
}

/// The skills of a character's costume, by slot, with `others` in their
/// places ([`SkillOwner::others`]).
fn load_skills(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
    costume: u32,
    others: &OtherSkills,
) -> Result<[Option<SkillAsset>; SLOT_COUNT], Box<dyn std::error::Error>> {
    load_skill_set(cpk, code, costume, 0, others)
}

/// The skills of one of the costume's sets, by slot.
fn load_skill_set(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
    costume: u32,
    preset: i16,
    others: &OtherSkills,
) -> Result<[Option<SkillAsset>; SLOT_COUNT], Box<dyn std::error::Error>> {
    let mut skills = Default::default();
    let list = CustomSkillFile::parse(&cpk.read(CUSTOM_SKILL_PATH)?)?;
    let cms = cpk.read(CHARA_MODEL_PATH)?;
    let bcs = Bcs::parse(&cpk.read(&CharaFiles::find(&cms, code).bcs)?)?;
    let Some(model) = chara_model_spec(&cms, code)? else {
        return Ok(skills);
    };
    let owner = SkillOwner {
        preset,
        others,
        ..SkillOwner::new(model.id, code, costume, &bcs)
    };
    let defs = list.resolve(&cms, &owner, &|p| cpk.toc.find(p).is_some())?;
    for (skill, def) in skills.iter_mut().zip(defs) {
        let Some(def) = def else { continue };
        *skill = Some(load_skill(cpk, &def)?);
    }
    Ok(skills)
}

fn load_skill(
    cpk: &mut CpkReader<BufReader<File>>,
    def: &SkillDef,
) -> Result<SkillAsset, Box<dyn std::error::Error>> {
    let mut files = HashMap::new();
    for p in def.paths() {
        files.insert(p.as_str(), cpk.read(p)?);
    }
    let mut warnings = Vec::new();
    let skill = def.load(&|p| files.get(p).map(Vec::as_slice), &mut warnings);
    for w in warnings {
        println!("{w}");
    }
    Ok(skill)
}

/// What the awoken skill changes about the skills of a character that stays
/// itself.
fn load_form_skills(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
    skills: &[Option<SkillAsset>; SLOT_COUNT],
) -> Result<SkillChanges<SkillAsset>, Box<dyn std::error::Error>> {
    let awoken = skills[AWOKEN_SLOT].as_ref();
    let Some(preset) = awoken.and_then(|s| s.def.spec.transformation?.own_skill_set()) else {
        return Ok(Vec::new());
    };
    let list = CustomSkillFile::parse(&cpk.read(CUSTOM_SKILL_PATH)?)?;
    let cms = cpk.read(CHARA_MODEL_PATH)?;
    let bcs = Bcs::parse(&cpk.read(&CharaFiles::find(&cms, code).bcs)?)?;
    let model = chara_model_spec(&cms, code)?.ok_or("no such character")?;
    let owner = SkillOwner {
        preset,
        ..SkillOwner::new(model.id, code, 0, &bcs)
    };
    let users = skills.each_ref().map(|s| s.as_ref().map(|s| s.def.clone()));
    let form = list.resolve_form(&cms, &owner, &users, &|p| cpk.toc.find(p).is_some())?;
    let mut changes = Vec::new();
    for (slot, def) in skill_changes(&users, form) {
        let skill = def.map(|def| load_skill(cpk, &def)).transpose()?;
        changes.push((slot, skill));
    }
    Ok(changes)
}

/// Which type 0x0f functions and animation flags the actions of these
/// characters use, with the actions that use them: those everyone has, their
/// own, and those of the skills of their first costume.
fn report_functions(
    cpk: &mut CpkReader<BufReader<File>>,
    codes: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::bac::{BacFile, BacTypeItems};

    let mut files = vec![(
        "CMN".to_owned(),
        BacFile::parse(&cpk.read("data/chara/CMN/CMN.bac")?)?,
    )];
    let cms = cpk.read(CHARA_MODEL_PATH)?;
    for code in codes {
        if code.ends_with(".bac") {
            files.push((code.clone(), BacFile::parse(&cpk.read(code)?)?));
            continue;
        }
        let path = CharaFiles::find(&cms, code).bac;
        files.push((code.clone(), BacFile::parse(&cpk.read(&path)?)?));
        for skill in load_skills(cpk, code, 0, &OtherSkills::NONE)?
            .into_iter()
            .flatten()
        {
            let name = format!("{code} {}", skill.display_name());
            files.extend(skill.bac.map(|bac| (name, bac)));
        }
    }
    let mut functions: BTreeMap<u16, Vec<String>> = BTreeMap::new();
    let mut flags: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
    for (name, bac) in &files {
        for e in &bac.entries {
            for t in &e.types {
                match t {
                    BacTypeItems::Function(items) => {
                        for i in items.iter().filter(|i| i.hdr.duration != 0) {
                            let (start, length) = (i.hdr.start_time, i.hdr.duration);
                            functions.entry(i.func_type).or_default().push(format!(
                                "{name} {}: frame {start} for {length}, {:?}",
                                e.index, i.params
                            ));
                        }
                    }
                    BacTypeItems::Animation(items) => {
                        for a in items {
                            for bit in (0..32).filter(|b| a.flags >> b & 1 != 0) {
                                let id = format!("{name} {} (bank {})", e.index, a.ean_type);
                                flags.entry(1 << bit).or_default().insert(id);
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    for (function, uses) in functions {
        println!("function {function:#04x}, {} times", uses.len());
        uses.iter().for_each(|u| println!("  {u}"));
    }
    for (flag, uses) in flags {
        println!("animation flag {flag:#x}, {} actions", uses.len());
        uses.iter().take(12).for_each(|u| println!("  {u}"));
    }
    Ok(())
}

/// Lists the Super Souls, and what the sim leaves out of them.
fn report_souls(
    cpk: &mut CpkReader<BufReader<File>>,
    cpk_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let idb = cpk.read(SUPER_SOUL_PATH)?;
    let texts = std::path::Path::new(cpk_path).with_file_name("data1.cpk");
    let mut texts = CpkReader::open(BufReader::new(File::open(texts)?))?;
    let names = MsgFile::parse(&texts.read("data/msg/proper_noun_talisman_name_en.msg")?)?;
    for number in SuperSoul::numbers(&idb)? {
        let name = |text: u16| Some(names.get(&format!("talisman_{text:03}"))?.to_owned());
        let Some(soul) = SuperSoul::parse(&idb, number, name)? else {
            continue;
        };
        let missing = soul.effects.iter().filter(|e| !supports(e));
        let missing: Vec<_> = missing
            .map(|e| format!("type {} on condition {}", e.kind, e.condition))
            .collect();
        println!("{number:4} {}  {}", soul.name, missing.join(", "));
    }
    Ok(())
}

/// Lists what the game says about each Super Soul and what its effects say, to
/// compare them.
fn report_soul_texts(
    cpk: &mut CpkReader<BufReader<File>>,
    cpk_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let idb = cpk.read(SUPER_SOUL_PATH)?;
    let skills = skill_names(cpk_path)?;
    let texts = std::path::Path::new(cpk_path).with_file_name("data1.cpk");
    let mut texts = CpkReader::open(BufReader::new(File::open(texts)?))?;
    let names = MsgFile::parse(&texts.read("data/msg/proper_noun_talisman_name_en.msg")?)?;
    let infos = MsgFile::parse(&texts.read("data/msg/proper_noun_talisman_info_en.msg")?)?;
    for item in ItemHead::parse_all(&idb)? {
        let name = |text: u16| Some(names.get(&format!("talisman_{text:03}"))?.to_owned());
        let Some(soul) = SuperSoul::parse(&idb, item.id, name)? else {
            continue;
        };
        println!("{} {}", soul.id, soul.name);
        let info = infos.get(&format!("talisman_eff_{:03}", item.info));
        let own = describe(&soul, &|sort, number| {
            skills.of_sort(sort, number).map(str::to_owned)
        });
        for (whose, text) in [("game", info), ("own", own.as_deref())] {
            let lines = text.unwrap_or("none").lines();
            lines.for_each(|line| println!("  {whose:4} {line}"));
        }
    }
    Ok(())
}

/// Lists the awoken skills that transform, and who has them.
fn report_forms(cpk: &mut CpkReader<BufReader<File>>) -> Result<(), Box<dyn std::error::Error>> {
    let list = CustomSkillFile::parse(&cpk.read(CUSTOM_SKILL_PATH)?)?;
    let cms = cpk.read(CHARA_MODEL_PATH)?;
    let all = list.skills.iter().flatten();
    for (skill, form) in all.filter_map(|s| Some((s, s.transformation?))) {
        let mut owners = BTreeSet::new();
        for set in list.sets.iter().filter(|s| s.skills[8] == skill.id) {
            let code = chara_model_code(&cms, set.chara)?.unwrap_or_default();
            owners.insert(format!("{code}:{}:{}", set.costume, set.preset));
        }
        println!(
            "{:5} {:4} kinds {:#x} to {:#x}, power-ups from {}, part sets {:?}, of {owners:?}",
            skill.number,
            skill.code,
            form.first_kind,
            form.first_kind + form.stages.max(1) - 1,
            form.power_up,
            form.all_part_sets().collect::<Vec<_>>(),
        );
    }
    Ok(())
}

/// Lists the skills of a character's costume with their files, or loads those
/// of every costume in the game and reports what fails.
fn report_skills(
    cpk: &mut CpkReader<BufReader<File>>,
    cpk_path: &str,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    let names = skill_names(cpk_path)?;
    if args.first().is_some_and(|a| a == "forms") {
        return report_forms(cpk);
    }
    if let [first, word] = args
        && first == "named"
    {
        let list = CustomSkillFile::parse(&cpk.read(CUSTOM_SKILL_PATH)?)?;
        for (slot, category) in [(0, 0), (4, 1), (6, 2), (8, 5)] {
            for skill in &list.skills[category] {
                let name = names.of_slot(slot, skill).unwrap_or("no name");
                if name.to_lowercase().contains(&word.to_lowercase()) {
                    let kind = ["super", "ultimate", "evasive", "", "", "awoken"][category];
                    println!("{}_{}: {kind} {name:?}", skill.number, skill.code);
                }
            }
        }
        return Ok(());
    }
    if let Some(number) = args.first().and_then(|a| a.parse::<i16>().ok()) {
        let list = CustomSkillFile::parse(&cpk.read(CUSTOM_SKILL_PATH)?)?;
        // Super, ultimate, evasive and awoken.
        for (slot, category) in [(0, 0), (4, 1), (6, 2), (8, 5)] {
            for skill in list.skills[category].iter().filter(|s| s.number == number) {
                let name = names.of_slot(slot, skill).unwrap_or("no name");
                println!("{number}_{} (id {}): {name:?}", skill.code, skill.id);
            }
        }
        return Ok(());
    }
    if let Some(code) = args.first() {
        let costume = args.get(1).map_or(Ok(0), |s| s.parse())?;
        let slots = [
            "super 1", "super 2", "super 3", "super 4", "ult 1", "ult 2", "evasive", "ki blast",
            "awoken",
        ];
        for (slot, skill) in slots
            .iter()
            .zip(load_skills(cpk, code, costume, &OtherSkills::NONE)?)
        {
            let Some(skill) = skill else {
                println!("{slot:9} none");
                continue;
            };
            println!(
                "{slot:9} {} ({:?}), kind {}, flags {:#x}",
                skill.def.name,
                names.get(&skill.def).unwrap_or("no name"),
                skill.def.spec.kind,
                skill.def.spec.flags
            );
            for path in skill.def.paths() {
                println!("          {path}");
            }
        }
        return Ok(());
    }

    let list = CustomSkillFile::parse(&cpk.read(CUSTOM_SKILL_PATH)?)?;
    let cms = cpk.read(CHARA_MODEL_PATH)?;
    let (mut costumes, mut loaded, mut unnamed) = (0, 0, BTreeSet::new());
    let mut signs = BTreeSet::new();
    let mut seen = BTreeSet::new();
    for set in &list.sets {
        let Some(code) = chara_model_code(&cms, set.chara)? else {
            continue;
        };
        if !seen.insert((set.chara, set.costume))
            || cpk.toc.find(&CharaFiles::find(&cms, &code).bcs).is_none()
        {
            continue;
        }
        let costume = u32::try_from(set.costume).unwrap_or(0);
        costumes += 1;
        for skill in load_skills(cpk, &code, costume, &OtherSkills::NONE)?
            .into_iter()
            .flatten()
        {
            loaded += 1;
            match names.get(&skill.def) {
                Some(name) => signs.extend(name.chars().filter(|c| !c.is_ascii_alphanumeric())),
                None => _ = unnamed.insert(skill.def.name),
            }
        }
    }
    println!("{costumes} costumes, {loaded} skills loaded");
    println!("without a name: {unnamed:?}");
    println!("signs in names: {signs:?}");
    Ok(())
}

/// The names of the skills, none without the archive that has them.
fn skill_names(cpk_path: &str) -> Result<SkillNames, Box<dyn std::error::Error>> {
    // The game's texts are in another archive.
    let texts = std::path::Path::new(cpk_path).with_file_name("data1.cpk");
    let Ok(file) = File::open(&texts) else {
        return Ok(SkillNames::default());
    };
    let mut cpk = CpkReader::open(BufReader::new(file))?;
    let mut files = [const { None }; 5];
    for (file, path) in files.iter_mut().zip(SkillNames::PATHS) {
        *file = Some(MsgFile::parse(&cpk.read(path)?)?);
    }
    Ok(SkillNames::new(files))
}

/// What a skill did in [`report_holds`], in ticks from its start.
#[derive(Default)]
struct Played {
    ticks: u64,
    /// When its last shot was gone, 0 without any.
    shots_until: u64,
    last_hit: u64,
    hits: u32,
    damage: f32,
    ki: f32,
}

impl std::fmt::Display for Played {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:4} ticks, shots to {:4}, {:3} hits to {:4}, damage {:6.0}, ki {:4.0}",
            self.ticks, self.shots_until, self.hits, self.last_hit, self.damage, self.ki
        )
    }
}

/// Has Goku use every super and ultimate that goes on while its button is
/// held, once with a tap and once held for 10 seconds. The target neither dies
/// nor fights back.
fn report_holds(
    cpk: &mut CpkReader<BufReader<File>>,
    cpk_path: &str,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::{bac::BacTypeItems, bcm::BcmFile};
    use toki_sim::{BattleWorld, FlickAssist, PadLayout, script};

    const USER: &str = "GOK";
    let word = args.first().map_or("", String::as_str).to_lowercase();
    let distance: f32 = args.get(1).map_or(Ok(5.0), |d| d.parse())?;
    let names = skill_names(cpk_path)?;
    let list = CustomSkillFile::parse(&cpk.read(CUSTOM_SKILL_PATH)?)?;
    let cms = cpk.read(CHARA_MODEL_PATH)?;
    let commands = cpk.read(&CharaFiles::find(&cms, USER).bcm)?;
    let (_, base_bac) = load_moves(cpk, USER, Default::default(), &SkillChanges::new())?;
    let model = chara_model_spec(&cms, USER)?.ok_or("no such character")?;
    let (stats, setting) = battle_stats(cpk, model.id)?;
    for (slot, category, button) in [(0, 0, "super1"), (4, 1, "ult1")] {
        for spec in &list.skills[category] {
            let name = names.of_slot(slot, spec).unwrap_or("no name");
            if !name.to_lowercase().contains(&word) {
                continue;
            }
            let mut ids = [-1; SLOT_COUNT];
            ids[slot] = spec.id;
            let others = OtherSkills {
                ids: Some(ids),
                ..OtherSkills::NONE
            };
            let mut skills = load_skills(cpk, USER, 0, &others)?;
            let Some(skill) = skills[slot].take() else {
                continue;
            };
            let holds = skill.bac.iter().flat_map(|b| &b.entries).any(|e| {
                e.types.iter().any(|t| match t {
                    BacTypeItems::Function(v) => v
                        .iter()
                        .any(|i| matches!(i.func_type, 0 | 0x22) && i.hdr.duration != 0),
                    _ => false,
                })
            });
            if !holds {
                continue;
            }
            let mut bac = (*base_bac).clone();
            let rig = bac.rig.clone();
            bac.set_skill(slot, &skill, rig.as_ref());
            let mut bcm = BcmSet::with_base(BcmFile::parse(&commands)?);
            bcm.skills[slot] = skill.bcm;
            let (bcm, bac) = (Arc::new(bcm), Arc::new(bac));
            let play = |held: u32| {
                let mut world = BattleWorld::new_training_arena();
                world.init_positions(false, |_| None);
                world.arena_radius = 1000.0;
                for (f, z) in world.fighters.iter_mut().zip([0.0, distance]) {
                    f.set_bcm(Arc::clone(&bcm));
                    f.set_bac(Arc::clone(&bac));
                    f.set_controls(Arc::new(PadLayout::passthrough()), FlickAssist::Original);
                    f.set_stats(&stats, &setting);
                    f.position = glam::Vec3::new(0.0, f.position.y, z);
                    f.facing = if z == 0.0 {
                        glam::Vec3::Z
                    } else {
                        glam::Vec3::NEG_Z
                    };
                }
                let steps = format!("10:full {held}:{button} {}", 1500 - held);
                let (mut played, mut started) = (Played::default(), None);
                for step in script::parse(&steps).expect("a script") {
                    step.begin(&mut world);
                    for _ in 0..step.frames {
                        let input = step.input(&world);
                        step.tick(&mut world, input);
                        let f = &world.fighters[0];
                        if started.is_none() && f.is_in_skill() {
                            started = Some(world.tick);
                        }
                        let Some(start) = started else { continue };
                        let now = world.tick - start;
                        // Held on, some skills start again.
                        if !f.is_in_skill() && played.ticks == 0 {
                            played.ticks = now;
                            played.ki = f.max_ki - f.ki;
                        }
                        if played.ticks == 0 || now < played.ticks + 60 {
                            if world.shots.iter().any(|s| s.owner == 0) {
                                played.shots_until = now;
                            }
                            for hit in world.resolved_hits.iter().filter(|h| h.attacker == 0) {
                                played.hits += 1;
                                played.last_hit = now;
                                played.damage += hit.damage * toki_sim::HEALTH_SHOWN;
                            }
                        }
                        let foe = &mut world.fighters[1];
                        foe.health = foe.max_health;
                    }
                }
                played
            };
            let (tap, held) = (play(8), play(600));
            println!(
                "{}_{} {name:?} ({})",
                spec.number, spec.code, skill.def.name
            );
            println!("  tap  {tap}\n  held {held}");
        }
    }
    Ok(())
}

/// The effects that a skill's files name, by bank and package.
fn skill_effects(skill: &SkillAsset) -> BTreeMap<(i32, i32), BTreeSet<i32>> {
    use toki_formats::bac::BacTypeItems;

    let mut found = BTreeMap::<_, BTreeSet<_>>::new();
    let mut add = |bank: i32, package: i32, effect: i32| {
        found.entry((bank, package)).or_default().insert(effect);
    };
    for items in (skill.bac.iter().flat_map(|b| &b.entries)).flat_map(|e| &e.types) {
        if let BacTypeItems::Effect(items) = items {
            for i in items {
                add(i32::from(i.bank), i.skill_id, i.effect_id);
            }
        }
    }
    for entry in (skill.bsa.iter().flat_map(|b| &b.entries)).flatten() {
        for i in entry.effect_starts() {
            let i = &i.item;
            add(i.bank.into(), i.package_id.into(), i.effect_id.into());
        }
        for i in &entry.stage_effects {
            add(i.bank.into(), i.package_id.into(), i.effect_id.into());
        }
    }
    for bdm in [&skill.bdm, &skill.shot_bdm].into_iter().flatten() {
        for data in bdm.entries.iter().flat_map(|e| &e.sub_entries) {
            for e in data.hit_effects().iter().filter(|e| e.effect_id >= 0) {
                add(e.bank, e.package_id.into(), e.effect_id.into());
            }
        }
    }
    found
}

/// Lists the shots that a costume's skills start, or checks those of every
/// costume in the game: whose `.bsa` file they name and whether that has the
/// entry.
fn report_shots(
    cpk: &mut CpkReader<BufReader<File>>,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::bac::{BacProjectile, BacTypeItems};
    use toki_sim::ShotBank;

    if args.first().is_some_and(|a| a == "forms") {
        return report_forms(cpk);
    }
    if let Some(code) = args.first() {
        let costume = args.get(1).map_or(Ok(0), |s| s.parse())?;
        for skill in load_skills(cpk, code, costume, &OtherSkills::NONE)?
            .into_iter()
            .flatten()
        {
            println!(
                "{} id {}, shots {:?}, damage {:?}, effects {:?}",
                skill.def.name,
                skill.def.spec.id,
                skill.def.bsa,
                skill.def.shot_bdm,
                skill.def.eepk
            );
            for ((bank, package), effects) in skill_effects(&skill) {
                println!("  effects of bank {bank} package {package}: {effects:?}");
            }
            for entry in skill.bac.iter().flat_map(|bac| &bac.entries) {
                for items in &entry.types {
                    if let BacTypeItems::Projectile(_) = items {
                        println!("  entry {}", entry.index);
                        print_bac_items(items);
                    }
                }
            }
        }
        return Ok(());
    }

    let list = CustomSkillFile::parse(&cpk.read(CUSTOM_SKILL_PATH)?)?;
    let cms = cpk.read(CHARA_MODEL_PATH)?;
    let common = ShotBank {
        category: BacProjectile::COMMON,
        number: 0,
        skill_id: -1,
        bsa: BsaFile::parse(&cpk.read(CMN_BSA_PATH)?)?,
        bdm: None,
    };
    let mut seen = BTreeSet::new();
    let (mut shots, mut odd) = (0, 0);
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for set in &list.sets {
        let Some(code) = chara_model_code(&cms, set.chara)? else {
            continue;
        };
        if cpk.toc.find(&CharaFiles::find(&cms, &code).bcs).is_none() {
            continue;
        }
        let costume = u32::try_from(set.costume).unwrap_or(0);
        for skill in load_skills(cpk, &code, costume, &OtherSkills::NONE)?
            .into_iter()
            .flatten()
        {
            if !seen.insert(skill.def.name.clone()) {
                continue;
            }
            let own = ShotBank {
                category: BacProjectile::category_of(skill.def.kind_index),
                number: i32::from(skill.def.spec.number),
                skill_id: i32::from(skill.def.spec.id),
                bsa: skill.bsa.clone().unwrap_or_default(),
                bdm: None,
            };
            for entry in skill.bac.iter().flat_map(|bac| &bac.entries) {
                for items in &entry.types {
                    let BacTypeItems::Projectile(items) = items else {
                        continue;
                    };
                    for i in items {
                        shots += 1;
                        let bank = [&own, &common].into_iter().find(|b| b.has(i));
                        let key = format!(
                            "category {} {}, place {}, way {}, flags {:#x}",
                            i.category,
                            if bank.is_some() {
                                "found"
                            } else {
                                "other skill"
                            },
                            i.position_mode,
                            i.direction_mode,
                            i.flags
                        );
                        *kinds.entry(key).or_default() += 1;
                        let has = usize::try_from(i.bsa_entry)
                            .is_ok_and(|id| bank.is_some_and(|b| b.bsa.entry(id).is_some()));
                        if !has {
                            odd += 1;
                            println!(
                                "{} action {}: category {} skill {} entry {}",
                                skill.def.name, entry.index, i.category, i.skill_id, i.bsa_entry
                            );
                        }
                    }
                }
            }
        }
    }
    println!(
        "{shots} shots in {} skills, {odd} neither in the skill's file nor in the common one",
        seen.len()
    );
    for (kind, count) in kinds {
        println!("{count:5} {kind}");
    }
    Ok(())
}

/// What [`load_fighter`] finds: commands, moves, and the characters that the
/// awoken skill turns it into.
type LoadedFighter = (Arc<BcmSet>, Arc<BacSet>, Arc<Vec<(i16, FormChara)>>);

/// A character's commands and moves.
fn load_fighter(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
) -> Result<LoadedFighter, Box<dyn std::error::Error>> {
    let [supers, ultimates, awoken] = ["TOKI_SUPERS", "TOKI_ULTIMATES", "TOKI_AWOKEN"]
        .map(|name| std::env::var(name).unwrap_or_default());
    let others = OtherSkills::parse(&supers, &ultimates, &awoken)?;
    let user = code;
    let skills = load_skills(cpk, user, 0, &others)?;
    let form = skills[AWOKEN_SLOT]
        .as_ref()
        .and_then(|s| s.def.spec.transformation);
    let changes = load_form_skills(cpk, code, &skills)?;
    let (bcm, bac) = load_moves(cpk, code, skills, &changes)?;
    let mut form_charas = Vec::new();
    for (stage, form) in form.iter().flat_map(|t| t.charas()) {
        let cms = cpk.read(CHARA_MODEL_PATH)?;
        let code = chara_model_code(&cms, form.chara)?.ok_or("no such character")?;
        let model = chara_model_spec(&cms, &code)?.ok_or("no such character")?;
        // Without a skill set it keeps the skills of the user.
        let skills = match form.skill_set {
            Some(FormSkillSet::Other(set)) => {
                load_skill_set(cpk, &code, form.part_set, set, &OtherSkills::NONE)?
            }
            Some(FormSkillSet::User(set)) => load_skill_set(cpk, user, 0, set, &OtherSkills::NONE)?,
            None => load_skills(cpk, user, 0, &others)?,
        };
        let (bcm, bac) = load_moves(cpk, &code, skills, &SkillChanges::new())?;
        let bcs = Bcs::parse(&cpk.read(&CharaFiles::find(&cms, &code).bcs)?)?;
        let levels = cpk.read(LEVEL_PARAM_PATH)?;
        let stats = match battle_stats(cpk, model.id) {
            Ok((stats, _)) => stats,
            Err(_) => unlisted_stats(&levels, FIGHTER_LEVEL)?,
        };
        let shape = BodyShape::find(&cpk.read(BODY_SHAPE_PATH)?, model.id, 0)?;
        let chara = FormChara {
            bcm,
            bac,
            stats: Some(stats),
            body: Body {
                height: bcs.body_height * shape.height,
                radius: bcs.body_radius * shape.radius,
            },
            shape,
            view_height: bcs.view_height,
            center_height: bcs.center_height,
            reach: bcs.reach,
            size_class: model.size,
            build: model.build,
            camera: None,
        };
        form_charas.push((stage, chara));
    }
    Ok((bcm, bac, Arc::new(form_charas)))
}

/// The commands and moves of a character with these skills.
fn load_moves(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
    skills: [Option<SkillAsset>; SLOT_COUNT],
    changes: &SkillChanges<SkillAsset>,
) -> Result<(Arc<BcmSet>, Arc<BacSet>), Box<dyn std::error::Error>> {
    use toki_formats::{bac::BacFile, bcm::BcmFile, bdm::BdmFile, ean::Ean, esk::Esk};
    use toki_sim::Rig;
    use toki_sim::mob_action::{AnimBank, slot};

    let files = CharaFiles::find(&cpk.read(CHARA_MODEL_PATH)?, code);
    let bcm = BcmFile::parse(&cpk.read(&files.bcm)?)?;
    let mut bac = BacSet::with_chara(BacFile::parse(&cpk.read(&files.bac)?)?);
    bac.slots[slot::CMN] = Some(BacFile::parse(&cpk.read("data/chara/CMN/CMN.bac")?)?);
    let rig = Rig::from_esk(&Esk::parse(&cpk.read(&files.esk)?)?);
    bac.cmn_anims = Some(AnimBank::from_ean(
        &Ean::parse(&cpk.read("data/chara/CMN/CMN.ean")?)?,
        Some(&rig),
    ));
    bac.chara_anims = Some(AnimBank::from_ean(
        &Ean::parse(&cpk.read(&files.ean)?)?,
        Some(&rig),
    ));
    // Without these and the rig nothing hits.
    let mut bdm = |path: &str| -> Result<_, Box<dyn std::error::Error>> {
        Ok(match cpk.toc.find(path) {
            Some(_) => Some(BdmFile::parse(&cpk.read(path)?)?),
            None => None,
        })
    };
    bac.chara_bdm = bdm(&files.bdm)?;
    bac.cmn_bdm = bdm("data/chara/CMN/CMN.bdm")?;
    let shot_bdm = bdm(CMN_SHOT_BDM_PATH)?;
    bac.set_common_shots(BsaFile::parse(&cpk.read(CMN_BSA_PATH)?)?, shot_bdm);
    let mut bcm = BcmSet::with_base(bcm);
    // The awoken skill is the last.
    let mut forms = (None, None);
    for (slot, skill) in skills.into_iter().enumerate() {
        if let Some(skill) = skill {
            bac.set_skill(slot, &skill, Some(&rig));
            bcm.skills[slot] = skill.bcm;
            forms = (skill.form_bcm, skill.form_bac);
        }
    }
    let [list, items] = toki_formats::power_up::PATHS;
    let power_ups = PowerUps::parse(&cpk.read(list)?, &cpk.read(items)?)?;
    bac.power_ups = Some(Arc::new(power_ups));
    bac.rig = Some(rig);
    if let Some(commands) = forms.0 {
        bcm.set_form_commands(commands);
    }
    if let Some(actions) = forms.1 {
        bac.set_form_actions(actions, None);
    }
    bcm.set_form_skills(changes);
    let rig = bac.rig.clone();
    bac.set_form_skills(changes, rig.as_ref());
    Ok((Arc::new(bcm), Arc::new(bac)))
}

const FIGHT_USAGE: &str =
    "usage: fight <CODE> <CODE> [seconds] [seed] [mode or -section] [mode or -section] [stage]
  Two computer players, on flat ground without a stage. The first may be - for one that stands still.";

/// Has the AI of two characters fight, and prints every order and state.
fn report_fight(
    cpk: &mut CpkReader<BufReader<File>>,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::ai::{
        AI_SETTING_PATH, AI_TABLE_PATH, AiModes, AiRules, AiSettings, COMMON_RULES_PATH,
    };
    use toki_sim::ai::festival_mode;
    use toki_sim::{AiChoice, AiData, BattleWorld, HEALTH_SHOWN, PlayerInput, Simulation};

    let [one, two, rest @ ..] = args else {
        return Err(FIGHT_USAGE.into());
    };
    let number = |i: usize, or: i32| rest.get(i).map_or(Ok(or), |v| v.parse::<i32>());
    let (seconds, seed) = (number(0, 60)?, number(1, 1)?);
    let common = Arc::new(AiRules::parse(&cpk.read(COMMON_RULES_PATH)?)?);
    let modes = Arc::new(AiModes::parse(&cpk.read(AI_TABLE_PATH)?)?);
    let settings = Arc::new(AiSettings::parse(&cpk.read(AI_SETTING_PATH)?)?);
    let models = cpk.read(CHARA_MODEL_PATH)?;

    let mut world = BattleWorld::new_training_arena();
    match rest.get(4) {
        Some(stage) => enter_stage(cpk, &mut world, stage)?,
        None => world.init_positions(false, |_| None),
    }
    world.reseed(seed as u32);
    for (i, code) in [one, two].into_iter().enumerate() {
        let is_idle = code == "-";
        let code = if is_idle { "GOK" } else { code };
        let (bcm, bac, form_charas) = load_fighter(cpk, code)?;
        let model = chara_model_spec(&models, code)?.ok_or("no such character")?;
        let (stats, setting) = battle_stats(cpk, model.id)?;
        let own = AiRules::parse(&cpk.read(&CharaFiles::find(&models, code).bai)?)?;
        let f = &mut world.fighters[i];
        f.set_bcm(bcm);
        f.set_bac(bac);
        f.form_charas = form_charas;
        f.set_stats(&stats, &setting);
        f.ai_data = Some(Arc::new(AiData {
            own,
            common: common.clone(),
            modes: modes.clone(),
            settings: settings.clone(),
            festival: festival_mode(code),
        }));
        let choice = match number(2 + i, 0)? {
            section @ ..0 => AiChoice::Section(-section),
            mode => AiChoice::Mode(mode),
        };
        world.set_ai(i, (!is_idle).then_some(choice));
    }

    let mut last = [None::<(i32, _, _)>; 2];
    let mut orders = BTreeMap::<_, [u32; 2]>::new();
    let mut states = BTreeMap::<_, [u32; 2]>::new();
    let mut hits = [0; 2];
    let mut routes = [0; 2];
    let mut has_route = [false; 2];
    let mut slowest = std::time::Duration::ZERO;
    for _ in 0..seconds * 60 {
        let tick = std::time::Instant::now();
        world.advance(&[PlayerInput::default(); 2]);
        slowest = slowest.max(tick.elapsed());
        for (i, f) in world.fighters.iter().enumerate() {
            let now = f.ai.as_ref().is_some_and(|ai| ai.has_route());
            routes[i] += u32::from(now);
            if now != has_route[i] {
                has_route[i] = now;
                let what = if now {
                    "goes around something"
                } else {
                    "goes straight"
                };
                println!(
                    "{:5} {i} {} at {:.1} {what}",
                    world.tick, f.name, f.position
                );
            }
        }
        for hit in &world.resolved_hits {
            hits[1 - hit.victim] += 1;
        }
        let distance = (world.fighters[1].position - world.fighters[0].position).length();
        for (i, f) in world.fighters.iter().enumerate() {
            let order = f.ai.as_ref().map_or(0, |ai| ai.order());
            let now = (order, f.state.id, f.mob_action.action_id());
            states.entry(f.state.id.name()).or_default()[i] += 1;
            if last[i].is_none_or(|(o, ..)| o != order) {
                orders.entry(order).or_default()[i] += 1;
            }
            if last[i] != Some(now) {
                last[i] = Some(now);
                println!(
                    "{:5} {i} {code} mode {} order {order:3} {:14} action {:5} at {distance:5.1} m, \
                     {:4.1} up, hp {:.0} ki {:.0} stamina {:.0}",
                    world.tick,
                    f.ai.as_ref().map_or(-1, |ai| ai.mode()),
                    f.state.id.name(),
                    now.2,
                    f.altitude(),
                    f.health * HEALTH_SHOWN,
                    f.ki,
                    f.stamina,
                    code = [one, two][i],
                );
            }
        }
        if world.fighters.iter().any(|f| f.stats.ko) {
            println!("{:5} KO", world.tick);
            break;
        }
    }
    println!("hits landed: {hits:?}");
    println!("ticks on a way around something: {routes:?}, slowest tick {slowest:.1?}");
    println!("times an order began: {orders:?}");
    println!("ticks in a state: {states:?}");
    Ok(())
}

/// Puts a battle on a stage as the app does.
fn enter_stage(
    cpk: &mut CpkReader<BufReader<File>>,
    world: &mut toki_sim::BattleWorld,
    code: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::collision::layer;
    use toki_formats::fmp::Fmp;
    use toki_formats::nav::{NavMesh, nav_path};
    use toki_formats::stage::{StageDef, eve_map_path, map_path};
    use toki_sim::{SpawnTransform, StageMesh, Terrain};

    let mut def = StageDef::from_fmp(code, &Fmp::parse(&cpk.read(&map_path(code))?)?);
    if let Ok(eve) = cpk.read(&eve_map_path(code)) {
        def.add_markers_from_fmp(&Fmp::parse(&eve)?);
    }
    let solid = (def.collision.triangles.iter())
        .filter(|t| layer::is_solid(t.layer))
        .map(|t| (t.vertices, t.layer, t.material));
    let mesh = StageMesh::with_materials(solid).ok_or("the stage has no collision data")?;
    let mesh = mesh.with_ring_out(toki_formats::stage_list::has_ring_out(code));
    world.apply_stage(Terrain::Mesh(mesh), 1000.0, 1000.0, |name| {
        def.markers.get(name).map(|m| SpawnTransform {
            position: m.position.into(),
            forward: m.forward.into(),
        })
    });
    if let Ok(nav) = cpk.read(&nav_path(code)) {
        let nav = NavMesh::parse(&nav)?;
        println!("{code}: {} triangles to walk on", nav.polygons().len());
        world.nav_mesh = Some(Arc::new(nav));
    }
    Ok(())
}

/// The skills of `f` that others have raised, with their levels.
fn skill_levels_of(f: &toki_sim::Fighter) -> Vec<(String, i32)> {
    let skills = f.mob_action.bac().skill_info.iter().flatten();
    let levels = skills.map(|s| (s.name.clone(), f.skill_levels.of(s)));
    levels.filter(|&(_, level)| level > 0).collect()
}

/// Plays a button script with a character's own files on flat ground, and
/// prints every action the fighter goes through: when, where and how fast.
fn report_moves(
    cpk: &mut CpkReader<BufReader<File>>,
    code: &str,
    distance: f32,
    script: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use glam::Vec3;
    use toki_formats::camera::{CAMERA_PATH, CameraTable, camera_ids};
    use toki_formats::camera_scene::{CAMERA_SCENE_PATH, CameraScenes};
    use toki_sim::{
        BattleWorld, CameraOptions, CameraParams, CameraStage, CameraStick, CameraSystem,
        FlickAssist, Homebrew, PadLayout, script,
    };

    let (bcm, bac, form_charas) = load_fighter(cpk, code)?;
    let mut world = BattleWorld::new_training_arena();
    world.init_positions(false, |_| None);
    world.arena_radius = 1000.0;
    if distance == 0.0 {
        for f in &mut world.fighters {
            // The second one would lock on again by itself.
            (f.lock_on, f.is_played) = (None, true);
        }
    }
    for f in &mut world.fighters {
        f.set_bcm(Arc::clone(&bcm));
        f.set_bac(Arc::clone(&bac));
        f.form_charas = Arc::clone(&form_charas);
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

    let model = chara_model_spec(&cpk.read(CHARA_MODEL_PATH)?, code)?.ok_or("no such character")?;
    let spec = cpk.read(CHARA_SPEC_PATH)?;
    let (stats, setting) = battle_stats(cpk, model.id)?;
    let files = CharaFiles::find(&cpk.read(CHARA_MODEL_PATH)?, code);
    let bcs = Bcs::parse(&cpk.read(&files.bcs)?)?;
    let (body, shape, _) = body_of(cpk, code)?;
    for f in &mut world.fighters {
        f.set_stats(&stats, &setting);
        f.build = model.build;
        f.kin = Some((bcs.race, bcs.gender));
        (f.body, f.shape) = (body, shape);
    }

    // The options the app reads from the environment work here too.
    let homebrew = Homebrew::from_env(|name| std::env::var(name).ok());
    world.fighters[0].homebrew = homebrew;
    let mut soul = |number| {
        let soul = SuperSoul::parse(&cpk.read(SUPER_SOUL_PATH)?, number, |_| None)?;
        Ok::<_, Box<dyn std::error::Error>>(soul.ok_or("no such Super Soul")?)
    };
    // The codes of the races stand for created characters.
    let race = Race::ALL.into_iter().find(|race| race.code() == code);
    let race = race.map(|race| soul(race.trait_item())).transpose()?;
    for (i, name) in ["TOKI_SUPER_SOUL", "TOKI_FOE_SOUL"].into_iter().enumerate() {
        let own = match std::env::var(name) {
            Ok(number) => Some(Arc::new(soul(number.parse()?)?)),
            Err(_) => None,
        };
        world.fighters[i].set_souls(own, race.as_ref());
    }
    if let Ok(percent) = std::env::var("TOKI_HEALTH") {
        let f = &mut world.fighters[0];
        f.health = f.max_health * percent.parse::<f32>()? / 100.0;
    }
    println!("{code}, target {distance} m ahead: {script}");
    let start = world.fighters[0].position;
    let mut last = None;
    let mut souls_started = 0;
    let mut foe_stats = foe_stats_of(&world);
    let mut levels = skill_levels_of(&world.fighters[0]);
    let every_tick = std::env::var_os("TOKI_MOVES_EVERY_TICK").is_some();
    let mut camera = None;
    if std::env::var_os("TOKI_MOVES_CAMERA").is_some() {
        let ids = camera_ids(&spec, model.id, 0)?.ok_or("no camera values")?;
        let table = CameraTable::parse(&cpk.read(CAMERA_PATH)?)?;
        let params = CameraParams::from_table(&table, ids).ok_or("no camera values")?;
        for f in &mut world.fighters {
            f.size_class = model.size;
        }
        let mut c = CameraSystem::new(CameraOptions::default());
        c.set_stage(params, Arc::new(CameraStage::default()));
        let scenes = CameraScenes::parse(&cpk.read(CAMERA_SCENE_PATH)?)?;
        c.set_scenes(Arc::new(scenes));
        c.reset(&world);
        camera = Some(c);
    }
    let shows_frames = std::env::var_os("TOKI_MOVES_FRAMES").is_some();
    let mut frame_data = FrameData::default();
    let steps = script::parse(script).map_err(|word| format!("{word}?\n{MOVES_USAGE}"))?;
    for step in steps {
        step.begin(&mut world);
        for _ in 0..step.frames {
            let mut yaw = 0.0;
            let mut input = step.input(&world);
            if let Some(camera) = &camera {
                let pose = camera.pose();
                let d = pose.interest - pose.position;
                yaw = d.x.atan2(d.z);
                input.camera_yaw = script::yaw_units(yaw);
            }
            let from = world.fighters[0].position;
            step.tick(&mut world, input);
            if shows_frames {
                let before = (frame_data.frames, frame_data.advantage);
                frame_data.note_tick(&world, 0, Some(1));
                if (frame_data.frames, frame_data.advantage) != before {
                    println!(
                        "  {:4} {:?}, advantage {:?}",
                        world.tick, frame_data.frames, frame_data.advantage
                    );
                }
            }
            let mut way = String::new();
            if let Some(camera) = &mut camera {
                let d = world.fighters[0].position - from;
                camera.update(&world, &CameraStick::default());
                if d.x != 0.0 || d.z != 0.0 {
                    let turn = (d.x.atan2(d.z) - yaw).sin_cos();
                    way = format!(
                        " camera {:.1} way {:.0}",
                        yaw.to_degrees(),
                        turn.0.atan2(turn.1).to_degrees()
                    );
                }
            }
            if std::env::var_os("TOKI_MOVES_STOPS").is_some() {
                for (i, f) in world.fighters.iter().enumerate() {
                    println!(
                        "  {:4} [{i}] act {} frame {:.2} stop {} rate {} armour {:?} state {:?} \
                         hits {} acts {}",
                        world.tick,
                        f.mob_action.action_id(),
                        f.mob_action.frame() as f32 / 65536.0,
                        f.damage.hitstop_frames,
                        f.damage.speed(),
                        f.armor(),
                        f.state.id,
                        f.has_hitbox_out(),
                        f.can_act(),
                    );
                }
                for h in &world.resolved_hits {
                    println!("  {:4} {h:?}", world.tick);
                }
            }
            print_shots(&world, start);
            print_soul(&world, &mut souls_started);
            let now = skill_levels_of(&world.fighters[0]);
            if now != levels {
                println!("  {:4} skill levels {now:?}", world.tick);
                levels = now;
            }
            let stats = foe_stats_of(&world);
            if std::mem::replace(&mut foe_stats, stats) != stats {
                let [melee, defence, speed, recovery] = stats;
                println!(
                    "  {:4} the target's melee attacks {melee:.3}, defence {defence:.3}, \
                     speed {speed:.3}, stamina recovery {recovery:.3}",
                    world.tick
                );
            }
            let f = &world.fighters[0];
            let foe = world.fighters[1].state.id;
            // What the skill palette of the HUD shows as usable.
            let usable = std::array::from_fn::<_, 9, _>(|slot| {
                if f.is_in_skill() {
                    slot == 8 && f.can_follow_with_awoken()
                } else {
                    f.can_use_skill(slot)
                }
            });
            let action = f.mob_action.action_id();
            let buff = f.buffs().map(|b| b.id());
            let form = f.form().map(|form| form.kind());
            let foe_statuses = lasting_statuses(&world.fighters[1]);
            let foe_awoken = world.fighters[1].can_use_skill(toki_formats::skill::AWOKEN_SLOT);
            let foe_lock = match &world.fighters[1] {
                f if f.is_taunted() => ", has to target the first",
                f if f.lock_on.is_some() => "",
                _ => ", no target",
            };
            let now = (
                (f.state.id, action, f.in_air(), foe, usable, buff, form),
                (foe_statuses, foe_awoken),
                foe_lock,
            );
            if last.as_ref() != Some(&now) || every_tick {
                last = Some(now.clone());
                let (now, (statuses, awoken), _) = now;
                let buff = f.buffs().map_or(String::new(), |b| {
                    let left = b.frames_left();
                    format!(" buff {} for {left}, armour {:?}", b.id(), f.armor())
                });
                let form = f.form().map_or(String::new(), |form| {
                    format!(" form {:#x} in {:?}", form.kind(), form.part_set())
                });
                let to = world.fighters[1].position - f.position;
                println!(
                    "  {:4} {:9} {:4} {:6} at {:6.2} speed {:.3} facing {:5.2} {:5.2} pitch {:5.2} \
                     target {:.2} frame {:5.2} clip {:4.0} body {:.2} \
                     ki {:.0} stamina {:.0} hp {:.0} foe {:.0} {}{} skills {}{buff}{form}{way} \
                     | foe at {to:.2} speed {:.4}, ki {:.0}, stamina {:.0}, awoken skill {}{statuses}{foe_lock}",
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
                    f.mob_action.frame() as f32 / 65536.0,
                    f.mob_action.root_yaw().to_degrees(),
                    f.mob_action
                        .slot_transform(PELVIS_SLOT)
                        .map_or(0.0, |b| b.position[1] + (f.position - start).y),
                    f.ki,
                    f.stamina,
                    f.health * toki_sim::HEALTH_SHOWN,
                    world.fighters[1].health * toki_sim::HEALTH_SHOWN,
                    world.fighters[1].state.id.name(),
                    if f.mob_action.is_hidden() {
                        " hidden"
                    } else {
                        ""
                    },
                    usable
                        .map(|u| if u { '+' } else { '-' })
                        .iter()
                        .collect::<String>(),
                    world.fighters[1].velocity.length() / 60.0,
                    world.fighters[1].ki,
                    world.fighters[1].stamina,
                    if awoken { "usable" } else { "not usable" },
                );
            }
        }
    }
    let f = &world.fighters[0];
    println!(
        "  {:4} ends at {:.2}, {:.2} off the ground, ki {:.0}, foe hp {:.0}",
        world.tick,
        f.position - start,
        f.altitude(),
        f.ki,
        world.fighters[1].health * toki_sim::HEALTH_SHOWN
    );
    Ok(())
}

/// With `TOKI_SUPER_SOUL`: when its effects start, and what each hit does.
fn print_soul(world: &toki_sim::BattleWorld, before: &mut u32) {
    let Some(soul) = world.fighters[0].super_soul() else {
        return;
    };
    let (starts, _) = soul.starts();
    if std::mem::replace(before, starts) != starts {
        println!("  {:4} the Super Soul starts, {starts} so far", world.tick);
    }
    for hit in &world.resolved_hits {
        let foe = &world.fighters[hit.victim];
        let who = if hit.attacker == 0 {
            "hit"
        } else {
            "the target hits"
        };
        println!(
            "  {:4} {who} for {:.1}{}, leaves hp {:.1} ki {:.0} stamina {:.0}{}",
            world.tick,
            hit.damage,
            hit.special.map_or(String::new(), |s| format!(" by {s:?}")),
            foe.health * toki_sim::HEALTH_SHOWN,
            foe.ki,
            foe.stamina,
            if hit.ko { ", knocked out" } else { "" },
        );
    }
}

/// Some of the target's stats, which a Super Soul can change.
fn foe_stats_of(world: &toki_sim::BattleWorld) -> [f32; 4] {
    let s = &world.fighters[1].stats;
    let (attack, defence) = (s.attack_scale.basic_melee, s.defense_scale.basic_melee);
    [attack, defence, s.ground_speed, s.stamina_regen_move]
}

/// The statuses that last and whether it is transformed, each with a comma
/// before it.
fn lasting_statuses(f: &toki_sim::Fighter) -> String {
    let s = &f.statuses;
    let all = [
        (s.is_candy(), ", candy"),
        (s.is_poisoned(), ", poison"),
        (s.is_slowed(), ", slow"),
        (s.is_sealed(), ", sealed"),
        (s.is_provoked(), ", keeps its target"),
        (s.is_immune_to_poison(), ", never poisoned"),
        (s.forbids_skills(), ", no skills"),
        (f.form().is_some(), ", transformed"),
        (f.skill_seals.is_sealed(8), ", awoken skill waits"),
    ];
    all.into_iter()
        .filter_map(|(on, name)| on.then_some(name))
        .collect()
}

/// What the shots did in the last tick: their hits and effects, and with
/// `TOKI_MOVES_SHOTS` where each of them is.
fn print_shots(world: &toki_sim::BattleWorld, start: glam::Vec3) {
    let tick = world.tick;
    if std::env::var_os("TOKI_MOVES_SHOTS").is_some() {
        for s in &world.shots {
            println!(
                "  {tick:4} shot {} of {} entry {} frame {:.1} at {:.2} way {:.2} speed {:.1} reach {:.1}{}",
                s.id,
                world.fighters[s.owner].name,
                s.entry,
                s.frame(),
                s.position - start,
                s.direction,
                s.velocity.length(),
                s.reach(),
                if s.is_beam() { " beam" } else { "" },
            );
        }
    }
    for event in &world.shot_events {
        println!("  {tick:4} {event:?}");
    }
    for hit in &world.hits {
        let Some(shot) = &hit.shot else { continue };
        let done = world.resolved_hits.iter().find(|r| r.hit_id == hit.hit_id);
        println!(
            "  {tick:4} shot {} hits {}: damage entry {}, {:.0}",
            shot.id,
            world.fighters[hit.victim].name,
            hit.bdm_entry_id,
            done.map_or(0.0, |r| r.damage * toki_sim::HEALTH_SHOWN),
        );
    }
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
        "btn={:#x} dir={:#x} hold={:?}({}) loop={} act={:#x} cond18={:#x} state1c={:#x} bac={} air={:?} target={:?} charged={} v2e={} recv={} ki={} stamina={} model={} extra={:#x} level={} build={}",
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
        e.extra_flags,
        e.level,
        e.target_build,
    )
}

/// One line per item that moves, turns, animates or is heard; a count for the rest.
fn print_bac_items(t: &toki_formats::bac::BacTypeItems) {
    use toki_formats::bac::BacTypeItems::*;
    let span = |h: &toki_formats::bac::BacItemHeader| {
        let only = match h.cond_flags {
            0 => String::new(),
            flags => format!(" only={flags:#x}"),
        };
        format!("{}+{}{only}", h.start_time, h.duration)
    };
    match t {
        Animation(v) => v.iter().for_each(|i| {
            println!(
                "    anim     {} ean={}:{} flags={:#x} frames={}..{} loop={} speed={} blend={}/{}",
                span(&i.hdr),
                i.ean_type,
                i.ean_index,
                i.flags,
                i.frame_start,
                i.frame_end,
                i.frame_loop,
                i.speed,
                i.blend_weight,
                i.blend_time
            )
        }),
        Hitbox(v) => v.iter().for_each(|i| {
            println!(
                "    hitbox   {} bdm={}:{} damage={}/{}/{} shape={:#x} flags={:#x} bone={} {:?}",
                span(&i.hdr),
                i.bdm_bank,
                i.bdm_entry_id,
                i.damage(),
                i.guard_damage(),
                i.ki_damage(),
                i.shape_flags,
                i.hitbox_flags,
                i.bone_index,
                i.params
            )
        }),
        Movement(v) => v.iter().for_each(|i| {
            println!(
                "    move     {} flags={:#x} vel={:?} accel={:?}",
                span(&i.hdr),
                i.flags,
                i.vel,
                i.accel
            )
        }),
        Sound(v) => v.iter().for_each(|i| {
            println!(
                "    sound    {} kind={} cue={} flags={:#x}",
                span(&i.hdr),
                i.acb_type,
                i.cue_id,
                i.flags
            )
        }),
        Tracking(v) => v.iter().for_each(|i| {
            println!(
                "    track    {} rate={} mode={} flags={:#x}",
                span(&i.hdr),
                i.rate,
                i.mode,
                i.flags
            )
        }),
        HomingMovement(v) => v.iter().for_each(|i| {
            println!(
                "    homing   {} kind={} flags={:#x} speed={} ({}) lead={} offset={:?} bones={}/{}",
                span(&i.hdr),
                i.homing_type,
                i.flags,
                i.speed,
                i.speed.to_bits() as i32,
                i.unk10,
                i.offset,
                i.unk20,
                i.unk24
            )
        }),
        TargetColFlags(v) => v
            .iter()
            .for_each(|i| println!("    colflags {} {:#x}", span(&i.hdr), i.flags)),
        MobStatusFlags(v) => v
            .iter()
            .for_each(|i| println!("    status   {} {:#x}", span(&i.hdr), i.flags)),
        BcmCallback(v) => v
            .iter()
            .for_each(|i| println!("    cancel   {} {:#x}", span(&i.hdr), i.cancel_flags)),
        TimeScale(v) => v
            .iter()
            .for_each(|i| println!("    time     {} {}", span(&i.hdr), i.time_scale)),
        Function(v) => v.iter().for_each(|i| {
            println!(
                "    func     {} {:#x}/{:#x} {:?}",
                span(&i.hdr),
                i.func_type,
                i.unk0a,
                i.params
            )
        }),
        Effect(v) => v.iter().for_each(|i| {
            println!(
                "    effect   {} bank={} bone={} skill={} id={} pos={:?} rot={:?} flags={:#x}",
                span(&i.hdr),
                i.bank,
                i.bone,
                i.skill_id,
                i.effect_id,
                i.pos,
                i.rot,
                i.flags
            )
        }),
        AuraEffect(v) => v.iter().for_each(|i| {
            println!(
                "    aura     {} type={} flags={:#x} unk={:#x}",
                span(&i.hdr),
                i.aura_type,
                i.flags,
                i.unk0c
            )
        }),
        Transparency2(v) => v.iter().for_each(|i| {
            println!(
                "    trans2   {} mode={} hide=({},{}) show=({},{}) skew=({},{}) stripe=({},{}) tint={:?} fresnel={:?} unk30={:?}",
                span(&i.hdr),
                i.mode,
                i.hide_x,
                i.hide_y,
                i.show_x,
                i.show_y,
                i.skew_x,
                i.skew_y,
                i.stripe_period,
                i.stripe_dim,
                i.tint,
                i.fresnel,
                i.unk30
            )
        }),
        Invulnerability(v) => v.iter().for_each(|i| {
            println!(
                "    armor    {} kind={:#x} flags={:#x}",
                span(&i.hdr),
                i.invuln_type,
                i.invuln_flags
            )
        }),
        ChargeA(v) | ChargeB(v) => v.iter().for_each(|i| {
            println!(
                "    charge{} {} mode={} param={} ticks={}",
                if matches!(t, ChargeA(_)) { "A" } else { "B" },
                span(&i.hdr),
                i.mode,
                i.param,
                i.loop_frame
            )
        }),
        Projectile(v) => v.iter().for_each(|i| {
            println!(
                "    shot     {} skill={} category={} entry={} bone={} place={} way={} offset={:?} angles={:?} flags={:#x} hp/lead={} most={} active={}",
                span(&i.hdr),
                i.skill_id,
                i.category,
                i.bsa_entry,
                i.bone,
                i.position_mode,
                i.direction_mode,
                i.offset,
                i.angles,
                i.flags,
                i.hp_or_lead,
                i.max_per_owner,
                i.max_active
            )
        }),
        other => println!("    type {:#04x} x{}", other.type_id(), other.len()),
    }
}

fn print_sprite_tree(ems: &Ems, node: usize, depth: usize) {
    let n = &ems.nodes[node];
    let frames = ems.frame_count(node);
    println!("{:depth$}{node} {} ({frames} frames)", "", n.name);
    for &child in &n.children {
        print_sprite_tree(ems, child, depth + 2);
    }
}

/// What a sprite tree draws at a frame. The texture sizes are not known here,
/// so the cells are in pixels.
fn print_sprites(ems: &Ems, node: usize, frame: f32) {
    let mut sprites = Vec::new();
    ems.draw(node, &Pose::at(frame), &[[1, 1]; 256], &mut sprites);
    for s in sprites {
        println!(
            "z {:<5} texture {:?} cell {:?} {:?} corners {:.1?} color {:.2?} fade {:.2?}",
            s.z, s.texture, s.uv, s.blend, s.corners, s.colors[0], s.fade
        );
    }
}

/// Lists the cues of a bank, such as `SE/Battle/Common/CAR_BTL_CMN`.
fn print_bank(
    cpk: &mut CpkReader<BufReader<File>>,
    name: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use toki_formats::acb::TrackStep;

    let [acb, awb] = toki_formats::sound_files::paths(name);
    let waves = match cpk.toc.find(&awb) {
        Some(_) => Some(cpk.read(&awb)?),
        None => None,
    };
    let bank = toki_audio::bank::Bank::with_streams(&cpk.read(&acb)?, waves.as_deref())?;
    let (read, listed) = bank.wave_count();
    println!(
        "{}: {} cues, {read} of {listed} waves",
        bank.sheet.name,
        bank.sheet.cues.len()
    );
    for cue in &bank.sheet.cues {
        let s = &cue.sequence;
        println!(
            "{:>5} {:<36} {:?} silent={}% category={:?} volume={} {:?} limit={:?} {}",
            cue.id,
            cue.name,
            s.order,
            s.silence,
            s.params.category,
            s.params.volume,
            s.params.sends,
            s.params.limit,
            s.curves.join(" "),
        );
        for track in &s.tracks {
            let steps = track.steps.iter().map(|step| match step {
                TrackStep::Play(synth) => {
                    let wave = bank.sheet.synths.get(*synth).and_then(|s| s.wave);
                    let seconds = wave.and_then(|w| bank.wave(w)).map(|h| h.seconds());
                    let looped = wave.is_some_and(|w| bank.sheet.waves[w].looped.is_some());
                    match seconds {
                        Some(s) => {
                            let id = wave.map_or(0, |w| bank.sheet.waves[w].id);
                            let looped = if looped { ", loops" } else { "" };
                            format!("wave {id}, {s:.2} s{looped}")
                        }
                        None => "no wave".to_owned(),
                    }
                }
                other => format!("{other:?}"),
            });
            println!("        {}", steps.collect::<Vec<_>>().join("; "));
        }
        for a in &s.actions {
            let verb = if a.plays { "plays" } else { "stops" };
            println!("        {verb} {} {} after {} ms", a.sheet, a.cue, a.wait);
        }
    }
    Ok(())
}

/// Reads every sound bank of the archive and reports what cannot be played.
fn check_sounds(cpk: &mut CpkReader<BufReader<File>>) -> Result<(), Box<dyn std::error::Error>> {
    use toki_audio::bank::Bank;

    // Music and the voices of cutscenes are large; their headers say enough.
    const LARGE: u64 = 64 << 20;
    let sheets: Vec<String> = (cpk.toc.with_prefix("data/sound/"))
        .filter(|e| e.path.to_ascii_lowercase().ends_with(".acb"))
        .map(|e| e.path.clone())
        .collect();
    let (mut banks, mut cues, mut waves, mut skipped) = (0, 0, 0, 0);
    for acb in &sheets {
        let sheet = cpk.read(acb)?;
        let awb = format!("{}.awb", &acb[..acb.len() - 4]);
        let size = cpk.toc.find(&awb).map(|e| e.extract_size);
        let streams = match size {
            Some(size) if size <= LARGE => Some(cpk.read(&awb)?),
            _ => None,
        };
        match Bank::with_streams(&sheet, streams.as_deref()) {
            Err(e) => println!("{acb}: {e}"),
            Ok(bank) => {
                let (read, listed) = bank.wave_count();
                if size.is_some_and(|size| size > LARGE) {
                    skipped += listed - read;
                } else if read < listed {
                    println!("{acb}: {} of {listed} waves are missing", listed - read);
                }
                banks += 1;
                cues += bank.sheet.cues.len();
                waves += read;
            }
        }
    }
    println!(
        "{banks} of {} banks, {cues} cues, {waves} waves read",
        sheets.len()
    );
    println!("{skipped} waves in large files not looked at");
    Ok(())
}

/// Prints the parts of the effects of a package that are `wanted`, with the models, materials
/// and textures of objects.
fn print_effects(
    cpk: &mut CpkReader<BufReader<File>>,
    path: &str,
    wanted: impl Fn(&EepkEffect, &SpawnEntry) -> bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let eepk = EepkFile::parse(&cpk.read(path)?)?;
    let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let mut objects = BTreeSet::new();
    let mut named = false;
    for effect in eepk.effects.iter().flatten() {
        for s in effect.spawns.iter().filter(|s| wanted(effect, s)) {
            if !std::mem::replace(&mut named, true) {
                println!("{path}");
            }
            let kind = s.pool_kind();
            println!(
                "  effect {:<4} {:?} {:<3} attach={} turn={} axis={} release={} delay={} motion={} \
                 flags={:#x} {:#x} offset={:?} rot={:?} {:?} {:?} scale={:?} near={} far={} \
                 loop={}..{} bone={:?}",
                effect.id,
                kind,
                s.resource_index,
                s.attach_type,
                s.turn_mode,
                s.axis,
                s.release_mode,
                s.delay_frames,
                s.motion_id,
                s.flags20,
                s.flags24,
                s.offset,
                s.rot_x,
                s.rot_y,
                s.rot_z,
                s.scale,
                s.fade_near,
                s.fade_far,
                s.loop_start,
                s.loop_end,
                s.bone_name,
            );
            if kind == Some(PoolKind::Object) {
                objects.insert(usize::from(s.resource_index));
            }
        }
    }
    let pool = eepk.pools.iter().find(|p| p.kind == PoolKind::Object);
    for (i, element) in pool.iter().flat_map(|p| p.elements.iter().enumerate()) {
        if !objects.contains(&i) {
            continue;
        }
        println!("  object {i}:");
        for file in &element.files {
            println!("    {}", file.name);
            let Ok(data) = cpk.read(&format!("{dir}/{}", file.name)) else {
                println!("      missing");
                continue;
            };
            match file.kind {
                0 => print_emo(&EmoFile::parse(&data)?),
                1 => {
                    for m in &Emm::parse(&data)?.materials {
                        let params =
                            (m.params.iter()).map(|p| format!("{}={}", p.name, p.as_f32()));
                        let params: Vec<_> = params.collect();
                        println!("      {} {}: {}", m.name, m.shader, params.join(" "));
                    }
                }
                2 => println!("      {} textures", Emb::parse(&data)?.entries.len()),
                _ => {
                    let ema = toki_formats::ema::EmaFile::parse(&data)?;
                    for m in ema.motions.iter().flatten() {
                        println!(
                            "      {}: {} frames, {} tracks",
                            m.name,
                            m.frame_count,
                            m.tracks.len()
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

fn print_emo(emo: &EmoFile) {
    for node in &emo.nodes {
        println!(
            "      node {} parent {} at {}",
            node.name, node.parent, node.local_matrix.w_axis
        );
    }
    for group in &emo.model_groups {
        for model in group.models.iter().flatten() {
            for part in &model.mesh_groups {
                for mesh in &part.meshes {
                    let (mut low, mut high) = ([f32::MAX; 3], [f32::MIN; 3]);
                    // How many triangles are clockwise from above and from below, and the sums of
                    // their heights: for a crater, the hole and its lid.
                    let mut sides = [(0, 0.0); 2];
                    for t in mesh.indices.as_chunks::<3>().0 {
                        let p = [t[0], t[1], t[2]].map(|i| part.vertices[i as usize].position);
                        for q in p {
                            for k in 0..3 {
                                low[k] = low[k].min(q[k]);
                                high[k] = high[k].max(q[k]);
                            }
                        }
                        let [a, b, c] = p.map(glam::Vec3::from);
                        let side = &mut sides[usize::from((b - a).cross(c - a).y < 0.0)];
                        side.0 += 1;
                        side.1 += (a.y + b.y + c.y) / 3.0;
                    }
                    let [above, below] =
                        sides.map(|(n, sum)| format!("{n} at {:.3}", sum / n.max(1) as f32));
                    println!(
                        "      {} material {} from {low:?} to {high:?}: clockwise from above {above}, from below {below}",
                        group.name, mesh.material_name,
                    );
                }
            }
        }
    }
}

/// What an AI mode does, or the rules of a file.
fn print_scd(scd: &Scd) {
    println!(
        "drag up to {} units a second, inertia {}",
        scd.max_drag_speed, scd.inertia
    );
    for b in &scd.bodies {
        println!("body {}: {:?}, {:?}", b.bone, b.motion, b.shape);
        println!(
            "  at {} turned {}, {:?}, center {}{}",
            b.shape_offset,
            b.shape_rotation,
            b.turn,
            b.center,
            if b.keeps_center { " kept" } else { "" }
        );
        println!(
            "  filter {}, mass {}, gravity {}, damping {} {}, drag {} {}, friction {} {}, restitution {}",
            b.filter,
            b.mass,
            b.gravity,
            b.damping,
            b.turn_damping,
            b.model_drag,
            b.own_drag,
            b.friction,
            b.resting_friction,
            b.restitution
        );
        println!(
            "  center of mass moved by {}, inertia times {}",
            b.center_offset, b.inertia_factor
        );
    }
    for j in &scd.joints {
        let [a, b] = &j.ends;
        println!("joint {} - {}: {:?}", a.bone, b.bone, j.swing);
        println!(
            "  {} to {} degrees, friction {}, limits {}, stabilization {}, breaks at {}",
            j.min_angle, j.max_angle, j.friction, j.limit_strength, j.stabilization, j.break_limit
        );
        for end in &j.ends {
            println!(
                "  {}: pivot {}, axes {} {}",
                end.bone, end.pivot, end.axis, end.second_axis
            );
        }
    }
    for s in &scd.springs {
        println!("{s:?}");
    }
}

/// Reads every `.scd` file, and looks for its bones in the skeleton beside it.
fn check_scd_files(
    cpk: &mut CpkReader<BufReader<File>>,
    prefix: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths: Vec<String> = (cpk.toc.with_prefix(prefix))
        .filter(|e| e.path.ends_with(".scd"))
        .map(|e| e.path.clone())
        .collect();
    let (mut read, mut hinges, mut ragdolls, mut springs) = (0, 0, 0, 0);
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for path in &paths {
        let scd = match Scd::parse(&cpk.read(path)?) {
            Ok(scd) => scd,
            Err(e) => {
                println!("{path}: {e}");
                continue;
            }
        };
        read += 1;
        springs += scd.springs.len();
        for b in &scd.bodies {
            let shape = match b.shape {
                Shape::Box { .. } => "box",
                Shape::Sphere { .. } => "sphere",
                Shape::Convex { .. } => "convex",
                Shape::Capsule { .. } => "capsule",
            };
            let kind = format!("{:?} {shape}, filter {}", b.motion, b.filter);
            *kinds.entry(kind).or_default() += 1;
        }

        let bodies: BTreeSet<&str> = scd.bodies.iter().map(|b| b.bone.as_str()).collect();
        if bodies.len() != scd.bodies.len() {
            println!("{path}: two bodies with the same bone");
        }
        if !scd.bodies.iter().any(|b| b.motion != Motion::Free) {
            println!("{path}: nothing holds the bodies");
        }
        for j in &scd.joints {
            if j.swing.is_some() {
                ragdolls += 1;
            } else {
                hinges += 1;
            }
        }
        let joined = scd.joints.iter().flat_map(|j| &j.ends).map(|e| &e.bone);
        for bone in joined.chain(scd.springs.iter().flat_map(|s| &s.bones)) {
            if !bodies.contains(bone.as_str()) {
                println!("{path}: no body {bone}");
            }
        }

        let stem = path.trim_end_matches(".scd");
        let esk =
            (cpk.read(&format!("{stem}_scd.esk"))).or_else(|_| cpk.read(&format!("{stem}.esk")));
        let Ok(esk) = esk else {
            println!("{path}: no skeleton beside it");
            continue;
        };
        let esk = Esk::parse(&esk)?;
        for bone in bodies {
            if !esk.bones.iter().any(|b| b.name == bone) {
                println!("{path}: no bone {bone}");
            }
        }
    }
    println!("{read} of {} files read", paths.len());
    println!("{hinges} hinges, {ragdolls} ragdoll joints, {springs} springs");
    for (kind, count) in kinds {
        println!("{count:>5} {kind}");
    }
    Ok(())
}

fn print_ai(
    cpk: &mut CpkReader<BufReader<File>>,
    args: &[String],
) -> Result<(), Box<dyn std::error::Error>> {
    const USAGE: &str = "usage: ai <mode | path.bai | path.bas> [section] | uses <section>...";
    let what = args.first().ok_or(USAGE)?;
    let print_rule = |r: &AiRule| {
        let conditions: Vec<String> = (r.conditions.iter())
            .filter(|c| c.kind != -1)
            .map(|c| format!("{}:c{}({})", c.who, c.kind, c.value))
            .collect();
        println!(
            "  {:8} {}{} t{:<3} w{:<4} o{:<3} {:?} {:?} pause {} list +{} -{} after {} cd {}#{}  {}",
            r.name,
            if r.interrupts { "I" } else { "." },
            if r.is_disabled { "X" } else { "." },
            r.table,
            r.weight,
            r.order,
            r.ints,
            r.floats,
            r.pause,
            r.adds,
            r.removes,
            r.adds_after,
            r.cooldown,
            r.cooldown_id,
            conditions.join(" ")
        );
    };
    if what == "uses" {
        let common = AiRules::parse(&cpk.read(COMMON_RULES_PATH)?)?;
        let mut conditions: BTreeMap<i32, usize> = BTreeMap::new();
        let mut orders: BTreeMap<i32, usize> = BTreeMap::new();
        for section in &args[1..] {
            let index = section.parse::<i32>()? - COMMON_SECTION;
            for rule in common.section(index).ok_or("no such section")? {
                *orders.entry(rule.order).or_default() += 1;
                for c in &rule.conditions {
                    *conditions.entry(c.kind).or_default() += 1;
                }
            }
        }
        println!("orders {orders:?}\nconditions {conditions:?}");
        return Ok(());
    }
    if let Ok(id) = what.parse::<i32>() {
        let modes = AiModes::parse(&cpk.read(AI_TABLE_PATH)?)?;
        let settings = AiSettings::parse(&cpk.read(AI_SETTING_PATH)?)?;
        let mode = modes.get(id).ok_or("no such mode")?;
        for (i, s) in mode.situations.iter().enumerate() {
            if (s.section, s.targets, s.setting) != (-1, -1, -1) {
                println!("{i:2} {s:?} {:?}", settings.get(s.setting));
            }
        }
        return Ok(());
    }
    let data = cpk.read(what)?;
    let rules = if what.ends_with(".bas") {
        AiRules::parse_skill(&data)?
    } else {
        AiRules::parse(&data)?
    };
    let only: Option<usize> = args.get(1).map(|s| s.parse()).transpose()?;
    for (i, section) in rules.sections.iter().enumerate() {
        if only.is_some_and(|o| o != i) {
            continue;
        }
        println!("section {i}: {} rules", section.len());
        section.iter().for_each(print_rule);
    }
    Ok(())
}

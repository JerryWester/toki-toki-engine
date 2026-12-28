//! `toki-shaders`: checks the runtime DXBC → WGSL translator against a game's
//! shader archives, in place.
//!
//! ```text
//! toki-shaders <data.cpk | data folder> [--report FILE] [--dump DIR] [--only NAME] [--shard I/N]
//! ```
//!
//! Reads every `adam_shader/*.emz`, translates each shader on its own and each
//! technique of every `#SDS` table as a vertex + pixel pair, and validates the
//! result with naga (the WGSL front end and validator wgpu uses). It prints a
//! summary and groups failures by their first error line. `--dump` writes the
//! WGSL of failing shaders to a folder for debugging; like the archives, those
//! files are derived from game data and stay on the machine that holds the game.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Write as _};
use std::path::{Path, PathBuf};

use toki_formats::cpk::CpkReader;
use toki_formats::dxbc::wgsl::{self, Options, Translated};
use toki_formats::dxbc::{Shader, Stage};
use toki_formats::shader_archive::ShaderArchive;

type Error = Box<dyn std::error::Error>;

fn load(source: &Path) -> Result<ShaderArchive, Error> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    if source.is_dir() {
        let dir = source.join("adam_shader");
        let mut names: Vec<PathBuf> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("emz")))
            .collect();
        names.sort();
        for p in names {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            files.push((name, std::fs::read(&p)?));
        }
    } else {
        let mut cpk = CpkReader::open(BufReader::new(File::open(source)?))?;
        let mut entries: Vec<_> = cpk
            .toc
            .entries
            .iter()
            .filter(|e| {
                let p = e.path.to_ascii_lowercase();
                p.contains("adam_shader/") && p.ends_with(".emz")
            })
            .cloned()
            .collect();
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        for e in entries {
            let data = cpk.read_entry(&e)?;
            files.push((e.path.clone(), data));
        }
    }
    if files.is_empty() {
        return Err("no adam_shader/*.emz found".into());
    }
    let mut archive = ShaderArchive::new();
    for (name, raw) in files {
        if let Err(e) = archive.add_file(&raw) {
            eprintln!("{name}: skipped ({e})");
        }
    }
    Ok(archive)
}

fn validate(t: &Translated) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(&t.source).map_err(|e| {
        let msg = e.emit_to_string(&t.source);
        msg.lines().take(12).collect::<Vec<_>>().join("\n")
    })?;
    naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    .map_err(|e| {
        let msg = e.emit_to_string(&t.source);
        msg.lines().take(12).collect::<Vec<_>>().join("\n")
    })?;
    Ok(())
}

#[derive(Default)]
struct Tally {
    ok: usize,
    failures: BTreeMap<String, Vec<String>>,
}

impl Tally {
    fn record(&mut self, name: &str, result: Result<(), String>) {
        match result {
            Ok(()) => self.ok += 1,
            Err(e) => {
                let key = e.lines().next().unwrap_or("").to_owned();
                self.failures.entry(key).or_default().push(name.to_owned());
            }
        }
    }

    fn failed(&self) -> usize {
        self.failures.values().map(Vec::len).sum()
    }

    fn report(&self, title: &str, out: &mut String) {
        use std::fmt::Write as _;
        let _ = writeln!(out, "== {title}: {} ok, {} failed", self.ok, self.failed());
        let mut groups: Vec<_> = self.failures.iter().collect();
        groups.sort_by_key(|(_, v)| std::cmp::Reverse(v.len()));
        for (key, names) in groups {
            let sample: Vec<_> = names.iter().take(4).map(String::as_str).collect();
            let _ = writeln!(
                out,
                "  {:>5} × {key}\n        e.g. {}",
                names.len(),
                sample.join(", ")
            );
        }
    }
}

/// Prints one technique's reflection data and translated WGSL.
fn show_technique(a: &ShaderArchive, name: &str) -> Result<(), Error> {
    let t = a
        .technique(name)
        .ok_or_else(|| format!("no technique {name}"))?;
    println!(
        "technique {} vs={} ps={}",
        t.name, t.vertex_shader, t.pixel_shader
    );
    for (group, drivers) in &t.drivers {
        println!("  /{group} {}", drivers.join(" "));
    }
    let (vs, ps) = a.technique_shaders(t)?;
    for (label, s) in [("VS", &vs), ("PS", &ps)] {
        println!("== {label} inputs");
        for e in &s.inputs {
            println!(
                "  {}{} reg{} sv{} type{} mask{:#x}",
                e.semantic, e.semantic_index, e.register, e.system_value, e.component_type, e.mask
            );
        }
        println!("== {label} outputs");
        for e in &s.outputs {
            println!(
                "  {}{} reg{} sv{} type{} mask{:#x}",
                e.semantic, e.semantic_index, e.register, e.system_value, e.component_type, e.mask
            );
        }
        println!("== {label} bindings");
        for b in &s.bindings {
            println!("  {:?} {} slot{} count{}", b.kind, b.name, b.slot, b.count);
        }
        for c in &s.cbuffers {
            println!(
                "== {label} cbuffer {} ({} bytes, slot {:?})",
                c.name,
                c.size,
                s.cbuffer_slot(&c.name)
            );
            for v in &c.variables {
                let def = v.default.as_ref().map(|d| {
                    d.chunks(4)
                        .take(4)
                        .map(|w| f32::from_le_bytes(w.try_into().unwrap_or([0; 4])).to_string())
                        .collect::<Vec<_>>()
                        .join(",")
                });
                println!(
                    "  {:>5} {:>4} {}{} {}",
                    v.offset,
                    v.size,
                    if v.used { "*" } else { " " },
                    v.name,
                    def.unwrap_or_default()
                );
            }
        }
    }
    let tr = wgsl::translate_pair(&vs, &ps, &Options::default())?;
    println!("== WGSL\n{}", tr.source);
    Ok(())
}

fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let mut source = None;
    let mut report_path = None;
    let mut dump = None;
    let mut only = None;
    let mut shard = (0usize, 1usize);
    let mut show = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--report" => report_path = args.next().map(PathBuf::from),
            "--dump" => dump = args.next().map(PathBuf::from),
            "--shard" => {
                let v = args.next().unwrap_or_default();
                let (i, n) = v.split_once('/').ok_or("--shard wants I/N")?;
                shard = (i.parse()?, n.parse()?);
            }
            "--show" => show = args.next(),
            "--only" => only = args.next().map(|s| s.to_ascii_lowercase()),
            _ => source = Some(PathBuf::from(a)),
        }
    }
    let Some(source) = source else {
        eprintln!(
            "usage: toki-shaders <data.cpk | data folder> [--report FILE] [--dump DIR] [--only NAME] [--shard I/N]"
        );
        std::process::exit(2);
    };
    if let Some(d) = &dump {
        std::fs::create_dir_all(d)?;
    }

    let archives = load(&source)?;
    if let Some(name) = show {
        return show_technique(&archives, &name);
    }
    let opts = Options::default();
    let in_shard = |name: &str| {
        let h = name
            .bytes()
            .fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
        h as usize % shard.1 == shard.0
    };
    let wanted = |name: &str| {
        in_shard(name)
            && only
                .as_deref()
                .is_none_or(|o| name.to_ascii_lowercase().contains(o))
    };
    let dump_failure = |name: &str, src: &str, e: &str| {
        if let Some(d) = &dump {
            let safe: String = name
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            if let Ok(mut f) = File::create(d.join(format!("{safe}.wgsl"))) {
                let _ = writeln!(f, "/*\n{e}\n*/\n{src}");
            }
        }
    };

    let mut parse = Tally::default();
    let mut single = Tally::default();
    for (name, bytes) in archives.shaders() {
        if !wanted(name) {
            continue;
        }
        let shader = match Shader::parse(bytes) {
            Ok(s) => s,
            Err(e) => {
                parse.record(name, Err(format!("parse: {e}")));
                continue;
            }
        };
        parse.record(name, Ok(()));
        let result = match wgsl::translate_single(&shader, &opts) {
            Ok(t) => validate(&t).inspect_err(|e| dump_failure(name, &t.source, e)),
            Err(e) => Err(format!("translate: {e}")),
        };
        single.record(name, result);
    }

    let mut pairs = Tally::default();
    {
        for t in archives.techniques() {
            let label = t.name.clone();
            if !wanted(&t.name) {
                continue;
            }
            let (vs, ps) = match archives.technique_shaders(t) {
                Ok(p) => p,
                Err(e) => {
                    pairs.record(&label, Err(format!("parse: {e}")));
                    continue;
                }
            };
            if vs.stage != Stage::Vertex || ps.stage != Stage::Pixel {
                pairs.record(&label, Err("stage mismatch".into()));
                continue;
            }
            let result = match wgsl::translate_pair(&vs, &ps, &opts) {
                Ok(tr) => validate(&tr).inspect_err(|e| dump_failure(&t.name, &tr.source, e)),
                Err(e) => Err(format!("translate: {e}")),
            };
            pairs.record(&label, result);
        }
    }

    let mut out = String::new();
    parse.report("parse", &mut out);
    single.report("single shaders", &mut out);
    pairs.report("technique pairs", &mut out);
    print!("{out}");
    if let Some(p) = report_path {
        std::fs::write(p, &out)?;
    }
    Ok(())
}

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
use toki_formats::emb::Emb;
use toki_formats::{emz, sds::Sds};

type Error = Box<dyn std::error::Error>;

struct Archives {
    /// Shader name (lower case, as stored) → bytecode.
    shaders: BTreeMap<String, Vec<u8>>,
    /// `(archive, table)` for every technique table.
    tables: Vec<(String, Sds)>,
}

fn load(source: &Path) -> Result<Archives, Error> {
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
        let entries: Vec<_> = cpk
            .toc
            .entries
            .iter()
            .filter(|e| {
                let p = e.path.to_ascii_lowercase();
                p.contains("adam_shader/") && p.ends_with(".emz")
            })
            .cloned()
            .collect();
        for e in entries {
            let data = cpk.read_entry(&e)?;
            files.push((e.path.clone(), data));
        }
    }
    if files.is_empty() {
        return Err("no adam_shader/*.emz found".into());
    }

    let mut out = Archives {
        shaders: BTreeMap::new(),
        tables: Vec::new(),
    };
    for (name, raw) in files {
        let data = emz::maybe_decompress(&raw).map_err(|e| format!("{name}: {e}"))?;
        match data.get(..4) {
            Some(b"#EMB") => {
                let emb = Emb::parse(&data).map_err(|e| format!("{name}: {e}"))?;
                for (i, entry) in emb.entries.iter().enumerate() {
                    let key = entry
                        .name
                        .clone()
                        .unwrap_or_else(|| format!("{name}#{i}"))
                        .to_ascii_lowercase();
                    out.shaders.entry(key).or_insert_with(|| entry.data.clone());
                }
            }
            Some(b"#SDS") => {
                let table = Sds::parse(&data).map_err(|e| format!("{name}: {e}"))?;
                out.tables.push((name, table));
            }
            other => eprintln!("{name}: skipped (magic {other:?})"),
        }
    }
    Ok(out)
}

fn validate(t: &Translated) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(&t.source).map_err(|e| {
        let msg = e.emit_to_string(&t.source);
        msg.lines()
            .take(12)
            .collect::<Vec<_>>()
            .join("\n")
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
            let _ = writeln!(out, "  {:>5} × {key}\n        e.g. {}", names.len(), sample.join(", "));
        }
    }
}

fn find<'a>(a: &'a Archives, name: &str, ext: &str) -> Option<&'a Vec<u8>> {
    let lower = name.to_ascii_lowercase();
    a.shaders
        .get(&format!("{lower}.{ext}"))
        .or_else(|| a.shaders.get(&lower))
}

fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let mut source = None;
    let mut report_path = None;
    let mut dump = None;
    let mut only = None;
    let mut shard = (0usize, 1usize);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--report" => report_path = args.next().map(PathBuf::from),
            "--dump" => dump = args.next().map(PathBuf::from),
            "--shard" => {
                let v = args.next().unwrap_or_default();
                let (i, n) = v.split_once('/').ok_or("--shard wants I/N")?;
                shard = (i.parse()?, n.parse()?);
            }
            "--only" => only = args.next().map(|s| s.to_ascii_lowercase()),
            _ => source = Some(PathBuf::from(a)),
        }
    }
    let Some(source) = source else {
        eprintln!("usage: toki-shaders <data.cpk | data folder> [--report FILE] [--dump DIR] [--only NAME] [--shard I/N]");
        std::process::exit(2);
    };
    if let Some(d) = &dump {
        std::fs::create_dir_all(d)?;
    }

    let archives = load(&source)?;
    let opts = Options::default();
    let in_shard = |name: &str| {
        let h = name.bytes().fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
        h as usize % shard.1 == shard.0
    };
    let wanted = |name: &str| in_shard(name) && only.as_deref().is_none_or(|o| name.to_ascii_lowercase().contains(o));
    let dump_failure = |name: &str, src: &str, e: &str| {
        if let Some(d) = &dump {
            let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
            if let Ok(mut f) = File::create(d.join(format!("{safe}.wgsl"))) {
                let _ = writeln!(f, "/*\n{e}\n*/\n{src}");
            }
        }
    };

    let mut parse = Tally::default();
    let mut single = Tally::default();
    for (name, bytes) in &archives.shaders {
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
    for (archive, table) in &archives.tables {
        for t in &table.techniques {
            let label = format!("{archive}:{}", t.name);
            if !wanted(&t.name) {
                continue;
            }
            let (Some(vs), Some(ps)) = (find(&archives, &t.vertex_shader, "xvu"), find(&archives, &t.pixel_shader, "xpu")) else {
                pairs.record(&label, Err("missing vertex or pixel shader".into()));
                continue;
            };
            let (Ok(vs), Ok(ps)) = (Shader::parse(vs), Shader::parse(ps)) else {
                pairs.record(&label, Err("parse failed".into()));
                continue;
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

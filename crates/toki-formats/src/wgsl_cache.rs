//! Keeps translated shaders between runs.
//!
//! Translating and validating the game's shaders takes seconds, and the
//! result only depends on the bytecode and the translator. [`WgslCache`] is
//! one serialized blob, so the app can keep it in a file on native and in
//! IndexedDB on the web. Failed translations are remembered too.
//!
//! The blob is derived from the user's own game files. It stays on their
//! machine and must never be committed or shipped.
//!
//! A damaged, truncated or outdated blob is never an error: it just leaves
//! an empty (or shorter) cache.

use std::collections::BTreeMap;

use crate::Result;
use crate::bin_util::*;
use crate::dxbc::Stage;
use crate::dxbc::wgsl::{
    Options, ResourceBinding, ResourceKind, TRANSLATOR_VERSION, TextureDim, TextureSample,
    Translated, VertexInput,
};
use crate::emz::crc32;

const MAGIC: &[u8; 4] = b"TKWC";
/// Layout of the blob itself.
const FORMAT_VERSION: u32 = 1;
const HEADER_LEN: usize = 16;
/// Key, compressed length and checksum before each entry's data.
const ENTRY_HEADER_LEN: usize = 24;
/// Far above any real shader; stops a damaged length from exhausting memory.
const MAX_ENTRY_LEN: usize = 16 << 20;

/// Identifies one vertex + pixel shader pair and how it was translated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct WgslKey(u128);

impl WgslKey {
    pub fn new(vs: &[u8], ps: &[u8], opts: &Options) -> Self {
        // FNV-1a, 128 bit. Lengths keep neighbouring fields apart.
        let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58du128;
        let mut add = |bytes: &[u8]| {
            for chunk in [&(bytes.len() as u64).to_le_bytes()[..], bytes] {
                for b in chunk {
                    hash ^= u128::from(*b);
                    hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
                }
            }
        };
        add(vs);
        add(ps);
        add(&opts.color_targets.to_le_bytes());
        add(&[u8::from(opts.linearize_target0)]);
        for (name, rows) in &opts.min_cbuffer_rows {
            add(name.as_bytes());
            add(&rows.to_le_bytes());
        }
        for (semantic, index, value) in &opts.unwritten {
            add(semantic.as_bytes());
            add(&index.to_le_bytes());
            value.iter().for_each(|v| add(&v.to_le_bytes()));
        }
        Self(hash)
    }
}

/// A translation, or why there is none.
pub type Entry = std::result::Result<Translated, String>;

/// An [`Entry`] as the cache holds it. Making one takes a moment, which another
/// thread can do.
pub struct SavedEntry(Vec<u8>);

impl SavedEntry {
    pub fn new(entry: &Entry) -> Self {
        Self(encode(entry))
    }
}

#[derive(Debug, Clone, Default)]
pub struct WgslCache {
    /// Serialized entries, decoded when asked for.
    entries: BTreeMap<WgslKey, Vec<u8>>,
    dirty: bool,
}

impl WgslCache {
    /// Reads a saved blob; anything unusable is dropped.
    pub fn from_bytes(d: &[u8]) -> Self {
        let mut cache = Self::default();
        if cache.read(d).is_err() {
            // Keep the good entries, and save a clean blob next time.
            cache.dirty = true;
        }
        cache
    }

    fn read(&mut self, d: &[u8]) -> Result<()> {
        expect_magic(d, MAGIC)?;
        if u32_at(d, 4)? != FORMAT_VERSION || u32_at(d, 8)? != TRANSLATOR_VERSION {
            self.dirty = true;
            return Ok(());
        }
        let count = u32_at(d, 12)?;
        let mut o = HEADER_LEN;
        for _ in 0..count {
            let key: [u8; 16] = slice_at(d, o, 16)?.try_into().expect("16 bytes");
            let len = u32_at(d, o + 16)? as usize;
            let sum = u32_at(d, o + 20)?;
            let data = slice_at(d, o + ENTRY_HEADER_LEN, len)?;
            if crc32(data) == sum {
                self.entries
                    .insert(WgslKey(u128::from_le_bytes(key)), data.to_vec());
            } else {
                self.dirty = true;
            }
            o += ENTRY_HEADER_LEN + len;
        }
        Ok(())
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for v in [
            FORMAT_VERSION,
            TRANSLATOR_VERSION,
            self.entries.len() as u32,
        ] {
            out.extend(v.to_le_bytes());
        }
        for (key, data) in &self.entries {
            out.extend(key.0.to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend(crc32(data).to_le_bytes());
            out.extend_from_slice(data);
        }
        out
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The blob to save when anything changed since the last call.
    pub fn take_unsaved(&mut self) -> Option<Vec<u8>> {
        std::mem::take(&mut self.dirty).then(|| self.to_bytes())
    }

    /// The saved translation, or the result of `translate`, which is kept.
    pub fn get_or_translate(&mut self, key: WgslKey, translate: impl FnOnce() -> Entry) -> Entry {
        if let Some(entry) = self.get(key) {
            return entry;
        }
        let entry = translate();
        self.insert(key, SavedEntry::new(&entry));
        entry
    }

    pub fn get(&self, key: WgslKey) -> Option<Entry> {
        self.entries.get(&key).and_then(|d| decode(d).ok())
    }

    pub fn insert(&mut self, key: WgslKey, entry: SavedEntry) {
        self.entries.insert(key, entry.0);
        self.dirty = true;
    }
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend(v.to_le_bytes());
}

fn put_str(out: &mut Vec<u8>, s: &str) {
    put_u32(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

fn encode(entry: &Entry) -> Vec<u8> {
    let mut out = Vec::new();
    match entry {
        Err(message) => {
            put_u32(&mut out, 0);
            put_str(&mut out, message);
        }
        Ok(t) => {
            put_u32(&mut out, 1);
            put_str(&mut out, &t.source);
            put_u32(&mut out, t.bindings.len() as u32);
            for b in &t.bindings {
                put_u32(&mut out, b.binding);
                put_u32(&mut out, u32::from(b.stage == Stage::Pixel));
                put_u32(&mut out, b.register);
                put_u32(&mut out, u32::from(b.name.is_some()));
                put_str(&mut out, b.name.as_deref().unwrap_or(""));
                let (kind, a, c) = match &b.kind {
                    ResourceKind::Uniform { size } => (0, *size, 0),
                    ResourceKind::Texture { dim, sample } => {
                        (1, index_of(&DIMS, dim), index_of(&SAMPLES, sample))
                    }
                    ResourceKind::Sampler { comparison } => (2, u32::from(*comparison), 0),
                };
                for v in [kind, a, c] {
                    put_u32(&mut out, v);
                }
            }
            put_u32(&mut out, t.vertex_inputs.len() as u32);
            for i in &t.vertex_inputs {
                put_u32(&mut out, i.location);
                put_str(&mut out, &i.semantic);
                for v in [i.semantic_index, i.component_type, i.components] {
                    put_u32(&mut out, v);
                }
            }
        }
    }
    miniz_oxide::deflate::compress_to_vec(&out, 6)
}

const DIMS: [TextureDim; 6] = [
    TextureDim::D1,
    TextureDim::D2,
    TextureDim::D2Array,
    TextureDim::D3,
    TextureDim::Cube,
    TextureDim::CubeArray,
];
const SAMPLES: [TextureSample; 4] = [
    TextureSample::Float,
    TextureSample::Sint,
    TextureSample::Uint,
    TextureSample::Depth,
];

fn index_of<T: PartialEq>(all: &[T], v: &T) -> u32 {
    all.iter()
        .position(|x| x == v)
        .expect("every variant is listed") as u32
}

struct Reader<'a> {
    data: &'a [u8],
    offset: usize,
}

const DAMAGED: crate::FormatError = crate::FormatError::Unsupported("damaged shader cache entry");

impl Reader<'_> {
    fn u32(&mut self) -> Result<u32> {
        let v = u32_at(self.data, self.offset)?;
        self.offset += 4;
        Ok(v)
    }

    fn string(&mut self) -> Result<String> {
        let len = self.u32()? as usize;
        let bytes = slice_at(self.data, self.offset, len)?;
        self.offset += len;
        String::from_utf8(bytes.to_vec()).map_err(|_| DAMAGED)
    }

    fn pick<T: Copy>(&mut self, all: &[T]) -> Result<T> {
        all.get(self.u32()? as usize).copied().ok_or(DAMAGED)
    }

    fn binding(&mut self) -> Result<ResourceBinding> {
        let binding = self.u32()?;
        let stage = self.pick(&[Stage::Vertex, Stage::Pixel])?;
        let register = self.u32()?;
        let named = self.u32()? != 0;
        let name = self.string()?;
        let kind = match self.u32()? {
            0 => {
                let size = self.u32()?;
                self.u32()?;
                ResourceKind::Uniform { size }
            }
            1 => ResourceKind::Texture {
                dim: self.pick(&DIMS)?,
                sample: self.pick(&SAMPLES)?,
            },
            2 => {
                let comparison = self.u32()? != 0;
                self.u32()?;
                ResourceKind::Sampler { comparison }
            }
            _ => return Err(DAMAGED),
        };
        Ok(ResourceBinding {
            binding,
            stage,
            register,
            name: named.then_some(name),
            kind,
        })
    }

    fn vertex_input(&mut self) -> Result<VertexInput> {
        Ok(VertexInput {
            location: self.u32()?,
            semantic: self.string()?,
            semantic_index: self.u32()?,
            component_type: self.u32()?,
            components: self.u32()?,
        })
    }
}

fn decode(d: &[u8]) -> Result<Entry> {
    let data = miniz_oxide::inflate::decompress_to_vec_with_limit(d, MAX_ENTRY_LEN)
        .map_err(|_| DAMAGED)?;
    let mut r = Reader {
        data: &data,
        offset: 0,
    };
    if r.u32()? == 0 {
        return Ok(Err(r.string()?));
    }
    let source = r.string()?;
    let bindings = (0..r.u32()?).map(|_| r.binding()).collect::<Result<_>>()?;
    let vertex_inputs = (0..r.u32()?)
        .map(|_| r.vertex_input())
        .collect::<Result<_>>()?;
    Ok(Ok(Translated {
        source,
        vertex_entry: "vs_main",
        fragment_entry: "ps_main",
        bindings,
        vertex_inputs,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translated() -> Translated {
        let binding = |binding, stage, name: Option<&str>, kind| ResourceBinding {
            binding,
            stage,
            register: binding + 3,
            name: name.map(str::to_owned),
            kind,
        };
        Translated {
            source: "// shader\n".repeat(50),
            vertex_entry: "vs_main",
            fragment_entry: "ps_main",
            bindings: vec![
                binding(
                    0,
                    Stage::Vertex,
                    Some("vs_matrix_cb"),
                    ResourceKind::Uniform { size: 640 },
                ),
                binding(
                    1,
                    Stage::Pixel,
                    None,
                    ResourceKind::Texture {
                        dim: TextureDim::Cube,
                        sample: TextureSample::Depth,
                    },
                ),
                binding(
                    2,
                    Stage::Pixel,
                    Some(""),
                    ResourceKind::Sampler { comparison: true },
                ),
            ],
            vertex_inputs: vec![VertexInput {
                location: 0,
                semantic: "TEXCOORD".into(),
                semantic_index: 1,
                component_type: 3,
                components: 2,
            }],
        }
    }

    fn key(tag: u8) -> WgslKey {
        WgslKey::new(&[tag], b"ps", &Options::default())
    }

    fn saved() -> Vec<u8> {
        let mut cache = WgslCache::default();
        cache.get_or_translate(key(1), || Ok(translated())).unwrap();
        cache
            .get_or_translate(key(2), || Err("no such opcode".into()))
            .unwrap_err();
        cache.take_unsaved().unwrap()
    }

    #[test]
    fn entries_survive_a_round_trip() {
        let mut cache = WgslCache::from_bytes(&saved());
        let hit = cache
            .get_or_translate(key(1), || panic!("should be cached"))
            .unwrap();
        let want = translated();
        assert_eq!(hit.source, want.source);
        assert_eq!(hit.bindings, want.bindings);
        assert_eq!(hit.vertex_inputs, want.vertex_inputs);
        assert_eq!(
            (hit.vertex_entry, hit.fragment_entry),
            (want.vertex_entry, want.fragment_entry)
        );
        let failed = cache.get_or_translate(key(2), || panic!("should be cached"));
        assert_eq!(failed.unwrap_err(), "no such opcode");
        assert!(cache.take_unsaved().is_none());
    }

    #[test]
    fn keys_depend_on_bytecode_and_options() {
        let opts = Options::default();
        let base = WgslKey::new(b"ab", b"c", &opts);
        assert_ne!(base, WgslKey::new(b"a", b"bc", &opts));
        let srgb = Options {
            linearize_target0: !opts.linearize_target0,
            ..Options::default()
        };
        assert_ne!(base, WgslKey::new(b"ab", b"c", &srgb));
    }

    #[test]
    fn damaged_blobs_only_lose_entries() {
        let good = saved();
        for len in 0..good.len() {
            assert!(WgslCache::from_bytes(&good[..len]).len() <= 2);
        }
        // Flip one byte of the last entry: only that one is dropped.
        let mut flipped = good.clone();
        *flipped.last_mut().unwrap() ^= 0xFF;
        let mut cache = WgslCache::from_bytes(&flipped);
        assert_eq!(cache.len(), 1);
        assert!(cache.take_unsaved().is_some());
    }

    #[test]
    fn another_translator_version_starts_over() {
        let mut old = saved();
        old[8] ^= 0xFF;
        assert!(WgslCache::from_bytes(&old).is_empty());
    }
}

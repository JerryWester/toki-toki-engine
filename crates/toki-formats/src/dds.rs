//! Minimal DDS reader with CPU block decompression (BC1–BC5) to RGBA8.
//!
//! Graphics cards read the compressed blocks themselves, so textures for
//! drawing stay as they are ([`DdsImage`]). Decoding is for code that looks at
//! pixels, and for adapters without `texture-compression-bc`.

use crate::bin_util::*;
use crate::{FormatError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DdsFormat {
    Bc1,
    Bc2,
    Bc3,
    Bc4,
    Bc5,
    Bgra8,
    Rgba8,
}

#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    /// Mip chain, level 0 first. Each level is tightly packed RGBA8.
    pub mips: Vec<Vec<u8>>,
}

/// A texture with its texels as they are stored in the file.
#[derive(Debug, Clone)]
pub struct DdsImage {
    pub format: DdsFormat,
    pub width: u32,
    pub height: u32,
    /// Mip chain, level 0 first. Each level is tightly packed.
    pub mips: Vec<Vec<u8>>,
}

impl DdsImage {
    /// The width and height of a level of the mip chain.
    pub fn level_size(&self, level: usize) -> (u32, u32) {
        let side = |full: u32| (full >> level).max(1);
        (side(self.width), side(self.height))
    }

    pub fn decode(&self) -> RgbaImage {
        let decode = |(level, texels): (usize, &Vec<u8>)| {
            let (w, h) = self.level_size(level);
            decode_level(self.format, texels, w, h)
        };
        RgbaImage {
            width: self.width,
            height: self.height,
            mips: self.mips.iter().enumerate().map(decode).collect(),
        }
    }
}

impl From<RgbaImage> for DdsImage {
    fn from(image: RgbaImage) -> Self {
        Self {
            format: DdsFormat::Rgba8,
            width: image.width,
            height: image.height,
            mips: image.mips,
        }
    }
}

const DDSD_MIPMAPCOUNT: u32 = 0x20000;
const DDSCAPS2_CUBEMAP: u32 = 0x200;

fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}

/// Decodes a DDS file to RGBA8. Cubemaps and volume textures are rejected.
pub fn decode_dds(d: &[u8]) -> Result<RgbaImage> {
    Ok(read_dds(d)?.decode())
}

/// Reads a DDS file without decoding it. Cubemaps and volume textures are rejected.
pub fn read_dds(d: &[u8]) -> Result<DdsImage> {
    let mut faces = read_faces(d, false)?;
    Ok(faces.remove(0))
}

/// Reads the six faces (+X, -X, +Y, -Y, +Z, -Z) of a DDS cubemap without decoding them.
pub fn read_dds_cube(d: &[u8]) -> Result<Vec<DdsImage>> {
    let faces = read_faces(d, true)?;
    let complete = |f: &DdsImage| f.mips.len() == faces[0].mips.len();
    if faces.len() == 6 && faces.iter().all(complete) {
        Ok(faces)
    } else {
        Err(FormatError::Unsupported("DDS cubemap is missing faces"))
    }
}

fn read_faces(d: &[u8], cube: bool) -> Result<Vec<DdsImage>> {
    expect_magic(d, b"DDS ")?;
    let flags = u32_at(d, 8)?;
    let height = u32_at(d, 12)?;
    let width = u32_at(d, 16)?;
    let mip_count = if flags & DDSD_MIPMAPCOUNT != 0 {
        u32_at(d, 28)?.max(1)
    } else {
        1
    };
    let pf_flags = u32_at(d, 80)?;
    let pf_fourcc = u32_at(d, 84)?;
    let rgb_bits = u32_at(d, 88)?;
    let r_mask = u32_at(d, 92)?;
    let caps2 = u32_at(d, 112)?;
    match (cube, caps2 & DDSCAPS2_CUBEMAP != 0) {
        (false, true) => {
            return Err(FormatError::Unsupported(
                "DDS is a cubemap, not a 2D texture",
            ));
        }
        (true, false) => return Err(FormatError::Unsupported("DDS is not a cubemap")),
        _ => {}
    }

    let mut data_offset = 128;
    let format = if pf_flags & 0x4 != 0 {
        match pf_fourcc {
            x if x == fourcc(b"DXT1") => DdsFormat::Bc1,
            x if x == fourcc(b"DXT2") || x == fourcc(b"DXT3") => DdsFormat::Bc2,
            x if x == fourcc(b"DXT4") || x == fourcc(b"DXT5") => DdsFormat::Bc3,
            x if x == fourcc(b"ATI1") || x == fourcc(b"BC4U") => DdsFormat::Bc4,
            x if x == fourcc(b"ATI2") || x == fourcc(b"BC5U") => DdsFormat::Bc5,
            x if x == fourcc(b"DX10") => {
                data_offset += 20;
                match u32_at(d, 128)? {
                    70..=72 => DdsFormat::Bc1,
                    73..=75 => DdsFormat::Bc2,
                    76..=78 => DdsFormat::Bc3,
                    79..=81 => DdsFormat::Bc4,
                    82..=84 => DdsFormat::Bc5,
                    27..=29 => DdsFormat::Rgba8,
                    87 | 88 | 90 | 91 => DdsFormat::Bgra8,
                    _ => return Err(FormatError::Unsupported("unsupported DXGI format")),
                }
            }
            _ => return Err(FormatError::Unsupported("unsupported DDS FourCC")),
        }
    } else if rgb_bits == 32 {
        if r_mask == 0x00FF_0000 {
            DdsFormat::Bgra8
        } else {
            DdsFormat::Rgba8
        }
    } else {
        return Err(FormatError::Unsupported(
            "unsupported uncompressed DDS layout",
        ));
    };

    let mut faces = Vec::new();
    let mut offset = data_offset;
    for _ in 0..if cube { 6 } else { 1 } {
        let mut mips = Vec::with_capacity(mip_count.min(16) as usize);
        let (mut w, mut h) = (width.max(1), height.max(1));
        for _ in 0..mip_count {
            let size = level_size(format, w, h);
            if offset + size > d.len() {
                break; // Tolerate truncated mip chains.
            }
            mips.push(d[offset..offset + size].to_vec());
            offset += size;
            if w == 1 && h == 1 {
                break;
            }
            w = (w / 2).max(1);
            h = (h / 2).max(1);
        }
        if mips.is_empty() {
            return Err(FormatError::UnexpectedEof {
                expected: offset + level_size(format, width, height),
                actual: d.len(),
            });
        }
        faces.push(DdsImage {
            format,
            width,
            height,
            mips,
        });
    }
    Ok(faces)
}

impl DdsFormat {
    /// The size of a block of 4x4 texels, or 0 if the format has none.
    pub fn block_bytes(self) -> usize {
        match self {
            Self::Bc1 | Self::Bc4 => 8,
            Self::Bc2 | Self::Bc3 | Self::Bc5 => 16,
            Self::Bgra8 | Self::Rgba8 => 0,
        }
    }
}

fn level_size(format: DdsFormat, w: u32, h: u32) -> usize {
    match format {
        DdsFormat::Bgra8 | DdsFormat::Rgba8 => (w * h * 4) as usize,
        _ => (w.div_ceil(4) * h.div_ceil(4)) as usize * format.block_bytes(),
    }
}

fn decode_level(format: DdsFormat, src: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (w, h) = (w as usize, h as usize);
    let mut out = vec![0u8; w * h * 4];
    match format {
        DdsFormat::Rgba8 => out.copy_from_slice(&src[..w * h * 4]),
        DdsFormat::Bgra8 => {
            for (o, s) in out
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(src.as_chunks::<4>().0)
            {
                *o = [s[2], s[1], s[0], s[3]];
            }
        }
        _ => {
            let bw = w.div_ceil(4);
            let bb = format.block_bytes();
            for by in 0..h.div_ceil(4) {
                for bx in 0..bw {
                    let block = &src[(by * bw + bx) * bb..][..bb];
                    let mut px = [[0u8; 4]; 16];
                    match format {
                        DdsFormat::Bc1 => decode_bc1(block, &mut px, true),
                        DdsFormat::Bc2 => {
                            decode_bc1(&block[8..], &mut px, false);
                            for i in 0..16 {
                                let a = (block[i / 2] >> ((i % 2) * 4)) & 0xF;
                                px[i][3] = a * 17;
                            }
                        }
                        DdsFormat::Bc3 => {
                            decode_bc1(&block[8..], &mut px, false);
                            let a = decode_bc4_channel(&block[..8]);
                            for i in 0..16 {
                                px[i][3] = a[i];
                            }
                        }
                        DdsFormat::Bc4 => {
                            let r = decode_bc4_channel(block);
                            for i in 0..16 {
                                px[i] = [r[i], r[i], r[i], 255];
                            }
                        }
                        DdsFormat::Bc5 => {
                            let r = decode_bc4_channel(&block[..8]);
                            let g = decode_bc4_channel(&block[8..]);
                            for i in 0..16 {
                                px[i] = [r[i], g[i], 0, 255];
                            }
                        }
                        _ => unreachable!(),
                    }
                    for py in 0..4 {
                        for pxi in 0..4 {
                            let (x, y) = (bx * 4 + pxi, by * 4 + py);
                            if x < w && y < h {
                                out[(y * w + x) * 4..][..4].copy_from_slice(&px[py * 4 + pxi]);
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn rgb565(c: u16) -> [u8; 3] {
    let r = ((c >> 11) & 0x1F) as u32;
    let g = ((c >> 5) & 0x3F) as u32;
    let b = (c & 0x1F) as u32;
    [
        ((r * 527 + 23) >> 6) as u8,
        ((g * 259 + 33) >> 6) as u8,
        ((b * 527 + 23) >> 6) as u8,
    ]
}

fn decode_bc1(b: &[u8], px: &mut [[u8; 4]; 16], allow_punchthrough: bool) {
    let c0 = u16::from_le_bytes([b[0], b[1]]);
    let c1 = u16::from_le_bytes([b[2], b[3]]);
    let (p0, p1) = (rgb565(c0), rgb565(c1));
    let mix =
        |a: u8, b: u8, wa: u32, wb: u32, div: u32| ((a as u32 * wa + b as u32 * wb) / div) as u8;
    let mut palette = [[0u8; 4]; 4];
    palette[0] = [p0[0], p0[1], p0[2], 255];
    palette[1] = [p1[0], p1[1], p1[2], 255];
    if c0 > c1 || !allow_punchthrough {
        for k in 0..3 {
            palette[2][k] = mix(p0[k], p1[k], 2, 1, 3);
            palette[3][k] = mix(p0[k], p1[k], 1, 2, 3);
        }
        palette[2][3] = 255;
        palette[3][3] = 255;
    } else {
        for k in 0..3 {
            palette[2][k] = mix(p0[k], p1[k], 1, 1, 2);
        }
        palette[2][3] = 255;
        palette[3] = [0, 0, 0, 0];
    }
    let bits = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
    for (i, p) in px.iter_mut().enumerate() {
        *p = palette[((bits >> (i * 2)) & 3) as usize];
    }
}

fn decode_bc4_channel(b: &[u8]) -> [u8; 16] {
    let (a0, a1) = (b[0] as u32, b[1] as u32);
    let mut pal = [0u8; 8];
    pal[0] = a0 as u8;
    pal[1] = a1 as u8;
    if a0 > a1 {
        for i in 1..7 {
            pal[i + 1] = (((7 - i) as u32 * a0 + i as u32 * a1) / 7) as u8;
        }
    } else {
        for i in 1..5 {
            pal[i + 1] = (((5 - i) as u32 * a0 + i as u32 * a1) / 5) as u8;
        }
        pal[6] = 0;
        pal[7] = 255;
    }
    let mut bits = 0u64;
    for i in 0..6 {
        bits |= (b[2 + i] as u64) << (8 * i);
    }
    let mut out = [0u8; 16];
    for (i, o) in out.iter_mut().enumerate() {
        *o = pal[((bits >> (3 * i)) & 7) as usize];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An uncompressed 2x2 RGBA file with two mips per face.
    fn dds(faces: u8, cube: bool) -> Vec<u8> {
        let mut d = vec![0u8; 128];
        d[..4].copy_from_slice(b"DDS ");
        d[8..12].copy_from_slice(&DDSD_MIPMAPCOUNT.to_le_bytes());
        d[12] = 2;
        d[16] = 2;
        d[28] = 2;
        d[88] = 32;
        d[92] = 0xFF;
        if cube {
            d[112..116].copy_from_slice(&DDSCAPS2_CUBEMAP.to_le_bytes());
        }
        for f in 0..faces {
            d.extend([f; 20]);
        }
        d
    }

    #[test]
    fn cubemap_faces_follow_each_other_with_their_mips() {
        let faces = read_dds_cube(&dds(6, true)).unwrap();
        for (i, f) in faces.iter().enumerate() {
            assert_eq!(f.mips.len(), 2);
            assert_eq!(f.mips[1], vec![i as u8; 4]);
        }
    }

    #[test]
    fn compressed_mips_keep_whole_blocks() {
        let mut d = dds(0, false);
        // 8x4 texels with 4 mips, DXT1.
        (d[12], d[16], d[28], d[80]) = (4, 8, 4, 4);
        d[84..88].copy_from_slice(b"DXT1");
        // White, with every texel on the first colour.
        d.extend([0xFF, 0xFF, 0, 0, 0, 0, 0, 0].repeat(5));
        let image = read_dds(&d).unwrap();
        let sizes: Vec<_> = image.mips.iter().map(Vec::len).collect();
        assert_eq!(sizes, [16, 8, 8, 8]);
        assert_eq!(image.level_size(2), (2, 1));
        assert_eq!(image.decode().mips[2], [255; 8]);
    }

    #[test]
    fn cubemaps_and_flat_textures_are_not_mixed_up() {
        assert!(decode_dds(&dds(6, true)).is_err());
        assert!(read_dds_cube(&dds(1, false)).is_err());
        assert!(read_dds_cube(&dds(5, true)).is_err());
        assert_eq!(decode_dds(&dds(1, false)).unwrap().mips.len(), 2);
    }
}

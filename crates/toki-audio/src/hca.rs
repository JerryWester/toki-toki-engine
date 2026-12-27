//! Decoder for CRIWARE HCA, the format of all of the game's sounds.
//!
//! A frame holds 1024 samples of each channel, in eight parts of 128. For each
//! channel come the sizes of 128 bands, and then their values, coded with as
//! many bits as the size deserves. An inverse cosine transform (MDCT) with
//! overlapping windows turns them back into sound.
//!
//! All sounds of the game have version 2.0 without encryption, stereo coding
//! or left out bands, so that is what this reads. The constants are those
//! that the open-source decoders (vgmstream's clHCA, FFmpeg) agree on.

use std::f32::consts::PI;
use std::sync::{Arc, LazyLock};

use toki_formats::{FormatError, Result};

const BANDS: usize = 128;
const PARTS: usize = 8;
/// Samples of each channel in a frame.
pub const FRAME: usize = BANDS * PARTS;
pub const MAX_CHANNELS: usize = 2;

/// Bits for the values of a band, by how far its size is above the noise.
const RESOLUTIONS: [u8; 66] = [
    14, 14, 14, 14, 14, 14, 13, 13, 13, 13, 13, 13, 12, 12, 12, 12, 12, 12, 11, 11, 11, 11, 11, 11,
    10, 10, 10, 10, 10, 10, 10, 9, 9, 9, 9, 9, 9, 8, 8, 8, 8, 8, 8, 7, 6, 6, 5, 4, 4, 4, 3, 3, 3,
    2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1,
];

/// Longest code of each resolution.
const CODE_BITS: [u32; 16] = [0, 2, 3, 3, 4, 4, 4, 4, 5, 6, 7, 8, 9, 10, 11, 12];

/// The rising half of the window, as the bits of `f32`. The falling half has
/// the same power.
const WINDOW: [u32; BANDS / 2] = [
    0x3a35_04f0,
    0x3b01_83b8,
    0x3b70_c538,
    0x3bbb_9268,
    0x3c04_a809,
    0x3c30_8200,
    0x3c61_284c,
    0x3c8b_3f17,
    0x3ca8_3992,
    0x3cc7_7fbd,
    0x3ce9_1110,
    0x3d06_77cd,
    0x3d19_8fc4,
    0x3d2d_d35c,
    0x3d43_4643,
    0x3d59_ecc1,
    0x3d71_cba8,
    0x3d85_741e,
    0x3d92_a413,
    0x3da0_78b4,
    0x3dae_f522,
    0x3dbe_1c9e,
    0x3dcd_f27b,
    0x3dde_7a1d,
    0x3def_b6ed,
    0x3e00_d62b,
    0x3e0a_2eda,
    0x3e13_e72a,
    0x3e1e_00b1,
    0x3e28_7cf2,
    0x3e33_5d55,
    0x3e3e_a321,
    0x3e4a_4f75,
    0x3e56_633f,
    0x3e62_df37,
    0x3e6f_c3d1,
    0x3e7d_1138,
    0x3e85_63a2,
    0x3e8c_72b7,
    0x3e93_b561,
    0x3e9b_2aef,
    0x3ea2_d26f,
    0x3eaa_aaab,
    0x3eb2_b222,
    0x3eba_e706,
    0x3ec3_4737,
    0x3ecb_d03d,
    0x3ed4_7f46,
    0x3edd_5128,
    0x3ee6_425c,
    0x3eef_4eff,
    0x3ef8_72d7,
    0x3f00_d4a9,
    0x3f05_76ca,
    0x3f0a_1d3b,
    0x3f0e_c548,
    0x3f13_6c25,
    0x3f18_0ef2,
    0x3f1c_aac2,
    0x3f21_3ca2,
    0x3f25_c1a5,
    0x3f2a_36e7,
    0x3f2e_9998,
    0x3f32_e705,
];

struct Tables {
    window: [f32; BANDS],
    /// Size of a band by its number.
    sizes: [f32; 64],
    /// Step between two values, by resolution.
    steps: [f32; 16],
    /// `exp(-i pi (n + 1/8) / N)`, before and after the Fourier transform.
    twist: [(f32, f32); BANDS / 2],
    /// `exp(-2 i pi k / (N / 2))`.
    turn: [(f32, f32); BANDS / 4],
}

static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    let rising = WINDOW.map(f32::from_bits);
    let unit = |angle: f32| (angle.cos(), angle.sin());
    Tables {
        window: std::array::from_fn(|i| match rising.get(i) {
            Some(w) => *w,
            None => (1.0 - rising[BANDS - 1 - i].powi(2)).sqrt(),
        }),
        sizes: std::array::from_fn(|i| 128f32.sqrt() * 2f32.powf(53.0 / 128.0 * (i as f32 - 63.0))),
        steps: std::array::from_fn(|r| match r {
            0 => 1.0,
            1..=7 => 2.0 / (2 * r + 1) as f32,
            _ => 2.0 / ((1 << (r - 3)) - 1) as f32,
        }),
        twist: std::array::from_fn(|n| unit(-PI * (8 * n + 1) as f32 / (8 * BANDS) as f32)),
        turn: std::array::from_fn(|k| unit(-PI * k as f32 / (BANDS / 4) as f32)),
    }
});

/// A sound that is still coded. Cheap to clone.
#[derive(Debug, Clone)]
pub struct Hca {
    data: Arc<[u8]>,
    /// Of the first frame.
    start: usize,
    frame_size: usize,
    pub channels: usize,
    pub rate: u32,
    /// Samples of each channel, and how many to skip at the start.
    pub len: usize,
    delay: usize,
    /// Bands that are coded.
    bands: usize,
}

impl Hca {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let too_short = |expected| FormatError::UnexpectedEof {
            expected,
            actual: data.len(),
        };
        let get = |at: usize, len: usize| -> Result<u32> {
            let bytes = data.get(at..at + len).ok_or(too_short(at + len))?;
            Ok(bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b)))
        };
        // The letters of the names can have their top bits set.
        let name = |at: usize| Ok::<_, FormatError>(get(at, 4)? & 0x7f7f_7f7f);
        let tag = |t: &[u8; 4]| u32::from_be_bytes(*t);
        if name(0)? != tag(b"HCA\0") {
            return Err(FormatError::InvalidMagic {
                expected: *b"HCA\0",
                actual: get(0, 4)?.to_be_bytes(),
            });
        }
        let start = get(6, 2)? as usize;
        if name(8)? != tag(b"fmt\0") || name(24)? != tag(b"comp") {
            return Err(FormatError::Unsupported("HCA header"));
        }
        let channels = get(12, 1)? as usize;
        let frames = get(16, 4)? as usize;
        let delay = get(20, 2)? as usize;
        let padding = get(22, 2)? as usize;
        let frame_size = get(28, 2)? as usize;
        let [total, base, stereo, left_out] = [34, 35, 36, 37].map(|at| get(at, 1));
        let bands = base? as usize;
        if total? as usize != bands || stereo? != 0 || left_out? != 0 || bands > BANDS {
            return Err(FormatError::Unsupported("HCA with joint or left out bands"));
        }
        if !(1..=MAX_CHANNELS).contains(&channels) || frame_size < 8 {
            return Err(FormatError::Unsupported("HCA channels"));
        }
        let mut at = 40;
        while at + 6 <= start {
            at += match name(at)? {
                n if n == tag(b"loop") => 16,
                n if n == tag(b"ciph") => {
                    if get(at + 4, 2)? != 0 {
                        return Err(FormatError::Unsupported("HCA encryption"));
                    }
                    6
                }
                n if n == tag(b"rva\0") => 8,
                n if n == tag(b"ath\0") || n == tag(b"vbr\0") => {
                    return Err(FormatError::Unsupported("HCA noise curve"));
                }
                _ => break,
            };
        }
        let end = start + frames * frame_size;
        if data.len() < end {
            return Err(too_short(end));
        }
        Ok(Self {
            data: data[..end].into(),
            start,
            frame_size,
            channels,
            rate: get(13, 3)?.max(1),
            len: (frames * FRAME).saturating_sub(delay + padding),
            delay,
            bands,
        })
    }

    pub fn seconds(&self) -> f32 {
        self.len as f32 / self.rate as f32
    }

    fn frame(&self, index: usize) -> Option<&[u8]> {
        let start = self.start + index * self.frame_size;
        self.data.get(start..start + self.frame_size)
    }
}

/// Reads a sound from any place on, frame by frame.
#[derive(Debug, Clone)]
pub struct Reader {
    hca: Hca,
    channels: Vec<Channel>,
    /// The frame in [`Self::samples`].
    frame: Option<usize>,
    samples: [Box<[f32; FRAME]>; MAX_CHANNELS],
}

#[derive(Debug, Clone)]
struct Channel {
    resolutions: [u8; BANDS],
    gains: [f32; BANDS],
    values: [f32; BANDS],
    overlap: [f32; BANDS],
}

impl Reader {
    pub fn new(hca: Hca) -> Self {
        let channel = Channel {
            resolutions: [0; BANDS],
            gains: [0.0; BANDS],
            values: [0.0; BANDS],
            overlap: [0.0; BANDS],
        };
        Self {
            channels: vec![channel; hca.channels],
            hca,
            frame: None,
            samples: std::array::from_fn(|_| Box::new([0.0; FRAME])),
        }
    }

    pub fn hca(&self) -> &Hca {
        &self.hca
    }

    /// Sample `at`, left and right. Silent past the end.
    pub fn sample(&mut self, at: usize) -> [f32; 2] {
        if at >= self.hca.len {
            return [0.0; 2];
        }
        let at = at + self.hca.delay;
        let (frame, offset) = (at / FRAME, at % FRAME);
        if self.frame != Some(frame) {
            self.seek(frame);
        }
        let left = self.samples[0][offset];
        match self.hca.channels {
            1 => [left; 2],
            _ => [left, self.samples[1][offset]],
        }
    }

    fn seek(&mut self, frame: usize) {
        // The start of a frame overlaps with the end of the one before.
        if frame == 0 {
            for channel in &mut self.channels {
                channel.overlap.fill(0.0);
            }
        } else if self.frame != Some(frame - 1) {
            self.decode(frame - 1);
        }
        self.decode(frame);
        self.frame = Some(frame);
    }

    /// A frame that is broken is silent.
    fn decode(&mut self, frame: usize) {
        if self.try_decode(frame).is_none() {
            for channel in &mut self.channels {
                channel.overlap.fill(0.0);
            }
            for samples in &mut self.samples {
                samples.fill(0.0);
            }
        }
    }

    fn try_decode(&mut self, frame: usize) -> Option<()> {
        let mut bits = Bits::new(self.hca.frame(frame)?);
        if bits.take(16) != 0xffff {
            return None;
        }
        let noise = (bits.take(9) << 8) as i32 - bits.take(7) as i32;
        for channel in &mut self.channels {
            channel.read_sizes(&mut bits, self.hca.bands, noise)?;
        }
        for part in 0..PARTS {
            for (channel, samples) in self.channels.iter_mut().zip(&mut self.samples) {
                channel.read_values(&mut bits, self.hca.bands);
                let from = part * BANDS;
                channel.transform(&mut samples[from..from + BANDS]);
            }
        }
        Some(())
    }
}

impl Channel {
    fn read_sizes(&mut self, bits: &mut Bits, bands: usize, noise: i32) -> Option<()> {
        let tables = &*TABLES;
        let mut sizes = [0u8; BANDS];
        match bits.take(3) {
            0 => {}
            // Each on its own.
            6.. => sizes[..bands].fill_with(|| bits.take(6) as u8),
            // The difference from the one before, or a new one.
            width => {
                let most = (1 << width) - 1;
                let mut size = bits.take(6) as i32;
                sizes[0] = size as u8;
                for s in &mut sizes[1..bands] {
                    let step = bits.take(width) as i32;
                    size = if step == most {
                        bits.take(6) as i32
                    } else {
                        size + step - (most >> 1)
                    };
                    if !(0..64).contains(&size) {
                        return None;
                    }
                    *s = size as u8;
                }
            }
        }
        for (band, &size) in sizes.iter().enumerate() {
            let resolution = if size == 0 {
                0
            } else {
                let above = ((noise + band as i32) >> 8) + 1 - ((5 * i32::from(size)) >> 1);
                match usize::try_from(above) {
                    Err(_) => 15,
                    Ok(i) => RESOLUTIONS.get(i).copied().unwrap_or(1),
                }
            };
            self.resolutions[band] = resolution;
            self.gains[band] =
                tables.sizes[usize::from(size)] * tables.steps[usize::from(resolution)];
        }
        Some(())
    }

    fn read_values(&mut self, bits: &mut Bits, bands: usize) {
        self.values.fill(0.0);
        for band in 0..bands {
            let resolution = self.resolutions[band];
            if resolution == 0 {
                continue;
            }
            let longest = CODE_BITS[usize::from(resolution)];
            let code = bits.peek(longest);
            let (value, used) = if resolution < 8 {
                short_code(resolution, code)
            } else {
                // The size and then the sign, which 0 does without.
                let size = (code >> 1) as i32;
                let value = if code & 1 == 0 { size } else { -size };
                (value, longest - u32::from(size == 0))
            };
            bits.skip(used);
            self.values[band] = value as f32 * self.gains[band];
        }
    }

    /// The inverse transform of [`Self::values`], laid over the end of the
    /// last one.
    fn transform(&mut self, out: &mut [f32]) {
        const HALF: usize = BANDS / 2;
        let window = &TABLES.window;
        dct4(&mut self.values);
        let (v, last) = (&self.values, &mut self.overlap);
        for i in 0..HALF {
            out[i] = window[i] * v[HALF + i] + last[i];
            out[HALF + i] = -window[HALF + i] * v[BANDS - 1 - i] - last[HALF + i];
        }
        for i in 0..HALF {
            last[i] = -window[BANDS - 1 - i] * v[HALF - 1 - i];
            last[HALF + i] = window[HALF - 1 - i] * v[i];
        }
    }
}

/// The value and the length of a code of variable length. Small values have
/// one bit less than the longest codes: with `2r + 1` values and codes of `n`
/// bits, there is room for `2^n - 2r - 1` of them.
fn short_code(resolution: u8, code: u32) -> (i32, u32) {
    let longest = CODE_BITS[usize::from(resolution)];
    let values = 2 * u32::from(resolution) + 1;
    let short = (1 << longest) - values;
    let (index, used) = if code < 2 * short {
        (code / 2, longest - 1)
    } else {
        (code - short, longest)
    };
    // 0, 1, -1, 2, -2 and so on.
    let size = index.div_ceil(2) as i32;
    (if index % 2 == 1 { size } else { -size }, used)
}

/// `X[k] = sqrt(2/N) sum(x[n] cos(pi/N (n + 1/2) (k + 1/2)))`, by a Fourier
/// transform of half the length.
fn dct4(x: &mut [f32; BANDS]) {
    const HALF: usize = BANDS / 2;
    let tables = &*TABLES;
    let times = |a: (f32, f32), b: (f32, f32)| (a.0 * b.0 - a.1 * b.1, a.0 * b.1 + a.1 * b.0);
    let mut z = [(0.0f32, 0.0f32); HALF];
    for n in 0..HALF {
        let to = (n as u32).reverse_bits() >> (32 - HALF.trailing_zeros());
        z[to as usize] = times((x[2 * n], x[BANDS - 1 - 2 * n]), tables.twist[n]);
    }
    let mut len = 1;
    while len < HALF {
        let stride = HALF / 2 / len;
        for start in (0..HALF).step_by(2 * len) {
            for k in 0..len {
                let a = z[start + k];
                let b = times(z[start + k + len], tables.turn[k * stride]);
                z[start + k] = (a.0 + b.0, a.1 + b.1);
                z[start + k + len] = (a.0 - b.0, a.1 - b.1);
            }
        }
        len *= 2;
    }
    const SCALE: f32 = 0.125;
    for k in 0..HALF {
        let y = times(z[k], tables.twist[k]);
        x[2 * k] = y.0 * SCALE;
        x[BANDS - 1 - 2 * k] = -y.1 * SCALE;
    }
}

/// Reads bits, the highest of each byte first. Zeros follow the end.
struct Bits<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, at: 0 }
    }

    fn peek(&self, count: u32) -> u32 {
        let first = self.at / 8;
        let bytes: [u8; 4] =
            std::array::from_fn(|i| self.data.get(first + i).copied().unwrap_or(0));
        let word = u32::from_be_bytes(bytes) << (self.at % 8);
        word.checked_shr(32 - count).unwrap_or(0)
    }

    fn skip(&mut self, count: u32) {
        self.at += count as usize;
    }

    fn take(&mut self, count: u32) -> u32 {
        let value = self.peek(count);
        self.skip(count);
        value
    }
}

/// A made-up sound for tests: a steady tone in the lowest band.
#[cfg(test)]
pub(crate) fn tone(rate: u32, frames: usize) -> Vec<u8> {
    const FRAME_SIZE: usize = 24;
    let mut bits: Vec<bool> = Vec::new();
    let mut put = |value: u32, count: u32| {
        bits.extend((0..count).rev().map(|i| value >> i & 1 == 1));
    };
    // Mark, noise, and the size of the only band, given as it is.
    put(0xffff, 16);
    put(0, 16);
    put(6, 3);
    put(56, 6);
    for _ in 0..PARTS {
        put(1000 << 1, 12);
    }
    bits.resize(FRAME_SIZE * 8, false);
    let frame = bits.chunks(8);
    let frame = frame.map(|b| b.iter().fold(0, |n, bit| n << 1 | u8::from(*bit)));
    let frame: Vec<u8> = frame.collect();

    let mut file = vec![0; 40];
    file[..8].copy_from_slice(b"HCA\0\x02\0\0\x28");
    file[8..12].copy_from_slice(b"fmt\0");
    file[12..16].copy_from_slice(&(1 << 24 | rate).to_be_bytes());
    file[16..20].copy_from_slice(&(frames as u32).to_be_bytes());
    file[24..28].copy_from_slice(b"comp");
    file[28..30].copy_from_slice(&(FRAME_SIZE as u16).to_be_bytes());
    file[34] = 1;
    file[35] = 1;
    file.extend(frame.repeat(frames));
    file
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_same_from_any_place() {
        let hca = Hca::parse(&tone(48_000, 4)).unwrap();
        assert_eq!((hca.channels, hca.rate, hca.len), (1, 48_000, 4 * FRAME));
        let mut reader = Reader::new(hca.clone());
        let all: Vec<_> = (0..hca.len + 5).map(|i| reader.sample(i)).collect();
        let loudest = all.iter().fold(0.0f32, |m, s| m.max(s[0].abs()));
        assert!((0.01..1.0).contains(&loudest), "{loudest}");
        assert_eq!(all[hca.len], [0.0; 2]);
        let mut jumping = Reader::new(hca);
        for at in [3000, 10, 2047, 2048, 4095] {
            assert_eq!(jumping.sample(at), all[at], "sample {at}");
        }
    }

    #[test]
    fn transforms_like_the_plain_sum() {
        let mut x: [f32; BANDS] = std::array::from_fn(|i| ((i * i + 3) % 17) as f32 - 8.0);
        let plain: Vec<f32> = (0..BANDS)
            .map(|k| {
                let sum: f64 = (0..BANDS)
                    .map(|n| {
                        let turn = (n as f64 + 0.5) * (k as f64 + 0.5) / BANDS as f64;
                        f64::from(x[n]) * (std::f64::consts::PI * turn).cos()
                    })
                    .sum();
                (sum * 0.125) as f32
            })
            .collect();
        dct4(&mut x);
        for (a, b) in x.iter().zip(&plain) {
            assert!((a - b).abs() < 1e-4, "{a} is not {b}");
        }
    }

    #[test]
    fn knows_the_short_codes() {
        // Resolution 1: 0, 10 and 11.
        assert_eq!(short_code(1, 0b00), (0, 1));
        assert_eq!(short_code(1, 0b01), (0, 1));
        assert_eq!(short_code(1, 0b10), (1, 2));
        assert_eq!(short_code(1, 0b11), (-1, 2));
        // Resolution 2.
        let two: Vec<_> = (0..8).map(|c| short_code(2, c)).collect();
        assert_eq!(two[..6], [(0, 2), (0, 2), (1, 2), (1, 2), (-1, 2), (-1, 2)]);
        assert_eq!(two[6..], [(2, 3), (-2, 3)]);
        assert_eq!(short_code(7, 15), (-7, 4));
        assert_eq!(short_code(7, 1), (0, 3));
    }

    #[test]
    fn reads_bits_across_bytes() {
        let mut bits = Bits::new(&[0b1010_0101, 0xff]);
        assert_eq!(bits.take(3), 0b101);
        assert_eq!(bits.take(7), 0b0010111);
        assert_eq!(bits.take(0), 0);
        assert_eq!(bits.take(12), 0b1111_1100_0000);
    }

    #[test]
    fn refuses_what_is_not_hca() {
        assert!(Hca::parse(b"RIFF1234").is_err());
        assert!(Hca::parse(b"HC").is_err());
    }
}

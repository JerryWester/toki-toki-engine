//! The letters of the HUD's text, drawn from a font into one texture.
//!
//! The font is Zen Kaku Gothic New (SIL Open Font License), which looks much
//! like the game's own. That one is a commercial font that the game keeps
//! encrypted, so the engine does not read it.

use std::collections::HashMap;

use fontdue::{Font, FontSettings};

/// The Latin letters of Zen Kaku Gothic New Bold.
const FONT: &[u8] = include_bytes!("../assets/ZenKakuGothicNew-Bold-Latin.ttf");

/// The game's letters are this much wider than those of the font.
const STRETCH: f32 = 1.06;
/// The height of a capital letter for a font size of 1.
pub const CAPITALS: f32 = 0.7;

/// The width and height of the texture.
pub const ATLAS_SIZE: u32 = 1024;

/// How far the dark halo of a letter reaches, for a font size of 1.
const HALO: f32 = 0.16;

/// Where a letter is in the texture, and how it lies to its place on the line.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Letter {
    /// Left, top, width and height in the texture. Zero for a space.
    pub cell: [u32; 4],
    /// From the place on the line to the top left corner, in pixels.
    pub offset: [f32; 2],
    /// Its size on the screen.
    pub size: [f32; 2],
}

/// The letters drawn so far. Each texel has how much of it a letter covers,
/// and how dark the halo around the letter is.
pub struct HudFont {
    font: Font,
    letters: HashMap<(char, u32), Letter>,
    pub texels: Vec<[u8; 2]>,
    /// Whether the texels changed since they were last uploaded.
    pub is_dirty: bool,
    /// The next free place, and the height of its row.
    next: [u32; 2],
    row: u32,
}

impl Default for HudFont {
    fn default() -> Self {
        Self::new()
    }
}

impl HudFont {
    pub fn new() -> Self {
        let font = Font::from_bytes(FONT, FontSettings::default());
        Self {
            font: font.expect("the built-in font is readable"),
            letters: HashMap::new(),
            texels: vec![[0; 2]; (ATLAS_SIZE * ATLAS_SIZE) as usize],
            is_dirty: true,
            next: [0; 2],
            row: 0,
        }
    }

    /// From one letter to the next.
    pub fn advance(&self, c: char, size: u32) -> f32 {
        self.font.metrics(c, size as f32).advance_width * STRETCH
    }

    pub fn width(&self, line: &str, size: u32) -> f32 {
        line.chars().map(|c| self.advance(c, size)).sum()
    }

    /// The letter for a font size in pixels. `None` when the texture is full.
    pub fn letter(&mut self, c: char, size: u32) -> Option<Letter> {
        if let Some(letter) = self.letters.get(&(c, size)) {
            return Some(*letter);
        }
        let (metrics, coverage) = self.font.rasterize(c, size as f32);
        let mut letter = Letter {
            cell: [0; 4],
            offset: [0.0; 2],
            size: [0.0; 2],
        };
        if metrics.width > 0 && metrics.height > 0 {
            let reach = (HALO * size as f32).ceil() as usize;
            let (width, height) = (metrics.width + 2 * reach, metrics.height + 2 * reach);
            let [x, y] = self.reserve(width as u32, height as u32)?;
            let mut inside = vec![0.0; width * height];
            for (row, line) in coverage.chunks_exact(metrics.width).enumerate() {
                let start = (row + reach) * width + reach;
                for (to, from) in inside[start..].iter_mut().zip(line) {
                    *to = f32::from(*from) / 255.0;
                }
            }
            let halo = halo(&inside, width, reach);
            for (i, (inside, halo)) in inside.iter().zip(halo).enumerate() {
                let at = (y as usize + i / width) * ATLAS_SIZE as usize + x as usize + i % width;
                self.texels[at] = [inside, &halo].map(|v| (v * 255.0).round() as u8);
            }
            self.is_dirty = true;
            let reach = reach as f32;
            letter = Letter {
                cell: [x, y, width as u32, height as u32],
                offset: [
                    (metrics.xmin as f32 - reach) * STRETCH,
                    -(metrics.ymin as f32 + metrics.height as f32 + reach),
                ],
                size: [width as f32 * STRETCH, height as f32],
            };
        }
        self.letters.insert((c, size), letter);
        Some(letter)
    }

    /// Forgets all letters, to make room.
    pub fn clear(&mut self) {
        self.letters.clear();
        self.texels.fill([0; 2]);
        (self.next, self.row, self.is_dirty) = ([0; 2], 0, true);
    }

    /// A free place for a letter of this size.
    fn reserve(&mut self, width: u32, height: u32) -> Option<[u32; 2]> {
        if self.next[0] + width > ATLAS_SIZE {
            self.next = [0, self.next[1] + self.row];
            self.row = 0;
        }
        let place = self.next;
        if place[0] + width > ATLAS_SIZE || place[1] + height > ATLAS_SIZE {
            return None;
        }
        // A free texel keeps the neighbours out of the smoothing.
        self.next[0] += width + 1;
        self.row = self.row.max(height + 1);
        Some(place)
    }
}

/// A soft shadow on all sides that is dark close to the letter.
fn halo(inside: &[f32], width: usize, reach: usize) -> Vec<f32> {
    let sigma = reach as f32 / 3.1;
    let mut weights: Vec<f32> = (0..=2 * reach)
        .map(|i| (-(i as f32 - reach as f32).powi(2) / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum: f32 = weights.iter().sum();
    weights.iter_mut().for_each(|w| *w /= sum);
    let height = inside.len() / width;
    let blur = |from: &[f32], step: usize, along: &dyn Fn(usize) -> (usize, usize)| {
        (0..from.len())
            .map(|i| {
                let (at, count) = along(i);
                let mut sum = 0.0;
                for (k, weight) in weights.iter().enumerate() {
                    let place = at + k;
                    if place >= reach && place - reach < count {
                        sum += weight * from[i + place * step - (at + reach) * step];
                    }
                }
                sum
            })
            .collect::<Vec<f32>>()
    };
    let rows = blur(inside, 1, &|i| (i % width, width));
    let all = blur(&rows, width, &|i| (i / width, height));
    all.iter().map(|v| (v * HALO_STRENGTH).min(1.0)).collect()
}

/// How dark the blurred letter makes its surroundings.
const HALO_STRENGTH: f32 = 9.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capitals_have_the_stated_height() {
        let mut font = HudFont::new();
        let letter = font.letter('H', 100).unwrap();
        let reach = (HALO * 100.0).ceil();
        assert!((letter.size[1] - 2.0 * reach - 100.0 * CAPITALS).abs() <= 1.0);
        // It stands on the line.
        assert!((letter.offset[1] + letter.size[1] - reach).abs() <= 1.0);
    }

    #[test]
    fn a_letter_has_a_halo_around_it() {
        let mut font = HudFont::new();
        let [x, y, width, height] = font.letter('I', 40).unwrap().cell;
        let texel = |dx: u32, dy: u32| font.texels[((y + dy) * ATLAS_SIZE + x + dx) as usize];
        let middle = texel(width / 2, height / 2);
        assert_eq!(middle, [255, 255]);
        let reach = (HALO * 40.0).ceil() as u32;
        let beside = texel(reach - 2, height / 2);
        assert!(beside[0] == 0 && beside[1] > 100, "{beside:?}");
        assert!(texel(0, 0)[1] < 10);
    }

    #[test]
    fn a_full_texture_can_be_used_again() {
        let mut font = HudFont::new();
        let full = (20..).find(|&size| font.letter('W', size).is_none());
        assert!(full.is_some());
        font.clear();
        assert!(font.letter('W', 40).is_some());
    }

    #[test]
    fn letters_of_skill_names_are_there() {
        let font = HudFont::new();
        for c in "Kamehameha x10 -!?&'.:;/()éü★".chars() {
            assert_ne!(font.font.lookup_glyph_index(c), 0, "{c}");
        }
    }
}

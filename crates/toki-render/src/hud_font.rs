//! The letters of the HUD's text, drawn from a font into one texture.
//!
//! The font is Zen Kaku Gothic New (SIL Open Font License), which looks much
//! like the game's own. That one is a commercial font that the game keeps
//! encrypted, so the engine does not read it. Who owns that font, or likes
//! another one better, can put its file beside `data.cpk` ([`own_font`]).

use std::collections::HashMap;

use fontdue::{Font, FontSettings};
use toki_formats::dds::RgbaImage;

/// The Latin letters of Zen Kaku Gothic New Bold.
const FONT: &[u8] = include_bytes!("../assets/ZenKakuGothicNew-Bold-Latin.ttf");

/// The game's letters are this much wider than those of the font.
const STRETCH: f32 = 1.06;
/// The height of a capital letter for a font size of 1. Other fonts are made
/// larger or smaller to have the same.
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

/// The files that [`own_font`] looks for beside `data.cpk`.
pub const OWN_FONTS: [&str; 2] = ["hud_font.otf", "hud_font.ttf"];

/// The user's own font from the folder of `data.cpk`, if there is one.
#[cfg(not(target_arch = "wasm32"))]
pub fn own_font(cpk_path: &std::path::Path) -> Option<HudFont> {
    let path = OWN_FONTS
        .map(|name| cpk_path.with_file_name(name))
        .into_iter()
        .find(|path| path.exists())?;
    std::fs::read(&path)
        .map_err(|e| e.to_string())
        .and_then(|bytes| HudFont::with_own(&bytes).map_err(str::to_owned))
        .inspect(|_| log::info!("HUD font: {}", path.display()))
        .inspect_err(|e| log::warn!("{}: {e}", path.display()))
        .ok()
}

/// A font, and how its letters are resized.
#[derive(Clone)]
struct Face {
    font: Font,
    stretch: f32,
    scale: f32,
}

/// The letters drawn so far. Each texel has how much of it a letter covers,
/// and how dark the halo around the letter is.
#[derive(Clone)]
pub struct HudFont {
    /// The first one that has a letter draws it.
    faces: Vec<Face>,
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
            faces: vec![Face {
                font: font.expect("the built-in font is readable"),
                stretch: STRETCH,
                scale: 1.0,
            }],
            letters: HashMap::new(),
            texels: vec![[0; 2]; (ATLAS_SIZE * ATLAS_SIZE) as usize],
            is_dirty: true,
            next: [0; 2],
            row: 0,
        }
    }

    /// Draws with the font in this file (`.otf` or `.ttf`). The built-in one
    /// has the letters that it lacks.
    pub fn with_own(file: &[u8]) -> Result<Self, &'static str> {
        const SIZE: f32 = 100.0;
        let font = Font::from_bytes(file, FontSettings::default())?;
        let capitals = font.metrics('H', SIZE).bounds.height / SIZE;
        if !font.has_glyph('H') || capitals <= 0.0 {
            return Err("the font has no Latin letters");
        }
        let mut fonts = Self::new();
        fonts.faces.insert(
            0,
            Face {
                font,
                stretch: 1.0,
                scale: CAPITALS / capitals,
            },
        );
        Ok(fonts)
    }

    fn face(&self, c: char) -> &Face {
        let has_letter = |face: &&Face| face.font.has_glyph(c);
        let mut faces = self.faces.iter();
        faces.find(has_letter).unwrap_or(&self.faces[0])
    }

    /// From one letter to the next.
    pub fn advance(&self, c: char, size: u32) -> f32 {
        let face = self.face(c);
        let metrics = face.font.metrics(c, size as f32 * face.scale);
        metrics.advance_width * face.stretch
    }

    pub fn width(&self, line: &str, size: u32) -> f32 {
        line.chars().map(|c| self.advance(c, size)).sum()
    }

    /// The letter for a font size in pixels. `None` when the texture is full.
    pub fn letter(&mut self, c: char, size: u32) -> Option<Letter> {
        if let Some(letter) = self.letters.get(&(c, size)) {
            return Some(*letter);
        }
        let face = self.face(c);
        let stretch = face.stretch;
        let (metrics, coverage) = face.font.rasterize(c, size as f32 * face.scale);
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
                    (metrics.xmin as f32 - reach) * stretch,
                    -(metrics.ymin as f32 + metrics.height as f32 + reach),
                ],
                size: [width as f32 * stretch, height as f32],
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
    let all = blurred(inside, width, reach, reach as f32 / 3.1);
    all.iter().map(|v| (v * HALO_STRENGTH).min(1.0)).collect()
}

/// A picture of this width, blurred up to `reach` texels away.
pub(crate) fn blurred(inside: &[f32], width: usize, reach: usize, sigma: f32) -> Vec<f32> {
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
    blur(&rows, width, &|i| (i / width, height))
}

/// Texels of [`lettering`] for one pixel of the layout.
pub(crate) const LETTERING_SCALE: usize = 2;
/// The room around its letters, in pixels of the layout.
pub(crate) const LETTERING_MARGIN: f32 = 4.0;
const LETTERING_HEIGHT: usize = 24;

/// White, slanted letters with a black edge, like the words in the pictures of
/// the game's training panel. The capitals are in the middle of the height. The
/// proportions are measured there.
pub(crate) fn lettering(text: &str) -> RgbaImage {
    const SIZE: f32 = 13.6;
    const WIDTH: f32 = 1.2;
    const SLANT: f32 = 0.2;
    /// The strokes are this much thicker on each side.
    const BOLD: f32 = 0.5;
    const EDGE: f32 = 0.8;
    const EDGE_STRENGTH: f32 = 4.0;
    /// The letters are drawn this much larger and then averaged.
    const FINE: usize = 4;

    let font = Font::from_bytes(FONT, FontSettings::default()).expect("the font is readable");
    let fine = (LETTERING_SCALE * FINE) as f32;
    let size = SIZE * fine;
    let letters: Vec<_> = text.chars().map(|c| font.rasterize(c, size)).collect();
    let advance: f32 = letters.iter().map(|(m, _)| m.advance_width).sum();
    let slanted = SLANT * CAPITALS * SIZE;
    let long = advance * WIDTH / fine + slanted + 2.0 * LETTERING_MARGIN;
    let width = long.ceil() as usize * LETTERING_SCALE;
    let height = LETTERING_HEIGHT * LETTERING_SCALE;

    // The capitals stand on this line, in fine texels like all that follows.
    let line = (LETTERING_HEIGHT as f32 + CAPITALS * SIZE) / 2.0 * fine;
    let mut covered = vec![0.0; width * height];
    let bold = BOLD * fine;
    let reach = bold.ceil() as i32;
    let around: Vec<[f32; 2]> = (-reach..=reach)
        .flat_map(|y| (-reach..=reach).map(move |x| [x as f32, y as f32]))
        .filter(|[x, y]| x.hypot(*y) <= bold)
        .collect();
    let share = 1.0 / (255 * FINE * FINE) as f32;
    let mut start = LETTERING_MARGIN * fine;
    for (metrics, letter) in &letters {
        let (left, top) = (
            metrics.xmin as f32,
            metrics.ymin as f32 + metrics.height as f32,
        );
        // How much the letter covers at this place of the picture.
        let inside = |x: f32, y: f32| {
            let up = line - y;
            let column = ((x - start - SLANT * up) / WIDTH - left).floor();
            let row = (top - up).floor();
            let is_in = (0.0..metrics.width as f32).contains(&column)
                && (0.0..metrics.height as f32).contains(&row);
            if is_in {
                letter[row as usize * metrics.width + column as usize]
            } else {
                0
            }
        };
        let end = start + metrics.advance_width * WIDTH;
        let spread = slanted * fine + fine;
        let columns = (start - spread).max(0.0) as usize..(end + spread) as usize;
        for y in 0..height * FINE {
            for x in columns.clone().take_while(|x| *x < width * FINE) {
                let most = around
                    .iter()
                    .map(|[dx, dy]| inside(x as f32 + dx, y as f32 + dy))
                    .max();
                covered[y / FINE * width + x / FINE] += f32::from(most.unwrap_or(0)) * share;
            }
        }
        start = end;
    }

    let sigma = EDGE * LETTERING_SCALE as f32;
    let edge = blurred(&covered, width, (3.0 * sigma).ceil() as usize, sigma);
    let texels = covered.iter().zip(edge).flat_map(|(inside, edge)| {
        let inside = inside.min(1.0);
        let edge = (edge * EDGE_STRENGTH).min(1.0);
        let alpha = inside + (1.0 - inside) * edge;
        let white = if alpha > 0.0 { inside / alpha } else { 0.0 };
        [white, white, white, alpha].map(|v| (v * 255.0).round() as u8)
    });
    RgbaImage {
        width: width as u32,
        height: height as u32,
        mips: vec![texels.collect()],
    }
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
            assert!(font.faces[0].font.has_glyph(c), "{c}");
        }
    }

    #[test]
    fn an_own_font_draws_its_letters() {
        let own = HudFont::with_own(FONT).unwrap();
        let built_in = HudFont::new();
        // The same font, but without the stretching.
        let widths = (own.width("Kame", 100), built_in.width("Kame", 100));
        assert!((widths.0 * STRETCH / widths.1 - 1.0).abs() < 0.01);
        assert_eq!(own.faces.len(), 2);
        assert!(HudFont::with_own(b"not a font").is_err());
    }
}

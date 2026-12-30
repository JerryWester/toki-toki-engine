//! The golden titles of the menus, such as "Options".
//!
//! The game has a picture of each title. The engine draws them with a font of
//! its own instead, so that it can also show titles that the game lacks. Its
//! letters are redrawn from those pictures; the places, colours and the dark
//! light around them are measured there too.

use fontdue::{Font, FontSettings};
use toki_formats::dds::RgbaImage;

use crate::hud_font::blurred;

/// Conton Title Italic, made for this engine. The game's titles show all its
/// letters but the Y, the digits but the 2, and few signs; the others are
/// guesses.
const FONT: &[u8] = include_bytes!("../assets/ContonTitle-Italic.ttf");

pub const OPTIONS: &str = "Options";
pub const MODE_SELECT: &str = "Mode Select";
pub const PARALLEL_QUESTS: &str = "Parallel Quests";
pub const CREATE_CHARACTER: &str = "Create Character";
pub(crate) const RESULTS: &str = "Results";
pub(crate) const SELECT_CHARACTER: &str = "Select Character";
pub(crate) const SELECT_STAGE: &str = "Select Stage";

/// The size of a title's picture on the layout, the same as in the game.
pub(crate) const SIZE: [f32; 2] = [512.0, 52.0];

/// Texels for one pixel of the layout. The game has 1.5. There are no smaller
/// versions of the picture, so that much more would flicker on small screens.
const SCALE: usize = 2;
/// The letters are drawn this much larger and then averaged.
const FINE: usize = 4;

/// The font size, where the first letter starts and the line it stands on, in
/// pixels of the layout.
const FONT_SIZE: f32 = 38.38;
const START: f32 = 9.07;
const BASELINE: f32 = 36.27;

/// Heights over the line, and the colours there.
const GOLD: [(f32, [f32; 3]); 7] = [
    (26.9, [255.0, 254.0, 251.0]),
    (23.3, [255.0, 252.0, 244.0]),
    (19.3, [255.0, 246.0, 227.0]),
    (13.3, [255.0, 237.0, 191.0]),
    (7.3, [255.0, 228.0, 154.0]),
    (3.3, [255.0, 221.0, 133.0]),
    (-8.0, [255.0, 216.0, 110.0]),
];

/// How far the dark light around the letters spreads, and how strong it is.
const GLOW: f32 = 2.4;
const GLOW_STRENGTH: f32 = 1.3;

/// The colour at this height over the line.
fn gold(height: f32) -> [f32; 3] {
    let below = GOLD.iter().position(|(at, _)| *at <= height);
    match below {
        Some(0) => GOLD[0].1,
        None => GOLD[GOLD.len() - 1].1,
        Some(i) => {
            let ((from, a), (to, b)) = (GOLD[i - 1], GOLD[i]);
            let share = (from - height) / (from - to);
            std::array::from_fn(|c| a[c] + (b[c] - a[c]) * share)
        }
    }
}

/// How much of each texel the letters cover.
fn coverage(text: &str, [width, height]: [usize; 2]) -> Vec<f32> {
    let font = Font::from_bytes(FONT, FontSettings::default()).expect("the font is readable");
    let fine = (SCALE * FINE) as f32;
    let size = FONT_SIZE * fine;
    let baseline = (BASELINE * fine).round() as i32;
    let mut covered = vec![0.0; width * height];
    let mut place = START * fine;
    let mut last = None;
    for c in text.chars() {
        let kern = last.and_then(|last| font.horizontal_kern(last, c, size));
        place += kern.unwrap_or(0.0);
        let (metrics, letter) = font.rasterize(c, size);
        let left = place.round() as i32 + metrics.xmin;
        let top = baseline - metrics.ymin - metrics.height as i32;
        for (i, inside) in letter.iter().enumerate() {
            let x = left + (i % metrics.width) as i32;
            let y = top + (i / metrics.width) as i32;
            let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
                continue;
            };
            let (x, y) = (x / FINE, y / FINE);
            if x < width && y < height {
                covered[y * width + x] += f32::from(*inside) / 255.0 / (FINE * FINE) as f32;
            }
        }
        place += metrics.advance_width;
        last = Some(c);
    }
    covered.iter_mut().for_each(|v| *v = v.min(1.0));
    covered
}

/// The title's picture, [`SIZE`] large on the layout.
pub(crate) fn picture(text: &str) -> RgbaImage {
    let [width, height] = SIZE.map(|v| v as usize * SCALE);
    let covered = coverage(text, [width, height]);
    let sigma = GLOW * SCALE as f32;
    let glow = blurred(&covered, width, (3.0 * sigma).ceil() as usize, sigma);
    let texels = covered
        .iter()
        .zip(glow)
        .enumerate()
        .flat_map(|(i, (&c, glow))| {
            let line = (i / width) as f32 + 0.5;
            let glow = (glow * GLOW_STRENGTH).min(1.0);
            let alpha = c + (1.0 - c) * glow;
            // The light is black, so it only darkens the gold's edge.
            let share = if alpha > 0.0 { c / alpha } else { 0.0 };
            let [r, g, b] = gold(BASELINE - line / SCALE as f32).map(|v| v * share);
            [r, g, b, alpha * 255.0].map(|v| v.round() as u8)
        });
    RgbaImage {
        width: width as u32,
        height: height as u32,
        mips: vec![texels.collect()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The columns of the layout that the letters cover.
    fn columns(text: &str) -> [f32; 2] {
        let size = SIZE.map(|v| v as usize * SCALE);
        let covered = coverage(text, size);
        let is_covered = |x: &usize| (0..size[1]).any(|y| covered[y * size[0] + x] > 0.5);
        let first = (0..size[0]).find(is_covered).unwrap();
        let last = (0..size[0]).rfind(is_covered).unwrap();
        [first, last + 1].map(|x| x as f32 / SCALE as f32)
    }

    #[test]
    fn titles_are_as_wide_as_the_games() {
        // Measured in `CMNTITLE_en.iggytex` and `CMNTITLE_BATTLE_en.iggytex`.
        for (text, from, to) in [
            (OPTIONS, 10.0, 155.3),
            (SELECT_CHARACTER, 10.0, 342.7),
            (SELECT_STAGE, 10.0, 258.0),
        ] {
            let [left, right] = columns(text);
            assert!((left - from).abs() < 1.5, "{text}: {left}");
            assert!((right - to).abs() < 2.5, "{text}: {right}");
        }
    }

    #[test]
    fn letters_are_golden_on_a_dark_light() {
        let image = picture("I");
        // One line of texels, half way up the letter.
        let row = 23 * SCALE * image.width as usize * 4;
        let row = &image.mips[0][row..row + image.width as usize * 4];
        let texels: Vec<[u8; 4]> = row.chunks(4).map(|t| t.try_into().unwrap()).collect();
        let is_letter = |t: &[u8; 4]| t[0] == 255 && t[3] == 255;
        let [r, g, b, _] = *texels.iter().find(|t| is_letter(t)).unwrap();
        assert!(b < g && g < r);
        let right = texels.iter().rposition(is_letter).unwrap();
        let [r, _, _, alpha] = texels[right + 2 * SCALE];
        assert!(r < 40 && (20..200).contains(&alpha), "{r} {alpha}");
        assert_eq!(texels[200 * SCALE][3], 0);
    }

    #[test]
    fn the_font_has_all_letters() {
        let font = Font::from_bytes(FONT, FontSettings::default()).unwrap();
        for c in ('A'..='Z').chain('a'..='z').chain('0'..='9') {
            assert!(font.has_glyph(c), "{c}");
        }
        assert!(font.horizontal_kern('V', 'o', 100.0).unwrap() < 0.0);
    }
}

//! Pictures of the grip buttons, which the game has none of. They are drawn
//! for the engine: see `assets/buttons/README.md`.

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_sim::input::pad;

/// Each button, the number of its picture, its name and the file. The game's own
/// pictures end at 411 (`kb_411_int.dds`).
const GRIPS: [(u32, u16, &str, &[u8]); 4] = [
    (
        pad::L4,
        412,
        "L4",
        include_bytes!("../assets/buttons/l4.dds"),
    ),
    (
        pad::R4,
        413,
        "R4",
        include_bytes!("../assets/buttons/r4.dds"),
    ),
    (
        pad::L5,
        414,
        "L5",
        include_bytes!("../assets/buttons/l5.dds"),
    ),
    (
        pad::R5,
        415,
        "R5",
        include_bytes!("../assets/buttons/r5.dds"),
    ),
];

/// The number of this button's picture in the menu, if it is a grip button.
pub fn number(button: u32) -> Option<u16> {
    let grip = GRIPS.iter().find(|(b, ..)| *b == button);
    grip.map(|&(_, number, ..)| number)
}

pub(crate) fn name(button: u32) -> Option<&'static str> {
    let grip = GRIPS.iter().find(|(b, ..)| *b == button);
    grip.map(|&(_, _, name, _)| name)
}

/// Each grip button with the number of its picture and the picture.
pub(crate) fn all() -> impl Iterator<Item = (u32, u16, RgbaImage)> {
    GRIPS.iter().map(|&(button, number, _, file)| {
        let image = decode_dds(file).expect("our own files are valid");
        (button, number, image)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pictures_are_like_the_games() {
        for (_, number, image) in all() {
            assert_eq!((image.width, image.height), (48, 48), "{number}");
            let pixels = image.mips[0].as_chunks::<4>().0;
            let alpha = |x: usize, y: usize| pixels[y * 48 + x][3];
            assert_eq!(alpha(0, 0), 0, "{number}");
            // The skill list cuts these rows off.
            assert!((0..48).all(|x| (44..48).all(|y| alpha(x, y) == 0)));
            assert!(pixels.contains(&[255; 4]), "{number}");
        }
    }
}

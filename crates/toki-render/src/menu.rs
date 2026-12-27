//! A menu over the finished frame: a panel with a list of items, one of them
//! selected.
//!
//! Drawn with the game's own art ([`MenuArt`]). The game's menus are `.iggy`
//! movies, which the engine can't play; the places, sizes and tints were read
//! from the movie of its pause menu (`POPUP_PAUSE.iggy`), and the parts of the
//! pictures that stretch from `CMN_MENU_BATTLE.iggy`. Without the art, the
//! engine draws plain boxes with about the same places and colours.

use std::f32::consts::TAU;

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Blend, Sprite};
use toki_formats::iggytex::iggytex_textures;

use crate::hud::{Align, HudPlace, HudText, LAYOUT_WIDTH, Side, WHITE, layout_scale, to_screen};
use crate::sprite::SpritePass;

/// In pixels of the game's layout.
const ITEM_WIDTH: f32 = 352.0;
const ITEM_HEIGHT: f32 = 33.0;
/// From one item to the next.
const ITEM_STEP: f32 = 34.0;
/// Between the items and the edge of the panel, at the sides and above.
const PADDING: [f32; 2] = [17.0, 33.0];
const BORDER: f32 = 3.0;
/// How far the light around the panel reaches, and in how many steps.
const GLOW: f32 = 9.0;
const GLOW_STEPS: u8 = 3;
/// The corners that are cut off the panel and the items.
const PANEL_CUT: f32 = 22.0;
const ITEM_CUT: f32 = 6.0;
const TEXT_SIZE: f32 = 21.0;
const HINT_SIZE: f32 = 18.0;
/// The middle of the layout, where the panel is.
const MIDDLE: [f32; 2] = [640.0, 360.0];

/// Colours from top to bottom, as the game writes them (sRGB).
type Gradient = [[f32; 4]; 2];
const DIM: [f32; 4] = [0.0, 0.0, 0.0, 0.28];
const BORDER_COLOR: [f32; 4] = [0.94, 0.95, 0.86, 1.0];
const GLOW_COLOR: [f32; 4] = [0.75, 0.9, 1.0, 0.18];
const PANEL: Gradient = [[0.25, 0.33, 0.58, 1.0], [0.48, 0.68, 0.92, 1.0]];
const ITEM: Gradient = [[0.16, 0.27, 0.43, 1.0], [0.25, 0.41, 0.6, 1.0]];
const SELECTED: Gradient = [[0.95, 0.82, 0.52, 1.0], [0.88, 0.7, 0.38, 1.0]];
const SELECTED_TEXT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// The text of an item that can't be used now.
const OFF_TEXT: [f32; 4] = [1.0, 1.0, 1.0, 0.5];

/// The window's picture is this wide and tall. Only its middle, between these
/// two places, stretches.
const WINDOW_SIZE: f32 = 512.0;
const WINDOW_STRETCH: [f32; 2] = [192.0, 320.0];
/// The size of the window: its width, its height without items, and what each
/// item adds.
const WINDOW_WIDTH: f32 = 474.0;
const WINDOW_HEIGHT: f32 = 350.0;

/// The pictures of the items are this wide and tall, and only the middle
/// stretches sideways.
const PLATE_SIZE: f32 = 64.0;
const PLATE_STRETCH: [f32; 2] = [16.0, 48.0];
/// With the empty edges of the picture.
const PLATE_WIDTH: f32 = 360.0;

/// What is added to the selected item goes from the first of these to the
/// second and back in this many seconds.
const PULSE: [[f32; 4]; 2] = [
    [1.0, 143.0 / 255.0, 0.0, 0.8],
    [1.0, 162.0 / 255.0, 0.0, 0.99],
];
const PULSE_SECONDS: f32 = 0.8;

/// The middle of the line of hints (`BTNGUIDE.iggy`), where its last letter
/// ends, and the gaps around the buttons (measured in footage).
const HINTS_Y: f32 = 669.5;
const HINTS_END: f32 = 1124.0;
const BUTTON_TO_TEXT: f32 = 20.0;
const TEXT_TO_BUTTON: f32 = 27.0;
/// A button's picture, and how far its middle is from that of the button.
const BUTTON_SIZE: f32 = 36.0;
const BUTTON_OFFSET: f32 = 1.5;
/// The strip behind the hints. The round end of its picture keeps its size, and
/// the rest stretches to the edge of the screen.
const STRIP_SIZE: [f32; 2] = [128.0, 64.0];
const STRIP_END: f32 = 64.0;
/// From the left of the strip's picture to the first button.
const STRIP_TO_BUTTON: f32 = 89.5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuItem {
    pub label: &'static str,
    /// Whether it can be used now.
    pub is_on: bool,
}

/// What a menu shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Menu {
    pub items: Vec<MenuItem>,
    pub selected: usize,
    /// What the buttons do, at the bottom right.
    pub hints: Vec<Hint>,
}

/// What a button of the menu does. They show the Xbox pad's buttons, whichever
/// device is used: Jerry wants players to choose the pictures later, not the
/// last used device as in the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    Confirm,
    Return,
}

impl Hint {
    fn label(self) -> &'static str {
        match self {
            Self::Confirm => "Confirm",
            Self::Return => "Return",
        }
    }

    fn button(self) -> &'static str {
        match self {
            Self::Confirm => "A",
            Self::Return => "B",
        }
    }

    fn texture(self) -> usize {
        match self {
            Self::Confirm => BUTTON_A,
            Self::Return => BUTTON_B,
        }
    }
}

/// A hint, and where the middle of its button and its text go on the layout.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedHint {
    hint: Hint,
    button: f32,
    text: f32,
}

/// The game's pictures of a window with a list.
#[derive(Debug, Clone)]
pub struct MenuArt {
    /// In the order of the constants from [`WINDOW`] to [`BUTTON_B`].
    textures: [RgbaImage; 6],
}

const WINDOW: usize = 0;
/// The upper half is an item's plate.
const PLATE: usize = 1;
/// What is added to the plate of the selected item, without a colour.
const SELECTED_PLATE: usize = 2;
const STRIP: usize = 3;
const BUTTON_A: usize = 4;
const BUTTON_B: usize = 5;

impl MenuArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 3] = [
        "data/ui/iggy/CMN_MENU_BATTLE_en.iggytex",
        "data/ui/iggy/BTNGUIDE.iggytex",
        "data/ui/sprite/COMMAND_en.emb",
    ];
    /// `cmn_plt_window01_s`, `cmn_btn01` and `cmn_btn02` in the first file.
    const MENU_TEXTURES: [usize; 3] = [24, 2, 3];
    /// The Xbox pad's A and B in the last file.
    const BUTTONS: [&'static str; 2] = ["kb_400_int.dds", "kb_401_int.dds"];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(menu: &[u8], guide: &[u8], command: &[u8]) -> Result<Self, String> {
        let [window, plate, selected] = movie_textures(menu, Self::MENU_TEXTURES)
            .map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        let [strip] = movie_textures(guide, [0]).map_err(|e| format!("{}: {e}", Self::PATHS[1]))?;
        let failed = |e: String| format!("{}: {e}", Self::PATHS[2]);
        let command = Emb::parse(command).map_err(|e| failed(e.to_string()))?;
        let button = |name: &str| {
            let entry = (command.entries.iter()).find(|entry| entry.name.as_deref() == Some(name));
            let entry = entry.ok_or_else(|| failed(format!("no texture {name}")))?;
            decode_dds(&entry.data).map_err(|e| failed(e.to_string()))
        };
        let [a, b] = Self::BUTTONS.map(button);
        Ok(Self {
            textures: [window, plate, selected, strip, a?, b?],
        })
    }
}

/// These textures of an `.iggytex` file.
fn movie_textures<const N: usize>(
    iggytex: &[u8],
    indices: [usize; N],
) -> Result<[RgbaImage; N], String> {
    let files = iggytex_textures(iggytex).map_err(|e| e.to_string())?;
    let textures = indices.map(|index| {
        let file = files.get(index).ok_or(format!("no texture {index}"))?;
        let image = decode_dds(file).map_err(|e| e.to_string())?;
        Ok(with_straight_alpha(image))
    });
    let textures = textures.into_iter().collect::<Result<Vec<_>, String>>()?;
    textures.try_into().map_err(|_| unreachable!())
}

/// The colours in the movies' textures are already multiplied by their alpha
/// (found by comparing the window with footage), and [`SpritePass`] does that
/// itself.
fn with_straight_alpha(mut image: RgbaImage) -> RgbaImage {
    for mip in &mut image.mips {
        for [r, g, b, alpha] in mip.as_chunks_mut::<4>().0 {
            let alpha = u32::from(*alpha).max(1);
            for channel in [r, g, b] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
    image
}

/// Left, top, right and bottom.
type Rect = [f32; 4];

/// Item `index` of `count`, in pixels of the layout.
fn item_rect(index: usize, count: usize) -> Rect {
    let left = MIDDLE[0] - ITEM_WIDTH / 2.0;
    let top = MIDDLE[1] - count as f32 * ITEM_STEP / 2.0 + index as f32 * ITEM_STEP;
    [left, top, left + ITEM_WIDTH, top + ITEM_HEIGHT]
}

/// The item of a menu with `count` items at this place of a screen of `size`
/// pixels.
pub fn item_at(count: usize, [x, y]: [f32; 2], size: (u32, u32)) -> Option<usize> {
    (0..count).find(|&index| {
        let [left, top, right, _] = item_rect(index, count);
        let [left, top] = to_screen([left, top], Side::Center, size);
        // Without the thin gap, so that the cursor is always on an item.
        let bottom = top + ITEM_STEP * layout_scale(size);
        let right = left + (right - item_rect(index, count)[0]) * layout_scale(size);
        (left..right).contains(&x) && (top..bottom).contains(&y)
    })
}

/// Where the cursor goes when a menu with `count` items opens: near the end
/// of item `index`, beside its text.
pub fn cursor_place(index: usize, count: usize, size: (u32, u32)) -> [f32; 2] {
    let [_, top, right, bottom] = item_rect(index, count);
    to_screen(
        [right - ITEM_HEIGHT, (top + bottom) / 2.0],
        Side::Center,
        size,
    )
}

fn grown([left, top, right, bottom]: Rect, by: [f32; 2]) -> Rect {
    [left - by[0], top - by[1], right + by[0], bottom + by[1]]
}

fn quad(corners: [[f32; 2]; 4], colors: [[f32; 4]; 4]) -> Sprite {
    Sprite {
        corners,
        z: 0.0,
        texture: None,
        uv: [0.0, 0.0, 1.0, 1.0],
        clamp: [true; 2],
        point: false,
        colors,
        fade: [0.0; 4],
        blend: Blend::Alpha,
    }
}

/// A rectangle without its top right and bottom left corners.
fn cut_box(rect: Rect, cut: f32, [from, to]: Gradient, size: (u32, u32)) -> [Sprite; 2] {
    let [left, top, right, bottom] = rect;
    let color = |y: f32| {
        let share = (y - top) / (bottom - top);
        std::array::from_fn(|i| from[i] + (to[i] - from[i]) * share)
    };
    let part = |corners: [[f32; 2]; 4]| {
        quad(
            corners.map(|c| to_screen(c, Side::Center, size)),
            corners.map(|[_, y]| color(y)),
        )
    };
    let (left_end, right_end) = ([left, bottom - cut], [right, top + cut]);
    [
        part([[left, top], [right - cut, top], left_end, right_end]),
        part([left_end, right_end, [left + cut, bottom], [right, bottom]]),
    ]
}

/// Where the parts of a stretched picture begin and end along one axis: places
/// on the layout and shares of the picture. The ends keep their size.
fn stretched(from: f32, length: f32, picture: f32, [a, b]: [f32; 2]) -> [(f32, f32); 4] {
    let to = from + length;
    [
        (from, 0.0),
        (from + a, a / picture),
        (to - (picture - b), b / picture),
        (to, 1.0),
    ]
}

/// A picture whose columns and rows are at these places ([`stretched`]).
fn picture(
    texture: usize,
    columns: &[(f32, f32)],
    rows: &[(f32, f32)],
    side: Side,
    size: (u32, u32),
) -> Vec<Sprite> {
    let mut sprites = Vec::new();
    for row in rows.windows(2) {
        let [(top, v0), (bottom, v1)] = [row[0], row[1]];
        for column in columns.windows(2) {
            let [(left, u0), (right, u1)] = [column[0], column[1]];
            let corners = [[left, top], [right, top], [left, bottom], [right, bottom]];
            let corners = corners.map(|c| to_screen(c, side, size));
            sprites.push(Sprite {
                texture: Some(texture),
                uv: [u0, v0, u1, v1],
                ..quad(corners, [WHITE; 4])
            });
        }
    }
    sprites
}

/// The strip behind the hints, and their buttons.
fn hint_sprites(hints: &[PlacedHint], size: (u32, u32)) -> Vec<Sprite> {
    let Some(first) = hints.first() else {
        return vec![];
    };
    let left = first.button - STRIP_TO_BUTTON;
    let [width, height] = STRIP_SIZE;
    // The picture's last pixels stay out, as they fade into its edge.
    let columns = [
        (left, 0.0),
        (left + STRIP_END, STRIP_END / width),
        (LAYOUT_WIDTH, 0.95),
    ];
    let row = |y: f32, height: f32| [(y - height / 2.0, 0.0), (y + height / 2.0, 1.0)];
    let mut sprites = picture(STRIP, &columns, &row(HINTS_Y, height), Side::Right, size);
    for placed in hints {
        let column = row(placed.button + BUTTON_OFFSET, BUTTON_SIZE);
        let row = row(HINTS_Y + BUTTON_OFFSET, BUTTON_SIZE);
        let texture = placed.hint.texture();
        sprites.extend(picture(texture, &column, &row, Side::Right, size));
    }
    sprites
}

/// What is added to the selected item this long after it was selected.
fn pulse(seconds: f32) -> [f32; 4] {
    let share = 0.5 - 0.5 * (seconds / PULSE_SECONDS * TAU).cos();
    std::array::from_fn(|i| PULSE[0][i] + (PULSE[1][i] - PULSE[0][i]) * share)
}

fn dim((width, height): (u32, u32)) -> Sprite {
    let (width, height) = (width as f32, height as f32);
    let screen = [[0.0, 0.0], [width, 0.0], [0.0, height], [width, height]];
    quad(screen, [DIM; 4])
}

impl Menu {
    /// Where the hints go. `width` says how wide a line of a size is.
    pub fn place_hints(&self, width: impl Fn(&str, f32) -> f32) -> Vec<PlacedHint> {
        let mut end = HINTS_END;
        let place = |&hint: &Hint| {
            let text = end - width(hint.label(), TEXT_SIZE);
            let button = text - BUTTON_TO_TEXT;
            end = button - TEXT_TO_BUTTON;
            PlacedHint { hint, button, text }
        };
        let mut hints: Vec<_> = self.hints.iter().rev().map(place).collect();
        hints.reverse();
        hints
    }

    /// Drawn with [`MenuArt`], `seconds` after the item was selected.
    fn art_sprites(&self, size: (u32, u32), seconds: f32) -> Vec<Sprite> {
        let count = self.items.len();
        let height = WINDOW_HEIGHT + count as f32 * ITEM_STEP;
        let [columns, rows] = [(MIDDLE[0], WINDOW_WIDTH), (MIDDLE[1], height)]
            .map(|(middle, l)| stretched(middle - l / 2.0, l, WINDOW_SIZE, WINDOW_STRETCH));
        let mut sprites = vec![dim(size)];
        sprites.extend(picture(WINDOW, &columns, &rows, Side::Center, size));

        let left = MIDDLE[0] - PLATE_WIDTH / 2.0;
        let columns = stretched(left, PLATE_WIDTH, PLATE_SIZE, PLATE_STRETCH);
        for index in 0..count {
            let [_, top, ..] = item_rect(index, count);
            let top = top + (ITEM_STEP - PLATE_SIZE) / 2.0;
            let rows = |end| [(top, 0.0), (top + PLATE_SIZE, end)];
            let part = |texture, end| picture(texture, &columns, &rows(end), Side::Center, size);
            sprites.extend(part(PLATE, 0.5));
            if index == self.selected {
                let [r, g, b, a] = pulse(seconds);
                let light = part(SELECTED_PLATE, 1.0);
                sprites.extend(light.into_iter().map(|sprite| Sprite {
                    colors: [[1.0, 1.0, 1.0, a]; 4],
                    fade: [r, g, b, 1.0],
                    blend: Blend::Add,
                    ..sprite
                }));
            }
        }
        sprites
    }

    /// Drawn without the game's art.
    fn plain_sprites(&self, size: (u32, u32)) -> Vec<Sprite> {
        let count = self.items.len();
        let [left, top, ..] = item_rect(0, count);
        let [_, _, right, bottom] = item_rect(count.saturating_sub(1), count);
        let panel = grown([left, top, right, bottom], PADDING);
        let border = grown(panel, [BORDER; 2]);

        let mut sprites = vec![dim(size)];
        for step in (1..=GLOW_STEPS).rev() {
            let reach = GLOW * f32::from(step) / f32::from(GLOW_STEPS);
            let glow = grown(border, [reach; 2]);
            sprites.extend(cut_box(glow, PANEL_CUT, [GLOW_COLOR; 2], size));
        }
        sprites.extend(cut_box(border, PANEL_CUT, [BORDER_COLOR; 2], size));
        sprites.extend(cut_box(panel, PANEL_CUT, PANEL, size));
        for index in 0..count {
            let colors = if index == self.selected {
                SELECTED
            } else {
                ITEM
            };
            sprites.extend(cut_box(item_rect(index, count), ITEM_CUT, colors, size));
        }
        sprites
    }

    fn text(&self, hints: &[PlacedHint], has_art: bool) -> Vec<HudText> {
        let count = self.items.len();
        let items = self.items.iter().enumerate().map(|(index, item)| {
            let [_, top, _, bottom] = item_rect(index, count);
            HudText {
                place: HudPlace::Layout {
                    side: Side::Center,
                    x: MIDDLE[0],
                    y: (top + bottom) / 2.0,
                    align: Align::Center,
                },
                lines: vec![item.label.to_owned()],
                size: TEXT_SIZE,
                color: match (item.is_on, index == self.selected) {
                    (false, _) => OFF_TEXT,
                    (true, true) => SELECTED_TEXT,
                    (true, false) => WHITE,
                },
                has_outline: false,
            }
        });
        if has_art {
            let hints = hints.iter().map(|placed| HudText {
                place: HudPlace::Layout {
                    side: Side::Right,
                    x: placed.text,
                    y: HINTS_Y,
                    align: Align::Left,
                },
                lines: vec![placed.hint.label().to_owned()],
                size: TEXT_SIZE,
                color: WHITE,
                has_outline: false,
            });
            return items.chain(hints).collect();
        }
        let hints = self.hints.iter();
        let hints = hints.map(|hint| format!("{}: {}", hint.button(), hint.label()));
        let hints = HudText {
            place: HudPlace::BottomRight,
            lines: vec![hints.collect::<Vec<_>>().join("    ")],
            size: HINT_SIZE,
            color: WHITE,
            has_outline: true,
        };
        items.chain([hints]).collect()
    }
}

/// Draws a [`Menu`] over a finished frame.
pub struct MenuPass {
    sprites: SpritePass,
    has_art: bool,
    /// The selected item, and when it was first drawn as that.
    selected: Option<(usize, f32)>,
}

impl MenuPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        art: Option<&MenuArt>,
    ) -> Self {
        let textures = art.map_or(&[][..], |art| &art.textures);
        Self {
            sprites: SpritePass::new(device, queue, format, textures),
            has_art: art.is_some(),
            selected: None,
        }
    }

    /// Draws everything but the text, which it returns. `seconds` is a clock
    /// that also runs while the battle is paused, and `hints` come from
    /// [`Menu::place_hints`].
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        menu: &Menu,
        hints: &[PlacedHint],
        seconds: f32,
    ) -> Vec<HudText> {
        let since = match self.selected {
            Some((item, since)) if item == menu.selected => since,
            _ => seconds,
        };
        self.selected = Some((menu.selected, since));
        let sprites = if self.has_art {
            let mut sprites = menu.art_sprites(size, seconds - since);
            sprites.extend(hint_sprites(hints, size));
            sprites
        } else {
            menu.plain_sprites(size)
        };
        (self.sprites).draw(device, queue, encoder, target, size, &sprites);
        menu.text(hints, self.has_art)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_item_under_the_cursor_at_every_size() {
        for size in [(640, 360), (1280, 720), (2560, 1080), (1024, 1024)] {
            for index in 0..3 {
                let place = cursor_place(index, 3, size);
                assert_eq!(item_at(3, place, size), Some(index), "{size:?}");
            }
            let (width, height) = (size.0 as f32, size.1 as f32);
            assert_eq!(item_at(3, [width / 2.0, height / 2.0], size), Some(1));
            assert_eq!(item_at(3, [1.0, height / 2.0], size), None);
            assert_eq!(item_at(3, [width / 2.0, 1.0], size), None);
        }
    }

    #[test]
    fn items_have_no_gap_between_them() {
        let size = (1280, 720);
        let [_, top, _, _] = item_rect(0, 3);
        let mut last = 0;
        for y in 0..(3.0 * ITEM_STEP) as u32 {
            let item = item_at(3, [640.0, top + y as f32], size).unwrap();
            assert!(item == last || item == last + 1);
            last = item;
        }
        assert_eq!(last, 2);
    }

    #[test]
    fn the_menu_is_in_the_middle() {
        let item = |label| MenuItem { label, is_on: true };
        let menu = Menu {
            items: vec![item("One"), item("Two")],
            selected: 0,
            hints: vec![],
        };
        for size in [(1280, 720), (3440, 1440), (1024, 1024)] {
            for sprites in [menu.plain_sprites(size), menu.art_sprites(size, 0.0)] {
                for (i, middle) in [size.0, size.1].into_iter().enumerate() {
                    // The first one covers the screen.
                    let all = sprites[1..].iter().flat_map(|s| s.corners).map(|c| c[i]);
                    let low = all.clone().fold(f32::MAX, f32::min);
                    let high = all.fold(f32::MIN, f32::max);
                    assert!((low + high - middle as f32).abs() < 3.0, "{size:?}");
                }
            }
        }
    }

    #[test]
    fn only_the_middle_of_a_picture_stretches() {
        let parts = stretched(100.0, 474.0, WINDOW_SIZE, WINDOW_STRETCH);
        assert_eq!(parts[1], (292.0, 0.375));
        assert_eq!(parts[2], (382.0, 0.625));
        assert_eq!(parts[3], (574.0, 1.0));
    }

    #[test]
    fn hints_end_at_the_same_place() {
        let menu = Menu {
            items: vec![],
            selected: 0,
            hints: vec![Hint::Confirm, Hint::Return],
        };
        let width = |line: &str, _| line.len() as f32 * 10.0;
        let [confirm, back] = menu.place_hints(width).try_into().unwrap();
        assert_eq!((confirm.hint, back.hint), (Hint::Confirm, Hint::Return));
        assert_eq!(back.text + 60.0, HINTS_END);
        assert_eq!(confirm.text + 70.0 + TEXT_TO_BUTTON, back.button);
        assert!(confirm.button < confirm.text);

        // The strip reaches the edge of the screen, and nothing is outside.
        let size = (1280, 720);
        let sprites = hint_sprites(&menu.place_hints(width), size);
        let right = |s: &Sprite| s.corners.map(|c| c[0]).into_iter().fold(0.0, f32::max);
        assert_eq!(sprites.iter().map(right).fold(0.0, f32::max), 1280.0);
        assert!(hint_sprites(&[], size).is_empty());
    }

    #[test]
    fn colours_lose_their_alpha() {
        let image = RgbaImage {
            width: 2,
            height: 1,
            mips: vec![vec![40, 80, 128, 128, 0, 0, 0, 0]],
        };
        let texels = &with_straight_alpha(image).mips[0];
        assert_eq!(texels[..], [79, 159, 255, 128, 0, 0, 0, 0]);
    }

    #[test]
    fn the_selected_item_pulses() {
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4);
        assert!(near(pulse(0.0), PULSE[0]));
        assert!(near(pulse(PULSE_SECONDS / 2.0), PULSE[1]));
        assert!(near(pulse(PULSE_SECONDS), PULSE[0]));
    }
}

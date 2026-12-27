//! A menu over the finished frame: a panel with a list of items, one of them
//! selected.
//!
//! The engine's own drawing. The game's menus are `.iggy` movies, which it
//! can't play; the places, sizes and colours follow the pause menu of the
//! game's training mode.

use toki_formats::ems::{Blend, Sprite};

use crate::hud::{Align, HudPlace, HudText, Side, WHITE, layout_scale, to_screen};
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
const DIM: [f32; 4] = [0.0, 0.0, 0.0, 0.35];
const BORDER_COLOR: [f32; 4] = [0.94, 0.95, 0.86, 1.0];
const GLOW_COLOR: [f32; 4] = [0.75, 0.9, 1.0, 0.18];
const PANEL: Gradient = [[0.25, 0.33, 0.58, 1.0], [0.48, 0.68, 0.92, 1.0]];
const ITEM: Gradient = [[0.16, 0.27, 0.43, 1.0], [0.25, 0.41, 0.6, 1.0]];
const SELECTED: Gradient = [[0.95, 0.82, 0.52, 1.0], [0.88, 0.7, 0.38, 1.0]];
const SELECTED_TEXT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// The text of an item that can't be used now.
const OFF_TEXT: [f32; 4] = [0.55, 0.62, 0.7, 1.0];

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
    pub hint: &'static str,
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

impl Menu {
    fn sprites(&self, size: (u32, u32)) -> Vec<Sprite> {
        let (width, height) = (size.0 as f32, size.1 as f32);
        let count = self.items.len();
        let [left, top, ..] = item_rect(0, count);
        let [_, _, right, bottom] = item_rect(count.saturating_sub(1), count);
        let panel = grown([left, top, right, bottom], PADDING);
        let border = grown(panel, [BORDER; 2]);

        let screen = [[0.0, 0.0], [width, 0.0], [0.0, height], [width, height]];
        let mut sprites = vec![quad(screen, [DIM; 4])];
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

    fn text(&self) -> Vec<HudText> {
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
        let hint = HudText {
            place: HudPlace::BottomRight,
            lines: vec![self.hint.to_owned()],
            size: HINT_SIZE,
            color: WHITE,
            has_outline: true,
        };
        items.chain([hint]).collect()
    }
}

/// Draws a [`Menu`] over a finished frame.
pub struct MenuPass(SpritePass);

impl MenuPass {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        Self(SpritePass::new(device, queue, format, &[]))
    }

    /// Draws everything but the text, which it returns.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        menu: &Menu,
    ) -> Vec<HudText> {
        let sprites = menu.sprites(size);
        self.0.draw(device, queue, encoder, target, size, &sprites);
        menu.text()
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
            hint: "",
        };
        for size in [(1280, 720), (3440, 1440), (1024, 1024)] {
            // The first one covers the screen.
            for (i, middle) in [size.0, size.1].into_iter().enumerate() {
                let sprites = &menu.sprites(size)[1..];
                let all = sprites.iter().flat_map(|s| s.corners).map(|c| c[i]);
                let low = all.clone().fold(f32::MAX, f32::min);
                let high = all.fold(f32::MIN, f32::max);
                assert!((low + high - middle as f32).abs() < 3.0, "{size:?}");
            }
        }
    }
}

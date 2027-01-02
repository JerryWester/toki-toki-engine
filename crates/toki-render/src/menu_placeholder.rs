//! Pictures in the place of the game's menu art ([`MenuArt::placeholder`]), for
//! the browser version, which shows its first menu before it has any of the
//! game's files. They are drawn by the code below and only share the sizes and
//! the main colours with the game's.
//!
//! [`MenuArt::placeholder`]: crate::menu::MenuArt::placeholder

use fontdue::{Font, FontSettings};
use toki_formats::dds::RgbaImage;

use crate::hud_font;
use crate::menu::{BORDER_COLOR, ITEM, PANEL, PLATE_SIZE, WINDOW_SIZE};

type Color = [f32; 4];
type Point = [f32; 2];
/// How far a place is from the edge of a shape: less than 0 inside.
type Shape<'a> = &'a dyn Fn(Point) -> f32;

const WHITE: Color = [1.0; 4];
const DARK: Color = [0.03, 0.04, 0.07, 1.0];
const CLEAR: Color = [1.0, 1.0, 1.0, 0.0];
const GOLD: Color = [1.0, 0.83, 0.5, 1.0];
const BROWN: Color = [0.36, 0.25, 0.12, 1.0];
/// The top and bottom of an emblem.
const PALE: [Color; 2] = [WHITE, [0.72, 0.77, 0.82, 1.0]];

/// A picture, painted in pixels of the menu's layout.
struct Painting {
    size: [f32; 2],
    /// Texels for one pixel of the layout.
    scale: f32,
    width: usize,
    texels: Vec<Color>,
}

impl Painting {
    fn new(size: [f32; 2], scale: f32) -> Self {
        let [width, height] = size.map(|length| (length * scale).round() as usize);
        Self {
            size,
            scale,
            width,
            texels: vec![CLEAR; width * height],
        }
    }

    /// Lays a colour over every place, with straight alpha.
    fn paint(&mut self, color: impl Fn(Point) -> Color) {
        for (i, under) in self.texels.iter_mut().enumerate() {
            let place = [i % self.width, i / self.width].map(|n| (n as f32 + 0.5) / self.scale);
            let over = color(place);
            let alpha = over[3] + under[3] * (1.0 - over[3]);
            if over[3] <= 0.0 {
                continue;
            }
            for c in 0..3 {
                let below = under[c] * under[3] * (1.0 - over[3]);
                under[c] = (over[c] * over[3] + below) / alpha;
            }
            under[3] = alpha;
        }
    }

    /// Fills a shape with a colour that changes from the top of the picture to
    /// its bottom.
    fn fill(&mut self, shape: impl Fn(Point) -> f32, [from, to]: [Color; 2]) {
        let (scale, height) = (self.scale, self.size[1]);
        self.paint(|[x, y]| {
            let inside = (0.5 - shape([x, y]) * scale).clamp(0.0, 1.0);
            faded(mixed(from, to, y / height), inside)
        });
    }

    /// Draws along the edge of a shape.
    fn outline(&mut self, shape: impl Fn(Point) -> f32, width: f32, color: Color) {
        self.fill(|p| shape(p).abs() - width / 2.0, [color; 2]);
    }

    /// Light around a shape that reaches this far.
    fn glow(&mut self, shape: impl Fn(Point) -> f32, reach: f32, color: Color) {
        self.paint(|p| {
            let share = (1.0 - shape(p).max(0.0) / reach).max(0.0);
            faded(color, share * share)
        });
    }

    /// Writes around a middle.
    fn write(&mut self, text: &str, [x, y]: Point, size: f32, color: Color) {
        let font = Font::from_bytes(hud_font::FONT, FontSettings::default());
        let font = font.expect("the font is readable");
        let size = size * self.scale;
        let letters: Vec<_> = text.chars().map(|c| font.rasterize(c, size)).collect();
        let width: f32 = letters.iter().map(|(m, _)| m.advance_width).sum();
        let height = letters.iter().map(|(m, _)| m.height).max().unwrap_or(0);
        let mut left = x * self.scale - width / 2.0;
        let bottom = y * self.scale + height as f32 / 2.0;
        for (metrics, letter) in letters {
            let from = [
                (left + metrics.xmin as f32).round(),
                (bottom - metrics.ymin as f32 - metrics.height as f32).round(),
            ];
            let scale = self.scale;
            self.paint(|[x, y]| {
                let [x, y] = [x * scale - from[0], y * scale - from[1]];
                let is_in = x >= 0.0 && x < metrics.width as f32 && y >= 0.0;
                let texel = y as usize * metrics.width + x as usize;
                let covered = letter.get(texel).filter(|_| is_in).copied();
                faded(color, f32::from(covered.unwrap_or(0)) / 255.0)
            });
            left += metrics.advance_width;
        }
    }

    fn done(self) -> RgbaImage {
        let texels = self.texels.iter().flatten();
        RgbaImage {
            width: self.width as u32,
            height: (self.texels.len() / self.width) as u32,
            mips: vec![texels.map(|v| (v * 255.0).round() as u8).collect()],
        }
    }
}

fn mixed(from: Color, to: Color, share: f32) -> Color {
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * share.clamp(0.0, 1.0))
}

fn faded([r, g, b, alpha]: Color, by: f32) -> Color {
    [r, g, b, alpha * by]
}

/// A rectangle with its left, top, right and bottom. The corners are round with
/// these radii: left top, right top, right bottom and left bottom.
fn rounded([left, top, right, bottom]: [f32; 4], radii: [f32; 4]) -> impl Fn(Point) -> f32 + Copy {
    let middle = [(left + right) / 2.0, (top + bottom) / 2.0];
    let half = [(right - left) / 2.0, (bottom - top) / 2.0];
    move |[x, y]| {
        let [x, y] = [x - middle[0], y - middle[1]];
        let radius = match (x > 0.0, y > 0.0) {
            (false, false) => radii[0],
            (true, false) => radii[1],
            (true, true) => radii[2],
            (false, true) => radii[3],
        };
        let [dx, dy] = [x.abs() - half[0] + radius, y.abs() - half[1] + radius];
        dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
    }
}

/// A rectangle without its left bottom and right top corner.
fn cut([left, top, right, bottom]: [f32; 4], cut: f32) -> impl Fn(Point) -> f32 + Copy {
    let whole = rounded([left, top, right, bottom], [0.0; 4]);
    move |[x, y]| {
        let lower = (left - x) + (y - bottom) + cut;
        let upper = (x - right) + (top - y) + cut;
        whole([x, y]).max(lower.max(upper) / 2_f32.sqrt())
    }
}

fn disc([x, y]: Point, radius: f32) -> impl Fn(Point) -> f32 + Copy {
    move |p| (p[0] - x).hypot(p[1] - y) - radius
}

/// A line with round ends.
fn stroke(from: Point, to: Point, width: f32) -> impl Fn(Point) -> f32 + Copy {
    let along = [to[0] - from[0], to[1] - from[1]];
    let square = along[0] * along[0] + along[1] * along[1];
    move |p| {
        let at = [p[0] - from[0], p[1] - from[1]];
        let share = ((at[0] * along[0] + at[1] * along[1]) / square).clamp(0.0, 1.0);
        (at[0] - along[0] * share).hypot(at[1] - along[1] * share) - width / 2.0
    }
}

/// The places that are in any of these shapes.
fn union(shapes: &[Shape], p: Point) -> f32 {
    shapes.iter().map(|shape| shape(p)).fold(f32::MAX, f32::min)
}

/// A window with empty edges of this size at the sides and above and below.
fn window([side, above]: [f32; 2]) -> RgbaImage {
    let inset = |by: f32| {
        let [x, y] = [side + by, above + by];
        [x, y, WINDOW_SIZE - x, WINDOW_SIZE - y]
    };
    let radii = |r: f32| [4.0, r, 4.0, r];
    let edge = rounded(inset(0.0), radii(30.0));
    let mut painting = Painting::new([WINDOW_SIZE; 2], 1.0);
    painting.glow(edge, 12.0, [0.8, 0.9, 1.0, 0.7]);
    painting.fill(edge, PANEL.map(|color| faded(color, 0.88)));
    let line = rounded(inset(10.0), radii(22.0));
    painting.outline(line, 1.0, [0.7, 0.9, 1.0, 0.45]);
    painting.outline(edge, 3.0, BORDER_COLOR);
    painting.done()
}

/// Where the plate of an item is in its picture.
const ON_PLATE: [f32; 4] = [4.0, 15.5, PLATE_SIZE - 4.0, 48.5];

fn plate() -> RgbaImage {
    let mut painting = Painting::new([PLATE_SIZE, 2.0 * PLATE_SIZE], 2.0);
    let [left, top, right, bottom] = ON_PLATE;
    let shape = cut(ON_PLATE, 6.0);
    painting.paint(|[x, y]| {
        let share = (y - top) / (bottom - top);
        let inside = (0.5 - shape([x, y]) * 2.0).clamp(0.0, 1.0);
        faded(mixed(ITEM[0], ITEM[1], share), inside)
    });
    painting.outline(shape, 1.0, [0.06, 0.1, 0.2, 0.8]);
    // The light left part of a row with a value, with a slanted end.
    let below = PLATE_SIZE;
    painting.paint(|[x, y]| {
        let y = y - below;
        let slant = x - right + (y - top) * 0.55;
        let inside = (0.5 - shape([x.min((left + right) / 2.0), y]).max(slant) * 2.0).min(1.0);
        faded([0.6, 0.8, 1.0, 0.16], inside.max(0.0))
    });
    painting.done()
}

fn selected_plate() -> RgbaImage {
    let mut painting = Painting::new([PLATE_SIZE; 2], 2.0);
    painting.fill(cut(ON_PLATE, 6.0), [WHITE; 2]);
    painting.done()
}

/// The plate of a mode or a page of the options, with a point at the left and
/// a round end at the right. The colours go from the left to the right.
fn page_plate(colors: [Color; 3], edge: Color) -> RgbaImage {
    let mut painting = Painting::new([412.0, PLATE_SIZE], 2.0);
    let [left, top, right, bottom] = [17.0, 9.0, 398.0, 49.5];
    let round = rounded([left, top, right, bottom], [0.0, 18.0, 18.0, 0.0]);
    let middle = (top + bottom) / 2.0;
    let shape = move |[x, y]: Point| {
        let point = (left - x + (y - middle).abs() * 0.8) / 0.8_f32.hypot(1.0);
        round([x, y]).max(point)
    };
    painting.glow(shape, 5.0, faded(edge, 0.35));
    let scale = painting.scale;
    painting.paint(|[x, y]| {
        let inside = (0.5 - shape([x, y]) * scale).clamp(0.0, 1.0);
        let share = 2.0 * (x - left) / (right - left);
        let color = match share < 1.0 {
            true => mixed(colors[0], colors[1], share),
            false => mixed(colors[1], colors[2], share - 1.0),
        };
        faded(color, inside)
    });
    painting.outline(shape, 2.0, edge);
    painting.done()
}

/// A plate with round ends behind a word.
fn pill(size: [f32; 2], colors: [Color; 2], edge: Color) -> RgbaImage {
    let mut painting = Painting::new(size, 2.0);
    let [width, height] = size;
    let shape = rounded([2.0, 3.0, width - 2.0, height - 3.0], [12.0; 4]);
    painting.fill(shape, colors);
    painting.outline(shape, 1.5, edge);
    painting.done()
}

/// Two arrows that point to the left.
fn arrow() -> RgbaImage {
    let mut painting = Painting::new([64.0; 2], 2.0);
    let chevron = |x: f32| {
        let tip = [x, 32.0];
        let [up, down] = [22.5, 41.5].map(|y| stroke(tip, [x + 7.0, y], 4.0));
        move |p| up(p).min(down(p))
    };
    let (first, second) = (chevron(24.0), chevron(33.5));
    let both = move |p| first(p).min(second(p));
    painting.fill(|p| both(p) - 1.5, [BROWN; 2]);
    painting.fill(both, [[1.0, 0.95, 0.2, 1.0], [1.0, 0.5, 0.0, 1.0]]);
    painting.done()
}

fn tab_buttons() -> RgbaImage {
    let mut painting = Painting::new([128.0, 32.0], 2.0);
    for (name, x) in [("LB", 32.0), ("RB", 96.0)] {
        let shape = rounded([x - 20.0, 5.0, x + 20.0, 27.0], [8.0; 4]);
        painting.fill(shape, [DARK; 2]);
        painting.outline(shape, 1.5, [0.8, 0.8, 0.85, 1.0]);
        painting.write(name, [x, 16.0], 17.0, WHITE);
    }
    painting.done()
}

/// The groove of a scroll bar and its knob.
fn scroll() -> RgbaImage {
    let mut painting = Painting::new([64.0, 128.0], 2.0);
    let groove = rounded([12.0, 6.0, 20.0, 104.0], [4.0; 4]);
    painting.fill(groove, [faded(DARK, 0.6); 2]);
    let knob = rounded([43.0, 3.0, 53.0, 57.0], [5.0; 4]);
    painting.fill(knob, [GOLD; 2]);
    painting.done()
}

/// The dark field behind a list.
fn field() -> RgbaImage {
    let mut painting = Painting::new([32.0; 2], 2.0);
    let shape = rounded([1.0, 1.0, 31.0, 31.0], [8.0; 4]);
    painting.fill(shape, [[0.05, 0.05, 0.2, 1.0]; 2]);
    painting.done()
}

/// The light plate behind a window's name.
fn header() -> RgbaImage {
    let mut painting = Painting::new([512.0, 64.0], 1.5);
    let shape = cut([12.0, 14.0, 500.0, 50.0], 10.0);
    painting.fill(shape, [[0.96, 0.97, 0.98, 1.0], [0.78, 0.83, 0.9, 1.0]]);
    painting.done()
}

/// The strip behind the hints, which begins softly.
fn strip() -> RgbaImage {
    let mut painting = Painting::new([128.0, 64.0], 1.0);
    painting.paint(|[x, y]| {
        let is_in = (14.0 - (y - 32.0).abs()).clamp(0.0, 2.0) / 2.0;
        [0.0, 0.0, 0.0, 0.6 * is_in * (x / 64.0).min(1.0)]
    });
    painting.done()
}

/// Bars of ten and of five parts, each empty and full.
fn bars() -> RgbaImage {
    let [from, to] = [29.0, 229.5];
    let mut painting = Painting::new([256.0, 128.0], 2.0);
    for (row, (parts, is_full)) in [(10, false), (10, true), (5, false), (5, true)]
        .into_iter()
        .enumerate()
    {
        let y = 32.0 * row as f32;
        let step = (to - from) / parts as f32;
        for part in 0..parts {
            let left = from + step * part as f32;
            let shape = rounded([left + 1.5, y + 9.0, left + step - 1.5, y + 23.0], [2.0; 4]);
            let color = match is_full {
                true => [1.0, 0.75, 0.15, 1.0],
                false => [0.3, 0.34, 0.42, 1.0],
            };
            painting.fill(shape, [color; 2]);
        }
    }
    painting.done()
}

/// The circle of light around the emblem of the title.
const EMBLEM_RADIUS: f32 = 75.0;

fn glow_disc() -> RgbaImage {
    let mut painting = Painting::new([512.0; 2], 0.5);
    painting.glow(
        disc([256.0; 2], EMBLEM_RADIUS),
        125.0,
        [0.55, 0.4, 0.2, 0.75],
    );
    painting.done()
}

/// The left top quarter of rings around the right bottom corner.
fn quarter(rings: &[(f32, f32, Color)], gap: f32) -> RgbaImage {
    let mut painting = Painting::new([128.0; 2], 2.0);
    for &(radius, width, color) in rings {
        let edge = disc([128.0; 2], radius);
        painting.fill(
            |[x, y]| {
                let ends = (x - 128.0 + gap).max(y - 128.0 + gap);
                (edge([x, y]).abs() - width / 2.0).max(ends)
            },
            [color; 2],
        );
    }
    painting.done()
}

/// Light that is added to the circle.
fn ring_light() -> RgbaImage {
    let edge = disc([128.0; 2], EMBLEM_RADIUS);
    let mut painting = Painting::new([256.0; 2], 1.0);
    painting.glow(|p| edge(p).abs(), 16.0, [1.0, 0.7, 0.3, 0.55]);
    painting.done()
}

fn emblem_disc() -> RgbaImage {
    let mut painting = Painting::new([256.0; 2], 1.0);
    let shape = disc([128.0; 2], EMBLEM_RADIUS - 8.0);
    painting.fill(shape, [[0.8, 0.72, 0.55, 0.9], [0.4, 0.47, 0.55, 0.9]]);
    painting.done()
}

/// Light in front of a brown edge, like all emblems.
fn emblem(painting: &mut Painting, shape: Shape, middle_y: f32) {
    painting.fill(|p| shape(p) - 3.0, [BROWN; 2]);
    let scale = painting.scale;
    painting.paint(|p| {
        let inside = (0.5 - shape(p) * scale).clamp(0.0, 1.0);
        let share = (p[1] - middle_y) / 90.0 + 0.5;
        faded(mixed(PALE[0], PALE[1], share), inside)
    });
}

/// A cogwheel, for the options.
fn cogwheel() -> RgbaImage {
    let mut painting = Painting::new([256.0; 2], 1.5);
    let shape = disc([128.0; 2], EMBLEM_RADIUS - 8.0);
    painting.fill(shape, [[0.8, 0.72, 0.55, 0.9], [0.4, 0.47, 0.55, 0.9]]);
    let wheel = |[x, y]: Point| {
        let [x, y] = [x - 128.0, y - 128.0];
        let tooth = (y.atan2(x) * 8.0).cos() * 9.0;
        let radius = x.hypot(y);
        (radius - 38.0 - tooth.clamp(-3.0, 4.0)).max(16.0 - radius)
    };
    emblem(&mut painting, &wheel, 128.0);
    painting.done()
}

/// The size of a cell with an emblem, and cells in a row.
const CELL: f32 = 128.0;
const CELLS: usize = 4;

/// Two textures with an emblem in each cell that [`crate::options::Emblem`]
/// uses.
fn emblems() -> [RgbaImage; 2] {
    let sheet = || Painting::new([CELL * CELLS as f32; 2], 1.5);
    let [mut first, mut second] = [sheet(), sheet()];
    let middle = |column: usize, row: usize| [column, row].map(|cell| (cell as f32 + 0.5) * CELL);

    // Somebody who sits with crossed legs.
    let [x, y] = middle(3, 0);
    let head = disc([x, y - 30.0], 13.0);
    let body = stroke([x, y - 4.0], [x, y + 16.0], 28.0);
    let [left, right] = [-1.0, 1.0].map(|side| {
        let arm = stroke([x + side * 14.0, y - 8.0], [x + side * 32.0, y + 14.0], 9.0);
        let leg = stroke(
            [x + side * 36.0, y + 25.0],
            [x - side * 20.0, y + 33.0],
            13.0,
        );
        move |p| arm(p).min(leg(p))
    });
    emblem(&mut first, &|p| union(&[&head, &body, &left, &right], p), y);

    let [x, y] = middle(2, 3);
    let v = [
        [x - 40.0, y - 28.0],
        [x - 22.0, y + 26.0],
        [x - 4.0, y - 28.0],
    ];
    let s = [
        [x + 37.0, y - 15.0],
        [x + 14.0, y - 15.0],
        [x + 14.0, y + 4.0],
        [x + 35.0, y + 8.0],
        [x + 35.0, y + 28.0],
        [x + 8.0, y + 28.0],
    ];
    let lines = |p: Point| {
        let line = |points: &[Point], width| {
            let parts = points.windows(2).map(|w| stroke(w[0], w[1], width)(p));
            parts.fold(f32::MAX, f32::min)
        };
        line(&v, 13.0).min(line(&s, 10.0))
    };
    emblem(&mut first, &lines, y);

    let [x, y] = middle(1, 3);
    let shaft = stroke([x - 34.0, y], [x + 28.0, y], 15.0);
    let [up, down] = [-26.0, 26.0].map(|by| stroke([x + 34.0, y], [x + 8.0, y + by], 15.0));
    emblem(&mut first, &|p| union(&[&shaft, &up, &down], p), y);

    // A sheet with lines.
    let [x, y] = middle(1, 1);
    let page = rounded([x - 30.0, y - 38.0, x + 30.0, y + 38.0], [5.0; 4]);
    emblem(&mut first, &page, y);
    for by in [-20.0, -5.0, 10.0, 25.0] {
        first.fill(
            stroke([x - 18.0, y + by], [x + 18.0, y + by], 4.0),
            [BROWN; 2],
        );
    }

    // Somebody new.
    let [x, y] = middle(2, 2);
    let head = disc([x - 8.0, y - 18.0], 17.0);
    let body = rounded(
        [x - 38.0, y + 6.0, x + 22.0, y + 36.0],
        [26.0, 26.0, 3.0, 3.0],
    );
    let plus = [stroke([x + 20.0, y - 20.0], [x + 44.0, y - 20.0], 8.0), {
        stroke([x + 32.0, y - 32.0], [x + 32.0, y - 8.0], 8.0)
    }];
    emblem(
        &mut first,
        &|p| union(&[&head, &body, &plus[0], &plus[1]], p),
        y,
    );

    let [x, y] = middle(2, 1);
    emblem(&mut first, &disc([x, y], 36.0), y);

    // Three sliders.
    let [x, y] = middle(2, 3);
    let sliders = |p: Point| {
        let slider = |(by, knob): (f32, f32)| {
            let line = stroke([x - 36.0, y + by], [x + 36.0, y + by], 6.0)(p);
            line.min(disc([x + knob, y + by], 10.0)(p))
        };
        let all = [(-24.0, -14.0), (0.0, 18.0), (24.0, -4.0)].map(slider);
        all.into_iter().fold(f32::MAX, f32::min)
    };
    emblem(&mut second, &sliders, y);
    [first.done(), second.done()]
}

/// The engine's own emblems, in cells like the game's: a folder.
pub(crate) fn own_emblems() -> RgbaImage {
    let mut painting = Painting::new([CELL * CELLS as f32; 2], 1.5);
    let [x, y] = [CELL / 2.0; 2];
    let tab = rounded([x - 40.0, y - 32.0, x - 4.0, y], [6.0; 4]);
    let back = rounded([x - 40.0, y - 22.0, x + 34.0, y + 32.0], [6.0; 4]);
    emblem(&mut painting, &|p| tab(p).min(back(p)), y);
    let front = |[px, py]: Point| {
        // Its sides lean to the right.
        let lean = (y + 32.0 - py) * 0.28;
        rounded([x - 40.0, y - 6.0, x + 34.0, y + 32.0], [4.0; 4])([px - lean, py])
    };
    emblem(&mut painting, &front, y);
    painting.done()
}

/// The strip behind the description.
fn guide() -> RgbaImage {
    let mut painting = Painting::new([256.0, 32.0], 1.0);
    painting.paint(|[x, _]| [0.0, 0.0, 0.0, 0.6 * (x.min(256.0 - x) / 100.0).min(1.0)]);
    painting.done()
}

fn check() -> RgbaImage {
    let mut painting = Painting::new([32.0; 2], 2.0);
    let (down, up) = (
        stroke([8.0, 17.0], [14.0, 24.0], 5.0),
        stroke([14.0, 24.0], [26.0, 8.0], 5.0),
    );
    painting.fill(|p| down(p).min(up(p)), [[0.9, 0.2, 0.1, 1.0]; 2]);
    painting.done()
}

/// The window of a question.
fn dialog() -> RgbaImage {
    let mut painting = Painting::new([256.0; 2], 1.0);
    let edge = rounded([24.0, 24.0, 232.0, 232.0], [4.0, 20.0, 4.0, 20.0]);
    painting.glow(edge, 12.0, [1.0, 0.85, 0.5, 0.6]);
    painting.fill(edge, [[0.16, 0.09, 0.04, 0.95], [0.66, 0.44, 0.13, 0.95]]);
    painting.outline(edge, 3.0, [1.0, 0.97, 0.85, 1.0]);
    painting.done()
}

/// The ring of light of a window that waits, its shadow and its outline.
fn wait_ring() -> RgbaImage {
    let mut painting = Painting::new([128.0, 256.0], 2.0);
    let ring = |middle: f32| {
        // As the light on it moves (`BALL` in `dialog.rs`).
        let (sin, cos) = (-23_f32).to_radians().sin_cos();
        move |[x, y]: Point| {
            let [x, y] = [x - 64.0, y - middle];
            let [along, across] = [x * cos + y * sin, y * cos - x * sin];
            ((along / 47.0).hypot(across / 21.0) - 1.0) * 30.0
        }
    };
    painting.outline(ring(35.7), 5.0, [0.5, 0.8, 1.0, 1.0]);
    painting.outline(ring(116.0), 9.0, [0.0, 0.0, 0.0, 0.4]);
    painting.outline(ring(196.4), 1.5, [0.5, 0.8, 1.0, 0.8]);
    painting.done()
}

/// The window with what an item does.
fn details() -> RgbaImage {
    let mut painting = Painting::new([256.0; 2], 1.0);
    let edge = rounded([13.0, 13.0, 243.0, 243.0], [14.0; 4]);
    painting.fill(edge, [[0.05, 0.07, 0.16, 0.96], [0.1, 0.15, 0.3, 0.96]]);
    painting.outline(edge, 2.0, BORDER_COLOR);
    painting.done()
}

/// The textures in the order of the constants in [`crate::menu`].
pub(crate) fn textures() -> Vec<RgbaImage> {
    let dark_edge = [0.55, 0.6, 0.68, 1.0];
    let [first_emblems, second_emblems] = emblems();
    vec![
        window([40.0, 140.0]),
        plate(),
        selected_plate(),
        window([40.0; 2]),
        pill(
            [64.0, 32.0],
            [[1.0, 0.93, 0.3, 1.0], [1.0, 0.75, 0.05, 1.0]],
            BORDER_COLOR,
        ),
        arrow(),
        tab_buttons(),
        scroll(),
        field(),
        page_plate(
            [
                [0.32, 0.3, 0.04, 0.92],
                [0.07, 0.05, 0.03, 0.85],
                [0.3, 0.2, 0.12, 0.92],
            ],
            [0.93, 0.85, 0.62, 1.0],
        ),
        page_plate(
            [
                [1.0, 0.97, 0.75, 1.0],
                [0.96, 0.88, 0.3, 1.0],
                [1.0, 0.96, 0.7, 1.0],
            ],
            [1.0, 0.99, 0.9, 1.0],
        ),
        pill([64.0, 32.0], [DARK; 2], dark_edge),
        header(),
        pill([64.0, 32.0], [faded(DARK, 0.6); 2], dark_edge),
        strip(),
        bars(),
        glow_disc(),
        quarter(
            &[
                (112.0, 1.5, faded(GOLD, 0.5)),
                (98.0, 1.0, faded(GOLD, 0.3)),
            ],
            0.0,
        ),
        quarter(
            &[
                (EMBLEM_RADIUS, 4.0, [1.0, 0.93, 0.75, 1.0]),
                (82.0, 1.5, faded(GOLD, 0.6)),
            ],
            5.0,
        ),
        ring_light(),
        cogwheel(),
        guide(),
        check(),
        dialog(),
        wait_ring(),
        first_emblems,
        second_emblems,
        emblem_disc(),
        details(),
    ]
}

/// A round button of a pad with its letter, by the number of its picture.
pub(crate) fn buttons() -> impl Iterator<Item = (u16, RgbaImage)> {
    let all = [
        (400, "A", [0.55, 0.85, 0.2, 1.0]),
        (401, "B", [1.0, 0.3, 0.2, 1.0]),
        (402, "X", [0.3, 0.6, 1.0, 1.0]),
        (403, "Y", [1.0, 0.8, 0.2, 1.0]),
        (406, "=", WHITE),
        (407, "+", WHITE),
    ];
    all.into_iter().map(|(number, letter, color)| {
        // As large as the game's: 1.5 texels for a pixel of the layout.
        let mut painting = Painting::new([32.0; 2], 1.5);
        let edge = disc([15.0; 2], 12.0);
        painting.fill(edge, [[0.25, 0.25, 0.28, 1.0], DARK]);
        painting.outline(edge, 1.6, [0.75, 0.75, 0.78, 1.0]);
        painting.write(letter, [15.0, 15.0], 17.0, color);
        (number, painting.done())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu::{EMBLEM_DISC, MenuArt};

    fn alpha(image: &RgbaImage, [x, y]: [f32; 2]) -> u8 {
        let [x, y] = [x * image.width as f32, y * image.height as f32].map(|v| v as usize);
        image.mips[0][(y * image.width as usize + x) * 4 + 3]
    }

    #[test]
    fn windows_have_empty_edges() {
        for (image, above) in [(window([40.0; 2]), 40.0), (window([40.0, 140.0]), 140.0)] {
            assert_eq!(alpha(&image, [0.5, (above - 20.0) / WINDOW_SIZE]), 0);
            assert!(alpha(&image, [0.5, (above + 20.0) / WINDOW_SIZE]) > 200);
            assert_eq!(alpha(&image, [0.02, 0.5]), 0);
        }
    }

    #[test]
    fn every_emblem_has_a_picture() {
        use crate::options::Emblem::*;
        let art = MenuArt::placeholder();
        for emblem in [
            MeditatingFighter,
            Versus,
            VoteBox,
            TeleportArrow,
            Scroll,
            KanjiMartial,
            SpacePod,
            Folder,
        ] {
            let [texture, column, row] = emblem.cell();
            let image = &art.textures()[EMBLEM_DISC - 2 + texture];
            // Something in the middle half of the cell.
            let drawn = (0..32).flat_map(|i| (0..32).map(move |j| [i, j]));
            let drawn = drawn.filter(|&[i, j]| {
                let at = |cell: usize, step: i32| {
                    (cell as f32 + 0.25 + step as f32 / 64.0) / CELLS as f32
                };
                alpha(image, [at(column, i), at(row, j)]) > 200
            });
            assert!(drawn.count() > 100, "{emblem:?}");
        }
    }
}

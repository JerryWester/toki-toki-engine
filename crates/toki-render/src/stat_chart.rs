//! The six-sided chart of a character's stats on the character screen
//! (`CMN_CHART.iggy`). `RadarChart` in the script of `PLAYERDATA_CHART.iggy`
//! places it and draws the shape in its middle.

use std::sync::Arc;

use toki_formats::ems::Blend;
use toki_formats::iggy::{Matrix, Tint};

use crate::hud::{Side, to_screen};
use crate::movie::{Drawing, MovieArt, Player, moved};
use crate::sprite::{Mesh, Vertex};

/// Health, ki, stamina, basic attacks, strikes and ki blasts, from the top on
/// clockwise. The highest value is 200.
pub type ChartValues = [i32; 6];

const SCALE: f32 = 0.56;
/// `_CMN_CHART_root_charasele`.
const PLACE: Matrix = [SCALE, 0.0, 0.0, SCALE, 753.0, 179.0];
/// Between the pages of a created character and the character.
const BESIDE_PAGES: Matrix = [SCALE, 0.0, 0.0, SCALE, 860.0, 260.0];
const CHART: &str = "radarchart";
/// The clip that holds the shape, moved with the chart but not grown.
const SHAPE: &str = "radarchart.fill_dammy";
/// The plate, whose tint and size the shape has too.
const PLATE: &str = "radarchart.plt";
const FILL: &str = "radarchart.color_fill_after";
const LINE: &str = "radarchart.color_line_after";
/// `ParamBase` and `ParamMax`, and how far from the middle they are: the
/// heights of `dammy_def` and `dammy`, which the script scales once more.
const BASE: f32 = 50.0;
const MOST: f32 = 200.0;
const BASE_REACH: f32 = 30.0 * SCALE;
const MOST_REACH: f32 = 90.0 * SCALE;
/// `LineAfterThickness`.
const LINE_WIDTH: f32 = 2.0;
/// `InterpolateFrame`.
const FRAMES: u32 = 5;

/// How far from the middle a value is (`convParam`).
fn reach(value: f32) -> f32 {
    if value < BASE {
        value / BASE * BASE_REACH
    } else {
        BASE_REACH + (value - BASE) / (MOST - BASE) * (MOST_REACH - BASE_REACH)
    }
}

pub(crate) struct StatChart {
    player: Player,
    wanted: ChartValues,
    shown: [f32; 6],
    /// Frames until the shape has the wanted values.
    left: u32,
    place: Matrix,
}

impl StatChart {
    /// The one between the pages of a created character and the character.
    pub fn beside_pages(art: Arc<MovieArt>, values: ChartValues) -> Self {
        Self {
            place: BESIDE_PAGES,
            ..Self::new(art, values)
        }
    }

    pub fn new(art: Arc<MovieArt>, values: ChartValues) -> Self {
        let mut player = Player::new(art);
        for icon in 1..=6 {
            let path = format!("{CHART}.icn_{icon}");
            player.play(&path, "off");
            player.stop_at(&format!("{path}.icn_rder"), icon - 1);
            // For changes of the stats by clothes.
            player.show(&format!("{path}arw"), false);
        }
        for hidden in [
            "dammy",
            "dammy_def",
            "color_fill_before",
            "color_fill_after",
            "color_line_after",
        ] {
            player.show(&format!("{CHART}.{hidden}"), false);
        }
        player.play(CHART, "start");
        Self {
            player,
            wanted: values,
            shown: values.map(|v| v as f32),
            left: 0,
            place: PLACE,
        }
    }

    pub fn change(&mut self, values: ChartValues) {
        if values != self.wanted {
            self.wanted = values;
            self.left = FRAMES;
        }
    }

    pub fn leave(&mut self) {
        self.player.play(CHART, "end");
    }

    /// One 60th of a second.
    pub fn step(&mut self) {
        self.player.step();
        if self.left == 0 {
            return;
        }
        // `interpolateChart`: a growing share of the way that is left.
        self.left -= 1;
        let share = (FRAMES - self.left) as f32 / FRAMES as f32;
        for (shown, wanted) in self.shown.iter_mut().zip(self.wanted) {
            *shown += (wanted as f32 - *shown) * share;
        }
    }

    pub fn draw(&self, size: (u32, u32), to: &mut Drawing) {
        self.player.draw(self.place, Tint::NONE, size, to);
        let (Some((shape, _)), Some((plate, tint))) =
            (self.player.place(SHAPE), self.player.place(PLATE))
        else {
            return;
        };
        let grown = [plate[0], plate[3]];
        let corners: Vec<_> = (0..6)
            .map(|i| {
                let (sin, cos) = (i as f32 * std::f32::consts::FRAC_PI_3).sin_cos();
                let reach = reach(self.shown[i]);
                [sin * reach * grown[0], -cos * reach * grown[1]]
            })
            .collect();
        let mut mesh = |path: &str, places: &[[f32; 2]]| {
            let Some((_, own)) = self.player.place(path) else {
                return;
            };
            let mut color = own.add;
            color[3] = own.scale[3] * tint.scale[3];
            let vertices = places.iter().map(|&place| Vertex {
                place: to_screen(moved(&self.place, moved(&shape, place)), Side::Center, size),
                uv: [0.0; 2],
                color,
                add: [0.0; 4],
            });
            to.meshes.push(Mesh {
                texture: None,
                repeats: false,
                blend: Blend::Alpha,
                vertices: vertices.collect(),
            });
        };
        let (mut fill, mut line) = (Vec::new(), Vec::new());
        for i in 0..6 {
            let [a, b] = [corners[i], corners[(i + 1) % 6]];
            fill.extend([[0.0; 2], a, b]);
            // The line's inner and outer edge, which meet at the corners.
            let edge = |by: f32, [x, y]: [f32; 2]| {
                let share = 1.0 + by / x.hypot(y).max(1.0);
                [x * share, y * share]
            };
            let half = LINE_WIDTH / 2.0;
            let [inner_a, outer_a] = [edge(-half, a), edge(half, a)];
            let [inner_b, outer_b] = [edge(-half, b), edge(half, b)];
            line.extend([inner_a, outer_a, outer_b, inner_a, outer_b, inner_b]);
        }
        mesh(FILL, &fill);
        mesh(LINE, &line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_reach_as_far_as_in_the_script() {
        assert_eq!(reach(0.0), 0.0);
        assert!((reach(50.0) - 16.8).abs() < 1e-4);
        assert!((reach(125.0) - 33.6).abs() < 1e-4);
        assert!((reach(200.0) - 50.4).abs() < 1e-4);
    }
}

//! The golden window over a page of the options: a question with two answers,
//! or a line of text and a ring of light while the menu waits for a key.
//!
//! The parts and their places are from `CMNWIN.iggy` (`dialog_C` and
//! `dialog_D`), and what the exe changes, such as the window's size, was
//! measured in footage. The movie draws the answers as shapes without
//! pictures, so the engine draws them itself.

use toki_formats::ems::{Blend, Sprite};

use crate::hud::{Align, HudPlace, HudText, Side, WHITE, to_screen};
use crate::menu::{
    DIALOG, Gradient, OFF_TEXT, PANEL_CUT, Rect, SELECTED_TEXT, TEXT_SIZE, WAIT_RING, cut_box,
    grown, picture, pulse_share, quad, stretched,
};
use crate::options::{Answer, Dialog};

const MIDDLE: [f32; 2] = [640.0, 360.0];
const SIDE: Side = Side::Center;
/// Over the whole screen.
const DIM: [f32; 4] = [0.0, 0.0, 0.0, 0.28];

/// The window's picture and what of it stretches. It is a little taller around
/// a question.
const PICTURE: f32 = 256.0;
const STRETCH: [f32; 2] = [104.0, 152.0];
const HEIGHT: [f32; 2] = [250.0, 258.7];
/// The text begins at the left of a box that is at least this wide, and the
/// window's picture is wider than the text.
const TEXT_WIDTH: f32 = 506.0;
const WIDTH: f32 = 613.0;
const AROUND_TEXT: f32 = 95.0;
/// The middle of the first line, and from one line to the next.
const FIRST_LINE: f32 = 291.3;
const LINE_STEP: f32 = 28.0;

/// The middles of the answers and their size.
const ANSWERS: [(Answer, &str, f32); 2] = [(Answer::Yes, "Yes", 510.0), (Answer::No, "No", 770.0)];
const ANSWER_Y: f32 = 421.8;
const ANSWER_SIZE: [f32; 2] = [240.0, 37.0];
const ANSWER_CUT: f32 = 8.0;
const ANSWER_TEXT: f32 = TEXT_SIZE * 24.0 / 22.0;
const ANSWER_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.5];
/// The selected one goes from the first of these to the second and back.
const LIT: [[f32; 4]; 2] = [[1.0, 0.68, 0.02, 1.0], [1.0, 0.8, 0.1, 1.0]];
const LIT_EDGE: [f32; 4] = [1.0, 0.93, 0.6, 1.0];
const LIT_GLOW: [f32; 4] = [1.0, 0.6, 0.05, 0.22];

/// What the ring's parts are placed around, how large they are on the layout,
/// and which rows of the picture they show.
const RING: [f32; 2] = [640.0, 380.5];
const RING_PICTURE: [f32; 2] = [128.0, 256.0];
const RING_ROWS: [f32; 2] = [0.0, 77.65];
const SHADOW_ROWS: [f32; 2] = [84.0, 160.0];
const OUTLINE_ROWS: [f32; 2] = [162.7, 234.8];
/// The ball of light goes around the ring once per second: its place and its
/// size at every fourth frame.
const TURN: f32 = 1.0;
const BALL: [[f32; 3]; 15] = [
    [4.2, -21.4, 0.56],
    [22.2, -25.75, 0.9],
    [40.05, -23.55, 1.24],
    [43.9, -7.75, 1.53],
    [33.15, 5.25, 1.67],
    [19.35, 15.1, 1.8],
    [4.3, 22.35, 1.93],
    [-11.0, 26.75, 1.84],
    [-26.05, 27.5, 1.52],
    [-38.5, 20.4, 1.2],
    [-35.3, 5.8, 0.88],
    [-30.35, -0.2, 0.68],
    [-26.55, -3.75, 0.52],
    [-22.5, -7.1, 0.37],
    [-20.35, -13.35, 0.21],
];
const BALL_RADIUS: f32 = 4.0;
const BALL_GLOW: f32 = 11.0;
const BALL_COLOR: [f32; 4] = [0.35, 0.8, 1.0, 0.7];

/// Without the art.
const PLAIN: Gradient = [[0.16, 0.09, 0.04, 0.95], [0.66, 0.44, 0.13, 0.95]];
const PLAIN_EDGE: [f32; 4] = [1.0, 0.97, 0.85, 1.0];

/// Darkens the page behind the window.
pub(crate) fn dim((width, height): (u32, u32)) -> Sprite {
    let (width, height) = (width as f32, height as f32);
    let screen = [[0.0, 0.0], [width, 0.0], [0.0, height], [width, height]];
    quad(screen, [DIM; 4])
}

fn answer_rect(x: f32) -> Rect {
    let [width, height] = ANSWER_SIZE;
    grown([x, ANSWER_Y, x, ANSWER_Y], [width / 2.0, height / 2.0])
}

/// A disc of light that fades from the first colour in its middle to the
/// second at its edge.
fn disc(
    [x, y]: [f32; 2],
    radius: f32,
    [inner, outer]: Gradient,
    size: (u32, u32),
) -> impl Iterator<Item = Sprite> {
    const PARTS: usize = 8;
    let at = move |step: usize| {
        let (sin, cos) = (step as f32 / PARTS as f32 * std::f32::consts::PI).sin_cos();
        to_screen([x + radius * cos, y + radius * sin], SIDE, size)
    };
    let middle = to_screen([x, y], SIDE, size);
    (0..PARTS).map(move |part| {
        // The two triangles of a quad share its second and third corner.
        let corners = [middle, at(part * 2), at(part * 2 + 2), at(part * 2 + 1)];
        Sprite {
            blend: Blend::Add,
            ..quad(corners, [inner, outer, outer, outer])
        }
    })
}

/// The ring while the menu waits, `seconds` on a clock.
fn ring(seconds: f32, size: (u32, u32)) -> Vec<Sprite> {
    let part = |[top, bottom]: [f32; 2], [left, up]: [f32; 2], scale: f32| {
        let [width, height] = RING_PICTURE;
        let [x, y] = [RING[0] + left, RING[1] + up];
        let columns = [(x, 0.0), (x + width * scale, 1.0)];
        let rows = [
            (y, top / height),
            (y + (bottom - top) * scale, bottom / height),
        ];
        picture(WAIT_RING, &columns, &rows, SIDE, size)
    };
    let turn = (seconds / TURN).rem_euclid(1.0);
    let mut sprites = part(SHADOW_ROWS, [-63.95, -32.0], 1.0);
    sprites.extend(part(RING_ROWS, [-61.3, -34.25], 0.96));
    // The outline grows by a twentieth and back in the same time.
    let grow = 1.0 + 0.05 * (0.5 - 0.5 * (turn * std::f32::consts::TAU).cos());
    let outline = part(OUTLINE_ROWS, [-60.4 * grow, -31.8 * grow], 0.943 * grow);
    sprites.extend(outline.into_iter().map(|sprite| Sprite {
        blend: Blend::Add,
        ..sprite
    }));

    let step = turn * BALL.len() as f32;
    let [from, to] = [0, 1].map(|next| BALL[(step as usize + next) % BALL.len()]);
    let [x, y, scale]: [f32; 3] =
        std::array::from_fn(|i| from[i] + (to[i] - from[i]) * step.fract());
    let place = [RING[0] + x, RING[1] + y];
    let glow = [
        BALL_COLOR,
        [BALL_COLOR[0], BALL_COLOR[1], BALL_COLOR[2], 0.0],
    ];
    sprites.extend(disc(place, BALL_GLOW * scale, glow, size));
    sprites.extend(disc(place, BALL_RADIUS * scale, [WHITE; 2], size));
    sprites
}

impl Dialog {
    /// Of the text. `width` says how wide a line of a size is.
    pub(crate) fn width(&self, width: impl Fn(&str, f32) -> f32) -> f32 {
        let lines = self.text.lines().map(|line| width(line, TEXT_SIZE));
        lines.fold(TEXT_WIDTH, f32::max)
    }

    /// Left, top, width and height of the window's picture.
    fn window(&self, text_width: f32) -> [f32; 4] {
        let width = (text_width + AROUND_TEXT).max(WIDTH);
        let height = HEIGHT[usize::from(self.answer.is_some())];
        let [x, y] = MIDDLE;
        [x - width / 2.0, y - height / 2.0, width, height]
    }

    pub(crate) fn art_sprites(
        &self,
        text_width: f32,
        size: (u32, u32),
        seconds: f32,
        answered_for: f32,
    ) -> Vec<Sprite> {
        let [left, top, width, height] = self.window(text_width);
        let columns = stretched(left, width, PICTURE, STRETCH);
        let rows = stretched(top, height, PICTURE, STRETCH);
        let mut sprites = picture(DIALOG, &columns, &rows, SIDE, size);
        match self.answer {
            Some(answer) => sprites.extend(answers(answer, answered_for, size)),
            None if self.is_waiting => sprites.extend(ring(seconds, size)),
            None => {}
        }
        sprites
    }

    pub(crate) fn plain_sprites(
        &self,
        text_width: f32,
        size: (u32, u32),
        answered_for: f32,
    ) -> Vec<Sprite> {
        // The picture has empty edges.
        const EDGE: f32 = 24.0;
        let [left, top, width, height] = self.window(text_width);
        let window = grown([left, top, left + width, top + height], [-EDGE; 2]);
        let mut sprites = Vec::new();
        let edge = grown(window, [3.0; 2]);
        sprites.extend(cut_box(edge, PANEL_CUT, [PLAIN_EDGE; 2], SIDE, size));
        sprites.extend(cut_box(window, PANEL_CUT, PLAIN, SIDE, size));
        if let Some(answer) = self.answer {
            sprites.extend(answers(answer, answered_for, size));
        }
        sprites
    }

    pub(crate) fn text(&self, text_width: f32) -> Vec<HudText> {
        let line = |line: &str, x, y, align, size, color| HudText {
            place: HudPlace::Layout {
                side: SIDE,
                x,
                y,
                align,
            },
            lines: vec![line.to_owned()],
            size,
            color,
            has_outline: false,
            max_width: None,
            accent: None,
        };
        let left = MIDDLE[0] - text_width / 2.0;
        let lines = self.text.lines().enumerate().map(|(i, text)| {
            let y = FIRST_LINE + i as f32 * LINE_STEP;
            line(text, left, y, Align::Left, TEXT_SIZE, WHITE)
        });
        let answers = ANSWERS.into_iter().filter_map(|(answer, name, x)| {
            let color = match self.answer? == answer {
                true => SELECTED_TEXT,
                false => OFF_TEXT,
            };
            Some(line(name, x, ANSWER_Y, Align::Center, ANSWER_TEXT, color))
        });
        lines.chain(answers).collect()
    }

    /// The answer at this place of a screen of `size` pixels.
    pub(crate) fn answer_at(&self, [x, y]: [f32; 2], size: (u32, u32)) -> Option<Answer> {
        self.answer?;
        let is_in = |&(.., middle): &(Answer, &str, f32)| {
            let [left, top, right, bottom] = answer_rect(middle);
            let [left, top] = to_screen([left, top], SIDE, size);
            let [right, bottom] = to_screen([right, bottom], SIDE, size);
            (left..right).contains(&x) && (top..bottom).contains(&y)
        };
        ANSWERS
            .iter()
            .find(|a| is_in(a))
            .map(|&(answer, ..)| answer)
    }
}

/// The plates of the answers.
fn answers(selected: Answer, seconds: f32, size: (u32, u32)) -> Vec<Sprite> {
    let mut sprites = Vec::new();
    for (answer, _, x) in ANSWERS {
        let rect = answer_rect(x);
        let mut plate = |by: f32, color| {
            let cut = ANSWER_CUT + by / 2.0;
            sprites.extend(cut_box(grown(rect, [by; 2]), cut, [color; 2], SIDE, size));
        };
        if answer != selected {
            plate(0.0, ANSWER_COLOR);
            continue;
        }
        for reach in [5.0, 3.5, 2.0] {
            plate(reach, LIT_GLOW);
        }
        let share = pulse_share(seconds);
        plate(1.0, LIT_EDGE);
        plate(
            -1.0,
            std::array::from_fn(|i| LIT[0][i] + (LIT[1][i] - LIT[0][i]) * share),
        );
    }
    sprites
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUESTION: Dialog = Dialog {
        text: "One line\nand another",
        answer: Some(Answer::Yes),
        is_waiting: false,
    };

    #[test]
    fn answers_are_found_at_every_size() {
        for size in [(1280, 720), (1920, 1080), (3440, 1440), (1024, 1024)] {
            for (answer, _, x) in ANSWERS {
                let place = to_screen([x, ANSWER_Y], SIDE, size);
                assert_eq!(QUESTION.answer_at(place, size), Some(answer));
                let waiting = Dialog {
                    answer: None,
                    ..QUESTION
                };
                assert_eq!(waiting.answer_at(place, size), None);
            }
            let between = to_screen(MIDDLE, SIDE, size);
            assert_eq!(QUESTION.answer_at(between, size), None);
        }
    }

    #[test]
    fn the_window_is_as_wide_as_its_text() {
        let short = QUESTION.width(|_, _| 100.0);
        assert_eq!(QUESTION.window(short)[2], WIDTH);
        let long = QUESTION.width(|line, _| line.len() as f32 * 60.0);
        assert_eq!(QUESTION.window(long), [262.5, 230.65, 755.0, 258.7]);
        assert_eq!(QUESTION.text(long).len(), 4);
    }

    #[test]
    fn the_ball_stays_on_the_ring() {
        for frame in 0..120 {
            let sprites = ring(frame as f32 / 60.0, (1280, 720));
            let corners = sprites.iter().flat_map(|s| s.corners);
            for [x, y] in corners {
                assert!((x - RING[0]).abs() < 75.0 && (y - RING[1]).abs() < 55.0);
            }
        }
    }
}

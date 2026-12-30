//! What only quests show: the time left, and the box in which casts talk.
//!
//! The clock is read from `DBXV2.exe` (0x1401ea6a0 to 0x1401eb000), and the box
//! is `QuestMsgWin` and `QuestBattleTalk` in the decomp.

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Blend, Ems, Pose, Sprite, sort_sprites};
use toki_sim::quest::{Quest, SpokenLine};

use crate::gauge::cut_out;
use crate::hud::{self, Align, HudPlace, HudText, LAYOUT_WIDTH, Side};

/// The sprite trees of the clock in `HUD.ems`: the colon, and the digits of
/// the minutes and the seconds.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClockNodes([usize; 5]);

impl ClockNodes {
    pub fn find(ems: &Ems) -> Option<Self> {
        let names = [
            "timer",
            "timer_min_10",
            "timer_min_1",
            "timer_sec_10",
            "timer_sec_1",
        ];
        let nodes = names.map(|name| ems.find(name));
        let all: Option<Vec<usize>> = nodes.into_iter().collect();
        Some(Self(all?.try_into().ok()?))
    }
}

/// The frame of each of [`ClockNodes`]. In the last minute the digits are red,
/// ten frames after the others.
fn clock_frames(seconds: f32) -> [u32; 5] {
    const LONGEST_MINUTES: u32 = 100;
    let seconds = (seconds.max(0.0) + 0.5) as u32;
    let minutes = seconds / 60;
    if minutes >= LONGEST_MINUTES {
        return [0, 9, 9, 5, 9];
    }
    let rest = seconds % 60;
    let frames = [0, minutes / 10, minutes % 10, rest / 10, rest % 10];
    if seconds > 60 {
        return frames;
    }
    let mut red = frames.map(|frame| frame + 10);
    red[0] = 1;
    red
}

/// The sprites of the clock, in pixels of a screen of this size.
pub(crate) fn clock(
    quest: &Quest,
    ems: &Ems,
    ClockNodes(nodes): ClockNodes,
    textures: &[[u32; 2]],
    size: (u32, u32),
) -> Vec<Sprite> {
    let mut all = Vec::new();
    for (node, frame) in nodes.into_iter().zip(clock_frames(quest.seconds_left())) {
        ems.draw(node, &Pose::at(frame as f32), textures, &mut all);
    }
    for corner in all.iter_mut().flat_map(|s| &mut s.corners) {
        *corner = hud::to_screen(*corner, Side::Top, size);
    }
    sort_sprites(&mut all);
    all
}

/// The clock as plain text, for who has no art.
pub(crate) fn clock_text(quest: &Quest) -> HudText {
    const SIZE: f32 = 34.0;
    const Y: f32 = 58.0;
    let seconds = (quest.seconds_left() + 0.5) as u32;
    layout_text(
        Side::Top,
        [LAYOUT_WIDTH / 2.0, Y],
        Align::Center,
        format!("{}:{:02}", seconds / 60, seconds % 60),
        SIZE,
    )
}

fn layout_text(side: Side, [x, y]: [f32; 2], align: Align, line: String, size: f32) -> HudText {
    HudText {
        place: HudPlace::Layout { side, x, y, align },
        lines: vec![line],
        size,
        color: hud::WHITE,
        has_outline: true,
        max_width: None,
        accent: None,
    }
}

/// A line of a conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TalkLine {
    pub name: String,
    pub text: String,
    /// The speaker's picture, from [`TalkArt::add_picture`].
    pub picture: Option<usize>,
}

/// The nodes of the box in `TALK.ems`.
#[derive(Debug, Clone, Copy)]
struct TalkNodes {
    plate: usize,
    /// Moves everything else.
    base: usize,
    name: usize,
    text: usize,
    picture: usize,
}

/// The box and everything that is said in a quest.
#[derive(Debug, Clone)]
pub struct TalkArt {
    ems: Ems,
    pub textures: Vec<RgbaImage>,
    nodes: TalkNodes,
    /// By the number of the conversation.
    pub talks: Vec<Vec<TalkLine>>,
}

/// The texture whose red is the shape of the speaker's picture.
const PICTURE_MASK: usize = 0;
const PICTURE_WIDTH: f32 = 256.0;
/// Frames of the box: it opens in the first ones, and closes from
/// `CLOSE_START` on.
const OPEN_END: u32 = 9;
const CLOSE_START: u32 = 110;
const CLOSE_END: u32 = 119;

const NAME_SIZE: f32 = 0.8 * TEXT_SIZE;
/// GUESS: so that the lines are as far apart as in a recording.
const TEXT_SIZE: f32 = 22.2;
const LINE_STEP: f32 = 26.7;
const TEXT_WIDTH: f32 = 660.0;
const NAME_COLOR: [f32; 4] = [1.0, 0.92, 0.0, 1.0];

impl TalkArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 2] = ["data/ui/sprite/TALK.ems", "data/ui/sprite/TALK.emb"];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(ems: &[u8], emb: &[u8]) -> Result<Self, String> {
        let ems = Ems::parse(ems).map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[1]);
        let textures = Emb::parse(emb).map_err(failed)?.entries;
        let textures = textures.iter().map(|t| decode_dds(&t.data));
        let textures = textures.collect::<Result<_, _>>().map_err(failed)?;
        Self::new(ems, textures)
    }

    fn new(ems: Ems, textures: Vec<RgbaImage>) -> Result<Self, String> {
        let find = |name: &str| {
            ems.find(name)
                .ok_or_else(|| format!("{}: no node {name}", Self::PATHS[0]))
        };
        Ok(Self {
            nodes: TalkNodes {
                plate: find("real_plt")?,
                base: find("real_base")?,
                name: find("real_sys_name")?,
                text: find("real_sys_text")?,
                picture: find("real_mask")?,
            },
            ems,
            textures,
            talks: Vec::new(),
        })
    }

    /// Adds the picture of somebody who speaks, in the shape that the box
    /// gives it.
    pub fn add_picture(&mut self, image: RgbaImage) -> usize {
        let image = match self.textures.get(PICTURE_MASK) {
            Some(mask) => cut_out(image, mask),
            None => image,
        };
        self.textures.push(image);
        self.textures.len() - 1
    }

    fn line(&self, spoken: &SpokenLine) -> Option<&TalkLine> {
        self.talks.get(spoken.talk)?.get(spoken.line)
    }

    fn frame(spoken: &SpokenLine) -> f32 {
        let frame = match spoken.closes {
            Some(ticks) => (CLOSE_START + ticks).min(CLOSE_END),
            None => spoken.ticks.min(OPEN_END),
        };
        frame as f32
    }

    /// The sprites of the box, in pixels of a screen of this size.
    pub(crate) fn sprites(
        &self,
        spoken: &SpokenLine,
        textures: &[[u32; 2]],
        size: (u32, u32),
    ) -> Vec<Sprite> {
        let Some(line) = self.line(spoken) else {
            return Vec::new();
        };
        let frame = Self::frame(spoken);
        let mut all = Vec::new();
        (self.ems).draw(self.nodes.plate, &Pose::at(frame), textures, &mut all);
        sort_sprites(&mut all);
        if let Some(texture) = line.picture {
            let ([bx, by, _], alpha) = self.ems.place(self.nodes.base, frame);
            let ([x, y, _], _) = self.ems.place(self.nodes.picture, 0.0);
            let [width, height] = textures[texture].map(|v| v as f32);
            let half = [PICTURE_WIDTH / 2.0, PICTURE_WIDTH / 2.0 * height / width];
            let [x, y] = [bx + x, by + y];
            let ([left, right], [top, bottom]) =
                ([x - half[0], x + half[0]], [y - half[1], y + half[1]]);
            all.push(Sprite {
                corners: [[left, top], [right, top], [left, bottom], [right, bottom]],
                z: 0.0,
                texture: Some(texture),
                uv: [0.0, 0.0, 1.0, 1.0],
                clamp: [true; 2],
                point: false,
                colors: [[1.0, 1.0, 1.0, alpha]; 4],
                fade: [0.0; 4],
                blend: Blend::Alpha,
            });
        }
        for corner in all.iter_mut().flat_map(|s| &mut s.corners) {
            *corner = hud::to_screen(*corner, Side::Left, size);
        }
        all
    }

    /// Who speaks and what. `width` measures a line in pixels of the layout.
    pub(crate) fn text(
        &self,
        spoken: &SpokenLine,
        textures: &[[u32; 2]],
        width: impl Fn(&str, f32) -> f32,
    ) -> Vec<HudText> {
        let Some(line) = self.line(spoken) else {
            return Vec::new();
        };
        let frame = Self::frame(spoken);
        let ([bx, by, _], alpha) = self.ems.place(self.nodes.base, frame);
        let place = |node: usize| {
            // The left end of the node's own rectangle, and its middle.
            let mut sprites = Vec::new();
            self.ems.draw(node, &Pose::at(0.0), textures, &mut sprites);
            let corners = sprites.first().map_or([[0.0; 2]; 4], |s| s.corners);
            [
                bx + corners[0][0],
                by + (corners[0][1] + corners[2][1]) / 2.0,
            ]
        };
        let block = |[x, y]: [f32; 2], text: &str, size, color: [f32; 4]| HudText {
            color: [color[0], color[1], color[2], color[3] * alpha],
            ..layout_text(Side::Left, [x, y], Align::Left, text.to_owned(), size)
        };
        let mut all = vec![block(
            place(self.nodes.name),
            &line.name,
            NAME_SIZE,
            NAME_COLOR,
        )];
        let [x, y] = place(self.nodes.text);
        let lines = wrap(&line.text, TEXT_WIDTH, |line| width(line, TEXT_SIZE));
        for (i, line) in lines.iter().enumerate() {
            let y = y + i as f32 * LINE_STEP;
            all.push(block([x, y], line, TEXT_SIZE, hud::WHITE));
        }
        all
    }
}

/// Breaks a text at its own line breaks, and between words where it gets wider
/// than `most`.
pub(crate) fn wrap(text: &str, most: f32, width: impl Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    for part in text.lines() {
        let mut line = String::new();
        for word in part.split_whitespace() {
            let longer = match line.is_empty() {
                true => word.to_owned(),
                false => format!("{line} {word}"),
            };
            if !line.is_empty() && width(&longer) > most {
                lines.push(std::mem::replace(&mut line, word.to_owned()));
            } else {
                line = longer;
            }
        }
        lines.push(line);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_turns_red_in_the_last_minute() {
        assert_eq!(clock_frames(900.0), [0, 1, 5, 0, 0]);
        assert_eq!(clock_frames(899.4), [0, 1, 4, 5, 9]);
        assert_eq!(clock_frames(61.0), [0, 0, 1, 0, 1]);
        assert_eq!(clock_frames(60.0), [1, 10, 11, 10, 10]);
        assert_eq!(clock_frames(59.0), [1, 10, 10, 15, 19]);
        assert_eq!(clock_frames(0.0), [1, 10, 10, 10, 10]);
        assert_eq!(clock_frames(6000.0), [0, 9, 9, 5, 9]);
    }

    #[test]
    fn lines_break_between_words() {
        let width = |line: &str| line.len() as f32;
        assert_eq!(wrap("one two three", 7.0, width), ["one two", "three"]);
        assert_eq!(wrap("one\ntwo", 7.0, width), ["one", "two"]);
        assert_eq!(wrap("incomprehensible", 7.0, width), ["incomprehensible"]);
    }
}

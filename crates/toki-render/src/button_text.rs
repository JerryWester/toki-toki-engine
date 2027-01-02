//! Text with buttons in it. The game's texts name buttons with marks such as
//! `[BTN_3]` or `[LS_U]`, and its menus put a picture there.
//!
//! A mark names what the button does ([`Control`], `Game::Common::IconText` in
//! the exe), and the player's own controls say which button that is. How the
//! button looks is up to a [`ButtonSet`]: another control scheme needs a set of
//! its own here and nothing else.

use toki_formats::dds::RgbaImage;
use toki_formats::skill::SkillType;
use toki_sim::input::pad;
use toki_sim::pad::ButtonMap;

use crate::grip_pictures;
use crate::menu::{Buttons, movie_textures};

/// A direction of a stick or the D-pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Way {
    /// As a whole, without a direction.
    Any,
    Up,
    Down,
    Left,
    Right,
    UpDown,
    LeftRight,
}

/// What a mark in a text stands for, whatever it is played with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Control {
    Light,
    Heavy,
    KiBlast,
    Jump,
    Guard,
    LockOn,
    Boost,
    SkillMenu,
    Descend,
    Radar,
    Move(Way),
    Camera,
    Dpad(Way),
    Select,
    Start,
    Confirm,
    Cancel,
}

impl Control {
    /// The game's marks. It has five more, which no text of the engine uses.
    const MARKS: [(&'static str, Self); 27] = [
        ("[BTN_1]", Self::Jump),
        ("[BTN_2]", Self::KiBlast),
        ("[BTN_3]", Self::Light),
        ("[BTN_4]", Self::Heavy),
        ("[L1]", Self::Guard),
        ("[R1]", Self::LockOn),
        ("[L2]", Self::Boost),
        ("[R2]", Self::SkillMenu),
        ("[L3]", Self::Descend),
        ("[R3]", Self::Radar),
        ("[LS_N]", Self::Move(Way::Any)),
        ("[LS_U]", Self::Move(Way::Up)),
        ("[LS_D]", Self::Move(Way::Down)),
        ("[LS_L]", Self::Move(Way::Left)),
        ("[LS_R]", Self::Move(Way::Right)),
        ("[RS_N]", Self::Camera),
        ("[BTN_N]", Self::Dpad(Way::Any)),
        ("[BTN_U]", Self::Dpad(Way::Up)),
        ("[BTN_D]", Self::Dpad(Way::Down)),
        ("[BTN_L]", Self::Dpad(Way::Left)),
        ("[BTN_R]", Self::Dpad(Way::Right)),
        ("[BTN_UD]", Self::Dpad(Way::UpDown)),
        ("[BTN_LR]", Self::Dpad(Way::LeftRight)),
        ("[SELECT]", Self::Select),
        ("[START]", Self::Start),
        ("[OK]", Self::Confirm),
        ("[CANCEL]", Self::Cancel),
    ];

    /// The mark at the start of the text, and its length.
    fn at_start(text: &str) -> Option<(Self, usize)> {
        let found = Self::MARKS.iter().find(|(mark, _)| text.starts_with(mark));
        found.map(|&(mark, control)| (control, mark.len()))
    }
}

/// The picture of a button, and what is written without the game's art.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Icon {
    /// See [`crate::menu::MenuArt`].
    picture: u16,
    name: &'static str,
}

/// Whose buttons the texts show. The player is to choose this one day; it does
/// not follow what was pressed last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ButtonSet {
    #[default]
    Xbox,
}

impl ButtonSet {
    /// The button of a control for a player with these bindings. None if the
    /// control is on nothing.
    fn icon(self, control: Control, own: &ButtonMap) -> Option<Icon> {
        match self {
            Self::Xbox => xbox_icon(control, own),
        }
    }

    /// The number of its picture, one of [`font_pictures`] or
    /// [`grip_pictures`].
    pub(crate) fn picture(self, control: Control, own: &ButtonMap) -> Option<u16> {
        self.icon(control, own).map(|icon| icon.picture)
    }
}

fn xbox_icon(control: Control, own: &ButtonMap) -> Option<Icon> {
    let icon = |picture, name| Some(Icon { picture, name });
    let button = match control {
        Control::Light => own.light,
        Control::Heavy => own.heavy,
        Control::KiBlast => own.ki_blast,
        Control::Jump => own.jump,
        Control::Guard => own.guard,
        Control::LockOn => own.lock_on,
        Control::Boost => own.boost_step,
        Control::SkillMenu => own.skill_menu,
        Control::Descend => own.descend,
        Control::Radar => pad::RS,
        Control::Select => pad::SELECT,
        Control::Start => pad::START,
        Control::Confirm => pad::SOUTH,
        Control::Cancel => pad::EAST,
        Control::Dpad(Way::Up) => pad::DPAD_UP,
        Control::Dpad(Way::Down) => pad::DPAD_DOWN,
        Control::Dpad(Way::Left) => pad::DPAD_LEFT,
        Control::Dpad(Way::Right) => pad::DPAD_RIGHT,
        Control::Dpad(Way::UpDown) => return icon(DPAD_UP_DOWN, "D-pad Up/Down"),
        Control::Dpad(Way::LeftRight) => return icon(DPAD_LEFT_RIGHT, "D-pad Left/Right"),
        Control::Dpad(Way::Any) => return icon(DPAD, "D-pad"),
        Control::Camera => return icon(RIGHT_STICK, "Right Stick"),
        Control::Move(Way::Up) => return icon(LEFT_STICK_UP, "Left Stick Up"),
        Control::Move(Way::Down) => return icon(LEFT_STICK_DOWN, "Left Stick Down"),
        Control::Move(Way::Left) => return icon(LEFT_STICK_LEFT, "Left Stick Left"),
        Control::Move(Way::Right) => return icon(LEFT_STICK_RIGHT, "Left Stick Right"),
        Control::Move(_) => return icon(LEFT_STICK, "Left Stick"),
    };
    icon(text_picture(button)?, pad_name(button)?)
}

/// Where the numbers of the pictures in the game's font begin. They are ours;
/// the rest of the number is the texture in `sysfont01_ab.iggytex`. The exe's own
/// table of these pictures is at 0x141493130.
const FONT: u16 = 512;
const LEFT_STICK: u16 = FONT + 48;
const LEFT_STICK_UP: u16 = FONT + 43;
const LEFT_STICK_DOWN: u16 = FONT + 47;
const LEFT_STICK_LEFT: u16 = FONT + 46;
const LEFT_STICK_RIGHT: u16 = FONT + 44;
const RIGHT_STICK: u16 = FONT + 41;
const DPAD: u16 = FONT + 66;
const DPAD_UP_DOWN: u16 = FONT + 60;
const DPAD_LEFT_RIGHT: u16 = FONT + 63;

/// The number of the plus sign between buttons (`key_plus`), and its texture.
pub(crate) const PLUS: (u16, usize) = (FONT + 54, 54);

/// The number of the icon of a type of skill.
pub(crate) fn skill_picture(skill: SkillType) -> u16 {
    FONT + match skill {
        SkillType::Strike => 9,
        SkillType::KiBlast => 8,
        SkillType::Transformation => 7,
        SkillType::PowerUp => 6,
        SkillType::Other => 5,
    }
}

/// The game's sign for Super Souls.
pub(crate) const SOUL_PICTURE: u16 = FONT + 108;
/// Six stars. They are in no `.iggytex`, but in the newer textures of the same
/// font ([`SIX_STARS_TEXTURE`]).
pub(crate) const SIX_STARS: u16 = FONT + 256;
/// Their place in `sysfont01_ab.iggyted`.
pub(crate) const SIX_STARS_TEXTURE: usize = 82;

/// The picture of how rare something is.
pub(crate) fn star_picture(stars: u16) -> Option<u16> {
    match stars {
        1..=5 => Some(FONT + 24 - stars),
        6 => Some(SIX_STARS),
        _ => None,
    }
}

/// The numbers of the pictures that are in the font, and their textures there.
pub(crate) fn font_pictures() -> impl Iterator<Item = (u16, usize)> {
    let sticks = [
        LEFT_STICK,
        LEFT_STICK_UP,
        LEFT_STICK_DOWN,
        LEFT_STICK_LEFT,
        LEFT_STICK_RIGHT,
        RIGHT_STICK,
        DPAD,
        DPAD_UP_DOWN,
        DPAD_LEFT_RIGHT,
    ];
    let skills = [
        SkillType::Strike,
        SkillType::KiBlast,
        SkillType::Transformation,
        SkillType::PowerUp,
        SkillType::Other,
    ];
    let buttons = PAD.iter().map(|&(_, _, number, _)| number);
    let numbers = buttons.chain(sticks).chain(skills.map(skill_picture));
    let numbers = numbers.chain((1..=5).filter_map(star_picture));
    let numbers = numbers.chain([SOUL_PICTURE]);
    numbers.map(|number| (number, usize::from(number - FONT)))
}

/// Every picture that a text can hold, and the plus sign, by their numbers, from
/// `sysfont01_ab.iggytex`.
pub(crate) fn button_pictures(font: &[u8]) -> Result<Vec<(u16, RgbaImage)>, String> {
    let (numbers, indices): (Vec<_>, Vec<_>) = font_pictures().chain([PLUS]).unzip();
    let pictures = movie_textures(font, &indices)?;
    let grips = grip_pictures::all().map(|(_, number, image)| (number, image));
    Ok(numbers.into_iter().zip(pictures).chain(grips).collect())
}

/// Every button of an Xbox pad with the number of its picture in the menus, of
/// the one within texts, which has less room around it, and its name.
const PAD: [(u32, u16, u16, &str); 16] = [
    (pad::DPAD_UP, 384, FONT + 61, "D-pad Up"),
    (pad::DPAD_DOWN, 385, FONT + 65, "D-pad Down"),
    (pad::DPAD_LEFT, 386, FONT + 64, "D-pad Left"),
    (pad::DPAD_RIGHT, 387, FONT + 62, "D-pad Right"),
    (pad::SOUTH, 400, FONT + 59, "A"),
    (pad::EAST, 401, FONT + 67, "B"),
    (pad::WEST, 402, FONT + 39, "X"),
    (pad::NORTH, 403, FONT + 37, "Y"),
    (pad::LB, 404, FONT + 58, "LB"),
    (pad::RB, 405, FONT + 53, "RB"),
    (pad::SELECT, 406, FONT + 49, "View"),
    (pad::START, 407, FONT + 40, "Menu"),
    (pad::LS, 408, FONT + 56, "LS"),
    (pad::RS, 409, FONT + 51, "RS"),
    (pad::LT, 410, FONT + 55, "LT"),
    (pad::RT, 411, FONT + 50, "RT"),
];

/// The number of the picture of a button of the pad in the menus.
pub fn pad_picture(button: u32) -> Option<u16> {
    let known = PAD.iter().find(|(b, ..)| *b == button);
    let picture = known.map(|&(_, number, ..)| number);
    picture.or_else(|| grip_pictures::number(button))
}

/// The number of its picture within a text.
fn text_picture(button: u32) -> Option<u16> {
    let known = PAD.iter().find(|(b, ..)| *b == button);
    let picture = known.map(|&(_, _, number, _)| number);
    picture.or_else(|| grip_pictures::number(button))
}

/// What is written on a button of the pad.
pub(crate) fn pad_name(button: u32) -> Option<&'static str> {
    let known = PAD.iter().find(|(b, ..)| *b == button);
    let name = known.map(|&(.., name)| name);
    name.or_else(|| grip_pictures::name(button))
}

/// A part of a line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Part {
    Text(String),
    /// A picture's texture.
    Icon(usize),
}

/// A part, and where it starts and ends.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlacedPart {
    pub part: Part,
    pub left: f32,
    pub right: f32,
}

/// What stands for the marks in a text.
pub(crate) struct Icons<'a> {
    pub set: ButtonSet,
    /// The pictures. Without them, the buttons' names are written.
    pub pictures: Option<&'a Buttons>,
    pub own: ButtonMap,
}

impl Icons<'_> {
    /// None if the mark has to stay as it is.
    fn part(&self, control: Control) -> Option<Part> {
        let icon = self.set.icon(control, &self.own)?;
        let picture = self.pictures.and_then(|p| p.get(icon.picture));
        Some(match picture {
            Some((texture, _)) => Part::Icon(texture),
            None => Part::Text(icon.name.to_owned()),
        })
    }

    /// Breaks a text into lines that are no wider than `room`, with pictures
    /// that are `icon` wide for its marks. Lines break at spaces and between two
    /// buttons, since the game writes long inputs without spaces.
    pub(crate) fn lines(
        &self,
        text: &str,
        room: f32,
        icon: f32,
        width: impl Fn(&str) -> f32,
    ) -> Vec<Vec<PlacedPart>> {
        let length = |part: &Part| match part {
            Part::Text(text) => width(text),
            Part::Icon(_) => icon,
        };
        let space = width(" ");
        let mut lines = Vec::new();
        for paragraph in text.lines() {
            let mut line: Vec<PlacedPart> = Vec::new();
            for word in paragraph.split_whitespace() {
                for (i, block) in self.blocks(word).into_iter().enumerate() {
                    let end = line.last().map_or(0.0, |last| last.right);
                    let gap = if i == 0 && !line.is_empty() {
                        space
                    } else {
                        0.0
                    };
                    let wide: f32 = block.iter().map(length).sum();
                    let mut left = end + gap;
                    if !line.is_empty() && left + wide > room {
                        lines.push(std::mem::take(&mut line));
                        left = 0.0;
                    }
                    for part in block {
                        let right = left + length(&part);
                        push(&mut line, PlacedPart { part, left, right }, space);
                        left = right;
                    }
                }
            }
            if !line.is_empty() {
                lines.push(line);
            }
        }
        lines
    }

    /// The parts of a word, in blocks that a line can't break.
    fn blocks(&self, word: &str) -> Vec<Vec<Part>> {
        let mut blocks: Vec<Vec<Part>> = vec![vec![]];
        let mut was_button = false;
        let mut rest = word;
        while let Some(first) = rest.chars().next() {
            let mark = Control::at_start(rest)
                .and_then(|(control, length)| Some((self.part(control)?, length)));
            let (part, length) = match mark {
                Some((part, length)) => {
                    if was_button {
                        blocks.push(vec![]);
                    }
                    was_button = true;
                    (part, length)
                }
                None => {
                    was_button = false;
                    (Part::Text(first.into()), first.len_utf8())
                }
            };
            if let Some(block) = blocks.last_mut() {
                match (block.last_mut(), part) {
                    (Some(Part::Text(before)), Part::Text(text)) => before.push_str(&text),
                    (_, part) => block.push(part),
                }
            }
            rest = &rest[length..];
        }
        blocks
    }
}

/// Adds a part to a line. Words beside each other become one text.
fn push(line: &mut Vec<PlacedPart>, new: PlacedPart, space: f32) {
    if let Some(last) = line.last_mut()
        && let (Part::Text(before), Part::Text(text)) = (&mut last.part, &new.part)
    {
        if new.left > last.right + space / 2.0 {
            before.push(' ');
        }
        before.push_str(text);
        last.right = new.right;
    } else {
        line.push(new);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(own: ButtonMap) -> Icons<'static> {
        Icons {
            set: ButtonSet::Xbox,
            pictures: None,
            own,
        }
    }

    /// Lines with `<number>` for each picture, where a letter is 1 wide and a
    /// picture 2.
    fn shown(text: &str, room: f32, pictures: &Buttons, own: ButtonMap) -> Vec<String> {
        let icons = Icons {
            pictures: Some(pictures),
            ..plain(own)
        };
        let lines = icons.lines(text, room, 2.0, |t| t.chars().count() as f32);
        let line = |parts: Vec<PlacedPart>| {
            assert!(parts.windows(2).all(|p| p[0].right <= p[1].left));
            let (mut shown, mut end) = (String::new(), 0.0);
            for PlacedPart { part, left, right } in parts {
                if left > end {
                    shown.push(' ');
                }
                shown += &match part {
                    Part::Text(text) => text,
                    Part::Icon(texture) => format!("<{texture}>"),
                };
                end = right;
            }
            shown
        };
        lines.into_iter().map(line).collect()
    }

    /// Their textures are their places in the font.
    fn pictures() -> Buttons {
        Buttons::of(font_pictures().map(|(number, texture)| (number, (texture, [32.0; 2]))))
    }

    #[test]
    fn stars_have_pictures() {
        let known: Vec<_> = font_pictures().map(|(number, _)| number).collect();
        assert!((1..=5).all(|stars| known.contains(&star_picture(stars).unwrap())));
        assert_eq!(star_picture(6), Some(SIX_STARS));
        assert_eq!((star_picture(0), star_picture(7)), (None, None));
        assert!(!known.contains(&SIX_STARS));
    }

    #[test]
    fn descriptions_break_between_words() {
        let icons = plain(ButtonMap::default());
        let lines = |text: &str, room| {
            let lines = icons.lines(text, room, 2.0, |t| t.len() as f32);
            let texts = lines.into_iter().map(|line| match &line[..] {
                [only] => match &only.part {
                    Part::Text(text) => text.clone(),
                    Part::Icon(_) => panic!("there are no pictures"),
                },
                _ => panic!("not one text: {line:?}"),
            });
            texts.collect::<Vec<_>>()
        };
        let text = "A wave of energy.\nHold the button to charge it.";
        let expected = [
            "A wave of",
            "energy.",
            "Hold the",
            "button to",
            "charge it.",
        ];
        assert_eq!(lines(text, 12.0), expected);
        assert_eq!(lines("Kamehameha x", 5.0), ["Kamehameha", "x"]);
        assert!(lines("", 5.0).is_empty());
        // Without the game's art, the button's name.
        assert_eq!(lines("Press [BTN_4].", 99.0), ["Press Y."]);
        assert_eq!(lines("Use [LS_U] here", 99.0), ["Use Left Stick Up here"]);
    }

    #[test]
    fn marks_become_buttons() {
        let show = |text| shown(text, 99.0, &pictures(), ButtonMap::default()).concat();
        assert_eq!(
            show("Press [BTN_4], then [BTN_3]."),
            "Press <37>, then <39>."
        );
        assert_eq!(show("[LS_N][LS_U][LS_D]"), "<48><43><47>");
        assert_eq!(show("([L2]+[R2])"), "(<55>+<50>)");
        // Other brackets are text.
        assert_eq!(show("[Always] [BTN_9] [LS_N"), "[Always] [BTN_9] [LS_N");
    }

    #[test]
    fn long_inputs_break_between_buttons() {
        let text = "Input [BTN_4][BTN_3][BTN_4][BTN_3], then go";
        let lines = shown(text, 11.0, &pictures(), ButtonMap::default());
        assert_eq!(lines, ["Input <37><39>", "<37><39>, then", "go"]);
    }

    #[test]
    fn a_comma_stays_at_its_button() {
        let lines = shown("[BTN_4][BTN_3], go", 4.5, &pictures(), ButtonMap::default());
        assert_eq!(lines, ["<37>", "<39>,", "go"]);
    }

    #[test]
    fn marks_follow_the_players_controls() {
        let own = ButtonMap {
            heavy: pad::RB,
            light: 0,
            ..ButtonMap::default()
        };
        let lines = shown("[BTN_4] or [BTN_3]", 99.0, &pictures(), own);
        // Nothing is on the light attack.
        assert_eq!(lines, ["<53> or [BTN_3]"]);
    }

    #[test]
    fn every_control_has_a_picture_and_a_name() {
        for (mark, control) in Control::MARKS {
            let icon = ButtonSet::Xbox.icon(control, &ButtonMap::default());
            let icon = icon.unwrap_or_else(|| panic!("{mark}"));
            let is_known = font_pictures().any(|(number, _)| number == icon.picture);
            assert!(is_known && !icon.name.is_empty(), "{mark}");
        }
    }
}

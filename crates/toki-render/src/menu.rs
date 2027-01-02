//! A menu over the finished frame: a panel with a list of items, one of them
//! selected.
//!
//! Drawn with the game's own art ([`MenuArt`]). The game's menus are `.iggy`
//! movies, which the engine can't play; the places, sizes and tints were read
//! from the movie of its pause menu (`POPUP_PAUSE.iggy`), and the parts of the
//! pictures that stretch from `CMN_MENU_BATTLE.iggy`. Without the art, the
//! engine draws plain boxes with about the same places and colours.
//! [`crate::options`] draws the options with the same parts.

use std::collections::HashMap;
use std::f32::consts::TAU;

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Blend, Sprite};
use toki_formats::iggytex::iggytex_textures;
use toki_sim::pad::ButtonMap;

use crate::button_text::{ButtonSet, Icons, SIX_STARS, SIX_STARS_TEXTURE, font_pictures};
use crate::dialog;
use crate::grip_pictures;
use crate::hud::{Align, HudPlace, HudText, LAYOUT_WIDTH, Side, WHITE, layout_scale, to_screen};
use crate::menu_motion::{FADE, MenuMotion, Moment, PAGE, Pose, WINDOW as WINDOW_MOTION};
use crate::menu_placeholder;
use crate::options::{self, Dialog, Emblem, Kind, Name, Options};
use crate::select::{ShownButton, button_sprite};
use crate::sprite::SpritePass;
use crate::title;

/// In pixels of the game's layout.
const ITEM_WIDTH: f32 = 352.0;
const ITEM_HEIGHT: f32 = 33.0;
/// From one item to the next.
const ITEM_STEP: f32 = 34.0;
/// Between the items and the edge of the panel, at the sides and above.
const PADDING: [f32; 2] = [17.0, 33.0];
pub(crate) const BORDER: f32 = 3.0;
/// How far the light around the panel reaches, and in how many steps.
const GLOW: f32 = 9.0;
const GLOW_STEPS: u8 = 3;
/// The corners that are cut off the panel and the items.
pub(crate) const PANEL_CUT: f32 = 22.0;
pub(crate) const ITEM_CUT: f32 = 6.0;
pub(crate) const TEXT_SIZE: f32 = 21.0;
const HINT_SIZE: f32 = 18.0;
/// The middle of the layout, where the panel is.
const MIDDLE: [f32; 2] = [640.0, 360.0];

/// Colours from top to bottom, as the game writes them (sRGB).
pub(crate) type Gradient = [[f32; 4]; 2];
/// How dark the battle gets behind the menus, and behind the training settings
/// (`POPUP_TRAINING.iggy`; both measured in footage).
const DIM: f32 = 0.5;
const TRAINING_DIM: f32 = 0.28;
pub(crate) const BORDER_COLOR: [f32; 4] = [0.94, 0.95, 0.86, 1.0];
const GLOW_COLOR: [f32; 4] = [0.75, 0.9, 1.0, 0.18];
pub(crate) const PANEL: Gradient = [[0.25, 0.33, 0.58, 1.0], [0.48, 0.68, 0.92, 1.0]];
pub(crate) const ITEM: Gradient = [[0.16, 0.27, 0.43, 1.0], [0.25, 0.41, 0.6, 1.0]];
pub(crate) const SELECTED: Gradient = [[0.95, 0.82, 0.52, 1.0], [0.88, 0.7, 0.38, 1.0]];
pub(crate) const SELECTED_TEXT: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// The text of an item that can't be used now.
pub(crate) const OFF_TEXT: [f32; 4] = [1.0, 1.0, 1.0, 0.5];

/// The window's picture is this wide and tall. Only its middle, between these
/// two places, stretches.
pub(crate) const WINDOW_SIZE: f32 = 512.0;
pub(crate) const WINDOW_STRETCH: [f32; 2] = [192.0, 320.0];
/// Pixels of the pictures for one of the layout.
const TEXTURE_SCALE: f32 = 1.5;
/// The size of the window: its width, its height without items, and what each
/// item adds.
const WINDOW_WIDTH: f32 = 474.0;
const WINDOW_HEIGHT: f32 = 350.0;

/// The pictures of the items are this wide and tall, and only the middle
/// stretches sideways.
pub(crate) const PLATE_SIZE: f32 = 64.0;
pub(crate) const PLATE_STRETCH: [f32; 2] = [16.0, 48.0];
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
    Rebind,
    Clear,
    Return,
    /// Returns too, while B can be one of the buttons to choose from.
    Cancel,
    Default,
    /// Goes back from choosing a character.
    Leave,
    /// Shows the skills of a character.
    Skill,
    /// Picks a character or stage.
    Random,
    /// Opens the list of music for the battle.
    Music,
    /// Finds rows of a list by their names.
    Search,
    /// Tries a created character in a battle.
    Battle,
    /// Leaves the result of a quest.
    Next,
}

impl Hint {
    const ALL: [Self; 13] = [
        Self::Confirm,
        Self::Rebind,
        Self::Clear,
        Self::Return,
        Self::Cancel,
        Self::Default,
        Self::Leave,
        Self::Skill,
        Self::Random,
        Self::Music,
        Self::Search,
        Self::Battle,
        Self::Next,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Confirm => "Confirm",
            Self::Rebind => "Rebind action",
            Self::Clear => "Clear",
            Self::Return | Self::Cancel => "Return",
            Self::Default => "Default",
            Self::Leave => "Cancel",
            Self::Skill => "Skill",
            Self::Random => "Random",
            Self::Music => "Music Settings",
            Self::Search => "Search",
            Self::Battle => "Preview Battle",
            Self::Next => "Next",
        }
    }

    fn button(self) -> &'static str {
        match self {
            Self::Confirm | Self::Rebind | Self::Next => "A",
            Self::Clear | Self::Random | Self::Search | Self::Battle => "Y",
            Self::Return | Self::Leave => "B",
            Self::Cancel => "Start",
            Self::Music => "View",
            Self::Default | Self::Skill => "X",
        }
    }

    /// The number of the button's picture ([`MenuArt::button`]).
    fn picture(self) -> u16 {
        match self {
            Self::Confirm | Self::Rebind | Self::Next => 400,
            Self::Clear | Self::Random | Self::Search | Self::Battle => 403,
            Self::Return | Self::Leave => 401,
            Self::Cancel => 407,
            Self::Music => 406,
            Self::Default | Self::Skill => 402,
        }
    }
}

/// A hint, and where the middle of its button and its text go on the layout.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedHint {
    hint: Hint,
    button: f32,
    text: f32,
    /// Where its text ends.
    end: f32,
}

/// The hint at this place of a screen of `size` pixels.
pub fn hint_at(hints: &[PlacedHint], [x, y]: [f32; 2], size: (u32, u32)) -> Option<Hint> {
    let half = BUTTON_SIZE / 2.0;
    let is_on = |placed: &&PlacedHint| {
        let [left, top] = [placed.button - half, HINTS_Y - half];
        let [left, top] = to_screen([left, top], Side::Right, size);
        let [right, bottom] = to_screen([placed.end, HINTS_Y + half], Side::Right, size);
        (left..right).contains(&x) && (top..bottom).contains(&y)
    };
    hints.iter().find(is_on).map(|placed| placed.hint)
}

/// The game's pictures of its menus.
#[derive(Debug, Clone)]
pub struct MenuArt {
    /// In the order of the constants from [`WINDOW`] to [`OWN_EMBLEMS`], then the
    /// buttons.
    textures: Vec<RgbaImage>,
    /// The textures of the pictures of buttons and keys, by their number.
    buttons: HashMap<u16, usize>,
}

/// `cmn_plt_window01_s`.
pub(crate) const WINDOW: usize = 0;
/// `cmn_btn01`: the upper half is an item's plate. The lower half is the light
/// left part of a row with a value.
pub(crate) const PLATE: usize = 1;
/// `cmn_btn02`: what is added to the plate of the selected item, without a
/// colour.
pub(crate) const SELECTED_PLATE: usize = 2;
/// `cmn_plt_window01`.
pub(crate) const LARGE_WINDOW: usize = 3;
/// `cmn_btn_lr`: the yellow plate of a page's name.
pub(crate) const TAB: usize = 4;
/// `cmn_arw01`: what points to the value before. The next one is its mirror
/// image.
pub(crate) const ARROW: usize = 5;
/// LB and RB beside each other.
pub(crate) const TAB_BUTTONS: usize = 6;
/// `cmn_mb_scroll`: the groove, and the knob to the right of it.
pub(crate) const SCROLL: usize = 7;
/// `cmn_plt_list`: the dark field behind a list.
pub(crate) const FIELD: usize = 8;
/// `cmn_plt_menu01_off` and `_on`: the plates of the first page.
pub(crate) const PAGE_PLATE: usize = 9;
pub(crate) const SELECTED_PAGE_PLATE: usize = 10;
/// `cmn_plt_spin01`: the dark plate behind a value.
pub(crate) const VALUE: usize = 11;
/// `cmn_plt_winheader01`: the light plate at the top of a window, behind its
/// name.
pub(crate) const HEADER: usize = 12;
/// The plate behind what a skill uses. It lets more through than [`VALUE`] and
/// has a light edge.
pub(crate) const COST: usize = 13;
/// The strip behind the hints.
const STRIP: usize = 14;
/// Bars of ten and of five parts, each empty and full.
pub(crate) const BARS: usize = 15;
/// The parts of the title's emblem from back to front.
pub(crate) const GLOW_DISC: usize = 16;
pub(crate) const ARCS: usize = 17;
pub(crate) const TICKS: usize = 18;
pub(crate) const RING: usize = 19;
pub(crate) const CLOUDS: usize = 20;
/// The strip behind the description.
pub(crate) const GUIDE: usize = 21;
/// The mark of what is chosen in a list.
pub(crate) const CHECK: usize = 22;
/// `cmn_plt_cmnwin`: the window of a question.
pub(crate) const DIALOG: usize = 23;
/// The ring of light of a window that waits: the ring, its shadow and its
/// outline below each other.
pub(crate) const WAIT_RING: usize = 24;
/// Two textures with emblems ([`crate::options::Emblem`]), and the Capsule
/// Corporation's disc behind them.
pub(crate) const EMBLEMS: usize = 25;
pub(crate) const EMBLEM_DISC: usize = 27;
/// The window in which the game's lists show what an item does.
pub(crate) const DETAILS: usize = 28;
/// The emblems that the game has no fitting picture for. They are drawn for the
/// engine.
pub(crate) const OWN_EMBLEMS: usize = 29;

impl MenuArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 12] = [
        "data/ui/iggy/CMN_MENU_BATTLE_en.iggytex",
        "data/ui/iggy/BTNGUIDE.iggytex",
        "data/ui/iggy/OPTION.iggytex",
        "data/ui/iggy/CMNTITLE_BATTLE_en.iggytex",
        "data/ui/iggy/GUIDEWINDOW.iggytex",
        "data/ui/iggy/OPTION_LIST.iggytex",
        "data/ui/iggy/CMNWIN.iggytex",
        "data/ui/iggy/CMNTITLE_en.iggytex",
        "data/ui/iggy/ITEMLIST_DETAILS.iggytex",
        "data/ui/sprite/COMMAND_en.emb",
        "data/system/iggy/sysfont01_ab.iggytex",
        "data/system/iggy/sysfont01_ab.iggyted",
    ];
    /// The textures of the movies' files, in the order of the constants.
    const MOVIE_TEXTURES: [&'static [usize]; 9] = [
        &[24, 2, 3, 23, 0, 1, 4, 13, 17, 19, 20, 21, 16, 18],
        &[0],
        &[12],
        &[7, 5, 6, 8, 3],
        &[0],
        &[0],
        &[0, 1],
        &[0, 1, 4],
        &[0],
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(files: [&[u8]; 12]) -> Result<Self, String> {
        let [movies @ .., command, font, newer_font] = files;
        let mut textures = Vec::new();
        for ((file, indices), path) in movies.iter().zip(Self::MOVIE_TEXTURES).zip(Self::PATHS) {
            let part = movie_textures(file, indices).map_err(|e| format!("{path}: {e}"))?;
            textures.extend(part);
        }
        textures.push(menu_placeholder::own_emblems());
        let mut buttons = HashMap::new();
        let failed = |e: String| format!("{}: {e}", Self::PATHS[9]);
        let command = Emb::parse(command).map_err(|e| failed(e.to_string()))?;
        for entry in &command.entries {
            if let Some(number) = entry.name.as_deref().and_then(button_number) {
                let image = decode_dds(&entry.data).map_err(|e| failed(e.to_string()))?;
                buttons.insert(number, textures.len());
                textures.push(image);
            }
        }
        let (numbers, indices): (Vec<_>, Vec<_>) = font_pictures().unzip();
        let pictures = movie_textures(font, &indices);
        let pictures = pictures.map_err(|e| format!("{}: {e}", Self::PATHS[10]))?;
        let newer = movie_textures(newer_font, &[SIX_STARS_TEXTURE]);
        let newer = newer.map_err(|e| format!("{}: {e}", Self::PATHS[11]))?;
        let numbers = numbers.into_iter().chain([SIX_STARS]);
        for (number, image) in numbers.zip(pictures.into_iter().chain(newer)) {
            buttons.insert(number, textures.len());
            textures.push(image);
        }
        for (_, number, image) in grip_pictures::all() {
            buttons.insert(number, textures.len());
            textures.push(image);
        }
        for hint in Hint::ALL {
            if !buttons.contains_key(&hint.picture()) {
                return Err(failed(format!("no picture of {}", hint.button())));
            }
        }
        Ok(Self { textures, buttons })
    }

    /// Simple pictures of the same sizes that are drawn for the engine, for a
    /// menu without the game's files. Only the buttons of the hints have any.
    pub fn placeholder() -> Self {
        let mut textures = menu_placeholder::textures();
        textures.push(menu_placeholder::own_emblems());
        let mut buttons = HashMap::new();
        for (number, image) in menu_placeholder::buttons() {
            buttons.insert(number, textures.len());
            textures.push(image);
        }
        Self { textures, buttons }
    }

    #[cfg(test)]
    pub(crate) fn textures(&self) -> &[RgbaImage] {
        &self.textures
    }
}

/// Which button or key this texture of `COMMAND_en.emb` shows, if any:
/// Windows' key codes with 1 to 6 for the mouse, and from 384 the Xbox pad.
fn button_number(name: &str) -> Option<u16> {
    let number = name.strip_prefix("kb_")?.strip_suffix("_int.dds")?;
    let number = number.parse().ok()?;
    matches!(number, 1..=223 | 384..=411).then_some(number)
}

/// The textures of [`MenuArt`] on the graphics card: their sizes on the layout.
#[derive(Debug, Default)]
pub(crate) struct Buttons(HashMap<u16, (usize, [f32; 2])>);

impl Buttons {
    fn new(art: &MenuArt) -> Self {
        let size = |i: usize| [art.textures[i].width, art.textures[i].height];
        let buttons = art.buttons.iter();
        Self(
            buttons
                .map(|(&number, &i)| (number, (i, size(i).map(|l| l as f32 / TEXTURE_SCALE))))
                .collect(),
        )
    }

    pub(crate) fn of(pictures: impl Iterator<Item = (u16, (usize, [f32; 2]))>) -> Self {
        Self(pictures.collect())
    }

    /// The texture of a picture and its size.
    pub(crate) fn get(&self, number: u16) -> Option<(usize, [f32; 2])> {
        self.0.get(&number).copied()
    }
}

/// These textures of an `.iggytex` file.
pub(crate) fn movie_textures(iggytex: &[u8], indices: &[usize]) -> Result<Vec<RgbaImage>, String> {
    let files = iggytex_textures(iggytex).map_err(|e| e.to_string())?;
    let textures = indices.iter().map(|&index| {
        let file = files.get(index).ok_or(format!("no texture {index}"))?;
        let image = decode_dds(file).map_err(|e| e.to_string())?;
        Ok(with_straight_alpha(image))
    });
    textures.collect()
}

/// The colours in the movies' textures are already multiplied by their alpha
/// (found by comparing the window with footage), and [`SpritePass`] does that
/// itself.
pub(crate) fn with_straight_alpha(mut image: RgbaImage) -> RgbaImage {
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
pub(crate) type Rect = [f32; 4];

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

pub(crate) fn grown([left, top, right, bottom]: Rect, by: [f32; 2]) -> Rect {
    [left - by[0], top - by[1], right + by[0], bottom + by[1]]
}

pub(crate) fn quad(corners: [[f32; 2]; 4], colors: [[f32; 4]; 4]) -> Sprite {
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
pub(crate) fn cut_box(
    rect: Rect,
    cut: f32,
    [from, to]: Gradient,
    side: Side,
    size: (u32, u32),
) -> [Sprite; 2] {
    let [left, top, right, bottom] = rect;
    let color = |y: f32| {
        let share = (y - top) / (bottom - top);
        std::array::from_fn(|i| from[i] + (to[i] - from[i]) * share)
    };
    let part = |corners: [[f32; 2]; 4]| {
        quad(
            corners.map(|c| to_screen(c, side, size)),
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
pub(crate) fn stretched(from: f32, length: f32, picture: f32, [a, b]: [f32; 2]) -> [(f32, f32); 4] {
    let to = from + length;
    [
        (from, 0.0),
        (from + a, a / picture),
        (to - (picture - b), b / picture),
        (to, 1.0),
    ]
}

/// A picture whose columns and rows are at these places ([`stretched`]).
pub(crate) fn picture(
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
fn hint_sprites(hints: &[PlacedHint], buttons: &Buttons, size: (u32, u32)) -> Vec<Sprite> {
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
        let Some((texture, _)) = buttons.get(placed.hint.picture()) else {
            continue;
        };
        let column = row(placed.button + BUTTON_OFFSET, BUTTON_SIZE);
        let row = row(HINTS_Y + BUTTON_OFFSET, BUTTON_SIZE);
        sprites.extend(picture(texture, &column, &row, Side::Right, size));
    }
    sprites
}

/// How far the light of what is selected is on its way from its first look to
/// its second and back.
pub(crate) fn pulse_share(seconds: f32) -> f32 {
    0.5 - 0.5 * (seconds / PULSE_SECONDS * TAU).cos()
}

/// What is added to the selected item this long after it was selected.
fn pulse(seconds: f32) -> [f32; 4] {
    let share = pulse_share(seconds);
    std::array::from_fn(|i| PULSE[0][i] + (PULSE[1][i] - PULSE[0][i]) * share)
}

/// The plate of a selected item: what is added to it, `seconds` after it was
/// selected.
pub(crate) fn lit(plate: Vec<Sprite>, seconds: f32) -> impl Iterator<Item = Sprite> {
    let [r, g, b, a] = pulse(seconds);
    plate.into_iter().map(move |sprite| Sprite {
        colors: [[1.0, 1.0, 1.0, a]; 4],
        fade: [r, g, b, 1.0],
        blend: Blend::Add,
        ..sprite
    })
}

pub(crate) fn dim((width, height): (u32, u32), alpha: f32) -> Sprite {
    let (width, height) = (width as f32, height as f32);
    let screen = [[0.0, 0.0], [width, 0.0], [0.0, height], [width, height]];
    quad(screen, [[0.0, 0.0, 0.0, alpha]; 4])
}

/// Where hints go. `width` says how wide a line of a size is.
pub fn place_hints(hints: &[Hint], width: impl Fn(&str, f32) -> f32) -> Vec<PlacedHint> {
    let mut next = HINTS_END;
    let place = |&hint: &Hint| {
        let end = next;
        let text = end - width(hint.label(), TEXT_SIZE);
        let button = text - BUTTON_TO_TEXT;
        next = button - TEXT_TO_BUTTON;
        PlacedHint {
            hint,
            button,
            text,
            end,
        }
    };
    let mut hints: Vec<_> = hints.iter().rev().map(place).collect();
    hints.reverse();
    hints
}

/// The text of the hints, beside the pictures of [`hint_sprites`].
fn hint_text(hints: &[PlacedHint], has_art: bool) -> Vec<HudText> {
    let line = |placed: &PlacedHint| {
        let label = placed.hint.label();
        let (x, line) = if has_art {
            (placed.text, label.to_owned())
        } else {
            let start = placed.button - BUTTON_TO_TEXT / 2.0;
            (start, format!("{}: {label}", placed.hint.button()))
        };
        HudText {
            place: HudPlace::Layout {
                side: Side::Right,
                x,
                y: HINTS_Y,
                align: Align::Left,
            },
            lines: vec![line],
            size: if has_art { TEXT_SIZE } else { HINT_SIZE },
            color: WHITE,
            has_outline: !has_art,
            max_width: None,
            accent: None,
        }
    };
    hints.iter().map(line).collect()
}

impl Menu {
    /// Drawn with [`MenuArt`], `seconds` after the item was selected.
    fn art_sprites(&self, size: (u32, u32), seconds: f32) -> Vec<Sprite> {
        let count = self.items.len();
        let height = WINDOW_HEIGHT + count as f32 * ITEM_STEP;
        let [columns, rows] = [(MIDDLE[0], WINDOW_WIDTH), (MIDDLE[1], height)]
            .map(|(middle, l)| stretched(middle - l / 2.0, l, WINDOW_SIZE, WINDOW_STRETCH));
        let mut sprites = picture(WINDOW, &columns, &rows, Side::Center, size);

        let left = MIDDLE[0] - PLATE_WIDTH / 2.0;
        let columns = stretched(left, PLATE_WIDTH, PLATE_SIZE, PLATE_STRETCH);
        for index in 0..count {
            let [_, top, ..] = item_rect(index, count);
            let top = top + (ITEM_STEP - PLATE_SIZE) / 2.0;
            let rows = |end| [(top, 0.0), (top + PLATE_SIZE, end)];
            let part = |texture, end| picture(texture, &columns, &rows(end), Side::Center, size);
            sprites.extend(part(PLATE, 0.5));
            if index == self.selected {
                sprites.extend(lit(part(SELECTED_PLATE, 1.0), seconds));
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

        let mut sprites = Vec::new();
        for step in (1..=GLOW_STEPS).rev() {
            let reach = GLOW * f32::from(step) / f32::from(GLOW_STEPS);
            let glow = grown(border, [reach; 2]);
            sprites.extend(cut_box(
                glow,
                PANEL_CUT,
                [GLOW_COLOR; 2],
                Side::Center,
                size,
            ));
        }
        sprites.extend(cut_box(
            border,
            PANEL_CUT,
            [BORDER_COLOR; 2],
            Side::Center,
            size,
        ));
        sprites.extend(cut_box(panel, PANEL_CUT, PANEL, Side::Center, size));
        for index in 0..count {
            let colors = if index == self.selected {
                SELECTED
            } else {
                ITEM
            };
            let rect = item_rect(index, count);
            sprites.extend(cut_box(rect, ITEM_CUT, colors, Side::Center, size));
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
                color: text_color(item.is_on, index == self.selected),
                has_outline: false,
                max_width: None,
                accent: None,
            }
        });
        items.collect()
    }
}

pub(crate) fn text_color(is_on: bool, is_selected: bool) -> [f32; 4] {
    match (is_on, is_selected) {
        (false, _) => OFF_TEXT,
        (true, true) => SELECTED_TEXT,
        (true, false) => WHITE,
    }
}

/// What is shown over the battle.
#[derive(Debug, Clone, PartialEq)]
pub enum Page {
    Menu(Menu),
    Options(Box<Options>),
    Window(Window),
}

/// A window on its own, which says something or waits for something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub dialog: Dialog,
    pub hints: Vec<Hint>,
}

impl Page {
    pub fn hints(&self) -> &[Hint] {
        match self {
            Self::Menu(menu) => &menu.hints,
            Self::Options(options) => &options.hints,
            Self::Window(window) => &window.hints,
        }
    }

    /// Pages with different names take each other's place.
    pub(crate) fn name(&self) -> Name {
        self.selected().0
    }

    /// How dark the battle behind it gets, if at all.
    pub(crate) fn dim(&self) -> Option<f32> {
        match self {
            Self::Menu(_) => Some(DIM),
            Self::Options(options) => match options.kind {
                Kind::Choices => None,
                Kind::Training => Some(TRAINING_DIM),
                _ => Some(DIM),
            },
            // The window has its own darkness.
            Self::Window(_) => None,
        }
    }

    /// Changes when something else is selected.
    pub(crate) fn selected(&self) -> (Name, usize) {
        match self {
            Self::Menu(menu) => ("".into(), menu.selected),
            Self::Options(options) => (options.subtitle.clone(), options.selected),
            Self::Window(_) => ("window".into(), 0),
        }
    }
}

/// Draws a [`Page`] over a finished frame.
pub struct MenuPass {
    sprites: SpritePass,
    /// The pictures of buttons and keys. None without the game's art.
    buttons: Option<Buttons>,
    /// The texture of the first of the [`TITLES`].
    first_title: usize,
    /// Whether there is a picture for the panel of a demonstration. Its texture
    /// comes after the titles.
    has_display: bool,
    motion: MenuMotion,
}

impl MenuPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        art: Option<&MenuArt>,
    ) -> Self {
        let mut textures = art.map_or(vec![], |art| art.textures.clone());
        let first_title = textures.len();
        textures.extend(TITLES.map(title::picture));
        textures.push(RgbaImage {
            width: 1,
            height: 1,
            mips: vec![vec![0, 0, 0, 255]],
        });
        Self {
            sprites: SpritePass::new(device, queue, format, &textures),
            buttons: art.map(Buttons::new),
            first_title,
            has_display: false,
            motion: MenuMotion::default(),
        }
    }

    /// See [`crate::Renderer::show_display`].
    pub(crate) fn show_display(&mut self, device: &wgpu::Device, view: Option<&wgpu::TextureView>) {
        self.has_display = view.is_some();
        if let Some(view) = view {
            let index = self.first_title + TITLES.len();
            self.sprites.set_texture(device, index, view);
        }
    }

    /// What is open now, or none. A menu that closed is still drawn while it
    /// leaves. `seconds` is a clock that also runs while the battle is paused.
    pub fn show(&mut self, page: Option<&Page>, seconds: f32) {
        self.motion.update(page, seconds);
    }

    /// The clock of the menu.
    pub fn seconds(&self) -> f32 {
        self.motion.moves().seconds
    }

    /// Whether nothing is left to draw.
    pub fn is_empty(&self) -> bool {
        self.motion.page().is_none()
    }

    /// The menu's layers from back to front. `own` are the player's buttons, for
    /// the texts that name one. `width` says how wide a line of a size is.
    pub fn layers(
        &self,
        size: (u32, u32),
        own: Option<&ButtonMap>,
        width: impl Fn(&str, f32) -> f32,
    ) -> Vec<MenuLayer> {
        let buttons = self.buttons.as_ref();
        let icons = Icons {
            set: ButtonSet::default(),
            pictures: buttons,
            own: own.copied().unwrap_or_default(),
        };
        let display = self.has_display.then_some(self.first_title + TITLES.len());
        layers(
            &self.motion,
            buttons,
            &icons,
            self.first_title,
            display,
            size,
            width,
        )
    }

    /// The hints of a screen of its own, and these buttons.
    pub(crate) fn hint_layer(
        &self,
        hints: &[PlacedHint],
        shown: &[ShownButton],
        size: (u32, u32),
    ) -> MenuLayer {
        let mut layer = MenuLayer {
            sprites: vec![],
            text: hint_text(hints, self.buttons.is_some()),
        };
        if let Some(buttons) = &self.buttons {
            layer.sprites = hint_sprites(hints, buttons, size);
            for button in shown {
                if let Some((texture, picture)) = buttons.get(button.number) {
                    layer
                        .sprites
                        .push(button_sprite(button, texture, picture, size));
                }
            }
        }
        layer
    }

    /// The title of a quest's result, which is not a page of the menu.
    pub(crate) fn result_title(
        &self,
        size: (u32, u32),
        seconds: f32,
        moment: Moment,
    ) -> Vec<Sprite> {
        let title = TITLES.iter().position(|t| *t == title::RESULTS);
        let title = title.map(|i| self.first_title + i);
        let emblem = (self.buttons.as_ref()).map(|_| Some((Emblem::Scroll, Pose::STILL)));
        options::title_sprites(size, seconds, moment, title, emblem)
    }

    /// The strip behind a description.
    pub(crate) fn guide(&self, size: (u32, u32)) -> Vec<Sprite> {
        options::guide_sprites(size, self.buttons.is_some())
    }

    /// Draws the pictures of one layer. The next one needs another submission,
    /// because it uses the same buffer.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        layer: &MenuLayer,
    ) {
        (self.sprites).draw(device, queue, encoder, target, size, &layer.sprites);
    }
}

/// Pictures from back to front, and the text over them.
#[derive(Default)]
pub struct MenuLayer {
    pub sprites: Vec<Sprite>,
    pub text: Vec<HudText>,
}

/// The titles of the pages drawn here.
const TITLES: [&str; 5] = [
    title::OPTIONS,
    title::MODE_SELECT,
    title::CREATE_CHARACTER,
    title::RESULTS,
    title::PARALLEL_QUESTS,
];

/// The menu, and over it the window of a question and the hints.
fn layers(
    motion: &MenuMotion,
    buttons: Option<&Buttons>,
    icons: &Icons,
    first_title: usize,
    display: Option<usize>,
    size: (u32, u32),
    width: impl Fn(&str, f32) -> f32,
) -> Vec<MenuLayer> {
    let mut layers = vec![MenuLayer::default()];
    let add = |layers: &mut Vec<MenuLayer>,
               mut new: Vec<Sprite>,
               mut new_text: Vec<HudText>,
               side,
               pose: Pose| {
        pose.sprites(&mut new, MIDDLE, side, size);
        pose.text(&mut new_text, MIDDLE);
        if let Some(layer) = layers.last_mut() {
            layer.sprites.extend(new);
            layer.text.extend(new_text);
        }
    };
    let moves = motion.moves();
    if let Some((alpha, pose)) = motion.dim() {
        add(
            &mut layers,
            vec![dim(size, alpha)],
            vec![],
            Side::Center,
            pose,
        );
    }
    // A character can stand between the dark and the menu.
    layers.push(MenuLayer::default());
    if let Some(moment) = motion.title() {
        if motion.has_title() {
            let title = motion.title_line().unwrap_or(title::OPTIONS);
            let texture = TITLES.iter().position(|t| *t == title);
            debug_assert!(texture.is_some(), "no picture of the title {title}");
            let texture = texture.map(|i| first_title + i);
            let emblem = buttons.map(|_| motion.emblem());
            let title = options::title_sprites(size, moves.seconds, moment, texture, emblem);
            add(&mut layers, title, vec![], Side::Top, Pose::STILL);
        }
        // The game's list of quests has no line of help.
        let is_quests = |page: &Page| matches!(page, Page::Options(o) if o.kind == Kind::Quests);
        if !motion.page().is_some_and(|(page, _)| is_quests(page)) {
            let strip = options::guide_sprites(size, buttons.is_some());
            add(&mut layers, strip, vec![], Side::Top, moment.pose(&FADE));
        }
    }
    if let Some((name, pose)) = motion.subtitle() {
        add(
            &mut layers,
            vec![],
            vec![options::subtitle_text(name)],
            Side::Top,
            pose,
        );
    }
    if let Some((page, moment)) = motion.page() {
        let (mut sprites, side, motion) = match page {
            Page::Menu(menu) => {
                let sprites = match buttons {
                    Some(_) => menu.art_sprites(size, moves.selected_for),
                    None => menu.plain_sprites(size),
                };
                (sprites, Side::Center, &WINDOW_MOTION)
            }
            Page::Options(options) => {
                let sprites = match buttons {
                    Some(buttons) => options.art_sprites(buttons, size, &moves),
                    None => options.plain_sprites(size),
                };
                let motion = match options.kind {
                    Kind::Training => &WINDOW_MOTION,
                    _ => &PAGE,
                };
                (sprites, options.side(), motion)
            }
            // It is drawn below, like a window over a page.
            Page::Window(_) => (vec![], Side::Center, &WINDOW_MOTION),
        };
        let mut text = match page {
            Page::Menu(menu) => menu.text(),
            Page::Options(options) => options.text(buttons),
            Page::Window(_) => vec![],
        };
        if let Page::Options(options) = page
            && let Some(demonstration) = &options.demonstration
        {
            sprites.extend(demonstration.sprites(buttons, display, size, &width));
            text.extend(demonstration.text(buttons.is_some(), display.is_some(), &width));
            let (pictures, words) = demonstration.described(icons, size, &width);
            sprites.extend(pictures);
            text.extend(words);
        }
        if let Page::Options(options) = page
            && let Some(soul) = &options.soul
        {
            let (pictures, words) = soul.drawn(buttons.is_some(), icons, size, &width);
            sprites.extend(pictures);
            text.extend(words);
        }
        add(&mut layers, sprites, text, side, moment.pose(motion));
    }
    if let Some((dialog, pose, answered_for)) = motion.dialog() {
        layers.push(MenuLayer::default());
        let still = Pose { scale: 1.0, ..pose };
        add(
            &mut layers,
            vec![dialog::dim(size)],
            vec![],
            Side::Center,
            still,
        );
        let text_width = dialog.width(&width);
        let sprites = match buttons {
            Some(_) => dialog.art_sprites(text_width, size, moves.seconds, answered_for),
            None => dialog.plain_sprites(text_width, size, answered_for),
        };
        add(
            &mut layers,
            sprites,
            dialog.text(text_width),
            Side::Center,
            pose,
        );
    }
    // A question does not darken the description, as in the game.
    if let Some((description, alpha)) = motion.description() {
        let line = options::description_text(description);
        let pose = Pose {
            alpha,
            ..Pose::STILL
        };
        add(&mut layers, vec![], vec![line], Side::Top, pose);
    }
    if let Some((hints, pose)) = motion.hints() {
        let hints = place_hints(hints, width);
        let sprites = buttons.map_or(vec![], |buttons| hint_sprites(&hints, buttons, size));
        let text = hint_text(&hints, buttons.is_some());
        add(&mut layers, sprites, text, Side::Right, pose);
    }
    layers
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
                    let all = sprites.iter().flat_map(|s| s.corners).map(|c| c[i]);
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
        let width = |line: &str, _| line.len() as f32 * 10.0;
        let hints = place_hints(&[Hint::Confirm, Hint::Return], width);
        let [confirm, back] = hints.clone().try_into().unwrap();
        assert_eq!((confirm.hint, back.hint), (Hint::Confirm, Hint::Return));
        assert_eq!(back.text + 60.0, HINTS_END);
        assert_eq!(confirm.text + 70.0 + TEXT_TO_BUTTON, back.button);
        assert!(confirm.button < confirm.text);

        // The strip reaches the edge of the screen, and nothing is outside.
        let size = (1280, 720);
        let sprites = hint_sprites(&hints, &Buttons::default(), size);
        let right = |s: &Sprite| s.corners.map(|c| c[0]).into_iter().fold(0.0, f32::max);
        assert_eq!(sprites.iter().map(right).fold(0.0, f32::max), 1280.0);
        assert!(hint_sprites(&[], &Buttons::default(), size).is_empty());

        assert_eq!(
            hint_at(&hints, [back.text, HINTS_Y], size),
            Some(Hint::Return)
        );
        assert_eq!(
            hint_at(&hints, [confirm.button, HINTS_Y], size),
            Some(Hint::Confirm)
        );
        assert_eq!(hint_at(&hints, [back.text, 100.0], size), None);
    }

    #[test]
    fn finds_the_pictures_of_buttons() {
        assert_eq!(button_number("kb_400_int.dds"), Some(400));
        assert_eq!(button_number("kb_081_int.dds"), Some(81));
        assert_eq!(button_number("kb_336_int.dds"), None);
        assert_eq!(button_number("kb_013_ger.dds"), None);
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

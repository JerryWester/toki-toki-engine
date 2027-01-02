//! The pages of the options: a title, a list of rows with values, a
//! description and hints.
//!
//! Drawn with the game's own art, like the other menus ([`crate::menu`]). The
//! places come from the game's movies (`OPTION.iggy`, `OPTION_LIST.iggy`,
//! `CMNTITLE_BATTLE.iggy` and `GUIDEWINDOW.iggy`), and where the exe puts each
//! movie on the screen was measured in footage. Without the art, the engine
//! draws plain boxes at the same places.

use std::borrow::Cow;
use std::f32::consts::FRAC_PI_2;

use toki_formats::ems::{Blend, Sprite};
use toki_formats::skill::{SkillCost, SkillFacts, SkillType};

use crate::button_text::{Icons, Part, PlacedPart, SOUL_PICTURE, skill_picture, star_picture};
use crate::color_mix::{HSV_ENDS, rgb_of_hsv};
use crate::hud::{
    Align, HudPlace, HudText, LAYOUT_HEIGHT, LAYOUT_WIDTH, Side, WHITE, layout_scale, to_screen,
};
use crate::menu::{
    ARCS, ARROW, BARS, BORDER, BORDER_COLOR, Buttons, CHECK, CLOUDS, COST, DETAILS, EMBLEM_DISC,
    EMBLEMS, FIELD, GLOW_DISC, GUIDE, Gradient, HEADER, Hint, ITEM, ITEM_CUT, LARGE_WINDOW,
    OFF_TEXT, OWN_EMBLEMS, PAGE_PLATE, PANEL, PANEL_CUT, PLATE, PLATE_SIZE, PLATE_STRETCH, RING,
    Rect, SCROLL, SELECTED, SELECTED_PAGE_PLATE, SELECTED_PLATE, SELECTED_TEXT, TAB, TAB_BUTTONS,
    TEXT_SIZE, TICKS, VALUE, WINDOW, WINDOW_SIZE, WINDOW_STRETCH, cut_box, grown, lit, picture,
    quad, stretched, text_color,
};
use crate::menu_motion::{Moment, Moves, Pose, TITLE_DISC, TITLE_LINE, TITLE_RING};
use crate::quest_menu::QuestPage;
use crate::room_list::{self, RoomLine};
use crate::stat_chart::ChartValues;
use crate::team_panel::{Member, RISE, plates};
use crate::title;

/// The whole menu keeps to the top of screens that are taller than the layout,
/// as the hints do.
const SIDE: Side = Side::Top;
/// From one row to the next, and from one plate of the first page to the next.
const ROW_STEP: f32 = 34.0;
const PAGE_STEP: f32 = 46.0;

/// The middle of the emblem's rings.
const EMBLEM: [f32; 2] = [119.0, 73.7];
/// The middle of what is inside of them, and its size. An emblem is half as
/// large as the disc behind it, or the clouds.
const EMBLEM_INSIDE: [f32; 2] = [EMBLEM[0], EMBLEM[1] - 2.35];
const EMBLEM_INSIDE_SIZE: f32 = 256.0;
/// Emblems in a row and in a column of their texture.
const EMBLEM_CELLS: f32 = 4.0;
/// The rings turn clockwise, a quarter in this many seconds (the movie's steps;
/// which of them is the fast one was measured in footage).
const ARCS_QUARTER: f32 = 400.0 / 60.0;
const TICKS_QUARTER: f32 = 800.0 / 60.0;
/// The left top corner of the title's picture ([`title::SIZE`]).
const TITLE_PLACE: [f32; 2] = [158.7, 47.3];
/// The page's name under it.
const SUBTITLE: [f32; 2] = [167.3, 106.0];
const SUBTITLE_SIZE: f32 = 19.0;

/// The strip of the description, and its text.
const GUIDE_ROWS: [f32; 2] = [609.3, 641.3];
/// Its picture fades to both ends. They keep their size, and only the middle
/// column stretches.
const GUIDE_SIZE: f32 = 256.0;
const GUIDE_STRETCH: [f32; 2] = [128.0, 128.0];
const GUIDE_TEXT: [f32; 2] = [101.3, 626.0];
const GUIDE_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 0.6];

/// The plates of the first page: the left end and the width, both with the empty
/// edges of the picture, which is squeezed to that width as a whole. Then the
/// middle of the first text, and how much lower the plate's is.
const PAGE_LEFT: f32 = 130.0;
const PAGE_WIDTH: f32 = 412.0;
const PAGE_FIRST: f32 = 208.5;
const PAGE_PLATE_DROP: f32 = 2.8;
const PAGE_TEXT: f32 = 177.3;
const PAGE_TEXT_SIZE: f32 = 23.4;
/// The plate without the empty edges of its picture.
const PAGE_EDGES: [f32; 2] = [147.0, 528.0];

/// The knob's picture: its place in that of the groove, and its size.
const SCROLL_PICTURE: [f32; 2] = [64.0, 128.0];
const GROOVE_SIZE: [f32; 2] = [32.0, 110.0];
const GROOVE_STRETCH: [f32; 2] = [27.0, 83.0];
const KNOB_LEFT: f32 = 40.0;
const KNOB_SIZE: [f32; 2] = [16.0, 60.0];
const KNOB_STRETCH: [f32; 2] = [15.0, 45.0];

/// A value's plate, and the part of its picture that stretches.
const VALUE_SIZE: [f32; 2] = [64.0, 32.0];
const VALUE_STRETCH: [f32; 2] = [28.0, 36.0];
const VALUE_COLOR: [f32; 4] = [0.05, 0.05, 0.08, 1.0];
/// A bar's picture: where its first part begins and the last one ends.
const BAR_SIZE: [f32; 2] = [256.0, 32.0];
const BAR_PARTS: [f32; 2] = [29.0, 229.5];
/// The four bars of the picture are below each other.
const BAR_ROWS: f32 = 4.0;
const ARROW_SIZE: f32 = 64.0;

/// What is special about the list of buttons: the field behind it, and the
/// plate with the player.
/// The field's picture is drawn with this opacity.
const FIELD_ALPHA: f32 = 0.5;
const FIELD_PLACE: Rect = [242.0, 225.0, 975.0, 583.0];
const FIELD_COLOR: [f32; 4] = [0.05, 0.05, 0.2, 0.5];
const PLAYER: [f32; 2] = [606.0, 173.0];
const PLAYER_WIDTH: f32 = 402.0;
const PLAYER_COLOR: Gradient = [[1.0, 0.93, 0.2, 1.0], [1.0, 0.8, 0.0, 1.0]];
/// The middles of LB and RB.
const PLAYER_BUTTONS: [f32; 2] = [378.0, 834.0];
/// The row with the device above the list.
const DEVICE_Y: f32 = 208.0;
const DEVICE_PLATE: [f32; 2] = [408.0, 398.0];
const DEVICE_VALUE: [f32; 2] = [607.5, 319.0];
const DEVICE_ARROWS: [f32; 2] = [442.0, 773.0];

/// The same for the pages of a created character, which keep to the left of
/// it: the plate with the page's name, and the buttons to the next one.
const TAB_PLACE: [f32; 2] = [451.0, 178.0];
const TAB_WIDTH: f32 = 380.0;
const TAB_PLACES: [f32; 2] = [232.0, 670.0];
/// The colours of a row, and from one to the next.
const SWATCH: [f32; 2] = [44.0, 20.0];
const SWATCH_STEP: f32 = 50.0;
/// The frame of the selected one.
const FRAME: f32 = 3.0;
const FRAME_COLOR: [f32; 4] = [1.0, 0.85, 0.2, 1.0];
const SWATCH_EDGE: [f32; 4] = [0.0, 0.0, 0.0, 0.6];
/// The light upper and the dark lower edge.
const BEVEL: [[f32; 4]; 2] = [[1.0, 1.0, 1.0, 0.45], [0.0, 0.0, 0.0, 0.35]];

/// The window over the page in which a colour is chosen, as in the game's
/// character creator: its picture's left end and width, then the middle of its
/// name and those of the buttons beside it.
const PALETTE_WINDOW: [f32; 2] = [338.0, 474.0];
const PALETTE_TAB: f32 = 580.0;
const PALETTE_TAB_WIDTH: f32 = 240.0;
const PALETTE_BUTTONS: [f32; 2] = [424.0, 736.0];
/// Its colours: in a row, the middle of the first, and from one to the next.
pub const PALETTE_COLUMNS: usize = 7;
const PALETTE_FIRST: [f32; 2] = [430.0, 217.0];
const PALETTE_STEP: [f32; 2] = [50.0, 22.5];
const PALETTE_FRAME_COLOR: [f32; 4] = [1.0; 4];
/// The labels of the page beside it end here.
const PALETTE_LABELS: f32 = 372.0;

/// The sliders that mix a colour: their ends, the middles of the rows, how
/// much higher their names are, and the middle of their numbers.
const SLIDER: [f32; 2] = [420.0, 684.0];
const SLIDER_ROWS: [f32; 3] = [257.0, 325.0, 393.0];
const SLIDER_NAMES: [&str; 3] = ["Hue", "Saturation", "Brightness"];
const SLIDER_NAME: f32 = 25.0;
const SLIDER_NUMBER: f32 = 722.0;
const SLIDER_HEIGHT: f32 = 16.0;
const KNOB: [f32; 2] = [8.0, 26.0];
/// The mixed colour below them, beside what it was before, and its code.
const MIXED_Y: f32 = 480.0;
const MIXED: [f32; 2] = [460.0, 540.0];
const MIXED_SIZE: [f32; 2] = [80.0, 32.0];
const CODE: [f32; 2] = [667.0, 134.0];

/// The field above a list that finds its rows by name.
const SEARCH: [f32; 2] = [383.0, 200.0];
const SEARCH_WIDTH: f32 = 372.0;
const SEARCH_TEXT: f32 = 211.0;
/// The window begins this much higher with it.
const SEARCH_RISE: f32 = 26.0;

/// The panel in which a skill is shown, the picture in it, the middles of the
/// skill's name and of the first line below, and from one line to the next.
const DEMONSTRATION: Rect = [800.0, 140.0, 1256.0, 588.0];
const DISPLAY: Rect = [820.0, 160.0, 1236.0, 394.0];
const DEMONSTRATION_COLOR: Gradient = [[0.05, 0.07, 0.16, 0.96], [0.1, 0.15, 0.3, 0.96]];
const DISPLAY_EMPTY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// What is under the game's window, whose edge begins this far inside of its
/// picture. The corners of the picture keep their size.
const DEMONSTRATION_SHADE: Gradient = [[0.02, 0.03, 0.08, 0.9], [0.03, 0.06, 0.14, 0.9]];
const DETAILS_EDGE: f32 = 13.0;
const DETAILS_SIZE: f32 = 256.0;
const DETAILS_STRETCH: [f32; 2] = [48.0, 208.0];
/// The corners of the picture, and the line around it: how far outside of its
/// edge, and the colour there.
const DISPLAY_RADIUS: f32 = 14.0;
const OUTLINE: [(f32, [f32; 4]); 5] = [
    (-1.8, [0.96, 0.97, 0.9, 0.0]),
    (-0.9, [0.96, 0.97, 0.9, 1.0]),
    (0.9, [0.96, 0.97, 0.9, 1.0]),
    (1.8, [0.45, 0.7, 0.85, 0.6]),
    (6.0, [0.3, 0.55, 0.75, 0.0]),
];
const DEMONSTRATION_NAME: f32 = 419.0;
/// The field of the description, and how far inside of it the text keeps.
const DEMONSTRATION_FIELD: Rect = [814.0, 438.0, 1242.0, 577.0];
const DEMONSTRATION_FIELD_INSET: [f32; 2] = [9.0, 5.0];
const DEMONSTRATION_FIELD_COLOR: [f32; 4] = [0.02, 0.03, 0.07, 0.45];
const DEMONSTRATION_FIELD_EDGE: f32 = 1.5;
const DEMONSTRATION_FIELD_EDGE_COLOR: [f32; 4] = [0.7, 0.8, 0.95, 0.35];
/// The sizes of the text: the first in which it has room. Lines are this much
/// further apart, and the pictures of buttons this much larger.
const DEMONSTRATION_TEXT_SIZES: [f32; 5] = [18.0, 17.0, 16.0, 15.0, 14.0];
const DEMONSTRATION_LINE: f32 = 1.26;
const DEMONSTRATION_ICON: f32 = 1.44;
/// The plate with what a skill uses: its middle and width, the size of the
/// number on it, and the space before it.
const COST_PLATE: f32 = 1209.0;
const COST_WIDTH: f32 = 62.0;
const COST_TEXT_SIZE: f32 = 18.0;
const COST_GAP: f32 = 6.0;
/// The icons of the types of skills.
const SKILL_ICON: f32 = 30.0;
/// How far they begin before the place of a row's label.
const SKILL_ICON_INSET: f32 = 10.0;
/// What they take from a label.
const SKILL_ICON_ROOM: f32 = 32.0;
/// How far their middle is below that of the letters.
const DEMONSTRATION_ICON_DROP: f32 = 1.0;

/// The panel of a Super Soul, from the movie of the game's lists
/// (`ITEMLIST_DETAILS.iggy`, clip `soul`): the window, the left end of the
/// titles, and the middles of their lines.
const SOUL_WINDOW: Rect = [821.0, 140.0, 1233.0, 587.0];
const SOUL_LEFT: f32 = 843.0;
const SOUL_TYPE_Y: f32 = 178.0;
const SOUL_OWN_Y: f32 = 202.0;
const SOUL_BURST_Y: f32 = 458.0;
const SOUL_TITLE_SIZE: f32 = 18.0;
const SOUL_TITLE_COLOR: [f32; 4] = [1.0, 0.996, 0.0, 1.0];
const SOUL_OWN_SIZE: f32 = 16.0;
/// Where the title of the character's own type ends, the middle of the stroke
/// after it, and where the type begins.
const SOUL_OWN: [f32; 3] = [1024.0, 1031.0, 1038.0];
/// The plate behind the type, and where the text on it begins.
const SOUL_TYPE_PLATE: [f32; 2] = [981.0, 1207.0];
const SOUL_TYPE_HEIGHT: f32 = 28.0;
const SOUL_TYPE_INSET: f32 = 12.0;
const SOUL_TYPE_COLOR: [f32; 4] = [0.02, 0.03, 0.07, 0.6];
/// The fields of what it does and of its Limit Burst, and how far inside of
/// them the text keeps.
const SOUL_FIELD: Rect = [845.0, 218.0, 1209.0, 444.0];
const SOUL_BURST_FIELD: Rect = [845.0, 472.0, 1209.0, 567.0];
const SOUL_FIELD_INSET: [f32; 2] = [6.4, 3.0];
const SOUL_TEXT_SIZES: [f32; 4] = [17.0, 16.0, 15.0, 14.0];

/// The mark of what is chosen in a list.
const CHECK_PLACE: [f32; 2] = [186.0, -4.0];
const CHECK_SIZE: f32 = 32.0;
const CHECK_COLOR: [f32; 4] = [0.9, 0.2, 0.1, 1.0];

/// What a page looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The list of the other pages.
    Pages,
    /// Rows with values.
    Values,
    /// Rows with buttons. Its first row is the device, above the list.
    Buttons,
    /// Rows of which one is chosen. Such a list opens over a select screen,
    /// which shows the title itself.
    Choices,
    /// Rows with values in a window of its own, in the middle of the screen.
    Training,
    /// Rows with values that leave the right half of the screen to a
    /// character.
    Creator,
    /// The same with rows like those of [`Self::Choices`].
    List,
    /// Rows with values, beside the window with the teams
    /// ([`crate::team_panel`]).
    Teams,
    /// The list of quests with its window ([`crate::quest_menu`]).
    Quests,
    /// The rooms that others opened ([`crate::room_list`]).
    Rooms,
}

/// The places of a page with rows, on the layout.
struct Form {
    /// The left top corner of the window's picture, and its width.
    window: [f32; 3],
    /// The window's height without rows.
    height: f32,
    /// Rows that fit.
    shown: usize,
    /// The left end of the plates and their width, both with the empty edges
    /// of the picture, and that of the light left part.
    plate: [f32; 2],
    light: f32,
    text: f32,
    /// The middle of the first row.
    first: f32,
    /// The middle of the values.
    value: f32,
    /// The middle of the scroll bar, its top and its bottom.
    scroll: [f32; 3],
}

const VALUES: Form = Form {
    window: [125.0, 117.0, 778.0],
    height: 154.0,
    shown: 10,
    plate: [182.0, 665.0],
    light: 354.0,
    text: 198.7,
    first: 210.7,
    value: 682.0,
    scroll: [855.0, 189.0, 535.0],
};
/// The window is wider when it has a scroll bar.
const SCROLLED_WIDTH: f32 = 793.0;
/// The other window's picture has larger empty edges above and below. It takes
/// the place of the large one where that one's ends would overlap.
const SHORT_RISE: f32 = 100.0;
const SHORT_HEIGHT: f32 = 200.0;
const SMALLEST_LARGE: f32 = WINDOW_SIZE - (WINDOW_STRETCH[1] - WINDOW_STRETCH[0]);
/// A full page of values begins this much higher.
const FULL_RISE: f32 = 2.7;
const VALUE_WIDTH: f32 = 248.0;
const VALUE_ARROWS: [f32; 2] = [550.0, 814.0];

const BUTTONS: Form = Form {
    window: [181.0, 96.0, 857.0],
    height: 207.0,
    shown: 10,
    plate: [322.0, 581.0],
    light: 345.0,
    text: 335.3,
    first: 250.0,
    value: 776.3,
    scroll: [910.0, 236.0, 575.0],
};

const CHOICES: Form = Form {
    window: [124.0, 146.0, 530.0],
    height: 152.0,
    shown: 8,
    plate: [181.0, 404.0],
    light: 0.0,
    text: 201.3,
    first: 240.0,
    value: 0.0,
    scroll: [590.0, 221.0, 499.0],
};

/// The engine's own, with the parts of the others.
const CREATOR: Form = Form {
    window: [124.0, 96.0, 680.0],
    height: 179.0,
    shown: 10,
    plate: [181.0, 540.0],
    light: 240.0,
    text: 197.0,
    first: 222.0,
    value: 583.0,
    scroll: [735.0, 201.0, 540.0],
};
const CREATOR_VALUE_WIDTH: f32 = 210.0;
const CREATOR_ARROWS: [f32; 2] = [463.0, 703.0];

/// The engine's own too. Its rows are those of `ROOM_SETTING.iggy`, which look
/// the same as the ones here.
const TEAMS: Form = Form {
    window: [64.0, 96.0, 530.0],
    height: 152.0,
    shown: 9,
    plate: [121.0, 404.0],
    light: 220.0,
    text: 141.3,
    first: 190.0,
    value: 425.0,
    scroll: [530.0, 171.0, 483.0],
};
const TEAMS_VALUE_WIDTH: f32 = 130.0;
const TEAMS_ARROWS: [f32; 2] = [353.0, 497.0];
/// The window of the online room: the left top corner of the picture, and its
/// size.
const ROOM: [f32; 4] = [540.0, 126.0 - RISE, 714.0, 530.0];
/// The plates in it: their left end and width, which are those of the empty
/// ones in the movie. Then the middle of the plate behind its title.
const ROOM_PLATE: [f32; 2] = [611.0, 583.0];
const ROOM_TITLE: [f32; 2] = [900.0, 156.0];

/// `SEARCH_LIST.iggy`, which has the plates and the text of the rows. The
/// window is as high as there.
const ROOMS: Form = Form {
    window: [room_list::PLACE[0] - 9.9, room_list::PLACE[1] - 10.0, 823.8],
    height: 560.0,
    shown: room_list::ROWS,
    plate: [room_list::PLACE[0] + 51.0, 687.0],
    light: 0.0,
    text: room_list::PLACE[0] + 151.0,
    first: room_list::PLACE[1] + 161.0,
    value: 0.0,
    scroll: [
        room_list::PLACE[0] + 749.0,
        room_list::PLACE[1] + 134.0,
        room_list::PLACE[1] + 483.0,
    ],
};
/// The plate behind the title of that window: its left end, top and width.
const ROOMS_HEADER: [f32; 3] = [
    room_list::PLACE[0] + 44.1,
    room_list::PLACE[1] + 21.5,
    700.0,
];

/// `POPUP_TRAINING.iggy`. Its window grows with the rows to both sides, so
/// `first` is where the middle of a single row would be.
const TRAINING: Form = Form {
    window: [320.0, 0.0, 680.0],
    height: 378.0,
    shown: 10,
    plate: [377.0, 566.0],
    light: 282.0,
    text: 393.3,
    first: 368.0,
    value: 790.0,
    scroll: [0.0; 3],
};
/// From one line of what stands instead of rooms to the next.
const MESSAGE_LINE: f32 = 28.0;
const TRAINING_VALUE_WIDTH: f32 = 219.0;
const TRAINING_ARROWS: [f32; 2] = [673.5, 906.5];
/// The plate with the window's name: its left end, its size, and how far its
/// middle is above that of the first row. Then the middle of the name.
const HEADER_LEFT: f32 = 404.0;
const HEADER_SIZE: [f32; 2] = [512.0, 64.0];
const HEADER_RISE: f32 = 55.0;
const HEADER_TEXT: f32 = 660.0;
const HEADER_TEXT_SIZE: f32 = 23.1;
const HEADER_TEXT_COLOR: [f32; 4] = [0.17, 0.17, 0.17, 1.0];
const HEADER_COLOR: Gradient = [[0.95, 0.96, 0.98, 1.0], [0.8, 0.84, 0.9, 1.0]];

impl Kind {
    fn form(self) -> Option<&'static Form> {
        match self {
            Self::Pages | Self::Quests => None,
            Self::Values => Some(&VALUES),
            Self::Buttons => Some(&BUTTONS),
            Self::Choices | Self::List => Some(&CHOICES),
            Self::Training => Some(&TRAINING),
            Self::Creator => Some(&CREATOR),
            Self::Teams => Some(&TEAMS),
            Self::Rooms => Some(&ROOMS),
        }
    }

    /// Rows above the list.
    fn above(self) -> usize {
        usize::from(self == Self::Buttons)
    }

    /// The first row of the list to show, so that `selected` is in view and
    /// the list moves as little as possible from `first`.
    pub fn first_shown(self, first: usize, selected: usize, count: usize) -> usize {
        let Some(form) = self.form() else {
            return 0;
        };
        let count = count - self.above();
        let first = first.min(count.saturating_sub(form.shown));
        match selected.checked_sub(self.above()) {
            Some(row) => first.clamp((row + 1).saturating_sub(form.shown), row),
            None => 0,
        }
    }

    /// The furthest that a list of `count` rows can be moved.
    pub fn last_first(self, count: usize) -> usize {
        let shown = self.form().map_or(count, |form| form.shown);
        (count - self.above()).saturating_sub(shown)
    }
}

/// A text that is a part of the engine, or comes from a file.
pub type Name = Cow<'static, str>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    None,
    /// One of several, with arrows to the others.
    Choice(Name),
    /// Colours beside each other, one of which is selected: red, green and
    /// blue. There are arrows if there is more than one.
    Colors(Vec<[u8; 3]>, usize),
    /// Something that was typed.
    Text(String),
    /// How many of how many parts are full. There are bars of 5 and of 10.
    Bar(u8, u8),
    /// The number of a button's picture (`COMMAND_en.emb`), and its name.
    Button(u16, String),
    /// Whether it is the chosen one.
    Check(bool),
}

/// The pictures before a row of a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowIcon {
    Skill(SkillType),
    /// A star with the number of stars that the Super Soul has, and the game's
    /// sign for Super Souls.
    Soul {
        stars: u16,
    },
}

impl RowIcon {
    /// The numbers of the pictures beside each other. There is an empty place
    /// for a star that does not exist.
    fn pictures(self) -> Vec<Option<u16>> {
        match self {
            Self::Skill(skill) => vec![Some(skill_picture(skill))],
            Self::Soul { stars } => vec![star_picture(stars), Some(SOUL_PICTURE)],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub label: String,
    /// What is before it.
    pub icon: Option<RowIcon>,
    pub value: Value,
    /// Whether it can be changed now.
    pub is_on: bool,
}

/// The small picture in the rings beside the title. The game has one for each
/// kind of menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Emblem {
    MeditatingFighter,
    Versus,
    VoteBox,
    TeleportArrow,
    Scroll,
    KanjiMartial,
    /// Of the game's list of quests.
    SpacePod,
    /// The engine's own, for the files of the game.
    Folder,
}

impl Emblem {
    /// The texture, counted from [`EMBLEMS`], column and row.
    pub(crate) fn cell(self) -> [usize; 3] {
        match self {
            Self::MeditatingFighter => [0, 3, 0],
            Self::Versus => [0, 2, 3],
            Self::VoteBox => [1, 2, 3],
            Self::TeleportArrow => [0, 1, 3],
            Self::Scroll => [0, 1, 1],
            Self::KanjiMartial => [0, 2, 2],
            Self::SpacePod => [0, 2, 1],
            Self::Folder => [OWN_EMBLEMS - EMBLEMS, 0, 0],
        }
    }

    fn sprites(self, pose: Pose, size: (u32, u32)) -> Vec<Sprite> {
        let [texture, column, row] = self.cell();
        let half = EMBLEM_INSIDE_SIZE / 4.0;
        let along = |middle: f32, cell: usize| {
            let shares = [cell, cell + 1].map(|c| c as f32 / EMBLEM_CELLS);
            part([middle - half, middle + half], shares)
        };
        let [x, y] = EMBLEM_INSIDE;
        let (columns, rows) = (along(x, column), along(y, row));
        let mut sprites = picture(EMBLEMS + texture, &columns, &rows, SIDE, size);
        pose.sprites(&mut sprites, EMBLEM_INSIDE, SIDE, size);
        sprites
    }
}

/// What a page shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub kind: Kind,
    /// The line at the top instead of "Options": one of [`crate::title`].
    pub title: Option<&'static str>,
    /// The picture beside it, instead of the clouds of the options.
    pub emblem: Option<Emblem>,
    /// The page's name.
    pub subtitle: Name,
    /// The plate above the rows, between the buttons to the pages before and
    /// after this one.
    pub tab: Option<Name>,
    pub rows: Vec<Row>,
    pub selected: usize,
    /// The first row in view ([`Kind::first_shown`]).
    pub first: usize,
    /// What the selected row does.
    pub description: Name,
    pub hints: Vec<Hint>,
    /// The arrow that was pushed last.
    pub pushed: Option<Pushed>,
    /// A window over the page, which has the controls then.
    pub dialog: Option<Dialog>,
    /// Stats beside the pages of a created character.
    pub chart: Option<ChartValues>,
    /// A window over the page in which a colour is chosen. It has the controls
    /// then.
    pub palette: Option<Palette>,
    /// What the rows of a list are searched for.
    pub search: Option<Search>,
    /// The panel with what the selected skill does.
    pub demonstration: Option<Demonstration>,
    /// The panel with what the selected Super Soul does, in the same place.
    pub soul: Option<SoulPanel>,
    /// How many fight in each team, for the window beside [`Kind::Teams`].
    pub teams: Option<Vec<usize>>,
    /// What [`Kind::Quests`] shows instead of rows.
    pub quests: Option<QuestPage>,
    /// What there is of an online room.
    pub online: Option<OnlineRoom>,
}

/// Something of the rooms in which players meet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnlineRoom {
    /// Who is in a room, for the window beside [`Kind::Teams`].
    Members {
        title: String,
        rules: String,
        /// How many places each team has.
        teams: Vec<usize>,
        /// Whoever has these places, team by team.
        members: Vec<Option<Member>>,
    },
    /// The rooms of [`Kind::Rooms`], which has a row for each.
    List {
        title: String,
        /// What was searched for.
        conditions: String,
        rooms: Vec<RoomLine>,
        /// How many rooms come before these, and how many there are.
        first: usize,
        total: usize,
        /// Instead of rooms.
        message: Name,
    },
}

/// A panel beside the page, over the character, that shows a skill in use. The
/// picture is a [`crate::display::Display`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Demonstration {
    pub name: String,
    pub facts: Option<SkillFacts>,
    pub description: String,
}

impl Demonstration {
    /// How large the picture is on a screen of `size` pixels.
    pub fn picture_size(size: (u32, u32)) -> (u32, u32) {
        let [left, top, right, bottom] = DISPLAY;
        let [from, to] = [[left, top], [right, bottom]].map(|c| to_screen(c, SIDE, size));
        let length = |i: usize| ((to[i] - from[i]).round() as u32).max(1);
        (length(0), length(1))
    }

    /// What the skill uses: the name of it, where that starts, and the amount.
    fn cost(&self, width: impl Fn(&str, f32) -> f32) -> Option<(&'static str, f32, u32)> {
        let (name, amount) = match self.facts?.cost? {
            SkillCost::Ki(amount) => ("Ki Used", amount),
            SkillCost::Stamina(amount) => ("Stamina Used", amount),
        };
        let left = COST_PLATE - COST_WIDTH / 2.0 - COST_GAP - width(name, TEXT_SIZE);
        Some((name, left, amount))
    }

    /// `display` is the texture of the picture, if it is there.
    pub(crate) fn sprites(
        &self,
        buttons: Option<&Buttons>,
        display: Option<usize>,
        size: (u32, u32),
        width: impl Fn(&str, f32) -> f32,
    ) -> Vec<Sprite> {
        let mut sprites = details_window(DEMONSTRATION, buttons.is_some(), size);
        sprites.extend(rounded_picture(display, size));
        sprites.extend(outline(size));
        sprites.extend(details_field(DEMONSTRATION_FIELD, size));
        if self.cost(width).is_some() {
            let (middle, y) = (COST_PLATE, DEMONSTRATION_NAME);
            if buttons.is_some() {
                let left = middle - COST_WIDTH / 2.0;
                let columns = wide(left, COST_WIDTH, VALUE_SIZE[0], VALUE_STRETCH);
                let rows = around(y, VALUE_SIZE[1]);
                sprites.extend(picture(COST, &columns, &rows, SIDE, size));
            } else {
                let half = COST_WIDTH / 2.0;
                let plate = [middle - half, y - 13.0, middle + half, y + 13.0];
                sprites.extend(cut_box(plate, ITEM_CUT, [VALUE_COLOR; 2], SIDE, size));
            }
        }
        if let Some(facts) = self.facts {
            let place = [DEMONSTRATION_FIELD[0], DEMONSTRATION_NAME];
            let number = Some(skill_picture(facts.skill_type));
            sprites.extend(icon(number, place, buttons, SIDE, size));
        }
        sprites
    }

    /// The name, the costs, and what is said while there is no picture.
    pub(crate) fn text(
        &self,
        has_art: bool,
        has_display: bool,
        width: impl Fn(&str, f32) -> f32,
    ) -> Vec<HudText> {
        let [left, top, right, bottom] = DISPLAY;
        let y = DEMONSTRATION_NAME;
        let start = match self.facts {
            Some(_) if has_art => DEMONSTRATION_FIELD[0] + SKILL_ICON_ROOM,
            _ => left,
        };
        let mut end = right;
        let mut text = Vec::new();
        if let Some((name, from, amount)) = self.cost(width) {
            text.push(line(name, [from, y], Align::Left, TEXT_SIZE, FRAME_COLOR));
            let (amount, place) = (amount.to_string(), [COST_PLATE, y]);
            text.push(line(&amount, place, Align::Center, COST_TEXT_SIZE, WHITE));
            end = from - 2.0 * COST_GAP;
        }
        text.push(HudText {
            max_width: Some(end - start),
            ..line(&self.name, [start, y], Align::Left, TEXT_SIZE, FRAME_COLOR)
        });
        if !has_display {
            let middle = [(left + right) / 2.0, (top + bottom) / 2.0];
            text.push(line("Loading...", middle, Align::Center, TEXT_SIZE, WHITE));
        }
        text
    }

    /// The description with pictures of the buttons in it. `width` says how wide
    /// a line of a size is.
    pub(crate) fn described(
        &self,
        icons: &Icons,
        size: (u32, u32),
        width: impl Fn(&str, f32) -> f32,
    ) -> (Vec<Sprite>, Vec<HudText>) {
        let (field, inset) = (DEMONSTRATION_FIELD, DEMONSTRATION_FIELD_INSET);
        let sizes = &DEMONSTRATION_TEXT_SIZES;
        Broken::new(&self.description, icons, field, inset, sizes, width).placed(field, inset, size)
    }
}

/// The panel beside the list of Super Souls, as in the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoulPanel {
    /// The ki blasts that the Super Soul gives, if it changes them.
    pub ki_blast: Option<Name>,
    /// Those that the character fires now.
    pub own_ki_blast: Name,
    /// What it does. Each line begins a new one, and a line can be empty.
    pub description: String,
    pub limit_burst: String,
}

impl SoulPanel {
    /// The panel grows upwards if the description has no room in it at the
    /// smallest size.
    pub(crate) fn drawn(
        &self,
        has_art: bool,
        icons: &Icons,
        size: (u32, u32),
        width: impl Fn(&str, f32) -> f32,
    ) -> (Vec<Sprite>, Vec<HudText>) {
        let broken = |text, field| {
            let sizes = &SOUL_TEXT_SIZES;
            Broken::new(text, icons, field, SOUL_FIELD_INSET, sizes, &width)
        };
        let described = broken(&self.description, SOUL_FIELD);
        let more = described.height(SOUL_FIELD_INSET) - (SOUL_FIELD[3] - SOUL_FIELD[1]);
        let rise = more.max(0.0);
        let higher = |[left, top, right, bottom]: Rect| [left, top - rise, right, bottom];

        let mut sprites = details_window(higher(SOUL_WINDOW), has_art, size);
        let [left, y] = [SOUL_LEFT, SOUL_TYPE_Y - rise];
        let title = |text, y| {
            line(
                text,
                [left, y],
                Align::Left,
                SOUL_TITLE_SIZE,
                SOUL_TITLE_COLOR,
            )
        };
        let title = |text, y| HudText {
            has_outline: true,
            ..title(text, y)
        };
        let mut text = vec![
            title("Ki Blast Type", y),
            title("LIMIT BURST", SOUL_BURST_Y),
        ];
        sprites.extend(capsule(SOUL_TYPE_PLATE, y, size));
        let ki_blast = self.ki_blast.as_deref().unwrap_or("---");
        let place = [SOUL_TYPE_PLATE[0] + SOUL_TYPE_INSET, y];
        text.push(line(ki_blast, place, Align::Left, SOUL_TITLE_SIZE, WHITE));
        // The game says it only where there is something to compare.
        if self.ki_blast.is_some() {
            let y = SOUL_OWN_Y - rise;
            let [before, middle, after] = SOUL_OWN;
            for (words, x, align) in [
                ("Your Ki Blast Type", before, Align::Right),
                ("/", middle, Align::Center),
                (&self.own_ki_blast, after, Align::Left),
            ] {
                text.push(line(words, [x, y], align, SOUL_OWN_SIZE, WHITE));
            }
        }
        let burst = broken(&self.limit_burst, SOUL_BURST_FIELD);
        for (broken, field) in [(described, higher(SOUL_FIELD)), (burst, SOUL_BURST_FIELD)] {
            sprites.extend(details_field(field, size));
            let (pictures, words) = broken.placed(field, SOUL_FIELD_INSET, size);
            sprites.extend(pictures);
            text.extend(words);
        }
        (sprites, text)
    }
}

/// The dark plate behind a value, with round ends: its left and right end and
/// its middle.
fn capsule([left, right]: [f32; 2], y: f32, size: (u32, u32)) -> Vec<Sprite> {
    let radius = SOUL_TYPE_HEIGHT / 2.0;
    let steps = (SOUL_TYPE_HEIGHT * layout_scale(size)).ceil().max(1.0) as usize;
    let height = |i: usize| SOUL_TYPE_HEIGHT * i as f32 / steps as f32 - radius;
    let row = |i| {
        let [top, bottom] = [height(i), height(i + 1)];
        let middle = (top + bottom) / 2.0;
        let inset = radius - (radius.powi(2) - middle.powi(2)).sqrt();
        let row = [left + inset, y + top, right - inset, y + bottom];
        cut_box(row, 0.0, [SOUL_TYPE_COLOR; 2], SIDE, size)
    };
    (0..steps).flat_map(row).collect()
}

/// The game's window for the details of an item, or a plain one.
fn details_window(window: Rect, has_art: bool, size: (u32, u32)) -> Vec<Sprite> {
    if !has_art {
        let border = grown(window, [BORDER; 2]);
        let mut sprites = cut_box(border, PANEL_CUT, [BORDER_COLOR; 2], SIDE, size).to_vec();
        sprites.extend(cut_box(window, PANEL_CUT, DEMONSTRATION_COLOR, SIDE, size));
        return sprites;
    }
    // The picture lets through what is behind it.
    let mut sprites = cut_box(window, 0.0, DEMONSTRATION_SHADE, SIDE, size).to_vec();
    let [left, top, right, bottom] = grown(window, [DETAILS_EDGE; 2]);
    let columns = stretched(left, right - left, DETAILS_SIZE, DETAILS_STRETCH);
    let rows = stretched(top, bottom - top, DETAILS_SIZE, DETAILS_STRETCH);
    sprites.extend(picture(DETAILS, &columns, &rows, SIDE, size));
    sprites
}

/// The dark field for the text in that window.
fn details_field(field: Rect, size: (u32, u32)) -> Vec<Sprite> {
    let color = [DEMONSTRATION_FIELD_COLOR; 2];
    let mut sprites = cut_box(field, 0.0, color, SIDE, size).to_vec();
    let [left, top, right, bottom] = field;
    let [far_left, far_top, far_right, far_bottom] = grown(field, [DEMONSTRATION_FIELD_EDGE; 2]);
    for edge in [
        [far_left, far_top, far_right, top],
        [far_left, bottom, far_right, far_bottom],
        [far_left, top, left, bottom],
        [right, top, far_right, bottom],
    ] {
        let color = [DEMONSTRATION_FIELD_EDGE_COLOR; 2];
        sprites.extend(cut_box(edge, 0.0, color, SIDE, size));
    }
    sprites
}

/// A text in lines that are as wide as a field, in the largest size that also
/// has room from top to bottom, or else in the smallest.
struct Broken {
    letters: f32,
    lines: Vec<Vec<PlacedPart>>,
}

impl Broken {
    /// `sizes` are those that the letters can have, from the largest on.
    fn new(
        text: &str,
        icons: &Icons,
        [left, top, right, bottom]: Rect,
        inset: [f32; 2],
        sizes: &[f32],
        width: impl Fn(&str, f32) -> f32,
    ) -> Self {
        let room = right - left - 2.0 * inset[0];
        let mut broken = Self {
            letters: 0.0,
            lines: Vec::new(),
        };
        for &letters in sizes {
            let icon = letters * DEMONSTRATION_ICON;
            let paragraphs = text.split("\n\n");
            let lines = paragraphs.map(|text| icons.lines(text, room, icon, |t| width(t, letters)));
            let lines: Vec<_> = lines.collect();
            // With an empty line between two of them.
            broken = Self {
                letters,
                lines: lines.join(&Vec::new()),
            };
            if broken.height(inset) <= bottom - top {
                break;
            }
        }
        broken
    }

    fn step(&self) -> f32 {
        self.letters * DEMONSTRATION_LINE
    }

    /// Of a field with the text in it.
    fn height(&self, inset: [f32; 2]) -> f32 {
        self.lines.len() as f32 * self.step() + 2.0 * inset[1]
    }

    fn placed(
        &self,
        field: Rect,
        [across, down]: [f32; 2],
        size: (u32, u32),
    ) -> (Vec<Sprite>, Vec<HudText>) {
        let [start, top, ..] = grown(field, [-across, -down]);
        let icon = self.letters * DEMONSTRATION_ICON;
        let (mut sprites, mut text) = (Vec::new(), Vec::new());
        for (i, parts) in self.lines.iter().enumerate() {
            let y = top + (i as f32 + 0.5) * self.step();
            for part in parts {
                let [left, right] = [part.left, part.right].map(|x| start + x);
                match &part.part {
                    Part::Text(words) => {
                        text.push(line(words, [left, y], Align::Left, self.letters, WHITE));
                    }
                    Part::Icon(texture) => {
                        let columns = [(left, 0.0), (right, 1.0)];
                        let top = y + DEMONSTRATION_ICON_DROP - icon / 2.0;
                        let rows = [(top, 0.0), (top + icon, 1.0)];
                        sprites.extend(picture(*texture, &columns, &rows, SIDE, size));
                    }
                }
            }
        }
        (sprites, text)
    }
}

/// A picture of the game's font, from this left end and around this middle.
fn icon(
    number: Option<u16>,
    [left, y]: [f32; 2],
    buttons: Option<&Buttons>,
    side: Side,
    size: (u32, u32),
) -> Vec<Sprite> {
    let icon = buttons.and_then(|buttons| buttons.get(number?));
    let Some((texture, _)) = icon else {
        return Vec::new();
    };
    let columns = [(left, 0.0), (left + SKILL_ICON, 1.0)];
    picture(texture, &columns, &around(y, SKILL_ICON), side, size)
}

/// The picture of [`DISPLAY`] with round corners, or a black field. It is cut
/// into rows of pixels where the corners are; [`outline`] hides the steps.
fn rounded_picture(texture: Option<usize>, size: (u32, u32)) -> Vec<Sprite> {
    let [left, top, right, bottom] = DISPLAY;
    let steps = (DISPLAY_RADIUS * layout_scale(size)).ceil().max(1.0) as usize;
    let depth = |i: usize| DISPLAY_RADIUS * i as f32 / steps as f32;
    let mut rows = vec![(top + DISPLAY_RADIUS, bottom - DISPLAY_RADIUS, 0.0)];
    for i in 0..steps {
        let [from, to] = [depth(i), depth(i + 1)];
        let up = DISPLAY_RADIUS - (from + to) / 2.0;
        let inset = DISPLAY_RADIUS - (DISPLAY_RADIUS.powi(2) - up.powi(2)).sqrt();
        rows.push((top + from, top + to, inset));
        rows.push((bottom - to, bottom - from, inset));
    }
    let across = |x: f32| (x - left) / (right - left);
    let down = |y: f32| (y - top) / (bottom - top);
    let rows = rows.into_iter().map(|(from, to, inset)| {
        let [start, end] = [left + inset, right - inset];
        let corners = [[start, from], [end, from], [start, to], [end, to]];
        let color = if texture.is_some() {
            WHITE
        } else {
            DISPLAY_EMPTY
        };
        Sprite {
            texture,
            uv: [across(start), down(from), across(end), down(to)],
            ..quad(corners.map(|c| to_screen(c, SIDE, size)), [color; 4])
        }
    });
    rows.collect()
}

/// A line of light around [`DISPLAY`], like the edge of the game's window.
fn outline(size: (u32, u32)) -> Vec<Sprite> {
    const STEPS: usize = 8;
    let [left, top, right, bottom] = grown(DISPLAY, [-DISPLAY_RADIUS; 2]);
    let middles = [[right, bottom], [left, bottom], [left, top], [right, top]];
    // The middle of the corner that a place belongs to, and the way out.
    let mut around = Vec::new();
    for (corner, middle) in middles.into_iter().enumerate() {
        for step in 0..=STEPS {
            let quarters = corner as f32 + step as f32 / STEPS as f32;
            let (sin, cos) = (quarters * FRAC_PI_2).sin_cos();
            around.push((middle, [cos, sin]));
        }
    }
    around.push(around[0]);
    let mut sprites = Vec::new();
    for band in OUTLINE.windows(2) {
        let [(inner, inside), (outer, outside)] = [band[0], band[1]];
        for ends in around.windows(2) {
            let at = |(middle, out): ([f32; 2], [f32; 2]), beyond: f32| {
                let place = [0, 1].map(|i| middle[i] + out[i] * (DISPLAY_RADIUS + beyond));
                to_screen(place, SIDE, size)
            };
            let corners = [
                at(ends[0], outer),
                at(ends[1], outer),
                at(ends[0], inner),
                at(ends[1], inner),
            ];
            sprites.push(quad(corners, [outside, outside, inside, inside]));
        }
    }
    sprites
}

/// How a colour is chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Palette {
    /// Out of these, [`PALETTE_COLUMNS`] beside each other.
    Presets {
        colors: Vec<[u8; 3]>,
        selected: usize,
        /// The one that was there before.
        current: Option<usize>,
    },
    /// With sliders.
    Mixer {
        rgb: [u8; 3],
        /// By [`HSV_ENDS`].
        hsv: [u16; 3],
        before: [u8; 3],
        /// One of the sliders, or the code after them.
        selected: usize,
        /// Six hexadecimal digits, or what is typed of them.
        code: String,
    },
}

/// The row of [`Palette::Mixer`] with the code.
pub const CODE_ROW: usize = HSV_ENDS.len();

impl Palette {
    fn name(&self) -> &'static str {
        match self {
            Self::Presets { .. } => "Preset Colors",
            Self::Mixer { .. } => "Custom Color",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub text: String,
    /// Whether letters go there.
    pub is_active: bool,
}

/// A window with a few lines of text and, for a question, its answers. Without
/// them it waits for something else ([`crate::dialog`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dialog {
    pub text: &'static str,
    /// The selected one.
    pub answer: Option<Answer>,
    /// Shows the ring of light, if there is no question.
    pub is_waiting: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    Yes,
    No,
}

/// An arrow beside a value was pushed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pushed {
    pub row: usize,
    /// Whether it is the one to the next value.
    pub is_after: bool,
    /// Changes with every push.
    pub count: u32,
}

/// What is under the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Row(usize),
    /// The arrow to the value before that of a row, and to the next one.
    Before(usize),
    After(usize),
    /// This many parts of a row's bar, up to the mouse.
    Parts(usize, u8),
    /// In the window over the page.
    Answer(Answer),
    /// The button to the page before or after ([`Options::tab`]).
    Tab {
        is_after: bool,
    },
    /// One of a row's colours ([`Value::Colors`]).
    Color(usize, usize),
    /// A colour of [`Palette::Presets`].
    Preset(usize),
    /// A slider of [`Palette::Mixer`], and its value at this place.
    Slider(usize, u16),
    /// The code of [`Palette::Mixer`].
    Code,
    /// [`Options::search`].
    Search,
}

/// The middle of a colour of [`Palette::Presets`].
fn palette_place(index: usize) -> [f32; 2] {
    let [x, y] = PALETTE_FIRST;
    let [across, down] = PALETTE_STEP;
    let column = (index % PALETTE_COLUMNS) as f32;
    let row = (index / PALETTE_COLUMNS) as f32;
    [x + column * across, y + row * down]
}

fn opaque(rgb: [u8; 3]) -> [f32; 4] {
    let [r, g, b] = rgb.map(|c| f32::from(c) / 255.0);
    [r, g, b, 1.0]
}

/// The middle of one of `count` colours around `middle`.
fn swatch_place(middle: f32, count: usize, index: usize) -> f32 {
    middle + (index as f32 - (count as f32 - 1.0) / 2.0) * SWATCH_STEP
}

/// The colours along a slider, evenly spaced.
fn slider_colors(slider: usize, hsv: [u16; 3]) -> Vec<[f32; 4]> {
    let [hue, saturation, _] = hsv;
    let color = |hsv| opaque(rgb_of_hsv(hsv));
    match slider {
        0 => (0..=6).map(|i| color([60 * i, 100, 100])).collect(),
        1 => vec![color([hue, 0, 100]), color([hue, 100, 100])],
        _ => vec![color([hue, saturation, 0]), color([hue, saturation, 100])],
    }
}

/// A picture whose ends keep their size: its left end and width.
fn wide(from: f32, length: f32, picture: f32, stretch: [f32; 2]) -> [(f32, f32); 4] {
    stretched(from, length, picture, stretch)
}

/// Rows or columns of a picture that keeps its size, around a middle.
fn around(middle: f32, length: f32) -> [(f32, f32); 2] {
    [(middle - length / 2.0, 0.0), (middle + length / 2.0, 1.0)]
}

/// A part of a picture along one axis: where it goes and what it shows.
fn part(places: [f32; 2], shares: [f32; 2]) -> [(f32, f32); 2] {
    [(places[0], shares[0]), (places[1], shares[1])]
}

/// Four times the left top quarter of a ring, turned clockwise.
fn ring(
    texture: usize,
    half: f32,
    quarters: f32,
    size: (u32, u32),
) -> impl Iterator<Item = Sprite> {
    let (sin, cos) = (quarters.fract() * FRAC_PI_2).sin_cos();
    let mirrors = [[1.0, 1.0], [-1.0, 1.0], [1.0, -1.0], [-1.0, -1.0]];
    mirrors.into_iter().map(move |[sx, sy]| {
        let corners = [[-half, -half], [0.0, -half], [-half, 0.0], [0.0, 0.0]];
        let corners = corners.map(|[x, y]| {
            let [x, y] = [x * sx, y * sy];
            let turned = [x * cos - y * sin, y * cos + x * sin];
            to_screen([EMBLEM[0] + turned[0], EMBLEM[1] + turned[1]], SIDE, size)
        });
        Sprite {
            texture: Some(texture),
            ..quad(corners, [WHITE; 4])
        }
    })
}

impl Options {
    /// Whether a character stands beside the page.
    pub(crate) fn has_character(&self) -> bool {
        matches!(self.kind, Kind::Creator | Kind::List)
    }

    pub(crate) fn is_in_select(&self) -> bool {
        self.kind == Kind::Choices
    }

    /// What the page keeps to on a screen of another shape than the layout.
    pub(crate) fn side(&self) -> Side {
        match self.kind {
            Kind::Training | Kind::Teams | Kind::Quests | Kind::Rooms => Side::Center,
            _ => SIDE,
        }
    }

    fn line(
        &self,
        text: &str,
        [x, y]: [f32; 2],
        align: Align,
        size: f32,
        color: [f32; 4],
    ) -> HudText {
        let side = self.side();
        let place = HudPlace::Layout { side, x, y, align };
        HudText {
            place,
            ..line(text, [x, y], align, size, color)
        }
    }

    /// The rows in view with the middle of each.
    fn in_view(&self) -> impl Iterator<Item = (usize, &Row, f32)> {
        let above = self.kind.above();
        let (first, step, shown) = match self.kind.form() {
            Some(form) => (self.first_middle(form), self.row_step(), form.shown),
            None => (PAGE_FIRST, PAGE_STEP, usize::MAX),
        };
        let rows = self.rows.iter().enumerate();
        let list = rows.clone().skip(above + self.first).take(shown);
        let list = list.enumerate();
        let list = list.map(move |(i, (index, row))| (index, row, first + i as f32 * step));
        let device = rows.take(above);
        device
            .map(|(index, row)| (index, row, DEVICE_Y))
            .chain(list)
    }

    /// From one row to the next.
    fn row_step(&self) -> f32 {
        match self.kind {
            Kind::Rooms => room_list::STEP,
            _ => ROW_STEP,
        }
    }

    /// Rows of the list, without those above it.
    fn count(&self) -> usize {
        self.rows.len() - self.kind.above()
    }

    /// The middle of the plate with the page's name, its width, and the
    /// middles of the buttons beside it.
    fn tab_places(&self) -> Option<([f32; 2], f32, [f32; 2])> {
        match self.kind {
            _ if self.palette.is_some() => {
                let place = [PALETTE_TAB, TAB_PLACE[1]];
                Some((place, PALETTE_TAB_WIDTH, PALETTE_BUTTONS))
            }
            Kind::Buttons => Some((PLAYER, PLAYER_WIDTH, PLAYER_BUTTONS)),
            _ => (self.tab.as_ref()).map(|_| (TAB_PLACE, TAB_WIDTH, TAB_PLACES)),
        }
    }

    fn is_full(&self, form: &Form) -> bool {
        self.count() >= form.shown
    }

    fn first_middle(&self, form: &Form) -> f32 {
        match self.kind {
            Kind::Values if self.is_full(form) => form.first - FULL_RISE,
            // The middle of all rows stays where it is.
            Kind::Training => {
                let above = self.count().min(form.shown).saturating_sub(1);
                form.first - above as f32 * ROW_STEP / 2.0
            }
            _ => form.first,
        }
    }

    /// The window's picture: left, top, width and height.
    fn window(&self, form: &Form) -> [f32; 4] {
        let [left, top, width] = form.window;
        let width = match self.kind == Kind::Values && self.count() > form.shown {
            true => SCROLLED_WIDTH,
            false => width,
        };
        let height = form.height + self.count().min(form.shown) as f32 * ROW_STEP;
        let (top, height) = match self.kind {
            Kind::Rooms => (top, form.height),
            Kind::Training => ((LAYOUT_HEIGHT - height) / 2.0, height),
            _ if self.search.is_some() => (top - SEARCH_RISE, height + SEARCH_RISE),
            _ => (top, height),
        };
        [left, top, width, height]
    }

    /// The left end and width of a row's plate, with the picture's empty edges.
    fn plate(&self, form: &Form, row: usize) -> [f32; 2] {
        match row < self.kind.above() {
            true => DEVICE_PLATE,
            false => form.plate,
        }
    }

    /// The middle and width of a row's value.
    fn value(&self, form: &Form, row: usize) -> [f32; 2] {
        match row < self.kind.above() {
            true => DEVICE_VALUE,
            false if self.kind == Kind::Training => [form.value, TRAINING_VALUE_WIDTH],
            false if self.kind == Kind::Creator => [form.value, CREATOR_VALUE_WIDTH],
            false if self.kind == Kind::Teams => [form.value, TEAMS_VALUE_WIDTH],
            false => [form.value, VALUE_WIDTH],
        }
    }

    /// Whether the arrows of a row with a choice show: those of the device only
    /// while it is selected.
    fn has_arrows(&self, index: usize, row: &Row) -> bool {
        let is_shown = match &row.value {
            Value::Colors(colors, _) => colors.len() > 1,
            _ => index >= self.kind.above() || index == self.selected,
        };
        row.is_on && is_shown
    }

    /// The middles of the arrows beside a row's value.
    fn arrows(&self, row: usize) -> [f32; 2] {
        match row < self.kind.above() {
            true => DEVICE_ARROWS,
            false if self.kind == Kind::Training => TRAINING_ARROWS,
            false if self.kind == Kind::Creator => CREATOR_ARROWS,
            false if self.kind == Kind::Teams => TEAMS_ARROWS,
            false => VALUE_ARROWS,
        }
    }

    /// The scroll bar's middle, top and bottom, and the top and bottom of its
    /// knob. None when all rows are in view.
    fn scroll(&self, form: &Form) -> Option<([f32; 3], [f32; 2])> {
        if let Some(OnlineRoom::List { first, total, .. }) = self.online {
            let [_, top, bottom] = form.scroll;
            let length = bottom - top;
            let share = |count: usize| count as f32 / total as f32 * length;
            let knob = share(form.shown).max(KNOB_SIZE[1]);
            let top = (top + share(first)).min(bottom - knob);
            return (total > form.shown).then_some((form.scroll, [top, top + knob]));
        }
        let last = self.kind.last_first(self.rows.len());
        if last == 0 || self.palette.is_some() {
            return None;
        }
        let [_, top, bottom] = form.scroll;
        let length = bottom - top;
        // Only the values' knob says how much of the list is in view.
        let knob = match self.kind {
            Kind::Values | Kind::Creator => {
                (length * form.shown as f32 / self.count() as f32).max(KNOB_SIZE[1])
            }
            _ => KNOB_SIZE[1],
        };
        let top = top + (length - knob) * self.first as f32 / last as f32;
        Some((form.scroll, [top, top + knob]))
    }

    /// What is at this place of a screen of `size` pixels.
    pub fn target_at(&self, [x, y]: [f32; 2], size: (u32, u32)) -> Option<Target> {
        let is_in = |[left, top, right, bottom]: Rect| {
            let [left, top] = to_screen([left, top], self.side(), size);
            let [right, bottom] = to_screen([right, bottom], self.side(), size);
            (left..right).contains(&x) && (top..bottom).contains(&y)
        };
        if let Some(dialog) = &self.dialog {
            return dialog.answer_at([x, y], size).map(Target::Answer);
        }
        if let Some(quests) = &self.quests {
            return quests.target_at([x, y], size);
        }
        let Some(form) = self.kind.form() else {
            let [left, right] = PAGE_EDGES;
            let half = PAGE_STEP / 2.0;
            return self
                .in_view()
                .find(|&(.., y)| is_in([left, y - half, right, y + half]))
                .map(|(row, ..)| Target::Row(row));
        };
        let half = self.row_step() / 2.0;
        if (self.tab.is_some() || self.palette.is_some())
            && let Some(([_, y], _, places)) = self.tab_places()
        {
            let mut places = [false, true].into_iter().zip(places);
            let hit = places.find(|(_, x)| is_in([x - half, y - half, x + half, y + half]));
            if let Some((is_after, _)) = hit {
                return Some(Target::Tab { is_after });
            }
        }
        let is_near = |[x, y]: [f32; 2], [width, height]: [f32; 2]| {
            is_in(grown([x, y, x, y], [width / 2.0, height / 2.0]))
        };
        match &self.palette {
            Some(Palette::Presets { colors, .. }) => {
                let mut all = 0..colors.len();
                let hit = all.find(|index| is_near(palette_place(*index), PALETTE_STEP));
                return hit.map(Target::Preset);
            }
            Some(Palette::Mixer { .. }) => {
                let [code, width] = CODE;
                if is_near([code, MIXED_Y], [width, ROW_STEP]) {
                    return Some(Target::Code);
                }
                // The ends are easier to reach with some room beside them.
                let [from, to] = SLIDER;
                let mut rows = SLIDER_ROWS.into_iter();
                let row = rows.position(|y| {
                    is_near([(from + to) / 2.0, y], [to - from + ROW_STEP, ROW_STEP])
                })?;
                return Some(Target::Slider(row, self.slider_at(row, x, size)));
            }
            None => {}
        }
        if self.search.is_some() && is_near(SEARCH, [SEARCH_WIDTH, VALUE_SIZE[1]]) {
            return Some(Target::Search);
        }
        self.in_view().find_map(|(index, row, y)| {
            let across = |left, right| is_in([left, y - half, right, y + half]);
            let [left, width] = self.plate(form, index);
            let [middle, _] = self.value(form, index);
            if let Value::Colors(colors, _) = &row.value {
                let hit = (0..colors.len()).find(|i| {
                    let x = swatch_place(middle, colors.len(), *i);
                    across(x - SWATCH_STEP / 2.0, x + SWATCH_STEP / 2.0)
                });
                if let Some(color) = hit {
                    return Some(Target::Color(index, color));
                }
            }
            match row.value {
                Value::Choice(_) | Value::Colors(..) if self.has_arrows(index, row) => {
                    let [before, after] = self.arrows(index);
                    if across(before - half, before + half) {
                        return Some(Target::Before(index));
                    }
                    if across(after - half, after + half) {
                        return Some(Target::After(index));
                    }
                }
                Value::Bar(_, parts) if row.is_on => {
                    let left = middle - BAR_SIZE[0] / 2.0;
                    let [from, to] = BAR_PARTS.map(|x| left + x);
                    let step = (to - from) / f32::from(parts);
                    // To the left of the first part, the bar is empty.
                    let end = |n: u8| from + step * f32::from(n);
                    let hit = (0..=parts).find(|&n| across(end(n) - step, end(n)));
                    if let Some(parts) = hit {
                        return Some(Target::Parts(index, parts));
                    }
                }
                _ => {}
            }
            across(left, left + width).then_some(Target::Row(index))
        })
    }

    /// The value of a slider when the mouse is this far to the right.
    pub fn slider_at(&self, slider: usize, x: f32, size: (u32, u32)) -> u16 {
        let [from, to] = SLIDER.map(|x| to_screen([x, 0.0], self.side(), size)[0]);
        let share = ((x - from) / (to - from)).clamp(0.0, 1.0);
        (share * f32::from(HSV_ENDS[slider])).round() as u16
    }

    /// Where the cursor goes when a page opens: near the end of a row, beside
    /// its text.
    pub fn cursor_place(&self, size: (u32, u32)) -> [f32; 2] {
        if let Some(quests) = &self.quests {
            return quests.cursor_place(size);
        }
        let place = match &self.palette {
            Some(Palette::Presets { selected, .. }) => Some(palette_place(*selected)),
            Some(Palette::Mixer { .. }) => Some([CODE[0], MIXED_Y]),
            None => None,
        };
        if let Some(place) = place {
            return to_screen(place, self.side(), size);
        }
        let row = self.in_view().find(|(index, ..)| *index == self.selected);
        let y = row.map_or(PAGE_FIRST, |(.., y)| y);
        let x = match self.kind.form() {
            Some(form) => {
                let [left, width] = self.plate(form, self.selected);
                left + width - ROW_STEP
            }
            None => PAGE_EDGES[1] - PAGE_STEP,
        };
        to_screen([x, y], self.side(), size)
    }

    /// The window and its rows, drawn with the game's art.
    pub(crate) fn art_sprites(
        &self,
        buttons: &Buttons,
        size: (u32, u32),
        moves: &Moves,
    ) -> Vec<Sprite> {
        let mut sprites = Vec::new();
        match self.kind.form() {
            Some(form) => self.form_sprites(form, buttons, size, moves, &mut sprites),
            None => {
                let columns = part([PAGE_LEFT, PAGE_LEFT + PAGE_WIDTH], [0.0, 1.0]);
                for (index, _, y) in self.in_view() {
                    let texture = match index == self.selected {
                        true => SELECTED_PAGE_PLATE,
                        false => PAGE_PLATE,
                    };
                    let rows = around(y + PAGE_PLATE_DROP, PLATE_SIZE);
                    sprites.extend(picture(texture, &columns, &rows, self.side(), size));
                }
            }
        }
        sprites
    }

    fn form_sprites(
        &self,
        form: &Form,
        buttons: &Buttons,
        size: (u32, u32),
        moves: &Moves,
        sprites: &mut Vec<Sprite>,
    ) {
        let [left, top, width, height] = self.window(form);
        let (texture, top, height) = match height < SMALLEST_LARGE {
            _ if self.kind == Kind::Training => (WINDOW, top, height),
            true => (WINDOW, top - SHORT_RISE, height + SHORT_HEIGHT),
            false => (LARGE_WINDOW, top, height),
        };
        let columns = stretched(left, width, WINDOW_SIZE, WINDOW_STRETCH);
        let rows = stretched(top, height, WINDOW_SIZE, WINDOW_STRETCH);
        sprites.extend(picture(texture, &columns, &rows, self.side(), size));
        if self.kind == Kind::Rooms {
            let [left, top, width] = ROOMS_HEADER;
            let columns = part([left, left + width], [0.0, 1.0]);
            let rows = part([top, top + HEADER_SIZE[1]], [0.0, 1.0]);
            sprites.extend(picture(HEADER, &columns, &rows, self.side(), size));
        }
        if self.kind == Kind::Teams {
            let [left, top, width, height] = ROOM;
            let columns = stretched(left, width, WINDOW_SIZE, WINDOW_STRETCH);
            let rows = stretched(top, height, WINDOW_SIZE, WINDOW_STRETCH);
            sprites.extend(picture(LARGE_WINDOW, &columns, &rows, self.side(), size));
            let [middle, y] = ROOM_TITLE;
            let [columns, rows] = [around(middle, HEADER_SIZE[0]), around(y, HEADER_SIZE[1])];
            sprites.extend(picture(HEADER, &columns, &rows, self.side(), size));
            let [left, width] = ROOM_PLATE;
            let columns = wide(left, width, PLATE_SIZE, PLATE_STRETCH);
            // Whether each place has a member, and whether that is the player.
            let (teams, taken) = match (&self.online, &self.teams) {
                (Some(OnlineRoom::Members { teams, members, .. }), _) => {
                    let members = members.iter().map(|m| Some(m.as_ref()?.is_you));
                    (teams.clone(), members.collect())
                }
                (_, Some(teams)) => {
                    let count = teams.iter().sum::<usize>();
                    (teams.clone(), (0..count).map(|i| Some(i == 0)).collect())
                }
                _ => (Vec::new(), Vec::new()),
            };
            for (plate, is_you) in plates(&teams).into_iter().zip(taken) {
                let Some(is_you) = is_you else {
                    continue;
                };
                let y = top + plate;
                let rows = part([y - PLATE_SIZE / 2.0, y + PLATE_SIZE / 2.0], [0.0, 0.5]);
                sprites.extend(picture(PLATE, &columns, &rows, self.side(), size));
                // The player's own.
                if is_you {
                    let rows = around(y, PLATE_SIZE);
                    sprites.extend(picture(SELECTED_PLATE, &columns, &rows, self.side(), size));
                }
            }
        }
        if self.kind == Kind::Buttons {
            let [left, top, right, bottom] = FIELD_PLACE;
            let columns = stretched(left, right - left, 32.0, [14.0, 18.0]);
            let rows = stretched(top, bottom - top, 32.0, [14.0, 18.0]);
            let field = picture(FIELD, &columns, &rows, self.side(), size);
            sprites.extend(field.into_iter().map(|sprite| Sprite {
                colors: [[1.0, 1.0, 1.0, FIELD_ALPHA]; 4],
                ..sprite
            }));
        }

        let mut draw = |texture, columns: &[(f32, f32)], rows: &[(f32, f32)]| {
            sprites.extend(picture(texture, columns, rows, self.side(), size));
        };
        if self.kind == Kind::Training {
            let [width, height] = HEADER_SIZE;
            let columns = part([HEADER_LEFT, HEADER_LEFT + width], [0.0, 1.0]);
            let y = self.first_middle(form) - HEADER_RISE;
            draw(HEADER, &columns, &around(y, height));
        }
        if self.search.is_some() {
            let [x, y] = SEARCH;
            let left = x - SEARCH_WIDTH / 2.0;
            let columns = wide(left, SEARCH_WIDTH, VALUE_SIZE[0], VALUE_STRETCH);
            draw(VALUE, &columns, &around(y, VALUE_SIZE[1]));
        }
        if let Some(([middle, top, bottom], [knob, knob_end])) = self.scroll(form) {
            let [width, height] = SCROLL_PICTURE;
            let shares = |rows: [(f32, f32); 4], length: f32| {
                rows.map(|(y, share)| (y, share * length / height))
            };
            let columns = around(middle, GROOVE_SIZE[0]);
            let columns = columns.map(|(x, share)| (x, share * GROOVE_SIZE[0] / width));
            let rows = stretched(top, bottom - top, GROOVE_SIZE[1], GROOVE_STRETCH);
            draw(SCROLL, &columns, &shares(rows, GROOVE_SIZE[1]));
            let columns = around(middle, KNOB_SIZE[0]);
            let columns = columns.map(|(x, s)| (x, (KNOB_LEFT + s * KNOB_SIZE[0]) / width));
            let rows = stretched(knob, knob_end - knob, KNOB_SIZE[1], KNOB_STRETCH);
            draw(SCROLL, &columns, &shares(rows, KNOB_SIZE[1]));
        }

        // The movie has the plates of the rooms.
        let rows = self.in_view().filter(|_| self.kind != Kind::Rooms);
        for (index, row, y) in rows {
            let is_device = index < self.kind.above();
            let is_selected = index == self.selected;
            let [left, width] = self.plate(form, index);
            let columns = wide(left, width, PLATE_SIZE, PLATE_STRETCH);
            let [upper, lower] = [[0.0, 0.5], [0.5, 1.0]]
                .map(|shares| part([y - PLATE_SIZE / 2.0, y + PLATE_SIZE / 2.0], shares));
            sprites.extend(picture(PLATE, &columns, &upper, self.side(), size));
            if form.light > 0.0 && !is_device {
                let columns = wide(left, form.light, PLATE_SIZE, [24.0, 32.0]);
                sprites.extend(picture(PLATE, &columns, &lower, self.side(), size));
            }
            if is_selected {
                let rows = around(y, PLATE_SIZE);
                let plate = picture(SELECTED_PLATE, &columns, &rows, self.side(), size);
                sprites.extend(lit(plate, moves.selected_for));
            }
            let icons = row.icon.map_or(Vec::new(), RowIcon::pictures);
            for (i, number) in icons.into_iter().enumerate() {
                let left = form.text - SKILL_ICON_INSET + i as f32 * SKILL_ICON_ROOM;
                sprites.extend(icon(number, [left, y], Some(buttons), self.side(), size));
            }
            if self.palette.is_none() {
                self.value_sprites(form, buttons, index, row, y, size, moves, sprites);
            }
        }
        let mut draw = |texture, columns: &[(f32, f32)], rows: &[(f32, f32)]| {
            sprites.extend(picture(texture, columns, rows, self.side(), size));
        };
        if self.palette.is_some() {
            let [left, top, width, height] = Self::palette_window();
            let columns = stretched(left, width, WINDOW_SIZE, WINDOW_STRETCH);
            let rows = stretched(top, height, WINDOW_SIZE, WINDOW_STRETCH);
            draw(LARGE_WINDOW, &columns, &rows);
        }
        if let Some(([x, y], width, places)) = self.tab_places() {
            let rows = around(y, VALUE_SIZE[1]);
            let columns = wide(x - width / 2.0, width, VALUE_SIZE[0], VALUE_STRETCH);
            draw(TAB, &columns, &rows);
            for (middle, from) in places.into_iter().zip([0.0, 0.5]) {
                let columns = around(middle, 64.0).map(|(x, share)| (x, from + share / 2.0));
                draw(TAB_BUTTONS, &columns, &rows);
            }
        }
        if let Some(Palette::Mixer { .. }) = &self.palette {
            let [x, width] = CODE;
            let columns = wide(x - width / 2.0, width, VALUE_SIZE[0], VALUE_STRETCH);
            draw(VALUE, &columns, &around(MIXED_Y, VALUE_SIZE[1]));
        }
        sprites.extend(self.palette_sprites(size));
        if let Some(Palette::Presets {
            current: Some(current),
            ..
        }) = &self.palette
        {
            let [x, y] = palette_place(*current);
            let (columns, rows) = (around(x, CHECK_SIZE), around(y - 3.0, CHECK_SIZE));
            sprites.extend(picture(CHECK, &columns, &rows, self.side(), size));
        }
    }

    /// The picture of the window with the colours: left, top, width, height.
    fn palette_window() -> [f32; 4] {
        let [left, width] = PALETTE_WINDOW;
        let height = CREATOR.height + CREATOR.shown as f32 * ROW_STEP;
        [left, CREATOR.window[1], width, height]
    }

    #[allow(clippy::too_many_arguments)]
    fn value_sprites(
        &self,
        form: &Form,
        buttons: &Buttons,
        index: usize,
        row: &Row,
        y: f32,
        size: (u32, u32),
        moves: &Moves,
        sprites: &mut Vec<Sprite>,
    ) {
        let mut draw = |texture, columns: &[(f32, f32)], rows: &[(f32, f32)]| {
            sprites.extend(picture(texture, columns, rows, self.side(), size));
        };
        let [middle, width] = self.value(form, index);
        if matches!(
            row.value,
            Value::Choice(_) | Value::Text(_) | Value::Bar(..)
        ) {
            let left = middle - width / 2.0;
            let columns = wide(left, width, VALUE_SIZE[0], VALUE_STRETCH);
            draw(VALUE, &columns, &around(y, VALUE_SIZE[1]));
        }
        match row.value {
            Value::Choice(_) | Value::Colors(..) if self.has_arrows(index, row) => {
                let rows = around(y, ARROW_SIZE);
                for (is_after, x) in [false, true].into_iter().zip(self.arrows(index)) {
                    let (shift, fade) = moves.arrow(index, is_after);
                    let columns = around(x + shift, ARROW_SIZE);
                    let columns = match is_after {
                        true => columns.map(|(x, share)| (x, 1.0 - share)),
                        false => columns,
                    };
                    let arrow = picture(ARROW, &columns, &rows, self.side(), size);
                    sprites.extend(arrow.into_iter().map(|sprite| Sprite { fade, ..sprite }));
                }
            }
            Value::Bar(filled, parts) => {
                let left = middle - BAR_SIZE[0] / 2.0;
                let [top, bottom] = [y - BAR_SIZE[1] / 2.0, y + BAR_SIZE[1] / 2.0];
                let first = if parts > 5 { 0.0 } else { 2.0 };
                let mut bar = |row: f32, end: f32| {
                    let columns = part([left, left + end], [0.0, end / BAR_SIZE[0]]);
                    let shares = [row, row + 1.0].map(|row| row / BAR_ROWS);
                    draw(BARS, &columns, &part([top, bottom], shares));
                };
                bar(first, BAR_SIZE[0]);
                let share = f32::from(filled.min(parts)) / f32::from(parts);
                let [from, to] = BAR_PARTS;
                bar(first + 1.0, from + (to - from) * share);
            }
            Value::Button(number, _) => {
                if let Some((texture, [width, height])) = buttons.get(number) {
                    draw(texture, &around(middle, width), &around(y, height));
                }
            }
            Value::Check(true) => {
                let [x, up] = CHECK_PLACE;
                draw(CHECK, &around(x, CHECK_SIZE), &around(y + up, CHECK_SIZE));
            }
            _ => {}
        }
        sprites.extend(self.color_sprites(form, index, row, y, size));
    }

    /// The colours of a row.
    fn color_sprites(
        &self,
        form: &Form,
        index: usize,
        row: &Row,
        y: f32,
        size: (u32, u32),
    ) -> Vec<Sprite> {
        let Value::Colors(colors, selected) = &row.value else {
            return Vec::new();
        };
        let [middle, _] = self.value(form, index);
        let swatch = |(i, color): (usize, &[u8; 3])| {
            let x = swatch_place(middle, colors.len(), i);
            let is_selected = index == self.selected && i == *selected;
            let frame = is_selected.then_some(FRAME_COLOR);
            self.swatch([x, y], SWATCH, *color, frame, size)
        };
        colors.iter().enumerate().flat_map(swatch).collect()
    }

    /// A raised field of one colour around a place, and a frame around that.
    fn swatch(
        &self,
        [x, y]: [f32; 2],
        [width, height]: [f32; 2],
        color: [u8; 3],
        frame: Option<[f32; 4]>,
        size: (u32, u32),
    ) -> Vec<Sprite> {
        let field = grown([x, y, x, y], [width / 2.0, height / 2.0]);
        let mut sprites = Vec::new();
        let mut fill = |rect: Rect, color: [f32; 4]| {
            sprites.extend(cut_box(rect, 0.0, [color; 2], self.side(), size));
        };
        match frame {
            Some(frame) => fill(grown(field, [FRAME; 2]), frame),
            None => fill(grown(field, [1.0; 2]), SWATCH_EDGE),
        }
        fill(field, opaque(color));
        let [left, top, right, bottom] = field;
        fill([left, top, right, top + 2.0], BEVEL[0]);
        fill([left, bottom - 2.0, right, bottom], BEVEL[1]);
        sprites
    }

    /// What is chosen from in the window with the colours.
    fn palette_sprites(&self, size: (u32, u32)) -> Vec<Sprite> {
        let mut sprites = Vec::new();
        match &self.palette {
            None => {}
            Some(Palette::Presets {
                colors, selected, ..
            }) => {
                for (index, color) in colors.iter().enumerate() {
                    if index != *selected {
                        sprites.extend(self.swatch(
                            palette_place(index),
                            SWATCH,
                            *color,
                            None,
                            size,
                        ));
                    }
                }
                // Its frame goes over the others.
                if let Some(color) = colors.get(*selected) {
                    let (place, frame) = (palette_place(*selected), Some(PALETTE_FRAME_COLOR));
                    sprites.extend(self.swatch(place, SWATCH, *color, frame, size));
                }
            }
            Some(Palette::Mixer {
                rgb,
                hsv,
                before,
                selected,
                ..
            }) => {
                for (slider, y) in SLIDER_ROWS.into_iter().enumerate() {
                    let is_selected = slider == *selected;
                    sprites.extend(self.slider_sprites(slider, *hsv, y, is_selected, size));
                }
                for (x, color) in MIXED.into_iter().zip([before, rgb]) {
                    sprites.extend(self.swatch([x, MIXED_Y], MIXED_SIZE, *color, None, size));
                }
                if *selected == CODE_ROW {
                    let [x, width] = CODE;
                    let [left, right] = [x - width / 2.0 + 6.0, x + width / 2.0 - 6.0];
                    let line = [left, MIXED_Y + 14.0, right, MIXED_Y + 17.0];
                    sprites.extend(cut_box(line, 0.0, [FRAME_COLOR; 2], self.side(), size));
                }
            }
        }
        sprites
    }

    fn slider_sprites(
        &self,
        slider: usize,
        hsv: [u16; 3],
        y: f32,
        is_selected: bool,
        size: (u32, u32),
    ) -> Vec<Sprite> {
        let mut sprites = Vec::new();
        let [from, to] = SLIDER;
        let half = SLIDER_HEIGHT / 2.0;
        let track = [from, y - half, to, y + half];
        let mut fill = |rect: Rect, color: [f32; 4]| {
            sprites.extend(cut_box(rect, 0.0, [color; 2], self.side(), size));
        };
        match is_selected {
            true => fill(grown(track, [FRAME; 2]), FRAME_COLOR),
            false => fill(grown(track, [1.0; 2]), SWATCH_EDGE),
        }
        let colors = slider_colors(slider, hsv);
        let step = (to - from) / (colors.len() - 1) as f32;
        for (i, pair) in colors.windows(2).enumerate() {
            let left = from + i as f32 * step;
            let corners = [
                [left, y - half],
                [left + step, y - half],
                [left, y + half],
                [left + step, y + half],
            ];
            let corners = corners.map(|corner| to_screen(corner, self.side(), size));
            sprites.push(quad(corners, [pair[0], pair[1], pair[0], pair[1]]));
        }
        let share = f32::from(hsv[slider]) / f32::from(HSV_ENDS[slider]);
        let x = from + share * (to - from);
        let knob = grown([x, y, x, y], KNOB.map(|length| length / 2.0));
        let mut fill = |rect: Rect, color: [f32; 4]| {
            sprites.extend(cut_box(rect, 0.0, [color; 2], self.side(), size));
        };
        fill(grown(knob, [1.5; 2]), [0.0, 0.0, 0.0, 1.0]);
        fill(knob, WHITE);
        sprites
    }

    /// Drawn without the game's art.
    pub(crate) fn plain_sprites(&self, size: (u32, u32)) -> Vec<Sprite> {
        let mut sprites = Vec::new();
        let side = self.side();
        let mut fill = |rect: Rect, cut: f32, colors: Gradient| {
            sprites.extend(cut_box(rect, cut, colors, side, size));
        };
        let colors = |is_selected| if is_selected { SELECTED } else { ITEM };
        let around = |[x, y]: [f32; 2], [width, height]: [f32; 2]| {
            grown([x, y, x, y], [width / 2.0, height / 2.0])
        };
        if let Some(form) = self.kind.form() {
            // The pictures have empty edges.
            const EDGE: f32 = 37.0;
            let [left, top, width, height] = self.window(form);
            let window = [left, top, left + width, top + height];
            let above = match self.kind {
                Kind::Training => EDGE + SHORT_RISE,
                _ => EDGE,
            };
            let window = grown(window, [-EDGE, -above]);
            fill(grown(window, [BORDER; 2]), PANEL_CUT, [BORDER_COLOR; 2]);
            fill(window, PANEL_CUT, PANEL);
            if self.kind == Kind::Training {
                let y = self.first_middle(form) - HEADER_RISE;
                fill(
                    around([HEADER_TEXT, y], [300.0, 34.0]),
                    ITEM_CUT,
                    HEADER_COLOR,
                );
            }
            if self.kind == Kind::Buttons {
                fill(FIELD_PLACE, 0.0, [FIELD_COLOR; 2]);
            }
            if self.palette.is_none()
                && let Some((place, width, _)) = self.tab_places()
            {
                fill(around(place, [width, 26.0]), ITEM_CUT, PLAYER_COLOR);
            }
            if self.search.is_some() {
                let place = around(SEARCH, [SEARCH_WIDTH, 26.0]);
                fill(place, ITEM_CUT, [VALUE_COLOR; 2]);
            }
            if let Some(([middle, top, bottom], [knob, knob_end])) = self.scroll(form) {
                fill(
                    [middle - 4.0, top, middle + 4.0, bottom],
                    0.0,
                    [VALUE_COLOR; 2],
                );
                fill(
                    [middle - 3.0, knob, middle + 3.0, knob_end],
                    0.0,
                    [WHITE; 2],
                );
            }
            for (index, row, y) in self.in_view() {
                let is_selected = index == self.selected;
                let [left, width] = self.plate(form, index);
                let half = ROW_STEP / 2.0 - 0.5;
                let plate = [left + 5.0, y - half, left + width - 5.0, y + half];
                fill(plate, ITEM_CUT, colors(is_selected));
                let [middle, width] = self.value(form, index);
                match row.value {
                    _ if self.palette.is_some() => {}
                    Value::Choice(_) | Value::Text(_) => {
                        fill(
                            around([middle, y], [width, 26.0]),
                            ITEM_CUT,
                            [VALUE_COLOR; 2],
                        );
                    }
                    Value::Bar(filled, parts) => {
                        fill(
                            around([middle, y], [width, 26.0]),
                            ITEM_CUT,
                            [VALUE_COLOR; 2],
                        );
                        let [from, to] = BAR_PARTS.map(|x| middle - BAR_SIZE[0] / 2.0 + x);
                        let step = (to - from) / f32::from(parts);
                        for i in 0..parts {
                            let left = from + step * f32::from(i);
                            let color = if i < filled { SELECTED } else { [OFF_TEXT; 2] };
                            fill(
                                [left + 1.0, y - 7.0, left + step - 1.0, y + 7.0],
                                0.0,
                                color,
                            );
                        }
                    }
                    Value::Check(true) => {
                        let mark = around([left + 10.0, y], [8.0, 8.0]);
                        fill(mark, 0.0, [CHECK_COLOR; 2]);
                    }
                    _ => {}
                }
            }
            if self.palette.is_some() {
                let [left, top, width, height] = Self::palette_window();
                let window = [left, top, left + width, top + height];
                let window = grown(window, [-EDGE; 2]);
                fill(grown(window, [BORDER; 2]), PANEL_CUT, [BORDER_COLOR; 2]);
                fill(window, PANEL_CUT, PANEL);
                if let Some((place, width, _)) = self.tab_places() {
                    fill(around(place, [width, 26.0]), ITEM_CUT, PLAYER_COLOR);
                }
                if let Some(Palette::Mixer { .. }) = &self.palette {
                    let [x, width] = CODE;
                    let plate = around([x, MIXED_Y], [width, 26.0]);
                    fill(plate, ITEM_CUT, [VALUE_COLOR; 2]);
                }
            } else {
                for (index, row, y) in self.in_view() {
                    sprites.extend(self.color_sprites(form, index, row, y, size));
                }
            }
        } else {
            for (index, _, y) in self.in_view() {
                let [left, right] = PAGE_EDGES;
                let plate = [left, y - 20.0, right, y + 20.0];
                fill(plate, ITEM_CUT, colors(index == self.selected));
            }
        }
        sprites.extend(self.palette_sprites(size));
        sprites
    }

    /// `buttons` are the game's pictures, if there are any.
    pub(crate) fn text(&self, buttons: Option<&Buttons>) -> Vec<HudText> {
        let has_art = buttons.is_some();
        let mut text = Vec::new();
        if self.kind == Kind::Training {
            let place = [HEADER_TEXT, self.first_middle(&TRAINING) - HEADER_RISE];
            let (size, color) = (HEADER_TEXT_SIZE, HEADER_TEXT_COLOR);
            text.push(self.line(&self.subtitle, place, Align::Center, size, color));
        }
        if let Some((place, _, places)) = self.tab_places() {
            let label = match &self.palette {
                Some(palette) => palette.name(),
                None => self.tab.as_deref().unwrap_or("P1 Settings"),
            };
            let mut write = |label: &str, place| {
                text.push(self.line(label, place, Align::Center, TEXT_SIZE, SELECTED_TEXT));
            };
            write(label, place);
            if !has_art {
                for (label, x) in ["LB", "RB"].into_iter().zip(places) {
                    write(label, [x, place[1]]);
                }
            }
        }
        if let Some(search) = &self.search {
            let (label, color) = match (search.is_active, search.text.as_str()) {
                (true, typed) => (format!("{typed}_"), WHITE),
                (false, "") => ("Search".to_owned(), OFF_TEXT),
                (false, typed) => (typed.to_owned(), WHITE),
            };
            text.push(HudText {
                max_width: Some(SEARCH_WIDTH - 2.0 * VALUE_STRETCH[0]),
                ..self.line(
                    &label,
                    [SEARCH_TEXT, SEARCH[1]],
                    Align::Left,
                    TEXT_SIZE,
                    color,
                )
            });
        }
        text.extend(self.mixer_text());
        if let Some(OnlineRoom::List { message, .. }) = &self.online {
            let [left, _, width, _] = self.window(&ROOMS);
            let y = ROOMS.first + 2.5 * room_list::STEP;
            let lines = message.lines().enumerate();
            let first = y - (message.lines().count().saturating_sub(1)) as f32 * MESSAGE_LINE / 2.0;
            text.extend(lines.map(|(i, words)| {
                let place = [left + width / 2.0, first + i as f32 * MESSAGE_LINE];
                self.line(words, place, Align::Center, TEXT_SIZE, WHITE)
            }));
        }
        // The movie has the text of the rooms.
        let rows = (self.in_view()).filter(|_| !has_art || self.kind != Kind::Rooms);
        for (index, row, y) in rows {
            let color = text_color(row.is_on, index == self.selected);
            let Some(form) = self.kind.form() else {
                let place = [PAGE_TEXT, y];
                text.push(self.line(&row.label, place, Align::Left, PAGE_TEXT_SIZE, color));
                continue;
            };
            let [middle, width] = self.value(form, index);
            // Names from the game's files can be longer than the plate.
            let room = match self.kind {
                _ if self.palette.is_some() => Some(PALETTE_LABELS - form.text),
                Kind::Creator if row.value != Value::None => {
                    Some(CREATOR_ARROWS[0] - ROW_STEP / 2.0 - form.text)
                }
                Kind::Creator | Kind::List => {
                    Some(form.plate[0] + form.plate[1] - ROW_STEP / 2.0 - form.text)
                }
                _ => None,
            };
            let shift = match row.icon {
                Some(icon) if has_art => {
                    icon.pictures().len() as f32 * SKILL_ICON_ROOM - SKILL_ICON_INSET
                }
                _ => 0.0,
            };
            let place = [form.text + shift, y];
            text.push(HudText {
                max_width: room.map(|room| room - shift),
                ..self.line(&row.label, place, Align::Left, TEXT_SIZE, color)
            });
            if self.palette.is_some() {
                continue;
            }
            // The plate behind a value stays dark.
            let on_plate = text_color(row.is_on, false);
            let mut value = |value: &str, x, color| {
                text.push(self.line(value, [x, y], Align::Center, TEXT_SIZE, color));
            };
            match &row.value {
                Value::Colors(..) if !has_art && self.has_arrows(index, row) => {
                    let [before, after] = self.arrows(index);
                    value("<", before, color);
                    value(">", after, color);
                }
                Value::Choice(name) => {
                    let room = Some(width - VALUE_STRETCH[0]);
                    text.push(HudText {
                        max_width: room.filter(|_| self.kind == Kind::Creator),
                        ..self.line(name, [middle, y], Align::Center, TEXT_SIZE, on_plate)
                    });
                    let mut value = |value: &str, x, color| {
                        text.push(self.line(value, [x, y], Align::Center, TEXT_SIZE, color));
                    };
                    if !has_art && self.has_arrows(index, row) {
                        let [before, after] = self.arrows(index);
                        value("<", before, color);
                        value(">", after, color);
                    }
                }
                Value::Text(typed) => {
                    let place = [middle, y];
                    text.push(HudText {
                        max_width: Some(width - VALUE_STRETCH[0]),
                        ..self.line(typed, place, Align::Center, TEXT_SIZE, on_plate)
                    });
                }
                Value::Button(number, name) if buttons.is_none_or(|b| b.get(*number).is_none()) => {
                    value(name, middle, color);
                }
                _ => {}
            }
        }
        text
    }

    /// The names and numbers of the sliders, and the code.
    fn mixer_text(&self) -> Vec<HudText> {
        let Some(Palette::Mixer {
            hsv,
            code,
            selected,
            ..
        }) = &self.palette
        else {
            return Vec::new();
        };
        let mut text = Vec::new();
        let mut write = |label: &str, place, align, is_selected| {
            let color = if is_selected { FRAME_COLOR } else { WHITE };
            text.push(self.line(label, place, align, TEXT_SIZE, color));
        };
        for (slider, y) in SLIDER_ROWS.into_iter().enumerate() {
            let is_selected = slider == *selected;
            let name = [SLIDER[0], y - SLIDER_NAME];
            write(SLIDER_NAMES[slider], name, Align::Left, is_selected);
            let number = hsv[slider].to_string();
            write(&number, [SLIDER_NUMBER, y], Align::Center, is_selected);
        }
        let above = MIXED_Y - MIXED_SIZE[1] / 2.0 - 14.0;
        for (label, x) in ["Before", "Now", "Color Code"]
            .into_iter()
            .zip([MIXED[0], MIXED[1], CODE[0]])
        {
            let is_selected = label == "Color Code" && *selected == CODE_ROW;
            write(label, [x, above], Align::Center, is_selected);
        }
        write(
            &format!("#{code}"),
            [CODE[0], MIXED_Y],
            Align::Center,
            false,
        );
        text
    }
}

/// The left and right edge of the screen on the layout.
fn sides(size: (u32, u32)) -> [f32; 2] {
    let [from, _] = to_screen([0.0, 0.0], SIDE, size);
    let [to, _] = to_screen([LAYOUT_WIDTH, 0.0], SIDE, size);
    let spare = from / (to - from) * LAYOUT_WIDTH;
    [-spare, LAYOUT_WIDTH + spare]
}

fn line(line: &str, [x, y]: [f32; 2], align: Align, size: f32, color: [f32; 4]) -> HudText {
    HudText {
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
    }
}

/// The page's name.
pub(crate) fn subtitle_text(name: &str) -> HudText {
    HudText {
        has_outline: true,
        max_width: None,
        ..line(name, SUBTITLE, Align::Left, SUBTITLE_SIZE, WHITE)
    }
}

pub(crate) fn description_text(description: &str) -> HudText {
    line(description, GUIDE_TEXT, Align::Left, TEXT_SIZE, WHITE)
}

/// The strip behind the description.
pub(crate) fn guide_sprites(size: (u32, u32), has_art: bool) -> Vec<Sprite> {
    let [left, right] = sides(size);
    if !has_art {
        let [top, bottom] = GUIDE_ROWS;
        let strip = [left, top, right, bottom];
        return cut_box(strip, 0.0, [GUIDE_COLOR; 2], SIDE, size).to_vec();
    }
    let columns = wide(left, right - left, GUIDE_SIZE, GUIDE_STRETCH);
    picture(GUIDE, &columns, &part(GUIDE_ROWS, [0.0, 1.0]), SIDE, size)
}

/// The title with this texture and, with the game's art, the emblem.
pub(crate) fn title_sprites(
    size: (u32, u32),
    seconds: f32,
    moment: Moment,
    title: Option<usize>,
    emblem: Option<Option<(Emblem, Pose)>>,
) -> Vec<Sprite> {
    let still = |texture, [x, y]: [f32; 2], length| {
        picture(texture, &around(x, length), &around(y, length), SIDE, size)
    };
    let grow = |mut sprites: Vec<Sprite>, delay| {
        let pose = moment.title_pose(delay);
        pose.sprites(&mut sprites, EMBLEM, SIDE, size);
        sprites
    };
    let mut line = vec![];
    match emblem {
        Some(Some((emblem, pose))) => {
            line = still(EMBLEM_DISC, EMBLEM_INSIDE, EMBLEM_INSIDE_SIZE);
            line.extend(emblem.sprites(pose, size));
        }
        Some(None) => line = still(CLOUDS, EMBLEM_INSIDE, EMBLEM_INSIDE_SIZE),
        None => {}
    }
    if let Some(texture) = title {
        let [left, top] = TITLE_PLACE;
        let [width, height] = title::SIZE;
        let columns = part([left, left + width], [0.0, 1.0]);
        let rows = part([top, top + height], [0.0, 1.0]);
        line.extend(picture(texture, &columns, &rows, SIDE, size));
    }
    let line = grow(line, TITLE_LINE);
    if emblem.is_none() {
        return line;
    }
    let arcs = ring(ARCS, 128.0, seconds / ARCS_QUARTER, size);
    let mut disc = still(GLOW_DISC, EMBLEM, 512.0);
    disc.extend(arcs);
    let mut sprites = grow(disc, TITLE_DISC);
    let mut rings: Vec<_> = ring(TICKS, 128.0, seconds / TICKS_QUARTER, size).collect();
    let light = still(RING, EMBLEM, 256.0);
    rings.extend(light.into_iter().map(|sprite| Sprite {
        blend: Blend::Add,
        ..sprite
    }));
    sprites.extend(grow(rings, TITLE_RING));
    sprites.extend(line);
    sprites
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(kind: Kind, count: usize, value: Value) -> Options {
        let row = |i| Row {
            label: format!("Row {i}"),
            icon: None,
            value: value.clone(),
            is_on: true,
        };
        Options {
            kind,
            title: None,
            emblem: None,
            subtitle: "Page".into(),
            tab: None,
            rows: (0..count).map(row).collect(),
            selected: 0,
            first: 0,
            description: "".into(),
            hints: vec![],
            pushed: None,
            dialog: None,
            chart: None,
            palette: None,
            search: None,
            demonstration: None,
            soul: None,
            teams: None,
            quests: None,
            online: None,
        }
    }

    #[test]
    fn the_display_has_round_corners() {
        let sprites = rounded_picture(Some(3), (1280, 720));
        let area: f32 = (sprites.iter())
            .map(|s| (s.corners[1][0] - s.corners[0][0]) * (s.corners[2][1] - s.corners[0][1]))
            .sum();
        let [left, top, right, bottom] = DISPLAY;
        // Four corners without their quarter of a circle.
        let cut = (4.0 - std::f32::consts::PI) * DISPLAY_RADIUS.powi(2);
        let whole = (right - left) * (bottom - top);
        assert!((area - (whole - cut)).abs() < 5.0, "{area} of {whole}");
    }

    #[test]
    fn the_panel_of_a_super_soul_has_room_for_long_texts() {
        let icons = Icons {
            set: Default::default(),
            pictures: None,
            own: Default::default(),
        };
        let texts = |description: &str| {
            let panel = SoulPanel {
                ki_blast: None,
                own_ki_blast: "Rush Ki Blast".into(),
                description: description.to_owned(),
                limit_burst: "Burst.".to_owned(),
            };
            let width = |text: &str, size: f32| text.len() as f32 * size / 2.0;
            let (_, texts) = panel.drawn(false, &icons, (1280, 720), width);
            let place = |text: &HudText| match text.place {
                HudPlace::Layout { y, .. } => (text.lines[0].clone(), y),
                _ => unreachable!(),
            };
            texts.iter().map(place).collect::<Vec<_>>()
        };
        let y = |texts: &[(String, f32)], line: &str| {
            let found = texts.iter().find(|(text, _)| text == line);
            found.unwrap_or_else(|| panic!("no {line}")).1
        };
        let short = texts("One\nTwo\n\nThree");
        let step = y(&short, "Two") - y(&short, "One");
        assert_eq!(y(&short, "Three") - y(&short, "Two"), 2.0 * step);
        // Without ki blasts of its own there is nothing to compare.
        assert_eq!(y(&short, "---"), SOUL_TYPE_Y);
        assert!(short.iter().all(|(text, _)| text != "Rush Ki Blast"));

        let long = texts(&["Line"; 20].join("\n"));
        assert!(y(&long, "---") < SOUL_TYPE_Y);
        assert!(y(&long, "Line") > y(&long, "---"));
        assert!(long.iter().filter(|(text, _)| text == "Line").count() == 20);
        assert!(long.iter().rfind(|(text, _)| text == "Line").unwrap().1 < SOUL_FIELD[3]);
        assert_eq!(y(&long, "Burst."), y(&short, "Burst."));
    }

    #[test]
    fn a_list_moves_no_more_than_it_has_to() {
        let kind = Kind::Values;
        assert_eq!(kind.first_shown(0, 9, 14), 0);
        assert_eq!(kind.first_shown(0, 10, 14), 1);
        assert_eq!(kind.first_shown(4, 13, 14), 4);
        assert_eq!(kind.first_shown(4, 3, 14), 3);
        assert_eq!(kind.first_shown(9, 13, 14), 4);
        assert_eq!(kind.first_shown(0, 2, 3), 0);
        // The device is above the list.
        assert_eq!(Kind::Buttons.first_shown(3, 0, 20), 0);
        assert_eq!(Kind::Buttons.first_shown(0, 11, 20), 1);
        assert_eq!(Kind::Buttons.last_first(20), 9);
    }

    #[test]
    fn finds_what_is_under_the_mouse_at_every_size() {
        for size in [(1280, 720), (1920, 1080), (3440, 1440), (1024, 1024)] {
            for (kind, count) in [
                (Kind::Pages, 4),
                (Kind::Values, 14),
                (Kind::Buttons, 20),
                (Kind::Choices, 30),
                (Kind::Training, 5),
                (Kind::Creator, 16),
                (Kind::List, 300),
                (Kind::Teams, 9),
                (Kind::Rooms, 6),
            ] {
                let mut page = page(kind, count, Value::None);
                for selected in 0..count {
                    page.selected = selected;
                    page.first = kind.first_shown(page.first, selected, count);
                    let place = page.cursor_place(size);
                    let target = page.target_at(place, size);
                    assert_eq!(target, Some(Target::Row(selected)), "{kind:?} {size:?}");
                }
                assert_eq!(page.target_at([1.0, 1.0], size), None);
            }
        }
    }

    #[test]
    fn arrows_and_bars_can_be_clicked() {
        let size = (1280, 720);
        let mut choice = page(Kind::Values, 3, Value::Choice("ON".into()));
        let y = VALUES.first;
        let at = |page: &Options, x| page.target_at([x, y], size);
        assert_eq!(at(&choice, VALUE_ARROWS[0]), Some(Target::Before(0)));
        assert_eq!(at(&choice, VALUE_ARROWS[1]), Some(Target::After(0)));
        assert_eq!(at(&choice, VALUES.value), Some(Target::Row(0)));
        choice.rows[0].is_on = false;
        assert_eq!(at(&choice, VALUE_ARROWS[0]), Some(Target::Row(0)));

        let bar = page(Kind::Values, 3, Value::Bar(2, 5));
        let left = VALUES.value - BAR_SIZE[0] / 2.0;
        let [from, to] = BAR_PARTS.map(|x| left + x);
        assert_eq!(at(&bar, from - 5.0), Some(Target::Parts(0, 0)));
        assert_eq!(at(&bar, from + 5.0), Some(Target::Parts(0, 1)));
        assert_eq!(at(&bar, to - 5.0), Some(Target::Parts(0, 5)));
        assert_eq!(at(&bar, VALUES.text), Some(Target::Row(0)));
    }

    #[test]
    fn the_knob_stays_in_its_groove() {
        for (kind, count) in [(Kind::Values, 14), (Kind::Buttons, 22), (Kind::Choices, 60)] {
            let form = kind.form().unwrap();
            let mut page = page(kind, count, Value::None);
            let [_, top, bottom] = form.scroll;
            assert_eq!(page.scroll(form).unwrap().1[0], top);
            page.first = kind.last_first(count);
            assert!((page.scroll(form).unwrap().1[1] - bottom).abs() < 0.01);
        }
        assert!(page(Kind::Values, 3, Value::None).scroll(&VALUES).is_none());
    }

    #[test]
    fn the_strip_reaches_both_edges() {
        for size in [(1280, 720), (3440, 1440), (1024, 1024)] {
            let edges = sides(size).map(|x| to_screen([x, 0.0], SIDE, size)[0]);
            assert!(edges[0].abs() < 0.1 && (edges[1] - size.0 as f32).abs() < 0.1);
        }
    }

    #[test]
    fn a_full_window_is_as_tall_as_in_the_game() {
        let height = |kind: Kind, count| {
            let page = page(kind, count, Value::None);
            page.window(kind.form().unwrap())[3]
        };
        assert_eq!(height(Kind::Values, 14), 494.0);
        assert_eq!(height(Kind::Values, 3), 256.0);
        assert_eq!(height(Kind::Buttons, 22), 547.0);
        assert_eq!(height(Kind::Choices, 38), 424.0);
        assert_eq!(height(Kind::Training, 5), 548.0);
        assert_eq!(height(Kind::Training, 6), 582.0);
    }

    #[test]
    fn the_training_settings_grow_from_the_middle() {
        // The rows of `POPUP_TRAINING.iggy` with 5 and 6 of them.
        for (count, first) in [(5, 300.0), (6, 283.0)] {
            let page = page(Kind::Training, count, Value::Choice("ON".into()));
            let y = page.in_view().next().unwrap().2;
            assert_eq!(y, first);
            let size = (1280, 720);
            let at = |x| page.target_at([x, y], size);
            assert_eq!(at(TRAINING_ARROWS[0]), Some(Target::Before(0)));
            assert_eq!(at(TRAINING_ARROWS[1]), Some(Target::After(0)));
        }
    }

    #[test]
    fn the_colors_of_a_row_can_be_clicked() {
        let size = (1280, 720);
        let y = CREATOR.first;
        let row = |count| page(Kind::Creator, 2, Value::Colors(vec![[9; 3]; count], 0));
        let at = |page: &Options, x| page.target_at([x, y], size);
        let four = row(4);
        for i in 0..4 {
            let x = swatch_place(CREATOR.value, 4, i);
            assert_eq!(at(&four, x), Some(Target::Color(0, i)));
        }
        assert_eq!(at(&four, CREATOR_ARROWS[0]), Some(Target::Before(0)));
        assert_eq!(at(&four, CREATOR_ARROWS[1]), Some(Target::After(0)));
        assert_eq!(at(&row(1), CREATOR_ARROWS[1]), Some(Target::Row(0)));
        assert_eq!(at(&row(1), CREATOR.value), Some(Target::Color(0, 0)));
    }

    #[test]
    fn the_window_with_the_colors_has_the_mouse() {
        for size in [(1280, 720), (1920, 1080), (3440, 1440), (1024, 1024)] {
            let mut page = page(Kind::Creator, 9, Value::None);
            for selected in 0..112 {
                page.palette = Some(Palette::Presets {
                    colors: vec![[0; 3]; 112],
                    selected,
                    current: None,
                });
                let target = page.target_at(page.cursor_place(size), size);
                assert_eq!(target, Some(Target::Preset(selected)));
            }
            page.palette = Some(Palette::Mixer {
                rgb: [0; 3],
                hsv: [0; 3],
                before: [0; 3],
                selected: 0,
                code: String::new(),
            });
            let at = |[x, y]: [f32; 2]| page.target_at(to_screen([x, y], SIDE, size), size);
            assert_eq!(at([CODE[0], MIXED_Y]), Some(Target::Code));
            for (row, y) in SLIDER_ROWS.into_iter().enumerate() {
                let end = HSV_ENDS[row];
                let middle = (SLIDER[0] + SLIDER[1]) / 2.0;
                assert_eq!(at([SLIDER[0] - 9.0, y]), Some(Target::Slider(row, 0)));
                assert_eq!(at([middle, y]), Some(Target::Slider(row, end / 2)));
                assert_eq!(at([SLIDER[1] + 9.0, y]), Some(Target::Slider(row, end)));
            }
            let next = Target::Tab { is_after: true };
            assert_eq!(at([PALETTE_BUTTONS[1], TAB_PLACE[1]]), Some(next));
            // The page behind it is out of reach.
            assert_eq!(at([CREATOR.text, CREATOR.first]), None);
        }
    }

    #[test]
    fn the_search_is_above_the_first_row() {
        let mut page = page(Kind::List, 20, Value::None);
        let at = |page: &Options| page.target_at(SEARCH, (1280, 720));
        assert_eq!(at(&page), None);
        page.search = Some(Search {
            text: String::new(),
            is_active: false,
        });
        assert_eq!(at(&page), Some(Target::Search));
        let first = page.target_at([CHOICES.text, CHOICES.first], (1280, 720));
        assert_eq!(first, Some(Target::Row(0)));
    }
}

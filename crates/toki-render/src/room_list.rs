//! The rooms that others opened, in the list that the game shows after a search
//! (`SEARCH_LIST.iggy`). Its window and the plate behind its title are drawn by
//! the page ([`crate::options`]): the plate comes from another movie and lies
//! between the two.

use std::sync::Arc;

use toki_formats::iggy::{Character, Matrix, Movie, Tint};

use crate::movie::{Drawing, MovieArt, Player};
use crate::options::OnlineRoom;

/// Rooms on a page (`SubModeInfoArray`), and from one to the next.
pub const ROWS: usize = 6;
pub(crate) const STEP: f32 = 59.1;
/// Where the list is on the page: beside the title, for the rows are high.
pub(crate) const PLACE: [f32; 2] = [395.0, 62.0];
/// The list is this far from the movie's origin.
const WITHIN: [f32; 2] = [57.0, 136.0];
const MOVED: Matrix = [
    1.0,
    0.0,
    0.0,
    1.0,
    PLACE[0] - WITHIN[0],
    PLACE[1] - WITHIN[1],
];

const WINDOW: &str = "search";
const LIST: &str = "search.setting_nest";
/// The places for buttons, of which [`ROWS`] are used.
const BUTTONS: usize = 9;
/// The frames of the parts, from 0: `top_frame` 4 is that of six tall buttons,
/// `mode_frame` 2 what is on the button of a match, and 4 the title without the
/// buttons to other lists.
const TALL_BUTTONS: usize = 3;
const MATCH: usize = 1;
const TITLE: usize = 3;
/// The icons of a quest and a match.
const QUEST: usize = 0;
const VERSUS: usize = 1;
/// The movie's own window.
const WINDOW_SHAPE: u16 = 97;

/// What is on the button of a room.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomLine {
    pub host: String,
    /// Such as "1 vs 1", or the title of a quest.
    pub rules: String,
    pub is_quest: bool,
    /// Whom the host would like to meet.
    pub policy: String,
    /// A short note. The game has the battle time there.
    pub note: String,
    /// How many of how many are in it.
    pub members: String,
}

/// Leaves out the window, which the page draws.
pub(crate) fn without_window(movie: &mut Movie) {
    if let Some(Character::Shape(areas)) = movie.characters.get_mut(&WINDOW_SHAPE) {
        areas.clear();
    }
}

pub(crate) struct RoomPanel {
    player: Player,
    rooms: Vec<RoomLine>,
    selected: usize,
}

impl RoomPanel {
    pub fn new(art: Arc<MovieArt>) -> Self {
        let mut player = Player::new(art);
        player.play(WINDOW, "start");
        let mut panel = Self {
            player,
            rooms: Vec::new(),
            selected: 0,
        };
        panel.arrange();
        panel
    }

    pub fn change(&mut self, list: &OnlineRoom, selected: usize) {
        let OnlineRoom::List {
            title,
            conditions,
            rooms,
            ..
        } = list
        else {
            return;
        };
        self.player
            .write(&format!("{LIST}.lr_nest.sys_title"), title);
        self.player
            .write(&format!("{LIST}.lr_nest.sys_term"), conditions);
        self.rooms.clone_from(rooms);
        self.selected = selected;
        self.arrange();
    }

    /// Brings everything in line. Clips begin with their first frame whenever
    /// the one around them goes back.
    fn arrange(&mut self) {
        let player = &mut self.player;
        if player.is_done(WINDOW) {
            player.stop_on(WINDOW, "wait");
        }
        player.stop_at(LIST, TALL_BUTTONS);
        // Only marks where the bar goes, which the page draws.
        player.show(&format!("{LIST}.dummy_scroll"), false);
        player.stop_at(&format!("{LIST}.lr_nest"), TITLE);
        for i in 0..BUTTONS {
            let button = format!("{LIST}.btn{}", i + 1);
            let room = self.rooms.get(i).filter(|_| i < ROWS);
            player.show(&button, room.is_some());
            let Some(room) = room else {
                continue;
            };
            let plate = format!("{button}.plt_act");
            player.keep(&plate, if i == self.selected { "on" } else { "off" });
            for part in [
                "plt_set",
                "sys_plt_set",
                "icon",
                "cursor_on.cursor",
                "cursor_on.cursor_ef",
            ] {
                player.stop_at(&format!("{plate}.{part}"), MATCH);
            }
            let icon = if room.is_quest { QUEST } else { VERSUS };
            player.stop_at(&format!("{plate}.icon.icon"), icon);
            player.show(&format!("{plate}.icon._CMN_M_ante_root"), false);
            for (field, text) in [
                ("ID", &room.host),
                ("01", &room.rules),
                ("05", &room.policy),
                ("02", &room.note),
                ("03", &room.members),
            ] {
                player.write(&format!("{plate}.sys_plt_set.sys_{field}"), text);
            }
        }
    }

    /// One 60th of a second.
    pub fn step(&mut self) {
        self.player.step();
        self.arrange();
    }

    pub fn draw(&self, size: (u32, u32), to: &mut Drawing) {
        self.player.draw(MOVED, Tint::NONE, size, to);
    }
}

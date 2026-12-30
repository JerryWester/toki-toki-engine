//! What a quest ends with: its time, what earned points and the rank, with the
//! game's own movie (`Result` in the script of `result.iggy`).
//!
//! The game also counts experience and Zeni there. The engine has neither, so
//! those parts stay hidden.

use std::sync::Arc;

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::iggy::{Character, Command, Movie, Tint};
use toki_formats::iggytex::iggytex_textures;

use crate::menu::{Hint, with_straight_alpha};
use crate::menu_motion::Moment;
use crate::movie::{Drawing, MovieArt, Player, ShownPicture, UNMOVED};
use crate::options::description_text;

/// How many bonuses fit on the screen (`EvaluationListNum`).
const ROWS: usize = 10;
/// Ticks between two bonuses (`FrameNumEvaluation`).
const ROW_PAUSE: u32 = 15;
/// The clips with the ranks, from D to Z and one above.
const RANK_CLIPS: usize = 7;
/// Clips of the other kinds of results.
const OTHERS: [&str; 5] = ["battle", "koken", "koken_xvs", "bg_expert", "bg_xvs"];
/// Parts of the quest's result that it can do without, or that the engine has
/// nothing for.
const LEFT_OUT: [&str; 14] = [
    POINTS,
    "score1",
    "score2",
    "score3",
    "zeny1",
    "zeny2",
    "highscore",
    "soul_score",
    "soul_zeny",
    "timer",
    "kocount",
    "scroll",
    "dummy_scroll",
    "rankicon",
];

/// Two parts are called `hyoka`: the heading of the bonuses, and over it the
/// points of another mode, which get this name.
const POINTS: &str = "points";

/// Gives [`POINTS`] its name, and takes out the pictures that only wait beside
/// the stage, where wide screens would show them.
fn sort_out(movie: &mut Movie) {
    let is_nameless = |c: &Command| matches!(c, Command::Place(place) if place.name.is_none());
    for frame in &mut movie.root.frames {
        frame.commands.retain(|command| !is_nameless(command));
    }
    for character in movie.characters.values_mut() {
        let Character::Clip(clip) = character else {
            continue;
        };
        let commands = clip.frames.iter_mut().take(1).flat_map(|f| &mut f.commands);
        let parts = commands.filter_map(|command| match command {
            Command::Place(place) if place.name.as_deref() == Some("hyoka") => Some(place),
            _ => None,
        });
        for part in parts.skip(1) {
            part.name = Some(POINTS.to_owned());
        }
    }
}

/// The movie and its textures, and at the end the letters of the ranks.
#[derive(Clone)]
pub struct QuestResultArt {
    movie: Arc<MovieArt>,
    pub textures: Vec<RgbaImage>,
}

/// The letters are in another movie (the clip 231 of `cmn_menu_battle.iggy`):
/// in which of its textures, and in which quarter of that.
const LETTERS: [(usize, [usize; 2]); RANK_CLIPS] = [
    (12, [0, 1]),
    (12, [1, 0]),
    (11, [1, 1]),
    (11, [0, 1]),
    (11, [1, 0]),
    (11, [0, 0]),
    (12, [1, 1]),
];
/// The size of one, which is also how large the layout has it.
const LETTER: usize = 128;

fn letter(sheet: &RgbaImage, [column, row]: [usize; 2]) -> Option<RgbaImage> {
    let (pixels, width) = (sheet.mips.first()?, sheet.width as usize * 4);
    let mut letter = Vec::with_capacity(LETTER * LETTER * 4);
    for y in row * LETTER..(row + 1) * LETTER {
        let start = y * width + column * LETTER * 4;
        letter.extend(pixels.get(start..start + LETTER * 4)?);
    }
    Some(RgbaImage {
        width: LETTER as u32,
        height: LETTER as u32,
        mips: vec![letter],
    })
}

impl QuestResultArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 3] = [
        "data/ui/iggy/result.iggy",
        "data/ui/iggy/result_en.iggytex",
        "data/ui/iggy/CMN_MENU_BATTLE_en.iggytex",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(iggy: &[u8], iggytex: &[u8], common: &[u8]) -> Result<Self, String> {
        let mut movie = Movie::parse(iggy).map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        sort_out(&mut movie);
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[1]);
        let textures = iggytex_textures(iggytex).map_err(failed)?.into_iter();
        let textures = textures.map(|t| Ok(with_straight_alpha(decode_dds(t).map_err(failed)?)));
        let mut textures = textures.collect::<Result<Vec<_>, String>>()?;
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[2]);
        let sheets = iggytex_textures(common).map_err(failed)?;
        for (sheet, place) in LETTERS {
            let sheet = decode_dds(sheets.get(sheet).copied().unwrap_or_default());
            let letter = letter(&with_straight_alpha(sheet.map_err(failed)?), place);
            let small = || format!("{}: too small for the ranks", Self::PATHS[2]);
            textures.push(letter.ok_or_else(small)?);
        }
        Ok(Self {
            movie: Arc::new(MovieArt::new(movie, 0)),
            textures,
        })
    }
}

/// Something that earned points.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bonus {
    pub title: String,
    pub description: String,
}

/// What the screen shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QuestResultView {
    /// Seconds.
    pub time: f32,
    pub bonuses: Vec<Bonus>,
    /// From 0 for D to 5 for Z.
    pub rank: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Opening,
    /// The bonuses come one after the other. This many ticks since the last one
    /// was there.
    Adding(u32),
    Rank,
    /// The bonuses can be read.
    Reading,
    Closing,
    Closed,
}

/// The screen while it is open.
pub struct QuestResultScreen {
    player: Player,
    view: QuestResultView,
    phase: Phase,
    /// The bonuses that came so far.
    count: usize,
    selected: usize,
    /// The bonus in the first row.
    first: usize,
    /// Ticks since it opened, and since it began to close.
    ticks: u32,
    closing_ticks: u32,
    /// Not a whole tick yet.
    seconds: f32,
}

fn row_clip(row: usize) -> String {
    format!("quest.btn{}", row + 1)
}

impl QuestResultScreen {
    /// What the script does in `startPhaseQuestOpen`.
    pub fn new(art: &QuestResultArt, view: QuestResultView) -> Self {
        let mut player = Player::new(art.movie.clone());
        for clip in OTHERS {
            player.show(clip, false);
        }
        for clip in LEFT_OUT {
            player.show(&format!("quest.{clip}"), false);
        }
        player.play("quest", "start");
        player.play("quest.menuframe._CMN_M_B_frame", "start");
        let time = view.time.max(0.0) as usize;
        let (minutes, seconds) = (time / 60, time % 60);
        let digits = [
            ("nmb4", (minutes / 10).min(9)),
            ("nmb3", minutes % 10),
            ("nmb2", seconds / 10),
            ("nmb1", seconds % 10),
        ];
        for (clip, digit) in digits {
            player.stop_at(&format!("quest.cleartime.{clip}"), digit);
        }
        player.stop_at("quest.cleartime.header", 0);
        for row in 0..ROWS {
            let clip = row_clip(row);
            player.show(&clip, false);
            for part in ["sys_itemicon", "txt_get"] {
                player.show(&format!("{clip}.nest.{part}"), false);
            }
        }
        for rank in 1..=RANK_CLIPS {
            let clip = format!("quest.rankicon{rank}");
            player.stop_on(&clip, "start");
            player.show(&clip, false);
            let size = LETTER as f32;
            let letter = ShownPicture {
                texture: art.textures.len() - RANK_CLIPS + rank - 1,
                size: [size; 2],
                corner: [-size / 2.0; 2],
            };
            player.set_picture(&format!("{clip}.rankicon"), Some(letter));
        }
        Self {
            player,
            view,
            phase: Phase::Opening,
            count: 0,
            selected: 0,
            first: 0,
            ticks: 0,
            closing_ticks: 0,
            seconds: 0.0,
        }
    }

    /// Goes on by this much time.
    pub fn run(&mut self, seconds: f32) {
        // A long pause of the program should not skip it all.
        self.seconds += seconds.min(0.25);
        while self.seconds >= 1.0 / 60.0 {
            self.seconds -= 1.0 / 60.0;
            self.step();
        }
    }

    fn step(&mut self) {
        self.player.step();
        self.ticks += 1;
        self.closing_ticks += u32::from(self.phase == Phase::Closing);
        match self.phase {
            Phase::Opening if self.player.is_done("quest") => self.add_next(),
            Phase::Adding(ticks) => {
                let clip = row_clip(self.selected - self.first);
                if !self.player.is_done(&clip) {
                    return;
                }
                if ticks < ROW_PAUSE {
                    self.phase = Phase::Adding(ticks + 1);
                    return;
                }
                self.player.stop_on(&clip, "off");
                self.add_next();
            }
            Phase::Rank if self.rank_clip().is_none_or(|c| self.player.is_done(&c)) => {
                self.show_rank("wait");
                self.begin_reading();
            }
            Phase::Closing if self.player.is_done("quest") => self.phase = Phase::Closed,
            _ => {}
        }
    }

    fn add_next(&mut self) {
        if self.count == self.view.bonuses.len() {
            self.show_rank("start");
            self.phase = Phase::Rank;
            return;
        }
        self.selected = self.count;
        self.count += 1;
        self.fill_rows();
        let clip = row_clip(self.selected - self.first);
        self.player.play(&clip, "start");
        self.phase = Phase::Adding(0);
    }

    fn rank_clip(&self) -> Option<String> {
        let rank = self.view.rank?.min(RANK_CLIPS - 1);
        Some(format!("quest.rankicon{}", rank + 1))
    }

    fn show_rank(&mut self, label: &str) {
        if let Some(clip) = self.rank_clip() {
            self.player.play(&clip, label);
            self.player.show(&clip, true);
        }
    }

    fn begin_reading(&mut self) {
        self.phase = Phase::Reading;
        self.selected = 0;
        self.fill_rows();
        self.mark_selected();
    }

    /// Writes the bonuses in the rows, so that the selected one can be seen.
    fn fill_rows(&mut self) {
        self.first = (self.first)
            .max((self.selected + 1).saturating_sub(ROWS))
            .min(self.selected);
        for row in 0..ROWS {
            let clip = row_clip(row);
            let index = self.first + row;
            let bonus = (self.view.bonuses.get(index)).filter(|_| index < self.count);
            self.player.show(&clip, bonus.is_some());
            if let Some(bonus) = bonus {
                self.player
                    .write(&format!("{clip}.nest.sys_hyoka.sys"), &bonus.title);
            }
        }
    }

    fn mark_selected(&mut self) {
        for row in 0..ROWS {
            let is_selected = self.first + row == self.selected;
            let label = if is_selected { "on" } else { "off" };
            self.player.keep(&row_clip(row), label);
        }
    }

    /// Selects another bonus. Says whether it did.
    pub fn select(&mut self, by: i32) -> bool {
        let count = self.view.bonuses.len();
        if self.phase != Phase::Reading || count < 2 {
            return false;
        }
        self.selected = (self.selected as i32 + by).rem_euclid(count as i32) as usize;
        self.fill_rows();
        self.mark_selected();
        true
    }

    /// Shows all at once, or leaves when all is there. Says whether it did
    /// something.
    pub fn confirm(&mut self) -> bool {
        match self.phase {
            Phase::Opening | Phase::Adding(_) | Phase::Rank => {
                self.player.stop_on("quest", "wait");
                self.count = self.view.bonuses.len();
                self.show_rank("wait");
                self.begin_reading();
                true
            }
            Phase::Reading => {
                self.player.play("quest", "end");
                self.player.play("quest.menuframe._CMN_M_B_frame", "end");
                self.phase = Phase::Closing;
                true
            }
            Phase::Closing | Phase::Closed => false,
        }
    }

    pub fn is_closed(&self) -> bool {
        self.phase == Phase::Closed
    }

    pub(crate) fn hints(&self) -> &'static [Hint] {
        match self.phase {
            Phase::Reading => &[Hint::Next],
            _ => &[],
        }
    }

    /// Whether there is a line that says what the selected bonus is for.
    pub(crate) fn has_description(&self) -> bool {
        self.phase == Phase::Reading && !self.view.bonuses.is_empty()
    }

    /// Seconds since it opened, and how far the title is.
    pub(crate) fn title(&self) -> (f32, Moment) {
        let is_leaving = self.phase == Phase::Closing;
        let ticks = if is_leaving {
            self.closing_ticks
        } else {
            self.ticks
        };
        (
            self.ticks as f32 / 60.0,
            Moment::new(is_leaving, ticks as f32),
        )
    }

    pub(crate) fn draw(&self, size: (u32, u32)) -> Drawing {
        let mut drawing = Drawing::default();
        self.player.draw(UNMOVED, Tint::NONE, size, &mut drawing);
        if self.has_description()
            && let Some(bonus) = self.view.bonuses.get(self.selected)
        {
            drawing.text.push(description_text(&bonus.description));
        }
        drawing
    }
}

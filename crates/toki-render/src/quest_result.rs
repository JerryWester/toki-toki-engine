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
/// The size of one on the layout. The textures are larger.
const LETTER: f32 = 128.0;

fn letter(sheet: &RgbaImage, [column, row]: [usize; 2]) -> Option<RgbaImage> {
    let pixels = sheet.mips.first()?;
    let [width, height] = [sheet.width, sheet.height].map(|size| size as usize / 2);
    let mut letter = Vec::with_capacity(width * height * 4);
    for y in row * height..(row + 1) * height {
        let start = (y * sheet.width as usize + column * width) * 4;
        letter.extend(pixels.get(start..start + width * 4)?);
    }
    Some(RgbaImage {
        width: width as u32,
        height: height as u32,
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
            let letter = ShownPicture {
                texture: art.textures.len() - RANK_CLIPS + rank - 1,
                size: [LETTER; 2],
                corner: [-LETTER / 2.0; 2],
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

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use toki_formats::iggy::{Frame, Place, Timeline};

    use super::*;

    fn place(depth: u16, character: u16, name: &str) -> Command {
        Command::Place(Box::new(Place {
            depth,
            character: Some(character),
            matrix: None,
            tint: None,
            ratio: None,
            halo: None,
            cuts_to: None,
            name: Some(name.to_owned()),
            is_added: false,
        }))
    }

    /// A clip with these parts, each of two frames, and what is in it.
    fn clip(parts: &[&str], children: Vec<Command>) -> Timeline {
        let mut frames = Vec::new();
        for part in parts {
            frames.push(Frame {
                label: Some((*part).to_owned()),
                commands: Vec::new(),
            });
            frames.push(Frame {
                label: None,
                commands: Vec::new(),
            });
        }
        frames[0].commands = children;
        Timeline {
            middle: None,
            frames,
        }
    }

    fn screen(count: usize) -> QuestResultScreen {
        let rows = (0..ROWS).map(|row| place(row as u16, 2, &format!("btn{}", row + 1)));
        let ranks = (1..=RANK_CLIPS).map(|i| place(20 + i as u16, 3, &format!("rankicon{i}")));
        let quest = clip(
            &["init", "start", "wait", "end"],
            rows.chain(ranks).collect(),
        );
        let row = clip(&["init", "start", "wait", "off", "on"], vec![]);
        let rank = clip(&["init", "start", "wait"], vec![]);
        let movie = Movie {
            imports: HashMap::new(),
            exports: HashMap::new(),
            size: [1280, 720],
            characters: HashMap::from([
                (1, Character::Clip(quest)),
                (2, Character::Clip(row)),
                (3, Character::Clip(rank)),
            ]),
            root: clip(&["all"], vec![place(1, 1, "quest")]),
        };
        let picture = RgbaImage {
            width: 1,
            height: 1,
            mips: vec![vec![0; 4]],
        };
        let art = QuestResultArt {
            movie: Arc::new(MovieArt::new(movie, 0)),
            textures: vec![picture; RANK_CLIPS],
        };
        let bonuses = (0..count).map(|i| Bonus {
            title: format!("Bonus {i}"),
            description: String::new(),
        });
        let view = QuestResultView {
            time: 113.8,
            bonuses: bonuses.collect(),
            rank: Some(4),
        };
        QuestResultScreen::new(&art, view)
    }

    fn step_until(screen: &mut QuestResultScreen, phase: Phase) {
        for _ in 0..1000 {
            if screen.phase == phase {
                return;
            }
            screen.step();
        }
        panic!("it stays in {:?}", screen.phase);
    }

    #[test]
    fn the_bonuses_come_one_by_one_and_then_the_rank() {
        let mut screen = screen(3);
        step_until(&mut screen, Phase::Adding(0));
        assert_eq!(screen.count, 1);
        assert!(!screen.player.is_shown("quest.btn2"));
        assert!(!screen.select(1));
        step_until(&mut screen, Phase::Rank);
        assert_eq!(screen.count, 3);
        assert!(screen.player.is_shown("quest.rankicon5"));
        assert!(!screen.player.is_shown("quest.rankicon4"));
        step_until(&mut screen, Phase::Reading);
        assert_eq!(screen.player.part("quest.btn1"), Some("on"));
        assert_eq!(screen.player.part("quest.btn2"), Some("off"));
        assert!(screen.confirm());
        step_until(&mut screen, Phase::Closed);
        assert!(!screen.confirm());
    }

    #[test]
    fn a_press_shows_all_at_once() {
        let mut screen = screen(12);
        assert!(screen.confirm());
        assert_eq!((screen.phase, screen.count), (Phase::Reading, 12));
        assert!(screen.player.is_shown("quest.rankicon5"));
        // The list follows what is selected.
        assert!(screen.select(-1));
        assert_eq!((screen.selected, screen.first), (11, 2));
        assert_eq!(screen.player.part("quest.btn10"), Some("on"));
        assert!(screen.select(1));
        assert_eq!((screen.selected, screen.first), (0, 0));
    }

    #[test]
    fn a_failed_quest_can_end_without_anything() {
        let mut screen = screen(0);
        screen.view.rank = None;
        step_until(&mut screen, Phase::Reading);
        assert!(!screen.has_description() && !screen.select(1));
        assert!(screen.confirm());
    }
}

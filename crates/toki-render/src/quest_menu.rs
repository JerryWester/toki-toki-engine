//! The list of parallel quests with the window beside it, drawn with the
//! game's own movie (`Quest`, `QuestList` and `QuestDetail` in the script of
//! `QUEST.iggy`).
//!
//! On its second page the game shows the rewards. The engine has none, so what
//! happens in the quest is there instead.

use std::sync::Arc;

use toki_formats::iggy::{Character, Command, Movie, Tint};
use toki_formats::result::RANKS;

use crate::hud::{Side, to_screen};
use crate::movie::{Drawing, MovieArt, Player, ShownPicture, TEXT_GROWS, UNMOVED};
use crate::options::{Pushed, Target};
use crate::quest_hud::wrap;
use crate::select::Face;

/// Rows of the list. There are no more quests yet, so it cannot be scrolled.
pub const ROWS: usize = 10;
pub const PAGES: usize = 2;
/// Pictures of enemies in the window.
const ENEMIES: usize = 6;
/// The most stars.
const STARS: usize = 7;
/// Lines for what happens.
const STEPS: usize = 10;

const LIST: &str = "chapter";
const DETAIL: &str = "detail_right";
const NEST: &str = "detail_right.nest";
/// Clips for other lists and other windows.
const OTHERS: [&str; 7] = [
    "bg_fade",
    "chapter_friendship",
    "detail_allstar",
    "detail_friendship",
    "detail_extra",
    "detail_center",
    "info",
];

/// A row's left and right end, the middle of the first, and from one to the
/// next.
const ROW_ENDS: [f32; 2] = [146.0, 586.0];
const ROW_FIRST: f32 = 187.0;
const ROW_STEP: f32 = 46.0;
/// The arrows beside the number of the page.
const ARROWS: [[f32; 2]; 2] = [[864.5, 107.5], [961.5, 107.5]];
const ARROW_REACH: f32 = 18.0;

/// The size of a stage's picture and an enemy's on the layout. Their places are
/// of the middle.
const STAGE_PICTURE: [f32; 2] = [512.0, 128.0];
const ENEMY_PICTURE: [f32; 2] = [256.0, 128.0];

/// The field of the plot, and its letters.
const PLOT_WIDTH: f32 = 466.0;
const PLOT_LETTERS: f32 = 18.0;

/// A quest in the list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QuestCard {
    /// Of its files.
    pub name: String,
    /// As the game counts them.
    pub number: u16,
    pub title: String,
    /// The code of the stage.
    pub stage: String,
    /// From 1.
    pub stars: usize,
    /// Seconds.
    pub time_limit: u16,
    pub win: String,
    /// What the ultimate finish needs.
    pub win_more: Vec<String>,
    pub lose: Vec<String>,
    pub enemies: Vec<Face>,
    pub plot: String,
    /// What happens in it. Some lines have a number.
    pub steps: Vec<(Option<usize>, String)>,
}

/// The page with the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestPage {
    pub cards: Arc<Vec<QuestCard>>,
    /// The best rank in each, from 0 for D. `None` for those that were never
    /// won.
    pub ranks: Vec<Option<usize>>,
    pub selected: usize,
    /// Of the window, from 0.
    pub page: usize,
    pub pushed: Option<Pushed>,
}

impl QuestPage {
    /// What is at this place of a screen of `size` pixels.
    pub(crate) fn target_at(&self, at: [f32; 2], size: (u32, u32)) -> Option<Target> {
        let is_in = |[left, top, right, bottom]: [f32; 4]| {
            let from = to_screen([left, top], Side::Center, size);
            let to = to_screen([right, bottom], Side::Center, size);
            (from[0]..to[0]).contains(&at[0]) && (from[1]..to[1]).contains(&at[1])
        };
        let reach = ARROW_REACH;
        let hit = |[x, y]: [f32; 2]| is_in([x - reach, y - reach, x + reach, y + reach]);
        if hit(ARROWS[0]) {
            return Some(Target::Before(self.selected));
        }
        if hit(ARROWS[1]) {
            return Some(Target::After(self.selected));
        }
        let half = ROW_STEP / 2.0;
        let [left, right] = ROW_ENDS;
        let mut rows = 0..self.cards.len().min(ROWS);
        rows.find(|&row| {
            let y = row_middle(row);
            is_in([left, y - half, right, y + half])
        })
        .map(Target::Row)
    }

    /// Where the cursor goes when the page opens.
    pub(crate) fn cursor_place(&self, size: (u32, u32)) -> [f32; 2] {
        let place = [ROW_ENDS[1] - ROW_STEP, row_middle(self.selected)];
        to_screen(place, Side::Center, size)
    }
}

fn row_middle(row: usize) -> f32 {
    ROW_FIRST + row as f32 * ROW_STEP
}

/// The textures of the pictures in the window.
pub(crate) struct Pictures<'a> {
    pub stage: &'a dyn Fn(&str) -> Option<usize>,
    pub face: &'a dyn Fn(&Face) -> Option<usize>,
}

/// On the light plate of the selected row.
const SELECTED_TEXT: [f32; 3] = [0.0; 3];

/// What leads to the part of a clip that repeats.
const BEGIN: &str = "begin";

/// Removes what has no name: samples of pictures beside the stage. Some clips
/// light up before the part that repeats, which gets the name that the player
/// repeats.
pub(crate) fn sort_out(movie: &mut Movie) {
    for character in movie.characters.values_mut() {
        let Character::Clip(clip) = character else {
            continue;
        };
        let mut labels: Vec<_> = clip.frames.iter_mut().map(|f| &mut f.label).collect();
        let find = |labels: &[&mut Option<String>], names: &[&str]| {
            let is_one = |label: &str| names.contains(&label);
            labels.iter().position(|l| l.as_deref().is_some_and(is_one))
        };
        if let Some(first) = find(&labels, &["on"])
            && let Some(repeated) = find(&labels, &["on_loop", "on_wait"])
        {
            *labels[first] = Some(BEGIN.to_owned());
            *labels[repeated] = Some("on".to_owned());
        }
    }

    for frame in &mut movie.root.frames {
        let is_named = |c: &Command| !matches!(c, Command::Place(p) if p.name.is_none());
        frame.commands.retain(is_named);
    }
}

pub(crate) struct QuestMenu {
    player: Player,
    shown: Option<QuestPage>,
}

impl QuestMenu {
    pub fn new(art: Arc<MovieArt>) -> Self {
        let mut player = Player::new(art);
        for clip in OTHERS {
            player.show(clip, false);
        }
        // The other window is for quests of another kind.
        player.stop_at(&format!("{NEST}.win"), 0);
        let list = format!("{LIST}.contents");
        for part in ["dummy_scroll", "_CMN_M_B_scroll"] {
            player.show(&format!("{list}.{part}"), false);
        }
        for row in 0..ROWS {
            let button = format!("{list}.btn_{row}");
            // For the friendship quests and the bonuses of a day.
            for part in ["sys_btn2", "_CMN_Q_bonusicon_root", "txt_clear1"] {
                player.show(&format!("{button}.{part}"), false);
            }
            player.show(&format!("{button}.txt_clear2"), false);
            // The plates with a field for the number.
            for part in ["sys_btn1", "btn_on_ef", "btn_on", "btn_off"] {
                player.stop_at(&format!("{button}.{part}"), 0);
            }
        }
        let first = format!("{NEST}.details");
        for part in [
            "gauge",
            "sys_unknown",
            "sys_juko",
            "sys_head_juko",
            "_CMN_Q_DLC_ASSIST_root",
        ] {
            player.show(&format!("{first}.{part}"), false);
        }
        for count in 2..=4 {
            player.show(&format!("{first}.icn_stg.icn_stg_{count}"), false);
        }
        // The normal difficulty.
        let difficulty = format!("{first}._CMN_Q_DIF_ASSIST_root._CMN_Q_DIF_ASSIST");
        player.stop_on(&difficulty, "wait");
        player.stop_at(&format!("{difficulty}.dif_assist"), 0);
        for (field, text) in [
            ("details.sys_05.sys", "Win Conditions"),
            ("details.sys_06.sys", "Lose Conditions"),
            ("details.sys_07.sys", "Difficulty"),
            ("details.sys_09.sys", "Time Limit"),
            ("details.sys_12.sys", "Enemies"),
            ("details2.sys_01.sys", "What Happens"),
            ("details2.sys_02.sys", "Best Rank"),
            ("details2.sys_04.sys", "Plot"),
        ] {
            player.write(&format!("{NEST}.{field}"), text);
            player.outline(&format!("{NEST}.{field}"));
        }
        for field in ["sys_no.sys_no", "details.sys_10", "details2.sys_03"] {
            player.outline(&format!("{NEST}.{field}"));
        }
        player.play(LIST, "start");
        player.play(DETAIL, "start");
        Self {
            player,
            shown: None,
        }
    }

    /// `width` says how wide a line of a size is.
    pub fn change(
        &mut self,
        page: &QuestPage,
        pictures: &Pictures,
        width: impl Fn(&str, f32) -> f32,
    ) {
        if self.shown.as_ref() == Some(page) {
            return;
        }
        let last = self.shown.replace(page.clone());
        let player = &mut self.player;
        for row in 0..ROWS {
            let button = format!("{LIST}.contents.btn_{row}");
            let new = format!("{LIST}.contents.new_{row}");
            let card = page.cards.get(row);
            player.show(&button, card.is_some());
            let rank = page.ranks.get(row).copied().flatten();
            let is_new = card.is_some() && rank.is_none();
            player.show(&new, is_new);
            let Some(card) = card else {
                continue;
            };
            if is_new && last.as_ref().is_none_or(|l| l.ranks != page.ranks) {
                player.play(&format!("{new}._CMN_M_B_new"), BEGIN);
            }
            let number = format!("{:02}", card.number);
            player.write(&format!("{button}.sys_nmb.sys"), &number);
            player.write(&format!("{button}.sys_btn1.sys"), &card.title);
            show_rank(player, &button, rank);
            let is_selected = row == page.selected;
            for text in ["sys_nmb.sys", "sys_btn1.sys"] {
                let color = is_selected.then_some(SELECTED_TEXT);
                player.color(&format!("{button}.{text}"), color);
            }
            if last.as_ref().map(|l| l.selected == row) != Some(is_selected) {
                player.play(&button, if is_selected { BEGIN } else { "off" });
            }
        }
        if let Some(pushed) = page.pushed
            && last.as_ref().and_then(|l| l.pushed) != page.pushed
        {
            let arrow = if pushed.is_after { "spn_r" } else { "spn_l" };
            let spin = format!("{NEST}._CMN_M_B_spinbox_root._CMN_M_B_spinbox");
            player.play(&format!("{spin}.{arrow}"), "push");
        }
        if let Some(card) = page.cards.get(page.selected) {
            show_card(player, card, pictures, width);
        }
        let rank = page.ranks.get(page.selected).copied().flatten();
        show_rank(player, &format!("{NEST}.details2"), rank);
        let rank = rank.map_or("---", |rank| RANKS[rank]);
        player.write(&format!("{NEST}.details2.sys_03"), rank);
        let spin = format!("{NEST}._CMN_M_B_spinbox_root._CMN_M_B_spinbox.sys");
        player.write(&spin, &format!("{}/{PAGES}", page.page + 1));
        player.show(&format!("{NEST}.details"), page.page == 0);
        player.show(&format!("{NEST}.details2"), page.page == 1);
    }

    /// One 60th of a second.
    pub fn step(&mut self) {
        let player = &mut self.player;
        player.step();
        for clip in [LIST, DETAIL] {
            if player.part(clip) == Some("start") && player.is_done(clip) {
                player.play(clip, "wait");
            }
        }
        for row in 0..ROWS {
            let button = format!("{LIST}.contents.btn_{row}");
            let new = format!("{LIST}.contents.new_{row}._CMN_M_B_new");
            for clip in [button, new] {
                if player.part(&clip) == Some(BEGIN) && player.is_done(&clip) {
                    player.play(&clip, "on");
                }
            }
        }
    }

    pub fn draw(&self, size: (u32, u32), to: &mut Drawing) {
        self.player.draw(UNMOVED, Tint::NONE, size, to);
    }
}

/// The ranks from D to Z come after the question mark.
fn show_rank(player: &mut Player, clip: &str, rank: Option<usize>) {
    let icon = format!("{clip}._CMN_M_B_rank_root._CMN_M_B_rank");
    player.stop_at(&icon, rank.map_or(0, |rank| rank + 1));
}

/// What `SetTitle`, `SetPage1` and `SetPage2` of the script do.
fn show_card(
    player: &mut Player,
    card: &QuestCard,
    pictures: &Pictures,
    width: impl Fn(&str, f32) -> f32,
) {
    let mut write = |field: &str, text: &str| player.write(&format!("{NEST}.{field}"), text);
    write("sys_no.sys_no", &format!("No.{:02}", card.number));
    write("sys_title.sys_title", &card.title);
    let (minutes, seconds) = (card.time_limit / 60, card.time_limit % 60);
    write("details.sys_10", &format!("{minutes}'{seconds:02}"));
    // The last two are blue.
    write("details.sys_success_1", &card.win);
    let line = |lines: &[String], i: usize| lines.get(i).cloned().unwrap_or_default();
    for i in 0..2 {
        let field = format!("details.sys_success_{}", i + 2);
        write(&field, &line(&card.win_more, i));
    }
    for i in 0..3 {
        let field = format!("details.sys_failure_{}", i + 1);
        write(&field, &line(&card.lose, i));
    }
    let letters = PLOT_LETTERS * TEXT_GROWS;
    let plot = wrap(&card.plot, PLOT_WIDTH, |line| width(line, letters));
    write("details2.sys_05", &plot.join("\n"));
    for i in 0..STEPS {
        let (number, line) = card.steps.get(i).cloned().unwrap_or_default();
        let row = format!("details2.sys_txt_get_01.sys_get_{}", i + 1);
        let number = number.map(|n| format!("{n}."));
        write(&format!("{row}.sys_itemicon"), &number.unwrap_or_default());
        write(&format!("{row}.sys_itemname"), &line);
    }
    // The game's first line is the money, which begins further to the left.
    let first = format!("{NEST}.details2.sys_txt_get_01.sys_get_1");
    if let Some([_, y]) = player.own_place(&first) {
        player.put(&first, [0.0, y]);
    }

    for star in 0..STARS {
        let label = if star < card.stars { "on" } else { "off" };
        player.stop_on(&format!("{NEST}.details.icn0{}", star + 1), label);
    }
    let around = |texture, size: [f32; 2]| ShownPicture {
        texture,
        size,
        corner: size.map(|v| -v / 2.0),
    };
    let stage = (pictures.stage)(&card.stage).map(|texture| around(texture, STAGE_PICTURE));
    let place = format!("{NEST}.details.icn_stg.icn_stg_1.icn_stg_1.stage_img");
    player.show(&place, stage.is_some());
    player.set_picture(&place, stage);
    for i in 0..ENEMIES {
        let circle = format!("{NEST}.details.icn_EN.ion_cha_{}", i + 1);
        let enemy = card.enemies.get(i).and_then(pictures.face);
        player.show(&circle, enemy.is_some());
        let picture = enemy.map(|texture| around(texture, ENEMY_PICTURE));
        player.set_picture(&format!("{circle}.chara.chara_img"), picture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (1280, 720);

    fn page() -> QuestPage {
        QuestPage {
            cards: Arc::new(vec![QuestCard::default(); 2]),
            ranks: vec![None; 2],
            selected: 1,
            page: 0,
            pushed: None,
        }
    }

    #[test]
    fn the_mouse_finds_rows_and_arrows() {
        let page = page();
        assert_eq!(page.target_at([300.0, 190.0], SIZE), Some(Target::Row(0)));
        assert_eq!(page.target_at([300.0, 230.0], SIZE), Some(Target::Row(1)));
        assert_eq!(page.target_at([300.0, 280.0], SIZE), None);
        assert_eq!(page.target_at(ARROWS[0], SIZE), Some(Target::Before(1)));
        assert_eq!(page.target_at(ARROWS[1], SIZE), Some(Target::After(1)));
        let cursor = page.cursor_place((1920, 1080));
        assert_eq!(page.target_at(cursor, (1920, 1080)), Some(Target::Row(1)));
    }
}

//! The character and the stage select screen, drawn with the game's movies
//! (`CHARASELE.iggy`, `STAGESELE.iggy`) over its moving background.
//!
//! What the movies' scripts do with them is taken from those scripts. The app
//! says what is chosen; the pictures follow, as in the game, once the motion
//! of the last change is over.

use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Blend, Ems, Pose, Sprite, sort_sprites};
use toki_formats::iggy::{Area, Character, Command, Fill, Gradient, Movie, Picture, Place, Tint};
use toki_formats::iggytex::iggytex_textures;

use crate::hud::{Side, to_screen};
use crate::menu::{Hint, with_straight_alpha};
use crate::movie::{Drawing, MovieArt, Player, ShownPicture, UNMOVED, moved};
use crate::options::{Emblem, OnlineRoom, Options};
use crate::quest_menu::{self, Pictures, QuestMenu, QuestPage};
use crate::room_list::{self, RoomPanel};
use crate::sprite::SpritePass;
use crate::stat_chart::{ChartValues, StatChart};
use crate::team_panel::TeamPanel;
use crate::title;

pub const ROWS: usize = 3;
/// The boxes of who has chosen: this many for each of the game's two sides.
const MOST_IN_TEAM: usize = 3;
pub const READY_BOXES: usize = 2 * MOST_IN_TEAM;
/// Columns in the middle of each screen. One more on each side peeks out.
pub const CHARACTER_COLUMNS: usize = 7;
pub const STAGE_COLUMNS: usize = 9;
/// Costumes that fit beside each other.
pub const COSTUMES: usize = 20;

const FRAMES_PER_SECOND: f32 = 60.0;
/// Frames that are played at most after a hold-up.
const MOST_FRAMES: u32 = 30;
/// The size a character's picture has in its movie, and a stage's.
const FACE_SIZE: [f32; 2] = [256.0, 128.0];
const STAGE_PICTURE_SIZE: [f32; 2] = [1024.0, 256.0];
/// The panels of the character screen have come by now, and leave after it.
const PANEL_STAYS: f32 = 100.0;
/// The darkness beside a stage's picture, in the movie. Its gradients cannot
/// be read right yet, so this is how dark it is in a recording of the game: by
/// the place across the shape.
const STAGE_SHADE: u16 = 57;
const STAGE_SHADE_COLOR: [f32; 3] = [20.0 / 255.0, 21.0 / 255.0, 48.0 / 255.0];
const STAGE_SHADES: [(f32, f32); 20] = [
    (45.0, 0.0),
    (75.0, 0.2),
    (99.0, 0.5),
    (123.0, 0.75),
    (180.0, 0.9),
    (260.0, 1.0),
    (299.0, 0.97),
    (319.0, 0.87),
    (389.0, 0.5),
    (439.0, 0.25),
    (489.0, 0.0),
    (1039.0, 0.0),
    (1059.0, 0.18),
    (1099.0, 0.52),
    (1139.0, 0.86),
    (1149.0, 0.94),
    (1172.0, 1.0),
    (1193.0, 0.95),
    (1243.0, 0.52),
    (1304.0, 0.0),
];
const TITLE: &str = "menutitle01";
/// The pictures of titles in the title's movie have these textures, each with
/// titles of [`title::SIZE`] in columns and rows. They are drawn anew
/// ([`crate::title`]).
const TITLE_TEXTURES: RangeInclusive<usize> = 9..=13;
/// The texture, column and row of the titles shown here.
const TITLES: [([usize; 3], &str); 3] = [
    ([10, 0, 0], title::SELECT_CHARACTER),
    ([10, 1, 14], title::SELECT_STAGE),
    ([9, 0, 1], title::OPTIONS),
];
/// The frames of the title's movie with "Select Character", "Select Stage" and
/// "Options".
const TITLE_FRAMES: [usize; 3] = [62, 71, 16];
const TITLE_BASE: &str = "menutitle01.menutitle_base";
/// The line under the title.
const SUBTITLE: &str = "menutitle01.subtitle";
const SUBTITLE_TEXT: &str = "menutitle01.subtitle.sys_subtitle.sys";
/// Half the size of a small picture that the mouse can hit.
const TILE_REACH: [f32; 2] = [38.0, 30.0];
const STAGE_REACH: [f32; 2] = [42.0, 28.0];
const ARROW_REACH: [f32; 2] = [24.0, 24.0];

/// The pictures and movies of both screens.
pub struct SelectArt {
    images: Vec<RgbaImage>,
    title: Arc<MovieArt>,
    characters: Arc<MovieArt>,
    stages: Arc<MovieArt>,
    chart: Arc<MovieArt>,
    room: Arc<MovieArt>,
    quests: Arc<MovieArt>,
    rooms: Arc<MovieArt>,
    background: Layout,
    panel: Layout,
    /// By the names of the files, without their endings.
    faces: HashMap<String, usize>,
    stage_pictures: HashMap<String, usize>,
}

/// A layout and its textures.
struct Layout {
    ems: Ems,
    first_texture: usize,
    sizes: Vec<[u32; 2]>,
}

impl Layout {
    fn parse(ems: &[u8], emb: &[u8], images: &mut Vec<RgbaImage>) -> Result<Self, String> {
        let first_texture = images.len();
        for (_, image) in pictures(emb)? {
            images.push(image);
        }
        let sizes = images[first_texture..].iter().map(|i| [i.width, i.height]);
        Ok(Self {
            ems: Ems::parse(ems).map_err(|e| e.to_string())?,
            sizes: sizes.collect(),
            first_texture,
        })
    }

    fn sprites(&self, nodes: &[&str], pose: &Pose, size: (u32, u32), to: &mut Vec<Sprite>) {
        let mut sprites = Vec::new();
        for node in nodes.iter().filter_map(|name| self.ems.find(name)) {
            self.ems.draw(node, pose, &self.sizes, &mut sprites);
        }
        sort_sprites(&mut sprites);
        // Wider screens see more of the middle, never an edge.
        let grown = (size.0 as f32 / size.1 as f32 * 9.0 / 16.0).max(1.0);
        for sprite in &mut sprites {
            sprite.texture = sprite.texture.map(|t| t + self.first_texture);
            for corner in &mut sprite.corners {
                corner[0] = 640.0 + (corner[0] - 640.0) * grown;
                *corner = to_screen(*corner, Side::Center, size);
            }
        }
        to.append(&mut sprites);
    }
}

fn pictures(emb: &[u8]) -> Result<Vec<(String, RgbaImage)>, String> {
    let emb = Emb::parse(emb).map_err(|e| e.to_string())?;
    let picture = |entry: &toki_formats::emb::EmbEntry| {
        let name = entry.name.as_deref().unwrap_or_default();
        let name = name.strip_suffix(".dds").unwrap_or(name).to_owned();
        let mut image = decode_dds(&entry.data).map_err(|e| format!("{name}: {e}"))?;
        image.mips.truncate(1);
        Ok((name, image))
    };
    emb.entries.iter().map(picture).collect()
}

impl SelectArt {
    /// The files in `data1.cpk`: movies with their textures, layouts with
    /// theirs, and the pictures of characters and stages.
    pub const PATHS: [&'static str; 24] = [
        "data/ui/iggy/CMNTITLE.iggy",
        "data/ui/iggy/CMNTITLE_en.iggytex",
        "data/ui/iggy/CHARASELE.iggy",
        "data/ui/iggy/CHARASELE_en.iggytex",
        "data/ui/iggy/STAGESELE.iggy",
        "data/ui/iggy/STAGESELE.iggytex",
        "data/ui/iggy/CMN_CHART.iggy",
        "data/ui/iggy/CMN_CHART_en.iggytex",
        "data/ui/iggy/ROOM.iggy",
        "data/ui/iggy/ROOM_en.iggytex",
        "data/ui/iggy/SEARCH_LIST.iggy",
        "data/ui/iggy/SEARCH_LIST.iggytex",
        "data/ui/sprite/CMNBG.ems",
        "data/ui/sprite/CMNBG.emb",
        "data/ui/sprite/CHARASELE_BG.ems",
        "data/ui/sprite/CHARASELE_BG.emb",
        "data/ui/texture/CHARA01.emb",
        "data/ui/texture/STAGE01.emb",
        "data/ui/iggy/QUEST.iggy",
        "data/ui/iggy/QUEST_en.iggytex",
        "data/ui/iggy/CMN_QUEST.iggy",
        "data/ui/iggy/CMN_QUEST_en.iggytex",
        "data/ui/iggy/CMN_MENU_BATTLE.iggy",
        "data/ui/iggy/CMN_MENU_BATTLE_en.iggytex",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(files: [&[u8]; 24]) -> Result<Self, String> {
        let mut images = Vec::new();
        let failed = |i: usize| move |e: String| format!("{}: {e}", Self::PATHS[i]);
        let mut movie = |i: usize| {
            let read = |images: &mut Vec<RgbaImage>| {
                let mut movie = Movie::parse(files[i]).map_err(|e| e.to_string())?;
                match Self::PATHS[i] {
                    "data/ui/iggy/STAGESELE.iggy" => shade_stages(&mut movie),
                    "data/ui/iggy/CHARASELE.iggy" => {
                        name_second_plus(&mut movie);
                        add_ready_boxes(&mut movie);
                    }
                    "data/ui/iggy/SEARCH_LIST.iggy" => room_list::without_window(&mut movie),
                    _ => {}
                }
                let first = images.len();
                let is_title = Self::PATHS[i] == "data/ui/iggy/CMNTITLE.iggy";
                let textures = iggytex_textures(files[i + 1]).map_err(|e| e.to_string())?;
                for (number, texture) in textures.into_iter().enumerate() {
                    images.push(match is_title && TITLE_TEXTURES.contains(&number) {
                        true => RgbaImage {
                            width: 1,
                            height: 1,
                            mips: vec![vec![0; 4]],
                        },
                        false => {
                            let image = decode_dds(texture).map_err(|e| e.to_string())?;
                            with_straight_alpha(image)
                        }
                    });
                }
                if is_title {
                    draw_titles(&mut movie, images.len() - first)?;
                    images.extend(TITLES.map(|(_, text)| title::picture(text)));
                }
                Ok(Arc::new(MovieArt::new(movie, first)))
            };
            read(&mut images).map_err(failed(i))
        };
        let [title, characters, stages, chart] = [movie(0)?, movie(2)?, movie(4)?, movie(6)?];
        let (room, rooms) = (movie(8)?, movie(10)?);
        let quests = quest_movie(&files, &mut images)?;
        let mut layout =
            |i: usize| Layout::parse(files[i], files[i + 1], &mut images).map_err(failed(i));
        let (background, panel) = (layout(12)?, layout(14)?);
        let mut named = |i: usize| {
            let mut numbers = HashMap::new();
            for (name, image) in pictures(files[i]).map_err(failed(i))? {
                numbers.insert(name, images.len());
                images.push(image);
            }
            Ok::<_, String>(numbers)
        };
        let (mut faces, stage_pictures) = (named(16)?, named(17)?);
        let size = (faces.get("GOK_000")).map(|&i| [images[i].width, images[i].height]);
        for (name, emblem) in [(TO_CUSTOM, Emblem::KanjiMartial), (TO_CAST, Emblem::Versus)] {
            // The textures of the titles were read first.
            let [texture, column, row] = emblem.cell();
            let cell = [column, row].map(|i| i as u32);
            faces.insert(name.to_owned(), images.len());
            let picture = emblem_face(&images[texture], cell, size);
            images.push(picture);
        }
        Ok(Self {
            images,
            title,
            characters,
            stages,
            chart,
            room,
            quests,
            rooms,
            background,
            panel,
            faces,
            stage_pictures,
        })
    }

    /// The small picture of a character in a costume. Some costumes only have
    /// one of a transformation, others none of their own, and the created
    /// characters one for each race.
    fn face(&self, code: &str, costume: u32) -> Option<usize> {
        // Trunks's own pictures are of the clothes of Capsule Corporation, the
        // jacket of the Time Patrol, and GT. The numbers do not say which is
        // for which costume; this is from looking at them and the recording.
        let costume = match (code, costume) {
            ("TRX", 5 | 6) => 2,
            ("TRX", 7) => 4,
            _ => costume,
        };
        let own = format!("{code}_{costume:03}");
        let find = |start: &str| {
            let names = self.faces.keys().filter(|name| name.starts_with(start));
            names.min().map(|name| self.faces[name])
        };
        (self.faces.get(&own).copied())
            .or_else(|| find(&own))
            .or_else(|| find(&format!("{code}_")))
            .or_else(|| self.faces.get(code).copied())
    }
}

/// The movie of the quests, with the clips that it shows from two others.
fn quest_movie(files: &[&[u8]], images: &mut Vec<RgbaImage>) -> Result<Arc<MovieArt>, String> {
    let first = images.len();
    let mut read = |i: usize| {
        let failed = |e: String| format!("{}: {e}", SelectArt::PATHS[i]);
        let movie = Movie::parse(files[i]).map_err(|e| failed(e.to_string()))?;
        let first_texture = images.len() - first;
        for texture in iggytex_textures(files[i + 1]).map_err(|e| failed(e.to_string()))? {
            let image = decode_dds(texture).map_err(|e| failed(e.to_string()))?;
            images.push(with_straight_alpha(image));
        }
        Ok::<_, String>((movie, first_texture))
    };
    let (mut movie, _) = read(18)?;
    for i in [20, 22] {
        let (other, first_texture) = read(i)?;
        movie.lend(&other, first_texture);
    }
    quest_menu::sort_out(&mut movie);
    Ok(Arc::new(MovieArt::new(movie, first)))
}

/// An emblem of the titles in the shape of a character's small picture.
fn emblem_face(texture: &RgbaImage, cell: [u32; 2], size: Option<[u32; 2]>) -> RgbaImage {
    /// The emblems are in squares of this size.
    const CELL: u32 = 192;
    const BEHIND: [f32; 3] = [38.0, 66.0, 122.0];
    let [width, height] = size.unwrap_or([128, 128]);
    let side = width.min(height) as f32 * 0.86;
    let mut pixels = Vec::new();
    for (y, x) in (0..height).flat_map(|y| (0..width).map(move |x| (y, x))) {
        let from_middle = [
            x as f32 + 0.5 - width as f32 / 2.0,
            y as f32 + 0.5 - height as f32 / 2.0,
        ];
        let place = from_middle.map(|d| (d / side + 0.5) * CELL as f32);
        // The mean of the pixels that fall on this one.
        let step = CELL as f32 / side;
        let mut sum = [0.0; 4];
        for (i, j) in (0..4).flat_map(|i| (0..4).map(move |j| (i, j))) {
            let at = |v: f32, i: i32| v + (i as f32 - 1.5) / 4.0 * step;
            let [u, v] = [at(place[0], i), at(place[1], j)];
            let inside = |v: f32| (0.0..CELL as f32).contains(&v);
            if inside(u) && inside(v) {
                let [u, v] = [u as u32 + cell[0] * CELL, v as u32 + cell[1] * CELL];
                let at = 4 * (v * texture.width + u) as usize;
                if let Some(pixel) = texture.mips[0].get(at..at + 4) {
                    let alpha = f32::from(pixel[3]) / 255.0;
                    for (sum, value) in sum.iter_mut().zip(&pixel[..3]) {
                        *sum += f32::from(*value) * alpha / 16.0;
                    }
                    sum[3] += alpha / 16.0;
                }
            }
        }
        let alpha = sum[3];
        pixels.extend((0..3).map(|i| (sum[i] + BEHIND[i] * (1.0 - alpha)).round() as u8));
        pixels.push(255);
    }
    RgbaImage {
        width,
        height,
        mips: vec![pixels],
    }
}

/// Shows the pictures from texture `first` on instead of those of the
/// [`TITLES`].
fn draw_titles(movie: &mut Movie, first: usize) -> Result<(), String> {
    for (i, ([texture, column, row], text)) in TITLES.iter().enumerate() {
        let [width, height] = title::SIZE;
        let place = [column * width as usize, row * height as usize].map(|v| -(v as f32));
        let mut characters = movie.characters.iter();
        let old = characters.find_map(|(&number, c)| match c {
            Character::Picture(picture) if picture.texture == *texture => Some(number),
            _ => None,
        });
        let new = movie.characters.keys().max().map_or(0, |last| last + 1);
        let shapes = movie.characters.values_mut().filter_map(|c| match c {
            Character::Shape(areas) => Some(areas),
            _ => None,
        });
        let mut is_found = false;
        for area in shapes.flatten() {
            if let Fill::Picture {
                picture, matrix, ..
            } = &mut area.fill
                && Some(*picture) == old
                && (matrix[4] - place[0]).abs() < 1.0
                && (matrix[5] - place[1]).abs() < 1.0
            {
                *picture = new;
                (matrix[4], matrix[5]) = (0.0, 0.0);
                is_found = true;
            }
        }
        if !is_found {
            return Err(format!("no title {text}"));
        }
        let picture = Picture {
            texture: first + i,
            size: title::SIZE.map(|v| v as u32),
        };
        movie.characters.insert(new, Character::Picture(picture));
    }
    Ok(())
}

fn name_second_plus(movie: &mut Movie) {
    let Some(Character::Clip(row)) = movie.characters.get_mut(&SKILL_ROW) else {
        return;
    };
    let commands = row.frames.iter_mut().flat_map(|f| &mut f.commands);
    let signs = commands.filter_map(|command| match command {
        Command::Place(place) if place.name.as_deref() == Some("sys_01") => Some(place),
        _ => None,
    });
    for sign in signs.skip(1) {
        sign.name = Some(SECOND_PLUS.to_owned());
    }
}

fn shade_stages(movie: &mut Movie) {
    let Some(Character::Shape(areas)) = movie.characters.get_mut(&STAGE_SHADE) else {
        return;
    };
    let points = || areas.iter().flat_map(|a| a.outlines.iter().flatten());
    let top = points().map(|p| p[1]).fold(f32::MAX, f32::min);
    let bottom = points().map(|p| p[1]).fold(f32::MIN, f32::max);
    let width = STAGE_SHADES[STAGE_SHADES.len() - 1].0;
    let half = width / 2.0;
    let [red, green, blue] = STAGE_SHADE_COLOR;
    let stops = STAGE_SHADES.map(|(x, dark)| (x / width, [red, green, blue, dark]));
    *areas = vec![Area {
        outlines: vec![vec![
            [0.0, top],
            [width, top],
            [width, bottom],
            [0.0, bottom],
        ]],
        fill: Fill::Gradient(Gradient {
            is_round: false,
            matrix: [half, 0.0, 0.0, half, half, 0.0],
            stops: stops.into(),
        }),
    }];
}

/// A character in a costume. A created character has the picture of its race.
pub type Face = (String, u32);
/// In the place of a character's code: the places that lead to the created
/// characters, and back to the cast.
pub const TO_CUSTOM: &str = "@custom";
pub const TO_CAST: &str = "@cast";

/// What the character screen shows.
#[derive(Debug, Clone, PartialEq)]
pub struct CharacterView {
    /// The places of the table, column by column.
    pub faces: Arc<Vec<Face>>,
    /// The first column in the middle of the screen.
    pub first_column: usize,
    /// The chosen place.
    pub selected: usize,
    pub name: String,
    pub costume_name: String,
    pub costumes: usize,
    pub costume: usize,
    /// Whose character is being chosen, of those in `chosen`.
    pub side: usize,
    /// What is chosen already: for the player, then the allies, then the
    /// opponents. Online it is the player alone.
    pub chosen: Vec<Option<Face>>,
    /// How many of them are in each team, the player's first.
    pub teams: Vec<usize>,
    /// The names of the skills and of the Super Soul while they are shown.
    pub skills: Option<Vec<String>>,
    /// The stats, if they are known.
    pub chart: Option<ChartValues>,
}

/// What the stage screen shows.
#[derive(Debug, Clone, PartialEq)]
pub struct StageView {
    /// Code and number of the small picture, column by column.
    pub stages: Arc<Vec<(&'static str, usize)>>,
    pub first_column: usize,
    pub selected: usize,
    pub name: String,
    /// What is under the title "Options" while a list is open over the screen
    /// ([`crate::options::Kind::Choices`]).
    pub list: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SelectView {
    Characters(CharacterView),
    Stages(StageView),
}

/// What the mouse can hit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A character or a stage, by its place.
    Tile(usize),
    Costume(usize),
    /// One column to the left or right.
    Arrow(i32),
    /// The buttons that change the costume.
    CostumeStep(i32),
}

impl SelectView {
    pub fn hints(&self) -> &'static [Hint] {
        match self {
            Self::Characters(_) => &[Hint::Confirm, Hint::Leave, Hint::Skill, Hint::Random],
            // The list has its own.
            Self::Stages(StageView { list: Some(_), .. }) => &[],
            Self::Stages(_) => &[Hint::Confirm, Hint::Return, Hint::Random, Hint::Music],
        }
    }

    /// The frame of the title, and the line under it.
    fn title(&self) -> (usize, Option<&'static str>) {
        match self {
            Self::Characters(_) => (TITLE_FRAMES[0], None),
            Self::Stages(StageView { list: None, .. }) => (TITLE_FRAMES[1], None),
            Self::Stages(StageView { list, .. }) => (TITLE_FRAMES[2], *list),
        }
    }

    /// Counted, first column, chosen place and columns in the middle.
    fn grid(&self) -> (usize, usize, usize, usize) {
        match self {
            Self::Characters(v) => (v.faces.len(), v.first_column, v.selected, CHARACTER_COLUMNS),
            Self::Stages(v) => (v.stages.len(), v.first_column, v.selected, STAGE_COLUMNS),
        }
    }
}

/// A button's picture in the middle of a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ShownButton {
    pub number: u16,
    pub place: [f32; 2],
    pub height: f32,
    pub alpha: f32,
}

/// One of the two screens while it is there.
struct Screen {
    player: Player,
    chart: Option<StatChart>,
    view: SelectView,
    /// Frames since it came.
    age: u32,
    is_leaving: bool,
    /// Frames since it began to leave.
    left: u32,
    /// The pictures move one column aside, and change when that is over.
    is_sliding: bool,
    /// The first column that the pictures show.
    shown_column: usize,
}

fn character_set(column: usize) -> String {
    format!("cha_select.chara_icn_set0{column}")
}

fn stage_set(column: usize) -> String {
    format!("stage_select.stage_icn_set{column}")
}

const CHARACTER_NAME: &str = "cha_parameter.sys_charaName.sys_charaName";
const STAGE_NAME: &str = "stage_img.sys_stagename.sys_stagename";
const COSTUME_ROW: &str = "cha_parameter.nest_clothes";
/// The clip with the boxes of who has chosen.
const READY: &str = "cha_parameter.nest_ready";
/// Those on the player's side and those on the other, which are red: the game's
/// boxes, and [`MORE_READY`] copies.
const OWN_READY: [usize; MOST_IN_TEAM + MORE_READY] = [1, 2, 3, 7, 8];
const RIVAL_READY: [usize; MOST_IN_TEAM + MORE_READY] = [4, 5, 6, 9, 10];
const MORE_READY: usize = 2;
const READY_CLIP: u16 = 35;
const CURSOR: &str = "cha_select_cur";
const STAGE_CURSOR: &str = "select_sel";
const STAGE_PICTURE: &str = "stage_img.stage_img";
/// LB and RB, and the buttons of the skills: RT with Y, X, B and A, then both
/// triggers with Y, X, A and B.
const COSTUME_BUTTONS: [u16; 2] = [404, 405];
const SKILL_BUTTONS: [&[u16]; 8] = [
    &[411, 403],
    &[411, 402],
    &[411, 401],
    &[411, 400],
    &[410, 411, 403],
    &[410, 411, 402],
    &[410, 411, 400],
    &[410, 411, 401],
];
/// The clip of a skill's row, whose two plus signs have the same name. The
/// second gets this one.
const SKILL_ROW: u16 = 122;
const SECOND_PLUS: &str = "sys_02";
const SUPER_SOUL: &str = "Super Soul";

const READY_Y: f32 = -55.0;
/// From one of the game's boxes to the next, the middle of all, and how much
/// further the two sides are apart.
const READY_STEP: f32 = 72.0;
const READY_MIDDLE: f32 = 282.4;
const READY_GAP: f32 = 33.0;

fn ready_box(number: usize) -> String {
    format!("btnact_rb{number:02}")
}

/// Adds boxes to the game's, for teams of more than three.
fn add_ready_boxes(movie: &mut Movie) {
    let Some(Character::Clip(clip)) = movie.characters.get_mut(&READY_CLIP) else {
        return;
    };
    let Some(frame) = clip.frames.first_mut() else {
        return;
    };
    let places = frame.commands.iter().filter_map(|command| match command {
        Command::Place(place) => Some(place),
        Command::Remove { .. } => None,
    });
    let places: Vec<_> = places.cloned().collect();
    let last = places.iter().map(|place| place.depth).max().unwrap_or(0);
    for boxes in [OWN_READY, RIVAL_READY] {
        let original = ready_box(boxes[0]);
        let mut found = places.iter();
        let Some(original) = found.find(|p| p.name.as_ref() == Some(&original)) else {
            continue;
        };
        for &number in &boxes[MOST_IN_TEAM..] {
            frame.commands.push(Command::Place(Box::new(Place {
                depth: last + number as u16,
                name: Some(ready_box(number)),
                ..(**original).clone()
            })));
        }
    }
}

/// The number of each fighter's box, and its place if it is not the game's.
/// Teams the game has no boxes for stand in one row, the player's at the left.
fn ready_boxes(teams: &[usize]) -> Vec<(usize, Option<f32>)> {
    let members = teams.iter().enumerate();
    let members = members.flat_map(|(team, &size)| std::iter::repeat_n(team, size));
    let own = teams.first().copied().unwrap_or(0);
    let number = move |i: usize| match i.checked_sub(own) {
        None => OWN_READY[i],
        Some(i) => RIVAL_READY[i],
    };
    if teams.len() <= 2 && teams.iter().all(|&size| size <= MOST_IN_TEAM) {
        let numbers = members.enumerate().map(|(i, _)| (number(i), None));
        return numbers.collect();
    }
    let gaps = teams.len().saturating_sub(1).max(1) as f32;
    let count: usize = teams.iter().sum();
    let width = count.saturating_sub(1) as f32 * READY_STEP + READY_GAP;
    let place = |(i, team): (usize, usize)| {
        let x = i as f32 * READY_STEP + team as f32 * READY_GAP / gaps;
        (number(i), Some(READY_MIDDLE - width / 2.0 + x))
    };
    members.enumerate().take(READY_BOXES).map(place).collect()
}

impl Screen {
    fn new(art: &SelectArt, view: SelectView) -> Self {
        let movie = match view {
            SelectView::Characters(_) => &art.characters,
            SelectView::Stages(_) => &art.stages,
        };
        let mut screen = Self {
            player: Player::new(movie.clone()),
            chart: match &view {
                SelectView::Characters(view) => {
                    view.chart.map(|v| StatChart::new(art.chart.clone(), v))
                }
                SelectView::Stages(_) => None,
            },
            shown_column: view.grid().1,
            view,
            age: 0,
            is_leaving: false,
            left: 0,
            is_sliding: false,
        };
        let player = &mut screen.player;
        match &screen.view {
            SelectView::Characters(view) => {
                for name in ["cha_new", "press2P", "timer", "cha_skill"] {
                    player.show(name, false);
                }
                for name in ["icon_1P", "icon_2P"] {
                    player.show(&format!("cha_parameter.{name}"), false);
                }
                for number in 2..=OWN_READY.len() + RIVAL_READY.len() {
                    let path = format!("{READY}.{}", ready_box(number));
                    player.show(&format!("{path}.cmn_icn_you"), false);
                }
                player.show(&format!("{CURSOR}.icn_lock"), false);
                player.outline(CHARACTER_NAME);
                for new in 0..=COSTUMES {
                    player.show(&format!("{COSTUME_ROW}.charavari_new_{new:02}"), false);
                    player.show(&format!("{COSTUME_ROW}.charavari_new_{new}"), false);
                }
                for name in ["cha_select", "cha_parameter", "cha_arrow"] {
                    player.play(name, "start");
                }
                show_choice(player, art, view);
            }
            SelectView::Stages(view) => {
                player.outline(STAGE_NAME);
                for name in ["stage_new", "timer"] {
                    player.show(name, false);
                }
                for name in ["stage_img", "stage_select", "stage_arw"] {
                    player.play(name, "start");
                }
                show_stage(player, art, view);
            }
        }
        screen.show_tiles(art);
        screen
    }

    /// The arrows, and what plays them.
    fn arrow(&self, side: &str) -> String {
        let parent = match self.view {
            SelectView::Characters(_) => "cha_arrow",
            SelectView::Stages(_) => "stage_arw",
        };
        format!("{parent}.spinbtn_{side}.cmn_CMN_M_B_mc_spinbtn_{side}")
    }

    fn set(&self, column: usize) -> String {
        match self.view {
            SelectView::Characters(_) => character_set(column),
            SelectView::Stages(_) => stage_set(column),
        }
    }

    /// The path of the place in this column, counted from the one that peeks
    /// out on the left.
    fn tile(&self, column: usize, row: usize) -> String {
        let set = self.set(column);
        match self.view {
            SelectView::Characters(_) => format!("{set}.nest_charaselect0{}", row + 1),
            SelectView::Stages(_) => format!("{set}.nest_stage_sel{}", row + 1),
        }
    }

    fn cursor(&self) -> &'static str {
        match self.view {
            SelectView::Characters(_) => CURSOR,
            SelectView::Stages(_) => STAGE_CURSOR,
        }
    }

    /// Fills the small pictures.
    fn show_tiles(&mut self, art: &SelectArt) {
        let (count, _, _, columns) = self.view.grid();
        for column in 0..columns + 2 {
            for row in 0..ROWS {
                let path = self.tile(column, row);
                let place = (column + self.shown_column).checked_sub(1);
                let index = place.map(|c| c * ROWS + row).filter(|i| *i < count);
                self.player.show(&path, index.is_some());
                let Some(index) = index else {
                    continue;
                };
                self.player.stop_on(&path, "off");
                self.show_tile(art, &path, index);
            }
        }
    }

    fn show_tile(&mut self, art: &SelectArt, path: &str, index: usize) {
        let player = &mut self.player;
        match &self.view {
            SelectView::Characters(view) => {
                let (code, costume) = &view.faces[index];
                let picture = face(art, code, *costume);
                let name = if path == CURSOR {
                    "chara_sel.chara_img"
                } else {
                    "chara_img"
                };
                player.set_picture(&format!("{path}.{name}"), picture);
            }
            SelectView::Stages(view) => {
                player.stop_at(
                    &format!("{path}.btn_act.img_icon_frm"),
                    view.stages[index].1,
                );
            }
        }
    }

    /// Takes over what the app shows now.
    fn change(&mut self, art: &SelectArt, view: &SelectView) {
        let first_before = self.view.grid().1;
        let before = std::mem::replace(&mut self.view, view.clone());
        match (&before, &self.view) {
            (SelectView::Characters(before), SelectView::Characters(view)) => {
                match (&mut self.chart, view.chart) {
                    (Some(chart), Some(values)) => chart.change(values),
                    (chart, values) => {
                        *chart = values.map(|v| StatChart::new(art.chart.clone(), v));
                    }
                }
                let player = &mut self.player;
                if before.side != view.side {
                    let part = if view.side > before.side {
                        "push"
                    } else {
                        "end"
                    };
                    player.play("cha_parameter", part);
                } else if player.part("cha_parameter") != Some("push") {
                    show_choice(player, art, view);
                }
                if before.skills.is_some() != view.skills.is_some() {
                    player.show("cha_skill", true);
                    let part = if view.skills.is_some() {
                        "start"
                    } else {
                        "end"
                    };
                    player.play("cha_skill", part);
                }
            }
            (SelectView::Stages(before), SelectView::Stages(view))
                if before.selected != view.selected =>
            {
                self.player.keep(STAGE_PICTURE, "push_out");
            }
            _ => {}
        }
        if let (SelectView::Characters(before), SelectView::Characters(view)) =
            (&before, &self.view)
            && before.faces != view.faces
        {
            // Another list has other pictures, without a slide.
            self.shown_column = self.view.grid().1;
            self.show_tiles(art);
            return;
        }
        let first = self.view.grid().1;
        if first != first_before {
            let (part, side) = if first < first_before {
                ("push_l", "l")
            } else {
                ("push_r", "r")
            };
            for column in 0..self.view.grid().3 + 2 {
                let set = self.set(column);
                self.player.play(&set, part);
            }
            let arrow = self.arrow(side);
            self.player.play(&arrow, "push");
            // The slide begins a column away from where the pictures belong, so
            // they change first.
            self.shown_column = first;
            self.show_tiles(art);
            self.is_sliding = true;
        }
    }

    fn leave(&mut self) {
        self.is_leaving = true;
        if let Some(chart) = &mut self.chart {
            chart.leave();
        }
        let parts: &[&str] = match &self.view {
            SelectView::Characters(view) => {
                if view.skills.is_some() {
                    self.player.play("cha_skill", "end");
                }
                &["cha_select", "cha_parameter", "cha_arrow"]
            }
            SelectView::Stages(_) => &["stage_img", "stage_select", "stage_arw"],
        };
        for name in parts {
            self.player.play(name, "end");
        }
        self.player.show(self.cursor(), false);
    }

    fn is_gone(&self) -> bool {
        let main = match self.view {
            SelectView::Characters(_) => "cha_select",
            SelectView::Stages(_) => "stage_img",
        };
        self.is_leaving && self.player.is_done(main)
    }

    /// One 60th of a second.
    fn step(&mut self, art: &SelectArt) {
        self.player.step();
        if let Some(chart) = &mut self.chart {
            chart.step();
        }
        self.age += 1;
        if self.is_leaving {
            self.left += 1;
            return;
        }
        let (count, first, selected, columns) = self.view.grid();
        if self.is_sliding && self.player.is_done(&self.set(1)) {
            self.is_sliding = false;
            for column in 0..columns + 2 {
                let set = self.set(column);
                self.player.stop_at(&set, 0);
            }
        }
        for (side, is_shown) in [
            ("l", first > 0),
            ("r", first + columns < count.div_ceil(ROWS)),
        ] {
            let edge = if side == "l" { 0 } else { columns + 1 };
            let set = self.set(edge);
            self.player.show(&set, is_shown);
            let arrow = self.arrow(side);
            if self.player.part(&arrow) != Some("push") || self.player.is_done(&arrow) {
                self.player.keep(&arrow, "wait");
            }
        }
        match &self.view {
            SelectView::Characters(view) => {
                let part = self.player.part("cha_parameter").unwrap_or_default();
                if self.player.is_done("cha_parameter") {
                    match part {
                        "push" => self.player.play("cha_parameter", "end"),
                        "end" | "end_comp" => {
                            self.player.play("cha_parameter", "start");
                            show_choice(&mut self.player, art, view);
                        }
                        _ => {}
                    }
                }
                if self.player.is_done("cha_skill") {
                    match self.player.part("cha_skill") {
                        Some("start") => self.player.play("cha_skill", "wait"),
                        // Its last frame is not empty.
                        Some("end") => self.player.show("cha_skill", false),
                        _ => {}
                    }
                }
            }
            SelectView::Stages(view) => {
                if self.player.is_done(STAGE_PICTURE) {
                    match self.player.part(STAGE_PICTURE) {
                        Some("push_out") => {
                            self.player.play(STAGE_PICTURE, "push_in");
                            show_stage(&mut self.player, art, view);
                        }
                        Some("push_in") => self.player.play(STAGE_PICTURE, "wait"),
                        _ => {}
                    }
                }
            }
        }
        self.put_cursor(art, selected, first);
    }

    /// The cursor is there once the small pictures are.
    fn put_cursor(&mut self, art: &SelectArt, selected: usize, first: usize) {
        let list = match self.view {
            SelectView::Characters(_) => "cha_select",
            SelectView::Stages(_) => "stage_select",
        };
        let has_come = self.player.part(list) != Some("start") || self.player.is_done(list);
        let cursor = self.cursor();
        self.player.show(cursor, has_come);
        if !has_come {
            return;
        }
        let column = selected / ROWS + 1 - first;
        let paths = [
            list.to_owned(),
            self.set(column),
            self.tile(column, selected % ROWS),
        ];
        let places = paths.iter().filter_map(|path| self.player.own_place(path));
        let place = places.fold([0.0; 2], |sum, place| {
            [sum[0] + place[0], sum[1] + place[1]]
        });
        self.player.put(cursor, place);
        match self.view {
            SelectView::Characters(_) => self.player.stop_on(cursor, "on"),
            SelectView::Stages(_) => self.player.keep(cursor, "on"),
        }
        self.show_tile(art, cursor, selected);
    }
}

fn face(art: &SelectArt, code: &str, costume: u32) -> Option<ShownPicture> {
    let texture = art.face(code, costume)?;
    Some(ShownPicture {
        texture,
        size: FACE_SIZE,
        corner: [0.0; 2],
    })
}

/// Fills in the chosen character: name, costumes and skills, and the boxes of
/// who has chosen.
fn show_choice(player: &mut Player, art: &SelectArt, view: &CharacterView) {
    player.write(CHARACTER_NAME, &view.name);
    let costume_name = format!("{COSTUME_ROW}.sys_charavari_name.sys_charavari_name");
    player.write(&costume_name, &view.costume_name);
    let page = view.costume / COSTUMES * COSTUMES;
    for icon in 0..COSTUMES {
        let path = format!("{COSTUME_ROW}.btnact_chamyset_{:02}", icon + 1);
        let is_there = page + icon < view.costumes;
        let is_chosen = page + icon == view.costume;
        player.show(&path, is_there);
        player.keep(&path, if is_chosen { "on" } else { "off" });
        for (part, is_shown) in [("ef", is_chosen), ("on", is_chosen), ("off", !is_chosen)] {
            let path = format!("{path}.btnact_{part}");
            player.show(&path, is_shown);
            player.show(&format!("{path}.blue"), false);
            player.show(&format!("{path}.red"), false);
        }
    }
    let boxes = ready_boxes(&view.teams);
    for number in OWN_READY.into_iter().chain(RIVAL_READY) {
        let path = &format!("{READY}.{}", ready_box(number));
        let side = boxes.iter().position(|(shown, _)| *shown == number);
        player.show(path, side.is_some());
        let Some(side) = side else {
            continue;
        };
        if let Some(x) = boxes[side].1 {
            player.put(path, [x, READY_Y]);
        }
        let is_opponent = side >= view.teams[0];
        let chosen = view.chosen.get(side).and_then(Option::as_ref);
        let team = match (chosen, is_opponent) {
            (None, _) => "off",
            (_, false) => "blue_team",
            (_, true) => "red_team",
        };
        player.stop_on(path, team);
        let is_next = view.side == side;
        let part = if is_next { "on" } else { "off" };
        player.keep(&format!("{path}.btnact_ready"), part);
        let picture = chosen.and_then(|(code, costume)| face(art, code, *costume));
        player.set_picture(&format!("{path}.icn_chara_lit.chara_img"), picture);
    }
    if let Some(skills) = &view.skills {
        for (i, name) in skills.iter().enumerate() {
            let row = format!("cha_skill.inact_skill.skill0{}", i + 1);
            player.write(&format!("{row}.sys_skill"), name);
            let buttons = SKILL_BUTTONS.get(i).map_or(0, |b| b.len());
            for (sign, needed) in ["sys_01", SECOND_PLUS].iter().zip([2, 3]) {
                let text = if buttons >= needed { "+" } else { "" };
                player.write(&format!("{row}.{sign}"), text);
            }
        }
        player.write("cha_skill.inact_skill.skill09.sys_com01", SUPER_SOUL);
    }
}

fn show_title(title: &mut Player, view: &SelectView) {
    let (frame, line) = view.title();
    title.stop_at(TITLE_BASE, frame - 1);
    title.show(SUBTITLE, line.is_some());
    if let Some(line) = line {
        title.write(SUBTITLE_TEXT, line);
        title.keep(SUBTITLE, "start");
    } else {
        title.play(SUBTITLE, "init");
    }
}

fn show_stage(player: &mut Player, art: &SelectArt, view: &StageView) {
    player.write(STAGE_NAME, &view.name);
    let code = view.stages.get(view.selected).map(|(code, _)| *code);
    let texture = code.and_then(|code| art.stage_pictures.get(code));
    let picture = texture.map(|&texture| ShownPicture {
        texture,
        size: STAGE_PICTURE_SIZE,
        corner: [0.0; 2],
    });
    player.set_picture(&format!("{STAGE_PICTURE}.stageimg"), picture);
}

/// Frames to play since `last`, which becomes `seconds` if there are any.
fn frames_since(last: &mut f32, seconds: f32) -> u32 {
    let frames = ((seconds - *last) * FRAMES_PER_SECOND).round().max(0.0);
    if frames >= 1.0 {
        *last = seconds;
    }
    (frames as u32).min(MOST_FRAMES)
}

/// Draws both screens.
pub struct SelectPass {
    art: SelectArt,
    sprites: SpritePass,
    background: SpritePass,
    title: Player,
    screen: Option<Screen>,
    wanted: Option<SelectView>,
    /// Frames since the first screen came, and when the last step was.
    age: u32,
    seconds: Option<f32>,
    /// Beside a page of a menu, and when it last moved.
    side_chart: Option<(StatChart, f32)>,
    side_teams: Option<(TeamPanel, f32)>,
    quests: Option<(QuestMenu, f32)>,
    side_rooms: Option<(RoomPanel, f32)>,
}

/// What to draw over the background, from back to front.
#[derive(Default)]
pub(crate) struct SelectPicture {
    pub drawing: Drawing,
    pub buttons: Vec<ShownButton>,
}

impl SelectPass {
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        mut art: SelectArt,
    ) -> Self {
        let images = std::mem::take(&mut art.images);
        let sprites = SpritePass::new(device, queue, format, &images);
        let last = art.panel.first_texture + art.panel.sizes.len();
        Self {
            background: SpritePass::new(device, queue, format, &images[..last]),
            sprites,
            title: Player::new(art.title.clone()),
            art,
            screen: None,
            side_chart: None,
            side_teams: None,
            quests: None,
            side_rooms: None,
            wanted: None,
            age: 0,
            seconds: None,
        }
    }

    /// Shows this screen from now on, or lets the last one leave. `seconds` is
    /// a running clock.
    pub fn show(&mut self, view: Option<&SelectView>, seconds: f32) {
        if view.is_some() && self.wanted.is_none() && self.screen.is_none() {
            self.age = 0;
            self.title = Player::new(self.art.title.clone());
        }
        self.wanted = view.cloned();
        let last = *self.seconds.get_or_insert(seconds);
        let frames = ((seconds - last) * FRAMES_PER_SECOND).round().max(0.0);
        if frames >= 1.0 {
            self.seconds = Some(seconds);
        }
        self.follow();
        for _ in 0..(frames as u32).min(MOST_FRAMES) {
            self.step();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.wanted.is_none() && self.screen.is_none()
    }

    /// Shows a chart with these values beside a page, or none.
    pub fn show_side_chart(&mut self, values: Option<ChartValues>, seconds: f32) {
        let Some(values) = values else {
            self.side_chart = None;
            return;
        };
        let art = &self.art.chart;
        let (chart, last) = (self.side_chart)
            .get_or_insert_with(|| (StatChart::beside_pages(art.clone(), values), seconds));
        chart.change(values);
        for _ in 0..frames_since(last, seconds) {
            chart.step();
        }
    }

    /// Shows who is in which team or in which room beside a page, or the rooms
    /// that there are, or nothing.
    pub fn show_side_window(&mut self, page: Option<&Options>, seconds: f32) {
        let online = page.and_then(|page| page.online.as_ref());
        let teams = page.and_then(|page| page.teams.as_deref());
        let members = online.filter(|room| matches!(room, OnlineRoom::Members { .. }));
        let list = online.filter(|room| matches!(room, OnlineRoom::List { .. }));
        if members.is_none() && teams.is_none() {
            self.side_teams = None;
        } else {
            let art = &self.art.room;
            let (panel, last) =
                (self.side_teams).get_or_insert_with(|| (TeamPanel::new(art.clone()), seconds));
            match members {
                Some(room) => panel.change_room(room),
                None => panel.change(teams.unwrap_or_default()),
            }
            for _ in 0..frames_since(last, seconds) {
                panel.step();
            }
        }
        if let (Some(list), Some(page)) = (list, page) {
            let art = &self.art.rooms;
            let (panel, last) =
                (self.side_rooms).get_or_insert_with(|| (RoomPanel::new(art.clone()), seconds));
            panel.change(list, page.selected);
            for _ in 0..frames_since(last, seconds) {
                panel.step();
            }
        } else {
            self.side_rooms = None;
        }
    }

    /// Shows the list of quests, or nothing. `width` says how wide a line of a
    /// size is.
    pub(crate) fn show_quests(
        &mut self,
        page: Option<&QuestPage>,
        seconds: f32,
        width: impl Fn(&str, f32) -> f32,
    ) {
        let Some(page) = page else {
            self.quests = None;
            return;
        };
        let art = &self.art;
        let (menu, last) =
            (self.quests).get_or_insert_with(|| (QuestMenu::new(art.quests.clone()), seconds));
        let pictures = Pictures {
            stage: &|code| art.stage_pictures.get(code).copied(),
            face: &|(code, costume)| art.face(code, *costume),
        };
        menu.change(page, &pictures, width);
        for _ in 0..frames_since(last, seconds) {
            menu.step();
        }
    }

    /// What there is to draw beside or in the place of a page.
    pub(crate) fn side_window(&self, size: (u32, u32)) -> Option<Drawing> {
        let mut drawing = Drawing::default();
        if let Some((menu, _)) = &self.quests {
            menu.draw(size, &mut drawing);
        } else if let Some((panel, _)) = &self.side_teams {
            panel.draw(size, &mut drawing);
        } else {
            self.side_rooms.as_ref()?.0.draw(size, &mut drawing);
        }
        Some(drawing)
    }

    /// What there is to draw of it.
    pub(crate) fn side_chart(&self, size: (u32, u32)) -> Option<Drawing> {
        let (chart, _) = self.side_chart.as_ref()?;
        let mut drawing = Drawing::default();
        chart.draw(size, &mut drawing);
        Some(drawing)
    }

    /// Brings the screen in line with what is wanted.
    fn follow(&mut self) {
        if self.screen.as_ref().is_some_and(Screen::is_gone) {
            self.screen = None;
        }
        let Some(view) = &self.wanted else {
            if let Some(screen) = &mut self.screen
                && !screen.is_leaving
            {
                screen.leave();
                self.title.play(TITLE, "end");
            }
            return;
        };
        match &mut self.screen {
            Some(screen) if screen.is_leaving => {}
            Some(screen)
                if std::mem::discriminant(&screen.view) == std::mem::discriminant(view) =>
            {
                if screen.view != *view {
                    screen.change(&self.art, view);
                    show_title(&mut self.title, view);
                }
            }
            Some(screen) => {
                screen.leave();
                self.title.play(TITLE, "end");
            }
            None => {
                self.screen = Some(Screen::new(&self.art, view.clone()));
                self.title.play(TITLE, "start");
                show_title(&mut self.title, view);
            }
        }
    }

    fn step(&mut self) {
        self.age += 1;
        self.title.step();
        if let Some(screen) = &mut self.screen {
            screen.step(&self.art);
        }
        self.follow();
    }

    /// The background, and over it the panels of the character screen.
    fn background(&self, size: (u32, u32)) -> Vec<Sprite> {
        let mut sprites = Vec::new();
        let pose = Pose::at(self.age as f32);
        (self.art.background).sprites(&["cmn_bg"], &pose, size, &mut sprites);
        if let Some(screen) = &self.screen
            && matches!(screen.view, SelectView::Characters(_))
        {
            let pose = Pose::at(if screen.is_leaving {
                PANEL_STAYS + screen.left as f32
            } else {
                PANEL_STAYS.min(screen.age as f32)
            });
            (self.art.panel).sprites(&["bg_sele", "NAME_BASE"], &pose, size, &mut sprites);
        }
        sprites
    }

    pub(crate) fn picture(&self, size: (u32, u32)) -> SelectPicture {
        let mut picture = SelectPicture::default();
        (self.title).draw(UNMOVED, Tint::NONE, size, &mut picture.drawing);
        let Some(screen) = &self.screen else {
            return picture;
        };
        if let Some(chart) = &screen.chart {
            chart.draw(size, &mut picture.drawing);
        }
        let player = &screen.player;
        player.draw(UNMOVED, Tint::NONE, size, &mut picture.drawing);
        if let SelectView::Characters(view) = &screen.view {
            let mut show = |path: &str, number, middle, height| {
                if let Some((matrix, tint)) = player.place(path) {
                    picture.buttons.push(ShownButton {
                        number,
                        place: moved(&matrix, middle),
                        height,
                        alpha: tint.scale[3] + tint.add[3],
                    });
                }
            };
            if view.costumes > 1 {
                for (side, number) in ["l", "r"].iter().zip(COSTUME_BUTTONS) {
                    show(
                        &format!("{COSTUME_ROW}.sys_{side}"),
                        number,
                        [19.0, 21.5],
                        36.0,
                    );
                }
            }
            if player.is_shown("cha_skill") {
                for (row, buttons) in SKILL_BUTTONS.iter().enumerate() {
                    for (i, number) in buttons.iter().enumerate() {
                        let row = format!("cha_skill.inact_skill.skill0{}", row + 1);
                        show(
                            &format!("{row}.sys_com0{}", i + 1),
                            *number,
                            [19.0, 14.0],
                            28.0,
                        );
                    }
                }
            }
        }
        picture
    }

    /// The running clock while there is a character screen.
    pub(crate) fn character_clock(&self) -> Option<f32> {
        let screen = self.screen.as_ref()?;
        self.seconds
            .filter(|_| matches!(screen.view, SelectView::Characters(_)))
    }

    pub(crate) fn draw_background(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
    ) {
        let background = self.background(size);
        (self.background).draw(device, queue, encoder, target, size, &background);
    }

    /// Draws everything over the background and the character.
    pub(crate) fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        drawing: &Drawing,
    ) {
        (self.sprites).draw_meshes(device, queue, encoder, target, size, &drawing.meshes);
    }

    /// What is at this pixel of the screen.
    pub fn target_at(&self, at: [f32; 2], size: (u32, u32)) -> Option<Target> {
        let screen = self.screen.as_ref().filter(|s| !s.is_leaving)?;
        let player = &screen.player;
        let is_on = |path: &str, [wide, tall]: [f32; 2], middle: [f32; 2]| {
            player.place(path).is_some_and(|(matrix, _)| {
                let corner = |x, y| {
                    let place = moved(&matrix, [middle[0] + x, middle[1] + y]);
                    to_screen(place, Side::Center, size)
                };
                let [[left, top], [right, bottom]] = [corner(-wide, -tall), corner(wide, tall)];
                (left..right).contains(&at[0]) && (top..bottom).contains(&at[1])
            })
        };
        for (side, by) in [("l", -1), ("r", 1)] {
            if is_on(&screen.arrow(side), ARROW_REACH, [0.0; 2]) {
                return Some(Target::Arrow(by));
            }
        }
        if let SelectView::Characters(view) = &screen.view {
            for (side, by) in [("l", -1), ("r", 1)] {
                let path = format!("{COSTUME_ROW}.sys_{side}");
                if view.costumes > 1 && is_on(&path, [17.0, 17.0], [19.0, 21.5]) {
                    return Some(Target::CostumeStep(by));
                }
            }
            let page = view.costume / COSTUMES * COSTUMES;
            for icon in 0..COSTUMES.min(view.costumes - page) {
                let path = format!("{COSTUME_ROW}.btnact_chamyset_{:02}", icon + 1);
                if is_on(&path, [12.0, 16.0], [0.0; 2]) {
                    return Some(Target::Costume(page + icon));
                }
            }
        }
        if screen.is_sliding {
            return None;
        }
        let (count, first, _, columns) = screen.view.grid();
        let reach = match screen.view {
            SelectView::Characters(_) => TILE_REACH,
            SelectView::Stages(_) => STAGE_REACH,
        };
        (1..=columns)
            .flat_map(|column| (0..ROWS).map(move |row| (column, row)))
            .find(|&(column, row)| is_on(&screen.tile(column, row), reach, [0.0; 2]))
            .map(|(column, row)| (column - 1 + first) * ROWS + row)
            .filter(|index| *index < count)
            .map(Target::Tile)
    }
}

/// The picture of a button as a sprite.
pub(crate) fn button_sprite(
    button: &ShownButton,
    texture: usize,
    [wide, tall]: [f32; 2],
    size: (u32, u32),
) -> Sprite {
    let [x, y] = button.place;
    let down = button.height / 2.0;
    let across = down * wide / tall;
    let corner = |a: f32, b: f32| to_screen([x + a * across, y + b * down], Side::Center, size);
    Sprite {
        corners: [
            corner(-1.0, -1.0),
            corner(1.0, -1.0),
            corner(-1.0, 1.0),
            corner(1.0, 1.0),
        ],
        z: 0.0,
        texture: Some(texture),
        uv: [0.0, 0.0, 1.0, 1.0],
        clamp: [true; 2],
        point: false,
        colors: [[1.0, 1.0, 1.0, button.alpha.clamp(0.0, 1.0)]; 4],
        fade: [0.0; 4],
        blend: Blend::Alpha,
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::iggy::Timeline;

    use super::*;

    /// A shape that shows the title in this column and row of a picture.
    fn shape(picture: u16, column: f32, row: f32) -> Character {
        let [width, height] = title::SIZE;
        Character::Shape(vec![Area {
            outlines: vec![],
            fill: Fill::Picture {
                picture,
                matrix: [1.0, 0.0, 0.0, 1.0, -column * width, -row * height],
                repeats: false,
            },
        }])
    }

    #[test]
    fn every_fighter_has_a_box() {
        // As in the game.
        let own = |boxes: &[(usize, Option<f32>)]| boxes.iter().map(|b| b.0).collect::<Vec<_>>();
        assert_eq!(own(&ready_boxes(&[1])), [1]);
        assert_eq!(own(&ready_boxes(&[1, 3])), [1, 4, 5, 6]);
        assert!(ready_boxes(&[3, 3]).iter().all(|b| b.1.is_none()));
        for (teams, wanted) in [
            (&[1, 5][..], [1, 4, 5, 6, 9, 10]),
            (&[5, 1], [1, 2, 3, 7, 8, 4]),
            (&[2, 2, 2], [1, 2, 4, 5, 6, 9]),
            (&[1; 6], [1, 4, 5, 6, 9, 10]),
        ] {
            let boxes = ready_boxes(teams);
            assert_eq!(own(&boxes), wanted);
            let places: Vec<_> = boxes.iter().map(|b| b.1.unwrap()).collect();
            // From the first to the last box of the game.
            assert!((places[0] - 86.0).abs() < 0.5 && (places[5] - 479.0).abs() < 0.5);
            assert!(places.windows(2).all(|p| p[1] - p[0] >= READY_STEP));
        }
    }

    #[test]
    fn titles_show_the_drawn_pictures() {
        let sheet = |texture| {
            Character::Picture(Picture {
                texture,
                size: [1024; 2],
            })
        };
        let mut movie = Movie {
            imports: HashMap::new(),
            exports: HashMap::new(),
            size: [1280, 720],
            characters: HashMap::from([
                (10, sheet(9)),
                (11, sheet(10)),
                (20, shape(11, 0.0, 0.0)),
                (21, shape(11, 1.0, 14.0)),
                (22, shape(10, 0.0, 1.0)),
                (23, shape(11, 0.0, 3.0)),
            ]),
            root: Timeline::default(),
        };
        let other = movie.characters[&23].clone();
        draw_titles(&mut movie, 14).unwrap();
        for (number, expected) in [(20, 14), (21, 15), (22, 16)] {
            let Character::Shape(areas) = &movie.characters[&number] else {
                panic!("{number} is a shape");
            };
            let Fill::Picture {
                picture, matrix, ..
            } = &areas[0].fill
            else {
                panic!("{number} shows a picture");
            };
            assert_eq!(matrix[4..], [0.0, 0.0]);
            let Character::Picture(picture) = &movie.characters[picture] else {
                panic!("{number} shows a picture");
            };
            assert_eq!((picture.texture, picture.size), (expected, [512, 52]));
        }
        assert_eq!(movie.characters[&23], other);

        movie.characters.remove(&20);
        assert!(draw_titles(&mut movie, 14).is_err());
    }
}

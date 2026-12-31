//! The two displays of training mode, drawn with the game's own art
//! (`TRAINING.ems`): what the player just did, as buttons on the left, and the
//! damage and hits of the combo on the right.
//!
//! From the decomp: `HudSub_08` (the inputs) and `HudSub_07` (the damage). Read
//! from `DBXV2.exe`, because the decomp lacks them: what the inputs' caller
//! gives it (0x140160d8e to 0x140160fa1), what the damage's caller does
//! (0x1401b99c4), the buttons of each line (0x1401ce4f0), what makes a move
//! count again (0x1400f5790), and the choice of displays (0x140191fe0).
//!
//! The rows with the frames of an attack are the engine's own. They make the
//! game's panel longer, and only show on request.

use std::collections::{HashMap, VecDeque};

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Blend, Ems, Pose, Sprite, sort_sprites};
use toki_sim::{BattleWorld, ButtonMap, Fighter, HEALTH_SHOWN};

use crate::button_text::{ButtonSet, Control, PLUS, Way, font_pictures};
use crate::frame_data::{FrameData, Frames};
use crate::grip_pictures;
use crate::hud::{self, Side};
use crate::hud_font;
use crate::menu::movie_textures;

/// Which of the displays show, in the order of the game's setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TrainingDisplay {
    #[default]
    All,
    /// Damage and hits.
    Count,
    /// What the player did.
    Input,
    Hidden,
}

impl TrainingDisplay {
    pub const ALL: [Self; 4] = [Self::All, Self::Count, Self::Input, Self::Hidden];

    fn shows_count(self) -> bool {
        matches!(self, Self::All | Self::Count)
    }

    fn shows_input(self) -> bool {
        matches!(self, Self::All | Self::Input)
    }
}

/// Lines of the inputs. The newest is on top.
const LINES: usize = 14;
const LINE_HEIGHT: f32 = 32.0;
/// The top left corner of the first line's first button, in the game's layout.
/// The text starts at 32, 190 with a space; the rest is measured in
/// `orig/skill_palette.mkv`.
const FIRST_ICON: [f32; 2] = [44.0, 192.0];
const ICON_SIZE: f32 = 32.0;

const MOST_DAMAGE: u32 = 99_999;
/// Above this many hits, one picture takes the place of the digits.
const MOST_HITS: u32 = 99;

/// The texture of the panel, without the names of its rows.
const PANEL: usize = 1;
/// Between two rows of the panel.
const ROW_HEIGHT: f32 = 26.67;
/// Where new rows are put in, with the part above again for each of them.
const PANEL_ROW_END: f32 = 292.8;
/// The texture with the names, and where it has the line over the fifth row.
const NAMES: usize = 5;
const LINE: [f32; 2] = [289.5, 295.5];
/// The middle of the first row, and of the first new one.
const FIRST_ROW: f32 = 204.0;
const NEW_ROW: f32 = 337.3;
const NEW_ROWS: [&str; 2] = ["S/A/R Frames", "Frame Advantage"];
/// Where the names of the new rows end. The game's end at 1138, which leaves
/// too little room for three numbers.
const NAMES_END: f32 = 1111.0;
/// The middle of the last digit, the way to the next one, and the room for all.
const LAST_DIGIT: f32 = 1205.3;
const DIGIT_WIDTH: f32 = 11.33;
const SLASH_WIDTH: f32 = 9.0;
const VALUE_WIDTH: f32 = 95.0;
/// The signs that the game's digits lack.
const SIGNS: [char; 3] = ['/', '+', '-'];

/// More ticks than this since the last one, and the displays start afresh.
const LONGEST_GAP: u64 = 120;

/// A number of the damage display: its digits from the ones on.
type Digits = Vec<usize>;

/// The hits: ones, tens, and the picture for more than [`MOST_HITS`].
#[derive(Debug, Clone, Copy)]
struct HitNodes {
    digits: [usize; 2],
    many: usize,
}

/// The sprite tree and textures of both displays.
#[derive(Debug, Clone)]
pub struct TrainingHudArt {
    ems: Ems,
    pub textures: Vec<RgbaImage>,
    count_plate: usize,
    input_plate: usize,
    damage: Digits,
    combo_damage: Digits,
    best_damage: Digits,
    hits: HitNodes,
    best_hits: HitNodes,
    /// The textures of the buttons, by the numbers of [`button_text`](crate::button_text).
    icons: HashMap<u16, usize>,
    /// The textures of [`NEW_ROWS`] and [`SIGNS`].
    names: [usize; 2],
    signs: [usize; 3],
}

impl TrainingHudArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 3] = [
        "data/ui/sprite/TRAINING.ems",
        "data/ui/sprite/TRAINING_en.emb",
        "data/system/iggy/sysfont01_ab.iggytex",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse([ems, emb, font]: [&[u8]; 3]) -> Result<Self, String> {
        let ems = Ems::parse(ems).map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[1]);
        let textures = Emb::parse(emb).map_err(failed)?.entries;
        // Some places in the file can be empty.
        let textures = textures.iter().map(|t| match t.data.len() {
            0 => Ok(RgbaImage {
                width: 1,
                height: 1,
                mips: vec![vec![0; 4]],
            }),
            _ => decode_dds(&t.data),
        });
        let mut textures = textures.collect::<Result<Vec<_>, _>>().map_err(failed)?;

        let (numbers, indices): (Vec<_>, Vec<_>) = font_pictures().chain([PLUS]).unzip();
        let pictures = movie_textures(font, &indices);
        let pictures = pictures.map_err(|e| format!("{}: {e}", Self::PATHS[2]))?;
        let grips = grip_pictures::all().map(|(_, number, image)| (number, image));
        let mut icons = HashMap::new();
        for (number, image) in numbers.into_iter().zip(pictures).chain(grips) {
            icons.insert(number, textures.len());
            textures.push(image);
        }
        Self::new(ems, textures, icons)
    }

    fn new(
        ems: Ems,
        mut textures: Vec<RgbaImage>,
        icons: HashMap<u16, usize>,
    ) -> Result<Self, String> {
        let mut add = |text: &str| {
            textures.push(hud_font::lettering(text));
            textures.len() - 1
        };
        let names = NEW_ROWS.map(&mut add);
        let signs = SIGNS.map(|sign| add(sign.encode_utf8(&mut [0; 4])));
        let find = |name: &str| {
            ems.find(name)
                .ok_or_else(|| format!("{}: no node {name}", Self::PATHS[0]))
        };
        let number = |name: &str| -> Result<Digits, String> {
            let places = ["1", "10", "100", "1000", "10000"];
            let nodes = places.iter().map(|place| find(&format!("{name}_{place}")));
            nodes.collect()
        };
        let hits = |name: &str| -> Result<HitNodes, String> {
            Ok(HitNodes {
                digits: [find(&format!("{name}_1"))?, find(&format!("{name}_10"))?],
                many: find(&format!("{name}_Z"))?,
            })
        };
        Ok(Self {
            count_plate: find("plt")?,
            input_plate: find("tra_plt0")?,
            damage: number("DA")?,
            combo_damage: number("DA_C")?,
            best_damage: number("DA_MAX")?,
            hits: hits("CMB")?,
            best_hits: hits("CMB_MAX")?,
            ems,
            textures,
            icons,
            names,
            signs,
        })
    }
}

/// The numbers on the right (`HudSub_07`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Count {
    damage: u32,
    combo_damage: u32,
    best_damage: u32,
    hits: u32,
    best_hits: u32,
    /// The combo is over. Its numbers stay until the next one starts.
    is_over: bool,
}

impl Count {
    /// One tick, in which the opponent lost this much health.
    fn note(&mut self, lost: i32, hits: u32) {
        if hits == 0 {
            self.is_over = true;
            return;
        }
        if std::mem::take(&mut self.is_over) {
            (self.damage, self.combo_damage) = (0, 0);
        }
        // Without damage, or while health comes back, the last number stays.
        if let Some(lost) = u32::try_from(lost).ok().filter(|&lost| lost > 0) {
            self.damage = lost.min(MOST_DAMAGE);
            self.combo_damage = (self.combo_damage + self.damage).min(MOST_DAMAGE);
            self.best_damage = self.best_damage.max(self.combo_damage);
        }
        self.hits = hits;
        self.best_hits = self.best_hits.max(hits);
    }
}

/// What a line shows.
type Icons = &'static [Icon];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Icon {
    Button(Control),
    Plus,
}

const PLUS_SIGN: Icon = Icon::Plus;
const LIGHT: Icon = Icon::Button(Control::Light);
const HEAVY: Icon = Icon::Button(Control::Heavy);
const KI_BLAST: Icon = Icon::Button(Control::KiBlast);
const JUMP: Icon = Icon::Button(Control::Jump);
const GUARD: Icon = Icon::Button(Control::Guard);
const BOOST: Icon = Icon::Button(Control::Boost);
const SKILLS: Icon = Icon::Button(Control::SkillMenu);
const UP: Icon = Icon::Button(Control::Move(Way::Up));
const DOWN: Icon = Icon::Button(Control::Move(Way::Down));
const LEFT: Icon = Icon::Button(Control::Move(Way::Left));
const RIGHT: Icon = Icon::Button(Control::Move(Way::Right));

/// The number of an icon in the exe, and which of its variants, from 0.
type IconId = (u8, u8);

/// The buttons of an icon (0x1401ce4f0).
fn buttons((icon, variant): IconId) -> Icons {
    match icon {
        0 | 4 | 25 | 29 => &[LIGHT],
        1 | 5 | 26..=28 | 30 => &[HEAVY],
        2 | 3 | 19 | 31 => &[KI_BLAST],
        6 => &[GUARD, PLUS_SIGN, KI_BLAST],
        7 => &[LIGHT, PLUS_SIGN, JUMP],
        8 | 15 | 21 | 24 | 32 => &[JUMP],
        9 => &[HEAVY, PLUS_SIGN, KI_BLAST],
        10 if variant == 0 => &[LIGHT],
        10 => &[HEAVY],
        11 => &[DOWN, PLUS_SIGN, LIGHT],
        12 => &[DOWN, PLUS_SIGN, HEAVY],
        13 => &[UP, PLUS_SIGN, LIGHT],
        14 => &[UP, PLUS_SIGN, HEAVY],
        16 => match variant {
            0 => &[SKILLS, PLUS_SIGN, LIGHT],
            1 => &[SKILLS, PLUS_SIGN, HEAVY],
            2 => &[SKILLS, PLUS_SIGN, KI_BLAST],
            _ => &[SKILLS, PLUS_SIGN, JUMP],
        },
        17 if variant == 0 => &[BOOST, PLUS_SIGN, SKILLS, PLUS_SIGN, LIGHT],
        17 => &[BOOST, PLUS_SIGN, SKILLS, PLUS_SIGN, HEAVY],
        18 => &[BOOST, PLUS_SIGN, SKILLS, PLUS_SIGN, JUMP],
        20 => &[BOOST, PLUS_SIGN, SKILLS, PLUS_SIGN, KI_BLAST],
        22 => &[LEFT, RIGHT, PLUS_SIGN, JUMP],
        33 => &[LEFT, PLUS_SIGN, LIGHT],
        34 => &[RIGHT, PLUS_SIGN, LIGHT],
        _ => &[],
    }
}

/// The icon of light and heavy attacks.
fn basic_icon(button_mask: u32) -> Option<IconId> {
    match button_mask {
        1 => Some((0, 0)),
        2 => Some((1, 0)),
        _ => None,
    }
}

/// The icon of a super or ultimate attack.
fn attack_icon(button_mask: u32) -> Option<IconId> {
    Some(match button_mask {
        0x100 => (16, 0),
        0x200 => (16, 1),
        0x400 => (16, 2),
        0x800 => (16, 3),
        0x1000 => (17, 0),
        0x2000 => (17, 1),
        _ => return None,
    })
}

/// A command that a fighter carries out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Move<'a> {
    /// What the fighter is transformed into, or -1.
    form: i32,
    /// The number of its action.
    attack: i32,
    /// `receiver_type` of the command, `+0x4C`.
    kind: i32,
    /// `cancel_flags`, `+0x18`.
    conditions: u32,
    /// `bac_entry_id_1c`, `+0x1C`: the states it can start in.
    states: u32,
    buttons: u32,
    /// The short name of the skill in use.
    skill: Option<&'a str>,
    /// The fighter has the plain commands of `NI2` or of form 0x1a.
    is_plain: bool,
}

/// The icon that stands for a move (`HudSub_08::AddAttack`), if any does.
fn icon(m: &Move) -> Option<IconId> {
    let kind = match m.attack {
        1500 | 1600 | 1700 | 1800 => 2,
        2000 => 3,
        _ => m.kind,
    };
    let mut icon = match kind {
        1 if m.states & 4 != 0 => match (m.states & 3, m.buttons) {
            (3, _) if m.states & 0x40 == 0 => Some((7, 0)),
            (3, _) => Some((9, 0)),
            (_, 1) => Some((4, 0)),
            (_, 2) => Some((5, 0)),
            _ => None,
        },
        1 if m.states & 0x60 != 0 => Some((10, u8::from(m.buttons != 1))),
        1 => basic_icon(m.buttons),
        2 | 3 | 4 | 8 | 11 => shared_icon(m, kind),
        5 => Some((6, 0)),
        7 => Some((8, 0)),
        9 if m.buttons & 1 != 0 => Some((11, 0)),
        9 if m.buttons & 2 != 0 => Some((12, 0)),
        _ => None,
    };

    // Some skills show other buttons for their parts.
    icon = match (m.skill.unwrap_or_default(), m.attack % 100) {
        ("JAN", part @ 1..=3) => Some((part as u8 - 1, 0)),
        ("RKT", _) if icon == Some((0, 0)) => None,
        ("HAI", 1) => None,
        ("HPE" | "HPC", 0) => Some((17, 1)),
        ("HPE" | "HPC", 8) => Some((29, 0)),
        ("HPE" | "HPC", 10) => Some((30, 0)),
        ("HPE" | "HPC", 13) => Some((31, 0)),
        ("HPE" | "HPC", 15 | 19 | 20) => Some((32, 0)),
        ("SV1", 21) if icon == Some((14, 0)) => Some((1, 0)),
        ("SV1", 10) if icon == Some((13, 0)) => Some((33, 0)),
        ("SV1", 11) if icon == Some((13, 0)) => Some((34, 0)),
        _ => icon,
    };

    // So do some forms.
    match (m.form, m.attack) {
        (0..=2 | 8 | 9 | 17 | 18 | 21 | 24..=26, 725) => Some((25, 0)),
        (11, 310) => Some((26, 0)),
        (11, 377) => Some((27, 0)),
        (12, 330) => Some((28, 0)),
        (14, 481..=484) => None,
        _ => icon,
    }
}

/// The icon of the commands that skills share with other moves.
fn shared_icon(m: &Move, kind: i32) -> Option<IconId> {
    let is_skill = matches!(kind, 2..=4) && m.states == 4;
    let skill = attack_icon(m.buttons).filter(|_| is_skill);
    if m.conditions & 0x200 != 0 {
        Some((2, 0))
    } else if m.states & 3 != 0 {
        match m.buttons {
            b if b & 1 != 0 => Some((13, 0)),
            b if b & 2 != 0 => Some((14, 0)),
            b if b & 4 != 0 => Some((3, 0)),
            0x4000 => Some((20, 0)),
            0x8000 => Some((18, 0)),
            b => attack_icon(b),
        }
    } else if m.is_plain {
        basic_icon(m.buttons).or(skill)
    } else if m.attack == 425 {
        Some((21, 0))
    } else if m.attack == 430 {
        Some((22, 0))
    } else if kind == 8 {
        basic_icon(m.buttons)
    } else if skill.is_none()
        && (39..=41).contains(&m.form)
        && (m.buttons, kind) == (4, 2)
        && (512..=513).contains(&m.attack)
    {
        Some((6, 0))
    } else {
        skill
    }
}

/// The inputs on the left (`HudSub_08`).
#[derive(Debug, Clone, Default)]
struct Inputs {
    /// The newest is first.
    lines: VecDeque<Icons>,
    last_attack: Option<i32>,
    /// How many parts of certain skills have started, now and when the last
    /// attack was noted.
    parts: u32,
    last_parts: u32,
    /// [`MobAction::starts`](toki_sim::mob_action::MobAction::starts).
    starts: u32,
}

/// The skills whose parts count each time they start (0x1400f5790).
const COUNTED_SKILLS: [&str; 2] = ["HPE", "HPC"];
const COUNTED_PARTS: [i32; 5] = [8, 10, 13, 19, 20];

/// The flag of actions that count again, right after themselves.
const COUNTS_AGAIN: u32 = 0x40;

impl Inputs {
    /// One tick of the player's fighter.
    fn note_fighter(&mut self, f: &Fighter) {
        let action = &f.mob_action;
        let bac = action.bac();
        let skill = usize::try_from(action.active_skill_slot()).ok();
        let skill = skill.and_then(|slot| bac.skill_info.get(slot)?.as_ref());
        let skill = skill.map(|s| s.code.as_str());

        let has_started = std::mem::replace(&mut self.starts, action.starts()) != action.starts();
        if has_started
            && skill.is_some_and(|code| COUNTED_SKILLS.contains(&code))
            && COUNTED_PARTS.contains(&(action.action_id() % 100))
        {
            self.parts += 1;
        }
        let counts_again =
            has_started && action.entry().is_some_and(|e| e.flags & COUNTS_AGAIN != 0);

        let form = f.form().map_or(-1, |form| i32::from(form.kind()));
        let command = f.command.buffered_result().resolved;
        // Without a command all of it is 0, which counts as an attack too.
        let done = command.map_or_else(Move::default, |c| Move {
            attack: i32::from(c.bac_id),
            kind: c.receiver_type,
            conditions: c.cancel_flags,
            states: c.bac_entry_id_1c,
            buttons: c.button_mask,
            ..Move::default()
        });
        let is_plain = bac.chara_code == "NI2" || form == 0x1a;
        let done = Move {
            form,
            skill,
            is_plain,
            ..done
        };
        self.note(&done, counts_again);
    }

    fn note(&mut self, done: &Move, counts_again: bool) {
        // The rest of a jump doesn't even count as an attack.
        let last = self.last_attack.unwrap_or(-1);
        if done.kind == 7 && last == 700 && (701..=704).contains(&done.attack) {
            return;
        }
        // `HudSub_08::AddLine`.
        if self.parts <= self.last_parts && !counts_again && last == done.attack {
            return;
        }
        (self.last_parts, self.last_attack) = (self.parts, Some(done.attack));
        if let Some(icon) = icon(done) {
            self.lines.push_front(buttons(icon));
            self.lines.truncate(LINES);
        }
    }
}

/// Both displays. They follow every tick, also while they are hidden.
pub struct TrainingHud {
    art: TrainingHudArt,
    sizes: Vec<[u32; 2]>,
    /// None until the first tick of a battle.
    tick: Option<u64>,
    /// The opponent's health a tick ago.
    health: f32,
    count: Count,
    inputs: Inputs,
    frame_data: FrameData,
}

impl TrainingHud {
    pub fn new(art: TrainingHudArt) -> Self {
        Self {
            sizes: art.textures.iter().map(|t| [t.width, t.height]).collect(),
            art,
            tick: None,
            health: 0.0,
            count: Count::default(),
            inputs: Inputs::default(),
            frame_data: FrameData::default(),
        }
    }

    /// The battle starts over, and both displays with it.
    pub fn restart(&mut self) {
        self.tick = None;
    }

    /// Takes down a tick of the battle. `player` is the fighter that this
    /// screen belongs to.
    pub fn note_tick(&mut self, world: &BattleWorld, player: usize) {
        if world.training.is_none() || self.tick == Some(world.tick) {
            return;
        }
        let Some(own) = world.fighters.get(player) else {
            return;
        };
        let opponent_index = world.fighters.iter().position(|f| f.team != own.team);
        let opponent = opponent_index.map(|i| &world.fighters[i]);
        let health = opponent.map_or(0.0, |f| f.health);
        let follows = |last| world.tick > last && world.tick - last <= LONGEST_GAP;
        if !self.tick.is_some_and(follows) {
            self.count = Count::default();
            self.inputs = Inputs {
                starts: own.mob_action.starts(),
                ..Inputs::default()
            };
            self.frame_data = FrameData::default();
            self.health = health;
        }
        self.tick = Some(world.tick);
        let lost = (std::mem::replace(&mut self.health, health) - health) * HEALTH_SHOWN;
        let hits = opponent.map_or(0, |f| f.stats.combo_count);
        self.count.note(lost as i32, hits);
        self.inputs.note_fighter(own);
        self.frame_data.note_tick(world, player, opponent_index);
    }

    /// The sprites in drawing order, in pixels of a screen of this size. `own`
    /// has the buttons of who plays, if they are not the default ones. With
    /// `frame_data`, the damage display has the rows for that too.
    pub fn sprites(
        &self,
        shown: TrainingDisplay,
        frame_data: bool,
        own: Option<&ButtonMap>,
        size: (u32, u32),
    ) -> Vec<Sprite> {
        let mut all = Vec::new();
        if shown.shows_input() {
            all.extend(self.input_sprites(&own.copied().unwrap_or_default(), size));
        }
        if shown.shows_count() {
            all.extend(self.count_sprites(frame_data, size));
        }
        all
    }

    fn input_sprites(&self, own: &ButtonMap, size: (u32, u32)) -> Vec<Sprite> {
        let mut all = Vec::new();
        let art = &self.art;
        (art.ems).draw(art.input_plate, &Pose::default(), &self.sizes, &mut all);
        sort_sprites(&mut all);
        for (row, icons) in self.inputs.lines.iter().enumerate() {
            let top = FIRST_ICON[1] + row as f32 * LINE_HEIGHT;
            // A control without a button leaves no gap.
            let textures = icons.iter().filter_map(|icon| {
                let picture = match icon {
                    Icon::Button(control) => ButtonSet::default().picture(*control, own)?,
                    Icon::Plus => PLUS.0,
                };
                art.icons.get(&picture)
            });
            for (column, &texture) in textures.enumerate() {
                let left = FIRST_ICON[0] + column as f32 * ICON_SIZE;
                all.push(picture(texture, [left, top], [ICON_SIZE; 2]));
            }
        }
        on_screen(&mut all, Side::Left, size);
        all
    }

    fn count_sprites(&self, frame_data: bool, size: (u32, u32)) -> Vec<Sprite> {
        let mut all = Vec::new();
        let (art, count) = (&self.art, &self.count);
        let mut draw = |node, pose: &Pose| art.ems.draw(node, pose, &self.sizes, &mut all);
        draw(art.count_plate, &Pose::default());
        let mut number = |nodes: &[usize], value: u32| {
            let mut rest = value;
            for (place, &node) in nodes.iter().enumerate() {
                if place > 0 && rest == 0 {
                    break;
                }
                let digit = Some((rest % 10) as f32);
                rest /= 10;
                draw(
                    node,
                    &Pose {
                        cell_frame: digit,
                        ..Pose::default()
                    },
                );
            }
        };
        number(&art.damage, count.damage);
        number(&art.combo_damage, count.combo_damage);
        number(&art.best_damage, count.best_damage);
        for (nodes, hits) in [(art.hits, count.hits), (art.best_hits, count.best_hits)] {
            if hits > MOST_HITS {
                number(&[nodes.many], 0);
            } else {
                number(&nodes.digits, hits);
            }
        }
        sort_sprites(&mut all);
        if frame_data {
            all = with_more_rows(all, NEW_ROWS.len());
            self.frame_data_sprites(&mut all);
        }
        on_screen(&mut all, Side::Right, size);
        all
    }

    fn frame_data_sprites(&self, all: &mut Vec<Sprite>) {
        let FrameData {
            frames, advantage, ..
        } = &self.frame_data;
        let number = |n: Option<u32>| n.map_or("-".to_owned(), |n| n.to_string());
        let frames = frames.map_or("-".to_owned(), |f| {
            let recovery = number(f.recovery);
            format!("{}/{}/{recovery}", f.startup, f.active)
        });
        let advantage = match advantage {
            None => "-".to_owned(),
            Some(0) => "0".to_owned(),
            Some(n) => format!("{n:+}"),
        };
        for (row, value) in [frames, advantage].iter().enumerate() {
            let middle = NEW_ROW + row as f32 * ROW_HEIGHT;
            let name = self.art.names[row];
            let [width, height] = self.lettering_size(name);
            let left = NAMES_END + hud_font::LETTERING_MARGIN - width;
            all.push(picture(
                name,
                [left, middle - height / 2.0],
                [width, height],
            ));
            self.value_sprites(value, middle, all);
        }
    }

    /// A value in the game's digits, whose end is where those of the other rows
    /// are. Long ones are squeezed.
    fn value_sprites(&self, value: &str, middle: f32, all: &mut Vec<Sprite>) {
        let advance = |c: char| if c == '/' { SLASH_WIDTH } else { DIGIT_WIDTH };
        let first = all.len();
        let end = LAST_DIGIT + DIGIT_WIDTH / 2.0;
        let mut place = end;
        for c in value.chars().rev() {
            let center = place - advance(c) / 2.0;
            place -= advance(c);
            if let Some(digit) = c.to_digit(10) {
                let pose = Pose {
                    cell_frame: Some(digit as f32),
                    offset: [center - LAST_DIGIT, middle - FIRST_ROW],
                    ..Pose::default()
                };
                (self.art.ems).draw(self.art.damage[0], &pose, &self.sizes, all);
            } else if let Some(sign) = SIGNS.iter().position(|sign| *sign == c) {
                let texture = self.art.signs[sign];
                let [width, height] = self.lettering_size(texture);
                let corner = [center - width / 2.0, middle - height / 2.0];
                all.push(picture(texture, corner, [width, height]));
            }
        }
        let squeeze = (VALUE_WIDTH / (end - place)).min(1.0);
        for [x, _] in all[first..].iter_mut().flat_map(|s| &mut s.corners) {
            *x = end + (*x - end) * squeeze;
        }
    }

    /// In pixels of the game's layout.
    fn lettering_size(&self, texture: usize) -> [f32; 2] {
        self.sizes[texture].map(|v| v as f32 / hud_font::LETTERING_SCALE as f32)
    }

    /// Shows these numbers and one line for each kind of move, for pictures
    /// without a battle.
    pub fn show_example(&mut self) {
        self.count = Count {
            damage: 2550,
            combo_damage: 14450,
            best_damage: 14450,
            hits: 24,
            best_hits: 24,
            is_over: true,
        };
        self.frame_data.frames = Some(Frames {
            startup: 12,
            active: 3,
            recovery: Some(25),
        });
        self.frame_data.advantage = Some(4);
        self.inputs.lines = [
            &[BOOST, PLUS_SIGN, SKILLS, PLUS_SIGN, JUMP][..],
            &[LEFT, RIGHT, PLUS_SIGN, JUMP],
            &[SKILLS, PLUS_SIGN, LIGHT],
            &[GUARD, PLUS_SIGN, KI_BLAST],
            &[UP, PLUS_SIGN, HEAVY],
            &[HEAVY],
            &[LIGHT],
        ]
        .into();
    }
}

/// A whole texture at this place.
fn picture(texture: usize, [left, top]: [f32; 2], [width, height]: [f32; 2]) -> Sprite {
    let (right, bottom) = (left + width, top + height);
    Sprite {
        corners: [[left, top], [right, top], [left, bottom], [right, bottom]],
        z: 0.0,
        texture: Some(texture),
        uv: [0.0, 0.0, 1.0, 1.0],
        clamp: [true; 2],
        point: false,
        colors: [[1.0; 4]; 4],
        fade: [0.0; 4],
        blend: Blend::Alpha,
    }
}

/// Makes the panel this many rows longer, by showing one of its rows and the
/// line between two rows again.
fn with_more_rows(sprites: Vec<Sprite>, rows: usize) -> Vec<Sprite> {
    let mut all = Vec::with_capacity(sprites.len() + 2 * rows + 1);
    let downs = (1..=rows).map(|row| row as f32 * ROW_HEIGHT);
    for sprite in sprites {
        let bottom = sprite.corners[2][1];
        match sprite.texture {
            Some(PANEL) => {
                all.push(strip(&sprite, [sprite.corners[0][1], PANEL_ROW_END], 0.0));
                let row = [PANEL_ROW_END - ROW_HEIGHT, PANEL_ROW_END];
                all.extend(downs.clone().map(|down| strip(&sprite, row, down)));
                let last = rows as f32 * ROW_HEIGHT;
                all.push(strip(&sprite, [PANEL_ROW_END, bottom], last));
            }
            Some(NAMES) => {
                let lines = downs.clone().map(|down| strip(&sprite, LINE, down));
                let lines: Vec<_> = lines.collect();
                all.push(sprite);
                all.extend(lines);
            }
            _ => all.push(sprite),
        }
    }
    all
}

/// The part of an upright sprite between these heights, moved down.
fn strip(sprite: &Sprite, [from, to]: [f32; 2], down: f32) -> Sprite {
    let [top, bottom] = [sprite.corners[0][1], sprite.corners[2][1]];
    let v = |y: f32| {
        let share = (y - top) / (bottom - top);
        sprite.uv[1] + (sprite.uv[3] - sprite.uv[1]) * share
    };
    let mut part = sprite.clone();
    (part.uv[1], part.uv[3]) = (v(from), v(to));
    for (corner, y) in part.corners.iter_mut().zip([from, from, to, to]) {
        corner[1] = y + down;
    }
    part
}

fn on_screen(sprites: &mut [Sprite], side: Side, size: (u32, u32)) {
    for corner in sprites.iter_mut().flat_map(|s| &mut s.corners) {
        *corner = hud::to_screen(*corner, side, size);
    }
}

#[cfg(test)]
mod tests {
    use toki_sim::{PlayerInput, TrainingSettings};

    use super::*;

    /// Art with the nodes of the displays and nothing on them.
    fn empty_art() -> TrainingHudArt {
        let mut names = vec!["plt".to_owned(), "tra_plt0".to_owned()];
        for name in ["DA", "DA_C", "DA_MAX"] {
            names.extend(["1", "10", "100", "1000", "10000"].map(|n| format!("{name}_{n}")));
        }
        for name in ["CMB", "CMB_MAX"] {
            names.extend(["1", "10", "Z"].map(|n| format!("{name}_{n}")));
        }
        let mut file = vec![0u8; 0x20];
        file[..4].copy_from_slice(b"#EMS");
        file[0xC] = names.len() as u8;
        file[0x14] = 0x20;
        let nodes = 0x20 + names.len() * 4;
        for i in 0..names.len() {
            file.extend(((nodes + i * 0x40) as u32).to_le_bytes());
        }
        for name in names {
            let mut node = [0u8; 0x40];
            node[0x20..][..name.len()].copy_from_slice(name.as_bytes());
            file.extend(node);
        }
        let numbers = font_pictures().chain([PLUS]).map(|(number, _)| number);
        let icons: HashMap<_, _> = numbers.enumerate().map(|(i, n)| (n, i)).collect();
        let picture = RgbaImage {
            width: 1,
            height: 1,
            mips: vec![vec![0; 4]],
        };
        let textures = vec![picture; icons.len()];
        TrainingHudArt::new(Ems::parse(&file).unwrap(), textures, icons).unwrap()
    }

    #[test]
    fn the_numbers_of_a_combo_stay_until_the_next() {
        let mut count = Count::default();
        count.note(500, 1);
        // Nothing new, and then some health comes back.
        count.note(0, 1);
        count.note(-100, 1);
        count.note(700, 2);
        let combo = Count {
            damage: 700,
            combo_damage: 1200,
            best_damage: 1200,
            hits: 2,
            best_hits: 2,
            is_over: false,
        };
        assert_eq!(count, combo);
        count.note(300, 0);
        assert_eq!(
            count,
            Count {
                is_over: true,
                ..combo
            }
        );
        count.note(40, 1);
        let next = Count {
            damage: 40,
            combo_damage: 40,
            hits: 1,
            ..combo
        };
        assert_eq!(count, next);
        count.note(200_000, 120);
        assert_eq!((count.combo_damage, count.best_hits), (MOST_DAMAGE, 120));
    }

    fn basic(attack: i32, buttons: u32) -> Move<'static> {
        Move {
            form: -1,
            attack,
            kind: 1,
            buttons,
            ..Move::default()
        }
    }

    #[test]
    fn moves_show_their_buttons() {
        let show = |m: Move| icon(&m).map_or(&[][..], buttons);
        assert_eq!(show(basic(300, 1)), [LIGHT]);
        assert_eq!(show(basic(310, 2)), [HEAVY]);
        assert_eq!(show(Move::default()), []);
        let skill = |attack, buttons| Move {
            kind: 2,
            states: 4,
            ..basic(attack, buttons)
        };
        assert_eq!(show(skill(1500, 0x100)), [SKILLS, PLUS_SIGN, LIGHT]);
        assert_eq!(
            show(skill(2000, 0x2000)),
            [BOOST, PLUS_SIGN, SKILLS, PLUS_SIGN, HEAVY]
        );
        let evasive = Move {
            states: 1,
            ..skill(2100, 0x8000)
        };
        assert_eq!(show(evasive), [BOOST, PLUS_SIGN, SKILLS, PLUS_SIGN, JUMP]);
        let flick = Move {
            states: 3,
            ..skill(330, 2)
        };
        assert_eq!(show(flick), [UP, PLUS_SIGN, HEAVY]);
        let step = Move {
            kind: 11,
            ..basic(430, 8)
        };
        assert_eq!(show(step), [LEFT, RIGHT, PLUS_SIGN, JUMP]);
        let rock_paper_scissors = Move {
            skill: Some("JAN"),
            ..basic(1502, 0)
        };
        assert_eq!(show(rock_paper_scissors), [HEAVY]);
    }

    #[test]
    fn a_move_is_listed_once() {
        let mut inputs = Inputs::default();
        let (light, heavy) = (basic(300, 1), basic(310, 2));
        for _ in 0..3 {
            inputs.note(&light, false);
        }
        assert_eq!(inputs.lines, [[LIGHT]]);
        inputs.note(&heavy, false);
        assert_eq!(inputs.lines, [[HEAVY], [LIGHT]]);
        // Its action counts each time that it starts.
        inputs.note(&heavy, true);
        assert_eq!(inputs.lines, [[HEAVY], [HEAVY], [LIGHT]]);
        // Between two of the same there was none.
        inputs.note(&Move::default(), false);
        inputs.note(&heavy, false);
        assert_eq!(inputs.lines.len(), 4);
        for _ in 0..LINES {
            inputs.note(&light, true);
        }
        assert_eq!(inputs.lines, [[LIGHT]; LINES]);
    }

    #[test]
    fn a_jump_is_one_line() {
        let jump = |attack| Move {
            kind: 7,
            ..basic(attack, 8)
        };
        let mut inputs = Inputs::default();
        inputs.note(&jump(700), false);
        inputs.note(&jump(702), false);
        inputs.note(&jump(700), false);
        assert_eq!(inputs.lines, [[JUMP]]);
    }

    #[test]
    fn only_training_is_followed_and_a_restart_forgets_it() {
        let mut world = BattleWorld::new_training_arena();
        let mut hud = TrainingHud::new(empty_art());
        let hit = |world: &mut BattleWorld, hud: &mut TrainingHud| {
            hud.note_tick(world, 0);
            world.step(&[PlayerInput::default()]);
            world.fighters[1].health = world.fighters[1].max_health - 25.0;
            world.fighters[1].stats.combo_count = 1;
            hud.note_tick(world, 0);
            // The same tick again, as while the battle is paused.
            hud.note_tick(world, 0);
            hud.count
        };
        world.training = None;
        assert_eq!(hit(&mut world, &mut hud), Count::default());
        world.set_training(TrainingSettings::default());
        world.fighters[1].health = world.fighters[1].max_health;
        assert_eq!(hit(&mut world, &mut hud).damage, 250);
        hud.restart();
        world.fighters[1].stats.combo_count = 0;
        hud.note_tick(&world, 0);
        assert_eq!(hud.count.best_damage, 0);
    }

    #[test]
    fn the_setting_hides_either() {
        let mut hud = TrainingHud::new(empty_art());
        hud.show_example();
        let icons = |shown| hud.sprites(shown, false, None, (1280, 720)).len();
        // The empty nodes draw nothing, so these are the buttons.
        assert_eq!(icons(TrainingDisplay::All), 20);
        assert_eq!(icons(TrainingDisplay::Input), 20);
        assert_eq!(icons(TrainingDisplay::Count), 0);
        assert_eq!(icons(TrainingDisplay::Hidden), 0);
        let sprites = hud.sprites(TrainingDisplay::Input, true, None, (1920, 1080));
        assert_eq!(sprites[0].corners[0], [66.0, 288.0]);
        assert_eq!(sprites[5].corners[0], [66.0, 336.0]);
    }

    #[test]
    fn frame_data_goes_below_the_hits() {
        let mut hud = TrainingHud::new(empty_art());
        hud.show_example();
        let count =
            |hud: &TrainingHud| hud.sprites(TrainingDisplay::Count, true, None, (1280, 720));
        // The names, two slashes and a plus sign. The empty nodes draw no digits.
        assert_eq!(count(&hud).len(), 5);
        hud.frame_data = FrameData::default();
        // The names, and a dash for each value.
        let sprites = count(&hud);
        assert_eq!(sprites.len(), 4);
        assert!(sprites[0].corners[1][0] < sprites[1].corners[0][0]);
        assert!(sprites[2].corners[0][1] > sprites[0].corners[0][1]);
        let hidden = hud.sprites(TrainingDisplay::Hidden, true, None, (1280, 720));
        assert!(hidden.is_empty());
    }

    #[test]
    fn long_values_do_not_run_into_the_names() {
        let hud = TrainingHud::new(empty_art());
        let mut sprites = Vec::new();
        hud.value_sprites("-------------------", 0.0, &mut sprites);
        assert_eq!(sprites.len(), 19);
        assert!(sprites.iter().all(|s| s.corners[0][0] > NAMES_END));
    }

    #[test]
    fn the_longer_panel_has_no_gaps() {
        let mut panel = picture(PANEL, [930.7, 171.3], [341.3, 170.7]);
        panel.z = 100.0;
        let parts = with_more_rows(vec![panel, picture(NAMES, [0.0; 2], [1.0; 2])], 2);
        // The names have two more lines.
        assert_eq!(parts.len(), 7);
        for pair in parts[..4].windows(2) {
            assert!((pair[0].corners[2][1] - pair[1].corners[0][1]).abs() < 0.01);
        }
        assert!((parts[3].corners[2][1] - 342.0 - 2.0 * ROW_HEIGHT).abs() < 0.1);
        assert_eq!((parts[0].uv[1], parts[3].uv[3]), (0.0, 1.0));
    }
}

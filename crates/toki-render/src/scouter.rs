//! What the scouter shows about the other fighters: level, name, health and
//! ki, and the skills of the one the player is locked on to, drawn with the
//! game's own art (`SCOUTER.ems`).
//!
//! From the decomp: `HudScouter::PlayerInfo` (where the digits go). Read from
//! `DBXV2.exe`, because the decomp lacks them: the class around it at
//! 0x1401df020-0x1401e3a50, and its caller 0x1401bd7a0.
//!
//! Not here: the frame of a worn scouter with its own colours, the notices
//! of quests (gates, items, people), and digits that show as unknown.

use glam::{Mat4, Vec2, Vec3};
use toki_formats::chara_stats::FIGHTER_LEVEL;
use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Ems, Pose, Sprite, sort_sprites};
use toki_sim::{BattleWorld, Fighter, HEALTH_SHOWN};

use crate::hud::{self, Align, HudPlace, HudText, Side};

/// The file in `data.cpk` with the look of the scene through the scouter, and
/// its entry for a fighter who wears none.
pub const FILTER_PATH: &str = "data/stage/Common/Common.spm";
pub const FILTER: &str = "Scouter_Dark";

/// Ticks from opening the scouter until it shows something: 8 before it
/// starts, then 10 frames of the fade.
const OPENING: u32 = 18;

/// Beyond this distance only the arrows at the sides show.
const FAR_DISTANCE: f32 = 100.0;
/// The game's near plane, measured on two pictures of the game: the parts keep
/// a distance to the fighter that goes by the depth buffer's value.
const NEAR_PLANE: f32 = 0.1;
/// How far outside the screen a fighter still has its readings, in screens.
const OUTSIDE: f32 = 0.2;

/// The arrows slide in up to this frame, and out from `ARROWS_LEAVE` to
/// `ARROWS_GONE`. The skills slide in like the arrows.
const SLID_IN: f32 = 50.0;
const ARROWS_LEAVE: f32 = 100.0;
const ARROWS_GONE: f32 = 150.0;

/// The frame of the digits' places that `PlayerInfo` uses.
const DIGITS_FRAME: f32 = 6.0;

/// The game takes the sizes of the places from this frame at any distance
/// (0x140365d00 has a frame of its own for them).
const SIZE_FRAME: f32 = 0.0;

/// The font size for each pixel of a text node's height, from the skill
/// palette's names.
const FONT_PER_HEIGHT: f32 = hud::NAME_SIZE / 22.1;

/// The skill slot in each row from the top (0x140f88238).
const ROWS: [usize; 7] = [1, 0, 2, 3, 5, 4, 6];

const YELLOW: [f32; 3] = [1.0, 1.0, 0.0];
/// Letters end this far left of the text node's place and sit this much lower,
/// as in the skill palette.
const SKILL_NAME_OFFSET: Vec2 = Vec2::new(-6.0, 1.0);
const NAME_OFFSET: Vec2 = Vec2::new(0.0, 1.0);

/// More ticks than this since the last picture, and the readings start afresh.
const LONGEST_GAP: u64 = 120;

/// The sprite trees and textures of the readings.
#[derive(Debug, Clone)]
pub struct ScouterArt {
    ems: Ems,
    pub textures: Vec<RgbaImage>,
    enemy_count: usize,
    health: Digits,
    ki: Digits,
    /// The digits of the level, ones first.
    level: [usize; 3],
    /// Where the health and ki go, and the level with the name.
    numbers_place: usize,
    name_place: usize,
    name: usize,
    name_text: usize,
    /// Left, below, right.
    arrow_places: [usize; 3],
    arrow_ally: usize,
    arrow_enemy: usize,
    skills_place: usize,
    skill_places: [usize; 7],
    skill: usize,
    skill_text: usize,
}

/// A number of six digits.
#[derive(Debug, Clone, Copy)]
struct Digits {
    /// Ones first.
    nodes: [usize; 6],
    place: usize,
    /// For a fighter that the player is not locked on to.
    small_place: usize,
}

impl ScouterArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 2] = [
        "data/ui/sprite/SCOUTER.ems",
        "data/ui/sprite/SCOUTER_en.emb",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(ems: &[u8], emb: &[u8]) -> Result<Self, String> {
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
        let textures = textures.collect::<Result<_, _>>().map_err(failed)?;
        Self::new(ems, textures)
    }

    fn new(ems: Ems, textures: Vec<RgbaImage>) -> Result<Self, String> {
        let find = |name: &str| {
            ems.find(name)
                .ok_or_else(|| format!("{}: no node {name}", Self::PATHS[0]))
        };
        let digits = |kind: char| {
            let mut nodes = [0; 6];
            for (i, node) in nodes.iter_mut().enumerate() {
                *node = find(&format!("nmb_{kind}_{}", i + 1))?;
            }
            Ok::<_, String>(Digits {
                nodes,
                place: find(&format!("base_{kind}_keta"))?,
                small_place: find(&format!("base_{kind}_keta_S"))?,
            })
        };
        let mut skill_places = [0; 7];
        for (i, node) in skill_places.iter_mut().enumerate() {
            *node = find(&format!("base_skill_{}", i + 1))?;
        }
        Ok(Self {
            enemy_count: find("enemycnt")?,
            health: digits('a')?,
            ki: digits('b')?,
            level: [find("LV_nmv_1")?, find("LV_nmv_2")?, find("LV_nmv_3")?],
            numbers_place: find("base_nmb")?,
            name_place: find("base_name")?,
            name: find("name")?,
            name_text: find("sys_name")?,
            arrow_places: [
                find("base_arw_L")?,
                find("base_arw_C")?,
                find("base_arw_R")?,
            ],
            arrow_ally: find("arrow_fri")?,
            arrow_enemy: find("arrow_enm")?,
            skills_place: find("base_skill")?,
            skill_places,
            skill: find("skill")?,
            skill_text: find("sys_skill")?,
            ems,
            textures,
        })
    }
}

/// What the scouter has read of one fighter so far.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Reading {
    level: f32,
    health: f32,
    ki: f32,
    /// The frame of the arrows.
    arrows: f32,
}

impl Reading {
    /// The truth, with the arrows where they wait for a target.
    fn of(world: &BattleWorld, i: usize) -> Self {
        let f = &world.fighters[i];
        let plan = world.quest.as_ref().map(|quest| quest.plan());
        let level = plan.and_then(|plan| plan.own_level(i));
        Self {
            level: level.map_or(FIGHTER_LEVEL as f32, |level| level as f32),
            health: f.health * HEALTH_SHOWN,
            ki: f.ki,
            arrows: 0.0,
        }
    }

    /// One tick closer to the truth (0x1401e1530). The game does this with the
    /// scouter closed too, so the numbers are right as soon as it opens.
    fn count(&mut self, goal: &Self) {
        count(&mut self.level, goal.level);
        count(&mut self.health, goal.health);
        count(&mut self.ki, goal.ki);
    }

    /// One tick of an open scouter.
    fn look(&mut self, is_far: bool, is_target: bool) {
        self.arrows = match self.arrows {
            a if is_target && a >= ARROWS_LEAVE => 0.0,
            a if is_target => (a + 1.0).min(SLID_IN),
            a if a <= 0.0 => 0.0,
            a if a < ARROWS_LEAVE => ARROWS_LEAVE,
            a if a >= ARROWS_GONE => 0.0,
            a => a + 1.0,
        };
        if is_far {
            (self.level, self.health, self.ki) = (0.0, 0.0, 0.0);
        }
    }
}

/// Moves a number by a tenth of what is missing, but by 1 at least.
fn count(shown: &mut f32, value: f32) {
    let missing = value - *shown;
    *shown = match missing.abs() {
        m if m < 1.0 => value,
        m if m < 10.0 => *shown + missing.signum(),
        _ => *shown + missing * 0.1,
    };
}

/// A fighter's chest on the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Anchor {
    place: Vec2,
    /// The frame of the nodes that say where the parts go: 0 near, 100 far.
    frame: f32,
}

/// The readings. Without art they are plain text.
#[derive(Default)]
pub struct ScouterHud {
    art: Option<ScouterArt>,
    sizes: Vec<[u32; 2]>,
    tick: u64,
    /// Ticks since the scouter was opened, while it is open.
    open: Option<u32>,
    target: Option<usize>,
    readings: Vec<Reading>,
    skills: f32,
}

impl ScouterHud {
    pub fn set_art(&mut self, art: ScouterArt) {
        self.sizes = art.textures.iter().map(|t| [t.width, t.height]).collect();
        self.art = Some(art);
    }

    /// Whether the readings are on the screen, with the outlines and the
    /// colours that go with them.
    pub fn is_on(&self) -> bool {
        self.open.is_some_and(|ticks| ticks >= OPENING)
    }

    /// The battle starts over: the next update shows nothing of the last one.
    pub fn restart(&mut self) {
        // Far from every tick, which update takes for another battle.
        self.tick = u64::MAX;
    }

    /// Brings the readings to the battle as it is now. `player` is the fighter
    /// that this screen belongs to.
    pub fn update(&mut self, world: &BattleWorld, player: usize) {
        // A rollback can step back a little; the readings wait until it caught up.
        let gap = world.tick.abs_diff(self.tick);
        let ticks = if gap > LONGEST_GAP {
            self.open = None;
            self.readings.clear();
            0
        } else {
            world.tick.saturating_sub(self.tick)
        };
        self.tick = world.tick;
        let known = self.readings.len().min(world.fighters.len());
        self.readings.truncate(known);
        self.readings
            .extend((known..world.fighters.len()).map(|i| Reading::of(world, i)));
        let own = world.fighters.get(player);
        let own = own.filter(|f| f.scouter.is_open());
        self.open = own.map(|_| self.open.unwrap_or(0));
        let target = world.lock_target_of(player);
        if self.target != target || !self.is_on() {
            self.target = target;
            self.skills = 0.0;
        }
        let goals = (0..world.fighters.len()).map(|i| Reading::of(world, i));
        let goals: Vec<_> = goals.collect();
        for _ in 0..ticks {
            self.open = self.open.map(|t| t.saturating_add(1));
            for (reading, goal) in self.readings.iter_mut().zip(&goals) {
                reading.count(goal);
            }
            let Some(own) = own.filter(|_| self.is_on()) else {
                continue;
            };
            self.skills = (self.skills + 1.0).min(SLID_IN);
            for (i, (reading, f)) in self.readings.iter_mut().zip(&world.fighters).enumerate() {
                reading.look(is_far(own, f), target == Some(i));
            }
        }
    }

    /// The sprites in drawing order, in pixels of a screen of this size, and
    /// the text. `chests` has the place of each fighter's chest.
    pub fn draw(
        &self,
        world: &BattleWorld,
        player: usize,
        chests: &[Vec3],
        view_proj: Mat4,
        size: (u32, u32),
    ) -> (Vec<Sprite>, Vec<HudText>) {
        let (mut sprites, mut text) = (Vec::new(), Vec::new());
        let Some(own) = world.fighters.get(player).filter(|_| self.is_on()) else {
            return (sprites, text);
        };
        let Some(art) = &self.art else {
            let target = self.target.and_then(|t| world.fighters.get(t));
            text.extend(target.map(|t| plain_text(t, &self.readings[self.target.unwrap_or(0)])));
            return (sprites, text);
        };
        let mut enemies = 0;
        for (i, (f, &chest)) in world.fighters.iter().zip(chests).enumerate() {
            let Some(reading) = self.readings.get(i).filter(|_| i != player && !f.is_away()) else {
                continue;
            };
            let Some(anchor) = anchor(chest, view_proj, size) else {
                continue;
            };
            let is_enemy = f.team != own.team;
            enemies += u32::from(is_enemy);
            let mut part = Part {
                art,
                sizes: &self.sizes,
                anchor,
                scale: hud::layout_scale(size),
                sprites: &mut sprites,
                text: &mut text,
            };
            let (is_far, is_target) = (is_far(own, f), self.target == Some(i));
            part.arrows(shown_frame(reading.arrows), is_enemy, is_far);
            if !is_far {
                part.name(&f.name, reading.level);
                part.number(&art.health, reading.health, is_target);
                part.number(&art.ki, reading.ki, is_target);
                if is_target {
                    part.skills(f, shown_frame(self.skills));
                }
            }
        }
        let start = sprites.len();
        let pose = Pose::at(enemies as f32);
        art.ems
            .draw(art.enemy_count, &pose, &self.sizes, &mut sprites);
        for corner in sprites[start..].iter_mut().flat_map(|s| &mut s.corners) {
            *corner = hud::to_screen(*corner, Side::Left, size);
        }
        sort_sprites(&mut sprites);
        (sprites, text)
    }
}

/// The game draws its sprites one frame behind their counter.
fn shown_frame(counter: f32) -> f32 {
    (counter - 1.0).max(0.0)
}

fn is_far(own: &Fighter, other: &Fighter) -> bool {
    own.position.distance(other.position) > FAR_DISTANCE
}

/// Where a fighter is on the screen, unless it is out of view (0x1401e2410).
fn anchor(chest: Vec3, view_proj: Mat4, (width, height): (u32, u32)) -> Option<Anchor> {
    let clip = view_proj * chest.extend(1.0);
    if clip.w <= NEAR_PLANE {
        return None;
    }
    let share = Vec2::new(clip.x / clip.w + 1.0, 1.0 - clip.y / clip.w) / 2.0;
    let seen = -OUTSIDE..=1.0 + OUTSIDE;
    let depth = 1.0 - NEAR_PLANE / clip.w;
    (seen.contains(&share.x) && seen.contains(&share.y)).then(|| Anchor {
        place: share * Vec2::new(width as f32, height as f32),
        frame: ((depth - 0.985) * 100.0).clamp(0.0, 1.0) * 100.0,
    })
}

/// Draws the parts around one fighter.
struct Part<'a> {
    art: &'a ScouterArt,
    sizes: &'a [[u32; 2]],
    anchor: Anchor,
    /// Pixels of the screen for one of the game's layout.
    scale: f32,
    sprites: &'a mut Vec<Sprite>,
    text: &'a mut Vec<HudText>,
}

impl Part<'_> {
    /// Where a node puts itself, in the game's layout.
    fn offset(&self, node: usize, frame: f32) -> Vec2 {
        let ([x, y, _], _) = self.art.ems.place(node, frame);
        Vec2::new(x, y)
    }

    /// How much a node grows what is placed with it.
    fn grow(&self, node: usize) -> Vec2 {
        self.art.ems.motion(node, SIZE_FRAME).0.into()
    }

    /// Draws a node's tree at `offset` from the fighter, `grow` times as large.
    /// The node's own place does not grow: the small ki digits stay clear of
    /// the health, and the arrows slide the whole way (`orig/scouter.mkv`).
    fn draw(&mut self, node: usize, pose: &Pose, offset: Vec2, grow: Vec2, degrees: f32) {
        let start = self.sprites.len();
        let pose = Pose {
            scale: grow.to_array(),
            ..*pose
        };
        self.art.ems.draw(node, &pose, self.sizes, self.sprites);
        let turn = Vec2::from_angle(degrees.to_radians());
        for corner in self.sprites[start..]
            .iter_mut()
            .flat_map(|s| &mut s.corners)
        {
            let place = offset + turn.rotate(Vec2::from(*corner));
            *corner = (self.anchor.place + place * self.scale).to_array();
        }
    }

    /// Writes a line where a text node of the layout is. `None` without the node.
    fn write(&mut self, node: usize, frame: f32, offset: Vec2, align: Align, line: &str) {
        let mut rect = Vec::new();
        self.art
            .ems
            .draw(node, &Pose::at(frame), self.sizes, &mut rect);
        let Some(rect) = rect.first() else { return };
        let [[left, top], [right, _], [_, bottom], _] = rect.corners;
        let x = match align {
            Align::Left => left,
            Align::Center => (left + right) / 2.0,
            Align::Right => right,
        };
        let place = offset + Vec2::new(x, (top + bottom) / 2.0);
        let place = self.anchor.place / self.scale + place;
        let [r, g, b] = YELLOW;
        self.text.push(HudText {
            place: HudPlace::Layout {
                side: Side::Left,
                x: place.x,
                y: place.y,
                align,
            },
            lines: vec![line.to_owned()],
            size: (bottom - top) * FONT_PER_HEIGHT,
            color: [r, g, b, rect.colors[0][3]],
            has_outline: false,
            max_width: None,
            accent: None,
        });
    }

    fn arrows(&mut self, frame: f32, is_enemy: bool, is_far: bool) {
        let node = if is_enemy {
            self.art.arrow_enemy
        } else {
            self.art.arrow_ally
        };
        let at = self.anchor.frame;
        let [left, below, right] = self.art.arrow_places;
        // The one below gives its size to all.
        let grow = self.grow(below);
        for place in [left, below, right] {
            if place == below && is_far {
                continue;
            }
            let degrees = self.art.ems.motion(place, SIZE_FRAME).1;
            self.draw(
                node,
                &Pose::at(frame),
                self.offset(place, at),
                grow,
                degrees,
            );
        }
    }

    fn name(&mut self, name: &str, level: f32) {
        let offset = self.offset(self.art.name_place, self.anchor.frame);
        self.draw(self.art.name, &Pose::default(), offset, Vec2::ONE, 0.0);
        for (node, digit) in self.art.level.into_iter().zip(digits(level)) {
            self.draw(node, &Pose::at(digit), offset, Vec2::ONE, 0.0);
        }
        let place = offset + NAME_OFFSET;
        self.write(self.art.name_text, 0.0, place, Align::Center, name);
    }

    fn number(&mut self, number: &Digits, value: f32, is_target: bool) {
        let place = if is_target {
            number.place
        } else {
            number.small_place
        };
        let at = self.anchor.frame;
        let offset = self.offset(self.art.numbers_place, at) + self.offset(place, DIGITS_FRAME);
        let grow = self.grow(place);
        for (node, digit) in number.nodes.into_iter().zip(digits(value)) {
            self.draw(node, &Pose::at(digit), offset, grow, 0.0);
        }
    }

    fn skills(&mut self, f: &Fighter, frame: f32) {
        let base = self.offset(self.art.skills_place, self.anchor.frame);
        for (&place, slot) in self.art.skill_places.iter().zip(ROWS) {
            let offset = base + self.offset(place, 0.0);
            self.draw(self.art.skill, &Pose::at(frame), offset, Vec2::ONE, 0.0);
            let place = offset + SKILL_NAME_OFFSET;
            let name = skill_name(f, slot);
            self.write(self.art.skill_text, frame, place, Align::Right, name);
        }
    }
}

/// The digits of a number, ones first.
fn digits(value: f32) -> impl Iterator<Item = f32> {
    let powers = std::iter::successors(Some(1), |p| Some(p * 10));
    powers
        .map(move |p: u32| (value as u32 / p % 10) as f32)
        .take(6)
}

fn skill_name(f: &Fighter, slot: usize) -> &str {
    let skill = f.mob_action.bac().skill_info[slot].as_ref();
    skill.map_or("---", |s| s.name.as_str())
}

/// The readings for when the art is missing.
fn plain_text(f: &Fighter, reading: &Reading) -> HudText {
    let mut lines = vec![
        format!("LV. {:.0}", reading.level.floor()),
        f.name.to_string(),
        format!("HP {:06.0}", reading.health.floor()),
        format!("KI {:06.0}", reading.ki.floor()),
    ];
    lines.extend(ROWS.map(|slot| skill_name(f, slot).to_owned()));
    let [r, g, b] = YELLOW;
    HudText {
        place: HudPlace::Layout {
            side: Side::Left,
            x: 40.0,
            y: 340.0,
            align: Align::Left,
        },
        lines,
        size: hud::NAME_SIZE,
        color: [r, g, b, 1.0],
        has_outline: true,
        max_width: None,
        accent: None,
    }
}

#[cfg(test)]
mod tests {
    use toki_sim::PlayerInput;
    use toki_sim::input::pad;

    use super::*;

    const SIZE: (u32, u32) = (1280, 720);

    fn view_proj() -> Mat4 {
        let eye = Vec3::new(0.0, 1.0, -10.0);
        let view = glam::camera::lh::view::look_at_mat4(eye, Vec3::Y, Vec3::Y);
        glam::camera::lh::proj::directx::perspective(0.5, 16.0 / 9.0, 0.25, 6000.0) * view
    }

    struct Battle {
        world: BattleWorld,
        hud: ScouterHud,
    }

    impl Battle {
        fn new() -> Self {
            Self {
                world: BattleWorld::new_training_arena(),
                hud: ScouterHud::default(),
            }
        }

        fn run(&mut self, buttons: u32, ticks: u32) -> bool {
            for _ in 0..ticks {
                let input = PlayerInput {
                    buttons,
                    ..PlayerInput::default()
                };
                self.world.step(&[input, PlayerInput::default()]);
                self.hud.update(&self.world, 0);
            }
            self.hud.is_on()
        }

        fn lines(&self) -> Vec<String> {
            let chests: Vec<_> = self.world.fighters.iter().map(|f| f.position).collect();
            let (_, text) = self.hud.draw(&self.world, 0, &chests, view_proj(), SIZE);
            text.into_iter().flat_map(|t| t.lines).collect()
        }
    }

    #[test]
    fn it_reads_the_target_after_a_moment() {
        let mut b = Battle::new();
        assert!(!b.run(0, 5));
        assert!(!b.run(pad::DPAD_LEFT, OPENING - 1));
        assert!(b.lines().is_empty());
        assert!(b.run(0, 1));
        let lines = b.lines();
        let target = &b.world.fighters[1];
        assert_eq!(lines[0], "LV. 199");
        assert_eq!(lines[1], *target.name);
        let health = target.health * HEALTH_SHOWN;
        assert_eq!(lines[2], format!("HP {:06.0}", health.floor()));
        assert_eq!(lines[3], format!("KI {:06.0}", target.ki.floor()));
        assert_eq!(lines.len(), 4 + ROWS.len());

        assert!(!b.run(pad::DPAD_LEFT, 1));
        assert!(b.lines().is_empty());
    }

    #[test]
    fn numbers_run_down_after_a_hit_and_also_while_it_is_closed() {
        let mut b = Battle::new();
        b.run(0, 5);
        b.run(pad::DPAD_LEFT, 1);
        b.run(0, OPENING);
        let health = |b: &Battle| b.lines()[2].clone();
        let before = health(&b);
        let target = &mut b.world.fighters[1];
        target.health /= 2.0;
        let after = format!("HP {:06.0}", (target.health * HEALTH_SHOWN).floor());
        b.run(0, 1);
        assert!(health(&b) != before && health(&b) != after);
        b.run(0, 150);
        assert_eq!(health(&b), after);

        b.run(pad::DPAD_LEFT, 1);
        b.world.fighters[1].health /= 2.0;
        let after = b.world.fighters[1].health * HEALTH_SHOWN;
        b.run(0, 150);
        b.run(pad::DPAD_LEFT, 1);
        b.run(0, OPENING);
        assert_eq!(health(&b), format!("HP {:06.0}", after.floor()));
    }

    #[test]
    fn numbers_run_to_their_value() {
        let mut shown = 0.0;
        count(&mut shown, 1000.0);
        assert_eq!(shown, 100.0);
        shown = 995.0;
        count(&mut shown, 1000.0);
        assert_eq!(shown, 996.0);
        shown = 1000.4;
        count(&mut shown, 1000.0);
        assert_eq!(shown, 1000.0);
        shown = 1005.0;
        count(&mut shown, 1000.0);
        assert_eq!(shown, 1004.0);
        assert_eq!(
            digits(44_100.0).collect::<Vec<_>>(),
            [0.0, 0.0, 1.0, 4.0, 4.0, 0.0]
        );
    }

    #[test]
    fn parts_move_in_with_the_distance() {
        let middle = Vec2::new(640.0, 360.0);
        // The picture of the game with Vegeta, about 12 metres away.
        let near = anchor(Vec3::new(0.0, 1.0, 2.0), view_proj(), SIZE).unwrap();
        assert!(near.place.distance(middle) < 0.1);
        assert!((near.frame - 66.7).abs() < 0.1, "{}", near.frame);
        let far = anchor(Vec3::new(0.0, 1.0, 60.0), view_proj(), SIZE).unwrap();
        assert_eq!(far.frame, 100.0);
        assert_eq!(anchor(Vec3::new(0.0, 1.0, -20.0), view_proj(), SIZE), None);
        assert_eq!(anchor(Vec3::new(30.0, 1.0, 2.0), view_proj(), SIZE), None);
    }

    #[test]
    fn arrows_leave_a_fighter_who_is_no_longer_the_target() {
        let world = BattleWorld::new_training_arena();
        let mut reading = Reading::of(&world, 1);
        let mut run = |ticks: u32, is_target| {
            for _ in 0..ticks {
                reading.look(false, is_target);
            }
            reading.arrows
        };
        assert_eq!(run(10, false), 0.0);
        assert_eq!(run(10, true), 10.0);
        assert_eq!(run(90, true), SLID_IN);
        assert_eq!(run(1, false), ARROWS_LEAVE);
        assert_eq!(run(50, false), ARROWS_GONE);
        assert_eq!(run(1, false), 0.0);
    }
}

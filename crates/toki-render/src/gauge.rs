//! The fighters' health, ki and stamina bars and the portrait, drawn with the game's own art.
//!
//! `GAUGE.ems` holds the bars as sprite trees whose frame is the length of the
//! bar. This picks the frames the way the game does and adds the exact numbers
//! as text. Nothing here is part of the simulation: it follows the battle's
//! ticks and only remembers what an effect needs to play.
//!
//! The rules are read from `DBXV2.exe`, because the decomp does not have them:
//! the health gauge (0x1401e8e60, 0x1401e7590) and the ki and stamina gauge
//! (0x1401e6c00 to 0x1401e86d0), and the portrait (0x1401bc3e0, 0x1401e6400,
//! 0x1401e40d0), the status icon (0x1401e7160, 0x1401e4cf0), and the name of a
//! Super Soul (0x1401e6d10, 0x1401e7718).

use std::collections::HashMap;
use std::ops::Range;

use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Blend, Ems, Pose, Sprite, sort_sprites};
use toki_formats::hci::CharaImages;
use toki_sim::forms::kind;
use toki_sim::super_soul::{SoulIcon, SoulState};
use toki_sim::{BattleWorld, Fighter};

use crate::hud::{self, Align, HudPlace, HudText, Side};

/// Health in one bar; a fighter with more has bars behind the first.
const HEALTH_PER_BAR: f32 = 1000.0;
/// The bars' colours: 0 for full health, then these in turn.
const BAR_COLORS: i32 = 9;
/// The longest a health bar, and a ki or stamina bar, gets.
const FULL_LENGTH: f32 = 100.0;
const FULL_SEGMENTS: f32 = 150.0;
/// Ki or stamina in one segment, and the frames it takes up.
const SEGMENT: f32 = 100.0;
const SEGMENT_LENGTH: f32 = 10.0;
/// The bar flashes red up to this share of the health.
const PINCH: f32 = 0.25;

/// Ticks that lost health stays marked after the last hit.
const TRAIL_TICKS: f32 = 120.0;
/// Health that a hit takes at least. What goes slower than this in every frame,
/// like the drain of a form, neither flashes nor stays marked.
const HIT_MINIMUM: f32 = 1.0;
/// Ticks between two pictures at 15 a second. After a longer pause, a small
/// hit must not pass for a drain.
const LONGEST_FRAME: f32 = 4.0;
/// The frames between which a gauge stays, once it has slid in.
const INOUT_IN: f32 = 5.0;
const INOUT_OUT: f32 = 50.0;

/// More ticks than this since the last picture, and the bars start afresh.
const LONGEST_GAP: u64 = 120;
/// The texture whose red is the portrait's shape, and the portrait's width.
const PORTRAIT_MASK: usize = 2;
const PORTRAIT_WIDTH: f32 = 256.0;

/// The layout has the status icons in a row: of a transformation, of a timed
/// buff, of a Super Soul, of poison and of slowness. Each moves up to the first
/// free place.
const ICON_SHIFT: f32 = -26.0;
/// The picture of a timed buff in the icons' texture.
const BUFF_ICON: f32 = 7.0;
/// The picture of a transformation.
const FORM_ICON: f32 = 4.0;
/// Those of poison and slowness, which have the fourth and fifth place in the
/// layout.
const POISON_ICON: f32 = 0.0;
const SLOW_ICON: f32 = 2.0;
/// The layout's place for each kind of icon.
const FORM_PLACE: usize = 0;
const BUFF_PLACE: usize = 1;
const SOUL_PLACE: usize = 2;
const POISON_PLACE: usize = 3;
const SLOW_PLACE: usize = 4;
/// The frames in which an icon appears, and those in which it goes.
const ICON_SHOWN: f32 = 10.0;
const ICON_GOES: f32 = 100.0;
const ICON_GONE: f32 = 110.0;
/// It blinks while less time than this is left.
const ICON_BLINKS: f32 = 180.0;

/// When a Super Soul starts, its name slides in. From [`NAME_IN`] on it stands
/// still at frame [`NAME_STANDS`], until it goes after [`NAME_TICKS`].
const NAME_IN: u32 = 50;
const NAME_STANDS: u32 = 100;
const NAME_TICKS: u32 = 300;
/// `BHD_MSG_00_003` of the game's `quest_btlhud_en.msg`, and the name's colour.
const SOUL_TEXT: &str = "Super Soul activated! ";
/// The same of `BHD_MSG_00_007`, after the name of a skill.
const CHARGED_TEXT: &str = " Charged!";
/// Measured against a recording of the game.
const NOTICE_SIZE: f32 = 18.0;
const SOUL_COLOR: [f32; 4] = [1.0, 1.0, 0.0, 1.0];

/// Pixels between a bar and the number beside it.
const NUMBER_GAP: f32 = 6.0;

/// The gauges' layout and textures from the game's files.
#[derive(Debug, Clone)]
pub struct GaugeArt {
    pub ems: Ems,
    pub textures: Vec<RgbaImage>,
    /// The textures with the portraits of the fighters, by the fighter's id and
    /// the kind of its transformation ([`toki_sim::forms::Form::kind`]).
    portraits: HashMap<(u32, Option<i16>), usize>,
    sides: [Nodes; 2],
    /// None if the layout has no gauges for allies.
    allies: Option<AllyNodes>,
    flash: usize,
}

/// The small gauges of the player's allies, which only show their health.
#[derive(Debug, Clone)]
struct AllyNodes {
    health: usize,
    name: usize,
    pinch: usize,
    ko: usize,
    /// The place of each ally's gauge, for so many allies.
    bases: [usize; 5],
    icons: IconNodes,
}

/// The trees of one fighter's gauges.
#[derive(Debug, Clone)]
struct Nodes {
    plate: usize,
    name: usize,
    health: usize,
    /// The next bar, dimmed, behind the first one.
    health_below: usize,
    /// Health lost to the last hits.
    trail: usize,
    /// Glow around the plate; the target has none.
    pinch: Option<usize>,
    /// Two nodes whose places add up to the middle of the portrait. The game
    /// shows none for the target.
    portrait: Option<[usize; 2]>,
    ko: usize,
    inout: usize,
    ki: SegmentNodes,
    /// In place of `ki` in the second stage of "The Power to Overcome".
    ki_boost: SegmentNodes,
    stamina: SegmentNodes,
    broken: usize,
    break_in: usize,
    break_out: usize,
    /// The icons of what the fighter is under.
    icons: IconNodes,
    /// The name of the fighter's Super Soul.
    notice: NoticeNodes,
}

impl Nodes {
    /// The ki bar turns teal for the kinds 0x28 and 0x29 (0x140120850, tables 0x141489390 and
    /// 0x1414893a8).
    fn ki_of(&self, form: Option<i16>) -> &SegmentNodes {
        match form {
            Some(kind::OVERCOME_TIMED..=kind::OVERCOME_LAST) => &self.ki_boost,
            _ => &self.ki,
        }
    }
}

#[derive(Debug, Clone)]
struct IconNodes {
    buff: usize,
    form: usize,
    soul: usize,
    poison: usize,
    slow: usize,
    /// Two nodes whose places add up to that of the first icon.
    base: [usize; 2],
    blink: usize,
}

#[derive(Debug, Clone)]
struct NoticeNodes {
    plate: usize,
    text: usize,
    /// Two nodes whose places add up to that of the box.
    base: [usize; 2],
}

#[derive(Debug, Clone)]
struct SegmentNodes {
    plate: usize,
    /// All of it, dimmed, and the full segments over it.
    dim: usize,
    full: usize,
    /// Plays where a segment fills up; `gain_place` has the places.
    gain: usize,
    gain_place: usize,
}

impl GaugeArt {
    /// The files in `data1.cpk`. The first `.emb` lacks textures that the
    /// layout uses; those with a language have all.
    pub const PATHS: [&'static str; 2] =
        ["data/ui/sprite/GAUGE.ems", "data/ui/sprite/GAUGE_en.emb"];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse(ems: &[u8], emb: &[u8]) -> Result<Self, String> {
        let ems = Ems::parse(ems).map_err(|e| format!("{}: {e}", Self::PATHS[0]))?;
        let failed = |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[1]);
        let textures = Emb::parse(emb).map_err(failed)?.entries;
        let textures = textures.iter().map(|t| decode_dds(&t.data));
        let textures = textures.collect::<Result<_, _>>().map_err(failed)?;
        Self::new(ems, textures)
    }

    pub fn new(ems: Ems, textures: Vec<RgbaImage>) -> Result<Self, String> {
        let find = |name: &str| {
            ems.find(name)
                .ok_or_else(|| format!("{}: no node {name}", Self::PATHS[0]))
        };
        let segments = |side: &str, kind: &str| {
            let node = |end: &str| find(&format!("{side}_{kind}{end}"));
            Ok::<_, String>(SegmentNodes {
                plate: node("_PLT")?,
                dim: node("2")?,
                full: node("")?,
                gain: node("_MAX")?,
                gain_place: find(&format!("{side}_BASE_{kind}_MAX"))?,
            })
        };
        let icon = |base: &str, place: &str| {
            Ok::<_, String>(IconNodes {
                form: find("STATES_1")?,
                buff: find("STATES_2")?,
                soul: find("STATES_3")?,
                poison: find("STATES_4")?,
                slow: find("STATES_5")?,
                base: [find(base)?, find(place)?],
                blink: find("STATES_BASE_blink")?,
            })
        };
        let notice = |own: bool| {
            let [plate, text, base, place] = if own {
                ["CHAT_NOTICE", "SYS_CHAT", "OWN_BASE", "OWN_BASE_CHAT"]
            } else {
                ["CHAT_NOTICE_2P", "SYS_CHAT_2P", "2P_BASE", "2P_BASE_CHAT"]
            };
            Ok::<_, String>(NoticeNodes {
                plate: find(plate)?,
                text: find(text)?,
                base: [find(base)?, find(place)?],
            })
        };
        let side = |side: &str, inout: &str, breaks: &str, boost: &str| {
            let node = |end: &str| find(&format!("{side}_{end}"));
            let ki = segments(side, "MP")?;
            Ok::<_, String>(Nodes {
                plate: node("PLT")?,
                name: find(&format!("SYS_{side}_NAME"))?,
                health: node("HP")?,
                health_below: node("HP_GRAY")?,
                trail: node("DM_BACK")?,
                pinch: node("PINCH").ok(),
                portrait: node("BASE").and_then(|n| Ok([n, node("MASK")?])).ok(),
                ko: node("KO")?,
                inout: find(inout)?,
                ki_boost: SegmentNodes {
                    dim: find(&format!("{boost}_MP2"))?,
                    full: find(&format!("{boost}_MP"))?,
                    gain: find(&format!("{boost}_MP_MAX"))?,
                    ..ki.clone()
                },
                ki,
                stamina: segments(side, "GP")?,
                broken: node("GP_BREAK")?,
                break_in: find(&format!("{breaks}_BREAK_IN"))?,
                break_out: find(&format!("{breaks}_BREAK_OUT"))?,
                icons: match side {
                    "OWN" => icon("OWN_BASE", "STATES_BASE_OWN")?,
                    _ => icon("2P_BASE", "STATES_BASE_2P")?,
                },
                notice: notice(side == "OWN")?,
            })
        };
        let allies = || {
            let base = |number: u32| find(&format!("FRI_BASE{number}"));
            Ok::<_, String>(AllyNodes {
                health: find("FRI_HP")?,
                name: find("SYS_FRI_NAME")?,
                pinch: find("FRI_PINCH")?,
                ko: find("FRI_KO")?,
                bases: [base(1)?, base(2)?, base(3)?, base(4)?, base(5)?],
                icons: icon("FRI_BASE1", "STATES_BASE_FRI")?,
            })
        };
        Ok(Self {
            allies: allies().ok(),
            sides: [
                side("OWN", "BASE_L_INOUT", "OWN", "BOOST")?,
                side("TAR", "BASE_R_INOUT", "REV", "TAR_BOOST")?,
            ],
            flash: find("HP_FLASH")?,
            ems,
            textures,
            portraits: HashMap::new(),
        })
    }

    /// Adds the picture of a fighter in the shape that the game gives it.
    ///
    /// The game multiplies the picture's alpha with the shape while it draws
    /// (`CARROT_T2_MUV_C_PT_SRT`). Both have the same size, so doing it
    /// beforehand looks the same.
    pub fn set_portrait(&mut self, fighter: u32, form: Option<i16>, image: RgbaImage) {
        let Some(mask) = self.textures.get(PORTRAIT_MASK) else {
            return;
        };
        let image = cut_out(image, mask);
        self.portraits.insert((fighter, form), self.textures.len());
        self.textures.push(image);
    }

    /// Reads the pictures of a fighter from its character's `.emb` and adds
    /// them: that of its costume, and those that it has for its
    /// transformations, `forms`.
    ///
    /// Created characters have no picture: the game renders them instead, see
    /// `portrait.rs`.
    pub fn read_portrait(
        &mut self,
        fighter: u32,
        images: &CharaImages,
        (chara, costume): (u32, u32),
        forms: impl IntoIterator<Item = i16>,
        emb: &[u8],
    ) -> Result<(), String> {
        let failed = |e: toki_formats::FormatError| e.to_string();
        let entries = Emb::parse(emb).map_err(failed)?.entries;
        let usual = images.image(chara, costume, -1);
        let forms = forms.into_iter().map(|kind| {
            let image = images.image(chara, costume, i32::from(kind));
            (Some(kind), image)
        });
        let forms = forms.filter(|&(_, image)| image != usual);
        for (form, image) in [(None, usual)].into_iter().chain(forms) {
            let entry = entries
                .get(image)
                .ok_or_else(|| format!("no picture {image}"))?;
            self.set_portrait(fighter, form, decode_dds(&entry.data).map_err(failed)?);
        }
        Ok(())
    }

    pub fn texture_sizes(&self) -> Vec<[u32; 2]> {
        self.textures.iter().map(|t| [t.width, t.height]).collect()
    }
}

/// A picture in the shape that the red of `mask` gives it.
pub(crate) fn cut_out(mut image: RgbaImage, mask: &RgbaImage) -> RgbaImage {
    image.mips.truncate(1);
    let (pixels, _) = image.mips[0].as_chunks_mut::<4>();
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let place = (i as u32 % image.width, i as u32 / image.width);
        let shape = shape_at(mask, place, (image.width, image.height));
        pixel[3] = (f32::from(pixel[3]) * shape / 255.0).round() as u8;
    }
    image
}

/// The mask at a pixel of a picture of `size` pixels, which can be larger.
fn shape_at(mask: &RgbaImage, (x, y): (u32, u32), (width, height): (u32, u32)) -> f32 {
    let near = |at: u32, of: u32, count: u32| {
        let at = (at as f32 + 0.5) * count as f32 / of as f32 - 0.5;
        let first = at.floor().max(0.0);
        let next = (first as u32 + 1).min(count - 1);
        (first as u32, next, (at - first).clamp(0.0, 1.0))
    };
    let (left, right, x) = near(x, width, mask.width);
    let (top, bottom, y) = near(y, height, mask.height);
    let at = |x: u32, y: u32| f32::from(mask.mips[0][((y * mask.width + x) * 4) as usize]);
    let row = |y: u32| at(left, y) * (1.0 - x) + at(right, y) * x;
    row(top) * (1.0 - y) + row(bottom) * y
}

/// What the bars show of a fighter.
#[derive(Debug, Clone, PartialEq)]
struct Values {
    fighter: u32,
    name: String,
    health: f32,
    max_health: f32,
    ki: f32,
    max_ki: f32,
    stamina: f32,
    max_stamina: f32,
    broken: bool,
    /// Ticks until the buffs end, if there are any.
    buff: Option<f32>,
    /// The kind of transformation it is in.
    form: Option<i16>,
    soul: Option<SoulIcon>,
    /// What has started, and the ticks since then.
    notice: Option<(Notice, u32)>,
    is_poisoned: bool,
    is_slowed: bool,
}

/// What the box below the gauges tells.
#[derive(Debug, Clone, PartialEq)]
enum Notice {
    /// The Super Soul of this name works.
    Soul(String),
    /// The skill of this name can be used again.
    Charged(String),
}

impl Notice {
    /// The newer one of those that the fighter has, and its ticks.
    fn of(f: &Fighter) -> Option<(Self, u32)> {
        let soul = f.super_soul().and_then(SoulState::shown_name);
        let soul = soul.map(|(name, ticks)| (Self::Soul(name.to_owned()), ticks));
        // The game says it of players only (`MainSystem`'s frame).
        let skill = f.recharged_skill().filter(|_| f.ai.is_none());
        let skill = skill.map(|(name, ticks)| (Self::Charged(name.to_owned()), ticks));
        soul.into_iter()
            .chain(skill)
            .min_by_key(|(_, ticks)| *ticks)
    }

    /// The text, and which of its letters are the name.
    fn text(&self) -> (String, Range<usize>) {
        let (text, name, from) = match self {
            Self::Soul(name) => (
                format!("{SOUL_TEXT}{name}"),
                name,
                SOUL_TEXT.chars().count(),
            ),
            Self::Charged(name) => (format!("{name}{CHARGED_TEXT}"), name, 0),
        };
        (text, from..from + name.chars().count())
    }
}

impl Values {
    fn of(f: &Fighter) -> Self {
        let soul = f.super_soul();
        Self {
            fighter: f.id,
            name: f.name.to_string(),
            health: f.health.max(0.0),
            max_health: f.max_health.max(0.0),
            ki: f.ki,
            max_ki: f.max_ki,
            stamina: f.stamina,
            max_stamina: f.max_stamina,
            broken: f.stats.is_stamina_broken(),
            buff: f.buffs().map(|b| b.frames_left()),
            form: f.form().map(|f| f.kind()),
            soul: soul.and_then(SoulState::icon),
            notice: Notice::of(f),
            is_poisoned: f.statuses.is_poisoned(),
            is_slowed: f.statuses.is_slowed(),
        }
    }
}

/// An effect that plays once: the ticks since it began.
type Effect = Option<f32>;

/// Moves an effect on, and drops it after its last frame.
fn advance(effect: &mut Effect, ticks: f32, frames: i32) {
    *effect = effect.map(|t| t + ticks).filter(|t| *t < frames as f32);
}

/// The full segments of a ki or stamina bar, and the effect of a new one.
#[derive(Debug, Clone, Default)]
struct Segments {
    full: i32,
    gain: Effect,
}

impl Segments {
    fn new(value: f32) -> Self {
        Self {
            full: full_segments(value),
            gain: None,
        }
    }

    fn update(&mut self, value: f32, quiet: bool) {
        let full = full_segments(value);
        if full > self.full && !quiet {
            self.gain = Some(0.0);
        } else if full < self.full {
            self.gain = None;
        }
        self.full = full;
    }
}

/// The icon of something that lasts for a while.
#[derive(Debug, Clone, Default)]
struct Icon {
    /// Where it is between coming and going; `None` while it does not show.
    frame: Option<f32>,
    /// Ticks since it began to blink.
    blink: Option<f32>,
}

impl Icon {
    fn update(&mut self, ticks: f32, left: Option<f32>) {
        let Some(left) = left else {
            self.blink = None;
            self.frame = self
                .frame
                .map(|f| f.max(ICON_GOES) + ticks)
                .filter(|f| *f < ICON_GONE);
            return;
        };
        let shows = self.frame.filter(|f| *f < ICON_GOES);
        self.frame = Some(shows.map_or(0.0, |f| (f + ticks).min(ICON_SHOWN)));
        self.blink = (left < ICON_BLINKS).then(|| self.blink.map_or(0.0, |b| b + ticks));
    }
}

/// One fighter's gauges on the screen.
#[derive(Debug, Clone)]
struct Gauge {
    side: Side,
    fighter: usize,
    values: Values,
    /// Health before the last hits, and the ticks until the mark goes.
    trail: f32,
    trail_ticks: f32,
    /// The bar turns white for a moment when hit.
    flash: Effect,
    ki: Segments,
    stamina: Segments,
    break_in: Effect,
    break_out: Effect,
    icons: Icons,
    /// Ticks since the fighter was knocked out.
    ko: f32,
    /// Frame of the sliding in and out.
    inout: f32,
    leaving: bool,
    clock: f32,
}

/// Where the box with the name of a Super Soul is.
fn notice_place(art: &GaugeArt, nodes: &NoticeNodes) -> [f32; 2] {
    let [a, b] = nodes.base.map(|node| art.ems.place(node, 0.0).0);
    [a[0] + b[0], a[1] + b[1]]
}

/// The frames of a health bar.
#[derive(Debug, Clone, Copy, PartialEq)]
struct HealthBar {
    /// Frame of the first bar, 0 to the whole length.
    frame: f32,
    /// Bars behind the first one.
    below: i32,
    color: i32,
}

/// Rounds like the game: half up.
fn round(v: f32) -> f32 {
    (v + 0.5).floor()
}

/// The length of a health bar. Up to one bar of health it depends on how much.
fn health_length(max: f32) -> f32 {
    if max >= HEALTH_PER_BAR {
        return FULL_LENGTH;
    }
    let share = (max - 200.0) / (HEALTH_PER_BAR - 200.0);
    100.0 / 3.0 + round((share * 200.0 / 3.0).clamp(0.0, 200.0 / 3.0))
}

fn health_bar(health: f32, max: f32) -> HealthBar {
    let length = health_length(max);
    let mut below = (health / HEALTH_PER_BAR).floor() as i32;
    let mut rest = health % HEALTH_PER_BAR;
    if rest == 0.0 && health > 0.0 {
        rest = HEALTH_PER_BAR.min(max);
        below -= 1;
    }
    let frame = if health <= 0.0 {
        0.0
    } else {
        let share = rest / HEALTH_PER_BAR.min(max.max(1.0));
        round((share * length).clamp(1.0, length))
    };
    HealthBar {
        frame,
        below: below.max(0),
        color: if health >= max {
            0
        } else {
            bar_color(below.max(0))
        },
    }
}

fn bar_color(below: i32) -> i32 {
    below % BAR_COLORS + 1
}

/// The colour of the bar behind one with `below` bars behind it.
fn color_below(below: i32) -> i32 {
    bar_color(below - 1 + BAR_COLORS)
}

/// Frame of a ki or stamina bar (0x1401e3fc0); `None` for a bar without any.
fn segment_frame(value: f32, max: f32, longest: f32) -> Option<f32> {
    if max <= 0.0 {
        return None;
    }
    if value <= 0.0 {
        return Some(0.0);
    }
    Some(round(value.max(1.0).min(longest)))
}

fn full_segments(value: f32) -> i32 {
    (value / SEGMENT).floor().max(0.0) as i32
}

/// The icons of what a fighter is under.
#[derive(Debug, Clone, Default)]
struct Icons {
    buff: Icon,
    form: Icon,
    soul: Icon,
    soul_picture: f32,
    poison: Icon,
    slow: Icon,
}

impl Icons {
    fn update(&mut self, ticks: f32, new: &Values) {
        self.buff.update(ticks, new.buff);
        // Nothing shows when it ends.
        self.form.update(ticks, new.form.map(|_| f32::INFINITY));
        let left = new.soul.map(|s| s.frames_left.unwrap_or(f32::INFINITY));
        self.soul.update(ticks, left);
        if let Some(soul) = new.soul {
            self.soul_picture = soul.picture as f32;
        }
        let endless = |on: bool| on.then_some(f32::INFINITY);
        self.poison.update(ticks, endless(new.is_poisoned));
        self.slow.update(ticks, endless(new.is_slowed));
    }

    /// What to draw where. `base` is the node of the gauge's place.
    fn drawn(&self, art: &GaugeArt, nodes: &IconNodes, base: usize) -> Vec<(usize, Pose)> {
        let places = [base, nodes.base[1]].map(|node| art.ems.place(node, 0.0).0);
        let blinks = art.ems.frame_count(nodes.blink).max(1) as f32;
        let blink = |ticks| art.ems.place(nodes.blink, ticks % blinks).1;
        let mut place = 0;
        let mut out = Vec::new();
        for (icon, node, picture, own_place) in [
            (&self.form, nodes.form, FORM_ICON, FORM_PLACE),
            (&self.buff, nodes.buff, BUFF_ICON, BUFF_PLACE),
            (&self.soul, nodes.soul, self.soul_picture, SOUL_PLACE),
            (&self.poison, nodes.poison, POISON_ICON, POISON_PLACE),
            (&self.slow, nodes.slow, SLOW_ICON, SLOW_PLACE),
        ] {
            let Some(frame) = icon.frame else { continue };
            let shift = ICON_SHIFT * (own_place - place) as f32;
            place += 1;
            out.push((
                node,
                Pose {
                    cell_frame: Some(picture),
                    offset: [
                        places[0][0] + places[1][0] + shift,
                        places[0][1] + places[1][1],
                    ],
                    alpha: icon.blink.map_or(1.0, blink),
                    ..Pose::at(frame)
                },
            ));
        }
        out
    }
}

impl Gauge {
    fn new(side: Side, fighter: usize, values: Values) -> Self {
        Self {
            side,
            fighter,
            trail: values.health,
            trail_ticks: TRAIL_TICKS,
            flash: None,
            ki: Segments::new(values.ki),
            stamina: Segments::new(values.stamina),
            break_in: None,
            break_out: None,
            icons: Icons::default(),
            ko: 0.0,
            inout: 0.0,
            leaving: false,
            clock: 0.0,
            values,
        }
    }

    fn update(&mut self, art: &GaugeArt, ticks: f32, new: Values) {
        let frames = |node| art.ems.frame_count(node);
        let nodes = &art.sides[self.side as usize];
        self.clock += ticks;
        self.inout = if self.leaving {
            self.inout.max(INOUT_OUT) + ticks
        } else {
            (self.inout + ticks).min(INOUT_IN)
        };
        advance(&mut self.flash, ticks, frames(art.flash));
        advance(&mut self.ki.gain, ticks, frames(nodes.ki_of(new.form).gain));
        advance(&mut self.stamina.gain, ticks, frames(nodes.stamina.gain));
        advance(&mut self.break_in, ticks, frames(nodes.break_in));
        advance(&mut self.break_out, ticks, frames(nodes.break_out));

        // The game compares every frame; here a few ticks can lie between two.
        let frames_between = ticks.clamp(1.0, LONGEST_FRAME);
        let is_hit = self.values.health - new.health > HIT_MINIMUM * frames_between;
        if is_hit {
            self.flash = Some(0.0);
            self.trail_ticks = TRAIL_TICKS;
        }
        if self.trail - new.health <= HIT_MINIMUM {
            self.trail = new.health;
        } else if !is_hit {
            // This runs only while something is marked, and a drain doesn't
            // start it again: once it has run out, a drain leaves no mark.
            self.trail_ticks -= ticks;
            // The mark just goes. The exe also places the sprites `DAMAGE_1`
            // to `DAMAGE_3` over the lost span, but its drawing (0x1401e4cf0)
            // leaves them out.
            if self.trail_ticks < 0.0 {
                self.trail = new.health;
            }
        }
        self.ko = if new.health > 0.0 {
            0.0
        } else {
            self.ko + ticks
        };

        self.ki.update(new.ki, false);
        self.stamina.update(new.stamina, new.broken);
        if new.broken != self.values.broken {
            let began = Some(0.0);
            (self.break_in, self.break_out) = if new.broken {
                (began, None)
            } else {
                (None, began)
            };
        }
        self.icons.update(ticks, &new);
        self.values = new;
    }

    fn has_left(&self, art: &GaugeArt) -> bool {
        let inout = art.sides[self.side as usize].inout;
        self.inout >= art.ems.frame_count(inout) as f32
    }

    /// `pose` with the sliding in and out.
    fn slide(&self, art: &GaugeArt, pose: Pose) -> Pose {
        let inout = art.sides[self.side as usize].inout;
        let (place, alpha) = art.ems.place(inout, self.inout);
        Pose {
            offset: [pose.offset[0] + place[0], pose.offset[1] + place[1]],
            alpha: pose.alpha * alpha,
            ..pose
        }
    }

    /// The sprites, in no order and in the layout's pixels.
    fn sprites(&self, art: &GaugeArt, sizes: &[[u32; 2]]) -> Vec<Sprite> {
        let nodes = &art.sides[self.side as usize];
        let v = &self.values;
        let mut out = Vec::new();
        let mut draw = |node: usize, pose: Pose| {
            art.ems.draw(node, &self.slide(art, pose), sizes, &mut out);
        };

        let length = health_length(v.max_health);
        draw(nodes.plate, Pose::at(length));
        let bar = health_bar(v.health, v.max_health);
        let fade = self.flash.map_or([0.0; 4], |t| art.ems.fade(art.flash, t));
        let colored = |frame: f32, color: i32| Pose {
            cell_frame: Some(color as f32),
            fade,
            ..Pose::at(frame)
        };
        if bar.below > 0 {
            draw(nodes.health_below, colored(length, color_below(bar.below)));
        }
        if self.trail > v.health {
            draw(nodes.trail, Pose::at(self.trail_frame(self.trail)));
        }
        draw(nodes.health, colored(bar.frame, bar.color));
        if let Some(pinch) = nodes.pinch
            && v.health > 0.0
            && v.health <= v.max_health * PINCH
        {
            draw(
                pinch,
                Pose {
                    material_frame: Some(self.clock),
                    ..Pose::at(length)
                },
            );
        }
        if v.health <= 0.0 {
            draw(nodes.ko, Pose::at(self.ko));
        }

        for (nodes, segments, value, max) in [
            (nodes.ki_of(v.form), &self.ki, v.ki, v.max_ki),
            (&nodes.stamina, &self.stamina, v.stamina, v.max_stamina),
        ] {
            let is_broken = v.broken && std::ptr::eq(segments, &self.stamina);
            let per_frame = SEGMENT / SEGMENT_LENGTH;
            let Some(plate) = segment_frame(max / per_frame, max, FULL_SEGMENTS) else {
                continue;
            };
            draw(nodes.plate, Pose::at(plate));
            let filled = |value: f32| segment_frame(value / per_frame, max, plate).map(Pose::at);
            let all = if is_broken {
                art.sides[self.side as usize].broken
            } else {
                nodes.dim
            };
            if let Some(pose) = filled(value) {
                draw(all, pose);
            }
            if is_broken {
                continue;
            }
            if let Some(pose) = filled(segments.full as f32 * SEGMENT) {
                draw(nodes.full, pose);
            }
            if let Some(t) = segments.gain {
                let at = (segments.full - 1) as f32;
                let (place, _) = art.ems.place(nodes.gain_place, at);
                draw(
                    nodes.gain,
                    Pose {
                        offset: [place[0], place[1]],
                        ..Pose::at(t)
                    },
                );
            }
        }
        if let Some(t) = self.break_in {
            draw(nodes.break_in, Pose::at(t));
        }
        if let Some(t) = self.break_out {
            draw(nodes.break_out, Pose::at(t));
        }
        let place = nodes.icons.base[0];
        for (node, pose) in self.icons.drawn(art, &nodes.icons, place) {
            draw(node, pose);
        }
        if let Some((frame, _)) = self.notice() {
            let nodes = &nodes.notice;
            let offset = notice_place(art, nodes);
            draw(
                nodes.plate,
                Pose {
                    offset,
                    ..Pose::at(frame)
                },
            );
        }
        out.extend(self.portrait(art, sizes));
        out
    }

    /// The frame of the box that tells what has started, and what that is.
    fn notice(&self) -> Option<(f32, &Notice)> {
        let (notice, ticks) = self.values.notice.as_ref()?;
        let frame = match *ticks {
            t if t <= NAME_IN => t,
            t if t < NAME_TICKS => NAME_STANDS,
            t => NAME_STANDS + 1 + t - NAME_TICKS,
        };
        Some((frame as f32, notice))
    }

    /// The text in that box.
    fn notice_text(&self, art: &GaugeArt, sizes: &[[u32; 2]]) -> Option<HudText> {
        let nodes = &art.sides[self.side as usize].notice;
        let (frame, notice) = self.notice()?;
        let (text, name) = notice.text();
        let base = notice_place(art, nodes);
        let (moved, alpha) = art.ems.place(nodes.plate, frame);
        let pose = Pose {
            offset: [base[0] + moved[0], base[1] + moved[1]],
            alpha,
            ..Pose::default()
        };
        let pose = self.slide(art, pose);
        let mut area = Vec::new();
        art.ems.draw(nodes.text, &pose, sizes, &mut area);
        let [left, right] = [0, 1].map(|i| area.first().map(|s| s.corners[i][0]));
        let (left, right) = (left?, right?);
        let y = area
            .first()
            .map(|s| (s.corners[0][1] + s.corners[2][1]) / 2.0)?;
        let with_alpha = |[r, g, b, a]: [f32; 4]| [r, g, b, a * pose.alpha];
        Some(HudText {
            place: HudPlace::Layout {
                side: self.side,
                x: (left + right) / 2.0,
                y,
                align: Align::Center,
            },
            lines: vec![text],
            size: NOTICE_SIZE,
            color: with_alpha(hud::WHITE),
            has_outline: true,
            max_width: Some(right - left),
            accent: Some((name, with_alpha(SOUL_COLOR))),
        })
    }

    /// The fighter's picture, over everything else.
    fn portrait(&self, art: &GaugeArt, sizes: &[[u32; 2]]) -> Option<Sprite> {
        let nodes = art.sides[self.side as usize].portrait?;
        let of = |form| art.portraits.get(&(self.values.fighter, form));
        let texture = *of(self.values.form).or_else(|| of(None))?;
        let [width, height] = sizes[texture].map(|v| v as f32);
        let half = [PORTRAIT_WIDTH / 2.0, PORTRAIT_WIDTH / 2.0 * height / width];
        let places = nodes.map(|node| art.ems.place(node, 0.0).0);
        let slide = self.slide(art, Pose::default());
        let [x, y] = [0, 1].map(|i| places[0][i] + places[1][i] + slide.offset[i]);
        let ([left, right], [top, bottom]) =
            ([x - half[0], x + half[0]], [y - half[1], y + half[1]]);
        Some(Sprite {
            corners: [[left, top], [right, top], [left, bottom], [right, bottom]],
            z: f32::NEG_INFINITY,
            texture: Some(texture),
            uv: [0.0, 0.0, 1.0, 1.0],
            clamp: [true; 2],
            point: false,
            colors: [[1.0, 1.0, 1.0, slide.alpha]; 4],
            fade: [0.0; 4],
            blend: Blend::Alpha,
        })
    }

    /// Frame of the mark for lost health: the whole bar when it reaches into
    /// one of the bars before.
    fn trail_frame(&self, trail: f32) -> f32 {
        let health = self.values.health;
        let max = self.values.max_health;
        let (old, new) = (health_bar(trail, max), health_bar(health, max));
        if old.below > new.below {
            health_length(max)
        } else {
            old.frame
        }
    }

    /// How far a bar reaches from its fighter's side of the screen.
    fn edge(&self, art: &GaugeArt, sizes: &[[u32; 2]], node: usize, pose: Pose) -> f32 {
        let [left, right] = span(art, sizes, node, pose);
        match self.side {
            Side::Left => right,
            Side::Right | Side::Center | Side::Top => left,
        }
    }

    /// The middle of the whole health bar.
    fn bar_middle(&self, art: &GaugeArt, sizes: &[[u32; 2]]) -> (f32, f32) {
        let nodes = &art.sides[self.side as usize];
        let pose = Pose::at(health_length(self.values.max_health));
        let [left, right] = span(art, sizes, nodes.health, pose);
        let y = middle_y(art, sizes, nodes.health, pose);
        ((left + right) / 2.0, y)
    }

    /// The name. With `exact` also the numbers, which the game does not show:
    /// health on its bar, the others beside.
    fn text(&self, art: &GaugeArt, sizes: &[[u32; 2]], exact: bool) -> Vec<HudText> {
        let nodes = &art.sides[self.side as usize];
        let v = &self.values;
        let shift = self.slide(art, Pose::default()).offset[0];
        let outwards = match self.side {
            Side::Left => Align::Left,
            Side::Right | Side::Center | Side::Top => Align::Right,
        };
        let line = |x: f32, y: f32, align: Align, text: String| HudText {
            place: HudPlace::Layout {
                side: self.side,
                x: x + shift,
                y,
                align,
            },
            lines: vec![text],
            size: hud::NUMBER_SIZE,
            color: hud::WHITE,
            has_outline: true,
            max_width: None,
            accent: None,
        };

        let mut text = Vec::new();
        let name = Pose::default();
        let mut sprites = Vec::new();
        art.ems.draw(nodes.name, &name, sizes, &mut sprites);
        if let Some(s) = sprites.first() {
            let start = match self.side {
                Side::Left => s.corners[0][0],
                Side::Right | Side::Center | Side::Top => s.corners[1][0],
            };
            let middle = (s.corners[0][1] + s.corners[2][1]) / 2.0;
            text.push(line(start, middle, outwards, v.name.clone()));
        }
        text.extend(self.notice_text(art, sizes));
        if !exact {
            return text;
        }
        let (x, y) = self.bar_middle(art, sizes);
        text.push(line(
            x,
            y,
            Align::Center,
            hud::health_text(v.health, v.max_health),
        ));
        for (nodes, value, max) in [
            (&nodes.ki, v.ki, v.max_ki),
            (&nodes.stamina, v.stamina, v.max_stamina),
        ] {
            let frame = max / SEGMENT * SEGMENT_LENGTH;
            let Some(frame) = segment_frame(frame, max, FULL_SEGMENTS) else {
                continue;
            };
            let end = self.edge(art, sizes, nodes.dim, Pose::at(frame));
            let gap = match self.side {
                Side::Left => NUMBER_GAP,
                Side::Right | Side::Center | Side::Top => -NUMBER_GAP,
            };
            let y = middle_y(art, sizes, nodes.dim, Pose::at(frame));
            text.push(line(end + gap, y, outwards, hud::gauge_text(value, max)));
        }
        text
    }
}

/// The small gauge of an ally: its name and its health in one bar.
#[derive(Debug, Clone)]
struct AllyGauge {
    values: Values,
    icons: Icons,
    ko: f32,
    inout: f32,
    clock: f32,
}

impl AllyGauge {
    fn new(values: Values) -> Self {
        Self {
            values,
            icons: Icons::default(),
            ko: 0.0,
            inout: 0.0,
            clock: 0.0,
        }
    }

    fn update(&mut self, ticks: f32, new: Values) {
        self.clock += ticks;
        self.inout = (self.inout + ticks).min(INOUT_IN);
        self.ko = if new.health > 0.0 {
            0.0
        } else {
            self.ko + ticks
        };
        self.icons.update(ticks, &new);
        self.values = new;
    }

    /// Where the gauge in this place is now, and how opaque.
    fn slide(&self, art: &GaugeArt, base: usize) -> Pose {
        let (base, _) = art.ems.place(base, 0.0);
        let (slide, alpha) = art.ems.place(art.sides[0].inout, self.inout);
        Pose {
            offset: [base[0] + slide[0], base[1] + slide[1]],
            alpha,
            ..Pose::default()
        }
    }

    fn sprites(
        &self,
        art: &GaugeArt,
        nodes: &AllyNodes,
        base: usize,
        sizes: &[[u32; 2]],
    ) -> Vec<Sprite> {
        let v = &self.values;
        let mut out = Vec::new();
        let slide = self.slide(art, base);
        let mut draw = |node: usize, pose: Pose| {
            let pose = Pose {
                offset: [0, 1].map(|i| pose.offset[i] + slide.offset[i]),
                alpha: pose.alpha * slide.alpha,
                ..pose
            };
            art.ems.draw(node, &pose, sizes, &mut out);
        };
        // The bar is full with full health, however much that is (0x1401e3fc0).
        let length = segment_frame(
            v.health / v.max_health.max(1.0) * FULL_LENGTH,
            v.max_health,
            FULL_LENGTH,
        );
        draw(nodes.health, Pose::at(length.unwrap_or(0.0)));
        if v.health > 0.0 && v.health <= v.max_health * PINCH {
            draw(
                nodes.pinch,
                Pose {
                    material_frame: Some(self.clock),
                    ..Pose::at(FULL_LENGTH)
                },
            );
        }
        if v.health <= 0.0 {
            draw(nodes.ko, Pose::at(self.ko));
        }
        // Their own place is in `slide` already.
        let [x, y, _] = art.ems.place(base, 0.0).0;
        for (node, pose) in self.icons.drawn(art, &nodes.icons, base) {
            let offset = [pose.offset[0] - x, pose.offset[1] - y];
            draw(node, Pose { offset, ..pose });
        }
        out
    }

    fn name(
        &self,
        art: &GaugeArt,
        nodes: &AllyNodes,
        base: usize,
        sizes: &[[u32; 2]],
    ) -> Option<HudText> {
        let mut area = Vec::new();
        let slide = self.slide(art, base);
        art.ems.draw(nodes.name, &slide, sizes, &mut area);
        let corners = area.first()?.corners;
        Some(HudText {
            place: HudPlace::Layout {
                side: Side::Left,
                x: corners[0][0],
                y: (corners[0][1] + corners[2][1]) / 2.0,
                align: Align::Left,
            },
            lines: vec![self.values.name.clone()],
            size: hud::NUMBER_SIZE,
            color: hud::WHITE,
            has_outline: true,
            max_width: None,
            accent: None,
        })
    }
}

/// The sprites of a tree that show: not those without a picture, or squeezed
/// to nothing.
fn pictures(art: &GaugeArt, sizes: &[[u32; 2]], node: usize, pose: Pose) -> Vec<Sprite> {
    let mut sprites = Vec::new();
    art.ems.draw(node, &pose, sizes, &mut sprites);
    let is_flat = |s: &Sprite, axis: usize| {
        let [low, high] = extent(std::slice::from_ref(s), axis);
        high - low < 0.5
    };
    sprites.retain(|s| s.uv != [0.0; 4] && !is_flat(s, 0) && !is_flat(s, 1));
    sprites
}

/// The leftmost and rightmost pixel of a tree.
fn span(art: &GaugeArt, sizes: &[[u32; 2]], node: usize, pose: Pose) -> [f32; 2] {
    extent(&pictures(art, sizes, node, pose), 0)
}

fn middle_y(art: &GaugeArt, sizes: &[[u32; 2]], node: usize, pose: Pose) -> f32 {
    let [top, bottom] = extent(&pictures(art, sizes, node, pose), 1);
    (top + bottom) / 2.0
}

fn extent(sprites: &[Sprite], axis: usize) -> [f32; 2] {
    let values = sprites.iter().flat_map(|s| s.corners).map(|c| c[axis]);
    let [low, high] = values.fold([f32::MAX, f32::MIN], |[low, high], v| {
        [low.min(v), high.max(v)]
    });
    if low > high { [0.0; 2] } else { [low, high] }
}

/// The bars of the player, of its target and of its allies.
pub struct Gauges {
    art: GaugeArt,
    sizes: Vec<[u32; 2]>,
    tick: u64,
    player: Option<Gauge>,
    target: Option<Gauge>,
    allies: Vec<AllyGauge>,
}

impl Gauges {
    pub fn new(art: GaugeArt) -> Self {
        Self {
            sizes: art.texture_sizes(),
            art,
            tick: 0,
            player: None,
            target: None,
            allies: Vec::new(),
        }
    }

    /// The battle starts over: the next update shows nothing of the last one.
    pub fn restart(&mut self) {
        // Far from every tick, which update takes for another battle.
        self.tick = u64::MAX;
    }

    /// Brings the bars to the battle as it is now. `player` is the fighter
    /// that this screen belongs to.
    pub fn update(&mut self, world: &BattleWorld, player: usize) {
        // A rollback can step back a little; the bars wait until it caught up.
        if world.tick.abs_diff(self.tick) > LONGEST_GAP {
            (self.player, self.target) = (None, None);
            self.allies.clear();
        }
        let ticks = world.tick.saturating_sub(self.tick) as f32;
        self.tick = world.tick;

        let art = &self.art;
        let target = world.lock_target_of(player);
        for (gauge, side, wanted) in [
            (&mut self.player, Side::Left, Some(player)),
            (&mut self.target, Side::Right, target),
        ] {
            let now = wanted.and_then(|i| Some((i, Values::of(world.fighters.get(i)?))));
            match (gauge.as_mut(), now) {
                (Some(g), Some((fighter, values))) if g.fighter == fighter => {
                    if g.leaving {
                        (g.leaving, g.inout) = (false, 0.0);
                    }
                    g.update(art, ticks, values);
                }
                (_, Some((fighter, values))) => {
                    *gauge = Some(Gauge::new(side, fighter, values));
                }
                (Some(g), None) => {
                    g.leaving = true;
                    let last = world.fighters.get(g.fighter).map(Values::of);
                    let values = last.unwrap_or_else(|| g.values.clone());
                    g.update(art, ticks, values);
                    if g.has_left(art) {
                        *gauge = None;
                    }
                }
                (None, None) => {}
            }
        }

        let allies = (0..world.fighters.len())
            .filter(|&i| i != player && player < world.fighters.len() && world.is_ally(player, i))
            .filter(|&i| !world.fighters[i].is_away());
        let allies: Vec<_> = allies.map(|i| Values::of(&world.fighters[i])).collect();
        let is_same = (self.allies.iter().map(|g| g.values.fighter))
            .eq(allies.iter().map(|values| values.fighter));
        if !is_same {
            self.allies = allies.iter().cloned().map(AllyGauge::new).collect();
        }
        for (gauge, values) in self.allies.iter_mut().zip(allies) {
            gauge.update(ticks, values);
        }
    }

    /// The gauges of the allies, with the nodes of their places.
    fn shown_allies(&self) -> impl Iterator<Item = (&AllyGauge, &AllyNodes, usize)> {
        let nodes = self.art.allies.iter();
        nodes.flat_map(|nodes| {
            let places = self.allies.iter().zip(nodes.bases);
            places.map(move |(gauge, base)| (gauge, nodes, base))
        })
    }

    fn shown(&self) -> impl Iterator<Item = &Gauge> {
        self.player.iter().chain(&self.target)
    }

    /// The sprites in drawing order, in pixels of a screen of this size.
    pub fn sprites(&self, size: (u32, u32)) -> Vec<Sprite> {
        let mut all = Vec::new();
        for gauge in self.shown() {
            let mut sprites = gauge.sprites(&self.art, &self.sizes);
            for corner in sprites.iter_mut().flat_map(|s| &mut s.corners) {
                *corner = hud::to_screen(*corner, gauge.side, size);
            }
            all.append(&mut sprites);
        }
        for (gauge, nodes, base) in self.shown_allies() {
            let mut sprites = gauge.sprites(&self.art, nodes, base, &self.sizes);
            for corner in sprites.iter_mut().flat_map(|s| &mut s.corners) {
                *corner = hud::to_screen(*corner, Side::Left, size);
            }
            all.append(&mut sprites);
        }
        sort_sprites(&mut all);
        all
    }

    /// The names, and with `exact` the numbers behind the bars.
    pub fn text(&self, exact: bool) -> Vec<HudText> {
        let gauges = self.shown().filter(|g| !g.leaving);
        let names = self
            .shown_allies()
            .filter_map(|(gauge, nodes, base)| gauge.name(&self.art, nodes, base, &self.sizes));
        gauges
            .flat_map(|g| g.text(&self.art, &self.sizes, exact))
            .chain(names)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_marks_the_name_in_either_text() {
        let marked = |notice: Notice| {
            let (text, name) = notice.text();
            let chosen: String = text.chars().skip(name.start).take(name.len()).collect();
            (text, chosen)
        };
        let own = |text: &str, name: &str| (text.to_owned(), name.to_owned());
        assert_eq!(
            marked(Notice::Soul("Go!".to_owned())),
            own("Super Soul activated! Go!", "Go!")
        );
        assert_eq!(
            marked(Notice::Charged("The Power".to_owned())),
            own("The Power Charged!", "The Power")
        );
    }

    #[test]
    fn health_is_split_into_bars() {
        let bar = |health| {
            let b = health_bar(health, 4995.0);
            (b.frame, b.below, b.color)
        };
        // Full health has its own colour.
        assert_eq!(bar(4995.0), (100.0, 4, 0));
        assert_eq!(bar(4500.0), (50.0, 4, 5));
        // A whole number of bars shows the last of them full.
        assert_eq!(bar(4000.0), (100.0, 3, 4));
        assert_eq!(bar(999.0), (100.0, 0, 1));
        // Anything left shows.
        assert_eq!(bar(0.5), (1.0, 0, 1));
        assert_eq!(bar(0.0), (0.0, 0, 1));
        // Behind the bar with colour 5 lies the one with colour 4; the
        // colours start over after 9.
        assert_eq!(color_below(4), 4);
        assert_eq!(color_below(9), 9);
    }

    #[test]
    fn little_health_makes_a_short_bar() {
        assert_eq!(health_length(4000.0), 100.0);
        assert_eq!(health_length(1000.0), 100.0);
        assert!((health_length(600.0) - 66.33).abs() < 0.01);
        assert!((health_length(50.0) - 33.33).abs() < 0.01);
        assert_eq!(health_bar(300.0, 600.0).frame, 33.0);
    }

    #[test]
    fn segments_fill_ten_frames_each() {
        assert_eq!(segment_frame(119.4, 1194.0, 150.0), Some(119.0));
        assert_eq!(segment_frame(0.2, 1194.0, 119.0), Some(1.0));
        assert_eq!(segment_frame(0.0, 1194.0, 119.0), Some(0.0));
        assert_eq!(segment_frame(200.0, 1500.0, 150.0), Some(150.0));
        assert_eq!(segment_frame(5.0, 0.0, 150.0), None);
        assert_eq!(full_segments(299.9), 2);
    }

    /// Art with all the nodes and nothing on them.
    fn empty_art() -> GaugeArt {
        let mut names: Vec<String> = ["OWN", "TAR"]
            .iter()
            .flat_map(|side| {
                let parts = "PLT HP HP_GRAY DM_BACK KO GP_BREAK MP_PLT MP2 MP MP_MAX \
                             BASE_MP_MAX GP_PLT GP2 GP GP_MAX BASE_GP_MAX";
                let parts = parts.split_whitespace();
                parts.map(move |part| format!("{side}_{part}"))
            })
            .collect();
        let others = "SYS_OWN_NAME SYS_TAR_NAME BASE_L_INOUT BASE_R_INOUT HP_FLASH \
                      OWN_BASE OWN_MASK OWN_BREAK_IN OWN_BREAK_OUT REV_BREAK_IN REV_BREAK_OUT \
                      STATES_1 STATES_2 STATES_3 STATES_4 STATES_5 STATES_BASE_OWN STATES_BASE_blink \
                      CHAT_NOTICE SYS_CHAT OWN_BASE_CHAT 2P_BASE STATES_BASE_2P \
                      CHAT_NOTICE_2P SYS_CHAT_2P 2P_BASE_CHAT BOOST_MP BOOST_MP2 BOOST_MP_MAX \
                      TAR_BOOST_MP TAR_BOOST_MP2 TAR_BOOST_MP_MAX";
        names.extend(others.split_whitespace().map(str::to_owned));

        let mut file = vec![0u8; 0x20];
        file[..4].copy_from_slice(b"#EMS");
        file[0xC] = names.len() as u8;
        file[0x14] = 0x20;
        let nodes = 0x20 + names.len() * 4;
        for i in 0..names.len() {
            file.extend(((nodes + i * 0x40) as u32).to_le_bytes());
        }
        for name in &names {
            let mut node = [0u8; 0x40];
            node[0x20..][..name.len()].copy_from_slice(name.as_bytes());
            file.extend(node);
        }
        GaugeArt::new(Ems::parse(&file).unwrap(), Vec::new()).unwrap()
    }

    #[test]
    fn lost_health_stays_marked_until_two_seconds_after_the_last_hit() {
        let mut world = BattleWorld::new_training_arena();
        let mut gauges = Gauges::new(empty_art());
        let mut after = |ticks, damage: f32| {
            world.tick += ticks;
            world.fighters[0].health -= damage;
            gauges.update(&world, 0);
            let gauge = gauges.player.as_ref().unwrap();
            gauge.trail - gauge.values.health
        };
        assert_eq!(after(0, 0.0), 0.0);
        assert_eq!(after(1, 50.0), 50.0);
        assert_eq!(after(100, 30.0), 80.0);
        assert_eq!(after(119, 0.0), 80.0);
        assert_eq!(after(2, 0.0), 0.0);
        // Healing moves the mark along at once.
        assert_eq!(after(1, -40.0), 0.0);
        // The same tick again, or one that a rollback went back to, changes
        // nothing.
        assert_eq!(after(1, 50.0), 50.0);
        assert_eq!(after(0, 0.0), 50.0);
    }

    #[test]
    fn a_drain_is_no_hit() {
        let mut world = BattleWorld::new_training_arena();
        let mut gauges = Gauges::new(empty_art());
        // Loses `drain` in each of `ticks` ticks, drawn every `step` of them.
        let mut lose = |ticks: u64, step: u64, drain: f32| {
            for _ in 0..ticks / step {
                world.tick += step;
                world.fighters[0].health -= drain * step as f32;
                gauges.update(&world, 0);
            }
            let gauge = gauges.player.as_ref().unwrap();
            (gauge.trail - gauge.values.health, gauge.trail_ticks)
        };
        lose(1, 1, 0.0);
        let (_, left) = lose(1, 1, 50.0);
        assert_eq!(left, TRAIL_TICKS);
        // The mark of the hit goes in time although the drain goes on, and
        // none comes after it, at 30 pictures a second neither.
        assert!(lose(100, 1, 0.8).0 > 50.0);
        assert!(lose(30, 1, 0.8).0 <= HIT_MINIMUM);
        for _ in 0..50 {
            assert!(lose(1, 1, 0.8).0 <= HIT_MINIMUM);
            assert!(lose(2, 2, 0.8).0 <= HIT_MINIMUM * 2.0);
        }
        // A hit during the drain is marked as ever.
        assert!(lose(1, 1, 50.0).0 >= 50.0);
        assert!(lose(100, 1, 0.8).0 > 50.0);
    }

    #[test]
    fn a_super_soul_shows_its_name_for_five_seconds() {
        use std::sync::Arc;
        use toki_formats::power_up::StatBonus;
        use toki_formats::super_soul::{SoulEffect, SuperSoul, condition};

        let mut world = BattleWorld::new_training_arena();
        world.fighters[0].set_super_soul(Arc::new(SuperSoul {
            id: 102,
            name: "Go!".to_owned(),
            effects: vec![SoulEffect {
                kind: 0,
                condition: condition::HEALTH_BELOW,
                times: -1,
                stacks: false,
                frames: None,
                values: [25.0; 6],
                chance: None,
                amounts: [0.0; 6],
                target: 0,
                start_vfx: None,
                lasting_vfx: None,
                icon: 6,
                bonus: StatBonus::ZERO,
                assist: 0.0,
            }],
        }));
        let [mut gauges, mut other] = [(); 2].map(|()| Gauges::new(empty_art()));
        world.step(&[]);
        world.fighters[0].health = 1.0;
        let mut frame_after = |ticks: u32| {
            for _ in 0..ticks {
                world.step(&[]);
                gauges.update(&world, 0);
                other.update(&world, 1);
            }
            // The other player sees the same on the target's side.
            let [own, target] = [&gauges.player, &other.target].map(|gauge| {
                let gauge = gauge.as_ref().unwrap();
                let frame = gauge.notice().map(|(frame, _)| frame);
                (frame, gauge.icons.soul.frame.is_some())
            });
            assert_eq!(own, target);
            own
        };
        // The health has to stay low for a moment first.
        assert_eq!(frame_after(4), (None, false));
        assert_eq!(frame_after(1), (Some(0.0), true));
        assert_eq!(frame_after(20), (Some(20.0), true));
        assert_eq!(frame_after(100), (Some(100.0), true));
        assert_eq!(frame_after(182), (Some(103.0), true));
        assert_eq!(frame_after(60), (None, true));
    }

    #[test]
    fn the_target_shows_only_while_there_is_one() {
        let mut world = BattleWorld::new_training_arena();
        let mut gauges = Gauges::new(empty_art());
        gauges.update(&world, 1);
        let fighters = |g: &Gauges| g.shown().map(|g| g.fighter).collect::<Vec<_>>();
        // The other machine of an online battle sees it from its own side.
        assert_eq!(fighters(&gauges), [1, 0]);
        gauges.update(&world, 0);
        assert_eq!(fighters(&gauges), [0, 1]);
        world.fighters[0].lock_on = None;
        world.tick += 1;
        gauges.update(&world, 0);
        assert_eq!(fighters(&gauges), [0]);
    }

    #[test]
    fn allies_of_the_viewer_have_gauges() {
        let mut world = toki_sim::scenario::demo_team_brawl();
        let mut gauges = Gauges::new(empty_art());
        let mut allies = |world: &mut BattleWorld, player| {
            world.tick += 1;
            gauges.update(world, player);
            let shown = gauges.allies.iter();
            shown.map(|g| g.values.fighter).collect::<Vec<_>>()
        };
        assert_eq!(allies(&mut world, 0), [1, 2]);
        assert_eq!(allies(&mut world, 4), [3, 5]);
        // One that is out keeps its place.
        world.fighters[3].knock_out();
        assert_eq!(allies(&mut world, 4), [3, 5]);
        assert!(allies(&mut BattleWorld::new_training_arena(), 0).is_empty());
    }

    #[test]
    fn numbers_show_only_when_asked_for() {
        let world = BattleWorld::new_training_arena();
        let mut gauges = Gauges::new(empty_art());
        gauges.update(&world, 0);
        let f = &world.fighters[0];
        let health = hud::health_text(f.health, f.max_health);
        let has_health = |exact| {
            let text = gauges.text(exact);
            text.iter().any(|t| t.lines.contains(&health))
        };
        assert!(has_health(true));
        assert!(!has_health(false));
    }

    #[test]
    fn only_the_player_has_a_portrait_and_it_is_on_top() {
        let image = |rgba: [u8; 4]| RgbaImage {
            width: 2,
            height: 1,
            mips: vec![[[0, 0, 0, 255], rgba].concat()],
        };
        let mut art = empty_art();
        // Red gives the shape.
        art.textures = vec![image([128, 255, 255, 255]); 3];
        art.set_portrait(0, None, image([9, 8, 7, 200]));
        art.set_portrait(1, None, image([9, 8, 7, 200]));
        assert_eq!(art.textures[3].mips[0], [0, 0, 0, 0, 9, 8, 7, 100]);

        let world = BattleWorld::new_training_arena();
        let mut gauges = Gauges::new(art);
        for (player, texture) in [(0, 3), (1, 4)] {
            gauges.update(&world, player);
            let shown = gauges.sprites((1280, 720));
            let portraits: Vec<_> = shown.iter().filter_map(|s| s.texture).collect();
            assert_eq!(portraits, [texture]);
            let [a, _, _, d] = shown.last().unwrap().corners;
            assert_eq!([d[0] - a[0], d[1] - a[1]], [256.0, 128.0]);
        }
    }

    #[test]
    fn an_icon_shows_and_blinks_while_a_buff_lasts() {
        let mut icon = Icon::default();
        let mut after = |ticks, left| {
            icon.update(ticks, left);
            (icon.frame, icon.blink)
        };
        assert_eq!(after(1.0, None), (None, None));
        assert_eq!(after(1.0, Some(480.0)), (Some(0.0), None));
        assert_eq!(after(4.0, Some(476.0)), (Some(4.0), None));
        assert_eq!(after(290.0, Some(186.0)), (Some(10.0), None));
        assert_eq!(after(10.0, Some(176.0)), (Some(10.0), Some(0.0)));
        // A new buff in time stops the blinking, and nothing else.
        assert_eq!(after(10.0, Some(1200.0)), (Some(10.0), None));
        assert_eq!(after(3.0, None), (Some(103.0), None));
        // One while the icon goes has it come again.
        assert_eq!(after(1.0, Some(480.0)), (Some(0.0), None));
        assert_eq!(after(4.0, None), (Some(104.0), None));
        assert_eq!(after(6.0, None), (None, None));
    }

    #[test]
    fn a_new_segment_plays_its_effect() {
        let mut s = Segments::new(150.0);
        s.update(199.0, false);
        assert_eq!(s.gain, None);
        s.update(200.0, false);
        assert_eq!((s.full, s.gain), (2, Some(0.0)));
        s.update(100.0, false);
        assert_eq!((s.full, s.gain), (1, None));
        // Stamina that comes back after a break does not count.
        s.update(500.0, true);
        assert_eq!((s.full, s.gain), (5, None));
    }

    #[test]
    fn the_ki_bar_changes_in_the_second_stage_of_the_power_to_overcome() {
        let art = empty_art();
        for (side, name) in art.sides.iter().zip(["BOOST_MP", "TAR_BOOST_MP"]) {
            let full = |form| side.ki_of(form).full;
            assert_eq!(Some(full(Some(0x28))), art.ems.find(name));
            assert_eq!(full(Some(0x27)), side.ki.full);
            assert_eq!(full(None), side.ki.full);
        }
    }
}

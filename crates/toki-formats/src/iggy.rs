//! `.iggy`: menu movies, Flash movies converted for RAD's Iggy player.
//!
//! Read: the pictures, shapes, morphing shapes, text fields and timelines. Their scripts are
//! not run; [`crate::iggytex`] has the textures. No description of the format
//! was at hand, so the layout is read from the movies of the two select screens,
//! the title and the stat chart, and checked by drawing them.
//!
//! All links are 64-bit and count from where they are; 0 and 1 are none.

use std::collections::HashMap;

use crate::bin_util::*;
use crate::{FormatError, Result};

const MAGIC: u32 = 0xED0A_6749;
/// How many parts the file has. Each has 16 bytes from [`PARTS`] on, and the
/// movie's own header, at which the next places start, comes after them.
const PART_COUNT: usize = 0x1C;
const PARTS: usize = 0x20;
/// Links to the characters by their number, and to the main timeline.
const CHARACTERS: usize = 0xB8;
const ROOT: usize = 0x10;
/// The size of the stage.
const STAGE: usize = 0x38;
const EXPORTS: usize = 0xA0;
/// A timeline longer than this is taken for a loop in a broken file.
const MAX_COMMANDS: usize = 200_000;
/// The size of a filled part of a shape.
const AREA_SIZE: usize = 0x40;
const FILL_SIZE: usize = 0x48;
/// Flags of a placement.
const HAS_MATRIX: u32 = 0x100;
const HAS_TINT: u32 = 0x200;
const HAS_RATIO: u32 = 0x400;
/// Shows something of another movie.
const HAS_CLASS: u32 = 0x2000;
const HAS_NAME: u32 = 0x4000;
/// In the third byte of the flags.
const HAS_FILTERS: u32 = 1;
/// Gradients go from minus to plus this.
const GRADIENT_REACH: f32 = 16384.0;

/// `[a, b, c, d, x, y]`: x' = a x + c y + x, y' = b x + d y + y.
pub type Matrix = [f32; 6];

#[derive(Debug, Clone, PartialEq)]
pub struct Movie {
    pub size: [u32; 2],
    pub characters: HashMap<u16, Character>,
    pub root: Timeline,
    /// The clips of other movies that this one shows, by name. The numbers are
    /// free until [`Movie::lend`] fills them.
    pub imports: HashMap<String, u16>,
    /// The clips and pictures with a name for others.
    pub exports: HashMap<String, u16>,
}

/// What a timeline can show.
#[derive(Debug, Clone, PartialEq)]
pub enum Character {
    Picture(Picture),
    Shape(Vec<Area>),
    /// A shape that turns into another, as far as [`Place::ratio`] says.
    Morph(Vec<Morph>),
    Text(TextField),
    Clip(Timeline),
}

/// A texture of the `.iggytex`, and its size on the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    pub texture: usize,
    pub size: [u32; 2],
}

/// A filled part of a shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    /// Closed lines; what is inside an odd number of them is filled.
    pub outlines: Vec<Vec<[f32; 2]>>,
    pub fill: Fill,
}

/// An area at the start and at the end of a morphing shape. Both have the same
/// outlines with the same number of points.
#[derive(Debug, Clone, PartialEq)]
pub struct Morph {
    pub start: Area,
    pub end: Area,
}

impl Morph {
    /// The area on the way from the start (0) to the end (1).
    pub fn at(&self, ratio: f32) -> Area {
        let mix = |a: f32, b: f32| a + (b - a) * ratio;
        fn mixed<const N: usize>(
            a: &[f32; N],
            b: &[f32; N],
            mix: impl Fn(f32, f32) -> f32,
        ) -> [f32; N] {
            std::array::from_fn(|i| mix(a[i], b[i]))
        }
        let (start, end) = (&self.start, &self.end);
        let lines = start.outlines.iter().zip(&end.outlines);
        let fill = match (&start.fill, &end.fill) {
            (Fill::Color(a), Fill::Color(b)) => Fill::Color(mixed(a, b, mix)),
            (Fill::Gradient(a), Fill::Gradient(b)) => {
                let stops = a.stops.iter().zip(&b.stops);
                Fill::Gradient(Gradient {
                    is_round: a.is_round,
                    matrix: mixed(&a.matrix, &b.matrix, mix),
                    stops: stops
                        .map(|(a, b)| (mix(a.0, b.0), mixed(&a.1, &b.1, mix)))
                        .collect(),
                })
            }
            (fill, _) => fill.clone(),
        };
        Area {
            outlines: lines
                .map(|(a, b)| a.iter().zip(b).map(|(a, b)| mixed(a, b, mix)).collect())
                .collect(),
            fill,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Fill {
    /// Red, green, blue and alpha.
    Color([f32; 4]),
    Gradient(Gradient),
    Picture {
        /// The number of its character.
        picture: u16,
        /// From the picture's pixels to the shape.
        matrix: Matrix,
        repeats: bool,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    /// From the middle of a circle outwards instead of from side to side.
    pub is_round: bool,
    /// From x between -1 and 1, or a circle of that size, to the shape.
    pub matrix: Matrix,
    /// Shares of the way, and their colours.
    pub stops: Vec<(f32, [f32; 4])>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Right,
    Center,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextField {
    /// Left, top, right and bottom.
    pub bounds: [f32; 4],
    pub size: f32,
    pub color: [f32; 4],
    pub align: TextAlign,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Timeline {
    pub frames: Vec<Frame>,
    /// Left, top, right and bottom of the middle that grows when the clip is
    /// stretched. What is outside of it keeps its thickness.
    pub middle: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub label: Option<String>,
    pub commands: Vec<Command>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Place(Box<Place>),
    Remove { depth: u16 },
}

/// Puts something at a depth, or changes what is there.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub depth: u16,
    pub character: Option<u16>,
    pub matrix: Option<Matrix>,
    pub tint: Option<Tint>,
    /// How far a [`Character::Morph`] is from its start to its end, up to 1.
    pub ratio: Option<f32>,
    pub halo: Option<Halo>,
    /// It is not shown, but cuts everything up to this depth.
    pub cuts_to: Option<u16>,
    pub name: Option<String>,
    /// Its colours are added to what is behind it.
    pub is_added: bool,
}

/// Flash's glow filter with "knockout": light around the edge of something that
/// is not shown itself. The menus also have plain glows, which are not read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Halo {
    pub color: [f32; 4],
    /// Of the blur, on the stage.
    pub size: [f32; 2],
    pub strength: f32,
}

/// What colours are multiplied with, and what is added to them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tint {
    pub scale: [f32; 4],
    pub add: [f32; 4],
}

impl Tint {
    pub const NONE: Self = Self {
        scale: [1.0; 4],
        add: [0.0; 4],
    };

    /// This one after `inner`.
    pub fn after(&self, inner: &Self) -> Self {
        Self {
            scale: std::array::from_fn(|i| self.scale[i] * inner.scale[i]),
            add: std::array::from_fn(|i| self.scale[i] * inner.add[i] + self.add[i]),
        }
    }
}

impl Timeline {
    /// The first and the last frame of a label: up to the next one.
    pub fn part(&self, label: &str) -> Option<(usize, usize)> {
        let has_label = |frame: &Frame| frame.label.as_deref() == Some(label);
        let first = self.frames.iter().position(has_label)?;
        let mut after = self.frames[first + 1..].iter();
        let length = after
            .position(|frame| frame.label.is_some())
            .unwrap_or(self.frames.len() - first - 1);
        Some((first, first + length))
    }
}

impl Movie {
    /// Fills in the clips that this movie shows from `other`, whose textures come
    /// after `first_texture` others.
    pub fn lend(&mut self, other: &Self, first_texture: usize) {
        let taken = self.characters.keys().chain(self.imports.values());
        let mut copies = Copies {
            from: other,
            first_texture,
            next: taken.max().map_or(0, |last| last + 1),
            numbers: HashMap::new(),
            made: HashMap::new(),
        };
        for (name, &number) in &self.imports {
            if let Some(&found) = other.exports.get(name) {
                copies.copy(found, number);
            }
        }
        self.characters.extend(copies.made);
    }

    pub fn parse(d: &[u8]) -> Result<Self> {
        if u32_at(d, 0)? != MAGIC {
            return Err(FormatError::InvalidMagic {
                expected: MAGIC.to_le_bytes(),
                actual: u32_at(d, 0)?.to_le_bytes(),
            });
        }
        let header = PARTS + (u32_at(d, PART_COUNT)? as usize).saturating_mul(16);
        check(d, header, CHARACTERS)?;
        let offsets = character_offsets(d, header + CHARACTERS)?;
        let numbers: HashMap<usize, u16> = offsets.iter().map(|&(n, at)| (at, n)).collect();
        let mut textures = 0;
        let mut characters = HashMap::new();
        let mut imports = Imports {
            next: offsets.iter().map(|(n, _)| n + 1).max().unwrap_or(0),
            numbers: HashMap::new(),
        };
        for &(number, at) in &offsets {
            let character = match u8_at(d, at)? {
                1 => Character::Shape(read_shape(d, at, &numbers)?),
                2 => Character::Morph(read_morph(d, at, &numbers)?),
                3 => {
                    let mut clip = read_timeline(d, link(d, at + 0x38)?, &numbers, &mut imports)?;
                    let middle = link(d, at + 0x20)?;
                    clip.middle = middle.map(|at| f32s_at(d, at)).transpose()?;
                    Character::Clip(clip)
                }
                4 => {
                    let size = [u16_at(d, at + 0x20)?, u16_at(d, at + 0x22)?];
                    textures += 1;
                    Character::Picture(Picture {
                        texture: textures - 1,
                        size: size.map(u32::from),
                    })
                }
                6 => Character::Text(read_text(d, at)?),
                _ => return Err(FormatError::Unsupported("kind of .iggy character")),
            };
            characters.insert(number, character);
        }
        let root = read_timeline(d, link(d, header + ROOT)?, &numbers, &mut imports)?;
        Ok(Self {
            size: [u32_at(d, header + STAGE)?, u32_at(d, header + STAGE + 4)?],
            exports: read_exports(d, header + EXPORTS, &characters),
            characters,
            root,
            imports: imports.numbers,
        })
    }
}

/// Numbers for the clips of other movies.
struct Imports {
    next: u16,
    numbers: HashMap<String, u16>,
}

impl Imports {
    fn number(&mut self, name: String) -> u16 {
        *self.numbers.entry(name).or_insert_with(|| {
            self.next += 1;
            self.next - 1
        })
    }
}

/// What one movie takes from another, under new numbers.
struct Copies<'a> {
    from: &'a Movie,
    first_texture: usize,
    next: u16,
    numbers: HashMap<u16, u16>,
    made: HashMap<u16, Character>,
}

impl Copies<'_> {
    fn number(&mut self, old: u16) -> u16 {
        if let Some(&number) = self.numbers.get(&old) {
            return number;
        }
        let number = self.next;
        self.next += 1;
        self.numbers.insert(old, number);
        self.copy(old, number);
        number
    }

    fn copy(&mut self, old: u16, number: u16) {
        let Some(mut character) = self.from.characters.get(&old).cloned() else {
            return;
        };
        let mut fill = |area: &mut Area| {
            if let Fill::Picture { picture, .. } = &mut area.fill {
                *picture = self.number(*picture);
            }
        };
        match &mut character {
            Character::Picture(picture) => picture.texture += self.first_texture,
            Character::Shape(areas) => areas.iter_mut().for_each(fill),
            Character::Morph(morphs) => {
                for morph in morphs {
                    fill(&mut morph.start);
                    fill(&mut morph.end);
                }
            }
            Character::Text(_) => {}
            Character::Clip(clip) => {
                for command in clip.frames.iter_mut().flat_map(|f| &mut f.commands) {
                    if let Command::Place(place) = command {
                        place.character = place.character.map(|n| self.number(n));
                    }
                }
            }
        }
        self.made.insert(number, character);
    }
}

/// The list has no length, but ends with something that is no entry.
fn read_exports(d: &[u8], at: usize, characters: &HashMap<u16, Character>) -> HashMap<String, u16> {
    const SIZE: usize = 24;
    let Ok(Some(start)) = link(d, at) else {
        return HashMap::new();
    };
    let entry = |i: usize| {
        let at = start + 8 + i * SIZE;
        let number = u16::try_from(u64_at(d, at + 8).ok()?).ok()?;
        let name = utf16_at(d, link(d, at).ok()??).ok()?;
        (characters.contains_key(&number) && u64_at(d, at + 16).ok()? == 0)
            .then_some((name, number))
    };
    (0..).map_while(entry).collect()
}

/// Where the link at `at` points.
fn link(d: &[u8], at: usize) -> Result<Option<usize>> {
    let distance = u64_at(d, at)?;
    if distance <= 1 {
        return Ok(None);
    }
    let target = (at as u64).wrapping_add(distance);
    let target = usize::try_from(target).unwrap_or(usize::MAX);
    check(d, target, 1)?;
    Ok(Some(target))
}

/// The number and place of each character. The list ends where the first of
/// them begins, or before with something that is no link to one.
fn character_offsets(d: &[u8], start: usize) -> Result<Vec<(u16, usize)>> {
    let mut offsets: Vec<(u16, usize)> = Vec::new();
    let mut end = d.len();
    for number in 0..=u16::MAX {
        let at = start + usize::from(number) * 8;
        if at >= end {
            break;
        }
        let Ok(target) = link(d, at) else {
            break;
        };
        let Some(target) = target else {
            continue;
        };
        // A character starts with its kind, 0xff and its number.
        let mark = u8_at(d, target + 1).ok().zip(u16_at(d, target + 2).ok());
        if mark != Some((0xFF, number)) {
            break;
        }
        end = end.min(target);
        offsets.push((number, target));
    }
    Ok(offsets)
}

fn color_at(d: &[u8], at: usize) -> Result<[f32; 4]> {
    let bytes = slice_at(d, at, 4)?;
    Ok(std::array::from_fn(|i| f32::from(bytes[i]) / 255.0))
}

fn read_shape(d: &[u8], at: usize, numbers: &HashMap<usize, u16>) -> Result<Vec<Area>> {
    let count = usize::from(u16_at(d, at + 0x38)?);
    let mut areas = Vec::new();
    for area in (0..count).map(|i| at + 0x50 + i * AREA_SIZE) {
        match fill_count(d, area)? {
            // Only a line, which nothing draws yet.
            0 => {}
            1 => areas.extend(read_area(d, area, numbers)?),
            fills => areas.extend(read_parts(d, area, fills, numbers)?),
        }
    }
    for area in &mut areas {
        area.outlines.retain(|line| line.len() > 2);
    }
    Ok(areas)
}

/// The areas at the start and at the end are in two lists.
fn read_morph(d: &[u8], at: usize, numbers: &HashMap<usize, u16>) -> Result<Vec<Morph>> {
    let count = usize::from(u16_at(d, at + 0x38)?);
    let (Some(starts), Some(ends)) = (link(d, at + 0x48)?, link(d, at + 0x58)?) else {
        return Ok(Vec::new());
    };
    let mut morphs = Vec::new();
    for i in 0..count {
        let [start, end] = [starts, ends].map(|at| read_area(d, at + i * AREA_SIZE, numbers));
        let (Some(start), Some(end)) = (start?, end?) else {
            continue;
        };
        let lengths = |area: &Area| area.outlines.iter().map(Vec::len).collect::<Vec<_>>();
        if lengths(&start) != lengths(&end) {
            return Err(FormatError::Unsupported("ends of an .iggy morph"));
        }
        morphs.push(Morph { start, end });
    }
    Ok(morphs)
}

/// How many fills an area has. One without any is only a line.
fn fill_count(d: &[u8], at: usize) -> Result<usize> {
    let fills = link(d, at + 0x20)?.map(|fills| u32_at(d, fills));
    Ok(fills.transpose()?.unwrap_or(0) as usize)
}

/// An area with more than one fill, such as a panel whose picture is mirrored
/// or stretched in its middle. Each line says which fills it is the edge of, on
/// either side, counted from 1.
fn read_parts(
    d: &[u8],
    at: usize,
    fills: usize,
    numbers: &HashMap<usize, u16>,
) -> Result<Vec<Area>> {
    const POINT_SIZE: usize = 0x18;
    let (Some(points), Some(styles)) = (link(d, at + 0x10)?, link(d, at + 0x20)?) else {
        return Ok(Vec::new());
    };
    check(d, styles, fills.saturating_mul(FILL_SIZE))?;
    let count = u32_at(d, at + 0x18)? as usize;
    check(d, points, count.saturating_mul(POINT_SIZE))?;
    let mut edges: Vec<Vec<Edge>> = vec![Vec::new(); fills];
    let mut from = [0.0; 2];
    for point in (0..count).map(|i| points + i * POINT_SIZE) {
        let to = f32s_at(d, point)?;
        // None of them is bent.
        if u8_at(d, point + 0x10)? != 1 {
            let sides = [u8_at(d, point + 0x12)?, u8_at(d, point + 0x14)?];
            if sides[0] != sides[1] {
                for side in sides.into_iter().filter(|side| *side > 0) {
                    let own = edges.get_mut(usize::from(side) - 1);
                    let own = own.ok_or(FormatError::Unsupported("side of an .iggy line"))?;
                    own.push([from, to]);
                }
            }
        }
        from = to;
    }
    let part = |(i, edges)| {
        Ok(Area {
            outlines: join_edges(edges),
            fill: read_fill(d, styles + i * FILL_SIZE, numbers)?,
        })
    };
    edges.into_iter().enumerate().map(part).collect()
}

type Edge = [[f32; 2]; 2];

/// Joins lines that touch to outlines.
fn join_edges(mut edges: Vec<Edge>) -> Vec<Vec<[f32; 2]>> {
    let mut outlines = Vec::new();
    while let Some([start, end]) = edges.pop() {
        let mut line = vec![start, end];
        let mut last = end;
        while let Some(next) = edges.iter().position(|edge| edge.contains(&last)) {
            let [a, b] = edges.swap_remove(next);
            last = if a == last { b } else { a };
            line.push(last);
        }
        outlines.push(line);
    }
    outlines
}

/// An area with one fill. `None` if it has no lines.
fn read_area(d: &[u8], at: usize, numbers: &HashMap<usize, u16>) -> Result<Option<Area>> {
    let (Some(points), Some(style)) = (link(d, at + 0x10)?, link(d, at + 0x20)?) else {
        return Ok(None);
    };
    Ok(Some(Area {
        outlines: read_outlines(d, points, u32_at(d, at + 0x18)? as usize)?,
        fill: read_fill(d, style, numbers)?,
    }))
}

fn read_outlines(d: &[u8], at: usize, count: usize) -> Result<Vec<Vec<[f32; 2]>>> {
    const SIZE: usize = 0x18;
    /// Lines for one curve. The movies' are almost straight.
    const STEPS: u8 = 4;
    check(d, at, count.saturating_mul(SIZE))?;
    let mut outlines: Vec<Vec<[f32; 2]>> = Vec::new();
    for point in (0..count).map(|i| at + i * SIZE) {
        let [x, y, bend_x, bend_y] = f32s_at(d, point)?;
        let kind = u8_at(d, point + 0x10)?;
        if kind == 1 {
            outlines.push(vec![[x, y]]);
            continue;
        }
        let line = outlines
            .last_mut()
            .ok_or(FormatError::Unsupported(".iggy outline without a start"))?;
        match kind {
            2 => line.push([x, y]),
            3 => {
                let from = *line.last().unwrap_or(&[x, y]);
                for step in 1..=STEPS {
                    let t = f32::from(step) / f32::from(STEPS);
                    let bend = |a: f32, b: f32, c: f32| {
                        a * (1.0 - t) * (1.0 - t) + 2.0 * b * t * (1.0 - t) + c * t * t
                    };
                    line.push([bend(from[0], bend_x, x), bend(from[1], bend_y, y)]);
                }
            }
            _ => return Err(FormatError::Unsupported("kind of .iggy line")),
        }
    }
    Ok(outlines)
}

fn read_fill(d: &[u8], at: usize, numbers: &HashMap<usize, u16>) -> Result<Fill> {
    let detail = || link(d, at + 0x48);
    match u32_at(d, at + 0x08)? {
        0 => Ok(Fill::Color(color_at(d, at + 0x18)?)),
        kind @ (0x10 | 0x12) => {
            let table = detail()?.ok_or(FormatError::Unsupported("empty .iggy gradient"))?;
            let count = usize::from(u16_at(d, table + 2)?);
            let stop = |i: usize| {
                let stop = table + 0x0C + i * 10;
                let share = f32::from(u16_at(d, stop + 8)?) / 255.0;
                Ok((share, color_at(d, stop)?))
            };
            // Row by row, unlike the matrices of placements.
            let [a, c, b, e, x, y] = f32s_at(d, at + 0x18)?;
            let [a, b, c, e] = [a, b, c, e].map(|v: f32| v * GRADIENT_REACH);
            Ok(Fill::Gradient(Gradient {
                is_round: kind == 0x12,
                matrix: [a, b, c, e, x, y],
                stops: (0..count).map(stop).collect::<Result<_>>()?,
            }))
        }
        kind @ (0x40 | 0x42) => {
            let picture = detail()?.and_then(|at| numbers.get(&at));
            Ok(Fill::Picture {
                picture: *picture.ok_or(FormatError::Unsupported("picture of an .iggy fill"))?,
                matrix: f32s_at(d, at + 0x18)?,
                repeats: kind == 0x40,
            })
        }
        _ => Err(FormatError::Unsupported("kind of .iggy fill")),
    }
}

fn read_text(d: &[u8], at: usize) -> Result<TextField> {
    Ok(TextField {
        bounds: f32s_at(d, at + 0x20)?,
        size: f32::from(u16_at(d, at + 0x44)?) / 20.0,
        color: color_at(d, at + 0x40)?,
        align: match u8_at(d, at + 0x50)? {
            1 => TextAlign::Right,
            2 => TextAlign::Center,
            _ => TextAlign::Left,
        },
    })
}

fn read_timeline(
    d: &[u8],
    first: Option<usize>,
    numbers: &HashMap<usize, u16>,
    imports: &mut Imports,
) -> Result<Timeline> {
    let mut frames = Vec::new();
    let mut frame = Frame::default();
    let mut next = first;
    for _ in 0..MAX_COMMANDS {
        let Some(at) = next else {
            return Ok(Timeline {
                frames,
                middle: None,
            });
        };
        next = link(d, at)?;
        let at = at + 8;
        match u8_at(d, at)? {
            1 => frames.push(std::mem::take(&mut frame)),
            2 => {
                let place = Box::new(read_place(d, at, numbers, imports)?);
                frame.commands.push(Command::Place(place));
            }
            3 => frame.commands.push(Command::Remove {
                depth: u16_at(d, at + 2)?,
            }),
            5 => frame.label = link(d, at + 8)?.map(|at| utf16_at(d, at)).transpose()?,
            _ => return Err(FormatError::Unsupported("kind of .iggy command")),
        }
    }
    Err(FormatError::Unsupported("endless .iggy timeline"))
}

fn read_place(
    d: &[u8],
    at: usize,
    numbers: &HashMap<usize, u16>,
    imports: &mut Imports,
) -> Result<Place> {
    let flags = u32_at(d, at)?;
    let class = match flags & HAS_CLASS {
        0 => None,
        _ => link(d, at + 0x48)?,
    };
    let character = match link(d, at + 0x28)? {
        Some(at) => Some(
            *numbers
                .get(&at)
                .ok_or(FormatError::Unsupported("character of an .iggy place"))?,
        ),
        None => class
            .map(|at| Ok(imports.number(utf16_at(d, at)?)))
            .transpose()?,
    };
    // A record without a name or tint ends before their links.
    let optional = |flag: u32, offset| {
        if flags & flag == 0 {
            return Ok(None);
        }
        link(d, at + offset)
    };
    let tint = match optional(HAS_TINT, 0x40)? {
        Some(at) => {
            let add = |i: usize| Ok(f32::from(i16_at(d, at + 0x14 + i * 2)?) / 255.0);
            Some(Tint {
                scale: f32s_at(d, at + 4)?,
                add: [add(0)?, add(1)?, add(2)?, add(3)?],
            })
        }
        // Back to its own colours.
        None => (flags & HAS_TINT != 0).then_some(Tint::NONE),
    };
    let cuts_to = u16_at(d, at + 0x32)?;
    Ok(Place {
        depth: u16_at(d, at + 0x20)?,
        character,
        matrix: if flags & HAS_MATRIX != 0 {
            Some(f32s_at(d, at + 8)?)
        } else {
            None
        },
        tint,
        ratio: if flags & HAS_RATIO != 0 {
            Some(f32::from(u16_at(d, at + 0x30)?) / 65535.0)
        } else {
            None
        },
        halo: if flags >> 16 & 0xFF == HAS_FILTERS {
            link(d, at + 0x50)?
                .map(|at| read_halo(d, at))
                .transpose()?
                .flatten()
        } else {
            None
        },
        cuts_to: (cuts_to != 0).then_some(cuts_to),
        name: optional(HAS_NAME, 0x38)?
            .map(|at| utf16_at(d, at))
            .transpose()?,
        is_added: flags >> 24 & 0xF == 7,
    })
}

/// `None` for all other filters.
fn read_halo(d: &[u8], at: usize) -> Result<Option<Halo>> {
    const GLOW: u8 = 2;
    const KNOCKOUT: u16 = 2;
    if u8_at(d, at)? != GLOW || u16_at(d, at + 2)? & KNOCKOUT == 0 {
        return Ok(None);
    }
    Ok(Some(Halo {
        color: color_at(d, at + 4)?,
        size: f32s_at(d, at + 8)?,
        strength: f32_at(d, at + 0x10)?,
    }))
}

fn utf16_at(d: &[u8], at: usize) -> Result<String> {
    let mut units = Vec::new();
    loop {
        match u16_at(d, at + units.len() * 2)? {
            0 => return Ok(String::from_utf16_lossy(&units)),
            unit => units.push(unit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Behind three parts.
    const HEADER: usize = PARTS + 3 * 16;

    /// Builds a movie: characters from number 1, then the main timeline.
    struct Builder(Vec<u8>);

    impl Builder {
        const COUNT: usize = 5;

        fn new() -> Self {
            let mut d = vec![0; HEADER + CHARACTERS + (Self::COUNT + 1) * 8];
            d[..4].copy_from_slice(&MAGIC.to_le_bytes());
            d[PART_COUNT] = 3;
            d[HEADER + STAGE..][..4].copy_from_slice(&1280u32.to_le_bytes());
            d[HEADER + STAGE + 4..][..4].copy_from_slice(&720u32.to_le_bytes());
            Self(d)
        }

        fn put(&mut self, at: usize, bytes: &[u8]) {
            self.0[at..at + bytes.len()].copy_from_slice(bytes);
        }

        fn link(&mut self, at: usize, to: usize) {
            let distance = (to as u64).wrapping_sub(at as u64);
            self.put(at, &distance.to_le_bytes());
        }

        fn grow(&mut self, size: usize) -> usize {
            let at = self.0.len();
            self.0.resize(at + size, 0);
            at
        }

        fn floats(&mut self, at: usize, values: &[f32]) {
            for (i, v) in values.iter().enumerate() {
                self.put(at + i * 4, &v.to_le_bytes());
            }
        }

        fn character(&mut self, number: u16, kind: u8, size: usize) -> usize {
            let at = self.grow(size);
            self.put(at, &[kind, 0xFF]);
            self.put(at + 2, &number.to_le_bytes());
            self.link(HEADER + CHARACTERS + usize::from(number) * 8, at);
            at
        }

        fn text(&mut self, text: &str) -> usize {
            let bytes: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
            let at = self.grow(bytes.len().next_multiple_of(8) + 8);
            self.put(at, &bytes);
            at
        }

        /// A timeline of these commands, and the end that the game writes.
        fn timeline(&mut self, link_at: usize, commands: &[(u8, usize)]) -> Vec<usize> {
            let mut places = Vec::new();
            let mut last = link_at;
            for &(kind, size) in commands {
                let at = self.grow(8 + size.max(8));
                self.link(last, at);
                self.put(at + 8, &[kind]);
                places.push(at + 8);
                last = at;
            }
            let end = self.grow(16);
            self.link(last, end);
            self.put(end + 8, &[1]);
            places
        }
    }

    #[test]
    fn lines_that_touch_are_one_outline() {
        let [a, b, c, d] = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [0.0, 1.0]];
        let far = [[5.0, 5.0], [6.0, 5.0], [6.0, 6.0]];
        // Not in order, and not all in the same direction.
        let edges = vec![[a, b], [far[0], far[1]], [d, c], [far[2], far[0]], [c, b]];
        let mut edges = [edges, vec![[a, d], [far[1], far[2]]]].concat();
        let mut lines = join_edges(edges.clone());
        lines.sort_by_key(Vec::len);
        assert_eq!(lines.iter().map(Vec::len).collect::<Vec<_>>(), [4, 5]);
        assert!(lines.iter().all(|line| line.first() == line.last()));
        // These don't touch.
        edges.truncate(3);
        assert_eq!(join_edges(edges).len(), 3);
    }

    fn movie() -> Vec<u8> {
        let mut b = Builder::new();
        // No character has the number 0.
        b.put(HEADER + CHARACTERS, &[1]);
        let picture = b.character(1, 4, 0x48);
        b.put(picture + 0x20, &[128, 0, 64, 0]);

        let shape = b.character(2, 1, 0x50 + 0x40);
        b.put(shape + 0x38, &[1, 0, 1, 0]);
        let area = shape + 0x50;
        let points = b.grow(4 * 0x18);
        for (i, [kind, x, y]) in [[1.0, 0.0, 0.0], [2.0, 8.0, 0.0], [3.0, 8.0, 8.0]]
            .iter()
            .enumerate()
        {
            b.floats(points + i * 0x18, &[*x, *y, 9.0, 4.0]);
            b.put(points + i * 0x18 + 0x10, &[*kind as u8]);
        }
        // Outlines often end with a lone start.
        b.put(points + 3 * 0x18 + 0x10, &[1]);
        b.link(area + 0x10, points);
        b.put(area + 0x18, &[4]);
        let style = b.grow(0x50);
        b.link(area + 0x20, style);
        b.put(style, &[1]);
        b.put(style + 8, &[0x42]);
        b.floats(style + 0x18, &[1.0, 0.0, 0.0, 1.0, -4.0, 2.0]);
        b.link(style + 0x48, picture);

        let field = b.character(3, 6, 0x60);
        b.floats(field + 0x20, &[-2.0, -2.0, 50.0, 30.0]);
        b.put(field + 0x40, &[255, 0, 0, 255]);
        b.put(field + 0x44, &360u16.to_le_bytes());
        b.put(field + 0x50, &[2]);

        let clip = b.character(4, 3, 0x48);
        let commands = [
            (5, 16),
            (2, 0x60),
            (1, 8),
            (1, 8),
            (5, 16),
            (2, 0x60),
            (3, 8),
        ];
        let middle = b.grow(0x10);
        b.floats(middle, &[1.0, 2.0, 3.0, 4.0]);
        b.link(clip + 0x20, middle);
        let at = b.timeline(clip + 0x38, &commands);
        let [off, on, name] = ["off", "on", "icon"].map(|t| b.text(t));
        b.link(at[0] + 8, off);
        b.link(at[4] + 8, on);
        b.put(at[1], &0x0F00_4102u32.to_le_bytes());
        b.floats(at[1] + 8, &[1.0, 0.0, 0.0, 1.0, 5.0, 6.0]);
        b.put(at[1] + 0x20, &[7]);
        b.link(at[1] + 0x28, shape);
        b.put(at[1] + 0x32, &[9]);
        b.link(at[1] + 0x38, name);
        b.put(at[5], &0x0701_0602u32.to_le_bytes());
        b.put(at[5] + 0x20, &[7]);
        b.put(at[5] + 0x30, &[0xFF, 0xFF]);
        let tint = b.grow(0x20);
        b.floats(tint + 4, &[1.0, 1.0, 1.0, 0.5]);
        b.put(tint + 0x14, &255i16.to_le_bytes());
        b.link(at[5] + 0x40, tint);
        let glow = b.grow(0x20);
        b.put(glow, &[2, 1, 2, 0, 255, 255, 255, 255]);
        b.floats(glow + 8, &[20.0, 10.0, 2.0]);
        b.link(at[5] + 0x50, glow);
        b.put(at[6] + 2, &[7]);

        // Grows from a point to a triangle.
        let morph = b.character(5, 2, 0x60);
        b.put(morph + 0x38, &[1]);
        let color = b.grow(0x50);
        b.put(color + 0x18, &[255; 4]);
        for (link_at, size) in [(0x48, 0.0), (0x58, 10.0)] {
            let area = b.grow(0x40);
            let points = b.grow(3 * 0x18);
            b.link(morph + link_at, area);
            b.link(area + 0x10, points);
            b.put(area + 0x18, &[3]);
            b.link(area + 0x20, color);
            for (i, [kind, x, y]) in [[1.0, 0.0, 0.0], [2.0, size, 0.0], [2.0, 0.0, size]]
                .iter()
                .enumerate()
            {
                b.floats(points + i * 0x18, &[*x, *y]);
                b.put(points + i * 0x18 + 0x10, &[*kind as u8]);
            }
        }

        b.timeline(HEADER + ROOT, &[]);
        b.0
    }

    #[test]
    fn reads_a_movie() {
        let movie = Movie::parse(&movie()).unwrap();
        assert_eq!(movie.size, [1280, 720]);
        assert_eq!(movie.root.frames.len(), 1);
        assert_eq!(
            movie.characters[&1],
            Character::Picture(Picture {
                texture: 0,
                size: [128, 64]
            })
        );
        let Character::Shape(areas) = &movie.characters[&2] else {
            panic!("not a shape");
        };
        let [area] = &areas[..] else {
            panic!("{areas:?}");
        };
        let [outline] = &area.outlines[..] else {
            panic!("{area:?}");
        };
        // The middle of the curve lies towards its bend.
        assert_eq!(outline[..2], [[0.0, 0.0], [8.0, 0.0]]);
        assert_eq!(outline[3], [8.5, 4.0]);
        assert_eq!(outline.last(), Some(&[8.0, 8.0]));
        let fill = Fill::Picture {
            picture: 1,
            matrix: [1.0, 0.0, 0.0, 1.0, -4.0, 2.0],
            repeats: false,
        };
        assert_eq!(area.fill, fill);
        let Character::Morph(morphs) = &movie.characters[&5] else {
            panic!("not a morph");
        };
        let half = Area {
            outlines: vec![vec![[0.0, 0.0], [5.0, 0.0], [0.0, 5.0]]],
            fill: Fill::Color([1.0; 4]),
        };
        assert_eq!(morphs[0].at(0.5), half);
        let Character::Text(field) = movie.characters[&3] else {
            panic!("not a text");
        };
        assert_eq!(field.size, 18.0);
        assert_eq!(field.align, TextAlign::Center);
        assert_eq!(field.color, [1.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_movie_borrows_clips_by_name() {
        // One shows a clip that only another has.
        let mut b = Builder::new();
        b.character(1, 4, 0x48);
        let at = b.timeline(HEADER + ROOT, &[(2, 0x60)])[0];
        let name = b.text("box");
        b.put(at, &(HAS_CLASS | 2).to_le_bytes());
        b.link(at + 0x48, name);
        let mut borrower = Movie::parse(&b.0).unwrap();
        let number = borrower.imports["box"];
        assert!(!borrower.characters.contains_key(&number));
        let Command::Place(place) = &borrower.root.frames[0].commands[0] else {
            panic!("shows nothing");
        };
        assert_eq!(place.character, Some(number));

        let mut b = Builder(movie());
        let list = b.grow(8 + 2 * 24);
        let name = b.text("box");
        b.link(HEADER + EXPORTS, list);
        b.link(list + 8, name);
        b.put(list + 16, &4u64.to_le_bytes());
        b.put(list + 32, &[0xFF; 24]);
        let lender = Movie::parse(&b.0).unwrap();
        assert_eq!(lender.exports, HashMap::from([("box".into(), 4)]));

        borrower.lend(&lender, 1);
        let characters = &borrower.characters;
        let Character::Clip(clip) = &characters[&number] else {
            panic!("not a clip");
        };
        let Command::Place(place) = &clip.frames[0].commands[0] else {
            panic!("shows nothing");
        };
        let Character::Shape(areas) = &characters[&place.character.unwrap()] else {
            panic!("not a shape");
        };
        let Fill::Picture { picture, .. } = areas[0].fill else {
            panic!("not a picture");
        };
        // Its texture comes after the borrower's own.
        let lent = Picture {
            texture: 1,
            size: [128, 64],
        };
        assert_eq!(characters[&picture], Character::Picture(lent));
        let Character::Picture(own) = characters[&1] else {
            panic!("not a picture");
        };
        assert_eq!(own.texture, 0);
    }

    #[test]
    fn gradients_run_downwards() {
        let mut b = Builder(Vec::new());
        let fill = b.grow(0x50);
        let table = b.grow(0x0C + 2 * 10);
        b.put(fill + 0x08, &[0x10]);
        let reach = 30.0 / GRADIENT_REACH;
        b.floats(fill + 0x18, &[0.0, -reach, reach, 0.0, 5.0, 7.0]);
        b.link(fill + 0x48, table);
        b.put(table + 2, &[2]);
        b.put(table + 0x0C, &[255, 0, 0, 255]);
        b.put(table + 0x16, &[0, 0, 255, 255, 0, 0, 0, 0, 255]);
        let Fill::Gradient(gradient) = read_fill(&b.0, fill, &HashMap::new()).unwrap() else {
            panic!("not a gradient");
        };
        // The first colour is at -1, so above the middle.
        assert_eq!(gradient.matrix, [0.0, 30.0, -30.0, 0.0, 5.0, 7.0]);
        let colors = [(0.0, [1.0, 0.0, 0.0, 1.0]), (1.0, [0.0, 0.0, 1.0, 1.0])];
        assert_eq!(gradient.stops, colors);
        assert!(!gradient.is_round);
        b.put(fill + 0x08, &[0x12]);
        let round = read_fill(&b.0, fill, &HashMap::new()).unwrap();
        let expected = Gradient {
            is_round: true,
            ..gradient
        };
        assert_eq!(round, Fill::Gradient(expected));
    }

    #[test]
    fn reads_what_a_timeline_does() {
        let movie = Movie::parse(&movie()).unwrap();
        let Character::Clip(clip) = &movie.characters[&4] else {
            panic!("not a clip");
        };
        assert_eq!(clip.middle, Some([1.0, 2.0, 3.0, 4.0]));
        assert_eq!(clip.part("off"), Some((0, 1)));
        assert_eq!(clip.part("on"), Some((2, 2)));
        assert_eq!(clip.part("push"), None);
        let first = Place {
            depth: 7,
            character: Some(2),
            matrix: Some([1.0, 0.0, 0.0, 1.0, 5.0, 6.0]),
            tint: None,
            ratio: None,
            halo: None,
            cuts_to: Some(9),
            name: Some("icon".into()),
            is_added: false,
        };
        assert_eq!(clip.frames[0].commands, [Command::Place(Box::new(first))]);
        let changed = Place {
            depth: 7,
            character: None,
            matrix: None,
            tint: Some(Tint {
                scale: [1.0, 1.0, 1.0, 0.5],
                add: [1.0, 0.0, 0.0, 0.0],
            }),
            ratio: Some(1.0),
            halo: Some(Halo {
                color: [1.0; 4],
                size: [20.0, 10.0],
                strength: 2.0,
            }),
            cuts_to: None,
            name: None,
            is_added: true,
        };
        let commands = [
            Command::Place(Box::new(changed)),
            Command::Remove { depth: 7 },
        ];
        assert_eq!(clip.frames[2].commands, commands);
    }

    #[test]
    fn broken_movies_do_not_panic() {
        let whole = movie();
        assert!(Movie::parse(b"nothing").is_err());
        for len in (0..whole.len()).step_by(3) {
            _ = Movie::parse(&whole[..len]);
        }
        for at in (0..whole.len()).step_by(8) {
            let mut broken = whole.clone();
            broken[at..at + 4].fill(0xFF);
            _ = Movie::parse(&broken);
            broken[at..at + 8].fill(0);
            broken[at] = 8;
            _ = Movie::parse(&broken);
        }
    }
}

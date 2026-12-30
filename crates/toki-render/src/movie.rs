//! Plays menu movies (`.iggy`) and turns their pictures into triangles.
//!
//! The scripts of the movies are not run. What they do with the timelines is
//! the same everywhere and built in here: a labelled part stops at its last
//! frame, only the one called `on` starts again.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use toki_formats::ems::Blend;
use toki_formats::iggy::{
    Area, Character, Command, Fill, Gradient, Halo, Matrix, Morph, Movie, Place, TextAlign,
    TextField, Timeline, Tint,
};

use crate::hud::{Align, HudPlace, HudText, Side, to_screen};
use crate::sprite::{Mesh, Vertex};

type Point = [f32; 2];
/// The corners of a shape without dents.
type Polygon = Vec<Point>;

pub(crate) const UNMOVED: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
/// The part that starts again at its end.
const LOOPING_PART: &str = "on";
/// Text starts this far inside of its field.
const TEXT_MARGIN: f32 = 2.0;
/// The HUD's font is this much smaller than the game's at the same size.
pub(crate) const TEXT_GROWS: f32 = 1.1;
/// Of a circle with a gradient.
const SLICES: usize = 24;
/// From the top of a line to the middle of its capitals, in font sizes.
const CAPITALS_MIDDLE: f32 = 0.64;

/// What the inner matrix does, then the outer one.
pub(crate) fn after(outer: &Matrix, inner: &Matrix) -> Matrix {
    let [x, y] = moved(outer, [inner[4], inner[5]]);
    let turned = |x: f32, y: f32| [outer[0] * x + outer[2] * y, outer[1] * x + outer[3] * y];
    let ([a, b], [c, d]) = (turned(inner[0], inner[1]), turned(inner[2], inner[3]));
    [a, b, c, d, x, y]
}

pub(crate) fn moved([a, b, c, d, tx, ty]: &Matrix, [x, y]: Point) -> Point {
    [a * x + c * y + tx, b * x + d * y + ty]
}

/// `None` for something squeezed to nothing.
fn inverse(&[a, b, c, d, x, y]: &Matrix) -> Option<Matrix> {
    let size = a * d - b * c;
    if size.abs() < 1e-9 {
        return None;
    }
    let turn = [d / size, -b / size, -c / size, a / size, 0.0, 0.0];
    let [x, y] = moved(&turn, [-x, -y]);
    Some([turn[0], turn[1], turn[2], turn[3], x, y])
}

/// Cuts an area into pieces without dents: at the height of each corner.
fn pieces(outlines: &[Vec<Point>]) -> Vec<Polygon> {
    let edges: Vec<[Point; 2]> = outlines
        .iter()
        .flat_map(|line| {
            let next = line.iter().cycle().skip(1);
            line.iter().zip(next).map(|(&a, &b)| [a, b])
        })
        .filter(|[a, b]| a[1] != b[1])
        .map(|[a, b]| if a[1] < b[1] { [a, b] } else { [b, a] })
        .collect();
    let mut heights: Vec<f32> = edges.iter().flatten().map(|p| p[1]).collect();
    heights.sort_by(f32::total_cmp);
    heights.dedup();
    let mut pieces = Vec::new();
    for band in heights.windows(2) {
        let [top, bottom] = [band[0], band[1]];
        let x_at = |[a, b]: &[Point; 2], y: f32| {
            a[0] + (b[0] - a[0]) * ((y - a[1]) / (b[1] - a[1])).clamp(0.0, 1.0)
        };
        let mut sides: Vec<[f32; 2]> = edges
            .iter()
            .filter(|[a, b]| a[1] <= top && b[1] >= bottom)
            .map(|edge| [x_at(edge, top), x_at(edge, bottom)])
            .collect();
        sides.sort_by(|a, b| (a[0] + a[1]).total_cmp(&(b[0] + b[1])));
        for &[[a, d], [b, c]] in sides.as_chunks::<2>().0 {
            if b - a + c - d > 0.0 {
                pieces.push(vec![[a, top], [b, top], [c, bottom], [d, bottom]]);
            }
        }
    }
    pieces
}

/// The pieces of a morphing shape and the areas that they fill, on the way from
/// its start (0) to its end (1).
fn morphed(morphs: &[Morph], ratio: f32) -> Vec<(Area, Vec<Polygon>)> {
    let areas = morphs.iter().map(|morph| morph.at(ratio));
    areas
        .map(|area| {
            let pieces = pieces(&area.outlines);
            (area, pieces)
        })
        .collect()
}

/// The part of a polygon where `distance` is not negative. It must be linear.
fn cut(polygon: &[Point], distance: impl Fn(Point) -> f32) -> Polygon {
    let mut kept = Vec::with_capacity(polygon.len() + 1);
    let next = polygon.iter().cycle().skip(1);
    for (&a, &b) in polygon.iter().zip(next) {
        let (at_a, at_b) = (distance(a), distance(b));
        if at_a >= 0.0 {
            kept.push(a);
        }
        if (at_a >= 0.0) != (at_b >= 0.0) {
            let share = at_a / (at_a - at_b);
            kept.push([a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share]);
        }
    }
    kept
}

/// The part of a polygon that is inside another.
fn common(polygon: &[Point], other: &[Point]) -> Polygon {
    let next = |i: usize| other[(i + 1) % other.len()];
    let doubled: f32 = (0..other.len())
        .map(|i| other[i][0] * next(i)[1] - next(i)[0] * other[i][1])
        .sum();
    let mut kept = polygon.to_vec();
    for (i, &a) in other.iter().enumerate() {
        let b = next(i);
        kept = cut(&kept, |p| {
            doubled.signum() * ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]))
        });
        if kept.len() < 3 {
            return Vec::new();
        }
    }
    kept
}

/// The nine cells of a shape around `middle`, and how each moves before
/// `matrix` so that only the middle is stretched.
fn cells(shape: &[Vec<Polygon>], middle: [f32; 4], matrix: &Matrix) -> Vec<(Polygon, Matrix)> {
    let points = || shape.iter().flatten().flatten();
    if points().next().is_none() {
        return Vec::new();
    }
    let along = |axis: usize| {
        let (low, high) = points().fold((f32::MAX, f32::MIN), |(low, high), p| {
            (low.min(p[axis]), high.max(p[axis]))
        });
        let grown = matrix[axis * 2].hypot(matrix[axis * 2 + 1]).max(1e-3);
        let [first, second] = [middle[axis], middle[axis + 2]].map(|v| v.clamp(low, high));
        let new = [low + (first - low) / grown, high - (high - second) / grown];
        let stretch = (new[1] - new[0]) / (second - first).max(1e-3);
        // From, until, scale and shift of each third.
        [
            [low, first, 1.0 / grown, low - low / grown],
            [first, second, stretch, new[0] - first * stretch],
            [second, high, 1.0 / grown, high - high / grown],
        ]
    };
    let (columns, rows) = (along(0), along(1));
    let mut cells = Vec::with_capacity(9);
    for [left, right, wide, x] in columns {
        for [top, bottom, tall, y] in rows {
            let cell = vec![[left, top], [right, top], [right, bottom], [left, bottom]];
            cells.push((cell, [wide, 0.0, 0.0, tall, x, y]));
        }
    }
    cells
}

/// A movie with its shapes ready to be drawn.
#[derive(Debug)]
pub struct MovieArt {
    movie: Movie,
    /// The pieces of each area of the shapes.
    pieces: HashMap<u16, Vec<Vec<Polygon>>>,
    /// The number of the movie's first texture among all.
    first_texture: usize,
}

impl MovieArt {
    pub fn new(movie: Movie, first_texture: usize) -> Self {
        let shapes = movie.characters.iter().filter_map(|(&number, c)| match c {
            Character::Shape(areas) => {
                let areas = areas.iter().map(|area| pieces(&area.outlines));
                Some((number, areas.collect()))
            }
            _ => None,
        });
        Self {
            pieces: shapes.collect(),
            movie,
            first_texture,
        }
    }
}

/// A timeline that is shown.
#[derive(Debug, Clone)]
struct Clip {
    /// `None` for the main timeline.
    number: Option<u16>,
    frame: usize,
    is_playing: bool,
    children: BTreeMap<u16, Child>,
}

#[derive(Debug, Clone)]
struct Child {
    number: u16,
    name: Option<String>,
    matrix: Matrix,
    tint: Tint,
    /// How far a morphing shape is.
    ratio: f32,
    halo: Option<Halo>,
    cuts_to: Option<u16>,
    is_added: bool,
    clip: Option<Clip>,
}

fn timeline(movie: &Movie, number: Option<u16>) -> &Timeline {
    match number.map(|n| movie.characters.get(&n)) {
        Some(Some(Character::Clip(timeline))) => timeline,
        _ => &movie.root,
    }
}

/// The part that a frame belongs to.
fn part_at(timeline: &Timeline, frame: usize) -> Option<&str> {
    let until = timeline.frames.get(..=frame)?;
    until.iter().rev().find_map(|f| f.label.as_deref())
}

impl Clip {
    fn new(movie: &Movie, number: Option<u16>) -> Self {
        let mut clip = Self {
            number,
            frame: 0,
            is_playing: number.is_some(),
            children: BTreeMap::new(),
        };
        clip.enter(movie, 0);
        clip
    }

    /// Does what the timeline says at this frame.
    fn enter(&mut self, movie: &Movie, frame: usize) {
        self.frame = frame;
        let Some(frame) = timeline(movie, self.number).frames.get(frame) else {
            return;
        };
        for command in &frame.commands {
            match command {
                Command::Remove { depth } => {
                    self.children.remove(depth);
                }
                Command::Place(place) => self.place(movie, place),
            }
        }
    }

    fn place(&mut self, movie: &Movie, place: &Place) {
        // Clips of other movies that nobody has filled in.
        let is_missing =
            |n: &u16| !movie.characters.contains_key(n) && movie.imports.values().any(|i| i == n);
        let character = place.character.filter(|n| !is_missing(n));
        let is_other = |child: &Child| character.is_some_and(|n| n != child.number);
        if self.children.get(&place.depth).is_none_or(is_other) {
            let Some(number) = character else {
                return;
            };
            let is_clip = matches!(movie.characters.get(&number), Some(Character::Clip(_)));
            let child = Child {
                number,
                name: None,
                matrix: UNMOVED,
                tint: Tint::NONE,
                ratio: 0.0,
                halo: None,
                cuts_to: None,
                is_added: false,
                clip: is_clip.then(|| Clip::new(movie, Some(number))),
            };
            self.children.insert(place.depth, child);
        }
        let Some(child) = self.children.get_mut(&place.depth) else {
            return;
        };
        child.matrix = place.matrix.unwrap_or(child.matrix);
        child.tint = place.tint.unwrap_or(child.tint);
        child.ratio = place.ratio.unwrap_or(child.ratio);
        child.halo = place.halo.or(child.halo);
        child.cuts_to = place.cuts_to.or(child.cuts_to);
        child.is_added |= place.is_added;
        if place.name.is_some() {
            child.name.clone_from(&place.name);
        }
    }

    /// Going back starts over, but keeps the clips that are still there.
    fn go(&mut self, movie: &Movie, frame: usize) {
        let mut from = self.frame + 1;
        let mut before = BTreeMap::new();
        if frame <= self.frame {
            before = std::mem::take(&mut self.children);
            from = 0;
        }
        for frame in from..=frame {
            self.enter(movie, frame);
        }
        for (depth, old) in before {
            if let Some(child) = self.children.get_mut(&depth)
                && child.number == old.number
            {
                child.clip = old.clip;
            }
        }
    }

    fn step(&mut self, movie: &Movie) {
        for child in self.children.values_mut() {
            if let Some(clip) = &mut child.clip {
                clip.step(movie);
            }
        }
        if !self.is_playing {
            return;
        }
        let timeline = timeline(movie, self.number);
        let next = timeline.frames.get(self.frame + 1);
        if next.is_some_and(|frame| frame.label.is_none()) {
            self.go(movie, self.frame + 1);
            return;
        }
        match part_at(timeline, self.frame) {
            Some(LOOPING_PART) => {
                let first = timeline.part(LOOPING_PART).map_or(0, |(first, _)| first);
                self.go(movie, first);
            }
            None if next.is_some() => self.go(movie, self.frame + 1),
            None if timeline.frames.len() > 1 => self.go(movie, 0),
            _ => self.is_playing = false,
        }
    }

    fn child(&self, name: &str) -> Option<&Child> {
        let mut children = self.children.values();
        children.find(|c| c.name.as_deref() == Some(name))
    }

    fn find_mut(&mut self, path: &str) -> Option<&mut Clip> {
        path.split('.').try_fold(self, |clip, name| {
            let mut children = clip.children.values_mut();
            let child = children.find(|c| c.name.as_deref() == Some(name))?;
            child.clip.as_mut()
        })
    }

    fn find(&self, path: &str) -> Option<&Clip> {
        path.split('.')
            .try_fold(self, |clip, name| clip.child(name)?.clip.as_ref())
    }
}

/// What a script changes about something with a name.
#[derive(Debug, Clone, Default)]
struct Change {
    is_hidden: bool,
    text: Option<String>,
    has_outline: bool,
    /// Red, green and blue of a text.
    color: Option<[f32; 3]>,
    picture: Option<ShownPicture>,
    place: Option<Point>,
    /// In the place of that of its matrix, which must not turn it.
    scale: Option<[f32; 2]>,
}

/// One of the textures instead of what the movie shows, this large.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShownPicture {
    pub texture: usize,
    pub size: [f32; 2],
    /// Where its top left corner is.
    pub corner: [f32; 2],
}

/// A movie that runs. Paths are the names of nested clips with dots between.
pub struct Player {
    art: Arc<MovieArt>,
    root: Clip,
    changes: HashMap<String, Change>,
}

/// Triangles, and the text over them.
#[derive(Debug, Default)]
pub(crate) struct Drawing {
    pub meshes: Vec<Mesh>,
    pub text: Vec<HudText>,
}

/// How the things inside of a clip look.
#[derive(Clone, Copy)]
struct Look<'a> {
    matrix: Matrix,
    tint: Tint,
    is_added: bool,
    masks: &'a [Vec<Polygon>],
    /// The middle of a stretched clip, for the shapes right in it.
    middle: Option<[f32; 4]>,
}

impl Player {
    pub fn new(art: Arc<MovieArt>) -> Self {
        Self {
            root: Clip::new(&art.movie, None),
            art,
            changes: HashMap::new(),
        }
    }

    /// One 60th of a second.
    pub fn step(&mut self) {
        self.root.step(&self.art.movie);
    }

    /// Plays a part of a clip from its start. Unknown names do nothing.
    pub fn play(&mut self, path: &str, label: &str) {
        let movie = &self.art.movie;
        if let Some(clip) = self.root.find_mut(path)
            && let Some((first, _)) = timeline(movie, clip.number).part(label)
        {
            clip.go(movie, first);
            clip.is_playing = true;
        }
    }

    /// Plays a part unless the clip is in it.
    pub fn keep(&mut self, path: &str, label: &str) {
        if self.part(path) != Some(label) {
            self.play(path, label);
        }
    }

    /// Stops a clip at a frame, counted from 0.
    pub fn stop_at(&mut self, path: &str, frame: usize) {
        let movie = &self.art.movie;
        if let Some(clip) = self.root.find_mut(path) {
            if clip.frame != frame && frame < timeline(movie, clip.number).frames.len() {
                clip.go(movie, frame);
            }
            clip.is_playing = false;
        }
    }

    /// Stops a clip at the start of a part.
    pub fn stop_on(&mut self, path: &str, label: &str) {
        let movie = &self.art.movie;
        let clip = self.root.find(path);
        let part = clip.and_then(|clip| timeline(movie, clip.number).part(label));
        if let Some((first, _)) = part {
            self.stop_at(path, first);
        }
    }

    /// The part a clip is in.
    pub fn part(&self, path: &str) -> Option<&str> {
        let clip = self.root.find(path)?;
        part_at(timeline(&self.art.movie, clip.number), clip.frame)
    }

    /// Whether a clip has played its part to the end.
    pub fn is_done(&self, path: &str) -> bool {
        self.root.find(path).is_none_or(|clip| !clip.is_playing)
    }

    fn change(&mut self, path: &str) -> &mut Change {
        self.changes.entry(path.to_owned()).or_default()
    }

    pub fn show(&mut self, path: &str, is_shown: bool) {
        self.change(path).is_hidden = !is_shown;
    }

    pub fn write(&mut self, path: &str, text: &str) {
        let change = self.change(path);
        if change.text.as_deref() != Some(text) {
            change.text = Some(text.to_owned());
        }
    }

    /// Gives a text a dark edge.
    pub fn outline(&mut self, path: &str) {
        self.change(path).has_outline = true;
    }

    /// Colours a text, or gives it back the colour that the movie has for it.
    pub fn color(&mut self, path: &str, color: Option<[f32; 3]>) {
        self.change(path).color = color;
    }

    /// Whether something was not hidden.
    pub fn is_shown(&self, path: &str) -> bool {
        self.changes.get(path).is_none_or(|c| !c.is_hidden)
    }

    pub fn set_picture(&mut self, path: &str, picture: Option<ShownPicture>) {
        self.change(path).picture = picture;
    }

    pub fn put(&mut self, path: &str, place: [f32; 2]) {
        self.change(path).place = Some(place);
    }

    /// Stretches something, or mirrors it with less than 0. Not for what is
    /// turned.
    pub fn scale(&mut self, path: &str, scale: [f32; 2]) {
        self.change(path).scale = Some(scale);
    }

    /// Where something is on the stage, and how it is coloured. `None` when it
    /// is not there now.
    pub(crate) fn place(&self, path: &str) -> Option<(Matrix, Tint)> {
        let mut at = (UNMOVED, Tint::NONE);
        let mut clip = Some(&self.root);
        let mut until = 0;
        for name in path.split('.') {
            let child = clip?.child(name)?;
            until += name.len();
            let matrix = self.matrix(child, &path[..until]);
            at = (after(&at.0, &matrix), at.1.after(&child.tint));
            clip = child.clip.as_ref();
            until += 1;
        }
        Some(at)
    }

    /// Where something is in the clip that holds it.
    pub fn own_place(&self, path: &str) -> Option<[f32; 2]> {
        let (parent, name) = match path.rsplit_once('.') {
            Some((parent, name)) => (self.root.find(parent)?, name),
            None => (&self.root, path),
        };
        let matrix = self.matrix(parent.child(name)?, path);
        Some([matrix[4], matrix[5]])
    }

    fn matrix(&self, child: &Child, path: &str) -> Matrix {
        let mut matrix = child.matrix;
        let change = self.changes.get(path);
        if let Some([x, y]) = change.and_then(|c| c.place) {
            matrix[4] = x;
            matrix[5] = y;
        }
        if let Some([x, y]) = change.and_then(|c| c.scale) {
            matrix[0] = x;
            matrix[3] = y;
        }
        matrix
    }

    /// Draws the movie, moved by `matrix`, for a screen of this size.
    pub(crate) fn draw(&self, matrix: Matrix, tint: Tint, size: (u32, u32), to: &mut Drawing) {
        let look = Look {
            matrix,
            tint,
            is_added: false,
            masks: &[],
            middle: None,
        };
        let first = to.meshes.len();
        self.draw_clip(&self.root, &mut String::new(), look, to);
        for vertex in to.meshes[first..].iter_mut().flat_map(|m| &mut m.vertices) {
            vertex.place = to_screen(vertex.place, Side::Center, size);
        }
    }

    fn draw_clip(&self, clip: &Clip, path: &mut String, look: Look, to: &mut Drawing) {
        // The mask that holds now, the last depth it cuts, and all masks.
        let mut mask: Option<(u16, Vec<Vec<Polygon>>)> = None;
        for (&depth, child) in &clip.children {
            let length = path.len();
            if let Some(name) = &child.name {
                if length > 0 {
                    path.push('.');
                }
                path.push_str(name);
            }
            let change = child.name.as_ref().and_then(|_| self.changes.get(path));
            if mask.as_ref().is_some_and(|(last, _)| depth > *last) {
                mask = None;
            }
            let matrix = if child.name.is_some() {
                self.matrix(child, path)
            } else {
                child.matrix
            };
            let look = Look {
                matrix: after(&look.matrix, &matrix),
                tint: look.tint.after(&child.tint),
                is_added: look.is_added || child.is_added,
                masks: mask.as_ref().map_or(look.masks, |(_, masks)| masks),
                middle: look.middle,
            };
            if let Some(last) = child.cuts_to {
                let mut found = Vec::new();
                self.mask(child, look.matrix, &mut found);
                let mut masks = look.masks.to_vec();
                masks.push(found);
                mask = Some((last, masks));
            } else if !change.is_some_and(|c| c.is_hidden) {
                self.draw_child(child, change, path, look, to);
            }
            path.truncate(length);
        }
    }

    fn draw_child(
        &self,
        child: &Child,
        change: Option<&Change>,
        path: &mut String,
        look: Look,
        to: &mut Drawing,
    ) {
        if let Some(halo) = child.halo {
            let mut lines = Vec::new();
            self.outlines(child, look.matrix, &mut lines);
            draw_halo(&lines, &halo, look, to);
            return;
        }
        if let Some(shown) = change.and_then(|c| c.picture) {
            draw_picture(shown, look, to);
            return;
        }
        match (&child.clip, self.art.movie.characters.get(&child.number)) {
            (Some(clip), _) => {
                let middle = timeline(&self.art.movie, clip.number).middle;
                self.draw_clip(clip, path, Look { middle, ..look }, to);
            }
            (_, Some(Character::Shape(areas))) => {
                let shape = &self.art.pieces[&child.number];
                let cells = look.middle.map(|middle| cells(shape, middle, &look.matrix));
                for (area, pieces) in areas.iter().zip(shape) {
                    let Some(cells) = &cells else {
                        if let Some(paint) = self.paint(area) {
                            draw_area(pieces, paint, look, to);
                        }
                        continue;
                    };
                    for (cell, moves) in cells {
                        let pieces = pieces.iter().map(|piece| common(piece, cell));
                        let pieces: Vec<_> = pieces.filter(|p| p.len() > 2).collect();
                        let look = Look {
                            matrix: after(&look.matrix, moves),
                            ..look
                        };
                        if let Some(paint) = self.paint(area) {
                            draw_area(&pieces, paint, look, to);
                        }
                    }
                }
            }
            (_, Some(Character::Morph(morphs))) => {
                for (area, pieces) in morphed(morphs, child.ratio) {
                    if let Some(paint) = self.paint(&area) {
                        draw_area(&pieces, paint, look, to);
                    }
                }
            }
            (_, Some(Character::Picture(picture))) => {
                let shown = ShownPicture {
                    texture: self.art.first_texture + picture.texture,
                    size: picture.size.map(|v| v as f32),
                    corner: [0.0; 2],
                };
                draw_picture(shown, look, to);
            }
            (_, Some(Character::Text(field))) => {
                if let Some(change) = change
                    && let Some(text) = &change.text
                {
                    let text = text_block(field, text, look);
                    to.text.extend(text.map(|text| HudText {
                        has_outline: change.has_outline,
                        color: match change.color {
                            Some([r, g, b]) => [r, g, b, text.color[3]],
                            None => text.color,
                        },
                        ..text
                    }));
                }
            }
            _ => {}
        }
    }

    fn paint<'a>(&self, area: &'a Area) -> Option<Paint<'a>> {
        Some(match &area.fill {
            Fill::Color(color) => Paint::Color(*color),
            Fill::Gradient(gradient) => Paint::Gradient(gradient),
            Fill::Picture {
                picture,
                matrix,
                repeats,
            } => {
                let Some(Character::Picture(p)) = self.art.movie.characters.get(picture) else {
                    return None;
                };
                let [w, h] = p.size.map(|v| v as f32);
                Paint::Picture {
                    texture: self.art.first_texture + p.texture,
                    matrix: after(matrix, &[w, 0.0, 0.0, h, 0.0, 0.0]),
                    repeats: *repeats,
                }
            }
        })
    }

    /// The edges of all shapes in something.
    fn outlines(&self, child: &Child, matrix: Matrix, to: &mut Vec<Vec<Point>>) {
        for child in child.clip.iter().flat_map(|clip| clip.children.values()) {
            self.outlines(child, after(&matrix, &child.matrix), to);
        }
        if let Some(Character::Shape(areas)) = self.art.movie.characters.get(&child.number) {
            let lines = areas.iter().flat_map(|area| &area.outlines);
            to.extend(lines.map(|line| line.iter().map(|&p| moved(&matrix, p)).collect()));
        }
    }

    /// All shapes of something, wherever they are filled.
    fn mask(&self, child: &Child, matrix: Matrix, to: &mut Vec<Polygon>) {
        if let Some(clip) = &child.clip {
            for child in clip.children.values() {
                self.mask(child, after(&matrix, &child.matrix), to);
            }
        }
        if let Some(Character::Morph(morphs)) = self.art.movie.characters.get(&child.number) {
            let areas = morphed(morphs, child.ratio);
            let pieces = areas.iter().flat_map(|(_, pieces)| pieces);
            to.extend(pieces.map(|piece| piece.iter().map(|&p| moved(&matrix, p)).collect()));
        }
        for piece in self
            .art
            .pieces
            .get(&child.number)
            .iter()
            .flat_map(|a| a.iter().flatten())
        {
            to.push(piece.iter().map(|&p| moved(&matrix, p)).collect());
        }
    }
}

enum Paint<'a> {
    Color([f32; 4]),
    Gradient(&'a Gradient),
    Picture {
        texture: usize,
        /// From 0 to 1 over the picture, to the shape.
        matrix: Matrix,
        repeats: bool,
    },
}

fn draw_picture(shown: ShownPicture, look: Look, to: &mut Drawing) {
    let ([w, h], [x, y]) = (shown.size, shown.corner);
    let corners = vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    let paint = Paint::Picture {
        texture: shown.texture,
        matrix: [w, 0.0, 0.0, h, x, y],
        repeats: false,
    };
    draw_area(&[corners], paint, look, to);
}

/// The light outside of these outlines. A blurred edge has half of its light
/// where the edge was, and none half a blur away.
fn draw_halo(lines: &[Vec<Point>], halo: &Halo, look: Look, to: &mut Drawing) {
    /// Of the rounding at a corner.
    const CORNER_STEPS: u8 = 6;
    let Tint { scale, add } = look.tint;
    let color: [f32; 4] = std::array::from_fn(|i| scale[i] * halo.color[i] + add[i]);
    let half = halo.size.map(|v| v / 2.0);
    let vertex = |place: Point, strength: f32| Vertex {
        place,
        uv: [0.0; 2],
        color: [color[0], color[1], color[2], color[3] * strength.min(1.0)],
        add: [0.0; 4],
    };
    let mut vertices = Vec::new();
    for line in lines {
        let mut line = line.clone();
        line.dedup();
        if line.len() > 1 && line.first() == line.last() {
            line.pop();
        }
        let next = line.iter().cycle().skip(1);
        let doubled: f32 = (line.iter().zip(next.clone()))
            .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
            .sum();
        // The directions away from the shape at each edge, as angles.
        let ways: Vec<f32> = (line.iter().zip(next.clone()))
            .map(|(a, b)| {
                let [x, y] = [b[0] - a[0], b[1] - a[1]].map(|v| v * doubled.signum());
                (-x).atan2(y)
            })
            .collect();
        let far = |p: Point, way: f32| {
            let place = [p[0] + way.cos() * half[0], p[1] + way.sin() * half[1]];
            vertex(place, 0.0)
        };
        let near = |p: Point| vertex(p, halo.strength / 2.0);
        for (i, (&a, &b)) in line.iter().zip(next).enumerate() {
            let (way, after) = (ways[i], ways[(i + 1) % ways.len()]);
            vertices.extend([near(a), near(b), far(b, way)]);
            vertices.extend([near(a), far(b, way), far(a, way)]);
            use std::f32::consts::{PI, TAU};
            let turn = (after - way + PI).rem_euclid(TAU) - PI;
            // At a dent the lights of both edges already meet.
            if turn * doubled > 0.0 {
                let at = |step: u8| way + turn * f32::from(step) / f32::from(CORNER_STEPS);
                for step in 0..CORNER_STEPS {
                    vertices.extend([near(b), far(b, at(step)), far(b, at(step + 1))]);
                }
            }
        }
    }
    if color[3] > 0.0 && !vertices.is_empty() {
        to.meshes.push(Mesh {
            texture: None,
            repeats: false,
            blend: if look.is_added {
                Blend::Add
            } else {
                Blend::Alpha
            },
            vertices,
        });
    }
}

fn draw_area(pieces: &[Polygon], paint: Paint, look: Look, to: &mut Drawing) {
    let Tint { scale, add } = look.tint;
    if scale[3] <= 0.0 && add[3] <= 0.0 {
        return;
    }
    let mut shown: Vec<Polygon> = pieces
        .iter()
        .map(|piece| piece.iter().map(|&p| moved(&look.matrix, p)).collect())
        .collect();
    for mask in look.masks {
        shown = shown
            .iter()
            .flat_map(|piece| mask.iter().map(|other| common(piece, other)))
            .filter(|piece| piece.len() > 2)
            .collect();
    }
    let blend = if look.is_added {
        Blend::Add
    } else {
        Blend::Alpha
    };
    let mut vertices = Vec::new();
    let mut fan = |piece: &[Point], vertex: &dyn Fn(Point) -> Vertex| {
        for pair in piece.get(1..).unwrap_or_default().windows(2) {
            vertices.extend([piece[0], pair[0], pair[1]].map(vertex));
        }
    };
    let tinted = |color: [f32; 4]| std::array::from_fn(|i| scale[i] * color[i] + add[i]);
    let plain = |place, color| Vertex {
        place,
        uv: [0.0; 2],
        color: tinted(color),
        add: [0.0; 4],
    };
    let (mut texture, mut repeats) = (None, false);
    match paint {
        Paint::Color(color) => {
            for piece in &shown {
                fan(piece, &|place| plain(place, color));
            }
        }
        Paint::Gradient(Gradient {
            is_round,
            matrix,
            stops,
        }) => {
            let Some(back) = inverse(&after(&look.matrix, matrix)) else {
                return;
            };
            // A circle is made of slices, over which the colours change in one
            // direction.
            let slices = if *is_round { SLICES } else { 1 };
            let angle = std::f32::consts::TAU / slices as f32;
            let slice = |i: usize, piece: &[Point]| {
                if !is_round {
                    return piece.to_vec();
                }
                let [from, until] = [i, i + 1].map(|i| (i as f32 * angle).sin_cos());
                let side = |(sin, cos): (f32, f32), p: Point| {
                    let [x, y] = moved(&back, p);
                    cos * y - sin * x
                };
                cut(&cut(piece, |p| side(from, p)), |p| -side(until, p))
            };
            let share = |i: usize, p: Point| {
                let [x, y] = moved(&back, p);
                if !is_round {
                    return (x + 1.0) / 2.0;
                }
                let (sin, cos) = ((i as f32 + 0.5) * angle).sin_cos();
                (x * cos + y * sin) / (angle / 2.0).cos()
            };
            let mut bands = vec![(f32::MIN, f32::MIN, 0, 0)];
            bands[0].1 = stops.first().map_or(f32::MAX, |s| s.0);
            for (i, pair) in stops.windows(2).enumerate() {
                bands.push((pair[0].0, pair[1].0, i, i + 1));
            }
            if let Some(last) = stops.last() {
                bands.push((last.0, f32::MAX, stops.len() - 1, stops.len() - 1));
            }
            for (from, until, first, last) in bands {
                let (Some(first), Some(last)) = (stops.get(first), stops.get(last)) else {
                    continue;
                };
                let slices = (0..slices).flat_map(|i| shown.iter().map(move |piece| (i, piece)));
                for (i, piece) in slices {
                    let share = |p: Point| share(i, p);
                    let piece = cut(&slice(i, piece), |p| share(p) - from);
                    let piece = cut(&piece, |p| until - share(p));
                    fan(&piece, &|place| {
                        let way = (share(place) - first.0) / (last.0 - first.0).max(1e-6);
                        let way = way.clamp(0.0, 1.0);
                        let color = |i: usize| first.1[i] + (last.1[i] - first.1[i]) * way;
                        plain(place, std::array::from_fn(color))
                    });
                }
            }
        }
        Paint::Picture {
            texture: shown_texture,
            matrix,
            repeats: is_repeated,
        } => {
            let Some(back) = inverse(&after(&look.matrix, &matrix)) else {
                return;
            };
            texture = Some(shown_texture);
            repeats = is_repeated;
            for piece in &shown {
                fan(piece, &|place| Vertex {
                    place,
                    uv: moved(&back, place),
                    color: scale,
                    add,
                });
            }
        }
    }
    if !vertices.is_empty() {
        to.meshes.push(Mesh {
            texture,
            repeats,
            blend,
            vertices,
        });
    }
}

/// Text is never turned or cut.
fn text_block(field: &TextField, text: &str, look: Look) -> Option<HudText> {
    let Tint { scale, add } = look.tint;
    let color: [f32; 4] = std::array::from_fn(|i| scale[i] * field.color[i] + add[i]);
    if text.is_empty() || color[3] <= 0.0 {
        return None;
    }
    let [left, top, right, _] = field.bounds;
    let (x, align) = match field.align {
        TextAlign::Left => (left + TEXT_MARGIN, Align::Left),
        TextAlign::Right => (right - TEXT_MARGIN, Align::Right),
        TextAlign::Center => ((left + right) / 2.0, Align::Center),
    };
    let y = top + TEXT_MARGIN + field.size * CAPITALS_MIDDLE;
    let [x, y] = moved(&look.matrix, [x, y]);
    let grown = |[a, b]: Point| a.hypot(b);
    let [wide, tall] = [
        grown([look.matrix[0], look.matrix[1]]),
        grown([look.matrix[2], look.matrix[3]]),
    ];
    Some(HudText {
        place: HudPlace::Layout {
            side: Side::Center,
            x,
            y,
            align,
        },
        lines: text.lines().map(str::to_owned).collect(),
        size: field.size * tall * TEXT_GROWS,
        color: color.map(|v| v.clamp(0.0, 1.0)),
        has_outline: false,
        max_width: Some((right - left - 2.0 * TEXT_MARGIN) * wide),
        accent: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::iggy::Frame;

    fn area(polygon: &[Point]) -> f32 {
        let next = polygon.iter().cycle().skip(1);
        let doubled = polygon.iter().zip(next);
        (doubled.map(|(a, b)| a[0] * b[1] - b[0] * a[1]).sum::<f32>() / 2.0).abs()
    }

    fn total(pieces: &[Polygon]) -> f32 {
        pieces.iter().map(|p| area(p)).sum()
    }

    const SQUARE: [Point; 4] = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];

    #[test]
    fn cuts_holes_and_dents() {
        let hole = vec![[2.0, 2.0], [4.0, 2.0], [4.0, 5.0], [2.0, 5.0]];
        assert_eq!(total(&pieces(&[SQUARE.to_vec(), hole])), 94.0);
        let dented = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [5.0, 5.0],
            [0.0, 10.0],
        ];
        assert_eq!(total(&pieces(&[dented])), 75.0);
    }

    #[test]
    fn keeps_what_two_shapes_share() {
        let moved: Polygon = SQUARE.iter().map(|[x, y]| [x + 6.0, y - 3.0]).collect();
        assert_eq!(area(&common(&SQUARE, &moved)), 28.0);
        let backwards: Polygon = moved.iter().rev().copied().collect();
        assert_eq!(area(&common(&SQUARE, &backwards)), 28.0);
        let far: Polygon = SQUARE.iter().map(|[x, y]| [x + 60.0, *y]).collect();
        assert!(common(&SQUARE, &far).is_empty());
    }

    #[test]
    fn only_the_middle_is_stretched() {
        let shape = [vec![vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ]]];
        let matrix = [4.0, 0.0, 0.0, 2.0, 0.0, 0.0];
        let cells = cells(&shape, [2.0, 2.0, 8.0, 8.0], &matrix);
        assert_eq!(cells.len(), 9);
        let places = |cell: usize| {
            let (corners, moves) = &cells[cell];
            let whole = after(&matrix, moves);
            [corners[0], corners[2]].map(|p| moved(&whole, p))
        };
        assert_eq!(places(0), [[0.0, 0.0], [2.0, 2.0]]);
        assert_eq!(places(4), [[2.0, 2.0], [38.0, 18.0]]);
        assert_eq!(places(8), [[38.0, 18.0], [40.0, 20.0]]);
    }

    #[test]
    fn a_matrix_and_its_inverse_cancel() {
        let matrix = [2.0, 0.5, -1.0, 3.0, 7.0, -4.0];
        let both = after(&inverse(&matrix).unwrap(), &matrix);
        for (got, wanted) in both.iter().zip(UNMOVED) {
            assert!((got - wanted).abs() < 1e-5, "{both:?}");
        }
        assert_eq!(inverse(&[0.0, 0.0, 0.0, 1.0, 5.0, 5.0]), None);
    }

    fn place(character: Option<u16>, x: f32, name: Option<&str>) -> Command {
        Command::Place(Box::new(Place {
            depth: 1,
            character,
            matrix: Some([1.0, 0.0, 0.0, 1.0, x, 0.0]),
            tint: None,
            ratio: None,
            halo: None,
            cuts_to: None,
            name: name.map(str::to_owned),
            is_added: false,
        }))
    }

    /// A clip with the parts `start` (3 frames) and `on` (2), which moves a
    /// square to the right.
    fn player() -> Player {
        let labels = [Some("start"), None, None, Some("on"), None];
        let frames = labels.iter().enumerate().map(|(i, label)| Frame {
            label: label.map(str::to_owned),
            commands: vec![place((i == 0).then_some(1), i as f32, None)],
        });
        let clip = Timeline {
            middle: None,
            frames: frames.collect(),
        };
        let square = Area {
            outlines: vec![SQUARE.to_vec()],
            fill: Fill::Color([1.0; 4]),
        };
        let movie = Movie {
            imports: HashMap::new(),
            exports: HashMap::new(),
            size: [1280, 720],
            characters: HashMap::from([
                (1, Character::Shape(vec![square])),
                (2, Character::Clip(clip)),
            ]),
            root: Timeline {
                middle: None,
                frames: vec![Frame {
                    label: None,
                    commands: vec![place(Some(2), 100.0, Some("box"))],
                }],
            },
        };
        Player::new(Arc::new(MovieArt::new(movie, 0)))
    }

    fn left(player: &Player) -> f32 {
        let mut drawing = Drawing::default();
        player.draw(UNMOVED, Tint::NONE, (1280, 720), &mut drawing);
        let places = drawing.meshes[0].vertices.iter().map(|v| v.place[0]);
        places.fold(f32::MAX, f32::min)
    }

    #[test]
    fn a_part_stops_at_its_end_and_on_repeats() {
        let mut player = player();
        let mut seen = vec![left(&player)];
        for _ in 0..4 {
            player.step();
            seen.push(left(&player));
        }
        assert_eq!(seen, [100.0, 101.0, 102.0, 102.0, 102.0]);
        assert!(player.is_done("box"));
        player.play("box", "on");
        let seen: Vec<_> = (0..4)
            .map(|_| {
                let at = left(&player);
                player.step();
                at
            })
            .collect();
        assert_eq!(seen, [103.0, 104.0, 103.0, 104.0]);
        player.play("box", "start");
        assert_eq!((player.part("box"), left(&player)), (Some("start"), 100.0));
    }

    #[test]
    fn morphing_shapes_change_and_cut() {
        let area = |size: f32| Area {
            outlines: vec![SQUARE.map(|[x, y]| [x * size, y]).to_vec()],
            fill: Fill::Color([1.0; 4]),
        };
        let morph = Morph {
            start: area(1.0),
            end: area(3.0),
        };
        let at = |depth, character, ratio, cuts_to| {
            Command::Place(Box::new(Place {
                depth,
                character,
                matrix: None,
                tint: None,
                ratio,
                halo: None,
                cuts_to,
                name: None,
                is_added: false,
            }))
        };
        let root = |commands| Timeline {
            middle: None,
            frames: vec![Frame {
                label: None,
                commands,
            }],
        };
        let characters = HashMap::from([
            (1, Character::Shape(vec![area(9.0)])),
            (2, Character::Morph(vec![morph])),
        ]);
        let right = |root| {
            let movie = Movie {
                imports: HashMap::new(),
                exports: HashMap::new(),
                size: [1280, 720],
                characters: characters.clone(),
                root,
            };
            let mut drawing = Drawing::default();
            let player = Player::new(Arc::new(MovieArt::new(movie, 0)));
            player.draw(UNMOVED, Tint::NONE, (1280, 720), &mut drawing);
            let places = drawing.meshes[0].vertices.iter().map(|v| v.place[0]);
            places.fold(f32::MIN, f32::max)
        };
        assert_eq!(right(root(vec![at(1, Some(2), Some(0.5), None)])), 20.0);
        let mask = at(1, Some(2), Some(1.0), Some(5));
        assert_eq!(right(root(vec![mask, at(2, Some(1), None, None)])), 30.0);
    }

    #[test]
    fn a_halo_is_only_outside() {
        let look = Look {
            matrix: UNMOVED,
            tint: Tint::NONE,
            is_added: true,
            masks: &[],
            middle: None,
        };
        let halo = Halo {
            color: [1.0; 4],
            size: [4.0, 4.0],
            strength: 1.0,
        };
        for line in [SQUARE.to_vec(), SQUARE.iter().rev().copied().collect()] {
            let mut drawing = Drawing::default();
            draw_halo(&[line], &halo, look, &mut drawing);
            let vertices = &drawing.meshes[0].vertices;
            let size: f32 = (vertices.as_chunks::<3>().0.iter())
                .map(|corners| area(&corners.map(|v| v.place)))
                .sum();
            // Four bands of 10 by 2, and corners of a bit less than a circle.
            assert!((92.0..92.6).contains(&size), "{size}");
            for v in vertices {
                let is_inside = v.place.iter().all(|&x| x > 0.01 && x < 9.99);
                assert!(!is_inside, "{v:?}");
                assert!(v.color[3] == 0.0 || v.color[3] == 0.5);
            }
        }
    }

    #[test]
    fn scripts_can_hide_and_move() {
        let mut player = player();
        player.put("box", [40.0, 0.0]);
        assert_eq!(left(&player), 40.0);
        assert_eq!(player.place("box").unwrap().0[4], 40.0);
        player.scale("box", [-2.0, 1.0]);
        assert_eq!(left(&player), 20.0);
        player.show("box", false);
        let mut drawing = Drawing::default();
        player.draw(UNMOVED, Tint::NONE, (1280, 720), &mut drawing);
        assert!(drawing.meshes.is_empty());
    }
}

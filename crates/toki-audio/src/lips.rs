//! Moves the mouth of a fighter who speaks: `CharaSub798` in the decomp
//! (0x140290110 to 0x140290760).
//!
//! Only the machine that plays the voices knows which one it picked, so the
//! mouths are not part of the battle.

use std::sync::Arc;

use toki_formats::lips::LipFile;

/// Share of a blend per tick, for a mouth that opens or changes and for one
/// that closes.
const SPEED: f32 = 0.4 * 0.5;
const CLOSING_SPEED: f32 = 0.15 * 0.5;
/// How much the mouth covers of the face below (`Chara::vf126`).
const COVERS: f32 = 0.99;

/// Clips of the face that are mixed, each with its share. What is missing to 1
/// is the face without a voice.
pub type MouthMix = Vec<(i16, f32)>;

/// What a blend goes to: a clip, or the face as it was when the line began.
type Shown = Option<i16>;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    index: usize,
    frame: f32,
    /// The mouth only closes.
    is_over: bool,
}

#[derive(Debug, Default)]
pub struct Lips {
    pub file: Option<Arc<LipFile>>,
    line: Option<Line>,
    /// The clip of the last tick.
    clip: i16,
    target: Shown,
    blend: f32,
    /// The mix that the blend began with, and the one of now.
    from: Vec<(Shown, f32)>,
    now: Vec<(Shown, f32)>,
}

impl Lips {
    pub fn new(file: Option<Arc<LipFile>>) -> Self {
        Self {
            file,
            ..Self::default()
        }
    }

    /// `Mob::PlayBodyMotion` (0x1400d2f60): starts a line.
    pub fn speak(&mut self, line: u32) {
        let Some(file) = &self.file else {
            return;
        };
        if (line as usize) < file.lines.len() {
            self.line = Some(Line {
                index: line as usize,
                frame: 0.0,
                is_over: false,
            });
        } else if let Some(line) = &mut self.line {
            line.frame = 0.0;
        }
        self.target = None;
        self.blend = 1.0;
        self.now = vec![(None, 1.0)];
        self.from.clear();
    }

    /// `CharaSub798::Func03B0`, for a tick.
    pub fn advance(&mut self) {
        let (Some(line), Some(file)) = (&mut self.line, &self.file) else {
            self.clip = 0;
            return;
        };
        if line.is_over && self.blend >= 1.0 {
            self.line = None;
            self.clip = 0;
            return;
        }
        let mut clip = 0;
        if !line.is_over {
            let data = &file.lines[line.index];
            clip = data.clip(line.frame);
            line.frame += 1.0;
            if line.frame > data.frames as f32 {
                line.is_over = true;
                clip = 0;
            }
        }
        if clip != self.clip {
            self.clip = clip;
            self.target = Some(clip);
            self.from = std::mem::take(&mut self.now);
            self.blend = 0.0;
        }
        if self.blend < 1.0 {
            // 0 and its like of the other expressions are closed.
            let closes = clip % toki_formats::lips::MOUTHS == 0;
            self.blend += if closes { CLOSING_SPEED } else { SPEED };
            self.blend = self.blend.min(1.0);
        }
        self.now.clear();
        self.now.push((self.target, self.blend));
        for &(shown, share) in &self.from {
            let share = share * (1.0 - self.blend);
            match self.now.iter_mut().find(|(s, _)| *s == shown) {
                Some((_, sum)) => *sum += share,
                None if share > 0.0 => self.now.push((shown, share)),
                None => {}
            }
        }
    }

    /// The mouth of now, or nothing for a fighter who is silent.
    pub fn mix(&self) -> MouthMix {
        if self.line.is_none() {
            return MouthMix::new();
        }
        let clips = self.now.iter();
        clips
            .filter_map(|(shown, share)| Some(((*shown)?, share * COVERS)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::lips::{LipKey, LipLine};

    use super::*;

    fn lips() -> Lips {
        let key = |frame, mouth| LipKey {
            frame,
            mouth,
            expression: 0,
        };
        let line = LipLine {
            frames: 20,
            keys: vec![key(1, 0), key(3, 1), key(10, 4)],
        };
        let lines = vec![LipLine::default(), line];
        Lips::new(Some(Arc::new(LipFile { lines })))
    }

    #[test]
    fn a_mouth_opens_changes_and_closes() {
        let mut lips = lips();
        lips.advance();
        assert!(lips.mix().is_empty());
        lips.speak(1);
        let mut mixes = Vec::new();
        for _ in 0..60 {
            lips.advance();
            mixes.push(lips.mix());
        }
        // Closed at first, so the face stays as it is.
        assert!(mixes[..3].iter().all(Vec::is_empty), "{mixes:?}");
        // From frame 3 on it opens, by a fifth per tick.
        let share = |tick: usize, clip: i16| {
            let found = mixes[tick].iter().find(|(c, _)| *c == clip);
            found.map_or(0.0, |(_, share)| *share)
        };
        assert!((share(3, 1) - 0.2 * COVERS).abs() < 1e-5);
        assert!((share(8, 1) - COVERS).abs() < 1e-5);
        assert!((share(9, 4) - 0.2 * COVERS).abs() < 1e-5);
        assert!((share(9, 1) - 0.8 * COVERS).abs() < 1e-5);
        // It closes slowly, then the face is free again.
        assert!((share(20, 0) - 0.075 * COVERS).abs() < 1e-5);
        assert!(!mixes[32].is_empty());
        assert!(mixes[36].is_empty());
    }

    #[test]
    fn a_line_that_is_not_there_moves_nothing() {
        let mut lips = lips();
        lips.speak(7);
        lips.advance();
        assert!(lips.mix().is_empty());
        let mut none = Lips::default();
        none.speak(0);
        none.advance();
        assert!(none.mix().is_empty());
    }
}

//! The effects of the buses that battle sounds go through. They make quiet
//! sounds much louder and keep loud ones in check, so a cue's own volume says
//! little without them.
//!
//! Read from the sound library in `DBXV2.exe`: 0x1409e5054 (compressor),
//! 0x1409e541c (limiter) and 0x1409e4f40, which both use.

use toki_formats::acf::Compressor;

/// The effects of a bus, one after the other.
#[derive(Debug, Default)]
pub struct Chain(Vec<Stage>);

#[derive(Debug)]
struct Stage {
    settings: Compressor,
    rate: f32,
    /// Volume at the end of the last block.
    gain: f32,
}

impl Chain {
    pub fn new(effects: &[Compressor], rate: f32) -> Self {
        let stage = |settings: &Compressor| Stage {
            settings: *settings,
            rate,
            gain: settings.gain,
        };
        Self(effects.iter().map(stage).collect())
    }

    /// Changes a block of samples, left and right in turn.
    pub fn run(&mut self, block: &mut [f32]) {
        for stage in &mut self.0 {
            stage.run(block);
        }
    }
}

impl Stage {
    fn run(&mut self, block: &mut [f32]) {
        let len = (block.len() / 2) as f32;
        let frames = block.as_chunks_mut::<2>().0;
        // Both sides get the volume of the louder one.
        let level = [0, 1].map(|side| {
            let squares = frames.iter().map(|f| f[side] * f[side]);
            if self.settings.by_peak {
                // The library does compare the square here.
                squares.fold(0.0, f32::max)
            } else {
                (squares.sum::<f32>() / len).sqrt()
            }
        });
        let target = self.target(level[0].max(level[1]));
        let from = self.gain;
        let ms = if target < from {
            self.settings.attack
        } else {
            self.settings.release
        };
        let share = (len * 1000.0 / (ms * self.rate).max(1.0)).min(1.0);
        self.gain += (target - from) * share;
        for (i, frame) in frames.iter_mut().enumerate() {
            let gain = from + (self.gain - from) * (i + 1) as f32 / len;
            frame.iter_mut().for_each(|s| *s *= gain);
        }
    }

    fn target(&self, level: f32) -> f32 {
        let Compressor {
            threshold,
            ratio,
            gain,
            ..
        } = self.settings;
        if level <= threshold {
            return gain;
        }
        gain * (threshold + (level - threshold) / ratio) / level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: f32 = 48_000.0;

    fn settings() -> Compressor {
        Compressor {
            threshold: 0.2,
            ratio: 4.0,
            attack: 10.0,
            release: 50.0,
            gain: 2.0,
            by_peak: false,
        }
    }

    /// What comes out of a steady level after a while.
    fn settle(chain: &mut Chain, level: f32) -> f32 {
        let mut block = [0.0; 256];
        for _ in 0..200 {
            block.fill(level);
            chain.run(&mut block);
        }
        block[255]
    }

    #[test]
    fn quiet_sounds_get_louder_and_loud_ones_less_so() {
        let mut chain = Chain::new(&[settings()], RATE);
        assert!((settle(&mut chain, 0.1) - 0.2).abs() < 1e-4);
        // 0.2 and a quarter of the rest, twice as loud.
        assert!((settle(&mut chain, 0.6) - 0.6).abs() < 1e-3);
        assert!((settle(&mut chain, 0.1) - 0.2).abs() < 1e-3);
    }

    #[test]
    fn a_limiter_holds_its_level() {
        let limiter = Compressor {
            ratio: f32::INFINITY,
            threshold: 0.8,
            gain: 1.0,
            by_peak: true,
            ..settings()
        };
        let mut chain = Chain::new(&[limiter], RATE);
        assert!((settle(&mut chain, 0.5) - 0.5).abs() < 1e-4);
        // By the square of the peak.
        assert!((settle(&mut chain, 2.0) - 2.0 * 0.8 / 4.0).abs() < 1e-3);
    }

    #[test]
    fn the_louder_side_counts_for_both() {
        let mut chain = Chain::new(&[settings()], RATE);
        let mut block = [0.0; 256];
        for _ in 0..200 {
            for frame in block.as_chunks_mut::<2>().0 {
                *frame = [0.6, 0.1];
            }
            chain.run(&mut block);
        }
        assert!((block[254] / block[255] - 6.0).abs() < 1e-3);
    }
}

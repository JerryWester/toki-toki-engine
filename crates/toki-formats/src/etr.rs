//! `#ETR` (Effect Trace / Ribbon) parser.
//!
//! Layout comes directly from `xgcore/Eva/EmTrace.h` and `EmTraceVertex.cpp`
//! (`EMT_HEADER`, `EMT_EMITTER`, `EMT_NODE_PARAM`, `EMT_ANIMATION`,
//! `EMT_TRACK`, `EMT_TEXTURE`, `EMT_UV_SEQUENCE`, `EMT_UV_KEY`).

use crate::bin_util::*;
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#ETR";

/// `EMT_EMITTER::shape` vertex attribute bitmask (`EmTrace.h`).
pub mod shape_flags {
    pub const POSITION: i32 = 0x01;
    pub const NORMAL: i32 = 0x02;
    pub const UV0: i32 = 0x04;
    pub const UV1: i32 = 0x08;
    pub const COLOR: i32 = 0x40;
    pub const TANGENT: i32 = 0x80;
}

/// `EMT_EMITTER::flags` (`EmTraceEmitter::m_flags`).
pub mod emitter_flags {
    pub const CAMERA_FACING: u32 = 0x0000_0001;
    pub const SHARED_COLOR: u32 = 0x0000_0004;
    pub const SPAWN_BY_DISTANCE: u32 = 0x0000_0008;
    pub const FADE_TOGETHER: u32 = 0x0000_0010;
    pub const HOLD_AGE: u32 = 0x0000_0100;
    pub const HOLD_UV: u32 = 0x0000_0200;
    pub const STOP_UV: u32 = 0x0001_0000;
    pub const UV_PER_NODE: u32 = 0x0002_0000;
    pub const UV_AROUND: u32 = 0x0004_0000;
    pub const HIDDEN: u32 = 0x2000_0000;
    pub const MIRRORED: u32 = 0x4000_0000;
}

/// `EMT_ANIMATION::flags`.
pub mod anim_flags {
    pub const BASE_SPACE: u8 = 0x01;
    pub const LIVE_ONLY: u8 = 0x02;
    pub const LOOP: u8 = 0x10;
}

/// One animated channel in an [`EtrAnimation`] (`EMT_TRACK`, 16 bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EtrTrack {
    pub clock: u8,
    pub row: u8,
    /// Low 4 bits = component (`0..3`), bits 4..7 = interpolation (`0x00` step, `0x10` linear).
    pub component_interp: u16,
    pub times: Vec<i16>,
    pub values: Vec<f32>,
}

impl EtrTrack {
    pub fn component(&self) -> usize {
        (self.component_interp & 0x0F) as usize
    }

    pub fn is_linear(&self) -> bool {
        (self.component_interp & 0xF0) == 0x10
    }

    /// Evaluates the track at `time` (in frames, matching `EmTraceEngine::animate`).
    pub fn evaluate(&self, time: f32) -> Option<f32> {
        let n = self.times.len().min(self.values.len());
        if n == 0 {
            return None;
        }
        if n == 1 || time <= self.times[0] as f32 {
            return Some(self.values[0]);
        }
        if time >= self.times[n - 1] as f32 {
            return Some(self.values[n - 1]);
        }
        let mut i0 = 0usize;
        for i in 0..n - 1 {
            if time >= self.times[i] as f32 {
                i0 = i;
            } else {
                break;
            }
        }
        if !self.is_linear() {
            Some(self.values[i0])
        } else {
            let t0 = self.times[i0] as f32;
            let t1 = self.times[i0 + 1] as f32;
            let span = t1 - t0;
            let ratio = if span > 0.0 { (time - t0) / span } else { 0.0 };
            Some(self.values[i0] * (1.0 - ratio) + self.values[i0 + 1] * ratio)
        }
    }
}

/// A group of tracks with an element type (`EMT_ANIMATION`, 8 bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EtrAnimation {
    pub kind: u8,
    pub flags: u8,
    pub tracks: Vec<EtrTrack>,
}

/// One UV sequence frame (`EMT_UV_KEY`, 20 bytes).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EtrUvKey {
    pub frame: i32,
    pub u: f32,
    pub v: f32,
    pub width: f32,
    pub height: f32,
}

/// UV mode of an [`EtrTexture`].
#[derive(Debug, Clone, PartialEq)]
pub enum EtrUvMode {
    Fixed([f32; 4]),
    Scroll([f32; 2]),
    Sequence { length: i32, keys: Vec<EtrUvKey> },
}

/// One texture layer of an [`EtrEmitter`] (`EMT_TEXTURE`).
#[derive(Debug, Clone, PartialEq)]
pub struct EtrTexture {
    pub texture_index: u8,
    pub address: u8,
    pub filter: u8,
    pub uv_mode: EtrUvMode,
}

/// Per-node appearance and motion parameters (`EMT_NODE_PARAM`, `0x38` bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EtrNodeParam {
    pub colors: [[f32; 4]; 2],
    pub width: f32,
    /// Outline sides; `> 2` selects a curved extruded strip.
    pub sides: i16,
    pub life: i16,
    pub elements: Vec<EtrAnimation>,
    pub animation: EtrAnimation,
}

/// One ribbon strip inside a `#ETR` file (`EMT_EMITTER`, `0xB0` bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EtrEmitter {
    pub node_name: String,
    pub mirror_node_name: String,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub inversion: u8,
    pub divisions: i8,
    pub start: i16,
    /// Raw 16-bit value at `+0x5C`: `i16` frame interval, or `f16` spawn distance
    /// when `emitter_flags::SPAWN_BY_DISTANCE` is set.
    pub interval_raw: u16,
    pub duration: i16,
    pub flags: u32,
    pub shape: i32,
    pub camera_offset: f32,
    pub material_index: i16,
    pub textures: Vec<EtrTexture>,
    /// Hermite weights (`[a, b, ta, tb]` per subdivision `0..=divisions`).
    pub curve_weights: Vec<[f32; 4]>,
    /// Outline `(x, y)` points for curved strips (`sides + 1` points when `sides > 2`).
    pub curve_points: Vec<[f32; 2]>,
    pub node: EtrNodeParam,
}

impl EtrEmitter {
    pub fn interval_frames(&self) -> i16 {
        self.interval_raw as i16
    }

    pub fn spawn_distance(&self) -> f32 {
        half_to_f32(self.interval_raw)
    }
}

/// Parsed `#ETR` file (`EMT_HEADER`).
#[derive(Debug, Clone, PartialEq)]
pub struct EtrFile {
    pub emitters: Vec<EtrEmitter>,
}

fn parse_animation(d: &[u8], off: usize) -> Result<EtrAnimation> {
    let kind = u8_at(d, off)?;
    let flags = u8_at(d, off + 1)?;
    let track_count = i16_at(d, off + 2)?.max(0) as usize;
    let tracks_rel = u32_at(d, off + 4)? as usize;
    let mut tracks = Vec::with_capacity(track_count);
    if tracks_rel != 0 {
        for i in 0..track_count {
            let to = off + tracks_rel + i * 0x10;
            let clock = u8_at(d, to)?;
            let row = u8_at(d, to + 1)?;
            let component_interp = u16_at(d, to + 2)?;
            let key_count = u16_at(d, to + 6)? as usize;
            let times_rel = u32_at(d, to + 8)? as usize;
            let values_rel = u32_at(d, to + 0x0C)? as usize;
            let mut times = Vec::with_capacity(key_count);
            let mut values = Vec::with_capacity(key_count);
            if times_rel != 0 && values_rel != 0 {
                for ki in 0..key_count {
                    times.push(i16_at(d, to + times_rel + ki * 2)?);
                    values.push(f32_at(d, to + values_rel + ki * 4)?);
                }
            }
            tracks.push(EtrTrack {
                clock,
                row,
                component_interp,
                times,
                values,
            });
        }
    }
    Ok(EtrAnimation {
        kind,
        flags,
        tracks,
    })
}

impl EtrFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        if d.len() < 0x14 {
            return Err(FormatError::UnexpectedEof {
                expected: 0x14,
                actual: d.len(),
            });
        }
        let emitter_count = i16_at(d, 0x0C)?.max(0) as usize;
        let emitters_off = u32_at(d, 0x10)? as usize;
        let mut emitters = Vec::with_capacity(emitter_count);

        if emitters_off != 0 {
            for i in 0..emitter_count {
                let eo = emitters_off + i * 0xB0;
                let node_name = fixed_str_at(d, eo, 0x20)?;
                let mirror_node_name = fixed_str_at(d, eo + 0x20, 0x20)?;
                let position = f32s_at(d, eo + 0x40)?;
                let rotation = f32s_at(d, eo + 0x4C)?;
                let inversion = u8_at(d, eo + 0x58)?;
                let divisions = u8_at(d, eo + 0x59)? as i8;
                let start = i16_at(d, eo + 0x5A)?;
                let interval_raw = u16_at(d, eo + 0x5C)?;
                let duration = i16_at(d, eo + 0x5E)?;
                let flags = u32_at(d, eo + 0x60)?;
                let shape = i32_at(d, eo + 0x64)?;
                let camera_offset = f32_at(d, eo + 0x68)?;
                let material_index = i16_at(d, eo + 0x6C)?;
                let tex_count = i16_at(d, eo + 0x6E)?.max(0) as usize;
                let tex_table_rel = u32_at(d, eo + 0x70)? as usize;
                let curve_rel = u32_at(d, eo + 0x74)? as usize;

                let mut textures = Vec::with_capacity(tex_count);
                if tex_table_rel != 0 {
                    for ti in 0..tex_count {
                        let trel = u32_at(d, eo + tex_table_rel + ti * 4)? as usize;
                        if trel == 0 {
                            continue;
                        }
                        let to = eo + trel;
                        let texture_index = u8_at(d, to + 1)?;
                        let address = u8_at(d, to + 2)?;
                        let filter = u8_at(d, to + 3)?;
                        let mode = i16_at(d, to + 0x0A)?;
                        let uv_mode = match mode {
                            1 => EtrUvMode::Scroll(f32s_at(d, to + 0x0C)?),
                            2 => {
                                let seq = to + 0x0C;
                                let length = i32_at(d, seq)?;
                                let key_count = i16_at(d, seq + 0x0A)?.max(0) as usize;
                                let keys_rel = u32_at(d, seq + 0x0C)? as usize;
                                let mut keys = Vec::with_capacity(key_count);
                                if keys_rel != 0 {
                                    for ki in 0..key_count {
                                        let ko = seq + keys_rel + ki * 20;
                                        keys.push(EtrUvKey {
                                            frame: i32_at(d, ko)?,
                                            u: f32_at(d, ko + 4)?,
                                            v: f32_at(d, ko + 8)?,
                                            width: f32_at(d, ko + 12)?,
                                            height: f32_at(d, ko + 16)?,
                                        });
                                    }
                                }
                                EtrUvMode::Sequence { length, keys }
                            }
                            _ => EtrUvMode::Fixed(f32s_at(d, to + 0x0C)?),
                        };
                        textures.push(EtrTexture {
                            texture_index,
                            address,
                            filter,
                            uv_mode,
                        });
                    }
                }

                // EMT_NODE_PARAM at +0x78
                let no = eo + 0x78;
                let colors = [f32s_at(d, no)?, f32s_at(d, no + 0x10)?];
                let width = f32_at(d, no + 0x20)?;
                let sides = i16_at(d, no + 0x24)?;
                let life = i16_at(d, no + 0x28)?;
                let elem_count = i16_at(d, no + 0x2A)?.max(0) as usize;
                let elems_rel = u32_at(d, no + 0x2C)? as usize;
                let mut elements = Vec::with_capacity(elem_count);
                if elems_rel != 0 {
                    for ei in 0..elem_count {
                        elements.push(parse_animation(d, no + elems_rel + ei * 8)?);
                    }
                }
                let animation = parse_animation(d, no + 0x30)?;

                let div_count = (divisions.max(0) as usize) + 1;
                let mut curve_weights = Vec::new();
                let mut curve_points = Vec::new();
                if curve_rel != 0 {
                    let co = eo + curve_rel;
                    if co + div_count * 16 <= d.len() {
                        curve_weights.reserve(div_count);
                        for j in 0..div_count {
                            curve_weights.push(f32s_at(d, co + j * 16)?);
                        }
                    }
                    if sides > 2 {
                        let pt_count = (sides as usize) + 1;
                        let pt_base = co + div_count * 16;
                        if pt_base + pt_count * 8 <= d.len() {
                            curve_points.reserve(pt_count);
                            for k in 0..pt_count {
                                curve_points.push(f32s_at(d, pt_base + k * 8)?);
                            }
                        }
                    }
                }

                emitters.push(EtrEmitter {
                    node_name,
                    mirror_node_name,
                    position,
                    rotation,
                    inversion,
                    divisions,
                    start,
                    interval_raw,
                    duration,
                    flags,
                    shape,
                    camera_offset,
                    material_index,
                    textures,
                    curve_weights,
                    curve_points,
                    node: EtrNodeParam {
                        colors,
                        width,
                        sides,
                        life,
                        elements,
                        animation,
                    },
                });
            }
        }

        Ok(Self { emitters })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_magic_and_short_input() {
        assert!(EtrFile::parse(b"BAD!").is_err());
        assert!(EtrFile::parse(b"#ETR\x00\x00").is_err());
    }
}

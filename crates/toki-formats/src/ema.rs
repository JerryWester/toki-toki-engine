//! `#EMA` (Effect / Object / Material / Light Motion) parser and evaluator.
//!
//! Layout and Hermite/Linear/Constant evaluation come directly from
//! `xgcore/Eva/EmMotion.h` and `EmMotion.cpp` (`EMA_HEADER`, `EmMotionInfo`,
//! `EmMotionTrack`, `efcHermite`).

use crate::bin_util::*;
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#EMA";

pub mod track_flags {
    pub const AXIS_MASK: u8 = 0x03;
    pub const INTERP_MASK: u8 = 0x0C;
    pub const RELATIVE: u8 = 0x10;
    pub const WIDE_FRAME: u8 = 0x20;
    pub const WIDE_INDEX: u8 = 0x40;
}

/// One keyframe in an [`EmaTrack`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EmaKey {
    pub frame: u16,
    pub value: f32,
    pub in_tangent: f32,
    pub out_tangent: f32,
}

/// One animated scalar channel (`EmMotionTrack`).
#[derive(Debug, Clone, PartialEq)]
pub struct EmaTrack {
    /// Target node index (for `kind == 0` object motion) or material index (for `kind == 3`).
    pub target_index: i16,
    /// Component group (`0` = pos / col0, `1` = rot / col1, `2` = scale / col2, etc.).
    pub component: u8,
    /// `0..3` (`x, y, z, w`).
    pub axis: u8,
    /// `0` = Hermite, `4` = Constant, `8` = Linear (`EmMotionTrack::flags & 0x0C`).
    pub interp: u8,
    pub relative: bool,
    pub keys: Vec<EmaKey>,
}

impl EmaTrack {
    /// Evaluates this track at `frame` matching `EmMotion::efcHermite` /
    /// `efcCalcCurveByConstant` / `efcCalcCurveByLinear`.
    pub fn evaluate(&self, frame: f32) -> Option<f32> {
        let n = self.keys.len();
        if n == 0 {
            return None;
        }
        if n == 1 || frame <= self.keys[0].frame as f32 {
            return Some(self.keys[0].value);
        }
        if frame >= self.keys[n - 1].frame as f32 {
            return Some(self.keys[n - 1].value);
        }
        let mut i0 = 0usize;
        for i in 0..n - 1 {
            if frame >= self.keys[i].frame as f32 {
                i0 = i;
            } else {
                break;
            }
        }
        let k0 = &self.keys[i0];
        let k1 = &self.keys[i0 + 1];
        let t0 = k0.frame as f32;
        let t1 = k1.frame as f32;
        let dt = t1 - t0;
        if dt <= 0.0 || self.interp == 4 {
            return Some(k0.value);
        }
        let d = frame - t0;
        let s = d / dt;
        if self.interp == 8 {
            return Some(k0.value + (k1.value - k0.value) * s);
        }
        // Exact `EmMotion.cpp::efcHermite`:
        // dp = p0 - p1, s1 = s - 1, ss = s*s
        // val = p0 + (2*s1 - 1)*ss*dp + (s*d*s1 - s1*d)*m0 + (s*d*s1)*m1
        // Note: (2*s - 3)*s^2*(p0 - p1) + p0 = (2s^3 - 3s^2 + 1)p0 + (-2s^3 + 3s^2)p1
        // and (s*s1 - s1)*d = (s-1)^2 * d, s*s1*d = (s^2 - s)*d.
        let s1 = s - 1.0;
        let ss = s * s;
        let sds1 = s * d * s1;
        let s1d = s1 * d;
        let dp = k0.value - k1.value;
        let val = k0.value
            + ((s1 + s1) - 1.0) * ss * dp
            + (sds1 - s1d) * k0.out_tangent
            + sds1 * k1.in_tangent;
        Some(val)
    }
}

/// One motion clip inside a `#EMA` file (`EmMotionInfo`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmaMotion {
    pub name: String,
    pub frame_count: u16,
    /// `0` = node/object, `1` = camera, `2` = light, `3` = material.
    pub kind: u8,
    pub param: u8,
    pub tracks: Vec<EmaTrack>,
}

/// Parsed `#EMA` file (`EMA_HEADER`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmaFile {
    pub value_count: u16,
    pub node_names: Vec<String>,
    pub motions: Vec<Option<EmaMotion>>,
}

impl EmaFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        if d.len() < 0x14 {
            return Err(FormatError::UnexpectedEof {
                expected: 0x14,
                actual: d.len(),
            });
        }
        let motion_table_off = u16_at(d, 0x06)? as usize;
        let skeleton_off = i32_at(d, 0x0C)?;
        let motion_count = u16_at(d, 0x10)? as usize;
        let value_count = u16_at(d, 0x12)?;

        let mut node_names = Vec::new();
        if skeleton_off > 0 {
            let so = skeleton_off as usize;
            if so + 0x10 <= d.len() {
                let node_count = i16_at(d, so)?.max(0) as usize;
                let name_table_rel = u32_at(d, so + 0x0C)? as usize;
                if name_table_rel != 0 {
                    for ni in 0..node_count {
                        let nrel = u32_at(d, so + name_table_rel + ni * 4)? as usize;
                        if nrel != 0 && so + nrel < d.len() {
                            node_names.push(cstr_at(d, so + nrel)?);
                        } else {
                            node_names.push(String::new());
                        }
                    }
                }
            }
        }

        let mut motions = Vec::with_capacity(motion_count);
        for mi in 0..motion_count {
            let m_off = u32_at(d, motion_table_off + mi * 4)? as usize;
            if m_off == 0 || m_off + 0x14 > d.len() {
                motions.push(None);
                continue;
            }
            let frame_count = u16_at(d, m_off)?;
            let track_count = u16_at(d, m_off + 2)? as usize;
            let kind = u8_at(d, m_off + 8)?;
            let param = u8_at(d, m_off + 9)?;
            let flags = u8_at(d, m_off + 0x0A)?;
            let is_half = (flags & 1) != 0;
            let name_rel = u32_at(d, m_off + 0x0C)? as usize;
            let name = if name_rel != 0 && m_off + name_rel + 0x0B < d.len() {
                let len = u8_at(d, m_off + name_rel + 0x0A)? as usize;
                let start = m_off + name_rel + 0x0B;
                let end = (start + len).min(d.len());
                String::from_utf8_lossy(&d[start..end])
                    .trim_end_matches('\0')
                    .to_owned()
            } else {
                String::new()
            };
            let value_rel = i32_at(d, m_off + 0x10)?;
            let values_base = (m_off as isize + value_rel as isize).max(0) as usize;

            let read_val = |idx: usize| -> Result<f32> {
                if is_half {
                    half_at(d, values_base + idx * 2)
                } else {
                    f32_at(d, values_base + idx * 4)
                }
            };

            let mut tracks = Vec::with_capacity(track_count);
            for ti in 0..track_count {
                let trel = u32_at(d, m_off + 0x14 + ti * 4)? as usize;
                if trel == 0 {
                    continue;
                }
                let to = m_off + trel;
                let target_index = i16_at(d, to)?;
                let component = u8_at(d, to + 2)?;
                let tflags = u8_at(d, to + 3)?;
                let key_count = u16_at(d, to + 4)? as usize;
                let idx_rel = u16_at(d, to + 6)? as usize;
                let wide_frame = (tflags & track_flags::WIDE_FRAME) != 0;
                let wide_index = (tflags & track_flags::WIDE_INDEX) != 0;

                let frames_off = to + 8;
                let indices_off = to + idx_rel;
                let mut keys = Vec::with_capacity(key_count);
                for ki in 0..key_count {
                    let frame = if wide_frame {
                        u16_at(d, frames_off + ki * 2)?
                    } else {
                        u8_at(d, frames_off + ki)? as u16
                    };
                    let (place, tangents) = if wide_index {
                        let raw = u32_at(d, indices_off + ki * 4)?;
                        ((raw & 0x3FFF_FFFF) as usize, (raw >> 30) as usize)
                    } else {
                        let raw = u16_at(d, indices_off + ki * 2)?;
                        ((raw & 0x3FFF) as usize, (raw >> 14) as usize)
                    };
                    let value = read_val(place)?;
                    // Exact `EmMotion.cpp::readSegment`:
                    // m0 = tangents ? values[place + tangents] : 0
                    // m1 = tangents ? values[place + 1] : 0
                    let in_tangent = if tangents > 0 {
                        read_val(place + 1)?
                    } else {
                        0.0
                    };
                    let out_tangent = if tangents > 0 {
                        read_val(place + tangents)?
                    } else {
                        0.0
                    };
                    keys.push(EmaKey {
                        frame,
                        value,
                        in_tangent,
                        out_tangent,
                    });
                }

                tracks.push(EmaTrack {
                    target_index,
                    component,
                    axis: tflags & track_flags::AXIS_MASK,
                    interp: tflags & track_flags::INTERP_MASK,
                    relative: (tflags & track_flags::RELATIVE) != 0,
                    keys,
                });
            }

            motions.push(Some(EmaMotion {
                name,
                frame_count,
                kind,
                param,
                tracks,
            }));
        }

        Ok(Self {
            value_count,
            node_names,
            motions,
        })
    }

    pub fn motion(&self, index: usize) -> Option<&EmaMotion> {
        self.motions.get(index)?.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_magic_and_short_input() {
        assert!(EmaFile::parse(b"BAD!").is_err());
        assert!(EmaFile::parse(b"#EMA\x00\x00").is_err());
    }

    #[test]
    fn ema_track_linear_interpolation() {
        let tr = EmaTrack {
            target_index: 0,
            component: 0,
            axis: 0,
            interp: 8,
            relative: false,
            keys: vec![
                EmaKey {
                    frame: 0,
                    value: 0.0,
                    in_tangent: 0.0,
                    out_tangent: 0.0,
                },
                EmaKey {
                    frame: 10,
                    value: 10.0,
                    in_tangent: 0.0,
                    out_tangent: 0.0,
                },
            ],
        };
        assert_eq!(tr.evaluate(0.0), Some(0.0));
        assert!((tr.evaluate(2.5).unwrap() - 2.5).abs() < 1e-5);
        assert_eq!(tr.evaluate(12.0), Some(10.0));
    }
}

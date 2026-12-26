//! `#ECF` (Effect Color Fade) parser.
//!
//! Layout comes directly from `xgcore/Eva/IEmColorFadeEngine.cpp`
//! (`ColorFadeEffectDescription`, `ECF_NODE`, `ECF_ANIMATION`, `ECF_TRACK`).
//! Drives character/model fade constants (`g_vFadeMulti_PS`, `g_vFadeRim_PS`,
//! `g_vFadeAdd_PS`).

use crate::bin_util::*;
use crate::{FormatError, Result};

const MAGIC: [u8; 4] = *b"#ECF";

pub mod node_flags {
    pub const LOOP: u16 = 1;
    pub const ALL_MATERIALS: u16 = 2;
}

/// One animated channel in an [`EcfNode`] (`ECF_TRACK`, 16 bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EcfTrack {
    /// `0` = multiply, `1` = rim, `2` = add, `3` = parameter.
    pub parameter: u8,
    /// Component `0..3` (`x, y, z, w`).
    pub component: u8,
    /// `0` = step, `1` = linear.
    pub interpolation: u8,
    /// Bit 0 = loop track.
    pub flags: u8,
    pub duration: u16,
    pub times: Vec<i16>,
    pub values: Vec<f32>,
}

impl EcfTrack {
    /// Evaluates the track at normalized frame `frame` (0..100 scale, matching
    /// `ColorFadeNode::Animate`).
    pub fn evaluate(&self, mut frame: f32, stopped: bool) -> Option<f32> {
        if self.times.is_empty() || self.values.is_empty() {
            return None;
        }
        if !stopped && (self.flags & 1) != 0 {
            let len = if self.duration > 1 {
                (self.duration - 1) as f32
            } else {
                1.0
            };
            if frame > len {
                frame -= (frame / len).floor() * len;
            }
        }
        let n = self.times.len().min(self.values.len());
        if n == 1 || frame <= self.times[0] as f32 {
            return Some(self.values[0]);
        }
        if frame >= self.times[n - 1] as f32 {
            return Some(self.values[n - 1]);
        }
        let mut key = 0usize;
        for i in 0..n - 1 {
            if frame >= self.times[i] as f32 {
                key = i;
            } else {
                break;
            }
        }
        if self.interpolation == 0 {
            Some(self.values[key])
        } else {
            let t0 = self.times[key] as f32;
            let t1 = self.times[key + 1] as f32;
            let span = t1 - t0;
            let ratio = if span > 0.0 { (frame - t0) / span } else { 0.0 };
            Some(self.values[key] * (1.0 - ratio) + self.values[key + 1] * ratio)
        }
    }
}

/// One material target inside an [`EcfFile`] (`ECF_NODE`, `0x68` bytes).
#[derive(Debug, Clone, PartialEq)]
pub struct EcfNode {
    /// `[multi, rim, add]`; each `.w` scales its RGB in `ColorFadeNode::Apply`.
    pub colors: [[f32; 4]; 3],
    pub parameter: f32,
    pub flags: u16,
    pub start: i16,
    pub end: i16,
    pub material_name: Option<String>,
    pub tracks: Vec<EcfTrack>,
}

/// Parsed `#ECF` file (`ColorFadeEffectDescription`).
#[derive(Debug, Clone, PartialEq)]
pub struct EcfFile {
    pub priority: u32,
    pub nodes: Vec<EcfNode>,
}

impl EcfFile {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, &MAGIC)?;
        if d.len() < 0x20 {
            return Err(FormatError::UnexpectedEof {
                expected: 0x20,
                actual: d.len(),
            });
        }
        let priority = u32_at(d, 0x0C)?;
        let node_count = u16_at(d, 0x1A)? as usize;
        let nodes_off = u32_at(d, 0x1C)? as usize;
        let mut nodes = Vec::with_capacity(node_count);

        if nodes_off != 0 {
            for i in 0..node_count {
                let no = nodes_off + i * 0x68;
                let colors = [
                    f32s_at(d, no)?,
                    f32s_at(d, no + 0x10)?,
                    f32s_at(d, no + 0x20)?,
                ];
                let parameter = f32_at(d, no + 0x30)?;
                let flags = u16_at(d, no + 0x34)?;
                let start = i16_at(d, no + 0x38)?;
                let end = i16_at(d, no + 0x3A)?;
                let mat_rel = u32_at(d, no + 0x5C)? as usize;
                let material_name = if mat_rel != 0 {
                    let s = cstr_at(d, no + mat_rel)?;
                    (!s.is_empty()).then_some(s)
                } else {
                    None
                };

                let anim_off = no + 0x60;
                let track_count = u16_at(d, anim_off + 2)? as usize;
                let tracks_rel = u32_at(d, anim_off + 4)? as usize;
                let mut tracks = Vec::with_capacity(track_count);
                if tracks_rel != 0 {
                    for ti in 0..track_count {
                        let to = anim_off + tracks_rel + ti * 0x10;
                        let parameter_id = u8_at(d, to)?;
                        let component = u8_at(d, to + 1)?;
                        let interpolation = u8_at(d, to + 2)?;
                        let track_flags = u8_at(d, to + 3)?;
                        let duration = u16_at(d, to + 4)?;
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
                        tracks.push(EcfTrack {
                            parameter: parameter_id,
                            component,
                            interpolation,
                            flags: track_flags,
                            duration,
                            times,
                            values,
                        });
                    }
                }

                nodes.push(EcfNode {
                    colors,
                    parameter,
                    flags,
                    start,
                    end,
                    material_name,
                    tracks,
                });
            }
        }

        Ok(Self { priority, nodes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_bad_magic_and_short_input() {
        assert!(EcfFile::parse(b"BAD!").is_err());
        assert!(EcfFile::parse(b"#ECF\x00\x00").is_err());
    }

    #[test]
    fn ecf_track_evaluates_and_respects_stop() {
        let tr = EcfTrack {
            parameter: 0,
            component: 3,
            interpolation: 1,
            flags: 0,
            duration: 100,
            times: vec![0, 50, 100],
            values: vec![0.0, 1.0, 0.0],
        };
        assert!((tr.evaluate(25.0, false).unwrap() - 0.5).abs() < 1e-5);
        assert_eq!(tr.evaluate(100.0, false), Some(0.0));
    }
}

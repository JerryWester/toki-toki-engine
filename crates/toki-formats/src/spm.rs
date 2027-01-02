//! `#SPX` scene parameters (`.spm`): the lighting, fog and shadow settings of
//! a stage.
//!
//! The layout was read from the game's own loader (`SceneShaderParam`'s apply
//! function in `DBXV2.exe`, 0x1402d2fa0), which copies each field into
//! `Game::Common::Scene`. A battle stage applies the first entry of
//! `data/stage/<CODE>/<CODE>.spm`.
//!
//! Entries have grown over the game's life (0x390, 0x440, 0x450 and 0x460
//! bytes all ship), so a field past the end of an entry keeps its default.
//!
//! Only what the renderer can use is read. Not covered: the hue shift (0x118,
//! 0 in every stage), a gamma the game leaves switched off (0x14c), depth of
//! field (0x160), a second shadow colour the game copies but never uses
//! (0x290), the box a few stages fit their shadows to (0x16c, 0x368 to 0x380),
//! HUD edges (0x320) and grass (0x390).

use crate::bin_util::*;
use crate::{FormatError, Result};

/// Archive path to a stage's scene parameters.
pub fn stage_spm_path(code: &str) -> String {
    let (dir, stem) = crate::stage_list::asset_location(code);
    format!("data/stage/{dir}/{stem}.spm")
}

/// A two-colour-plus-middle ambient light (`EmShaderContext` hemisphere).
/// Each colour is RGB plus intensity in the fourth component.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hemisphere {
    pub upper: [f32; 4],
    pub middle: [f32; 4],
    pub lower: [f32; 4],
}

/// A directional light: where it travels, and its colours (RGB, intensity).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpmLight {
    pub direction: [f32; 3],
    pub diffuse: [f32; 4],
    pub specular: [f32; 4],
}

/// Distance fog: `colour * multiply + add` at `end`, nothing before `start`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpmFog {
    pub enabled: bool,
    pub multiply: [f32; 4],
    pub add: [f32; 4],
    pub start: f32,
    pub end: f32,
}

/// Fog that depends on the height of a point as well as its distance. It adds
/// to [`SpmFog`] and is only seen where that is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpmHeightFog {
    pub enabled: bool,
    /// The heights are counted from the camera instead of from 0.
    pub from_camera: bool,
    /// The height without fog, and the one with all of it. Either can be the
    /// higher one.
    pub clear_height: f32,
    pub fogged_height: f32,
    /// The distance without fog, and the one where only the height counts.
    /// Either can be the longer one.
    pub clear_distance: f32,
    pub fogged_distance: f32,
    /// A colour of its own, `colour * multiply + add`, that only a few
    /// materials read; the others take that of [`SpmFog`].
    pub multiply: [f32; 4],
    pub add: [f32; 4],
}

/// Colour correction of the finished picture, applied by the game's
/// post-processing in the order of the fields.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpmColorCorrection {
    /// 0 is grey, 1 leaves colours alone.
    pub saturation: f32,
    pub scale: [f32; 3],
    /// Contrast around mid grey (0.5).
    pub contrast: [f32; 3],
    pub offset: [f32; 3],
    /// Colour temperature in kelvin; 6500 is neutral.
    pub temperature: f32,
    /// Brightness factor that goes with the temperature.
    pub intensity: f32,
    /// RGB, and how far to blend towards it.
    pub tint: [f32; 4],
}

impl Default for SpmColorCorrection {
    /// Changes nothing.
    fn default() -> Self {
        Self {
            saturation: 1.0,
            scale: [1.0; 3],
            contrast: [1.0; 3],
            offset: [0.0; 3],
            temperature: 6500.0,
            intensity: 1.0,
            tint: [1.0, 1.0, 1.0, 0.0],
        }
    }
}

/// Shadow map settings (`Game::Common::ShadowParam`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpmShadow {
    /// Shadowed pixels are multiplied by this.
    pub color: [f32; 4],
    /// How far from the camera shadows reach.
    pub far: f32,
    /// Fraction of `far` where shadows start fading out.
    pub fade_start: f32,
    /// Depth bias, in units of the shadow map's depth.
    pub bias: f32,
    /// Distance between filter samples, in shadow map texels.
    pub filter_width: f32,
}

impl Default for SpmShadow {
    fn default() -> Self {
        Self {
            color: [0.25, 0.25, 0.25, 0.0],
            far: 60.0,
            fade_start: 0.9,
            bias: 0.00006,
            filter_width: 1.0,
        }
    }
}

/// How strongly materials glow (`Game::Common::GlareParam`).
///
/// Uploaded to PS `c7` (`g_vTone_PS`) as `(color * scale, threshold)` by
/// `EmShaderContext::SetMrtGlareEnable`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpmGlareParam {
    /// Luminance/channel threshold (`GlareParam::unk00`).
    pub threshold: f32,
    /// Glare tint RGB (`GlareParam::color`).
    pub color: [f32; 3],
    /// Glare multiplier (`GlareParam::unk20`).
    pub scale: f32,
}

impl Default for SpmGlareParam {
    fn default() -> Self {
        Self {
            threshold: 1.0,
            color: [1.0; 3],
            scale: 1.0,
        }
    }
}

/// Glare / bloom parameters (`SceneShaderParamRecord`: `m_postfx_u14` at
/// `+0x17c`, `m_glare` at `+0x190`, `m_glare_vfx` at `+0x1a8`, `m_glare_chara`
/// at `+0x1bc`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpmGlare {
    /// Strength of the bloom (`PostFxState_Yebis::u14`; 2 or 3 in most stages).
    pub intensity: f32,
    /// Screen brightness below which nothing blooms (`u18`; 0 or 0.3).
    pub threshold: f32,
    /// YEBIS's "remap factor" (`u1c`). 1, which changes nothing, in every stage.
    pub remap: f32,
    /// Stage / default MRT glare (`GLARE_TARGET_STAGE`).
    pub stage: SpmGlareParam,
    /// VFX MRT glare (`GLARE_TARGET_VFX`).
    pub vfx: SpmGlareParam,
    /// Additive character MRT glare tint (`sp.glare_chara`, PS `c0x6a` = `g_vColor12_PS`).
    pub chara: [f32; 3],
}

impl Default for SpmGlare {
    fn default() -> Self {
        Self {
            intensity: 3.0,
            threshold: 0.0,
            remap: 1.0,
            stage: SpmGlareParam::default(),
            vfx: SpmGlareParam::default(),
            chara: [0.0; 3],
        }
    }
}

/// How the outlines of a stage are drawn: the rows of a table in
/// `taskProcBgEdgeLine` (`render_pass_x64` 0x1805a0b88). No stage asks for the
/// other four, which look for edges in another way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpmEdgeKind {
    /// 0: the picture takes on the color of the lines.
    #[default]
    Blend,
    /// 1: the lines take what their color lacks to white from the picture.
    Darken,
    /// 6: as 0, always with the filter, and a blurred picture far away.
    Haze,
}

/// The outlines of a stage, and the "HDR Filter" that goes with them
/// (`GameRenderPassTargetState`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpmEdgeLine {
    pub enabled: bool,
    pub kind: SpmEdgeKind,
    /// How far around a pixel it looks for an edge, in pixels of a screen 1280
    /// wide.
    pub width: f32,
    pub strength: f32,
    pub color: [f32; 3],
    pub filter: SpmHdrFilter,
    /// Only for [`SpmEdgeKind::Haze`].
    pub haze: SpmEdgeHaze,
}

/// What the "HDR Filter" does with a stage's colors, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpmHdrFilter {
    pub enabled: bool,
    /// These become 0 and 1.
    pub black: f32,
    pub white: f32,
    /// 0 is grey, 1 leaves colours alone.
    pub saturation: f32,
    /// Share of an S-shaped curve; less than 0 flattens.
    pub contrast: f32,
    pub sharpen: f32,
}

/// Distances are in meters.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SpmEdgeHaze {
    pub blur: f32,
    /// Where the blur starts, and where it has its full size.
    pub range: [f32; 2],
    /// Where the blurred picture starts to show, and where nothing else does.
    pub fade: [f32; 2],
}

/// One entry of a `.spm` file.
#[derive(Debug, Clone, PartialEq)]
pub struct SpmEntry {
    pub name: String,
    /// The fighters' key light, in *view space*: `Scene::UpdateLightMatrix`
    /// turns it by the camera, so it follows the view.
    pub chara_light: SpmLight,
    pub chara_hemisphere: Hemisphere,
    /// Rim colour, and its strength when the view is front lit and back lit.
    pub rim_color: [f32; 4],
    pub rim_front: f32,
    pub rim_back: f32,
    /// The stage's light, in world space.
    pub stage_light: SpmLight,
    pub stage_hemisphere: Hemisphere,
    pub fog: SpmFog,
    pub height_fog: SpmHeightFog,
    pub shadow: SpmShadow,
    pub color_correction: SpmColorCorrection,
    pub glare: SpmGlare,
    pub edge_line: SpmEdgeLine,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Spm {
    pub entries: Vec<SpmEntry>,
}

/// Reads fields of one entry, falling back when the entry is too short.
struct EntryReader<'a> {
    data: &'a [u8],
}

impl EntryReader<'_> {
    fn floats<const N: usize>(&self, offset: usize, default: [f32; N]) -> [f32; N] {
        f32s_at::<N>(self.data, offset).unwrap_or(default)
    }

    fn flag(&self, offset: usize) -> bool {
        i16_at(self.data, offset).is_ok_and(|v| v != 0)
    }

    fn light(&self, direction: usize, diffuse: usize, specular: usize) -> SpmLight {
        SpmLight {
            direction: self.floats(direction, [0.0, -1.0, 0.0]),
            diffuse: self.floats(diffuse, [1.0; 4]),
            specular: self.floats(specular, [1.0; 4]),
        }
    }

    fn height_fog(&self) -> SpmHeightFog {
        // The defaults of `Game::Common::HeightFogParam`.
        let [clear_height, fogged_height, clear_distance, fogged_distance] =
            self.floats(0x2C0, [-999.0, -1000.0, 10.0, 1000.0]);
        SpmHeightFog {
            enabled: self.flag(0x22C),
            from_camera: self.flag(0x22E),
            clear_height,
            fogged_height,
            clear_distance,
            fogged_distance,
            multiply: self.floats(0x420, [1.0; 4]),
            add: self.floats(0x430, [0.0; 4]),
        }
    }

    fn color_correction(&self) -> SpmColorCorrection {
        let d = SpmColorCorrection::default();
        let [saturation] = self.floats(0x11C, [d.saturation]);
        let [temperature, intensity] = self.floats(0x144, [d.temperature, d.intensity]);
        SpmColorCorrection {
            saturation,
            scale: self.floats(0x120, d.scale),
            contrast: self.floats(0x12C, d.contrast),
            offset: self.floats(0x138, d.offset),
            temperature,
            intensity,
            tint: self.floats(0x150, d.tint),
        }
    }

    fn shadow(&self) -> SpmShadow {
        let d = SpmShadow::default();
        let [filter_width, bias] = self.floats(0xE8, [d.filter_width, d.bias]);
        let [far] = self.floats(0x170, [d.far]);
        let [fade_start] = self.floats(0x178, [d.fade_start]);
        SpmShadow {
            color: self.floats(0x2A0, d.color),
            far,
            fade_start,
            bias,
            filter_width,
        }
    }

    fn glare_param(&self, offset: usize) -> SpmGlareParam {
        let d = SpmGlareParam::default();
        let [threshold, r, g, b, scale] = self.floats(
            offset,
            [d.threshold, d.color[0], d.color[1], d.color[2], d.scale],
        );
        SpmGlareParam {
            threshold,
            color: [r, g, b],
            scale,
        }
    }

    fn glare(&self) -> SpmGlare {
        let d = SpmGlare::default();
        let [intensity, threshold, remap] = self.floats(0x17C, [d.intensity, d.threshold, d.remap]);
        SpmGlare {
            intensity,
            threshold,
            remap,
            stage: self.glare_param(0x190),
            vfx: self.glare_param(0x1A8),
            chara: self.floats(0x1BC, d.chara),
        }
    }

    /// `m_state_unk14` at `+0x1a`, `m_target_unk24` at `+0x1c8` and what follows
    /// it, `m_target_unk40` at `+0x338`, and `m_target_unk64` at `+0x444`.
    fn edge_line(&self) -> SpmEdgeLine {
        let kind = match i32_at(self.data, 0x1C8) {
            Ok(1) => SpmEdgeKind::Darken,
            Ok(6) => SpmEdgeKind::Haze,
            _ => SpmEdgeKind::Blend,
        };
        let [width, strength] = self.floats(0x1CC, [0.0; 2]);
        let [black, white, saturation, contrast, sharpen] =
            self.floats(0x33C, [0.0, 1.0, 1.0, 0.0, 0.0]);
        // What is switched off has no effect.
        let is_on = |offset| i32_at(self.data, offset).is_ok_and(|v| v != 0);
        let [blur, near, far] = match is_on(0x444) {
            true => self.floats(0x448, [0.0, 0.0, 1.0]),
            false => [0.0, 0.0, 1.0],
        };
        let fade = match is_on(0x454) {
            true => self.floats(0x458, [f32::MAX / 2.0, f32::MAX]),
            false => [f32::MAX / 2.0, f32::MAX],
        };
        SpmEdgeLine {
            enabled: self.flag(0x1A),
            kind,
            width,
            strength,
            color: self.floats(0x1D4, [0.0; 3]),
            filter: SpmHdrFilter {
                enabled: is_on(0x338),
                black,
                white,
                saturation,
                contrast,
                sharpen,
            },
            haze: SpmEdgeHaze {
                blur,
                range: [near, far],
                fade,
            },
        }
    }

    fn hemisphere(&self, offset: usize) -> Hemisphere {
        Hemisphere {
            upper: self.floats(offset, [1.0; 4]),
            middle: self.floats(offset + 0x10, [1.0; 4]),
            lower: self.floats(offset + 0x20, [1.0; 4]),
        }
    }
}

impl Spm {
    pub fn parse(d: &[u8]) -> Result<Self> {
        // An older file, such as that of the character select, only lacks what
        // follows the entries in the newer ones.
        expect_magic(d, b"#SPX").or_else(|_| expect_magic(d, b"#SPE"))?;
        let count = u32_at(d, 0x08)? as usize;
        let size = u32_at(d, 0x0C)? as usize;
        let table = u32_at(d, 0x10)? as usize;
        // `LBY.spm` (the old lobby) has another header; its fields don't fit.
        if size < 0x100 {
            return Err(FormatError::Unsupported("#SPX: unknown header layout"));
        }
        let mut entries = Vec::new();
        for i in 0..count {
            let offset = i
                .checked_mul(size)
                .and_then(|o| o.checked_add(table))
                .ok_or(FormatError::Unsupported("#SPX: entry table out of range"))?;
            entries.push(Self::parse_entry(slice_at(d, offset, size)?)?);
        }
        Ok(Self { entries })
    }

    /// The entry with this name.
    pub fn find(&self, name: &str) -> Option<&SpmEntry> {
        self.entries.iter().find(|e| e.name == name)
    }

    fn parse_entry(data: &[u8]) -> Result<SpmEntry> {
        let r = EntryReader { data };
        let [rim_front, rim_back] = r.floats(0xE0, [0.0, 1.0]);
        let [start, end] = r.floats(0x110, [10.0, 20.0]);
        Ok(SpmEntry {
            name: fixed_str_at(data, 0, 16)?,
            chara_light: r.light(0x30, 0x50, 0x70),
            chara_hemisphere: r.hemisphere(0x90),
            rim_color: r.floats(0xC0, [1.0; 4]),
            rim_front,
            rim_back,
            stage_light: r.light(0x260, 0x270, 0x280),
            stage_hemisphere: r.hemisphere(0x230),
            fog: SpmFog {
                enabled: r.flag(0x228),
                multiply: r.floats(0xF0, [1.0; 4]),
                add: r.floats(0x100, [0.0; 4]),
                start,
                end,
            },
            height_fog: r.height_fog(),
            shadow: r.shadow(),
            color_correction: r.color_correction(),
            glare: r.glare(),
            edge_line: r.edge_line(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(entry_size: usize, fill: impl Fn(&mut [u8])) -> Vec<u8> {
        let mut d = vec![0u8; 0x20 + entry_size];
        d[..4].copy_from_slice(b"#SPX");
        d[0x08] = 1;
        d[0x0C..0x10].copy_from_slice(&(entry_size as u32).to_le_bytes());
        d[0x10] = 0x20;
        fill(&mut d[0x20..]);
        d
    }

    fn put(e: &mut [u8], offset: usize, values: &[f32]) {
        for (i, v) in values.iter().enumerate() {
            e[offset + i * 4..][..4].copy_from_slice(&v.to_le_bytes());
        }
    }

    #[test]
    fn older_files_are_read_too() {
        let mut d = file(0x390, |e| put(e, 0xE0, &[0.25, 0.75]));
        d[..4].copy_from_slice(b"#SPE");
        assert_eq!(Spm::parse(&d).unwrap().entries[0].rim_back, 0.75);
    }

    #[test]
    fn reads_outlines_and_filter() {
        let edge_line = |fill: &dyn Fn(&mut [u8])| {
            let d = file(0x460, |e| {
                e[0x1A] = 1;
                put(e, 0x1CC, &[1.03, 1.61, 0.4, 0.5, 0.6]);
                e[0x338] = 1;
                put(e, 0x33C, &[0.1, 0.9, 1.2, -0.2, 4.0]);
                put(e, 0x448, &[5.0, 1500.0, 5000.0]);
                fill(e);
            });
            Spm::parse(&d).unwrap().entries[0].edge_line
        };
        let line = edge_line(&|_| ());
        assert!(line.enabled && line.filter.enabled);
        assert_eq!((line.width, line.strength), (1.03, 1.61));
        assert_eq!(line.color, [0.4, 0.5, 0.6]);
        assert_eq!((line.filter.black, line.filter.sharpen), (0.1, 4.0));
        // Its switch is off.
        assert_eq!((line.kind, line.haze.blur), (SpmEdgeKind::Blend, 0.0));
        let line = edge_line(&|e| {
            e[0x1C8] = 6;
            e[0x444] = 1;
            e[0x454] = 1;
            put(e, 0x458, &[100.0, 500.0]);
        });
        assert_eq!(line.kind, SpmEdgeKind::Haze);
        assert_eq!((line.haze.blur, line.haze.range), (5.0, [1500.0, 5000.0]));
        assert_eq!(line.haze.fade, [100.0, 500.0]);

        // Stages without, and files that end before the filter.
        let plain = Spm::parse(&file(0x300, |_| ())).unwrap().entries[0].edge_line;
        assert!(!plain.enabled && !plain.filter.enabled);
    }

    #[test]
    fn reads_lights_fog_and_rim() {
        let d = file(0x460, |e| {
            e[..4].copy_from_slice(b"TEST");
            put(e, 0x30, &[-0.7, 0.3, 0.65]);
            put(e, 0xE0, &[0.25, 0.75]);
            put(e, 0xF0, &[0.5, 0.6, 0.7, 1.0]);
            put(e, 0x110, &[30.0, 500.0]);
            put(
                e,
                0x11C,
                &[0.9, 1.1, 1.2, 1.3, 0.8, 0.7, 0.6, 0.1, 0.2, 0.3],
            );
            put(e, 0x144, &[6300.0, 0.95, 1.0, 0.2, 0.4, 0.6, 0.5]);
            e[0x228] = 1;
            put(e, 0x240, &[0.1, 0.2, 0.3, 2.0]);
            put(e, 0x260, &[0.0, -1.0, 0.5]);
            put(e, 0xE8, &[0.5, 0.001]);
            put(e, 0x170, &[50.0, 0.0, 0.5]);
            put(e, 0x17C, &[2.5, 0.3, 1.0]);
            put(e, 0x190, &[0.512, 1.0, 0.9, 0.8, 0.043]);
            put(e, 0x1A8, &[0.95, 0.8, 0.9, 1.0, 0.7]);
            put(e, 0x1BC, &[0.1, 0.2, 0.3]);
            put(e, 0x290, &[9.0; 4]);
            put(e, 0x2A0, &[0.5, 0.6, 0.7, 1.0]);
            e[0x22C] = 1;
            e[0x22E] = 1;
            put(e, 0x2C0, &[30.0, -5.0, 0.1, 300.0]);
            put(e, 0x420, &[0.2, 0.3, 0.4, 1.0]);
            put(e, 0x430, &[0.5, 0.6, 0.7, 0.0]);
        });
        let spm = Spm::parse(&d).unwrap();
        let e = &spm.entries[0];
        assert_eq!(e.name, "TEST");
        assert_eq!(e.chara_light.direction, [-0.7, 0.3, 0.65]);
        assert_eq!((e.rim_front, e.rim_back), (0.25, 0.75));
        assert!(e.fog.enabled);
        assert_eq!((e.fog.start, e.fog.end), (30.0, 500.0));
        assert_eq!(e.fog.multiply, [0.5, 0.6, 0.7, 1.0]);
        assert_eq!(
            e.height_fog,
            SpmHeightFog {
                enabled: true,
                from_camera: true,
                clear_height: 30.0,
                fogged_height: -5.0,
                clear_distance: 0.1,
                fogged_distance: 300.0,
                multiply: [0.2, 0.3, 0.4, 1.0],
                add: [0.5, 0.6, 0.7, 0.0],
            }
        );
        assert_eq!(e.stage_hemisphere.middle, [0.1, 0.2, 0.3, 2.0]);
        assert_eq!(e.stage_light.direction, [0.0, -1.0, 0.5]);
        assert_eq!(
            e.shadow,
            SpmShadow {
                color: [0.5, 0.6, 0.7, 1.0],
                far: 50.0,
                fade_start: 0.5,
                bias: 0.001,
                filter_width: 0.5,
            }
        );
        assert_eq!(
            e.color_correction,
            SpmColorCorrection {
                saturation: 0.9,
                scale: [1.1, 1.2, 1.3],
                contrast: [0.8, 0.7, 0.6],
                offset: [0.1, 0.2, 0.3],
                temperature: 6300.0,
                intensity: 0.95,
                tint: [0.2, 0.4, 0.6, 0.5],
            }
        );
        assert_eq!(
            e.glare,
            SpmGlare {
                intensity: 2.5,
                threshold: 0.3,
                remap: 1.0,
                stage: SpmGlareParam {
                    threshold: 0.512,
                    color: [1.0, 0.9, 0.8],
                    scale: 0.043,
                },
                vfx: SpmGlareParam {
                    threshold: 0.95,
                    color: [0.8, 0.9, 1.0],
                    scale: 0.7,
                },
                chara: [0.1, 0.2, 0.3],
            }
        );
    }

    #[test]
    fn short_entries_keep_defaults() {
        let spm = Spm::parse(&file(0x200, |_| {})).unwrap();
        let e = &spm.entries[0];
        assert!(!e.fog.enabled && !e.height_fog.enabled);
        assert_eq!(e.stage_light.direction, [0.0, -1.0, 0.0]);
        assert_eq!(e.stage_hemisphere.upper, [1.0; 4]);
        assert_eq!(e.shadow.color, SpmShadow::default().color);
    }

    #[test]
    fn rejects_foreign_and_truncated_files() {
        assert!(Spm::parse(b"#EMB").is_err());
        let mut lobby = file(0x460, |_| {});
        lobby[0x0C..0x10].copy_from_slice(&0x10u32.to_le_bytes());
        assert!(Spm::parse(&lobby).is_err());
        let d = file(0x460, |_| {});
        assert!(Spm::parse(&d[..0x300]).is_err());
    }
}

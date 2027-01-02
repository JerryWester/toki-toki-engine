//! Scene lighting inputs for the character and stage shaders, ported from the
//! CPU side of XV2's `xgcore.dll` and `render_pass_x64.dll`
//! (`dbxv2_slop_decomp`). The values come from the stage's `.spm`
//! ([`toki_formats::spm`]):
//!
//! - The fighters' key light is stored in *view space*:
//!   `Game::Common::Scene::UpdateLightMatrix` turns it by the inverse of the
//!   main camera's view matrix each frame, so fighters are lit from the
//!   camera's side whichever way they face. The stage's light is in world space.
//! - Light vector (`g_vLightVec0`): `getLightVector` in
//!   `src/xgcore/Eva/EmShaderDriverChain.cpp`, in object space.
//! - Rim light (`g_vRimColor`): `GetRimLightParameter` in the same file.
//! - Light and ambient colours (`MatDif*`, `MatSpc*`, `MatAmb*`):
//!   `src/xgcore/Eva/EmShaderDriverParam.cpp`.
//! - Fog: `EmShaderContext::ApplyFogParameter`.
//!
//! Everything here is render-only and never feeds `toki-sim`.

use glam::{Mat4, Vec3, Vec4};
use toki_formats::spm::{
    Hemisphere, SpmColorCorrection, SpmEdgeLine, SpmEntry, SpmFog, SpmGlare, SpmGlareParam,
    SpmHeightFog, SpmLight, SpmShadow,
};

/// A directional light in the units of `Eva::EmShaderContext`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyLight {
    /// The direction the light *travels*.
    pub direction: Vec3,
    /// RGB plus intensity in `w`.
    pub diffuse: Vec4,
    /// RGB plus intensity in `w`.
    pub specular: Vec4,
}

impl KeyLight {
    /// `EmShaderContext`'s initial light: white, straight down.
    pub const EVA_DEFAULT: Self = Self {
        direction: Vec3::NEG_Y,
        diffuse: Vec4::ONE,
        specular: Vec4::ONE,
    };

    /// The unit vector from a surface towards the light, in the space of a
    /// model placed by `model` (`getLightVector`: turned by the inverse world
    /// rotation, normalized and negated). A zero direction stays zero.
    pub fn object_vector(&self, model: Mat4) -> Vec3 {
        -model
            .inverse()
            .transform_vector3(self.direction)
            .normalize_or_zero()
    }
}

impl From<SpmLight> for KeyLight {
    fn from(l: SpmLight) -> Self {
        Self {
            direction: l.direction.into(),
            diffuse: l.diffuse.into(),
            specular: l.specular.into(),
        }
    }
}

/// Upper, middle and lower ambient colours: RGB plus intensity in `w`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HemisphereLight {
    pub upper: Vec4,
    pub middle: Vec4,
    pub lower: Vec4,
}

impl HemisphereLight {
    pub const WHITE: Self = Self {
        upper: Vec4::ONE,
        middle: Vec4::ONE,
        lower: Vec4::ONE,
    };
    /// The one of effects (light group 2), the same in every stage: `Scene::Initialize`
    /// sets it and no `.spm` changes it.
    pub const VFX: Self = Self {
        upper: Vec4::new(0.5, 0.65, 0.75, 0.6),
        middle: Vec4::new(0.826, 0.697, 0.573, 0.6),
        lower: Vec4::new(1.0, 0.789, 0.642, 1.2),
    };

    /// `getHemiSphereCoeffA/B/C`: ambient as a quadratic in the normal's
    /// height; the shader combines them. `w = 1`.
    pub fn coefficients(&self) -> [Vec4; 3] {
        let [u, m, l] = [self.upper, self.middle, self.lower].map(|c| c.truncate() * c.w);
        [
            ((l + u - m * 2.0) * 0.25).extend(1.0),
            ((u - l) * 0.5).extend(1.0),
            ((m * 2.0 + l + u) * 0.25).extend(1.0),
        ]
    }
}

impl From<Hemisphere> for HemisphereLight {
    fn from(h: Hemisphere) -> Self {
        Self {
            upper: h.upper.into(),
            middle: h.middle.into(),
            lower: h.lower.into(),
        }
    }
}

/// Distance fog. Shaders blend towards `colour * multiply + add`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fog {
    pub enabled: bool,
    pub multiply: Vec4,
    pub add: Vec4,
    pub start: f32,
    pub end: f32,
}

impl Fog {
    pub const OFF: Self = Self {
        enabled: false,
        multiply: Vec4::ONE,
        add: Vec4::ZERO,
        start: 1000.0,
        end: 2000.0,
    };

    /// `g_vFog`: `z + w * depth` is 1 at `start` and 0 at `end`.
    pub fn parameter(&self) -> Vec4 {
        let span = self.end - self.start;
        let scale = if span != 0.0 { 1.0 / span } else { 0.0 };
        Vec4::new(self.start, self.end, scale * self.end, -scale)
    }
}

impl From<SpmFog> for Fog {
    fn from(f: SpmFog) -> Self {
        Self {
            enabled: f.enabled,
            multiply: f.multiply.into(),
            add: f.add.into(),
            start: f.start,
            end: f.end,
        }
    }
}

/// Fog that depends on height as well, laid over [`Fog`]
/// (see [`SpmHeightFog`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeightFog {
    pub enabled: bool,
    pub from_camera: bool,
    pub clear_height: f32,
    pub fogged_height: f32,
    pub clear_distance: f32,
    pub fogged_distance: f32,
    pub multiply: Vec4,
    pub add: Vec4,
}

impl HeightFog {
    pub const OFF: Self = Self {
        enabled: false,
        from_camera: false,
        clear_height: -900.0,
        fogged_height: -1000.0,
        clear_distance: 0.0,
        fogged_distance: 10_000_000.0,
        multiply: Vec4::ONE,
        add: Vec4::ZERO,
    };

    /// `g_vHeightFog`: how clear a point is, from `x + y * height` and
    /// `z + w * depth`, each held to 0..1, added up and held to 1.
    pub fn parameter(&self, camera_height: f32) -> Vec4 {
        if !self.enabled {
            // Clear everywhere.
            return Vec4::X;
        }
        let base = if self.from_camera { camera_height } else { 0.0 };
        // 1 at `clear`, 0 at `fogged`.
        let line = |clear: f32, fogged: f32| {
            let span = fogged - clear;
            let scale = if span != 0.0 { 1.0 / span } else { 0.0 };
            (scale * fogged, -scale)
        };
        let (x, y) = line(base + self.clear_height, base + self.fogged_height);
        let (z, w) = line(self.clear_distance, self.fogged_distance);
        Vec4::new(x, y, z, w)
    }
}

impl From<SpmHeightFog> for HeightFog {
    fn from(f: SpmHeightFog) -> Self {
        Self {
            enabled: f.enabled,
            from_camera: f.from_camera,
            clear_height: f.clear_height,
            fogged_height: f.fogged_height,
            clear_distance: f.clear_distance,
            fogged_distance: f.fogged_distance,
            multiply: f.multiply.into(),
            add: f.add.into(),
        }
    }
}

/// One scene's lighting state.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneLighting {
    /// The fighters' light; its direction is in view space
    /// (see [`Self::chara_light_world`]).
    pub chara_light: KeyLight,
    pub chara_hemisphere: HemisphereLight,
    /// `m_rim_color`: RGB plus intensity in `w` (default white).
    pub rim_color: Vec4,
    /// `m_rim_param[0]`: rim strength when the camera looks along the light (front lit).
    pub rim_front: f32,
    /// `m_rim_param[1]`: rim strength when the camera looks into the light (back lit).
    pub rim_back: f32,
    /// The stage's light, in world space.
    pub stage_light: KeyLight,
    pub stage_hemisphere: HemisphereLight,
    pub fog: Fog,
    pub height_fog: HeightFog,
    pub shadow: SpmShadow,
    /// Colour correction of the finished picture (see [`crate::post`]).
    pub color_correction: SpmColorCorrection,
    /// MRT glare / bloom parameters (see [`crate::post`] and [`crate::game_shader`]).
    pub glare: SpmGlare,
    /// The outlines of the stage (see [`crate::bg_edge`]).
    pub edge_line: SpmEdgeLine,
}

impl SceneLighting {
    /// For stages without a readable `.spm`: the fighter light direction
    /// nearly every stage uses, and white light on the stage.
    pub fn fallback() -> Self {
        Self {
            chara_light: KeyLight {
                direction: Vec3::new(-0.70, 0.30, 0.65),
                ..KeyLight::EVA_DEFAULT
            },
            chara_hemisphere: HemisphereLight::WHITE,
            rim_color: Vec4::ONE,
            rim_front: 0.0,
            rim_back: 1.0,
            stage_light: KeyLight::EVA_DEFAULT,
            stage_hemisphere: HemisphereLight::WHITE,
            fog: Fog::OFF,
            height_fog: HeightFog::OFF,
            shadow: SpmShadow::default(),
            color_correction: SpmColorCorrection::default(),
            glare: SpmGlare::default(),
            edge_line: SpmEdgeLine::default(),
        }
    }

    pub fn from_spm(e: &SpmEntry) -> Self {
        Self {
            chara_light: e.chara_light.into(),
            chara_hemisphere: e.chara_hemisphere.into(),
            rim_color: e.rim_color.into(),
            rim_front: e.rim_front,
            rim_back: e.rim_back,
            stage_light: e.stage_light.into(),
            stage_hemisphere: e.stage_hemisphere.into(),
            fog: e.fog.into(),
            height_fog: e.height_fog.into(),
            shadow: e.shadow,
            color_correction: e.color_correction,
            glare: e.glare,
            edge_line: e.edge_line,
        }
    }

    /// `EmShaderContext::SetMrtGlareEnable`: PS `c7` (`g_vTone_PS`) holds
    /// `(color.rgb * scale, threshold)`.
    pub fn glare_tone_parameter(param: &SpmGlareParam) -> Vec4 {
        (Vec3::from(param.color) * param.scale).extend(param.threshold)
    }

    /// The fighters' light turned into world space for this frame's view
    /// matrix (`Scene::UpdateLightMatrix`).
    pub fn chara_light_world(&self, view: Mat4) -> KeyLight {
        KeyLight {
            direction: view.inverse().transform_vector3(self.chara_light.direction),
            ..self.chara_light
        }
    }

    /// `LightColor`: a light's RGB scaled by its intensity (`w`), `w = 1`.
    pub fn light_color(color: Vec4) -> Vec4 {
        (color.truncate() * color.w).extend(1.0)
    }

    /// `GetRimLightParameter`: the rim colour for the current view.
    ///
    /// The game blends between the front and back rim strengths by how much the
    /// camera faces into the light: `t = (1 - dot(view_forward, light_direction)) / 2`,
    /// so `t = 0` when the light comes from behind the camera and `t = 1` when the
    /// camera looks straight into it. `xyz` is the premultiplied rim colour scaled
    /// by the blended strength; `w` is the blended strength with both ends clamped
    /// at zero.
    ///
    /// `light_direction` is in world space; `view_forward` is the third column of
    /// the game's view matrix, i.e. the direction the camera looks. Like the game,
    /// neither vector is normalized here.
    pub fn rim_light_parameter(&self, light_direction: Vec3, view_forward: Vec3) -> Vec4 {
        let t = (1.0 - view_forward.dot(light_direction)) * 0.5;
        let premultiplied = self.rim_color.truncate() * self.rim_color.w;
        let a = premultiplied * self.rim_front;
        let b = premultiplied * self.rim_back;
        let rgb = (b - a) * t + a;
        let lo = self.rim_front.max(0.0);
        let hi = self.rim_back.max(0.0);
        rgb.extend((hi - lo) * t + lo)
    }
}

impl Default for SceneLighting {
    fn default() -> Self {
        Self::fallback()
    }
}

/// One active dynamic point light fed to [`assign_light_chara`] and stage SSPL
/// (`Eva::EmLight` created by `LightingInterface::AddLight(2, ...)`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicPointLight {
    pub position: Vec3,
    /// RGB plus intensity in `w`.
    pub diffuse: Vec4,
    /// RGB plus intensity in `w`.
    pub specular: Vec4,
    pub attenuation_start: f32,
    pub attenuation_end: f32,
    /// Bit 0 = character DynToon (`1`), bit 1 = stage SSPL (`2`), bit 2 = misc (`4`).
    pub enable_mask: u32,
}

/// Per-character DynToon dynamic point light constants uploaded by
/// `DynToonLightInterface::ApplyShaderConstants` (`g_vColor0..2_PS`, `g_vParam3..5_PS`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaDynToonLight {
    /// `g_vColor0_PS` (PS `c0x5e`): blended point-light diffuse RGB + intensity in `w`.
    pub diffuse: Vec4,
    /// `g_vColor1_PS` (PS `c0x5f`): scene rim color (`m_rim_color`).
    pub rim: Vec4,
    /// `g_vColor2_PS` (PS `c0x60`): blended point-light specular RGB + intensity in `w`.
    pub specular: Vec4,
    /// `g_vParam3_PS.x` (PS `c0x71`): base toon weight (`1.0`).
    pub base_alpha: f32,
    /// `g_vParam3_PS.y` (PS `c0x71`): dynamic toon blend weight `clamp(diffuse.w * 0.5, 0, 1)`.
    pub blend_alpha: f32,
    /// `g_vParam4_PS.x` (PS `c0x72`): blended attenuation start.
    pub attenuation_start: f32,
    /// `g_vParam4_PS.y` (PS `c0x72`): blended attenuation end.
    pub attenuation_end: f32,
    /// Blended world-space light position `(x, y, z, 1.0)`. `g_vParam5_PS` (PS `c0x73`)
    /// gets it in model space, see [`Self::object_position`].
    pub position: Vec4,
}

impl CharaDynToonLight {
    /// Inactive DynToon light (`blend_alpha = 0.0`, `base_alpha = 1.0`).
    pub const OFF: Self = Self {
        diffuse: Vec4::new(0.0, 0.0, 0.0, 1.0),
        rim: Vec4::new(0.0, 0.0, 0.0, 1.0),
        specular: Vec4::new(0.0, 0.0, 0.0, 1.0),
        base_alpha: 1.0,
        blend_alpha: 0.0,
        attenuation_start: 0.0,
        attenuation_end: 0.0,
        position: Vec4::W,
    };

    /// The light position in the character's model space (`Chara::ApplyLight`, `0x140289850`).
    pub fn object_position(&self, model: Mat4) -> Vec4 {
        model
            .inverse()
            .transform_point3(self.position.truncate())
            .extend(1.0)
    }
}

impl Default for CharaDynToonLight {
    fn default() -> Self {
        Self::OFF
    }
}

/// `LightingInterface.cpp::blendCharaColor`.
fn blend_chara_color(dst: &mut Vec4, src: Vec4, atten: f32) {
    let a = src.w * atten;
    if a <= 0.0 {
        return;
    }
    let w = a / (a + dst.w);
    if w == 0.0 {
        return;
    }
    let inv = 1.0 - w;
    dst.x = (dst.x * inv + src.x * w).max(0.0);
    dst.y = (dst.y * inv + src.y * w).max(0.0);
    dst.z = (dst.z * inv + src.z * w).max(0.0);
    dst.w = (dst.w * inv + a * w).max(0.0);
}

/// `LightingInterface::calcLuminance`.
fn calc_light_luminance(light: &DynamicPointLight, target: Vec3) -> Option<(f32, f32)> {
    let dist = (target - light.position).length() - 1.0;
    let atten = if dist <= light.attenuation_start {
        1.0
    } else if dist >= light.attenuation_end {
        0.0
    } else {
        1.0 - (dist - light.attenuation_start) / (light.attenuation_end - light.attenuation_start)
    };
    if atten <= 0.0 {
        return None;
    }
    let d = light.diffuse;
    let s = light.specular;
    let d_lum = (d.x * 0.299 + d.y * 0.587 + d.z * 0.114) * d.w;
    let s_lum = (s.x * 0.299 + s.y * 0.587 + s.z * 0.114) * s.w;
    let lum = d_lum.max(s_lum) * atten;
    Some((lum, atten))
}

/// Computes per-character DynToon point lighting and shifted key-light direction,
/// translating `LightingInterface::assignLightChara` (`LightingInterface.cpp`). `target`
/// is the character's chest bone (`Chara::vf66(.., 1)` = `b_C_Chest`).
///
/// The game also has a light filter: while the camera is divided between two fighters in
/// a clash, each is lit only by the lights spawned for its own half (`Chara::vf36`, BAC
/// effect flag `0x20`). The engine has no divided camera, so nothing is filtered.
pub fn assign_light_chara(
    mut main_light: KeyLight,
    rim_color: Vec4,
    target: Vec3,
    lights: &[DynamicPointLight],
) -> (KeyLight, CharaDynToonLight) {
    let mut pos = Vec3::ZERO;
    let mut diff = Vec4::ZERO;
    let mut spec = Vec4::ZERO;
    let mut att_start = 0.0f32;
    let mut att_end = 0.0f32;
    let mut max_lum = 0.0f32;

    for light in lights {
        if (light.enable_mask & 1) == 0 {
            continue;
        }
        let Some((lum, atten)) = calc_light_luminance(light, target) else {
            continue;
        };
        if lum <= f32::EPSILON {
            continue;
        }
        let w = lum / (lum + max_lum);
        pos += (light.position - pos) * w;
        let inv = 1.0 - w;
        att_start = inv * att_start + w * light.attenuation_start;
        att_end = inv * att_end + w * light.attenuation_end;

        blend_chara_color(&mut diff, light.diffuse, atten);
        blend_chara_color(&mut spec, light.specular, atten);
        if lum > max_lum {
            max_lum = lum;
        }
    }

    if max_lum > 0.2 {
        let t = (max_lum - 0.2).min(1.0);
        let to_target = (target - pos).normalize_or_zero();
        let blended = main_light.direction + (to_target - main_light.direction) * t;
        main_light.direction = blended.normalize_or_zero();
    }

    let dyn_toon = CharaDynToonLight {
        diffuse: diff,
        rim: rim_color,
        specular: spec,
        base_alpha: 1.0,
        blend_alpha: (diff.w * 0.5).clamp(0.0, 1.0),
        attenuation_start: att_start,
        attenuation_end: att_end,
        position: pos.extend(1.0),
    };
    (main_light, dyn_toon)
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Quat;

    fn close(a: Vec4, b: Vec4) -> bool {
        (a - b).abs().max_element() < 1e-6
    }

    #[test]
    fn light_vector_negates_and_normalizes() {
        let light = |direction| KeyLight {
            direction,
            ..KeyLight::EVA_DEFAULT
        };
        assert_eq!(
            light(Vec3::new(0.0, -2.0, 0.0)).object_vector(Mat4::IDENTITY),
            Vec3::Y
        );
        assert_eq!(light(Vec3::ZERO).object_vector(Mat4::IDENTITY), Vec3::ZERO);
    }

    #[test]
    fn light_vector_is_in_object_space() {
        // A model turned to face the light sees it straight ahead, wherever it stands.
        let model =
            Mat4::from_rotation_translation(Quat::from_rotation_y(0.7), Vec3::new(5.0, 1.0, 2.0));
        let towards = model.transform_vector3(Vec3::Z);
        let light = KeyLight {
            direction: -towards,
            ..KeyLight::EVA_DEFAULT
        };
        assert!((light.object_vector(model) - Vec3::Z).length() < 1e-6);
    }

    #[test]
    fn chara_light_follows_the_camera() {
        // Whichever way the camera looks, the light reaches the side facing it.
        let lighting = SceneLighting::fallback();
        for eye in [
            Vec3::new(0.0, 1.0, -5.0),
            Vec3::new(4.0, 2.0, 3.0),
            Vec3::new(-6.0, 0.0, 1.0),
        ] {
            let view = glam::camera::lh::view::look_at_mat4(eye, Vec3::ZERO, Vec3::Y);
            let towards_light = lighting
                .chara_light_world(view)
                .object_vector(Mat4::IDENTITY);
            assert!(towards_light.dot(eye.normalize()) > 0.5);
        }
    }

    #[test]
    fn hemisphere_coefficients_match_the_three_colours() {
        let h = HemisphereLight {
            upper: Vec4::new(1.0, 0.5, 0.0, 2.0),
            middle: Vec4::new(0.5, 0.5, 0.5, 1.0),
            lower: Vec4::new(0.25, 0.0, 1.0, 1.0),
        };
        let [a, b, c] = h.coefficients();
        assert!(close(a, Vec4::new((0.25 + 2.0 - 1.0) / 4.0, 0.0, 0.0, 1.0)));
        assert!(close(b, Vec4::new(0.875, 0.5, -0.5, 1.0)));
        assert!(close(c, Vec4::new((1.0 + 0.25 + 2.0) / 4.0, 0.5, 0.5, 1.0)));
    }

    #[test]
    fn fog_factor_runs_from_start_to_end() {
        let p = Fog {
            start: 30.0,
            end: 500.0,
            ..Fog::OFF
        }
        .parameter();
        assert!((p.z + p.w * 30.0 - 1.0).abs() < 1e-6);
        assert!((p.z + p.w * 500.0).abs() < 1e-6);
    }

    #[test]
    fn height_fog_follows_height_and_distance() {
        // The World Tournament's.
        let fog = HeightFog {
            enabled: true,
            from_camera: true,
            clear_height: 30.0,
            fogged_height: -5.0,
            clear_distance: 0.0,
            fogged_distance: 300.0,
            ..HeightFog::OFF
        };
        let clear = |fog: &HeightFog, y: f32, depth: f32| {
            let p = fog.parameter(2.0);
            let part = |a: f32| a.clamp(0.0, 1.0);
            (part(p.x + p.y * y) + part(p.z + p.w * depth)).min(1.0)
        };
        // Heights count from the camera, which is at 2.
        assert!(clear(&fog, -3.0, 300.0).abs() < 1e-6);
        assert!((clear(&fog, 32.0, 1000.0) - 1.0).abs() < 1e-6);
        assert!((clear(&fog, -3.0, 150.0) - 0.5).abs() < 1e-6);
        assert!((clear(&fog, 14.5, 1000.0) - 0.5).abs() < 1e-6);
        assert!((clear(&fog, -3.0, 0.0) - 1.0).abs() < 1e-6);

        // Some stages have fog above and none below.
        let above = HeightFog {
            from_camera: false,
            clear_height: 0.0,
            fogged_height: 30.0,
            ..fog
        };
        assert!((clear(&above, 0.0, 500.0) - 1.0).abs() < 1e-6);
        assert!(clear(&above, 30.0, 500.0).abs() < 1e-6);

        assert_eq!(clear(&HeightFog::OFF, -5000.0, 9000.0), 1.0);
    }

    #[test]
    fn rim_follows_front_back_blend() {
        let l = SceneLighting {
            rim_color: Vec4::new(1.0, 0.5, 0.25, 0.5),
            rim_front: 0.2,
            rim_back: 0.8,
            ..SceneLighting::fallback()
        };
        // Light travels -Y. Camera looking down (+light): front lit, t = 0.
        let front = l.rim_light_parameter(Vec3::NEG_Y, Vec3::NEG_Y);
        assert!(close(front, Vec4::new(0.1, 0.05, 0.025, 0.2)));
        // Camera looking up into the light: back lit, t = 1.
        let back = l.rim_light_parameter(Vec3::NEG_Y, Vec3::Y);
        assert!(close(back, Vec4::new(0.4, 0.2, 0.1, 0.8)));
        // Perpendicular: halfway.
        let side = l.rim_light_parameter(Vec3::NEG_Y, Vec3::X);
        assert!(close(side, Vec4::new(0.25, 0.125, 0.0625, 0.5)));
    }

    #[test]
    fn rim_strength_clamps_negative_ends() {
        let l = SceneLighting {
            rim_front: -1.0,
            rim_back: 1.0,
            ..SceneLighting::fallback()
        };
        // w uses max(front, 0); the colour keeps the signed blend.
        let front = l.rim_light_parameter(Vec3::NEG_Y, Vec3::NEG_Y);
        assert!(close(front, Vec4::new(-1.0, -1.0, -1.0, 0.0)));
    }

    #[test]
    fn default_rim_is_off_when_front_lit() {
        let l = SceneLighting::fallback();
        assert!(close(
            l.rim_light_parameter(Vec3::NEG_Y, Vec3::NEG_Y),
            Vec4::ZERO
        ));
        assert!(close(
            l.rim_light_parameter(Vec3::NEG_Y, Vec3::Y),
            Vec4::ONE
        ));
    }

    #[test]
    fn light_color_scales_by_intensity() {
        let c = SceneLighting::light_color(Vec4::new(1.0, 0.5, 0.0, 0.5));
        assert!(close(c, Vec4::new(0.5, 0.25, 0.0, 1.0)));
    }

    #[test]
    fn assign_light_chara_blends_and_shifts_direction() {
        let main = KeyLight {
            direction: Vec3::NEG_Y,
            ..KeyLight::EVA_DEFAULT
        };
        let lights = [
            DynamicPointLight {
                position: Vec3::new(3.0, 1.0, 0.0),
                diffuse: Vec4::new(0.2, 0.6, 1.0, 1.6),
                specular: Vec4::ZERO,
                attenuation_start: 1.0,
                attenuation_end: 5.0,
                enable_mask: 0x7,
            },
            // Stage-only light (bit 0 unset) must be ignored by character DynToon.
            DynamicPointLight {
                position: Vec3::new(0.0, 1.0, 0.0),
                diffuse: Vec4::new(1.0, 0.0, 0.0, 10.0),
                specular: Vec4::ZERO,
                attenuation_start: 0.0,
                attenuation_end: 10.0,
                enable_mask: 0x2,
            },
        ];
        // Distance from (0, 1, 0) to (3, 1, 0) is 3.0; minus 1.0 = 2.0 -> atten = 0.75.
        let (shifted, dyn_toon) =
            assign_light_chara(main, Vec4::ONE, Vec3::new(0.0, 1.0, 0.0), &lights);
        assert!(close(dyn_toon.position, Vec4::new(3.0, 1.0, 0.0, 1.0)));
        assert!((dyn_toon.attenuation_start - 1.0).abs() < 1e-6);
        assert!((dyn_toon.attenuation_end - 5.0).abs() < 1e-6);
        // diff.a = 1.6 * 0.75 = 1.2 -> blend_alpha = clamp(0.6, 0, 1) = 0.6.
        assert!((dyn_toon.diffuse.w - 1.2).abs() < 1e-5);
        assert!((dyn_toon.blend_alpha - 0.6).abs() < 1e-5);
        assert_eq!(dyn_toon.base_alpha, 1.0);
        // Luminance = (0.2*0.299 + 0.6*0.587 + 1.0*0.114)*1.6*0.75 = 0.6312 > 0.2 -> shifted toward -X.
        assert!(shifted.direction.x < -0.2);
        assert!((shifted.direction.length() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn dyn_toon_position_is_in_model_space() {
        // A light 2 m in front of a turned and moved character is 2 m along its +Z.
        let model =
            Mat4::from_rotation_translation(Quat::from_rotation_y(1.1), Vec3::new(8.0, 2.0, -3.0));
        let light = CharaDynToonLight {
            position: model.transform_point3(Vec3::Z * 2.0).extend(1.0),
            ..CharaDynToonLight::OFF
        };
        let p = light.object_position(model);
        assert!((p - Vec4::new(0.0, 0.0, 2.0, 1.0)).length() < 1e-5);
    }

    #[test]
    fn assign_light_chara_out_of_range_stays_inactive() {
        let main = KeyLight::EVA_DEFAULT;
        let far = [DynamicPointLight {
            position: Vec3::new(20.0, 0.0, 0.0),
            diffuse: Vec4::new(1.0, 1.0, 1.0, 2.0),
            specular: Vec4::ZERO,
            attenuation_start: 1.0,
            attenuation_end: 5.0,
            enable_mask: 0x7,
        }];
        let (shifted, dyn_toon) = assign_light_chara(main, Vec4::ONE, Vec3::ZERO, &far);
        assert_eq!(shifted.direction, main.direction);
        assert_eq!(dyn_toon.blend_alpha, 0.0);
        assert_eq!(dyn_toon.diffuse, Vec4::ZERO);
    }

    #[test]
    fn glare_tone_parameter_packs_scaled_color_and_threshold() {
        let p = SpmGlareParam {
            threshold: 0.512,
            color: [1.0, 0.5, 0.25],
            scale: 0.2,
        };
        assert!(close(
            SceneLighting::glare_tone_parameter(&p),
            Vec4::new(0.2, 0.1, 0.05, 0.512)
        ));
    }
}

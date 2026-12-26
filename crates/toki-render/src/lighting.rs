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
    Hemisphere, SpmColorCorrection, SpmEntry, SpmFog, SpmGlare, SpmGlareParam, SpmLight, SpmShadow,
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
    pub shadow: SpmShadow,
    /// Colour correction of the finished picture (see [`crate::post`]).
    pub color_correction: SpmColorCorrection,
    /// MRT glare / bloom parameters (see [`crate::post`] and [`crate::game_shader`]).
    pub glare: SpmGlare,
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
            shadow: SpmShadow::default(),
            color_correction: SpmColorCorrection::default(),
            glare: SpmGlare::default(),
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
            shadow: e.shadow,
            color_correction: e.color_correction,
            glare: e.glare,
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

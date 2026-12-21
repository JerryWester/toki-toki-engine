//! Scene lighting inputs for the character and stage shaders, ported from the
//! CPU side of XV2's `xgcore.dll` (`dbxv2_slop_decomp`).
//!
//! The game's HLSL lives in its shader archives, which the decomp does not
//! cover yet. What the decomp *does* recover is how the engine fills the
//! shader constants each shader reads. This module ports those producers so
//! the WGSL shaders receive the same inputs the original shaders do:
//!
//! - Default light, hemisphere and rim values: `Eva::EmShaderContext`
//!   initializer (`src/xgcore/Eva/EmShaderContext.cpp`).
//! - Light vector (`GlobalLightVec*`): `getLightVector` in
//!   `src/xgcore/Eva/EmShaderDriverChain.cpp`.
//! - Rim light (`GlobalRimLight`, PS `c17` / VS `c54`): `GetRimLightParameter`
//!   in the same file.
//! - Light colours (`MatDif*`, `MatSpc*`): `LightMaterialColor` / `LightColor`
//!   in `src/xgcore/Eva/EmShaderDriverParam.cpp`.
//!
//! Battle stages override these through `Game::Common::LightingInterface`
//! (`SetRimColor(color, front, back)`, `SetHemiSphere`, the main chara light)
//! from the stage's `.spm`, which the engine does not parse yet; until then the
//! renderer uses [`SceneLighting::battle_placeholder`].
//!
//! Everything here is render-only and never feeds `toki-sim`.

use glam::{Vec3, Vec4};

/// One scene's lighting state, in the units of `Eva::EmShaderContext`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SceneLighting {
    /// `m_light_direction[0]`: the direction the key light *travels*
    /// (EmShaderContext default `(0, -1, 0)`, straight down).
    pub direction: Vec3,
    /// `m_light_diffuse[0]`: RGB plus intensity in `w`.
    pub diffuse: Vec4,
    /// `m_light_specular[0]`: RGB plus intensity in `w`.
    pub specular: Vec4,
    /// `m_rim_color`: RGB plus intensity in `w` (default white).
    pub rim_color: Vec4,
    /// `m_rim_param[0]`: rim strength when the camera looks along the light (front lit).
    pub rim_front: f32,
    /// `m_rim_param[1]`: rim strength when the camera looks into the light (back lit).
    pub rim_back: f32,
}

impl SceneLighting {
    /// The exact values `Eva::EmShaderContext` initializes itself with.
    pub fn eva_default() -> Self {
        Self {
            direction: Vec3::new(0.0, -1.0, 0.0),
            diffuse: Vec4::ONE,
            specular: Vec4::ONE,
            rim_color: Vec4::ONE,
            rim_front: 0.0,
            rim_back: 1.0,
        }
    }

    /// Eva defaults with the engine's existing oblique key light, which reads better
    /// than the straight-down default until the stage `.spm` light is parsed.
    pub fn battle_placeholder() -> Self {
        Self {
            direction: -Vec3::new(0.45, 0.85, 0.35).normalize(),
            ..Self::eva_default()
        }
    }

    /// `getLightVector`: the unit vector from the surface towards the light
    /// (the light direction normalized and negated). A zero direction stays zero.
    pub fn light_vector(&self) -> Vec3 {
        let length = self.direction.length();
        let v = if length != 0.0 {
            self.direction / length
        } else {
            self.direction
        };
        -v
    }

    /// `LightColor`: a light's RGB scaled by its intensity (`w`), `w = 1`.
    pub fn light_color(color: Vec4) -> Vec4 {
        Vec4::new(color.x * color.w, color.y * color.w, color.z * color.w, 1.0)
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
    /// `view_forward` is the third column of the game's view matrix, i.e. the
    /// direction the camera looks; like the game, neither vector is normalized here.
    pub fn rim_light_parameter(&self, view_forward: Vec3) -> Vec4 {
        let t = (1.0 - view_forward.dot(self.direction)) * 0.5;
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
        Self::battle_placeholder()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec4, b: Vec4) -> bool {
        (a - b).abs().max_element() < 1e-6
    }

    #[test]
    fn light_vector_negates_and_normalizes() {
        let l = SceneLighting {
            direction: Vec3::new(0.0, -2.0, 0.0),
            ..SceneLighting::eva_default()
        };
        assert_eq!(l.light_vector(), Vec3::Y);
        let zero = SceneLighting {
            direction: Vec3::ZERO,
            ..SceneLighting::eva_default()
        };
        assert_eq!(zero.light_vector(), Vec3::ZERO);
    }

    #[test]
    fn placeholder_keeps_engine_light() {
        let v = SceneLighting::battle_placeholder().light_vector();
        assert!((v - Vec3::new(0.45, 0.85, 0.35).normalize()).length() < 1e-6);
    }

    #[test]
    fn rim_follows_front_back_blend() {
        let l = SceneLighting {
            rim_color: Vec4::new(1.0, 0.5, 0.25, 0.5),
            rim_front: 0.2,
            rim_back: 0.8,
            ..SceneLighting::eva_default()
        };
        // Light travels -Y. Camera looking down (+light): front lit, t = 0.
        let front = l.rim_light_parameter(Vec3::NEG_Y);
        assert!(close(front, Vec4::new(0.1, 0.05, 0.025, 0.2)));
        // Camera looking up into the light: back lit, t = 1.
        let back = l.rim_light_parameter(Vec3::Y);
        assert!(close(back, Vec4::new(0.4, 0.2, 0.1, 0.8)));
        // Perpendicular: halfway.
        let side = l.rim_light_parameter(Vec3::X);
        assert!(close(side, Vec4::new(0.25, 0.125, 0.0625, 0.5)));
    }

    #[test]
    fn rim_strength_clamps_negative_ends() {
        let l = SceneLighting {
            rim_front: -1.0,
            rim_back: 1.0,
            ..SceneLighting::eva_default()
        };
        // w uses max(front, 0); the colour keeps the signed blend.
        let front = l.rim_light_parameter(Vec3::NEG_Y);
        assert!(close(front, Vec4::new(-1.0, -1.0, -1.0, 0.0)));
    }

    #[test]
    fn eva_default_rim_is_off_when_front_lit() {
        let l = SceneLighting::eva_default();
        assert!(close(l.rim_light_parameter(Vec3::NEG_Y), Vec4::ZERO));
        assert!(close(l.rim_light_parameter(Vec3::Y), Vec4::ONE));
    }

    #[test]
    fn light_color_scales_by_intensity() {
        let c = SceneLighting::light_color(Vec4::new(1.0, 0.5, 0.0, 0.5));
        assert!(close(c, Vec4::new(0.5, 0.25, 0.0, 1.0)));
    }
}

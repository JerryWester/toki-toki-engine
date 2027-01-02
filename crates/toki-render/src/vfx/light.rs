//! Dynamic VFX point light runtime (`DBXV2/Game/Vfx/Light.cpp`, `LightContainer.cpp`,
//! `xgcore/Eva/EmLight.cpp`).
//!
//! Evaluates `#EMA` light motion tracks (`kind == 2`) attached to VFX spawn entries
//! (`PoolKind::Light = 3`) and produces world-space dynamic point lights each frame
//! for character DynToon lighting and stage SSPL. Strictly render-only (never touches
//! `toki-sim`).

use std::sync::Arc;

use glam::{Vec3, Vec4};
use toki_formats::eepk::flags24;
use toki_formats::ema::EmaFile;

use crate::lighting::DynamicPointLight;
use crate::vfx::effect::EffectTransform;

/// `LightingInterface::getLightAttribute(2)`, the mask used when `makeLightMask` is 0:
/// character DynToon (`1`), stage SSPL (`2`), and misc (`4`). The table (0, 6, 7) is
/// read from `render_pass_x64.dll` (`0x18005d210`).
pub const DEFAULT_VFX_LIGHT_MASK: u32 = 0x7;

/// Bit mask for character DynToon lighting (`(enable_mask & 1) != 0`).
pub const LIGHT_MASK_CHARA: u32 = 0x1;

/// Bit mask for stage screen-space point lighting (`(enable_mask & 2) != 0`).
pub const LIGHT_MASK_STAGE_SSPL: u32 = 0x2;

/// `Vfx/Light.cpp::makeLightMask` + `LightingInterface::AddLight(2, mask, param)` default.
pub fn make_light_mask(flags_24: u32) -> u32 {
    let mut mask = 0u32;
    if (flags_24 & 0x10) != 0 {
        mask |= 1;
    }
    if (flags_24 & 0x20) != 0 {
        mask |= 2;
    }
    if (flags_24 & 0x40) != 0 {
        mask |= 4;
    }
    if mask == 0 {
        DEFAULT_VFX_LIGHT_MASK
    } else {
        mask
    }
}

/// Active point light snapshot emitted by [`LightInstance`] for the current frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ActiveVfxLight {
    pub position: Vec3,
    /// RGB plus intensity in `w` (`EmLight::m_diffuse`).
    pub diffuse: Vec4,
    /// RGB plus intensity in `w` (`EmLight::m_specular`).
    pub specular: Vec4,
    pub attenuation_start: f32,
    pub attenuation_end: f32,
    /// Light group mask: bit 0 = Chara DynToon, bit 1 = Stage SSPL, bit 2 = misc.
    pub enable_mask: u32,
    pub owner_id: Option<u32>,
    /// Multiplies the intensity for fighters, not for the stage.
    pub chara_strength: f32,
}

impl ActiveVfxLight {
    /// The light as fighters get it.
    pub fn for_chara(self) -> DynamicPointLight {
        let mut light = DynamicPointLight::from(self);
        light.diffuse.w *= self.chara_strength;
        light.specular.w *= self.chara_strength;
        light
    }
}

impl From<ActiveVfxLight> for DynamicPointLight {
    fn from(l: ActiveVfxLight) -> Self {
        Self {
            position: l.position,
            diffuse: l.diffuse,
            specular: l.specular,
            attenuation_start: l.attenuation_start,
            attenuation_end: l.attenuation_end,
            enable_mask: l.enable_mask,
        }
    }
}

/// Live VFX light instance matching `XG::Game::Vfx::Light`.
pub struct LightInstance {
    pub effect_id: u32,
    pub package_key: (i16, i32),
    pub transform: EffectTransform,
    ema: Arc<EmaFile>,
    motion_index: usize,
    frame: f32,
    enable_mask: u32,
    position: Vec3,
    diffuse: Vec4,
    specular: Vec4,
    attenuation_start: f32,
    attenuation_end: f32,
    /// Set once the light has been evaluated, that is once its delay is over.
    lit: bool,
    pub finished: bool,
    /// See [`ActiveVfxLight::chara_strength`].
    pub chara_strength: f32,
}

impl LightInstance {
    pub fn new(
        effect_id: u32,
        package_key: (i16, i32),
        transform: EffectTransform,
        ema: Arc<EmaFile>,
    ) -> Self {
        let motion_count = ema.motions.len();
        let req = transform.entry.motion_id as usize;
        let motion_index = if req < motion_count && ema.motion(req).is_some() {
            req
        } else {
            0
        };
        let enable_mask = make_light_mask(transform.flags_24);
        let start_pos = transform.world_matrix.w_axis.truncate();
        let mut inst = Self {
            effect_id,
            package_key,
            transform,
            ema,
            motion_index,
            frame: 0.0,
            enable_mask,
            position: start_pos,
            // `EmLight::EmLight`: diffuse = (1, 1, 1, 1), specular = (0, 0, 0, 0).
            diffuse: Vec4::ONE,
            specular: Vec4::ZERO,
            attenuation_start: 0.0,
            attenuation_end: 0.0,
            lit: false,
            finished: false,
            chara_strength: 1.0,
        };
        // While an entry is delayed the game's light exists, but holds the last value of
        // the motion object it shares with earlier plays (dark after a normal end, and
        // out of range on the first play). That is not modelled: a delayed light is off.
        if inst.transform.delay_frames <= 0.0 {
            inst.evaluate_motion();
        }
        inst
    }

    /// `Light::Update`: advances the motion by `step` frames. A light that is only
    /// hidden (owner invisible, or outside its distance range) keeps shining, because
    /// `LightingInterface` never looks at the effect's visibility.
    pub fn update(&mut self, step: f32) {
        if self.transform.released {
            self.finished = true;
            return;
        }
        // `Light::vf21` runs even while the motion waits.
        self.position = self.transform.world_matrix.w_axis.truncate();
        if self.transform.delay_frames > 0.0 {
            return;
        }

        let Some(motion) = self.ema.motion(self.motion_index) else {
            self.finished = true;
            return;
        };

        self.frame += step;
        let frame_count = motion.frame_count as f32;

        if (self.transform.flags_24 & flags24::LOOP) != 0 {
            let start = f32::from(self.transform.entry.loop_start);
            let mut end = f32::from(self.transform.entry.loop_end);
            if start == end {
                end = frame_count - 1.0;
            }
            if self.frame > end {
                self.frame = self.frame - end + start;
            }
        } else if self.frame >= frame_count + 1.0 {
            self.finished = true;
            return;
        }

        self.evaluate_motion();
    }

    fn evaluate_motion(&mut self) {
        self.lit = true;
        let Some(motion) = self.ema.motion(self.motion_index) else {
            return;
        };
        if motion.kind != 2 {
            return;
        }
        // `EmLight::AssignMotion`:
        // - component 0: position (v0)
        // - component 1: direction (v1) — unused for point lights (m_type = 3)
        // - component 2: diffuse color (r, g, b, a = intensity)
        // - component 3: attenuation_start (0), attenuation_end (1), cone angles (2, 3)
        let mut pos = self.position;
        let mut pos_touched = false;
        let mut diffuse = self.diffuse;
        let mut att_start = self.attenuation_start;
        let mut att_end = self.attenuation_end;

        for track in &motion.tracks {
            let Some(v) = track.evaluate(self.frame) else {
                continue;
            };
            match (track.component, track.axis) {
                (0, 0) => {
                    pos.x = v;
                    pos_touched = true;
                }
                (0, 1) => {
                    pos.y = v;
                    pos_touched = true;
                }
                (0, 2) => {
                    pos.z = v;
                    pos_touched = true;
                }
                (2, 0) => diffuse.x = v,
                (2, 1) => diffuse.y = v,
                (2, 2) => diffuse.z = v,
                (2, 3) => diffuse.w = v,
                (3, 0) => att_start = v,
                (3, 1) => att_end = v,
                _ => {}
            }
        }

        if pos_touched {
            self.position = pos;
        }
        self.diffuse = diffuse;
        self.attenuation_start = att_start;
        self.attenuation_end = att_end;
    }

    /// Returns the active point light for this frame, unless it is finished or still delayed.
    pub fn active_light(&self) -> Option<ActiveVfxLight> {
        if self.finished || !self.lit {
            return None;
        }
        Some(ActiveVfxLight {
            position: self.position,
            diffuse: self.diffuse,
            specular: self.specular,
            attenuation_start: self.attenuation_start,
            attenuation_end: self.attenuation_end,
            enable_mask: self.enable_mask,
            owner_id: self.transform.owner_id,
            chara_strength: self.chara_strength,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Mat4;
    use toki_formats::eepk::{SpawnEntry, flags24};
    use toki_formats::ema::{EmaKey, EmaMotion, EmaTrack};

    use crate::vfx::effect::{VfxCamera, VfxRng};

    fn test_spawn(flags_24: u32, delay_frames: i16) -> SpawnEntry {
        SpawnEntry {
            resource_index: 0,
            pool_type: 3,
            attach_type: 0,
            turn_mode: 0,
            release_mode: 2,
            axis: 2,
            offset_scale: 0.0,
            delay_frames,
            motion_id: 0,
            flags20: 0,
            flags24: flags_24,
            offset: [0.0; 3],
            rot_x: [0.0; 2],
            rot_y: [0.0; 2],
            rot_z: [0.0; 2],
            scale: [1.0, 1.0],
            fade_near: 0.0,
            fade_far: 0.0,
            loop_start: 0,
            loop_end: 0,
            bone_name: None,
        }
    }

    fn linear_track(component: u8, axis: u8, keys: &[(u16, f32)]) -> EmaTrack {
        EmaTrack {
            target_index: 0,
            component,
            axis,
            interp: 8,
            relative: false,
            keys: keys
                .iter()
                .map(|&(frame, value)| EmaKey {
                    frame,
                    value,
                    in_tangent: 0.0,
                    out_tangent: 0.0,
                })
                .collect(),
        }
    }

    fn sample_light_ema(frame_count: u16) -> Arc<EmaFile> {
        Arc::new(EmaFile {
            value_count: 0,
            node_names: Vec::new(),
            motions: vec![Some(EmaMotion {
                name: "StoredFcvAction".into(),
                frame_count,
                kind: 2,
                param: 1,
                tracks: vec![
                    linear_track(2, 0, &[(0, 0.2), (10, 0.2)]),
                    linear_track(2, 1, &[(0, 0.5), (10, 0.5)]),
                    linear_track(2, 2, &[(0, 1.0), (10, 1.0)]),
                    linear_track(2, 3, &[(0, 0.0), (5, 2.0), (10, 0.0)]),
                    linear_track(3, 0, &[(0, 0.5), (10, 0.5)]),
                    linear_track(3, 1, &[(0, 3.0), (5, 8.0), (10, 3.0)]),
                ],
            })],
        })
    }

    fn test_camera() -> VfxCamera {
        VfxCamera::from_view_proj(Mat4::IDENTITY, Mat4::IDENTITY, Vec3::new(0.0, 1.0, -5.0))
    }

    #[test]
    fn make_light_mask_maps_bits_and_defaults_to_all() {
        assert_eq!(make_light_mask(0), DEFAULT_VFX_LIGHT_MASK);
        assert_eq!(make_light_mask(0x10), LIGHT_MASK_CHARA);
        assert_eq!(make_light_mask(0x20), LIGHT_MASK_STAGE_SSPL);
        assert_eq!(
            make_light_mask(0x30),
            LIGHT_MASK_CHARA | LIGHT_MASK_STAGE_SSPL
        );
        assert_eq!(make_light_mask(0x70), 0x7);
    }

    #[test]
    fn light_evaluates_ema_and_finishes_after_frame_count_plus_one() {
        let cam = test_camera();
        let mut rng = VfxRng(1);
        let tf = EffectTransform::new(
            test_spawn(0, 0),
            Some(0),
            Vec3::new(1.0, 2.0, 3.0),
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &cam,
            &mut rng,
        );
        let mut inst = LightInstance::new(10, (0, 0), tf, sample_light_ema(10));

        // Advance to frame 5: peak intensity = 2.0, att_end = 8.0.
        for _ in 0..5 {
            let step = inst.transform.update(1.0, None, &cam);
            inst.update(step);
        }
        let active = inst
            .active_light()
            .expect("light should be active at frame 5");
        assert_eq!(active.position, Vec3::new(1.0, 2.0, 3.0));
        assert!((active.diffuse - Vec4::new(0.2, 0.5, 1.0, 2.0)).length() < 1e-5);
        assert!((active.attenuation_start - 0.5).abs() < 1e-5);
        assert!((active.attenuation_end - 8.0).abs() < 1e-5);
        assert_eq!(active.enable_mask, DEFAULT_VFX_LIGHT_MASK);

        // A stronger light for fighters leaves the stage's alone.
        inst.chara_strength = 2.5;
        let active = inst.active_light().unwrap();
        assert_eq!(active.for_chara().diffuse, Vec4::new(0.2, 0.5, 1.0, 5.0));
        assert_eq!(DynamicPointLight::from(active).diffuse, active.diffuse);

        // Advance 6 more frames -> reaches frame 11 >= 10 + 1 -> finished.
        for _ in 0..6 {
            let step = inst.transform.update(1.0, None, &cam);
            inst.update(step);
        }
        assert!(inst.finished);
        assert!(inst.active_light().is_none());
    }

    #[test]
    fn looping_light_wraps_until_stopped() {
        let cam = test_camera();
        let mut rng = VfxRng(1);
        let tf = EffectTransform::new(
            test_spawn(flags24::LOOP | 0x30, 0),
            Some(0),
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &cam,
            &mut rng,
        );
        let mut inst = LightInstance::new(11, (0, 1), tf, sample_light_ema(10));

        for _ in 0..25 {
            let step = inst.transform.update(1.0, None, &cam);
            inst.update(step);
        }
        assert!(!inst.finished);
        assert!(inst.active_light().is_some());

        // Stopping clears LOOP so it finishes once past frame_count + 1.
        inst.transform.release_or_stop(2);
        for _ in 0..15 {
            let step = inst.transform.update(1.0, None, &cam);
            inst.update(step);
        }
        assert!(inst.finished);
    }

    #[test]
    fn delayed_light_waits_before_activating() {
        let cam = test_camera();
        let mut rng = VfxRng(1);
        let tf = EffectTransform::new(
            test_spawn(0, 3),
            None,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &cam,
            &mut rng,
        );
        let mut inst = LightInstance::new(12, (0, 0), tf, sample_light_ema(10));
        assert!(inst.active_light().is_none());

        for _ in 0..2 {
            let step = inst.transform.update(1.0, None, &cam);
            inst.update(step);
        }
        assert!(inst.active_light().is_none());

        // `Effect::Update` counts the delay down first, so the third update already runs.
        let step = inst.transform.update(1.0, None, &cam);
        inst.update(step);
        assert!(inst.active_light().is_some());
    }

    #[test]
    fn hidden_light_keeps_shining() {
        let cam = test_camera();
        let mut rng = VfxRng(1);
        let mut spawn = test_spawn(flags24::FADE_NEAR_FAR, 0);
        // The camera, 5 m away, is far outside this range.
        spawn.fade_near = 100.0;
        spawn.fade_far = 200.0;
        let tf = EffectTransform::new(
            spawn,
            None,
            Vec3::ZERO,
            Vec3::NEG_Z,
            Vec3::ZERO,
            0.0,
            None,
            &cam,
            &mut rng,
        );
        let mut inst = LightInstance::new(13, (0, 0), tf, sample_light_ema(10));
        let step = inst.transform.update(1.0, None, &cam);
        inst.update(step);
        assert!(!inst.transform.visible);
        assert!(inst.active_light().is_some());
    }
}

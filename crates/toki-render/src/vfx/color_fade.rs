//! `#ECF` color-fade runtime (`xgcore/Eva/IEmColorFadeEngine.cpp`).
//!
//! Priority-ordered color fade effects per owner fighter that drive
//! `g_vFadeMulti_PS`, `g_vFadeRim_PS`, and `g_vFadeAdd_PS` on character shaders, chosen for
//! each material.

use std::sync::Arc;

use glam::Vec4;
use toki_formats::ecf::{EcfFile, node_flags};
use toki_formats::eepk::{SpawnEntry, flags20};

use crate::game_shader::FadeColors;

struct ColorFadeNodeState {
    node_idx: usize,
    /// Current time in 60fps frames (negative while waiting for `start`).
    time: f32,
    duration: f32,
    rate: f32,
    looped: bool,
    started: bool,
    finished: bool,
    colors: [[f32; 4]; 3],
    parameter: f32,
}

impl ColorFadeNodeState {
    fn new(ecf: &EcfFile, node_idx: usize) -> Self {
        let n = &ecf.nodes[node_idx];
        let duration = n.end.max(1) as f32;
        let rate = if duration > 1.0 {
            1.0 / (duration - 1.0)
        } else {
            1.0
        };
        Self {
            node_idx,
            time: -(n.start as f32),
            duration,
            rate,
            looped: (n.flags & node_flags::LOOP) != 0,
            started: false,
            finished: false,
            colors: n.colors,
            parameter: n.parameter,
        }
    }

    fn update(&mut self, ecf: &EcfFile, delta_frames: f32) {
        self.time += delta_frames;
        if self.time >= 0.0 {
            if self.time >= self.duration {
                if self.looped {
                    self.time -= self.duration;
                } else {
                    self.finished = true;
                }
            }
            self.started = true;
        }
        if !self.started || self.finished {
            return;
        }
        // `ColorFadeNode::Update`: tracks run on a 0..100 frame scale.
        let track_time = self.rate * self.time * 100.0;
        let n = &ecf.nodes[self.node_idx];
        for track in &n.tracks {
            if let Some(val) = track.evaluate(track_time, false) {
                let p = track.parameter as usize;
                let c = track.component as usize;
                if p < 3 && c < 4 {
                    self.colors[p][c] = val;
                } else if p == 3 && c == 0 {
                    self.parameter = val;
                }
            }
        }
    }

    /// `ColorFadeNode::IsTarget`. The name in the file only has to contain the material's name.
    fn is_target(&self, ecf: &EcfFile, material: &str) -> bool {
        let data = &ecf.nodes[self.node_idx];
        self.started
            && ((data.flags & node_flags::ALL_MATERIALS) != 0
                || data
                    .material_name
                    .as_deref()
                    .unwrap_or("")
                    .contains(material))
    }

    fn fade_colors(&self) -> FadeColors {
        // `ColorFadeNode::Apply`: each color's `.w` scales its RGB, and
        // `fade_color[0].w = m_parameter.x`.
        let scale = |c: [f32; 4]| Vec4::new(c[0] * c[3], c[1] * c[3], c[2] * c[3], c[3]);
        let mut multi = scale(self.colors[0]);
        multi.w = self.parameter;
        FadeColors {
            multi,
            rim: scale(self.colors[1]),
            add: scale(self.colors[2]),
        }
    }
}

pub struct ColorFadeInstance {
    pub effect_id: u32,
    pub package_key: (i16, i32),
    flags20: u32,
    release_mode: u8,
    pub ecf: Arc<EcfFile>,
    nodes: Vec<ColorFadeNodeState>,
    delay_frames: f32,
}

impl ColorFadeInstance {
    pub fn new(
        effect_id: u32,
        package_key: (i16, i32),
        entry: &SpawnEntry,
        ecf: Arc<EcfFile>,
    ) -> Self {
        let nodes = (0..ecf.nodes.len())
            .map(|i| ColorFadeNodeState::new(&ecf, i))
            .collect();
        Self {
            effect_id,
            package_key,
            flags20: entry.flags20,
            release_mode: entry.release_mode,
            ecf,
            nodes,
            delay_frames: f32::from(entry.delay_frames),
        }
    }

    /// `time_scale` is the owner's, which only some entries go by.
    pub fn update(&mut self, delta_frames: f32, time_scale: f32) {
        let step = if (self.flags20 & flags20::OWNER_TIMESCALE) != 0 {
            delta_frames * time_scale
        } else {
            delta_frames
        };
        if self.delay_frames > 0.0 {
            self.delay_frames -= step;
            if self.delay_frames > 0.0 {
                return;
            }
        }
        for n in &mut self.nodes {
            n.update(&self.ecf, step);
        }
        self.nodes.retain(|n| !n.finished);
    }

    pub fn is_finished(&self) -> bool {
        self.nodes.is_empty()
    }

    fn fade_of(&self, material: &str) -> Option<FadeColors> {
        self.nodes
            .iter()
            .find(|n| n.is_target(&self.ecf, material))
            .map(ColorFadeNodeState::fade_colors)
    }
}

/// Priority-sorted active `#ECF` effects for one owner (`ColorFadeEngine`).
#[derive(Default)]
pub struct OwnerColorFades {
    effects: Vec<ColorFadeInstance>,
}

impl OwnerColorFades {
    pub fn push(&mut self, inst: ColorFadeInstance) {
        let prio = inst.ecf.priority;
        // Finish lower-or-equal priority nodes targeting overlapping materials.
        for existing in &mut self.effects {
            if existing.ecf.priority <= prio {
                for node in &mut existing.nodes {
                    let old_data = &existing.ecf.nodes[node.node_idx];
                    if (old_data.flags & node_flags::ALL_MATERIALS) != 0 {
                        node.finished = true;
                        continue;
                    }
                    let Some(old_name) = old_data.material_name.as_deref() else {
                        continue;
                    };
                    let replaced = inst.ecf.nodes.iter().any(|n| {
                        (n.flags & node_flags::ALL_MATERIALS) != 0
                            || n.material_name
                                .as_deref()
                                .is_some_and(|m| m.eq_ignore_ascii_case(old_name))
                    });
                    if replaced {
                        node.finished = true;
                    }
                }
                existing.nodes.retain(|n| !n.finished);
            }
        }
        let pos = self
            .effects
            .iter()
            .position(|e| prio >= e.ecf.priority)
            .unwrap_or(self.effects.len());
        self.effects.insert(pos, inst);
    }

    /// `Effect::vf04`. A fade whose owner is taken away ends at once (`ColorFade::Update`), and
    /// every mode but 0 takes it away.
    pub fn stop(&mut self, package_key: Option<(i16, i32)>, effect_id: Option<u32>, mode: i32) {
        self.effects.retain(|e| {
            let chosen = effect_id.is_none_or(|id| e.effect_id == id)
                && package_key.is_none_or(|k| e.package_key == k);
            let mode = u8::try_from(mode).unwrap_or(e.release_mode);
            !chosen || mode == 0
        });
    }

    pub fn clear(&mut self) {
        self.effects.clear();
    }

    pub fn update(&mut self, delta_frames: f32, time_scale: f32) {
        for e in &mut self.effects {
            e.update(delta_frames, time_scale);
        }
        self.effects.retain(|e| !e.is_finished());
    }

    /// `ColorFadeEngine::FindNode`: the fade of a material, from the effect with the highest
    /// priority that has one for it.
    pub fn evaluate(&self, material: &str) -> FadeColors {
        self.effects
            .iter()
            .find_map(|e| e.fade_of(material))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::ecf::{EcfFile, EcfNode};

    fn make_ecf(priority: u32, end: i16, color: [f32; 4]) -> Arc<EcfFile> {
        Arc::new(EcfFile {
            priority,
            nodes: vec![EcfNode {
                colors: [color, [0.0; 4], [0.0; 4]],
                parameter: 0.75,
                flags: node_flags::ALL_MATERIALS,
                start: 0,
                end,
                material_name: None,
                tracks: Vec::new(),
            }],
        })
    }

    fn fade(id: u32, ecf: Arc<EcfFile>) -> ColorFadeInstance {
        ColorFadeInstance::new(id, (0, 0), &SpawnEntry::default(), ecf)
    }

    #[test]
    fn higher_priority_color_fade_wins_and_expires() {
        let mut fades = OwnerColorFades::default();
        fades.push(fade(1, make_ecf(1, 5, [1.0, 0.0, 0.0, 1.0])));
        fades.push(fade(2, make_ecf(5, 3, [0.0, 1.0, 0.0, 0.5])));
        fades.update(1.0, 1.0);
        let active = fades.evaluate("Skin");
        assert!((active.multi.y - 0.5).abs() < 1e-5);
        assert!((active.multi.w - 0.75).abs() < 1e-5);
        // After 3 total frames the higher-priority fade finishes (the lower-priority
        // ALL_MATERIALS node was already preempted on push).
        fades.update(2.0, 1.0);
        assert_eq!(fades.evaluate("Skin").multi, FadeColors::default().multi);
    }

    /// The pulse of a form's aura shows once the flash of the action that began it is over.
    #[test]
    fn a_lower_fade_that_starts_later_waits_for_the_higher_one() {
        let mut fades = OwnerColorFades::default();
        fades.push(fade(1, make_ecf(100, 3, [0.0, 1.0, 0.0, 0.5])));
        fades.push(fade(2, make_ecf(80, 30, [1.0, 0.0, 0.0, 1.0])));
        fades.update(1.0, 1.0);
        assert_eq!(fades.evaluate("Skin").multi.x, 0.0);
        fades.update(2.0, 1.0);
        assert_eq!(fades.evaluate("Skin").multi.x, 1.0);
    }

    #[test]
    fn each_material_gets_its_own_fade() {
        let named = |priority, name: &str, color| {
            let mut ecf = (*make_ecf(priority, 10, color)).clone();
            ecf.nodes[0].flags = 0;
            ecf.nodes[0].material_name = Some(name.into());
            Arc::new(ecf)
        };
        let mut fades = OwnerColorFades::default();
        fades.push(fade(1, make_ecf(1, 10, [1.0, 0.0, 0.0, 1.0])));
        // Of a lower priority than the fade of everything, which therefore stays.
        fades.push(fade(2, named(0, "Hair", [0.0, 1.0, 0.0, 1.0])));
        fades.update(1.0, 1.0);
        assert_eq!(fades.evaluate("Hair").multi.x, 1.0);
        fades.clear();
        fades.push(fade(2, named(3, "Hair", [0.0, 1.0, 0.0, 1.0])));
        fades.update(1.0, 1.0);
        assert_eq!(fades.evaluate("Hair").multi.y, 1.0);
        assert_eq!(fades.evaluate("Skin").multi, FadeColors::default().multi);
    }

    #[test]
    fn stops_only_what_was_asked_for() {
        let mut fades = OwnerColorFades::default();
        fades.push(fade(1, make_ecf(1, 10, [1.0; 4])));
        fades.update(1.0, 1.0);
        fades.stop(Some((0, 1)), Some(1), 1);
        fades.stop(Some((0, 0)), Some(1), -1); // the entry says 0: plays on
        assert_eq!(fades.evaluate("Skin").multi.x, 1.0);
        fades.stop(Some((0, 0)), Some(1), 1);
        assert_eq!(fades.evaluate("Skin").multi, FadeColors::default().multi);
    }
}

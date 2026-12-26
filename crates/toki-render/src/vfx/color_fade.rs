//! `#ECF` color-fade runtime (`xgcore/Eva/IEmColorFadeEngine.cpp`).
//!
//! Priority-ordered color fade effects per owner fighter that drive
//! `g_vFadeMulti_PS`, `g_vFadeRim_PS`, and `g_vFadeAdd_PS` on character shaders.

use std::sync::Arc;

use glam::Vec4;
use toki_formats::ecf::{EcfFile, node_flags};

use crate::game_shader::FadeColors;

struct ColorFadeNodeState {
    node_idx: usize,
    /// Current time in 60fps frames (negative while waiting for `start`).
    time: f32,
    duration: f32,
    rate: f32,
    looped: bool,
    stopped: bool,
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
            stopped: false,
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
                if self.looped && !self.stopped {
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
            if let Some(val) = track.evaluate(track_time, self.stopped) {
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
    pub ecf: Arc<EcfFile>,
    nodes: Vec<ColorFadeNodeState>,
    delay_frames: f32,
}

impl ColorFadeInstance {
    pub fn new(effect_id: u32, ecf: Arc<EcfFile>, delay_frames: f32) -> Self {
        let nodes = (0..ecf.nodes.len())
            .map(|i| ColorFadeNodeState::new(&ecf, i))
            .collect();
        Self {
            effect_id,
            ecf,
            nodes,
            delay_frames,
        }
    }

    pub fn stop(&mut self) {
        for n in &mut self.nodes {
            n.stopped = true;
            n.looped = false;
        }
    }

    pub fn update(&mut self, delta_frames: f32) {
        if self.delay_frames > 0.0 {
            self.delay_frames -= delta_frames;
            return;
        }
        for n in &mut self.nodes {
            n.update(&self.ecf, delta_frames);
        }
        self.nodes.retain(|n| !n.finished);
    }

    pub fn is_finished(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn active_fade(&self) -> Option<FadeColors> {
        if self.delay_frames > 0.0 {
            return None;
        }
        self.nodes
            .iter()
            .find(|n| n.started && !n.finished)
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

    pub fn stop(&mut self, effect_id: Option<u32>) {
        for e in &mut self.effects {
            if effect_id.is_none_or(|id| e.effect_id == id) {
                e.stop();
            }
        }
    }

    pub fn clear(&mut self) {
        self.effects.clear();
    }

    pub fn update(&mut self, delta_frames: f32) {
        for e in &mut self.effects {
            e.update(delta_frames);
        }
        self.effects.retain(|e| !e.is_finished());
    }

    pub fn evaluate(&self) -> FadeColors {
        for e in &self.effects {
            if let Some(f) = e.active_fade() {
                return f;
            }
        }
        FadeColors::default()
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

    #[test]
    fn higher_priority_color_fade_wins_and_expires() {
        let mut fades = OwnerColorFades::default();
        fades.push(ColorFadeInstance::new(
            1,
            make_ecf(1, 5, [1.0, 0.0, 0.0, 1.0]),
            0.0,
        ));
        fades.push(ColorFadeInstance::new(
            2,
            make_ecf(5, 3, [0.0, 1.0, 0.0, 0.5]),
            0.0,
        ));
        fades.update(1.0);
        let active = fades.evaluate();
        assert!((active.multi.y - 0.5).abs() < 1e-5);
        assert!((active.multi.w - 0.75).abs() < 1e-5);
        // After 3 total frames the higher-priority fade finishes (the lower-priority
        // ALL_MATERIALS node was already preempted on push).
        fades.update(2.0);
        assert_eq!(fades.evaluate().multi, FadeColors::default().multi);
    }
}

//! The screen effects of moves (`XG::Game::Pe`), such as the darkening while an awoken skill
//! begins. Of their tracks two are drawn: the fills, one color over the stage and the fighters
//! below the effects (the task "BG Fill" in `GameRenderPassTasks.cpp` of `dbxv2_slop_decomp`), and
//! the outlines of fighters (see `chara_edge.rs`).

use std::collections::HashMap;

use toki_formats::bpe::{BpeFile, EdgeKey, EdgeTrack, FillKey, FillTrack, ScreenEffect};
use wgpu::util::DeviceExt;

use crate::DEPTH_FORMAT;
use crate::post::SCENE_FORMAT;

/// What covers the picture (`BgFillParam`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub blend: u32,
    pub color: [f32; 4],
}

/// The glowing outline of a fighter (`EffectEdgeParam`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge {
    pub color: [f32; 3],
    range: [f32; 2],
    strength: [f32; 2],
}

impl Edge {
    /// How strong it is on a fighter `distance` metres away (`NORMAL_FADE_WATERDEPTH_MRT`).
    pub fn strength(&self, distance: f32) -> f32 {
        let [near, far] = self.range;
        let rate = ((distance - near) / (far - near + 1e-5)).clamp(0.0, 1.0);
        let rate = rate * rate * (3.0 - 2.0 * rate);
        self.strength[0] + (self.strength[1] - self.strength[0]) * rate
    }
}

/// One effect that plays (`Pe::Actor`).
struct Actor {
    effect: usize,
    owner: u32,
    time: f32,
    is_new: bool,
    is_loop: bool,
    is_stopping: bool,
    /// It belongs to the fighter's aura, not to a move.
    is_aura: bool,
}

impl Actor {
    /// `Pe::Player::UpdateEdge`.
    fn edge(&self, track: &EdgeTrack) -> Option<Edge> {
        let frame = self.time as u16;
        if frame < track.start || frame >= track.end {
            return None;
        }
        let reached = track.keys.iter().take_while(|k| k.frame <= frame).count();
        let first = track.keys.get(reached.saturating_sub(1))?;
        let second = track.keys.get(reached).unwrap_or(first);
        Some(mix_edges(first, second, frame))
    }

    /// `Pe::Player::UpdateFill`.
    fn fill(&mut self, track: &FillTrack) -> Option<Fill> {
        let frame = self.time as u16;
        let keys = &track.keys;
        if frame < track.start || frame >= track.end || keys.len() < 3 {
            return None;
        }
        // The last key is for the end: a loop stays in front of it until it is stopped.
        let hold = keys.len() - 2;
        let before_end = frame < keys[hold].frame;
        if (self.is_loop && !before_end) || (self.is_stopping && before_end) {
            self.time = f32::from(keys[hold].frame);
        }
        let frame = self.time as u16;
        let (first, second) = if self.is_stopping {
            (hold, hold + 1)
        } else {
            let last = if self.is_loop { hold } else { hold + 1 };
            let reached = keys.iter().take_while(|k| k.frame <= frame).count();
            let first = reached.saturating_sub(1).min(last);
            (first, (first + 1).min(last))
        };
        Some(mix(&keys[first], &keys[second], frame))
    }
}

/// How far `frame` is from one key to the next.
fn rate_between(from: u16, to: u16, frame: u16) -> f32 {
    if from < to {
        (f32::from(frame) - f32::from(from)).max(0.0) / f32::from(to - from)
    } else {
        0.0
    }
}

fn mix_edges(a: &EdgeKey, b: &EdgeKey, frame: u16) -> Edge {
    let rate = rate_between(a.frame, b.frame, frame);
    let mix = |a: f32, b: f32| a + (b - a) * rate;
    Edge {
        color: std::array::from_fn(|i| mix(a.color[i], b.color[i]).clamp(0.0, 1.0)),
        range: std::array::from_fn(|i| mix(a.range[i], b.range[i])),
        strength: std::array::from_fn(|i| mix(a.strength[i], b.strength[i])),
    }
}

fn mix(a: &FillKey, b: &FillKey, frame: u16) -> Fill {
    let rate = rate_between(a.frame, b.frame, frame);
    Fill {
        blend: a.blend,
        color: std::array::from_fn(|i| {
            (a.color[i] * (1.0 - rate) + b.color[i] * rate).clamp(0.0, 1.0)
        }),
    }
}

/// The effects that play now (`Pe::Runtime`).
#[derive(Default)]
pub struct ScreenEffects {
    file: Option<BpeFile>,
    actors: Vec<Actor>,
    fill: Option<Fill>,
    /// By fighter.
    edges: HashMap<u32, Edge>,
}

impl ScreenEffects {
    pub fn set_file(&mut self, file: BpeFile) {
        self.reset();
        self.file = Some(file);
    }

    pub fn reset(&mut self) {
        self.actors.clear();
        self.fill = None;
        self.edges.clear();
    }

    fn effect(&self, id: usize) -> Option<&ScreenEffect> {
        self.file.as_ref()?.effect(id)
    }

    pub fn play(&mut self, id: usize, owner: u32) {
        self.start(id, owner, false);
    }

    /// Plays the effect of an aura until [`Self::stop_aura`].
    ///
    /// In the game an aura ends all screen effects of the fighter. In the second stage of "The
    /// Power to Overcome" the screen stays dark for longer, though, so here it only ends its own.
    pub fn play_aura(&mut self, id: usize, owner: u32) {
        self.stop_aura(owner);
        self.start(id, owner, true);
    }

    pub fn stop_aura(&mut self, owner: u32) {
        self.stop_where(|a| a.owner == owner && a.is_aura);
    }

    fn start(&mut self, id: usize, owner: u32, is_aura: bool) {
        let Some(is_loop) = (self.effect(id))
            .filter(|e| e.fill.is_some() || e.edge.is_some())
            .map(|e| e.is_loop)
        else {
            return;
        };
        self.actors.push(Actor {
            effect: id,
            owner,
            time: 0.0,
            is_new: true,
            is_loop,
            is_stopping: false,
            is_aura,
        });
    }

    /// Loops of this fighter run on to their end (`Pe::Actor::Stop`).
    pub fn stop(&mut self, owner: u32) {
        self.stop_where(|a| a.owner == owner && !a.is_aura);
    }

    fn stop_where(&mut self, wanted: impl Fn(&Actor) -> bool) {
        for actor in self.actors.iter_mut().filter(|a| wanted(a)) {
            actor.is_loop = false;
            actor.is_stopping = true;
        }
    }

    /// `speeds` has how fast the owners move now.
    pub fn update(&mut self, step: f32, speeds: &HashMap<u32, f32>) {
        let Some(file) = &self.file else { return };
        let effect = |actor: &Actor| file.effect(actor.effect);
        let mut has_ended = false;
        let edges = &mut self.edges;
        self.actors.retain_mut(|actor| {
            if !std::mem::take(&mut actor.is_new) {
                actor.time += step * speeds.get(&actor.owner).copied().unwrap_or(1.0);
            }
            let length = effect(actor).map_or(0.0, |e| f32::from(e.length));
            if actor.time > length && actor.is_loop {
                actor.time = 0.0;
            }
            let plays = actor.time <= length;
            if !plays {
                // `Pe::Player::Reset`
                edges.remove(&actor.owner);
                has_ended = true;
            }
            plays
        });
        if has_ended {
            self.fill = None;
        }
        // The one that started last wins. What was set stays when a track is over, so a loop has
        // no gap in the frame before it starts again.
        for actor in &mut self.actors {
            let Some(effect) = file.effect(actor.effect) else {
                continue;
            };
            if let Some(fill) = effect.fill.as_ref().and_then(|t| actor.fill(t)) {
                self.fill = Some(fill);
            }
            if let Some(edge) = effect.edge.as_ref().and_then(|t| actor.edge(t)) {
                self.edges.insert(actor.owner, edge);
            }
        }
    }

    pub fn fill(&self) -> Option<Fill> {
        self.fill
    }

    /// The outline of this fighter.
    pub fn edge(&self, owner: u32) -> Option<Edge> {
        self.edges.get(&owner).copied()
    }
}

/// How the color of a fill meets the picture (`Scene::applyBgFillParam`). Its modes 5 to 9
/// invert the picture with another shader and are not drawn.
fn blend_state(mode: u32) -> Option<wgpu::BlendState> {
    use wgpu::{BlendFactor as Factor, BlendOperation as Operation};
    let (src_factor, dst_factor, operation) = match mode {
        0 => (Factor::One, Factor::Zero, Operation::Add),
        1 => (Factor::SrcAlpha, Factor::OneMinusSrcAlpha, Operation::Add),
        2 => (Factor::SrcAlpha, Factor::One, Operation::Add),
        3 => (Factor::SrcAlpha, Factor::One, Operation::ReverseSubtract),
        4 => (Factor::Dst, Factor::Zero, Operation::Add),
        _ => return None,
    };
    Some(wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor,
            dst_factor,
            operation,
        },
        alpha: wgpu::BlendComponent::REPLACE,
    })
}

pub struct ScreenFillPass {
    /// By blend mode.
    pipelines: Vec<wgpu::RenderPipeline>,
}

impl ScreenFillPass {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/screen_fill.wgsl"));
        let pipeline = |blend| {
            let target = |blend, write_mask| {
                Some(wgpu::ColorTargetState {
                    format: SCENE_FORMAT,
                    blend,
                    write_mask,
                })
            };
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("screen-fill"),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[
                        target(Some(blend), wgpu::ColorWrites::COLOR),
                        target(None, wgpu::ColorWrites::empty()),
                    ],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        Self {
            pipelines: (0..).map_while(blend_state).map(pipeline).collect(),
        }
    }

    /// Draws into the main pass.
    pub fn draw(&self, device: &wgpu::Device, pass: &mut wgpu::RenderPass<'_>, fill: Fill) {
        let Some(pipeline) = self.pipelines.get(fill.blend as usize) else {
            return;
        };
        let color = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("screen-fill-color"),
            contents: bytemuck::bytes_of(&fill.color),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("screen-fill"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: color.as_entire_binding(),
            }],
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The darkening of awoken skills (effect 70), or a loop of the same shape.
    fn track() -> FillTrack {
        let key = |frame, alpha| FillKey {
            frame,
            blend: 3,
            color: [1.0, 1.0, 1.0, alpha],
        };
        FillTrack {
            start: 0,
            end: 100,
            keys: vec![key(0, 0.0), key(10, 0.4), key(60, 0.4), key(100, 0.0)],
        }
    }

    fn actor(time: f32, is_loop: bool, is_stopping: bool) -> Actor {
        Actor {
            effect: 0,
            owner: 1,
            time,
            is_new: false,
            is_loop,
            is_stopping,
            is_aura: false,
        }
    }

    fn alpha(actor: &mut Actor) -> f32 {
        actor.fill(&track()).unwrap().color[3]
    }

    #[test]
    fn a_fill_comes_stays_and_goes() {
        for (time, wanted) in [
            (0.0, 0.0),
            (5.0, 0.2),
            (10.0, 0.4),
            (40.0, 0.4),
            (80.0, 0.2),
        ] {
            let shown = alpha(&mut actor(time, false, false));
            assert!((shown - wanted).abs() < 1e-5, "{time}: {shown}");
        }
        assert_eq!(actor(100.0, false, false).fill(&track()), None);
    }

    #[test]
    fn a_loop_waits_in_front_of_its_last_key_until_it_is_stopped() {
        let mut looped = actor(75.0, true, false);
        assert_eq!(alpha(&mut looped), 0.4);
        assert_eq!(looped.time, 60.0);
        let mut stopped = actor(20.0, false, true);
        assert_eq!(alpha(&mut stopped), 0.4);
        assert_eq!(stopped.time, 60.0);
        stopped.time = 80.0;
        assert!((alpha(&mut stopped) - 0.2).abs() < 1e-5);
    }

    #[test]
    fn an_outline_pulses_and_fades_with_the_distance() {
        let key = |frame, green, strength| EdgeKey {
            frame,
            range: [10.0, 20.0],
            strength: [strength, 0.0],
            color: [0.0, green, 0.0, 1.0],
        };
        let track = EdgeTrack {
            start: 0,
            end: 30,
            keys: vec![key(0, 0.2, 0.4), key(15, 0.4, 0.8), key(30, 0.2, 0.4)],
        };
        let edge = actor(7.5, true, false).edge(&track).unwrap();
        // Whole frames, as in the game.
        assert!((edge.color[1] - (0.2 + 0.2 * 7.0 / 15.0)).abs() < 1e-5);
        let edge = actor(15.0, true, false).edge(&track).unwrap();
        assert_eq!(edge.strength(5.0), 0.8);
        assert!((edge.strength(15.0) - 0.4).abs() < 1e-3);
        assert!(edge.strength(30.0) < 1e-5);
        assert_eq!(actor(30.0, true, false).edge(&track), None);
    }

    /// A file whose effect 0 is a loop of 30 frames with an outline.
    fn looping_outline() -> BpeFile {
        let mut d = b"#BPE".to_vec();
        d.resize(0x5C + 0x24, 0);
        let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
        put(0x12, &1u16.to_le_bytes());
        put(0x14, &0x18u32.to_le_bytes());
        put(0x18, &0x1Cu32.to_le_bytes());
        // The effect: a loop, its length, one track right behind.
        put(0x1C, &1u32.to_le_bytes());
        put(0x20, &30i16.to_le_bytes());
        put(0x26, &1u16.to_le_bytes());
        put(0x28, &0x10u32.to_le_bytes());
        // The track: its type, end, count of keys and their place.
        put(0x2C, &9u16.to_le_bytes());
        put(0x32, &30u16.to_le_bytes());
        put(0x56, &1u16.to_le_bytes());
        put(0x58, &0x30u32.to_le_bytes());
        BpeFile::parse(&d).unwrap()
    }

    #[test]
    fn a_looping_outline_has_no_gap() {
        let mut effects = ScreenEffects::default();
        effects.set_file(looping_outline());
        effects.play_aura(0, 7);
        let speeds = HashMap::new();
        for frame in 0..100 {
            effects.update(1.0, &speeds);
            assert!(effects.edge(7).is_some(), "frame {frame}");
        }
        effects.stop_aura(7);
        for _ in 0..31 {
            effects.update(1.0, &speeds);
        }
        assert_eq!(effects.edge(7), None);
    }
}

//! The screen effects of moves (`XG::Game::Pe`), such as the darkening while an awoken skill
//! begins. Of their tracks these are drawn: the fills, one color over the stage behind fighters and
//! effects (the task "BG Fill" in `GameRenderPassTasks.cpp` of `dbxv2_slop_decomp`), the color
//! filters, fades and flashes of the whole picture (see `post.rs`), its blurs (see
//! `radial_blur.rs`), the rings and waves that bend it (see `distortion.rs`), its heat haze (see
//! `heat_haze.rs`), and the outlines of fighters (see `chara_edge.rs`).

use std::collections::HashMap;
use std::f32::consts::TAU;

use glam::Vec3;
use toki_formats::bpe::{
    BlurTrack, BpeFile, EdgeKey, EdgeTrack, ExposureKey, FadeKey, FillKey, FillTrack, FilterKey,
    HazeTrack, ScreenEffect, ShapeKind, ShapeTrack, Track,
};
use toki_formats::spm::SpmColorCorrection;
use wgpu::util::DeviceExt;

use crate::DEPTH_FORMAT;
use crate::post::SCENE_FORMAT;
use crate::sspl::CHARA_STENCIL_BIT;
use crate::vfx::effect::VfxOwnerState;

/// What covers the picture (`BgFillParam`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub blend: u32,
    pub color: [f32; 4],
}

/// The picture is blurred away from a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blur {
    /// In the world.
    pub center: Vec3,
    /// In radians, see [`crate::radial_blur`].
    pub angle: f32,
}

/// How much light the picture has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Exposure {
    /// Times the light of the picture, 1 leaves it alone.
    pub scale: f32,
    /// How much light is white.
    pub white: f32,
}

/// A ring or wave that bends the picture, see [`crate::distortion`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub kind: ShapeKind,
    /// How it meets the picture ([`ShapeTrack::blend`]).
    pub blend: u8,
    /// In the world, and how far it is moved from there towards the camera.
    pub center: Vec3,
    pub depth: f32,
    /// In frames.
    pub time: f32,
    pub radius: f32,
    pub color: [f32; 4],
    pub params: [f32; 5],
}

/// A square of heat haze, see [`crate::heat_haze`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Haze {
    /// In the world, and how far it is moved from there towards the camera.
    pub center: Vec3,
    pub depth: f32,
    pub radius: f32,
    /// See [`toki_formats::bpe::HazeKey`].
    pub corners: [f32; 4],
    pub noise_scale: [f32; 2],
    pub noise_offset: [f32; 2],
}

/// One patch of heat haze on its way (`Emitter::Particle`).
struct HazePatch {
    /// Where it started, from the place of the effect.
    start: Vec3,
    /// Upwards, in metres per second.
    speed: f32,
    /// In frames.
    age: f32,
}

/// Numbers from 0 to 1 in no visible order.
#[derive(Default)]
struct Random(u32);

impl Random {
    fn share(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 16)).wrapping_mul(0x85EB_CA6B);
        bits = (bits ^ (bits >> 13)).wrapping_mul(0xC2B2_AE35);
        ((bits ^ (bits >> 16)) >> 8) as f32 / (1 << 24) as f32
    }
}

/// Where on its fighter an effect plays (`Pe::ActorParam`).
#[derive(Debug, Clone, Copy, Default)]
pub struct Anchor {
    /// The fighter's own place without one.
    pub bone: Option<&'static str>,
    /// Along the axes of the world.
    pub offset: Vec3,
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
    anchor: Anchor,
    place: Vec3,
    time: f32,
    is_new: bool,
    is_loop: bool,
    is_stopping: bool,
    /// It belongs to the fighter's aura, not to a move.
    is_aura: bool,
    /// How long its ring or wave has been there.
    shape_time: Option<f32>,
    haze: Vec<HazePatch>,
    /// How many frames of the effect have sent out their patches of haze.
    haze_frames: u16,
}

impl Actor {
    /// `Pe::Player::UpdateEmitter` and `Emitter::Update`. The game sends out patches whenever it
    /// updates; here it is once for every frame of the effect, whatever the frame rate.
    fn update_haze(&mut self, haze: &HazeTrack, step: f32, random: &mut Random) {
        self.haze.retain_mut(|patch| {
            patch.age += step;
            patch.age <= f32::from(haze.life)
        });
        let frames = self.time as u16 + 1;
        if frames < self.haze_frames {
            // The loop began again.
            self.haze_frames = 0;
        }
        let track = &haze.track;
        let first = self.haze_frames.max(track.start);
        for _ in first..frames.min(track.end) {
            for _ in 0..haze.rate {
                let height = haze.height + haze.height_range * random.share();
                let speed = haze.speed + haze.speed_range * random.share();
                let (sin, cos) = (random.share() * TAU).sin_cos();
                self.haze.push(HazePatch {
                    start: Vec3::new(cos * haze.radius, height, sin * haze.radius),
                    speed,
                    age: 0.0,
                });
            }
        }
        self.haze_frames = frames;
    }

    /// `Emitter::Draw` and `Emitter::Interpolate`.
    fn haze<'a>(&'a self, haze: &'a HazeTrack) -> impl Iterator<Item = Haze> + 'a {
        self.haze.iter().filter_map(|patch| {
            let (a, b, rate) = keys_around(&haze.track.keys, patch.age as u16, |k| k.frame)?;
            let [radius] = mix_all([a.radius], [b.radius], rate);
            Some(Haze {
                center: self.place + patch.start + Vec3::Y * (patch.speed * patch.age / 60.0),
                depth: haze.depth,
                radius,
                corners: mix_all(a.corners, b.corners, rate),
                noise_scale: mix_all(a.noise_scale, b.noise_scale, rate),
                noise_offset: mix_all(a.noise_offset, b.noise_offset, rate),
            })
        })
    }

    /// `Pe::Player::UpdateShape` and `Shape::Update`. A shape that is over begins again while
    /// its track is on.
    fn update_shape(&mut self, shape: &ShapeTrack, step: f32) {
        let frame = self.time as u16;
        let is_on = frame >= shape.track.start && frame < shape.track.end;
        let time = self.shape_time.or(is_on.then_some(0.0)).map(|t| t + step);
        self.shape_time = time.filter(|&t| t <= f32::from(shape.life));
    }

    fn shape(&self, shape: &ShapeTrack) -> Option<Shape> {
        let time = self.shape_time?;
        let (a, b, rate) = keys_around(&shape.track.keys, time as u16, |k| k.frame)?;
        let [radius] = mix_all([a.radius], [b.radius], rate);
        Some(Shape {
            kind: shape.kind,
            blend: shape.blend,
            center: self.place,
            depth: shape.depth,
            time,
            radius,
            color: mix_all(a.color, b.color, rate).map(|c| c.clamp(0.0, 1.0)),
            params: mix_all(a.params, b.params, rate),
        })
    }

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

/// The keys around a frame and how far it is from the first to the second, if the track is on.
fn keys_at<Key>(
    track: &Track<Key>,
    time: f32,
    frame_of: impl Fn(&Key) -> u16,
) -> Option<(&Key, &Key, f32)> {
    let frame = time as u16;
    if frame < track.start || frame >= track.end {
        return None;
    }
    keys_around(&track.keys, frame, frame_of)
}

fn keys_around<Key>(
    keys: &[Key],
    frame: u16,
    frame_of: impl Fn(&Key) -> u16,
) -> Option<(&Key, &Key, f32)> {
    let reached = keys.iter().take_while(|k| frame_of(k) <= frame);
    let index = reached.count().saturating_sub(1);
    let first = keys.get(index)?;
    let second = keys.get(index + 1).unwrap_or(first);
    let rate = rate_between(frame_of(first), frame_of(second), frame);
    Some((first, second, rate))
}

fn mix_all<const N: usize>(a: [f32; N], b: [f32; N], rate: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] * (1.0 - rate) + b[i] * rate)
}

/// `Pe::Player::UpdateColorFilter`.
fn filter_picture(track: &Track<FilterKey>, time: f32, colors: &mut SpmColorCorrection) {
    let Some((a, b, rate)) = keys_at(track, time, |k| k.frame) else {
        return;
    };
    [colors.saturation] = mix_all([a.saturation], [b.saturation], rate);
    colors.scale = mix_all(a.scale, b.scale, rate);
    colors.contrast = mix_all(a.contrast, b.contrast, rate);
    colors.offset = mix_all(a.offset, b.offset, rate);
}

/// `Pe::Player::UpdateColorFilter40`.
fn fade_picture(track: &Track<FadeKey>, time: f32, colors: &mut SpmColorCorrection) {
    if let Some((a, b, rate)) = keys_at(track, time, |k| k.frame) {
        colors.tint = mix_all(a.color, b.color, rate);
    }
}

/// `Pe::Player::UpdateState64`.
fn expose_picture(track: &Track<ExposureKey>, time: f32) -> Option<Exposure> {
    let (a, b, rate) = keys_at(track, time, |k| k.frame)?;
    let [scale, white] = mix_all([a.exposure, a.white], [b.exposure, b.white], rate);
    Some(Exposure { scale, white })
}

/// `Pe::Player::UpdateState60`.
fn blur_picture(blur: &BlurTrack, place: Vec3, time: f32) -> Option<Blur> {
    let (a, b, rate) = keys_at(&blur.track, time, |k| k.frame)?;
    let [angle] = mix_all([a.angle], [b.angle], rate);
    Some(Blur {
        center: place + Vec3::from(blur.offset),
        angle,
    })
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
    filter: SpmColorCorrection,
    blur: Option<Blur>,
    exposure: Option<Exposure>,
    /// By fighter.
    edges: HashMap<u32, Edge>,
    random: Random,
}

impl ScreenEffects {
    pub fn set_file(&mut self, file: BpeFile) {
        self.reset();
        self.file = Some(file);
    }

    pub fn reset(&mut self) {
        self.actors.clear();
        self.fill = None;
        self.filter = SpmColorCorrection::default();
        self.blur = None;
        self.exposure = None;
        self.edges.clear();
    }

    fn effect(&self, id: usize) -> Option<&ScreenEffect> {
        self.file.as_ref()?.effect(id)
    }

    pub fn play(&mut self, id: usize, owner: u32, anchor: Anchor) {
        self.start(id, owner, anchor, false);
    }

    /// Plays the effect of an aura until [`Self::stop_aura`].
    ///
    /// In the game an aura ends all screen effects of the fighter. In the second stage of "The
    /// Power to Overcome" the screen stays dark for longer, though, so here it only ends its own.
    pub fn play_aura(&mut self, id: usize, owner: u32) {
        self.stop_aura(owner);
        self.start(id, owner, Anchor::default(), true);
    }

    pub fn stop_aura(&mut self, owner: u32) {
        self.stop_where(|a| a.owner == owner && a.is_aura);
    }

    fn start(&mut self, id: usize, owner: u32, anchor: Anchor, is_aura: bool) {
        let is_drawn = |e: &&ScreenEffect| {
            e.blur.is_some()
                || e.fill.is_some()
                || e.filter.is_some()
                || e.fade.is_some()
                || e.edge.is_some()
                || e.exposure.is_some()
                || e.shape.is_some()
                || e.haze.is_some()
        };
        let Some(is_loop) = (self.effect(id)).filter(is_drawn).map(|e| e.is_loop) else {
            return;
        };
        log::debug!("Screen effect {id} of fighter {owner}");
        self.actors.push(Actor {
            effect: id,
            owner,
            anchor,
            place: anchor.offset,
            time: 0.0,
            is_new: true,
            is_loop,
            is_stopping: false,
            is_aura,
            // At once, even if the track is not on yet (`Pe::Player::Start`).
            shape_time: Some(0.0),
            haze: Vec::new(),
            haze_frames: 0,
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

    pub(crate) fn update(&mut self, step: f32, owners: &HashMap<u32, VfxOwnerState>) {
        let Some(file) = &self.file else { return };
        let effect = |actor: &Actor| file.effect(actor.effect);
        let mut has_ended = false;
        let edges = &mut self.edges;
        let random = &mut self.random;
        self.actors.retain_mut(|actor| {
            let owner = owners.get(&actor.owner);
            let is_new = std::mem::take(&mut actor.is_new);
            let step = step * owner.map_or(1.0, |o| o.time_scale);
            if !is_new {
                actor.time += step;
            }
            if let Some(owner) = owner
                && (is_new || effect(actor).is_some_and(|e| e.follows))
            {
                actor.place = owner.bone_position(actor.anchor.bone) + actor.anchor.offset;
            }
            let length = effect(actor).map_or(0.0, |e| f32::from(e.length));
            if actor.time > length && actor.is_loop {
                actor.time = 0.0;
            }
            if let Some(shape) = effect(actor).and_then(|e| e.shape.as_ref()) {
                actor.update_shape(shape, step);
            }
            if let Some(haze) = effect(actor).and_then(|e| e.haze.as_ref()) {
                actor.update_haze(haze, step, random);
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
        // no gap in the frame before it starts again. Only the colors, light and blur of the
        // picture go back in every frame (`Pe::Runtime::RestoreStates`).
        self.filter = SpmColorCorrection::default();
        self.blur = None;
        self.exposure = None;
        for actor in &mut self.actors {
            let Some(effect) = file.effect(actor.effect) else {
                continue;
            };
            if let Some(fill) = effect.fill.as_ref().and_then(|t| actor.fill(t)) {
                self.fill = Some(fill);
            }
            if let Some(track) = &effect.blur {
                self.blur = blur_picture(track, actor.place, actor.time).or(self.blur);
            }
            if let Some(track) = &effect.exposure {
                self.exposure = expose_picture(track, actor.time).or(self.exposure);
            }
            if let Some(track) = &effect.filter {
                filter_picture(track, actor.time, &mut self.filter);
            }
            if let Some(track) = &effect.fade {
                fade_picture(track, actor.time, &mut self.filter);
            }
            if let Some(edge) = effect.edge.as_ref().and_then(|t| actor.edge(t)) {
                self.edges.insert(actor.owner, edge);
            }
        }
    }

    pub fn fill(&self) -> Option<Fill> {
        self.fill
    }

    /// What happens to the colors of the whole picture, after the stage's own correction.
    pub fn filter(&self) -> &SpmColorCorrection {
        &self.filter
    }

    pub fn blur(&self) -> Option<Blur> {
        self.blur
    }

    pub fn exposure(&self) -> Option<Exposure> {
        self.exposure
    }

    /// The rings and waves over the finished picture.
    pub fn shapes(&self) -> impl Iterator<Item = Shape> {
        self.actors.iter().filter_map(|actor| {
            let track = self.effect(actor.effect)?.shape.as_ref()?;
            actor.shape(track)
        })
    }

    /// The patches of heat haze in the scene.
    pub fn haze(&self) -> impl Iterator<Item = Haze> {
        self.actors.iter().flat_map(|actor| {
            let track = self.effect(actor.effect).and_then(|e| e.haze.as_ref());
            track.into_iter().flat_map(|track| actor.haze(track))
        })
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
        // Everywhere but on fighters.
        let face = wgpu::StencilFaceState {
            compare: wgpu::CompareFunction::NotEqual,
            ..wgpu::StencilFaceState::IGNORE
        };
        let stencil = wgpu::StencilState {
            front: face,
            back: face,
            read_mask: CHARA_STENCIL_BIT,
            write_mask: 0,
        };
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
                    stencil: stencil.clone(),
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

    /// Draws into the main pass, once the fighters are in its stencil buffer.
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
        pass.set_stencil_reference(CHARA_STENCIL_BIT);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use toki_formats::bpe::{BlurKey, HazeKey, ShapeKey};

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
            anchor: Anchor::default(),
            place: Vec3::ZERO,
            time,
            is_new: false,
            is_loop,
            is_stopping,
            is_aura: false,
            shape_time: Some(0.0),
            haze: Vec::new(),
            haze_frames: 0,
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

    /// The flash in the middle of Beast (effect 307).
    #[test]
    fn a_filter_acts_within_its_track() {
        let key = |frame, saturation, contrast| FilterKey {
            frame,
            saturation,
            scale: [0.6; 3],
            contrast: [contrast; 3],
            offset: [0.2; 3],
        };
        let track = Track {
            start: 90,
            end: 150,
            keys: vec![key(90, 1.0, 1.0), key(110, 0.0, 3.0)],
        };
        let at = |time| {
            let mut colors = SpmColorCorrection::default();
            filter_picture(&track, time, &mut colors);
            colors
        };
        assert_eq!(at(89.0), SpmColorCorrection::default());
        assert_eq!(at(150.0), SpmColorCorrection::default());
        let middle = at(100.0);
        assert_eq!((middle.saturation, middle.contrast), (0.5, [2.0; 3]));
        assert_eq!((at(149.0).saturation, at(149.0).offset), (0.0, [0.2; 3]));
    }

    /// The short blur of Beast and many other moves (effect 10).
    #[test]
    fn a_blur_swells_and_ends() {
        let key = |frame, angle| BlurKey { frame, angle };
        let blur = BlurTrack {
            offset: [1.0, 0.0, 0.0],
            track: Track {
                start: 0,
                end: 10,
                keys: vec![key(0, 0.0), key(3, 0.09), key(8, 0.02), key(10, 0.0)],
            },
        };
        let at = |time| blur_picture(&blur, Vec3::Y, time);
        let angle = |time| at(time).unwrap().angle;
        assert_eq!(at(3.0).unwrap().center, Vec3::new(1.0, 1.0, 0.0));
        assert!((angle(1.5) - 0.03).abs() < 1e-6);
        assert!((angle(3.0) - 0.09).abs() < 1e-6);
        assert!((angle(9.0) - 0.01).abs() < 1e-6);
        assert_eq!(at(10.0), None);
    }

    /// Solar Flare (effect 3).
    #[test]
    fn a_flash_goes_from_bright_to_dark() {
        let key = |frame, exposure, white| ExposureKey {
            frame,
            exposure,
            white,
        };
        let track = Track {
            start: 0,
            end: 6,
            keys: vec![key(0, 5.0, 10.0), key(6, 0.0, 32.0)],
        };
        let at = |time| expose_picture(&track, time).map(|e| (e.scale, e.white));
        assert_eq!(at(0.0), Some((5.0, 10.0)));
        assert_eq!(at(3.0), Some((2.5, 21.0)));
        assert_eq!(at(6.0), None);
    }

    #[test]
    fn a_ring_outlives_its_track_and_begins_again_while_it_is_on() {
        let key = |frame, radius| ShapeKey {
            frame,
            radius,
            color: [2.0; 4],
            params: [0.5; 5],
        };
        let shape = |end, life| ShapeTrack {
            kind: ShapeKind::Ring,
            life,
            blend: 0,
            depth: 0.0,
            track: Track {
                start: 0,
                end,
                keys: vec![key(0, 1.0), key(10, 2.0)],
            },
        };
        let radii = |track: &ShapeTrack| {
            let mut actor = actor(0.0, false, false);
            let mut step = |i| {
                actor.time = i as f32;
                actor.update_shape(track, 1.0);
                actor.shape(track).map(|s| s.radius)
            };
            (0..12).map(&mut step).collect::<Vec<_>>()
        };
        let once = radii(&shape(1, 10));
        assert_eq!(once[4], Some(1.5));
        assert_eq!(once[9..], [Some(2.0), None, None]);
        let again = radii(&shape(12, 5));
        assert_eq!(again[4..7], [Some(1.5), None, Some(1.1)]);
    }

    #[test]
    fn haze_rises_fades_and_ends_with_its_patches() {
        let key = |frame, strength| HazeKey {
            frame,
            radius: 1.0,
            corners: [0.0, 0.0, 0.0, strength],
            noise_scale: [0.3; 2],
            noise_offset: [0.0; 2],
        };
        let haze = HazeTrack {
            life: 60,
            rate: 2,
            radius: 1.5,
            height: 0.5,
            height_range: 0.5,
            speed: 0.6,
            speed_range: 0.0,
            depth: 0.0,
            track: Track {
                start: 0,
                end: 3,
                keys: vec![key(0, 0.0), key(20, 0.2), key(60, 0.0)],
            },
        };
        // A slow picture sends out as many as a quick one.
        for step in [0.5, 1.0, 4.0] {
            let mut actor = actor(0.0, false, false);
            let mut random = Random::default();
            let mut at = |time: f32| {
                while actor.time < time {
                    actor.time += step;
                    actor.update_haze(&haze, step, &mut random);
                }
                actor.haze(&haze).collect::<Vec<_>>()
            };
            let patches = at(8.0);
            assert_eq!(patches.len(), 6);
            for patch in patches {
                let Vec3 { x, y, z } = patch.center;
                assert!((x.hypot(z) - 1.5).abs() < 1e-5);
                assert!((0.5..1.1).contains(&y), "{y}");
                assert!((0.04..=0.08).contains(&patch.corners[3]));
            }
            assert_eq!(at(68.0), []);
        }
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
        let owners = HashMap::new();
        for frame in 0..100 {
            effects.update(1.0, &owners);
            assert!(effects.edge(7).is_some(), "frame {frame}");
        }
        effects.stop_aura(7);
        for _ in 0..31 {
            effects.update(1.0, &owners);
        }
        assert_eq!(effects.edge(7), None);
    }
}

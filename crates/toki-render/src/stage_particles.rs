//! The small particles that fill some stages: snow, embers, confetti and
//! blowing grass (`XG::MassPtcl` in `render_pass_x64.dll`).
//!
//! A preset ([`Preset`], after `MassPtcl/ParticlePreset.cpp`) decides how many
//! particles start where in each step of 1/60 second. Compute shaders emit and
//! move them (`stage_particles_sim.wgsl`), and one draw shows them all
//! (`stage_particles.wgsl`). Both are written by hand, because the game's own
//! shaders for this use buffers the translator doesn't know.
//!
//! The game keeps the living particles together with append buffers. Here all
//! of a preset live equally long, so they die in the order they were born, and
//! a ring of slots is enough.

use std::collections::VecDeque;
use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Vec3};
use toki_formats::stage::StageParticlesAsset;
use toki_sim::rng::EmRandom;
use wgpu::util::DeviceExt;

use crate::camera::{SceneTargets, SceneView};
use crate::game_shader::{Blend, MaterialState, write_mips};
use crate::lighting::SceneLighting;

/// `MassiveParticlesInterface::c_max_particle_num`.
const CAPACITY: u32 = 0x10000;
/// Bytes of a particle in `stage_particles_sim.wgsl`.
const PARTICLE_SIZE: u64 = 48;
/// `@workgroup_size` of the compute shaders.
const GROUP_SIZE: u32 = 64;
const STEP_SECONDS: f32 = 1.0 / 60.0;
/// The most steps to catch up on in a frame. Further ones are left out.
const MAX_STEPS: u64 = 8;

/// Ken Perlin's reference permutation (Improving Noise, 2002).
#[rustfmt::skip]
const PERMUTATION: [u8; 256] = [
    151, 160, 137, 91, 90, 15, 131, 13, 201, 95, 96, 53, 194, 233, 7, 225,
    140, 36, 103, 30, 69, 142, 8, 99, 37, 240, 21, 10, 23, 190, 6, 148,
    247, 120, 234, 75, 0, 26, 197, 62, 94, 252, 219, 203, 117, 35, 11, 32,
    57, 177, 33, 88, 237, 149, 56, 87, 174, 20, 125, 136, 171, 168, 68, 175,
    74, 165, 71, 134, 139, 48, 27, 166, 77, 146, 158, 231, 83, 111, 229, 122,
    60, 211, 133, 230, 220, 105, 92, 41, 55, 46, 245, 40, 244, 102, 143, 54,
    65, 25, 63, 161, 1, 216, 80, 73, 209, 76, 132, 187, 208, 89, 18, 169,
    200, 196, 135, 130, 116, 188, 159, 86, 164, 100, 109, 198, 173, 186, 3, 64,
    52, 217, 226, 250, 124, 123, 5, 202, 38, 147, 118, 126, 255, 82, 85, 212,
    207, 206, 59, 227, 47, 16, 58, 17, 182, 189, 28, 42, 223, 183, 170, 213,
    119, 248, 152, 2, 44, 154, 163, 70, 221, 153, 101, 155, 167, 43, 172, 9,
    129, 22, 39, 253, 19, 98, 108, 110, 79, 113, 224, 232, 178, 185, 112, 104,
    218, 246, 97, 228, 251, 34, 242, 193, 238, 210, 144, 12, 191, 179, 162, 241,
    81, 51, 145, 235, 249, 14, 239, 107, 49, 192, 214, 31, 181, 199, 106, 157,
    184, 84, 204, 176, 115, 121, 50, 45, 127, 4, 150, 254, 138, 236, 205, 93,
    222, 114, 67, 29, 24, 72, 243, 141, 128, 195, 78, 66, 215, 61, 156, 180,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Preset {
    Embers,
    Snowfall,
    ConfettiFall,
    GrassFlow,
}

impl Preset {
    /// The presets that stages use. The game has five more, all without a user.
    fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "EmberParticles" => Self::Embers,
            "Snowfall" => Self::Snowfall,
            "ConfettiFall" => Self::ConfettiFall,
            "GrassFlow" => Self::GrassFlow,
            _ => return None,
        })
    }

    fn look(self) -> Look {
        let (color, glare, size) = match self {
            Self::Embers => (Vec3::new(1.0, 127.0 / 255.0, 0.0), 2.0, 0.03),
            Self::Snowfall => (Vec3::ONE, 1.0, 0.05),
            Self::ConfettiFall => (Vec3::ONE, 1.0, 0.1),
            Self::GrassFlow => (Vec3::ONE, 1.0, 0.3),
        };
        Look { color, glare, size }
    }

    fn lifetime(self) -> f32 {
        match self {
            Self::Embers => 20.0,
            Self::Snowfall => 25.0,
            Self::ConfettiFall => 40.0,
            Self::GrassFlow => 10.0,
        }
    }

    /// What stays the same in every step, for an object at `position`.
    fn first_step(self, position: Vec3) -> GpuStep {
        use std::f32::consts::PI;

        let common = GpuStep {
            position: position.into(),
            curl_offset: [0.0, -100.0, 0.0],
            persistence: 1.0,
            octaves: 4,
            seconds: STEP_SECONDS,
            // No fading of the swirl at the speeds that particles reach.
            fade_start: 64.0,
            fade_end: 64.0,
            ..Zeroable::zeroed()
        };
        match self {
            Self::Embers => GpuStep {
                radius: 90.0,
                height: position.y * 2.0,
                spread: PI,
                velocity: [0.0, 5.0, 0.0],
                resistance: 1.5,
                curl_velocity: 1.0,
                fade_start: 0.0,
                fade_end: 1.0,
                curl_scale: [1.0; 3],
                wavelength: 128.0,
                ..common
            },
            Self::Snowfall => GpuStep {
                radius: 120.0,
                spread: PI / 2.0,
                velocity: [0.0, -4.0, 0.0],
                curl_velocity: 1.0,
                curl_scale: [1.0; 3],
                wavelength: 128.0,
                ..common
            },
            Self::ConfettiFall => GpuStep {
                radius: 20.0,
                height: position.y * 2.0,
                spread: PI / 2.0,
                velocity: [0.0, -1.0, 0.0],
                curl_velocity: 0.4,
                curl_scale: [0.1; 3],
                wavelength: 16.0,
                ..common
            },
            Self::GrassFlow => GpuStep {
                radius: 75.0,
                spread: PI / 32.0,
                velocity: [0.0, 1.0, 0.0],
                resistance: 0.5,
                curl_scale: [0.1; 3],
                wavelength: 16.0,
                ..common
            },
        }
    }
}

struct Look {
    color: Vec3,
    /// How strongly it glows.
    glare: f32,
    size: f32,
}

/// `ParticleEmitter::Update`: how many particles start in a step.
fn emission_count(per_second: f32) -> u32 {
    if per_second <= 0.0 {
        0
    } else if 1.0 / per_second > STEP_SECONDS {
        // The emitter would wait before the next one, but the only preset with
        // so few sets their number anew in every step, which ends the wait.
        1
    } else {
        let steps_per_second = 1.0 / STEP_SECONDS;
        ((per_second + steps_per_second * 0.5) / steps_per_second) as u32
    }
}

/// `PresetGrassFlow::LorenzAttractor`: the wind that carries the grass, which
/// turns and swells without ever repeating.
#[derive(Debug, Clone, Copy)]
struct Lorenz([f64; 3]);

impl Lorenz {
    /// One step of the fourth-order Runge-Kutta method.
    fn step(&mut self) {
        let slope =
            |[x, y, z]: [f64; 3]| [10.0 * (y - x), x * (28.0 - z) - y, x * y - 8.0 / 3.0 * z];
        let moved = |k: [f64; 3], by: f64| std::array::from_fn(|i| self.0[i] + k[i] * by);
        let dt = f64::from(STEP_SECONDS) * 0.02;
        let k1 = slope(self.0);
        let k2 = slope(moved(k1, dt * 0.5));
        let k3 = slope(moved(k2, dt * 0.5));
        let k4 = slope(moved(k3, dt));
        self.0 = std::array::from_fn(|i| {
            self.0[i] + (k1[i] + k2[i] * 2.0 + k3[i] * 2.0 + k4[i]) * dt / 6.0
        });
    }

    fn wind(&self) -> Vec3 {
        Vec3::new(self.0[1] as f32, 0.0, self.0[2] as f32 - 20.0)
    }
}

/// Particles that started in the same step.
struct Batch {
    count: u32,
    seconds_left: f32,
}

/// The part of the simulation that runs on the CPU: which slots of the ring
/// are in use, and what the compute shaders do in the next step.
struct Simulation {
    preset: Preset,
    position: Vec3,
    steps_done: u32,
    random: EmRandom,
    wind: Lorenz,
    batches: VecDeque<Batch>,
    /// Slot of the oldest particle.
    first: u32,
    alive: u32,
}

impl Simulation {
    fn new(preset: Preset, position: Vec3) -> Self {
        // The emitter's own seed is the first number of its manager's source.
        let seed = EmRandom::new(0).next_u32();
        Self {
            preset,
            position,
            steps_done: 0,
            random: EmRandom::new(seed),
            wind: Lorenz([10.0; 3]),
            batches: VecDeque::new(),
            first: 0,
            alive: 0,
        }
    }

    /// The phases of the preset: what this step emits, and how many per second.
    fn emission(&mut self) -> (GpuStep, f32) {
        let mut step = self.preset.first_step(self.position);
        let per_second = match (self.preset, self.steps_done) {
            // At first the air is full of them.
            (Preset::Embers, 0) => 900_000.0,
            (Preset::Embers, _) => 1500.0,
            (Preset::Snowfall, 0) => {
                step.radius = 150.0;
                step.height = self.position.y;
                step.position[1] = self.position.y * 0.5;
                900_000.0
            }
            (Preset::Snowfall, _) => 1000.0,
            // Thrown once, and never again.
            (Preset::ConfettiFall, 1) => 245_760.0,
            (Preset::ConfettiFall, _) => 0.0,
            (Preset::GrassFlow, 0) => 3.0 * 7680.0,
            (Preset::GrassFlow, 1) => 3.0 * 128.0,
            (Preset::GrassFlow, _) => {
                self.wind.step();
                let wind = self.wind.wind();
                let speed = wind.length();
                // Grass sinks when the wind drops.
                let sink = 1.0 - ((speed - 5.0) * 0.1).clamp(0.0, 1.0);
                step.velocity = (wind * 0.25).with_y(1.0).into();
                step.gravity = (wind * 0.25).with_y(-0.98 * sink).into();
                ((speed - 5.0) / 15.0).clamp(0.0, 1.0) * 128.0 * 3.0
            }
        };
        (step, per_second)
    }

    fn step(&mut self) -> GpuStep {
        let (mut step, per_second) = self.emission();
        self.steps_done = self.steps_done.saturating_add(1);
        step.seed = self.random.next_u32();

        for batch in &mut self.batches {
            batch.seconds_left -= STEP_SECONDS;
        }
        while let Some(batch) = self.batches.pop_front_if(|b| b.seconds_left <= 0.0) {
            self.first = (self.first + batch.count) % CAPACITY;
            self.alive -= batch.count;
        }
        step.move_first = self.first;
        step.move_count = self.alive;

        let count = emission_count(per_second);
        // Like the game, leave out what doesn't fit.
        if count > 0 && self.alive + count <= CAPACITY {
            step.emit_first = (self.first + self.alive) % CAPACITY;
            step.emit_count = count;
            self.alive += count;
            self.batches.push_back(Batch {
                count,
                seconds_left: self.preset.lifetime(),
            });
        }
        step
    }

    /// The slots in use, as one range or two.
    fn slots(&self) -> [Range<u32>; 2] {
        let end = self.first + self.alive;
        [
            self.first..end.min(CAPACITY),
            0..end.saturating_sub(CAPACITY),
        ]
    }
}

/// `Step` in `stage_particles_sim.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct GpuStep {
    move_first: u32,
    move_count: u32,
    emit_first: u32,
    emit_count: u32,
    position: [f32; 3],
    radius: f32,
    velocity: [f32; 3],
    spread: f32,
    gravity: [f32; 3],
    height: f32,
    curl_scale: [f32; 3],
    curl_velocity: f32,
    curl_offset: [f32; 3],
    persistence: f32,
    fade_start: f32,
    fade_end: f32,
    octaves: u32,
    wavelength: f32,
    resistance: f32,
    seconds: f32,
    seed: u32,
    _pad: u32,
}

/// `Look` in `stage_particles.wgsl`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub(crate) struct GpuLook {
    view_proj: [[f32; 4]; 4],
    right: [f32; 3],
    size: f32,
    up: [f32; 3],
    glare: f32,
    light: [f32; 4],
    color: [f32; 4],
    tone: [f32; 4],
}

impl GpuLook {
    fn new(look: &Look, view: &SceneView) -> Self {
        let lighting = view.lighting;
        Self {
            view_proj: (view.projection * view.view).to_cols_array_2d(),
            right: view.view.row(0).truncate().into(),
            size: look.size,
            up: view.view.row(1).truncate().into(),
            glare: look.glare,
            light: lighting
                .stage_light
                .object_vector(Mat4::IDENTITY)
                .extend(0.0)
                .into(),
            color: look.color.extend(1.0).into(),
            tone: SceneLighting::glare_tone_parameter(&lighting.glare.vfx).into(),
        }
    }
}

/// The particles of one stage.
pub struct StageParticles {
    simulation: Simulation,
    /// Tick of the battle that the particles have reached.
    tick: Option<u64>,
    particles: wgpu::Buffer,
    steps: wgpu::Buffer,
    step_stride: u32,
    look: wgpu::Buffer,
    move_pipeline: wgpu::ComputePipeline,
    emit_pipeline: wgpu::ComputePipeline,
    compute_bind_group: wgpu::BindGroup,
    draw_pipeline: wgpu::RenderPipeline,
    draw_bind_group: wgpu::BindGroup,
}

impl StageParticles {
    /// Nothing for a preset that no stage of the game uses.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        targets: &SceneTargets,
        asset: &StageParticlesAsset,
    ) -> Option<Self> {
        let Some(preset) = Preset::from_name(&asset.def.preset) else {
            log::warn!("Unknown stage particles: {}", asset.def.preset);
            return None;
        };
        if preset == Preset::GrassFlow && asset.texture.is_none() {
            log::warn!("The stage's grass has no picture, so it is left out");
            return None;
        }

        let particles = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-particles"),
            size: u64::from(CAPACITY) * PARTICLE_SIZE,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::VERTEX,
            mapped_at_creation: false,
        });
        let step_size = std::mem::size_of::<GpuStep>() as u32;
        let step_stride =
            step_size.next_multiple_of(device.limits().min_uniform_buffer_offset_alignment);
        let steps = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-particle-steps"),
            size: u64::from(step_stride) * MAX_STEPS,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let look = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stage-particle-look"),
            size: std::mem::size_of::<GpuLook>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let (move_pipeline, emit_pipeline, compute_bind_group) =
            compute_pipelines(device, &particles, &steps, step_size);
        let (draw_pipeline, draw_bind_group) =
            draw_pipeline(device, queue, targets, preset, asset, &look);
        Some(Self {
            simulation: Simulation::new(preset, asset.def.position),
            tick: None,
            particles,
            steps,
            step_stride,
            look,
            move_pipeline,
            emit_pipeline,
            compute_bind_group,
            draw_pipeline,
            draw_bind_group,
        })
    }

    /// Moves the particles on to `tick`, for a frame that shows `view`. They
    /// stand still while the battle does, and go on from where they are when
    /// it jumps back.
    pub fn update(
        &mut self,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        view: &SceneView,
        tick: u64,
    ) {
        let look = GpuLook::new(&self.simulation.preset.look(), view);
        queue.write_buffer(&self.look, 0, bytemuck::bytes_of(&look));

        let before = self.tick.replace(tick);
        let count = before.map_or(1, |before| tick.saturating_sub(before).min(MAX_STEPS));
        if count == 0 {
            return;
        }
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("stage-particles"),
            timestamp_writes: None,
        });
        for i in 0..count as u32 {
            let step = self.simulation.step();
            let offset = i * self.step_stride;
            queue.write_buffer(&self.steps, offset.into(), bytemuck::bytes_of(&step));
            pass.set_bind_group(0, &self.compute_bind_group, &[offset]);
            for (pipeline, count) in [
                (&self.move_pipeline, step.move_count),
                (&self.emit_pipeline, step.emit_count),
            ] {
                if count > 0 {
                    pass.set_pipeline(pipeline);
                    pass.dispatch_workgroups(count.div_ceil(GROUP_SIZE), 1, 1);
                }
            }
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        pass.set_pipeline(&self.draw_pipeline);
        pass.set_bind_group(0, &self.draw_bind_group, &[]);
        pass.set_vertex_buffer(0, self.particles.slice(..));
        for slots in self.simulation.slots() {
            if !slots.is_empty() {
                pass.draw(0..4, slots);
            }
        }
    }
}

fn uniform_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    dynamic_size: Option<u32>,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: dynamic_size.is_some(),
            min_binding_size: dynamic_size.and_then(|s| wgpu::BufferSize::new(s.into())),
        },
        count: None,
    }
}

/// The pipelines that move and that emit particles.
fn compute_pipelines(
    device: &wgpu::Device,
    particles: &wgpu::Buffer,
    steps: &wgpu::Buffer,
    step_size: u32,
) -> (
    wgpu::ComputePipeline,
    wgpu::ComputePipeline,
    wgpu::BindGroup,
) {
    let permutation = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("stage-particle-permutation"),
        contents: bytemuck::cast_slice(&PERMUTATION.map(u32::from)),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    let compute = wgpu::ShaderStages::COMPUTE;
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("stage-particle-sim-bgl"),
        entries: &[
            uniform_entry(0, compute, Some(step_size)),
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: compute,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            uniform_entry(2, compute, None),
        ],
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stage-particle-sim-bind-group"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: steps,
                    offset: 0,
                    size: wgpu::BufferSize::new(step_size.into()),
                }),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: particles.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: permutation.as_entire_binding(),
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("stage-particle-sim-layout"),
        bind_group_layouts: &[Some(&layout)],
        ..Default::default()
    });
    let module =
        device.create_shader_module(wgpu::include_wgsl!("shaders/stage_particles_sim.wgsl"));
    let pipeline = |entry: &str| {
        device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&pipeline_layout),
            module: &module,
            entry_point: Some(entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        })
    };
    (
        pipeline("move_particles"),
        pipeline("emit_particles"),
        bind_group,
    )
}

fn draw_pipeline(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    targets: &SceneTargets,
    preset: Preset,
    asset: &StageParticlesAsset,
    look: &wgpu::Buffer,
) -> (wgpu::RenderPipeline, wgpu::BindGroup) {
    let (vertex_entry, fragment_entry) = match preset {
        Preset::Embers | Preset::Snowfall => ("vs_round", "fs_round"),
        Preset::ConfettiFall => ("vs_confetti", "fs_confetti"),
        Preset::GrassFlow => ("vs_grass", "fs_grass"),
    };
    let fragment = wgpu::ShaderStages::FRAGMENT;
    let mut layout_entries = vec![uniform_entry(0, wgpu::ShaderStages::VERTEX_FRAGMENT, None)];
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: look.as_entire_binding(),
    }];
    let picture = asset.texture.as_ref().map(|image| {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("stage-particle-picture"),
            size: wgpu::Extent3d {
                width: image.width.max(1),
                height: image.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: image.mips.len().max(1) as u32,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // The scene is drawn with gamma-space values.
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        write_mips(queue, &texture, 0, image);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("stage-particle-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        (texture.create_view(&Default::default()), sampler)
    });
    if let Some((view, sampler)) = &picture {
        layout_entries.extend([
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: fragment,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: fragment,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ]);
        entries.extend([
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ]);
    }
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("stage-particle-bgl"),
        entries: &layout_entries,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stage-particle-bind-group"),
        layout: &layout,
        entries: &entries,
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("stage-particle-layout"),
        bind_group_layouts: &[Some(&layout)],
        ..Default::default()
    });

    // `MassiveParticlesInterface::render`: blended by alpha, both sides
    // drawn, and in the depth buffer like solid things.
    let state = MaterialState {
        blend: Blend::Alpha,
        ..MaterialState::from_emm(None)
    };
    let target = Some(wgpu::ColorTargetState {
        format: targets.color_format,
        blend: Some(state.blend_state()),
        write_mask: wgpu::ColorWrites::ALL,
    });
    let module = device.create_shader_module(wgpu::include_wgsl!("shaders/stage_particles.wgsl"));
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("stage-particles"),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some(vertex_entry),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: PARTICLE_SIZE,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Uint32,
                        offset: 12,
                        shader_location: 1,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 32,
                        shader_location: 2,
                    },
                ],
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(fragment_entry),
            targets: &[target.clone(), target],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleStrip,
            // Direct3D's default winding.
            front_face: wgpu::FrontFace::Cw,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: targets.depth_format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview_mask: None,
        cache: None,
    });
    (pipeline, bind_group)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(preset: Preset, count: usize) -> (Simulation, Vec<GpuStep>) {
        let mut simulation = Simulation::new(preset, Vec3::new(0.0, 20.0, 0.0));
        let steps = (0..count).map(|_| simulation.step()).collect();
        (simulation, steps)
    }

    #[test]
    fn the_air_is_full_of_snow_from_the_start() {
        let (_, steps) = steps(Preset::Snowfall, 2);
        // From the ground up to the object at first, then only from its height.
        assert_eq!((steps[0].emit_count, steps[0].height), (15_000, 20.0));
        assert_eq!(steps[0].position, [0.0, 10.0, 0.0]);
        assert_eq!((steps[1].emit_count, steps[1].height), (17, 0.0));
        assert_eq!(steps[1].position, [0.0, 20.0, 0.0]);
        // New particles rest until the step after.
        assert_eq!((steps[0].move_count, steps[1].move_count), (0, 15_000));
        assert_ne!(steps[0].seed, steps[1].seed);
    }

    #[test]
    fn confetti_is_thrown_once() {
        let (simulation, steps) = steps(Preset::ConfettiFall, 41 * 60);
        let thrown: Vec<u32> = steps.iter().map(|s| s.emit_count).collect();
        assert_eq!(thrown[..3], [0, 4096, 0]);
        assert_eq!(thrown.iter().sum::<u32>(), 4096);
        assert_eq!(simulation.alive, 0);
    }

    #[test]
    fn slots_are_used_again_without_mixing_up_particles() {
        for preset in [Preset::Embers, Preset::Snowfall, Preset::GrassFlow] {
            let mut simulation = Simulation::new(preset, Vec3::Y * 28.0);
            let mut most = 0;
            for _ in 0..90 * 60 {
                let s = simulation.step();
                // New ones go right behind those that live on.
                if s.emit_count > 0 {
                    assert_eq!(s.emit_first, (s.move_first + s.move_count) % CAPACITY);
                }
                assert_eq!(simulation.alive, s.move_count + s.emit_count);
                let drawn: u32 = simulation.slots().iter().map(|r| r.len() as u32).sum();
                assert_eq!(drawn, simulation.alive);
                most = most.max(simulation.alive);
            }
            assert!(most > 1000 && most <= CAPACITY, "{preset:?}: {most}");
        }
    }

    #[test]
    fn grass_follows_a_wind_that_turns() {
        let (_, steps) = steps(Preset::GrassFlow, 60 * 60);
        assert_eq!((steps[0].emit_count, steps[1].emit_count), (384, 6));
        let winds: Vec<Vec3> = steps[2..].iter().map(|s| s.velocity.into()).collect();
        assert!(winds.iter().all(|w| w.y == 1.0 && w.length() < 15.0));
        let sideways = |sign: f32| winds.iter().any(|w| w.x * sign > 1.0);
        assert!(sideways(1.0) && sideways(-1.0));
    }

    #[test]
    fn permutation_has_every_number_once() {
        let mut sorted = PERMUTATION;
        sorted.sort_unstable();
        assert!(sorted.iter().enumerate().all(|(i, &v)| i == usize::from(v)));
    }

    #[test]
    fn unknown_presets_are_left_out() {
        assert_eq!(Preset::from_name("Fireball"), None);
        assert_eq!(Preset::from_name("Snowfall"), Some(Preset::Snowfall));
    }
}

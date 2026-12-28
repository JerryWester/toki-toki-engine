//! The loading screen: two gears that turn around a clock showing the system's time.

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

/// How far the front gear turns in a second, in radians. The one behind it goes half as fast.
const FRONT_GEAR_SPEED: f32 = std::f32::consts::TAU / 16.0;
const HOUR: f32 = 3600.0;

/// What the loading screen shows.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LoadingTime {
    /// Seconds that the gears have been turning.
    pub elapsed: f32,
    /// Seconds since midnight, local time.
    pub time_of_day: f32,
}

/// Asked again and again while a long step holds up the frames. The answer is the loading
/// screen to show now, or None to leave the window as it is.
pub type LoadingClock<'a> = &'a mut dyn FnMut() -> Option<LoadingTime>;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
pub(crate) struct LoadingUniform {
    /// Size of the picture in pixels.
    screen: [f32; 2],
    /// Turn of the gear in front and of the one behind it, clockwise in radians.
    gears: [f32; 2],
    /// Turn of the hour hand and of the minute hand from twelve o'clock.
    hands: [f32; 2],
    /// Middle of the clock, as a part of the picture's height.
    center_y: f32,
    /// 1 if the target takes linear colours.
    linear: f32,
}

impl LoadingUniform {
    fn new(time: LoadingTime, screen: (u32, u32), format: wgpu::TextureFormat) -> Self {
        let tau = std::f32::consts::TAU;
        let front = time.elapsed * FRONT_GEAR_SPEED;
        Self {
            screen: [screen.0.max(1) as f32, screen.1.max(1) as f32],
            gears: [front % tau, front / 2.0 % tau],
            hands: [
                time.time_of_day / (12.0 * HOUR) % 1.0 * tau,
                time.time_of_day / HOUR % 1.0 * tau,
            ],
            // The web page has a card with the file button at the bottom.
            center_y: if cfg!(target_arch = "wasm32") {
                0.39
            } else {
                0.5
            },
            linear: f32::from(format.has_srgb_suffix()),
        }
    }
}

pub struct LoadingScreen {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    format: wgpu::TextureFormat,
}

impl LoadingScreen {
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let uniform = LoadingUniform::new(LoadingTime::default(), (16, 9), color_format);
        let uniform_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("loading-uniform-buffer"),
            contents: bytemuck::bytes_of(&uniform),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("loading-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("loading-bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("loading-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/loading.wgsl").into()),
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("loading-pipeline-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("loading-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        Self {
            pipeline,
            uniform_buffer,
            bind_group,
            format: color_format,
        }
    }

    /// Draws a whole frame to `view`.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        view: &wgpu::TextureView,
        screen: (u32, u32),
        time: LoadingTime,
    ) {
        let uniform = LoadingUniform::new(time, screen, self.format);
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniform));

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("loading-screen-encoder"),
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("loading-screen-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);
        queue.submit([encoder.finish()]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::TAU;

    fn uniform(elapsed: f32, time_of_day: f32) -> LoadingUniform {
        let time = LoadingTime {
            elapsed,
            time_of_day,
        };
        LoadingUniform::new(time, (1280, 720), wgpu::TextureFormat::Bgra8UnormSrgb)
    }

    #[test]
    fn hands_show_the_time() {
        let close = |a: [f32; 2], b: [f32; 2]| {
            assert!((a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4);
        };
        close(uniform(0.0, 0.0).hands, [0.0, 0.0]);
        // Half past three: the hour hand is halfway to four.
        close(
            uniform(0.0, 3.5 * HOUR).hands,
            [TAU * 3.5 / 12.0, TAU / 2.0],
        );
        // A quarter to ten in the evening.
        close(
            uniform(0.0, 21.75 * HOUR).hands,
            [TAU * 9.75 / 12.0, TAU * 0.75],
        );
    }

    #[test]
    fn back_gear_turns_half_as_fast() {
        let [front, back] = uniform(3.0, 0.0).gears;
        assert!(front > 0.0);
        assert_eq!(back, front / 2.0);
    }
}

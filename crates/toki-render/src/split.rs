//! The split picture of a DUAL ultimate: two views of the battle on the two
//! sides of a slanted line (`taskProcDrawBackDivided` and
//! `GameRenderPassStateMgr::calcDividedScreenRect` of `render_pass_x64.dll`).
//!
//! Each side shows the middle of its own view, which is as large as the screen.

use bytemuck::{Pod, Zeroable};
use toki_formats::dds::{RgbaImage, decode_dds};
use toki_formats::emb::Emb;
use toki_formats::ems::{Ems, Pose, Sprite, sort_sprites};
use toki_sim::PictureSplit;
use wgpu::util::DeviceExt;

use crate::hud::{LAYOUT_HEIGHT, LAYOUT_WIDTH, Side, to_screen};

/// The line, and where its middle is.
const NODES: [&str; 2] = ["DKY_ef_split", "pos_DKY_ef_split"];

/// The lightning between the two sides (`HudSub_21`, 0x1401c8f40 to 0x1401c9432).
#[derive(Debug, Clone)]
pub struct SplitLineArt {
    ems: Ems,
    /// [`NODES`].
    nodes: [usize; 2],
    pub textures: Vec<RgbaImage>,
    sizes: Vec<[u32; 2]>,
}

impl SplitLineArt {
    /// The files in `data1.cpk`.
    pub const PATHS: [&'static str; 2] = [
        "data/ui/sprite/DKY_SPLIT.ems",
        "data/ui/sprite/DKY_SPLIT.emb",
    ];

    /// Reads the files of [`Self::PATHS`].
    pub fn parse([ems, emb]: [&[u8]; 2]) -> Result<Self, String> {
        let failed =
            |file: usize| move |e: toki_formats::FormatError| format!("{}: {e}", Self::PATHS[file]);
        let ems = Ems::parse(ems).map_err(failed(0))?;
        let find = |name| {
            let node = ems.find(name);
            node.ok_or_else(|| format!("{}: no node {name}", Self::PATHS[0]))
        };
        let nodes = [find(NODES[0])?, find(NODES[1])?];
        let textures = Emb::parse(emb).map_err(failed(1))?.entries;
        let textures = textures.iter().map(|t| decode_dds(&t.data));
        let textures: Vec<_> = textures.collect::<Result<_, _>>().map_err(failed(1))?;
        Ok(Self {
            ems,
            nodes,
            sizes: textures.iter().map(|t| [t.width, t.height]).collect(),
            textures,
        })
    }

    /// From the back to the front.
    pub fn sprites(&self, split: &PictureSplit, size: (u32, u32)) -> Vec<Sprite> {
        let [line, place] = self.nodes;
        // It goes on from the start at its end.
        let frames = self.ems.frame_count(line).max(1);
        let pose = Pose::at(split.elapsed.rem_euclid(frames) as f32);
        let mut sprites = Vec::new();
        self.ems.draw(line, &pose, &self.sizes, &mut sprites);
        let ([x, y, _], _) = self.ems.place(place, 0.0);
        let middle = to_screen([x, y], Side::Center, size);
        // The layout is narrower or lower than some screens, which the line still crosses.
        let scale = (size.0 as f32 / LAYOUT_WIDTH).max(size.1 as f32 / LAYOUT_HEIGHT);
        let (sin, cos) = line_angle(split.angle, size).sin_cos();
        for [x, y] in sprites.iter_mut().flat_map(|s| &mut s.corners) {
            // Clockwise: y goes down.
            let (right, down) = (*x * cos - *y * sin, *x * sin + *y * cos);
            (*x, *y) = (middle[0] + right * scale, middle[1] + down * scale);
        }
        sort_sprites(&mut sprites);
        sprites
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct Uniform {
    /// How far the line is from the middle at the top of the screen. All are
    /// shares of the width.
    lean: f32,
    /// How far to the right the left side's view is taken from, and to the left
    /// the right side's.
    shift: f32,
    _pad: [f32; 2],
}

impl Uniform {
    /// For a line that leans to the right by `angle` degrees, measured on a
    /// square screen.
    fn new(angle: f32) -> Self {
        let lean = 0.5 * angle.to_radians().tan();
        // The wider end of each side shows the middle of its view.
        Self {
            lean,
            shift: 0.25 - lean.abs() * 0.5,
            _pad: [0.0; 2],
        }
    }
}

/// How far the line leans to the right on a screen of this size, in radians
/// (`HudSub_21::Show`, 0x1401c9150).
pub fn line_angle(angle: f32, (width, height): (u32, u32)) -> f32 {
    let (sin, cos) = angle.to_radians().sin_cos();
    (sin * width as f32).atan2(cos * height as f32)
}

/// The pictures of the two sides.
struct Sides {
    size: (u32, u32),
    pictures: [wgpu::Texture; 2],
    views: [wgpu::TextureView; 2],
}

/// Puts the two sides together.
pub struct SplitPass {
    format: wgpu::TextureFormat,
    gamma_format: wgpu::TextureFormat,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    pipeline: wgpu::RenderPipeline,
    sides: Option<Sides>,
}

impl SplitPass {
    /// `format` is the one of the screen, and `gamma_format` the same without
    /// the conversion of colours.
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        gamma_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/split.wgsl"));
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        };
        let picture = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("split"),
            entries: &[
                entry(0, picture),
                entry(1, picture),
                entry(
                    2,
                    wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                ),
                entry(
                    3,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("split"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("split"),
            layout: Some(&pipeline_layout),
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
                targets: &[Some(gamma_format.into())],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("split"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        Self {
            format,
            gamma_format,
            layout,
            sampler,
            pipeline,
            sides: None,
        }
    }

    /// Where the left and the right view go before [`Self::draw`].
    pub fn pictures(&mut self, device: &wgpu::Device, size: (u32, u32)) -> [wgpu::Texture; 2] {
        let sides = match self.sides.take().filter(|s| s.size == size) {
            Some(sides) => sides,
            None => self.make_sides(device, size),
        };
        self.sides.insert(sides).pictures.clone()
    }

    /// Frees the pictures, which are as large as the screen.
    pub fn clear(&mut self) {
        self.sides = None;
    }

    fn make_sides(&self, device: &wgpu::Device, size: (u32, u32)) -> Sides {
        let pictures = [(); 2].map(|()| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("split-side"),
                size: wgpu::Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &crate::gamma_view_formats(self.format, self.gamma_format),
                texture_binding_view_dimension: None,
            })
        });
        let views = pictures.each_ref().map(|picture| {
            picture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(self.gamma_format),
                ..Default::default()
            })
        });
        Sides {
            size,
            pictures,
            views,
        }
    }

    /// Draws the two sides into `output`, which has the gamma format.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        output: &wgpu::TextureView,
        angle: f32,
    ) {
        let Some(sides) = &self.sides else { return };
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("split"),
            contents: bytemuck::bytes_of(&Uniform::new(angle)),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let [left, right] = sides
            .views
            .each_ref()
            .map(wgpu::BindingResource::TextureView);
        let resources = [
            left,
            right,
            wgpu::BindingResource::Sampler(&self.sampler),
            uniform.as_entire_binding(),
        ];
        let mut binding = 0;
        let entries = resources.map(|resource| {
            binding += 1;
            wgpu::BindGroupEntry {
                binding: binding - 1,
                resource,
            }
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("split"),
            layout: &self.layout,
            entries: &entries,
        });
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("split"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: output,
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
        pass.set_bind_group(0, &group, &[]);
        pass.set_pipeline(&self.pipeline);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_side_shows_the_middle_of_its_view() {
        let straight = Uniform::new(0.0);
        assert_eq!((straight.lean, straight.shift), (0.0, 0.25));
        // The left side ends at 0.5 + lean at the top, its widest place: what
        // it shows there is as far from the middle as at the left edge.
        let slanted = Uniform::new(4.0);
        assert!(slanted.lean > 0.03);
        let (left, right) = (slanted.shift, 0.5 + slanted.lean + slanted.shift);
        assert!((left + right - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_line_leans_more_on_a_wide_screen() {
        assert_eq!(line_angle(0.0, (1280, 720)), 0.0);
        assert!((line_angle(4.0, (720, 720)).to_degrees() - 4.0).abs() < 1e-3);
        assert!((line_angle(4.0, (1280, 720)).to_degrees() - 7.09).abs() < 0.01);
    }
}

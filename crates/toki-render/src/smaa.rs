//! SMAA 1x, one of the choices for smoothing edges. The game doesn't have it.
//!
//! After the work of Jorge Jimenez, Jose I. Echevarria, Belen Masia, Fernando
//! Navarro and Diego Gutierrez (<https://github.com/iryoku/smaa>). The steps are
//! in `shaders/smaa.wgsl`. The two pictures it looks things up in are theirs
//! (`AreaTex.h` and `SearchTex.h`), and so is `assets/SMAA-LICENSE.txt`.

use wgpu::util::DeviceExt;

use crate::post::SCENE_FORMAT;

/// How much of the pixels beside a line it covers, by the distance to its ends
/// and how these look.
const AREA: &[u8] = include_bytes!("../assets/smaa_area.bin");
const AREA_SIZE: (u32, u32) = (160, 560);
const AREA_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;

/// How far the last step along an edge still is on it.
const SEARCH: &[u8] = include_bytes!("../assets/smaa_search.bin");
const SEARCH_SIZE: (u32, u32) = (64, 16);

const EDGES_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg8Unorm;
const WEIGHTS_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub(crate) struct Smaa {
    edges: wgpu::RenderPipeline,
    weights: wgpu::RenderPipeline,
    blend: wgpu::RenderPipeline,
    area: wgpu::TextureView,
    search: wgpu::TextureView,
    sampler: wgpu::Sampler,
    /// As large as the picture it smooths.
    edges_view: wgpu::TextureView,
    weights_view: wgpu::TextureView,
}

impl Smaa {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, size: (u32, u32)) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/smaa.wgsl"));
        let pipeline = |label, entry, format: wgpu::TextureFormat| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_main"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(format.into())],
                }),
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let table = |label, size, format, data| {
            let usage = wgpu::TextureUsages::TEXTURE_BINDING;
            let texture = device.create_texture_with_data(
                queue,
                &picture(label, size, format, usage),
                wgpu::util::TextureDataOrder::LayerMajor,
                data,
            );
            texture.create_view(&wgpu::TextureViewDescriptor::default())
        };
        let (edges_view, weights_view) = create_views(device, size);
        Self {
            edges: pipeline("smaa-edges", "fs_edges", EDGES_FORMAT),
            weights: pipeline("smaa-weights", "fs_weights", WEIGHTS_FORMAT),
            blend: pipeline("smaa-blend", "fs_blend", SCENE_FORMAT),
            area: table("smaa-area", AREA_SIZE, AREA_FORMAT, AREA),
            search: table(
                "smaa-search",
                SEARCH_SIZE,
                wgpu::TextureFormat::R8Unorm,
                SEARCH,
            ),
            sampler: device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("smaa"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            }),
            edges_view,
            weights_view,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        (self.edges_view, self.weights_view) = create_views(device, size);
    }

    /// Draws `scene` with smooth edges over all of `target`.
    pub fn draw(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        scene: &wgpu::TextureView,
        target: &wgpu::TextureView,
    ) {
        let mut run = |pipeline: &wgpu::RenderPipeline, target, sources: &[_]| {
            let entries: Vec<_> = (sources.iter())
                .map(|&(binding, view)| wgpu::BindGroupEntry {
                    binding,
                    resource: wgpu::BindingResource::TextureView(view),
                })
                .collect();
            self.run(device, encoder, pipeline, target, entries);
        };
        run(&self.edges, &self.edges_view, &[(0, scene)]);
        run(
            &self.weights,
            &self.weights_view,
            &[(1, &self.edges_view), (3, &self.area), (4, &self.search)],
        );
        run(&self.blend, target, &[(0, scene), (2, &self.weights_view)]);
    }

    fn run<'a>(
        &'a self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pipeline: &wgpu::RenderPipeline,
        target: &wgpu::TextureView,
        mut entries: Vec<wgpu::BindGroupEntry<'a>>,
    ) {
        // Only this step reads between pixels.
        if std::ptr::eq(pipeline, &self.weights) {
            entries.push(wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            });
        }
        let sources = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smaa"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let mut pass = crate::post::begin_pass(encoder, "smaa", target);
        crate::post::draw_screen(&mut pass, pipeline, &sources);
    }
}

fn picture(
    label: &str,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> wgpu::TextureDescriptor<'_> {
    wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    }
}

fn create_views(device: &wgpu::Device, size: (u32, u32)) -> (wgpu::TextureView, wgpu::TextureView) {
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
    let create = |label, format| {
        device
            .create_texture(&picture(label, size, format, usage))
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    (
        create("smaa-edges", EDGES_FORMAT),
        create("smaa-weights", WEIGHTS_FORMAT),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_have_their_sizes() {
        let pixels = |(width, height): (u32, u32)| (width * height) as usize;
        assert_eq!(AREA.len(), 2 * pixels(AREA_SIZE));
        assert_eq!(SEARCH.len(), pixels(SEARCH_SIZE));
    }
}

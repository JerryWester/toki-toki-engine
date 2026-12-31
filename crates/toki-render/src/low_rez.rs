//! The smaller pictures that some effects are drawn into, which makes them soft.
//!
//! Materials with `LowRez` go into a picture of half the screen's size, and
//! those with `LowRezSmoke` into one of a quarter that is blurred afterwards.
//! Both are laid over the scene once all other effects are drawn. From the
//! tasks "Low Rez", "Low Rez Smoke", "LowRezBlur" and "LowRezComposite"
//! (`GameRenderPassTasks.cpp` in `dbxv2_slop_decomp`) and the techniques they
//! run.
//!
//! Alpha in these pictures is how much of the scene still shows through, so
//! they start at black with alpha 1, and [`MaterialState::low_rez`] picks the
//! blending that keeps it.
//!
//! [`MaterialState::low_rez`]: crate::game_shader::MaterialState::low_rez

use crate::post::SCENE_FORMAT;
use crate::{DEPTH_FORMAT, begin_main_pass};

/// Which picture a material is drawn into, in the order in which they are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SubScene {
    /// The shadow map. Models for it are not seen themselves.
    Shadow,
    /// The scene itself.
    Main,
    /// Half the screen's size (`LowRez`).
    LowRez,
    /// A quarter of the screen's size, blurred (`LowRezSmoke`).
    LowRezSmoke,
}

struct Picture {
    color: wgpu::TextureView,
    glare: wgpu::TextureView,
    depth: wgpu::TextureView,
}

struct Targets {
    half: Picture,
    smoke: Picture,
    /// The colour of `smoke` after the blur. Its glow factors are not blurred.
    blurred: wgpu::TextureView,
    depth_source: wgpu::BindGroup,
    blur_source: wgpu::BindGroup,
    merge_source: wgpu::BindGroup,
}

/// The pictures and the steps between them.
pub struct LowRezPass {
    depth_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    merge_pipeline: wgpu::RenderPipeline,
    sampler: wgpu::Sampler,
    targets: Targets,
}

/// A side of the screen in a picture that is `1 / 2^halvings` as large
/// (`GetScreenSizeByMode`).
fn shrunk(size: u32, halvings: u32) -> u32 {
    (size >> halvings).max(1)
}

impl LowRezPass {
    /// `depth` is the scene's depth buffer, without stencil. It needs
    /// `TEXTURE_BINDING` usage.
    pub fn new(device: &wgpu::Device, width: u32, height: u32, depth: &wgpu::TextureView) -> Self {
        let shader = device.create_shader_module(wgpu::include_wgsl!("shaders/low_rez.wgsl"));
        let pipeline =
            |label, entry, targets: &[Option<wgpu::ColorTargetState>], writes_depth: bool| {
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
                        targets,
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: writes_depth.then(|| wgpu::DepthStencilState {
                        format: DEPTH_FORMAT,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(wgpu::CompareFunction::Always),
                        stencil: wgpu::StencilState::default(),
                        bias: wgpu::DepthBiasState::default(),
                    }),
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };
        let target = |blend, write_mask| {
            Some(wgpu::ColorTargetState {
                format: SCENE_FORMAT,
                blend,
                write_mask,
            })
        };
        let untouched = target(None, wgpu::ColorWrites::empty());
        let over = |color| wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: color,
            operation: wgpu::BlendOperation::Add,
        };
        let merged = target(
            Some(wgpu::BlendState {
                color: over(wgpu::BlendFactor::SrcAlpha),
                alpha: over(wgpu::BlendFactor::SrcAlpha),
            }),
            wgpu::ColorWrites::COLOR,
        );
        let depth_pipeline = pipeline(
            "low-rez-depth",
            "fs_depth",
            &[untouched.clone(), untouched],
            true,
        );
        let blur_pipeline = pipeline(
            "low-rez-blur",
            "fs_blur",
            &[target(None, wgpu::ColorWrites::ALL)],
            false,
        );
        let merge_pipeline = pipeline(
            "low-rez-merge",
            "fs_merge",
            &[merged.clone(), merged],
            false,
        );
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("low-rez-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let targets = build_targets(
            device,
            [&depth_pipeline, &blur_pipeline, &merge_pipeline],
            &sampler,
            (width, height),
            depth,
        );
        Self {
            depth_pipeline,
            blur_pipeline,
            merge_pipeline,
            sampler,
            targets,
        }
    }

    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        depth: &wgpu::TextureView,
    ) {
        self.targets = build_targets(
            device,
            [
                &self.depth_pipeline,
                &self.blur_pipeline,
                &self.merge_pipeline,
            ],
            &self.sampler,
            (width, height),
            depth,
        );
    }

    /// Lays both pictures over the scene and its glow factors. `draw` draws the
    /// effects of one picture; the scene's depth is already in place for it.
    pub fn draw(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        scene_color: &wgpu::TextureView,
        scene_glare: &wgpu::TextureView,
        mut draw: impl FnMut(&mut wgpu::RenderPass, SubScene),
    ) {
        let t = &self.targets;
        for (sub_scene, picture) in [
            (SubScene::LowRez, &t.half),
            (SubScene::LowRezSmoke, &t.smoke),
        ] {
            let mut pass = begin_main_pass(
                encoder,
                &picture.color,
                &picture.glare,
                &picture.depth,
                Some(wgpu::Color::BLACK),
            );
            pass.set_pipeline(&self.depth_pipeline);
            pass.set_bind_group(0, &t.depth_source, &[]);
            pass.draw(0..3, 0..1);
            draw(&mut pass, sub_scene);
        }
        let mut step = |label, targets: &[&wgpu::TextureView], pipeline, source| {
            let attachments: Vec<_> = targets
                .iter()
                .map(|&view| {
                    Some(wgpu::RenderPassColorAttachment {
                        view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })
                })
                .collect();
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(label),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, source, &[]);
            pass.draw(0..3, 0..1);
        };
        step(
            "low-rez-blur",
            &[&t.blurred],
            &self.blur_pipeline,
            &t.blur_source,
        );
        step(
            "low-rez-merge",
            &[scene_color, scene_glare],
            &self.merge_pipeline,
            &t.merge_source,
        );
    }
}

fn build_targets(
    device: &wgpu::Device,
    [depth_pipeline, blur_pipeline, merge_pipeline]: [&wgpu::RenderPipeline; 3],
    sampler: &wgpu::Sampler,
    (width, height): (u32, u32),
    depth: &wgpu::TextureView,
) -> Targets {
    let texture = |label, format, halvings| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: shrunk(width, halvings),
                    height: shrunk(height, halvings),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    };
    let picture = |halvings| Picture {
        color: texture("low-rez-color", SCENE_FORMAT, halvings),
        glare: texture("low-rez-glare", SCENE_FORMAT, halvings),
        depth: texture("low-rez-depth", DEPTH_FORMAT, halvings),
    };
    let half = picture(1);
    let smoke = picture(2);
    let blurred = texture("low-rez-blurred", SCENE_FORMAT, 2);
    let source = |label, pipeline: &wgpu::RenderPipeline, views: &[&wgpu::TextureView], sampled| {
        let mut resources: Vec<_> = views
            .iter()
            .map(|&view| wgpu::BindingResource::TextureView(view))
            .collect();
        if sampled {
            resources.push(wgpu::BindingResource::Sampler(sampler));
        }
        let entries: Vec<_> = (0..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        })
    };
    Targets {
        depth_source: source("low-rez-depth", depth_pipeline, &[depth], false),
        blur_source: source("low-rez-blur", blur_pipeline, &[&smoke.color], true),
        merge_source: source(
            "low-rez-merge",
            merge_pipeline,
            &[&half.color, &blurred, &half.glare, &smoke.glare],
            true,
        ),
        half,
        smoke,
        blurred,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_never_shrink_to_nothing() {
        assert_eq!((shrunk(1920, 1), shrunk(1080, 2)), (960, 270));
        assert_eq!((shrunk(1, 1), shrunk(3, 2)), (1, 1));
    }
}

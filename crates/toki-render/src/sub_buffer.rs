//! Character sub-buffer state & BAC Type `0x17` (`TRANSPARENCY_2`) vanish slicing.
//!
//! Translates the game's character sub-buffer pipeline (`Chara::SetSubBufferFlags`,
//! `Scene::ApplyCharaSubBufferDrawParam`, `taskProcCharaSubBufferColor`, and
//! `taskProcMergeCharaSubBufferTransparent` in `dbxv2_slop_decomp`):
//!
//! - **Shader constants** (read directly by translated `TOON_UNIF_*` shaders):
//!   - `g_mWV_VS_padding.x` (`VS c0x23`): `ToonFlags` bitmask
//!   - `g_vColor4_PS` (`PS c0x62`): tint RGBA + translucent alpha
//!   - `g_vParam8_PS` (`PS c0x76`): `[desat, fresnel_scale, fresnel_power, 1.0]`
//!   - `g_vParam9_PS` (`PS c0x77`): `[hide_x, hide_y, show_x, show_y]` scanline discard
//!   - `g_vParam10_PS` (`PS c0x78`): `[skew_x, skew_y, stripe_period, stripe_dim]`
//! - **Opaque scanline slicing (`flags = 2` / `3`)**: drawn directly in the main pass with
//!   `ToonFlags` bit 4 (`1 << 4`) enabling per-pixel scanline discard.
//! - **Translucent sub-buffer (`flags = 1` / `4`)**: drawn with `ToonFlags` bit 3 (`1 << 3`,
//!   `FLAG_TRANSLUCENT`) into [`CharaSubBufferPass`], then alpha-composited over the scene so
//!   internal overlapping limbs never double-blend. Mode 1 goes over the solid scene, before
//!   water and effects (`Merge CharaSubBuffer Transparent`); mode 4 after the effects
//!   and their lights (`MergeCharaSubBuffer Final`). Both fill the depth buffer before water
//!   and effects. The glow factors (`Mrt Scene`) take the same way, and are laid over with
//!   their own alpha (`COPY_COLOR_DEPTH_R32F_MRT`, `COPY_COLOR_KD_R32F_MRT`).
//!
//! The values come from [`toki_sim::sub_buffer`], which runs the BAC items.

use glam::Vec4;
use toki_sim::CharaSubBuffer;

use crate::post::SCENE_FORMAT;

/// `ToonFlags` bitmask constants (`Chara::SetSubBufferFlags`, `Chara.cpp` `0x1402895e0`).
pub mod toon_flags {
    /// The shader recolours the toon ramp with `g_vColor7_PS` to `g_vColor11_PS`, which leave it
    /// as it is where nobody chose colours (`ModelResourceBase::SetDefaultToonFlags`).
    pub const FLAG_CUSTOM_COLOR: u32 = 1 << 0;
    /// Translucent sub-buffer mode (`CharaAttach::BuildMaterialGroups` routes to `GROUP_SUB_COLOR`).
    pub const FLAG_TRANSLUCENT: u32 = 1 << 3;
    /// Screen-space scanline pixel discard (`g_vParam9_PS` / `g_vParam10_PS`).
    pub const FLAG_SCANLINE_DISCARD: u32 = 1 << 4;
    /// Desaturation + RGB tint (`g_vParam8_PS.x`, `g_vColor4_PS.rgb`).
    pub const FLAG_TINT_DESAT: u32 = 1 << 5;
    /// Fresnel additive rim glow (`g_vParam8_PS.yz`, `g_vColor4_PS`).
    pub const FLAG_FRESNEL: u32 = 1 << 6;
    /// Alternating horizontal stripe dimming (`g_vParam10_PS.zw`).
    pub const FLAG_STRIPE_DIM: u32 = 1 << 7;

    /// `Chara::SetSubBufferFlags` (`type == 1` or `type == 4`): `0x68`.
    pub const TYPE_TRANSLUCENT: u32 = FLAG_TRANSLUCENT | FLAG_TINT_DESAT | FLAG_FRESNEL;
    /// `Chara::SetSubBufferFlags` (`type == 2`): `0x73`.
    pub const TYPE_SCANLINE: u32 =
        FLAG_CUSTOM_COLOR | (1 << 1) | FLAG_SCANLINE_DISCARD | FLAG_TINT_DESAT | FLAG_FRESNEL;
    /// `Chara::SetSubBufferFlags` (`type == 3`): `0xF3`.
    pub const TYPE_SCANLINE_STRIPE: u32 = TYPE_SCANLINE | FLAG_STRIPE_DIM;
}

/// Shader constants uploaded for a character's active sub-buffer effect.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CharaSubBufferParams {
    /// `g_mWV_VS_padding.x` (`ToonFlags` bitmask; `0` = normal opaque rendering).
    pub toon_flags: u32,
    /// `g_vColor4_PS` (`[R, G, B, A]`).
    pub tint: Vec4,
    /// `g_vParam8_PS` (`[desat, rim_scale, rim_power, 1.0]`).
    pub fresnel: Vec4,
    /// `g_vParam9_PS` (`[hide_x, hide_y, show_x, show_y]`).
    pub slice: Vec4,
    /// `g_vParam10_PS` (`[skew_x, skew_y, stripe_period, stripe_dim]`).
    pub skew_stripe: Vec4,
    /// Goes over the scene after the effects, not before the water.
    pub merges_last: bool,
}

impl Default for CharaSubBufferParams {
    fn default() -> Self {
        Self {
            toon_flags: 0,
            tint: Vec4::ONE,
            fresnel: Vec4::new(0.0, 0.0, 1.0, 1.0),
            merges_last: false,
            // `CharaSubBufferDrawParam`'s constructor, but for a stripe
            // period of 1, not 0, so that no shader divides by zero.
            slice: Vec4::ONE,
            skew_stripe: Vec4::new(1.0, 0.0, 1.0, 1.0),
        }
    }
}

impl CharaSubBufferParams {
    /// Maps a BAC Type `0x17` `flags` / `Chara::SetSubBufferFlags` mode to its `ToonFlags` bitmask.
    pub const fn toon_flags_for_mode(mode: u8) -> u32 {
        match mode {
            1 | 4 => toon_flags::TYPE_TRANSLUCENT,
            2 => toon_flags::TYPE_SCANLINE,
            3 => toon_flags::TYPE_SCANLINE_STRIPE,
            _ => 0,
        }
    }

    pub const fn is_active(&self) -> bool {
        self.toon_flags != 0
    }

    /// True when the character draws into the offscreen translucent sub-buffer
    /// (`CharaAttach::BuildMaterialGroups` checks `flags.bits[3]`).
    pub const fn is_translucent(&self) -> bool {
        (self.toon_flags & toon_flags::FLAG_TRANSLUCENT) != 0
    }
}

impl From<&CharaSubBuffer> for CharaSubBufferParams {
    /// `Scene::ApplyCharaSubBufferDrawParam`: each mode only uploads the
    /// constants it reads. Periods and the rim's exponent are kept off zero,
    /// where WGSL and the game's shaders could disagree.
    fn from(s: &CharaSubBuffer) -> Self {
        let toon_flags = Self::toon_flags_for_mode(s.mode);
        let mut params = Self::default();
        if toon_flags == 0 {
            return params;
        }
        let v = &s.values;
        params.toon_flags = toon_flags;
        params.merges_last = s.mode == 4;
        params.tint = Vec4::from(v.tint);
        let [desaturation, rim_scale, rim_power] = v.fresnel;
        params.fresnel = Vec4::new(desaturation, rim_scale, rim_power.max(0.001), 1.0);
        if toon_flags & toon_flags::FLAG_SCANLINE_DISCARD != 0 {
            let [hide_x, hide_y, show_x, show_y] = v.slice.map(|v| v.max(0.0));
            params.slice = Vec4::new(
                hide_x,
                hide_y,
                show_x.max(1.0 - hide_x),
                show_y.max(1.0 - hide_y),
            );
            params.skew_stripe = Vec4::new(v.skew[0], v.skew[1], v.stripe[0].max(1.0), v.stripe[1]);
        }
        params
    }
}

/// Offscreen character sub-buffer and fullscreen alpha-composite pass
/// (`taskProcCharaSubBufferColor` + `taskProcMergeCharaSubBufferTransparent`).
pub struct CharaSubBufferPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    /// One for each [`CharaSubBufferParams::merges_last`].
    targets: [SubTarget; 2],
}

/// The pictures see-through fighters are drawn into.
struct SubTarget {
    color: wgpu::TextureView,
    /// Glow factors, like `Mrt Scene`.
    glare: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

impl CharaSubBufferPass {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("chara-sub-buffer-bgl"),
            entries: &[0, 1].map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }),
        });
        let shader =
            device.create_shader_module(wgpu::include_wgsl!("shaders/sub_buffer_merge.wgsl"));
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("chara-sub-buffer-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("chara-sub-buffer-merge"),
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
                // The task sets one blend for the scene and the glow factors.
                targets: &[(); 2].map(|()| {
                    Some(wgpu::ColorTargetState {
                        format: SCENE_FORMAT,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::SrcAlpha,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::Zero,
                                dst_factor: wgpu::BlendFactor::One,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })
                }),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let targets = [(); 2].map(|()| create_sub_target(device, &layout, width, height));
        Self {
            pipeline,
            layout,
            targets,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        self.targets = [(); 2].map(|()| create_sub_target(device, &self.layout, width, height));
    }

    /// Begins rendering translucent characters into the sub-buffer cleared to transparent black,
    /// testing against `depth` so solid stage geometry occludes them and limbs depth-sort cleanly.
    pub fn begin_capture<'e>(
        &'e self,
        encoder: &'e mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
        merges_last: bool,
    ) -> wgpu::RenderPass<'e> {
        let target = &self.targets[usize::from(merges_last)];
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("chara-sub-buffer-color"),
            color_attachments: &[&target.color, &target.glare].map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })
            }),
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                // Tags the fighter's pixels, so that stage lights skip them.
                stencil_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }

    /// Alpha-composites the rendered sub-buffer over the scene and its glow factors.
    pub fn merge(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        scene_color: &wgpu::TextureView,
        scene_glare: &wgpu::TextureView,
        merges_last: bool,
    ) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("chara-sub-buffer-merge-pass"),
            color_attachments: &[scene_color, scene_glare].map(|view| {
                Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })
            }),
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.targets[usize::from(merges_last)].bind_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

fn create_sub_target(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    width: u32,
    height: u32,
) -> SubTarget {
    let [color, glare] = ["chara-sub-buffer-color", "chara-sub-buffer-glare"].map(|label| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width: width.max(1),
                    height: height.max(1),
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: SCENE_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default())
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("chara-sub-buffer-bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&color),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&glare),
            },
        ],
    });
    SubTarget {
        color,
        glare,
        bind_group,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_sim::sub_buffer::SubBufferValues;

    fn params(mode: u8) -> CharaSubBufferParams {
        let values = SubBufferValues {
            slice: [0.0, 10.0, 1.0, 4.0],
            skew: [2.0, 1.0],
            stripe: [3.0, 0.5],
            tint: [1.0, 1.0, 1.0, 0.5],
            fresnel: [0.0; 3],
        };
        CharaSubBufferParams::from(&CharaSubBuffer { mode, values })
    }

    #[test]
    fn see_through_modes_leave_the_slices_alone() {
        for mode in [1, 4] {
            let p = params(mode);
            assert!(p.is_translucent());
            assert_eq!(p.merges_last, mode == 4);
            assert_eq!(p.tint.w, 0.5);
            assert_eq!(p.slice, CharaSubBufferParams::default().slice);
            assert!(p.fresnel.z > 0.0);
        }
    }

    #[test]
    fn slicing_modes_upload_the_slices_and_draw_solid() {
        for mode in [2, 3] {
            let p = params(mode);
            assert!(!p.is_translucent());
            assert_eq!(p.slice, Vec4::new(0.0, 10.0, 1.0, 4.0));
            assert_eq!(p.skew_stripe, Vec4::new(2.0, 1.0, 3.0, 0.5));
        }
        assert_eq!(params(0), CharaSubBufferParams::default());
    }
}

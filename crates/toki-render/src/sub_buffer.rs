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
//!   internal overlapping limbs never double-blend.

use std::collections::HashMap;

use glam::{Vec3, Vec4};
use toki_formats::bac::BacTransparency2;
use toki_sim::BattleWorld;

use crate::post::SCENE_FORMAT;

/// `ToonFlags` bitmask constants (`Chara::SetSubBufferFlags`, `Chara.cpp` `0x1402895e0`).
pub mod toon_flags {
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
        (1 << 0) | (1 << 1) | FLAG_SCANLINE_DISCARD | FLAG_TINT_DESAT | FLAG_FRESNEL;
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
}

impl Default for CharaSubBufferParams {
    fn default() -> Self {
        Self {
            toon_flags: 0,
            tint: Vec4::ONE,
            fresnel: Vec4::new(0.0, 0.0, 1.0, 1.0),
            // Non-zero period `(1, 1)` avoids integer division by zero in `TOON_UNIF_*`.
            slice: Vec4::new(0.0, 0.0, 1.0, 1.0),
            skew_stripe: Vec4::new(0.0, 1.0, 1.0, 1.0),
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

/// Interpolatable parameter payload of a BAC Type `0x17` item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubBufferValues {
    pub slice: Vec4,
    pub skew: [f32; 2],
    pub tint: Vec4,
    pub fresnel: Vec3,
    pub unk30: f32,
}

impl Default for SubBufferValues {
    fn default() -> Self {
        Self {
            slice: Vec4::new(0.0, 0.0, 1.0, 1.0),
            skew: [0.0, 1.0],
            tint: Vec4::ONE,
            fresnel: Vec3::new(0.0, 0.0, 1.0),
            unk30: 0.0,
        }
    }
}

impl SubBufferValues {
    pub fn from_item(item: &BacTransparency2) -> Self {
        Self {
            slice: Vec4::new(
                f32::from(item.hide_x),
                f32::from(item.hide_y),
                f32::from(item.show_x),
                f32::from(item.show_y),
            ),
            skew: [f32::from(item.skew_x), f32::from(item.skew_y)],
            tint: Vec4::from(item.tint),
            fresnel: Vec3::from(item.fresnel),
            unk30: item.unk30,
        }
    }

    fn lerp_toward(self, target: Self, t: f32) -> Self {
        Self {
            slice: self.slice.lerp(target.slice, t),
            // Skew is converted to integer in the shader (`vec2<u32>(g_vParam10_PS.xy)`),
            // so adopt the target item's integer skew directly.
            skew: target.skew,
            tint: self.tint.lerp(target.tint, t),
            fresnel: self.fresnel.lerp(target.fresnel, t),
            unk30: self.unk30 + (target.unk30 - self.unk30) * t,
        }
    }
}

/// Evaluated BAC Type `0x17` state for one fighter at a given action frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CharaSubBufferState {
    pub mode: u8,
    pub values: SubBufferValues,
}

impl CharaSubBufferState {
    /// Converts this state to GPU shader constants, sanitizing periods and exponents
    /// so `TOON_UNIF_*` never divides by zero or produces `NaN`.
    pub fn to_params(self) -> CharaSubBufferParams {
        let toon_flags = CharaSubBufferParams::toon_flags_for_mode(self.mode);
        if toon_flags == 0 {
            return CharaSubBufferParams::default();
        }
        let hide_x = self.values.slice.x.max(0.0);
        let hide_y = self.values.slice.y.max(0.0);
        let mut show_x = self.values.slice.z.max(0.0);
        let mut show_y = self.values.slice.w.max(0.0);
        if hide_x + show_x < 1.0 {
            show_x = 1.0 - hide_x;
        }
        if hide_y + show_y < 1.0 {
            show_y = 1.0 - hide_y;
        }
        let stripe_period = if self.mode == 3 { 2.0 } else { 1.0 };
        let stripe_dim = if self.mode == 3 {
            self.values.unk30.clamp(0.0, 1.0)
        } else {
            1.0
        };
        CharaSubBufferParams {
            toon_flags,
            tint: self.values.tint,
            // Clamp Fresnel exponent away from 0 (`log2(0) * 0 = NaN` in IEEE 754).
            fresnel: Vec4::new(
                self.values.fresnel.x,
                self.values.fresnel.y,
                self.values.fresnel.z.max(0.001),
                1.0,
            ),
            slice: Vec4::new(hide_x, hide_y, show_x, show_y),
            skew_stripe: Vec4::new(
                self.values.skew[0].max(0.0),
                self.values.skew[1].max(0.0),
                stripe_period,
                stripe_dim,
            ),
        }
    }
}

/// Deterministically evaluates a BAC entry's Type `0x17` (`TRANSPARENCY_2`) track at `frame`.
///
/// Each item either sets baseline values & disables the sub-buffer (`flags == 0`) or
/// activates `mode = item.flags` and linearly interpolates from the preceding state to the
/// item's target values over `duration` frames (`t = (frame - start + 1) / duration`).
pub fn evaluate_transparency2(
    initial: Option<CharaSubBufferState>,
    items: &[BacTransparency2],
    frame: i32,
) -> CharaSubBufferState {
    let mut state = initial.unwrap_or_default();
    for item in items {
        let start = item.hdr.start_time as i32;
        if frame < start {
            continue;
        }
        let target = SubBufferValues::from_item(item);
        if item.flags == 0 {
            state.mode = 0;
            state.values = target;
            continue;
        }
        state.mode = item.flags;
        let dur = item.hdr.duration as i32;
        if dur <= 1 || frame >= item.hdr.end_time() {
            state.values = target;
        } else {
            let t = ((frame - start + 1) as f32 / dur as f32).clamp(0.0, 1.0);
            state.values = state.values.lerp_toward(target, t);
        }
    }
    state
}

#[derive(Debug, Clone, Copy)]
struct WatchedChara {
    action_id: i32,
    last_frame: i32,
    entry_initial: CharaSubBufferState,
    current: CharaSubBufferState,
}

impl Default for WatchedChara {
    fn default() -> Self {
        Self {
            action_id: -1,
            last_frame: -1,
            entry_initial: CharaSubBufferState::default(),
            current: CharaSubBufferState::default(),
        }
    }
}

/// Rollback-safe render-side observer that evaluates active BAC Type `0x17` items
/// for every fighter in [`BattleWorld`] without mutating simulation state.
#[derive(Default)]
pub struct CharaTransparencyObserver {
    last_tick: Option<u64>,
    watched: HashMap<u32, WatchedChara>,
}

impl CharaTransparencyObserver {
    pub fn reset(&mut self) {
        self.last_tick = None;
        self.watched.clear();
    }

    pub fn observe(&mut self, world: &BattleWorld) {
        let tick = world.tick;
        let rolled_back = self.last_tick.is_some_and(|prev| tick < prev);
        self.last_tick = Some(tick);

        for fighter in &world.fighters {
            let action_id = fighter.mob_action.action_id();
            let frame = fighter.mob_action.raw_frame();
            let items = fighter
                .mob_action
                .entry()
                .map(|e| e.transparency2())
                .unwrap_or(&[]);

            let w = self.watched.entry(fighter.id).or_default();
            if items.is_empty() {
                // Entering an action with no Type 0x17 items clears sub-buffer state
                // (`Mob::ChangeState` -> `m_body4d8->vf134()`).
                w.action_id = action_id;
                w.last_frame = frame;
                w.entry_initial = CharaSubBufferState::default();
                w.current = CharaSubBufferState::default();
                continue;
            }

            if w.action_id != action_id {
                // Carry over active state into follow-up vanish-cancel entries (e.g. CMN 710 -> 711)
                // unless this transition came from a rollback.
                w.entry_initial = if !rolled_back && w.current.mode != 0 {
                    w.current
                } else {
                    CharaSubBufferState::default()
                };
                w.action_id = action_id;
            } else if frame < w.last_frame && !rolled_back {
                // Same action restarted cleanly from frame 0.
                w.entry_initial = CharaSubBufferState::default();
            }

            w.current = evaluate_transparency2(Some(w.entry_initial), items, frame);
            w.last_frame = frame;
        }
    }

    pub fn params(&self, fighter_id: u32) -> CharaSubBufferParams {
        self.watched
            .get(&fighter_id)
            .map(|w| w.current.to_params())
            .unwrap_or_default()
    }
}

/// Offscreen character sub-buffer and fullscreen alpha-composite pass
/// (`taskProcCharaSubBufferColor` + `taskProcMergeCharaSubBufferTransparent`).
pub struct CharaSubBufferPass {
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    color_view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

impl CharaSubBufferPass {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("chara-sub-buffer-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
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
                targets: &[Some(wgpu::ColorTargetState {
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
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        let (color_view, bind_group) = create_sub_target(device, &layout, width, height);
        Self {
            pipeline,
            layout,
            color_view,
            bind_group,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        (self.color_view, self.bind_group) = create_sub_target(device, &self.layout, width, height);
    }

    /// Begins rendering translucent characters into the sub-buffer cleared to transparent black,
    /// testing against `depth` so solid stage geometry occludes them and limbs depth-sort cleanly.
    pub fn begin_capture<'e>(
        &'e self,
        encoder: &'e mut wgpu::CommandEncoder,
        depth: &wgpu::TextureView,
    ) -> wgpu::RenderPass<'e> {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("chara-sub-buffer-color"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &self.color_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
                depth_slice: None,
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        })
    }

    /// Alpha-composites the rendered sub-buffer over `scene_color`.
    pub fn merge(&self, encoder: &mut wgpu::CommandEncoder, scene_color: &wgpu::TextureView) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("chara-sub-buffer-merge-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: scene_color,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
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
    }
}

fn create_sub_target(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    width: u32,
    height: u32,
) -> (wgpu::TextureView, wgpu::BindGroup) {
    let view = device
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("chara-sub-buffer-texture"),
            size: wgpu::Extent3d {
                width: width.max(1),
                height: height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCENE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
        .create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("chara-sub-buffer-bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&view),
        }],
    });
    (view, bind_group)
}

#[cfg(test)]
mod tests {
    use super::*;
    use toki_formats::bac::BacItemHeader;

    fn item(
        start: i16,
        dur: i16,
        flags: u8,
        hide: (u8, u8),
        show: (u8, u16),
        skew: (u8, u8),
        alpha: f32,
    ) -> BacTransparency2 {
        BacTransparency2 {
            hdr: BacItemHeader {
                start_time: start,
                duration: dur,
                unk04: 0,
                cond_flags: 0,
            },
            flags,
            hide_x: hide.0,
            hide_y: hide.1,
            show_x: show.0,
            show_y: show.1,
            skew_x: skew.0,
            skew_y: skew.1,
            unk10: 0,
            tint: [1.0, 1.0, 1.0, alpha],
            fresnel: [0.0, 0.0, 0.001],
            unk30: 0.0,
            unk34: [0.0; 3],
        }
    }

    #[test]
    fn step_vanish_cmn700_interpolates_horizontally() {
        // Real CMN.bac entry 700 (Step Vanish) Type 0x17 track.
        let items = [
            item(0, 1, 0, (0, 2), (1, 30), (0, 1), 1.0),
            item(1, 8, 2, (0, 10), (1, 4), (0, 1), 1.0),
            item(35, 1, 2, (0, 10), (1, 4), (0, 1), 1.0),
            item(36, 17, 2, (0, 0), (1, 30), (0, 1), 1.0),
        ];

        // Frame 0: baseline set with flags=0 (not active yet).
        let s0 = evaluate_transparency2(None, &items, 0);
        assert_eq!(s0.mode, 0);
        assert!(!s0.to_params().is_active());

        // Frame 4: halfway through 1+8 (t = 4/8 = 0.5) -> hide_y = 6.0, show_y = 17.0.
        let s4 = evaluate_transparency2(None, &items, 4);
        assert_eq!(s4.mode, 2);
        let p4 = s4.to_params();
        assert_eq!(p4.toon_flags, toon_flags::TYPE_SCANLINE);
        assert!(!p4.is_translucent());
        assert!((p4.slice - Vec4::new(0.0, 6.0, 1.0, 17.0)).length() < 1e-5);

        // Frame 8: end of fade-out -> hide_y = 10.0, show_y = 4.0.
        let p8 = evaluate_transparency2(None, &items, 8).to_params();
        assert!((p8.slice - Vec4::new(0.0, 10.0, 1.0, 4.0)).length() < 1e-5);

        // Frame 52: end of reappear (36+17) -> hide_y = 0.0, show_y = 30.0.
        let p52 = evaluate_transparency2(None, &items, 52).to_params();
        assert!((p52.slice - Vec4::new(0.0, 0.0, 1.0, 30.0)).length() < 1e-5);
    }

    #[test]
    fn z_vanish_cmn701_snaps_dur1_and_fades_vertical_slices() {
        // Real CMN.bac entry 701 (Z-Vanish).
        let items = [
            item(5, 1, 2, (2, 0), (4, 1), (0, 1), 1.0),
            item(6, 7, 2, (0, 0), (4, 1), (0, 1), 1.0),
        ];

        assert!(
            !evaluate_transparency2(None, &items, 4)
                .to_params()
                .is_active()
        );
        let p5 = evaluate_transparency2(None, &items, 5).to_params();
        assert_eq!(p5.toon_flags, toon_flags::TYPE_SCANLINE);
        assert!((p5.slice - Vec4::new(2.0, 0.0, 4.0, 1.0)).length() < 1e-5);

        // Frame 12 (end of 6+7): back to solid (hide_x = 0).
        let p12 = evaluate_transparency2(None, &items, 12).to_params();
        assert!((p12.slice - Vec4::new(0.0, 0.0, 4.0, 1.0)).length() < 1e-5);
    }

    #[test]
    fn evade_vanish_cmn260_turns_off_at_final_flags0() {
        let items = [
            item(0, 7, 0, (0, 4), (1, 2), (1, 1), 1.0),
            item(7, 4, 2, (0, 4), (1, 2), (1, 1), 0.75),
            item(11, 3, 2, (0, 1), (1, 2), (1, 1), 1.0),
            item(14, 1, 0, (0, 0), (1, 1), (0, 1), 1.0),
        ];

        assert!(
            !evaluate_transparency2(None, &items, 6)
                .to_params()
                .is_active()
        );
        let p8 = evaluate_transparency2(None, &items, 8).to_params();
        assert!(p8.is_active());
        assert_eq!(p8.skew_stripe.x, 1.0);
        assert!(
            !evaluate_transparency2(None, &items, 14)
                .to_params()
                .is_active()
        );
    }

    #[test]
    fn translucent_mode_sets_flag_translucent_and_guards_zero_period() {
        let items = [item(0, 1, 1, (0, 0), (0, 0), (0, 0), 0.5)];
        let p = evaluate_transparency2(None, &items, 0).to_params();
        assert!(p.is_translucent());
        assert_eq!(p.toon_flags, toon_flags::TYPE_TRANSLUCENT);
        assert_eq!(p.tint.w, 0.5);
        assert!(p.slice.x + p.slice.z >= 1.0);
        assert!(p.slice.y + p.slice.w >= 1.0);
        assert!(p.fresnel.z >= 0.001);
    }
}

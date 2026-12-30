//! Battle HUD: the fighters' health, ki and stamina, and the player's skills
//! while the skill button is held, as plain text.
//!
//! A stand-in for the text of the game's `HudCockpit`, drawn over the finished
//! frame with the letters of [`crate::hud_font`]. With the game's art the
//! numbers sit on the bars of [`crate::gauge`]; without it they stand alone.

use std::ops::Range;

use bytemuck::{Pod, Zeroable};
use toki_sim::input::{buttons, pad};
use toki_sim::pad::{Action, Press};
use toki_sim::{BattleWorld, ButtonMap, Fighter, HEALTH_SHOWN};

use crate::hud_font::{ATLAS_SIZE, CAPITALS, HudFont};

/// The font size of the skills' names, in pixels of the game's layout.
pub const NAME_SIZE: f32 = 20.3;
/// The font size of the numbers, which the game does not show.
pub const NUMBER_SIZE: f32 = 16.0;
/// From one line to the next, for a font size of 1.
const LINE_HEIGHT: f32 = 1.2;
/// Pixels of the layout between the text and the edges of the screen.
const MARGIN: f32 = 12.0;

/// Room for this many characters at first; the buffer grows when needed.
const INITIAL_GLYPHS: usize = 256;

const ATLAS_EXTENT: wgpu::Extent3d = wgpu::Extent3d {
    width: ATLAS_SIZE,
    height: ATLAS_SIZE,
    depth_or_array_layers: 1,
};

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct HudUniform {
    screen: [f32; 4],
}

/// One letter, or its halo, as the vertex shader reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct Glyph {
    /// Left, top, width and height in pixels of the screen.
    place: [f32; 4],
    /// The same in the texture.
    cell: [f32; 4],
    color: [f32; 4],
    /// Which channel of the texture has the shape: letters, then halos.
    channel: [f32; 2],
}

/// A letter to draw. Its place is on the line that it stands on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    c: char,
    /// The font size in pixels.
    size: u32,
    x: f32,
    y: f32,
    color: [f32; 4],
    has_outline: bool,
    /// How much narrower than the font it is.
    squeeze: f32,
}

/// The screen that the game's layouts are made for.
pub const LAYOUT_WIDTH: f32 = 1280.0;
pub(crate) const LAYOUT_HEIGHT: f32 = 720.0;

/// The side of the screen that a part of the layout keeps to when the screen
/// is wider than the layout. `Center` keeps to the middle of taller ones too,
/// and `Top` to their upper edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Center,
    Top,
}

/// Which end of a line its place is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Where a block of text sits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HudPlace {
    TopLeft,
    TopRight,
    BottomRight,
    /// Pixels of the game's layout. `y` is the middle of the first line.
    Layout {
        side: Side,
        x: f32,
        y: f32,
        align: Align,
    },
}

/// Pixels of a screen of this size for one of the game's layout.
pub fn layout_scale((width, height): (u32, u32)) -> f32 {
    (width as f32 / LAYOUT_WIDTH).min(height as f32 / LAYOUT_HEIGHT)
}

/// A place in the game's layout, on a screen of this size.
pub fn to_screen([x, y]: [f32; 2], side: Side, size: (u32, u32)) -> [f32; 2] {
    let scale = layout_scale(size);
    let spare = [
        size.0 as f32 - LAYOUT_WIDTH * scale,
        size.1 as f32 - LAYOUT_HEIGHT * scale,
    ];
    let [left, top] = match side {
        Side::Left => [0.0, 0.0],
        Side::Right => [spare[0], 0.0],
        Side::Center => spare.map(|s| s / 2.0),
        Side::Top => [spare[0] / 2.0, 0.0],
    };
    [left + x * scale, top + y * scale]
}

/// Where the player's numbers go, and where the target's go.
const PLAYER_PLACE: HudPlace = HudPlace::TopLeft;
const TARGET_PLACE: HudPlace = HudPlace::TopRight;
/// Where the player's skills go.
const SKILL_PLACE: HudPlace = HudPlace::BottomRight;

/// The buttons of the skill menu from the top, with the skill slot each one
/// uses, and the one it uses while the ultimate button is held too.
pub(crate) const SKILL_BUTTONS: [(Action, usize, usize); 4] = [
    (Action::Heavy, 1, 5),
    (Action::Light, 0, 4),
    (Action::KiBlast, 2, 8),
    (Action::Jump, 3, 6),
];

/// A block of lines in one place.
#[derive(Debug, Clone, PartialEq)]
pub struct HudText {
    pub place: HudPlace,
    pub lines: Vec<String>,
    /// The font size, in pixels of the game's layout.
    pub size: f32,
    /// As the game writes its colours (sRGB), and alpha.
    pub color: [f32; 4],
    /// Black, around the letters.
    pub has_outline: bool,
    /// Longer lines are squeezed to this many pixels of the layout.
    pub max_width: Option<f32>,
    /// Another colour for these letters of each line.
    pub accent: Option<(Range<usize>, [f32; 4])>,
}

pub const WHITE: [f32; 4] = [1.0; 4];

/// The numbers of the fighter `player`, and of its target while it has one.
pub fn battle_text(world: &BattleWorld, player: usize) -> Vec<HudText> {
    let block = |index: usize, place| {
        let fighter = world.fighters.get(index)?;
        Some(HudText {
            place,
            lines: fighter_lines(fighter),
            size: NUMBER_SIZE,
            color: WHITE,
            has_outline: true,
            max_width: None,
            accent: None,
        })
    };
    let target = world.lock_target_of(player);
    block(player, PLAYER_PLACE)
        .into_iter()
        .chain(target.and_then(|t| block(t, TARGET_PLACE)))
        .collect()
}

/// The skill on each button, while a skill button is held: what
/// [`crate::skill_palette`] shows, for when its art is missing.
/// `own` is as in [`pad_button`].
pub fn skill_menu(f: &Fighter, own: Option<&ButtonMap>) -> Option<HudText> {
    let held = f.command.pad_output().buttons;
    if held & (buttons::SKILL_MOD | buttons::ULT_MOD) == 0 {
        return None;
    }
    let skills = &f.mob_action.bac().skill_info;
    let lines = SKILL_BUTTONS.map(|(action, plain, with_ultimate)| {
        let slot = if held & buttons::ULT_MOD != 0 {
            with_ultimate
        } else {
            plain
        };
        let name = skills[slot].as_ref().map_or("", |s| s.name.as_str());
        format!("{} - {name}", button_name(f, action, own))
    });
    Some(HudText {
        place: SKILL_PLACE,
        lines: lines.to_vec(),
        size: NAME_SIZE,
        color: WHITE,
        has_outline: true,
        max_width: None,
        accent: None,
    })
}

/// The pad button that an action is on, 0 for none: in `own`, the buttons of
/// the player at this screen, or else in the fighter's layout.
pub(crate) fn pad_button(f: &Fighter, action: Action, own: Option<&ButtonMap>) -> u32 {
    if let Some(own) = own {
        return match action {
            Action::Light => own.light,
            Action::Heavy => own.heavy,
            Action::KiBlast => own.ki_blast,
            Action::Jump => own.jump,
            _ => 0,
        };
    }
    let layout = f.command.pad_layout();
    let mut bound = layout.bindings().iter();
    let pad = bound.find(|b| b.action == action && b.press == Press::Held);
    pad.map_or(0, |b| b.pad)
}

fn button_name(f: &Fighter, action: Action, own: Option<&ButtonMap>) -> &'static str {
    match pad_button(f, action, own) {
        pad::SOUTH => "A",
        pad::EAST => "B",
        pad::WEST => "X",
        pad::NORTH => "Y",
        pad::LB => "LB",
        pad::RB => "RB",
        pad::LT => "LT",
        pad::RT => "RT",
        pad::LS => "LS",
        pad::RS => "RS",
        button => grip_name(button).unwrap_or(action.name()),
    }
}

/// The grip buttons, which the game has no pictures of.
fn grip_name(button: u32) -> Option<&'static str> {
    match button {
        pad::L4 => Some("L4"),
        pad::R4 => Some("R4"),
        pad::L5 => Some("L5"),
        pad::R5 => Some("R5"),
        _ => None,
    }
}

fn fighter_lines(f: &Fighter) -> Vec<String> {
    vec![
        f.name.to_string(),
        format!("HP {}", health_text(f.health, f.max_health)),
        format!("KI {}", gauge_text(f.ki, f.max_ki)),
        format!("STAMINA {}", gauge_text(f.stamina, f.max_stamina)),
    ]
}

/// Health as the game shows it, rounded up, so that only a fighter who is out
/// shows 0.
pub fn health_text(health: f32, max: f32) -> String {
    let shown = |v: f32| v * HEALTH_SHOWN;
    format!("{:.0}/{:.0}", shown(health).ceil(), shown(max))
}

/// Ki or stamina, rounded down, so that a cost never looks affordable too early.
pub fn gauge_text(value: f32, max: f32) -> String {
    format!("{:.0}/{:.0}", value.floor(), max.floor())
}

/// The height of letters that are `size` tall on the layout.
fn text_pixels(size: f32, scale: f32) -> u32 {
    (size * scale).round().max(1.0) as u32
}

/// Lays the text out for a screen of this size. Lines at the top right end at
/// the margin; those at the bottom right start below each other, and the
/// longest one ends there.
fn layout(text: &[HudText], width: u32, height: u32, font: &HudFont) -> Vec<Placed> {
    let scale = layout_scale((width, height));
    let margin = MARGIN * scale;
    let mut letters = Vec::new();
    for block in text {
        let size = text_pixels(block.size, scale);
        let capitals = CAPITALS * size as f32;
        let line_height = LINE_HEIGHT * size as f32;
        let squeeze = |line: &String| {
            let width = font.width(line.trim_end(), size).max(1.0);
            let max = block.max_width.map_or(f32::MAX, |max| max * scale);
            (max / width).min(1.0)
        };
        let length = |line: &String| font.width(line.trim_end(), size) * squeeze(line);
        let longest = block.lines.iter().map(length).fold(0.0, f32::max);
        let on_screen = |side, x, y| to_screen([x, y], side, (width, height));
        // The line that the first letters stand on.
        let first = match block.place {
            HudPlace::TopLeft | HudPlace::TopRight => margin + capitals,
            HudPlace::Layout { side, x, y, .. } => on_screen(side, x, y)[1] + capitals / 2.0,
            HudPlace::BottomRight => {
                height as f32 - margin - (block.lines.len() as f32 - 1.0) * line_height
            }
        };
        for (row, line) in block.lines.iter().enumerate() {
            let y = (first + row as f32 * line_height).round();
            let mut x = match block.place {
                HudPlace::TopLeft => margin,
                HudPlace::TopRight => width as f32 - margin - length(line),
                HudPlace::BottomRight => width as f32 - margin - longest,
                HudPlace::Layout { side, x, y, align } => {
                    let before = match align {
                        Align::Left => 0.0,
                        Align::Center => length(line) / 2.0,
                        Align::Right => length(line),
                    };
                    on_screen(side, x, y)[0] - before
                }
            };
            let squeeze = squeeze(line);
            for (i, c) in line.chars().enumerate() {
                let color = match &block.accent {
                    Some((letters, accent)) if letters.contains(&i) => *accent,
                    _ => block.color,
                };
                letters.push(Placed {
                    c,
                    size,
                    x,
                    y,
                    color,
                    has_outline: block.has_outline,
                    squeeze,
                });
                x += font.advance(c, size) * squeeze;
            }
        }
    }
    letters
}

/// The letters over their halos. `None` when the font's texture is full.
fn glyphs(letters: &[Placed], font: &mut HudFont) -> Option<Vec<Glyph>> {
    let mut halos = Vec::with_capacity(2 * letters.len());
    let mut shapes = Vec::with_capacity(letters.len());
    for placed in letters {
        let letter = font.letter(placed.c, placed.size)?;
        if letter.cell[2] == 0 {
            continue;
        }
        let shape = Glyph {
            place: [
                placed.x + letter.offset[0] * placed.squeeze,
                placed.y + letter.offset[1],
                letter.size[0] * placed.squeeze,
                letter.size[1],
            ],
            cell: letter.cell.map(|v| v as f32),
            color: placed.color,
            channel: [1.0, 0.0],
        };
        if placed.has_outline {
            halos.push(Glyph {
                color: [0.0, 0.0, 0.0, placed.color[3]],
                channel: [0.0, 1.0],
                ..shape
            });
        }
        shapes.push(shape);
    }
    halos.extend(shapes);
    Some(halos)
}

/// An sRGB value as the shader needs it.
fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Draws [`HudText`] over a finished frame.
pub struct HudPass {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    glyphs: wgpu::Buffer,
    font: HudFont,
    texture: wgpu::Texture,
    /// Whether the target turns linear colours into sRGB by itself.
    is_linear: bool,
}

impl HudPass {
    pub fn new(device: &wgpu::Device, color_format: wgpu::TextureFormat) -> Self {
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("hud-uniform-buffer"),
            size: std::mem::size_of::<HudUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("hud-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("hud-letters"),
            size: ATLAS_EXTENT,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rg8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("hud-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hud-bg"),
            layout: &bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &texture.create_view(&wgpu::TextureViewDescriptor::default()),
                    ),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("hud-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/hud.wgsl").into()),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("hud-pipeline-layout"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("hud-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<Glyph>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x2],
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: color_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleStrip,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });
        Self {
            pipeline,
            uniform_buffer,
            bind_group,
            glyphs: glyph_buffer(device, INITIAL_GLYPHS),
            font: HudFont::new(),
            texture,
            is_linear: color_format != color_format.remove_srgb_suffix(),
        }
    }

    /// Draws with this font from now on.
    pub fn set_font(&mut self, font: HudFont) {
        self.font = font;
    }

    /// How wide a line of this size is on such a screen, both in pixels of the
    /// game's layout.
    pub fn text_width(&self, line: &str, size: f32, screen: (u32, u32)) -> f32 {
        let scale = layout_scale(screen);
        self.font.width(line, text_pixels(size, scale)) / scale
    }

    /// Draws `text` on `target`, a view of `size` pixels.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: (u32, u32),
        text: &[HudText],
    ) {
        let (width, height) = size;
        let mut letters = layout(text, width, height, &self.font);
        if self.is_linear {
            for [r, g, b, _] in letters.iter_mut().map(|l| &mut l.color) {
                [*r, *g, *b] = [*r, *g, *b].map(linear);
            }
        }
        let glyphs = glyphs(&letters, &mut self.font).or_else(|| {
            self.font.clear();
            glyphs(&letters, &mut self.font)
        });
        let glyphs = glyphs.unwrap_or_default();
        if glyphs.is_empty() {
            return;
        }
        if std::mem::take(&mut self.font.is_dirty) {
            queue.write_texture(
                self.texture.as_image_copy(),
                bytemuck::cast_slice(&self.font.texels),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(ATLAS_SIZE * 2),
                    rows_per_image: None,
                },
                ATLAS_EXTENT,
            );
        }
        let bytes: &[u8] = bytemuck::cast_slice(&glyphs);
        if self.glyphs.size() < bytes.len() as u64 {
            self.glyphs = glyph_buffer(device, glyphs.len().next_power_of_two());
        }
        queue.write_buffer(&self.glyphs, 0, bytes);
        let uniform = HudUniform {
            screen: [width as f32, height as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniform));

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("hud-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        pass.set_vertex_buffer(0, self.glyphs.slice(..));
        pass.draw(0..4, 0..glyphs.len() as u32);
    }
}

fn glyph_buffer(device: &wgpu::Device, glyphs: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("hud-glyph-buffer"),
        size: (glyphs * std::mem::size_of::<Glyph>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

#[cfg(test)]
mod tests {
    use toki_sim::PlayerInput;
    use toki_sim::mob_action::{BacSet, SkillInfo};

    use super::*;

    #[test]
    fn target_numbers_show_only_while_there_is_a_target() {
        let mut world = BattleWorld::new_training_arena();
        world.fighters[1].health = 0.04;
        world.fighters[1].ki = 99.9;
        let text = battle_text(&world, 0);
        assert_eq!(text.len(), 2);
        assert_eq!(text[0].place, HudPlace::TopLeft);
        assert_eq!(text[0].lines[0], "Goku");
        assert_eq!(text[1].place, HudPlace::TopRight);
        assert_eq!(text[1].lines[0], "Vegeta");
        assert!(text[1].lines[1].starts_with("HP 1/"));
        assert!(text[1].lines[2].starts_with("KI 99/"));

        // The other machine of an online battle sees it from its own side.
        assert_eq!(battle_text(&world, 1)[0].lines[0], "Vegeta");

        world.fighters[0].lock_on = None;
        let text = battle_text(&world, 0);
        assert_eq!(text.len(), 1);
        assert_eq!(text[0].lines[0], "Goku");
    }

    /// A battle whose first player holds these buttons and has some skills.
    fn skilled(held: u32) -> BattleWorld {
        let mut world = BattleWorld::new_training_arena();
        let f = &mut world.fighters[0];
        let mut bac = BacSet::clone(f.mob_action.bac());
        for (slot, name) in [(0, "First"), (1, "Second One"), (4, "Big"), (6, "Away")] {
            bac.skill_info[slot] = Some(SkillInfo {
                name: name.to_owned(),
                is_ki_blast: false,
                has_hold_effect: false,
                ..Default::default()
            });
        }
        f.set_bac(bac.into());
        let input = PlayerInput {
            buttons: held,
            ..Default::default()
        };
        world.step(&[input]);
        world
    }

    #[test]
    fn skills_show_while_their_button_is_held() {
        let menu = |held| {
            let world = skilled(held);
            skill_menu(&world.fighters[0], None).map(|b| b.lines)
        };
        assert_eq!(menu(0), None);
        assert_eq!(menu(pad::LT), None);
        let supers = ["Y - Second One", "X - First", "B - ", "A - "];
        assert_eq!(menu(pad::RT).unwrap(), supers);
        let others = ["Y - ", "X - Big", "B - ", "A - Away"];
        assert_eq!(menu(pad::RT | pad::LT).unwrap(), others);
        assert_eq!(menu(pad::EXTRA3).unwrap(), others);
    }

    #[test]
    fn text_keeps_to_its_corner_at_every_size() {
        let world = skilled(pad::RT);
        let mut text = battle_text(&world, 0);
        text.extend(skill_menu(&world.fighters[0], None));
        assert_eq!(text.len(), 3);
        let font = HudFont::new();
        for (width, height) in [(640, 360), (1280, 720), (1920, 1080), (3840, 2160)] {
            let letters = layout(&text, width, height, &font);
            let margin = MARGIN * layout_scale((width, height));
            let middle = width as f32 / 2.0;
            let last = |l: &Placed| l.x + font.advance(l.c, l.size);
            assert!(letters.iter().all(|l| l.x >= margin));
            // No letter crosses the middle, so the blocks can't touch.
            assert!(letters.iter().all(|l| last(l) < middle || l.x > middle));
            let right = letters.iter().map(last).fold(0.0, f32::max);
            assert!((right - (width as f32 - margin)).abs() < 0.1 * margin);
            let low = letters.iter().map(|l| l.y).fold(0.0, f32::max);
            assert!((low - (height as f32 - margin)).abs() <= 0.5);
        }
    }

    #[test]
    fn layout_places_scale_and_keep_to_their_side() {
        let own = |size| to_screen([100.0, 50.0], Side::Left, size);
        let target = |size| to_screen([1180.0, 50.0], Side::Right, size);
        assert_eq!(own((1920, 1080)), [150.0, 75.0]);
        assert_eq!(target((1920, 1080)), [1770.0, 75.0]);
        // A wider screen leaves the room in the middle.
        assert_eq!(own((1720, 720)), [100.0, 50.0]);
        assert_eq!(target((1720, 720)), [1620.0, 50.0]);
        // A narrower one shrinks the layout.
        assert_eq!(target((640, 720)), [590.0, 25.0]);

        let place = |align| HudText {
            place: HudPlace::Layout {
                side: Side::Left,
                x: 640.0,
                y: 360.0,
                align,
            },
            lines: vec!["100".to_owned()],
            size: 20.0,
            color: WHITE,
            has_outline: true,
            max_width: None,
            accent: None,
        };
        let font = HudFont::new();
        let start = |align| layout(&[place(align)], 1280, 720, &font)[0];
        let width = font.width("100", 20);
        assert_eq!((start(Align::Left).x, start(Align::Left).y), (640.0, 367.0));
        assert_eq!(start(Align::Center).x, 640.0 - width / 2.0);
        assert_eq!(start(Align::Right).x, 640.0 - width);

        let mut two_colors = place(Align::Left);
        two_colors.accent = Some((1..2, [1.0, 1.0, 0.0, 1.0]));
        let colors = layout(&[two_colors], 1280, 720, &font);
        let blues: Vec<f32> = colors.iter().map(|l| l.color[2]).collect();
        assert_eq!(blues, [1.0, 0.0, 1.0]);
    }
}

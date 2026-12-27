//! Battle HUD: the fighters' health, ki and stamina, and the player's skills
//! while the skill button is held, as plain text.
//!
//! A stand-in for the text of the game's `HudCockpit`: white 5x7 dot characters
//! with a black outline, drawn over the finished frame. With the game's art the
//! numbers sit on the bars of [`crate::gauge`]; without it they stand alone.

use bytemuck::{Pod, Zeroable};
use toki_sim::input::{buttons, pad};
use toki_sim::pad::{Action, Press};
use toki_sim::{BattleWorld, Fighter, HEALTH_SHOWN};

/// Size of a character in dots, without its outline.
const COLUMNS: f32 = 5.0;
const ROWS: f32 = 7.0;
/// Dots from one character, or line, to the next. The outlines of neighbours
/// share the dot between them.
const ADVANCE: f32 = COLUMNS + 1.0;
const LINE_HEIGHT: f32 = ROWS + 3.0;
/// Dots between the text and the edges of the screen.
const MARGIN: f32 = 6.0;
/// A dot is one pixel wide for every this many pixels of screen height.
const SCREEN_ROWS_PER_DOT: u32 = 360;

/// Room for this many characters at first; the buffer grows when needed.
const INITIAL_GLYPHS: usize = 128;

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct HudUniform {
    screen: [f32; 4],
}

/// One character on the screen, as the vertex shader reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Pod, Zeroable)]
struct Glyph {
    /// Top-left corner in pixels, pixels per dot, unused.
    place: [f32; 4],
    /// The dots, as [`glyph_bits`] packs them.
    bits: [u32; 2],
    /// Linear colour and alpha.
    color: [f32; 4],
}

/// The screen that the game's layouts are made for.
const LAYOUT_WIDTH: f32 = 1280.0;
const LAYOUT_HEIGHT: f32 = 720.0;

/// The side of the screen that a part of the layout keeps to when the screen
/// is wider than the layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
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
    let left = match side {
        Side::Left => 0.0,
        Side::Right => size.0 as f32 - LAYOUT_WIDTH * scale,
    };
    [left + x * scale, y * scale]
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
    /// As the game writes its colours (sRGB), and alpha.
    pub color: [f32; 4],
}

pub const WHITE: [f32; 4] = [1.0; 4];

/// The numbers of the fighter `player`, and of its target while it has one.
pub fn battle_text(world: &BattleWorld, player: usize) -> Vec<HudText> {
    let block = |index: usize, place| {
        let fighter = world.fighters.get(index)?;
        Some(HudText {
            place,
            lines: fighter_lines(fighter),
            color: WHITE,
        })
    };
    let target = world.lock_target_of(player);
    block(player, PLAYER_PLACE)
        .into_iter()
        .chain(target.and_then(|t| block(t, TARGET_PLACE)))
        .collect()
}

/// The skill on each button, while the skill button is held: what
/// [`crate::skill_palette`] shows, for when its art is missing.
pub fn skill_menu(f: &Fighter) -> Option<HudText> {
    let held = f.command.pad_output().buttons;
    if held & buttons::SKILL_MOD == 0 {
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
        format!("{} - {name}", button_name(f, action))
    });
    Some(HudText {
        place: SKILL_PLACE,
        lines: lines.to_vec(),
        color: WHITE,
    })
}

/// The pad button that a fighter's layout has an action on, 0 for none.
pub(crate) fn pad_button(f: &Fighter, action: Action) -> u32 {
    let layout = f.command.pad_layout();
    let mut bound = layout.bindings().iter();
    let pad = bound.find(|b| b.action == action && b.press == Press::Held);
    pad.map_or(0, |b| b.pad)
}

fn button_name(f: &Fighter, action: Action) -> &'static str {
    match pad_button(f, action) {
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
        _ => action.name(),
    }
}

fn fighter_lines(f: &Fighter) -> Vec<String> {
    vec![
        f.name.to_owned(),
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

/// Lays the text out for a screen of this size. Lines at the top right end at
/// the margin; those at the bottom right start below each other, and the
/// longest one ends there.
fn layout(text: &[HudText], width: u32, height: u32) -> Vec<Glyph> {
    // Whole pixels per dot keep the characters even.
    let scale = (height / SCREEN_ROWS_PER_DOT).max(1) as f32;
    let mut glyphs = Vec::new();
    let right = |characters: usize| {
        let dots = characters as f32 * ADVANCE - 1.0;
        width as f32 - (MARGIN + dots) * scale
    };
    let length = |line: &String| line.trim_end().chars().count();
    for block in text {
        let [r, g, b, alpha] = block.color;
        let color = [linear(r), linear(g), linear(b), alpha];
        let longest = block.lines.iter().map(length).max().unwrap_or(0);
        let on_screen = |side, x, y| to_screen([x, y], side, (width, height));
        let top = match block.place {
            HudPlace::TopLeft | HudPlace::TopRight => MARGIN,
            HudPlace::Layout { side, x, y, .. } => {
                (on_screen(side, x, y)[1] / scale - ROWS / 2.0).max(1.0)
            }
            HudPlace::BottomRight => {
                let below = (block.lines.len() as f32 - 1.0) * LINE_HEIGHT + ROWS;
                height as f32 / scale - MARGIN - below
            }
        };
        for (row, line) in block.lines.iter().enumerate() {
            let y = top + row as f32 * LINE_HEIGHT;
            let left = match block.place {
                HudPlace::TopLeft => MARGIN * scale,
                HudPlace::TopRight => right(length(line)),
                HudPlace::BottomRight => right(longest),
                HudPlace::Layout { side, x, y, align } => {
                    let dots = length(line) as f32 * ADVANCE - 1.0;
                    let before = match align {
                        Align::Left => 0.0,
                        Align::Center => dots / 2.0,
                        Align::Right => dots,
                    };
                    (on_screen(side, x, y)[0] - before * scale).round()
                }
            };
            for (column, c) in line.chars().enumerate() {
                if c == ' ' {
                    continue;
                }
                glyphs.push(Glyph {
                    place: [
                        left + column as f32 * ADVANCE * scale,
                        (y * scale).round(),
                        scale,
                        0.0,
                    ],
                    bits: glyph_bits(c),
                    color,
                });
            }
        }
    }
    glyphs
}

/// An sRGB value as the shader needs it.
fn linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Packs a character's rows from the top, 5 bits each: rows 0-3, then 4-6.
fn glyph_bits(c: char) -> [u32; 2] {
    let rows = glyph_rows(c.to_ascii_uppercase());
    let pack = |rows: &[u8]| {
        rows.iter()
            .rev()
            .fold(0, |bits, row| bits << 5 | u32::from(*row))
    };
    [pack(&rows[..4]), pack(&rows[4..])]
}

/// The dots of a character, a row per number with the left dot highest.
/// Characters that are not here show as a box.
#[rustfmt::skip]
fn glyph_rows(c: char) -> [u8; 7] {
    match c {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111],
        '3' => [0b11111, 0b00010, 0b00100, 0b00010, 0b00001, 0b10001, 0b01110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        'A' => [0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'D' => [0b11100, 0b10010, 0b10001, 0b10001, 0b10001, 0b10010, 0b11100],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'G' => [0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01111],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'I' => [0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        'J' => [0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100],
        'K' => [0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'M' => [0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001],
        'N' => [0b10001, 0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'Q' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'V' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010],
        'X' => [0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001],
        'Y' => [0b10001, 0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100],
        'Z' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111],
        '/' => [0b00000, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b00000],
        '-' => [0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000],
        '.' => [0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b01100, 0b01100],
        ':' => [0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b01100, 0b00000],
        ';' => [0b00000, 0b01100, 0b01100, 0b00000, 0b01100, 0b00100, 0b01000],
        '!' => [0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00000, 0b00100],
        '&' => [0b01100, 0b10010, 0b10100, 0b01000, 0b10101, 0b10010, 0b01101],
        '(' => [0b00010, 0b00100, 0b01000, 0b01000, 0b01000, 0b00100, 0b00010],
        ')' => [0b01000, 0b00100, 0b00010, 0b00010, 0b00010, 0b00100, 0b01000],
        'é' => [0b00010, 0b00100, 0b11111, 0b10000, 0b11110, 0b10000, 0b11111],
        _ => [0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111],
    }
}

/// Draws [`HudText`] over a finished frame.
pub struct HudPass {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    glyphs: wgpu::Buffer,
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
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("hud-bg"),
            layout: &bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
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
                    attributes: &wgpu::vertex_attr_array![0 => Float32x4, 1 => Uint32x2, 2 => Float32x4],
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
        }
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
        let glyphs = layout(text, width, height);
        if glyphs.is_empty() {
            return;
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

        world.lock_on_target = None;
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
            skill_menu(&world.fighters[0]).map(|b| b.lines)
        };
        assert_eq!(menu(0), None);
        assert_eq!(menu(pad::LT), None);
        let supers = ["Y - Second One", "X - First", "B - ", "A - "];
        assert_eq!(menu(pad::RT).unwrap(), supers);
        let others = ["Y - ", "X - Big", "B - ", "A - Away"];
        assert_eq!(menu(pad::RT | pad::LT).unwrap(), others);
    }

    #[test]
    fn text_keeps_to_its_corner_at_every_size() {
        let world = skilled(pad::RT);
        let mut text = battle_text(&world, 0);
        text.extend(skill_menu(&world.fighters[0]));
        assert_eq!(text.len(), 3);
        for (width, height) in [(640, 360), (1280, 720), (1920, 1080), (3840, 2160)] {
            let glyphs = layout(&text, width, height);
            let scale = glyphs[0].place[2];
            let middle = width as f32 / 2.0;
            let last = |g: &Glyph| g.place[0] + COLUMNS * scale;
            assert!(glyphs.iter().all(|g| g.place[0] > 0.0));
            // No character crosses the middle, so the blocks can't touch.
            assert!(
                glyphs
                    .iter()
                    .all(|g| last(g) < middle || g.place[0] > middle)
            );
            let right = glyphs.iter().map(last).fold(0.0, f32::max);
            assert_eq!(right, width as f32 - MARGIN * scale);
            let bottom = |g: &Glyph| g.place[1] + ROWS * scale;
            let low = glyphs.iter().map(bottom).fold(0.0, f32::max);
            assert_eq!(low, height as f32 - MARGIN * scale);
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
            color: WHITE,
        };
        let start = |align| layout(&[place(align)], 1280, 720)[0].place;
        // Three characters are 17 dots wide, and a dot is 2 pixels.
        assert_eq!(start(Align::Left), [640.0, 353.0, 2.0, 0.0]);
        assert_eq!(start(Align::Center)[0], 623.0);
        assert_eq!(start(Align::Right)[0], 606.0);
    }

    #[test]
    fn every_character_of_the_battle_text_has_a_glyph() {
        let missing = glyph_rows('?');
        for block in battle_text(&BattleWorld::new_training_arena(), 0) {
            for c in block.lines.concat().chars().filter(|c| *c != ' ') {
                assert_ne!(glyph_rows(c.to_ascii_uppercase()), missing, "{c}");
            }
        }
    }
}

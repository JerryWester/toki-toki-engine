// HUD text: one quad per character, drawn over the finished frame.

struct HudUniform {
    // xy: screen size in pixels, zw: unused
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> hud: HudUniform;

const COLUMNS: i32 = 5;
const ROWS: i32 = 7;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    // Position in the glyph, in glyph dots. The outline is the ring of dots
    // around (0, 0)..(COLUMNS, ROWS).
    @location(0) dot: vec2<f32>,
    @location(1) @interpolate(flat) bits: vec2<u32>,
    @location(2) @interpolate(flat) color: vec4<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) idx: u32,
    // xy: top-left corner in pixels, z: pixels per dot, w: unused
    @location(0) place: vec4<f32>,
    // The glyph's rows from the top, 5 bits each: x has rows 0-3, y has 4-6.
    @location(1) bits: vec2<u32>,
    @location(2) color: vec4<f32>,
) -> VertexOutput {
    let corner = vec2<f32>(f32(idx & 1u), f32(idx >> 1u));
    let size = vec2<f32>(f32(COLUMNS), f32(ROWS));
    let dot = corner * (size + 2.0) - 1.0;
    let ndc = (place.xy + dot * place.z) / hud.screen.xy * 2.0 - 1.0;
    var out: VertexOutput;
    out.clip = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.dot = dot;
    out.bits = bits;
    out.color = color;
    return out;
}

fn is_set(bits: vec2<u32>, x: i32, y: i32) -> bool {
    if x < 0 || x >= COLUMNS || y < 0 || y >= ROWS {
        return false;
    }
    let row = select(bits.y >> u32(max(y - 4, 0) * 5), bits.x >> u32(min(y, 3) * 5), y < 4);
    // The leftmost dot is the highest of the row's 5 bits.
    return ((row >> u32(COLUMNS - 1 - x)) & 1u) == 1u;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let cell = vec2<i32>(floor(in.dot));
    if is_set(in.bits, cell.x, cell.y) {
        return in.color;
    }
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            if is_set(in.bits, cell.x + x, cell.y + y) {
                return vec4<f32>(0.0, 0.0, 0.0, in.color.a);
            }
        }
    }
    discard;
}

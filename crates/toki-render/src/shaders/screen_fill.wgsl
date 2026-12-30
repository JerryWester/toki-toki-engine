// One color over the whole picture. See screen_effect.rs.

@group(0) @binding(0) var<uniform> color: vec4<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

struct Targets {
    @location(0) color: vec4<f32>,
    // Not written.
    @location(1) glare: vec4<f32>,
}

@fragment
fn fs_main() -> Targets {
    return Targets(color, vec4<f32>(0.0));
}

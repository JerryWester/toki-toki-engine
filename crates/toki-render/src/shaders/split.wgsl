// The two sides of a split picture. See split.rs.

@group(0) @binding(0) var left: texture_2d<f32>;
@group(0) @binding(1) var right: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;

struct Split {
    lean: f32,
    shift: f32,
    pad: vec2<f32>,
};
@group(0) @binding(3) var<uniform> split: Split;

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Varyings {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Varyings(vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let line = 0.5 + split.lean * (1.0 - 2.0 * in.uv.y);
    if in.uv.x < line {
        return textureSampleLevel(left, samp, in.uv + vec2<f32>(split.shift, 0.0), 0.0);
    }
    return textureSampleLevel(right, samp, in.uv - vec2<f32>(split.shift, 0.0), 0.0);
}

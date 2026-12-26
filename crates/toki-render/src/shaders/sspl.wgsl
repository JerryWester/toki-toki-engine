// Screen-space point lighting for stage geometry (`SceneSSPLManager`,
// `SSPL_BB_RANGE_SQUARE_FAST_S1..15`).
//
// Reconstructs each pixel's view-space position from `scene_depth` using
// `scene_depth::decode_parameter(projection)`, sums up to 15 active point
// lights with squared linear falloff `clamp((range_end - dist) * attn0, 0, 1)^2`,
// and adds the result onto the scene color buffer where stencil bit `0x80`
// (characters) is not set.

struct SsplUniform {
    /// `(1 / P[0][0], 1 / P[1][1], 0, 0)` for reconstructing the unit-Z view ray.
    inv_proj: vec4<f32>,
    /// `scene_depth::decode_parameter(projection)`: `view_z = z / (1 - (v - y) / x)`.
    depth_decode: vec4<f32>,
    /// `x` = active light count (`0..=15`).
    counts: vec4<u32>,
    /// `rgb` = premultiplied light color (`color.rgb * color.a * 0.4`), `w` = `range_end` (`attn1`).
    colors: array<vec4<f32>, 15>,
    /// `xyz` = view-space light position, `w` = `1 / (range_end - range_start)` (`attn0`).
    positions: array<vec4<f32>, 15>,
}

@group(0) @binding(0) var<uniform> u: SsplUniform;
@group(0) @binding(1) var scene_depth: texture_2d<f32>;
@group(0) @binding(2) var depth_sampler: sampler;

struct Vary {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Vary {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Vary(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

@fragment
fn fs_main(in: Vary) -> @location(0) vec4<f32> {
    let v = textureSample(scene_depth, depth_sampler, in.uv).r;
    // `scene_depth` stores `1.0 - depth`; cleared sky (`depth == 1.0`) is `0.0`.
    if (v <= 1e-6) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let denom = 1.0 - (v - u.depth_decode.y) / u.depth_decode.x;
    if (abs(denom) < 1e-7) {
        return vec4<f32>(0.0, 0.0, 0.0, 0.0);
    }
    let view_z = u.depth_decode.z / denom;
    let ndc_x = in.uv.x * 2.0 - 1.0;
    let ndc_y = 1.0 - in.uv.y * 2.0;
    let view_pos = vec3<f32>(ndc_x * u.inv_proj.x, ndc_y * u.inv_proj.y, 1.0) * view_z;

    var sum = vec3<f32>(0.0, 0.0, 0.0);
    let count = min(u.counts.x, 15u);
    for (var i = 0u; i < count; i = i + 1u) {
        let col_attn1 = u.colors[i];
        let pos_attn0 = u.positions[i];
        let dist = length(pos_attn0.xyz - view_pos);
        let t = clamp((col_attn1.w - dist) * pos_attn0.w, 0.0, 1.0);
        sum = sum + (t * t) * col_attn1.xyz;
    }
    return vec4<f32>(sum, 1.0);
}

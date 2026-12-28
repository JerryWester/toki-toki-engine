// Puts the finished picture of the character over the select screen, where
// there is a character. See preview.rs.

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var depth_buffer: texture_depth_2d;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    if (textureLoad(depth_buffer, at, 0) >= 1.0) {
        discard;
    }
    return vec4<f32>(textureLoad(picture, at, 0).rgb, 1.0);
}

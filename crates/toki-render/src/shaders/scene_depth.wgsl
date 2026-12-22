// Copies the depth buffer into the small image water shaders read. See
// scene_depth.rs for the stored value.

@group(0) @binding(0) var depth_buffer: texture_depth_2d;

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
    let size = textureDimensions(depth_buffer);
    let at = min(vec2<u32>(in.uv * vec2<f32>(size)), size - 1u);
    return vec4<f32>(1.0 - textureLoad(depth_buffer, at, 0), 0.0, 0.0, 1.0);
}

// The rings and waves of moves, which show the finished picture from another
// place (technique `AGE_DISTORTION_COLOR`). See distortion.rs.

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct Vertex {
    @location(0) position: vec4<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_shape(v: Vertex) -> Varyings {
    return Varyings(v.position, v.uv, v.color);
}

@fragment
fn fs_shape(in: Varyings) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSampleLevel(picture, samp, in.uv, 0.0).rgb * in.color.rgb, in.color.a);
}

// The picture itself, below the shapes.
@vertex
fn vs_copy(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_copy(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(picture, vec2<i32>(position.xy), 0);
}

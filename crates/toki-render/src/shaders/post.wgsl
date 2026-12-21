// The last pass of a battle frame: the stage's colour correction on the scene
// image, which holds gamma-space colour like the game's.

struct PostUniform {
    color_correction: mat4x4<f32>,
    // x: 1 when the output is an sRGB target, which encodes what it is given
    output: vec4<u32>,
};

@group(0) @binding(0) var<uniform> post: PostUniform;
@group(0) @binding(1) var scene_tex: texture_2d<f32>;

// One triangle that covers the screen.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(
        pow((c + 0.055) / 1.055, vec3<f32>(2.4)),
        c / 12.92,
        c <= vec3<f32>(0.04045),
    );
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let scene = textureLoad(scene_tex, vec2<i32>(position.xy), 0).rgb;
    let corrected = (post.color_correction * vec4<f32>(scene, 1.0)).rgb;
    let color = clamp(corrected, vec3<f32>(0.0), vec3<f32>(1.0));
    if (post.output.x != 0u) {
        return vec4<f32>(srgb_to_linear(color), 1.0);
    }
    return vec4<f32>(color, 1.0);
}

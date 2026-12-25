// The last pass of a battle frame: composite the blurred MRT glare pyramid
// onto the scene image through YEBIS's premapped extended Reinhard tone curve
// (exposure 1, white point 32), then apply the stage's colour correction matrix.
// The scene image holds gamma-space colour like the game's.

struct PostUniform {
    color_correction: mat4x4<f32>,
    // x: bloom intensity (from `.spm` `m_postfx_u14[0]`), y: 1/W^2 (W = 32),
    // z: 1 when glare compositing is enabled
    glare: vec4<f32>,
    // x: 1 when the output is an sRGB target, which encodes what it is given
    output: vec4<u32>,
};

@group(0) @binding(0) var<uniform> post: PostUniform;
@group(0) @binding(1) var scene_tex: texture_2d<f32>;
@group(0) @binding(2) var glare_tex: texture_2d<f32>;
@group(0) @binding(3) var glare_samp: sampler;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// One triangle that covers the screen.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VsOut;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(
        pow((c + 0.055) / 1.055, vec3<f32>(2.4)),
        c / 12.92,
        c <= vec3<f32>(0.04045),
    );
}

// Inverse of extended Reinhard `y = x * (1 + x * inv_w2) / (1 + x)` for y in [0, 1].
// Rationalized form avoids cancellation near y = 0 and division by zero at y = 1.
fn inv_reinhard(y: vec3<f32>, inv_w2: f32) -> vec3<f32> {
    let c = clamp(y, vec3<f32>(0.0), vec3<f32>(1.0));
    let one_minus = 1.0 - c;
    return (2.0 * c) / (one_minus + sqrt(one_minus * one_minus + 4.0 * c * inv_w2));
}

fn reinhard(x: vec3<f32>, inv_w2: f32) -> vec3<f32> {
    let v = max(x, vec3<f32>(0.0));
    return (v * (1.0 + v * inv_w2)) / (1.0 + v);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var scene = textureLoad(scene_tex, vec2<i32>(in.position.xy), 0).rgb;
    if (post.glare.z > 0.5) {
        let bloom = textureSample(glare_tex, glare_samp, in.uv).rgb * post.glare.x;
        let inv_w2 = post.glare.y;
        scene = reinhard(inv_reinhard(scene, inv_w2) + bloom, inv_w2);
    }
    let corrected = (post.color_correction * vec4<f32>(scene, 1.0)).rgb;
    let color = clamp(corrected, vec3<f32>(0.0), vec3<f32>(1.0));
    if (post.output.x != 0u) {
        return vec4<f32>(srgb_to_linear(color), 1.0);
    }
    return vec4<f32>(color, 1.0);
}

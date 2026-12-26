// The blur of the bloom: halving, a separable Gaussian and adding the levels up.
// The bright pass before it (`fs_bright`) and the last pass are in post.wgsl.

struct GlarePassUniform {
    // xy: one step along the blur in texels, z: number of weights in use
    params: vec4<f32>,
    // Weights of red, green and blue at 0, 1, 2... steps from the middle.
    weights: array<vec4<f32>, 8>,
};

@group(0) @binding(0) var<uniform> glare: GlarePassUniform;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var src_samp: sampler;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VsOut;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    // Flip Y so UV (0, 0) is top-left of the render target.
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

// Copies the source. At half its size, one tap averages 2x2 texels.
@fragment
fn fs_copy(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(textureSample(src_tex, src_samp, in.uv).rgb, 1.0);
}

// One direction of the Gaussian. Source and target have the same size.
@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
    let last = vec2<i32>(textureDimensions(src_tex)) - 1;
    let at = vec2<i32>(in.position.xy);
    let step = vec2<i32>(glare.params.xy);
    var sum = textureLoad(src_tex, at, 0).rgb * glare.weights[0].rgb;
    for (var i = 1; i < i32(glare.params.z); i++) {
        let a = clamp(at + step * i, vec2<i32>(0), last);
        let b = clamp(at - step * i, vec2<i32>(0), last);
        sum += (textureLoad(src_tex, a, 0).rgb + textureLoad(src_tex, b, 0).rgb)
            * glare.weights[i].rgb;
    }
    return vec4<f32>(sum, 1.0);
}

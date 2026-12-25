// Multi-scale bloom pyramid passes for the MRT glare buffer (`Mrt Scene`):
// 4-tap bilinear downsample, 9-tap separable Gaussian blur (5 bilinear taps),
// and 4-tap tent upsample accumulated back down to half resolution.

struct GlarePassUniform {
    // xy: step in UV space (half-texel for downsample/upsample, 1-texel axis for blur)
    // z: output scale (per-mip energy weight on vertical blur, 1.0 elsewhere)
    params: vec4<f32>,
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

// 4-tap bilinear box filter (samples 4x4 texel neighborhood of the source).
@fragment
fn fs_downsample(in: VsOut) -> @location(0) vec4<f32> {
    let d = glare.params.xy;
    let a = textureSample(src_tex, src_samp, in.uv + vec2<f32>(-d.x, -d.y)).rgb;
    let b = textureSample(src_tex, src_samp, in.uv + vec2<f32>(d.x, -d.y)).rgb;
    let c = textureSample(src_tex, src_samp, in.uv + vec2<f32>(-d.x, d.y)).rgb;
    let e = textureSample(src_tex, src_samp, in.uv + vec2<f32>(d.x, d.y)).rgb;
    return vec4<f32>((a + b + c + e) * 0.25, 1.0);
}

// 9-tap separable Gaussian blur using 5 linear-filtered taps.
@fragment
fn fs_blur(in: VsOut) -> @location(0) vec4<f32> {
    let step = glare.params.xy;
    let w0 = 0.22702703;
    let w1 = 0.31621622;
    let w2 = 0.07027027;
    let o1 = step * 1.3846154;
    let o2 = step * 3.2307692;
    var sum = textureSample(src_tex, src_samp, in.uv).rgb * w0;
    sum += (textureSample(src_tex, src_samp, in.uv + o1).rgb
        + textureSample(src_tex, src_samp, in.uv - o1).rgb) * w1;
    sum += (textureSample(src_tex, src_samp, in.uv + o2).rgb
        + textureSample(src_tex, src_samp, in.uv - o2).rgb) * w2;
    return vec4<f32>(sum * glare.params.z, 1.0);
}

// 4-tap bilinear tent upsample, blended additively into the finer mip.
@fragment
fn fs_upsample(in: VsOut) -> @location(0) vec4<f32> {
    let d = glare.params.xy;
    let a = textureSample(src_tex, src_samp, in.uv + vec2<f32>(-d.x, -d.y)).rgb;
    let b = textureSample(src_tex, src_samp, in.uv + vec2<f32>(d.x, -d.y)).rgb;
    let c = textureSample(src_tex, src_samp, in.uv + vec2<f32>(-d.x, d.y)).rgb;
    let e = textureSample(src_tex, src_samp, in.uv + vec2<f32>(d.x, d.y)).rgb;
    return vec4<f32>((a + b + c + e) * (0.25 * glare.params.z), 1.0);
}

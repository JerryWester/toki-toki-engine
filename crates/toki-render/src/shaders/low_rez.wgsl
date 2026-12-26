// The three full-screen steps around the low resolution effect pictures. See
// low_rez.rs.

struct Vary {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Vary {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Vary(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

// `taskProcDepthToDepth`: the depth of the scene, one pixel out of each block.
@group(0) @binding(0) var scene_depth: texture_depth_2d;

@fragment
fn fs_depth(in: Vary) -> @builtin(frag_depth) f32 {
    let size = textureDimensions(scene_depth);
    let at = min(vec2<u32>(in.uv * vec2<f32>(size)), size - 1u);
    return textureLoad(scene_depth, at, 0);
}

// `taskProcLowRezBlur`: the technique `NineConeFilter`, the mean of the four
// corners of a pixel.
@group(0) @binding(0) var smoke_tex: texture_2d<f32>;
@group(0) @binding(1) var smoke_samp: sampler;

@fragment
fn fs_blur(in: Vary) -> @location(0) vec4<f32> {
    let d = 0.5 / vec2<f32>(textureDimensions(smoke_tex));
    return 0.25 * (textureSampleLevel(smoke_tex, smoke_samp, in.uv + d, 0.0)
        + textureSampleLevel(smoke_tex, smoke_samp, in.uv - d, 0.0)
        + textureSampleLevel(smoke_tex, smoke_samp, in.uv + vec2<f32>(-d.x, d.y), 0.0)
        + textureSampleLevel(smoke_tex, smoke_samp, in.uv + vec2<f32>(d.x, -d.y), 0.0));
}

// `taskProcLowRezComposite`: the technique `AGE_MERGE_AddLowRez_AddMrt`. The
// blend state puts `rgb + scene * a` on the screen.
@group(0) @binding(0) var half_color: texture_2d<f32>;
@group(0) @binding(1) var smoke_color: texture_2d<f32>;
@group(0) @binding(2) var half_glare: texture_2d<f32>;
@group(0) @binding(3) var smoke_glare: texture_2d<f32>;
@group(0) @binding(4) var merge_samp: sampler;

struct Merged {
    @location(0) color: vec4<f32>,
    @location(1) glare: vec4<f32>,
}

// Adds what the two pictures show and lets through what both let through.
fn join(a: vec4<f32>, b: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(a.rgb + b.rgb, a.a * b.a);
}

@fragment
fn fs_merge(in: Vary) -> Merged {
    return Merged(
        join(
            textureSampleLevel(half_color, merge_samp, in.uv, 0.0),
            textureSampleLevel(smoke_color, merge_samp, in.uv, 0.0),
        ),
        join(
            textureSampleLevel(half_glare, merge_samp, in.uv, 0.0),
            textureSampleLevel(smoke_glare, merge_samp, in.uv, 0.0),
        ),
    );
}

// Minimal fallback VFX shader used only when a material's game shader technique
// cannot be translated or no material is assigned (e.g. `EmTraceEngine::kDefaultTechnique`).

struct VfxFallbackUniform {
    view_proj: mat4x4<f32>,
    color_tint: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: VfxFallbackUniform;
@group(0) @binding(1) var tex0: texture_2d<f32>;
@group(0) @binding(2) var samp0: sampler;

struct VsIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) tangent: vec3<f32>,
    @location(3) uv0: vec2<f32>,
    @location(4) uv1: vec2<f32>,
    @location(5) color: vec4<f32>,
};

struct VsOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv0: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(i: VsIn) -> VsOut {
    var o: VsOut;
    o.clip_pos = u.view_proj * vec4<f32>(i.position, 1.0);
    o.uv0 = i.uv0;
    o.color = i.color * u.color_tint;
    return o;
}

struct FsOut {
    @location(0) color: vec4<f32>,
    @location(1) glare: vec4<f32>,
};

@fragment
fn fs_main(i: VsOut) -> FsOut {
    let s = textureSample(tex0, samp0, i.uv0);
    let c = s * i.color;
    return FsOut(c, vec4<f32>(0.0, 0.0, 0.0, c.a));
}

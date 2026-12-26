// Copies the current scene color target into a separate texture so refractive
// VFX shaders (`ScreenRefract`, `T1_VFX_MTN_REFRACT`, `T1_VFX_TRC_RI`) can
// sample the scene without a render-target read/write hazard.

@group(0) @binding(0) var scene_tex: texture_2d<f32>;
@group(0) @binding(1) var scene_sampler: sampler;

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
    return textureSample(scene_tex, scene_sampler, in.uv);
}

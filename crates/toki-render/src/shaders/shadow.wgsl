// Draws shadow casters into the shadow map: depth only, with an alpha test
// for cut-out stage materials.

struct ShadowUniform {
    view_proj: mat4x4<f32>,
    // x: seconds elapsed
    params: vec4<f32>,
};

struct Material {
    // xy: uv tile, zw: uv2 tile
    tile: vec4<f32>,
    // xy: uv scroll per second, z: opacity
    scroll: vec4<f32>,
    flags: vec4<u32>,
    alpha: vec4<f32>,
};

struct PoseUniform {
    model: mat4x4<f32>,
    bones: array<mat4x4<f32>, 192>,
};

// The game's shadow techniques test against 0x80 whatever the material says.
const SHADOW_ALPHA_REF: f32 = 128.0 / 255.0;

@group(0) @binding(0) var<uniform> shadow: ShadowUniform;

// Group 1 is the stage's material, the fighter's pose or where an effect is.
@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var albedo_tex: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;

@group(1) @binding(0) var<uniform> pose: PoseUniform;

@group(1) @binding(0) var<uniform> effect_model: mat4x4<f32>;

struct CutoutOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_stage(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return shadow.view_proj * vec4<f32>(position, 1.0);
}

@vertex
fn vs_cutout(@location(0) position: vec3<f32>, @location(2) uv: vec2<f32>) -> CutoutOutput {
    var out: CutoutOutput;
    out.clip = shadow.view_proj * vec4<f32>(position, 1.0);
    out.uv = uv * material.tile.xy + material.scroll.xy * shadow.params.x;
    return out;
}

@fragment
fn fs_cutout(in: CutoutOutput) {
    if (textureSample(albedo_tex, samp, in.uv).a < SHADOW_ALPHA_REF) {
        discard;
    }
}

@vertex
fn vs_effect(@location(0) position: vec3<f32>) -> @builtin(position) vec4<f32> {
    return shadow.view_proj * (effect_model * vec4<f32>(position, 1.0));
}

@vertex
fn vs_skinned(
    @location(0) position: vec3<f32>,
    @location(3) bone_indices: vec4<u32>,
    @location(4) bone_weights: vec4<f32>,
) -> @builtin(position) vec4<f32> {
    let skin = pose.bones[bone_indices.x] * bone_weights.x
        + pose.bones[bone_indices.y] * bone_weights.y
        + pose.bones[bone_indices.z] * bone_weights.z
        + pose.bones[bone_indices.w] * bone_weights.w;
    return shadow.view_proj * (pose.model * skin * vec4<f32>(position, 1.0));
}

// Skinned character shader implementing XV2's DynToon DYT ramp + DATA000 ink/shading map.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    params: vec4<f32>,
};

struct PoseUniform {
    model: mat4x4<f32>,
    bones: array<mat4x4<f32>, 192>,
};

struct CharaMaterial {
    // x: dyt_band (MatScale1X, 0..7)
    params: vec4<f32>,
    // x: flags
    flags: vec4<u32>,
};

const FLAG_EYE: u32 = 1u;
const FLAG_HAS_DYT: u32 = 2u;
const FLAG_HAS_DATA: u32 = 4u;

@group(0) @binding(0) var<uniform> camera: CameraUniform;
@group(1) @binding(0) var<uniform> pose: PoseUniform;

@group(2) @binding(0) var<uniform> material: CharaMaterial;
@group(2) @binding(1) var data_tex: texture_2d<f32>;
@group(2) @binding(2) var dyt_tex: texture_2d<f32>;
@group(2) @binding(3) var data_samp: sampler;
@group(2) @binding(4) var dyt_samp: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) bone_indices: vec4<u32>,
    @location(4) bone_weights: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

@vertex
fn vs_main(v: VertexInput) -> VertexOutput {
    let skin = pose.bones[v.bone_indices.x] * v.bone_weights.x
        + pose.bones[v.bone_indices.y] * v.bone_weights.y
        + pose.bones[v.bone_indices.z] * v.bone_weights.z
        + pose.bones[v.bone_indices.w] * v.bone_weights.w;

    let model_skin = pose.model * skin;
    let world_pos = (model_skin * vec4<f32>(v.position, 1.0)).xyz;
    let normal_mat = mat3x3<f32>(model_skin[0].xyz, model_skin[1].xyz, model_skin[2].xyz);
    let world_normal = normalize(normal_mat * v.normal);

    var out: VertexOutput;
    out.clip = camera.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.world_normal = world_normal;
    out.uv = v.uv;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let flags = material.flags.x;
    let n = normalize(in.world_normal);
    let l = normalize(camera.light_dir.xyz);
    let v = normalize(camera.camera_pos.xyz - in.world_pos);
    let half_lambert = dot(n, l) * 0.5 + 0.5;

    let data = textureSample(data_tex, data_samp, in.uv);

    if ((flags & FLAG_EYE) != 0u) {
        let shade = 0.85 + 0.15 * half_lambert;
        return vec4<f32>(data.rgb * shade, 1.0);
    }

    var color = vec3<f32>(0.85, 0.85, 0.85);
    if ((flags & FLAG_HAS_DYT) != 0u) {
        let band = material.params.x;
        let lit = clamp(half_lambert - data.g * 0.35, 0.01, 0.99);
        let dyt_v = (band * 16.0 + 1.5) / 128.0;
        color = textureSample(dyt_tex, dyt_samp, vec2<f32>(lit, dyt_v)).rgb;

        // Subtle anime specular + rim highlight modulated by DYT row 1 & DATA alpha.
        let h = normalize(l + v);
        let spec_u = clamp(pow(max(dot(n, h), 0.0), 12.0), 0.01, 0.99);
        let spec_v = (band * 16.0 + 5.5) / 128.0;
        let spec_sample = textureSample(dyt_tex, dyt_samp, vec2<f32>(spec_u, spec_v)).r;
        let rim = pow(clamp(1.0 - max(dot(n, v), 0.0), 0.0, 1.0), 3.0) * max(half_lambert, 0.25);
        color += vec3<f32>(0.22, 0.21, 0.20) * (spec_sample * data.a * 0.5 + rim * 0.35);
    }

    if ((flags & FLAG_HAS_DATA) != 0u) {
        // DATA.r encodes manga ink / crease lines (0 = clean, 1 = ink).
        color *= mix(1.0, 0.14, clamp(data.r, 0.0, 1.0));
    }

    return vec4<f32>(color, 1.0);
}

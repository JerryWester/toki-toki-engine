// Skinned character toon shader: XV2's DynToon (DYT) ramp + DATA000 ink/shading map.
//
// The game's own HLSL is not recovered yet. What follows the decomp
// (dbxv2_slop_decomp) is every *input*: the DYT texture layout
// (render_pass_x64 DynToonCluster/DynToonBlock/DynToonLine), the key light
// vector and colours, the view-dependent rim light (xgcore
// EmShaderDriverChain GetRimLightParameter), and the per-material
// MatDif/MatSpc/SpcCoeff/SpcPower/RimCoeff/RimPower parameters with their
// driver defaults (xgcore EmShaderDriverParam). How they are combined below,
// the DYT line roles, the DATA channel roles and the *_GAIN constants are
// engine approximations, marked as such.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    // Unit vector towards the key light (GlobalLightVec0).
    light_dir: vec4<f32>,
    params: vec4<f32>,
    // Key light colours with intensity applied (LightColor).
    light_diffuse: vec4<f32>,
    light_specular: vec4<f32>,
    // GlobalRimLight: xyz premultiplied rim colour x view-dependent strength, w strength.
    rim_light: vec4<f32>,
    // w: 1 when fog is on
    fog_multiply: vec4<f32>,
    fog_add: vec4<f32>,
    // z + w * depth is 1 before the fog starts and 0 where it ends
    fog_range: vec4<f32>,
    // clear = clamp(x + y * height) + clamp(z + w * depth), at most 1
    height_fog: vec4<f32>,
};

struct PoseUniform {
    model: mat4x4<f32>,
    bones: array<mat4x4<f32>, 192>,
};

struct CharaMaterial {
    // x: DYT band (MatScale1X, 0..7), y: SpcCoeff, z: SpcPower
    params: vec4<f32>,
    // x: RimCoeff, y: RimPower
    rim: vec4<f32>,
    // MatDifR/G/B
    mat_dif: vec4<f32>,
    // MatSpcR/G/B
    mat_spc: vec4<f32>,
    // x: flags
    flags: vec4<u32>,
};

const FLAG_EYE: u32 = 1u;
const FLAG_HAS_DYT: u32 = 2u;
const FLAG_HAS_DATA: u32 = 4u;

// DynToon texture layout (DynToonCluster / DynToonBlock): a cluster is 8 blocks,
// a block is 4 toon lines, stacked down the texture; each line runs its tones
// across u in [0, 1] (DynToonLine::CreateVertexData). The game's own DynToon
// canvases are 128x32 (one texel row per line); .dyt.emb ramps are 128x128 (four).
const DYT_BLOCKS: f32 = 8.0;
const DYT_LINES: f32 = 4.0;
// Engine assumption, not yet confirmed by the decomp: line 0 is the diffuse
// tone ramp, line 1 the specular ramp.
const DYT_LINE_DIFFUSE: f32 = 0.0;
const DYT_LINE_SPECULAR: f32 = 1.0;

// Engine tuning (not from the decomp) until the game's pixel shader is recovered.
const SHADE_OFFSET_GAIN: f32 = 0.35;
const SPEC_GAIN: f32 = 0.11;
const RIM_GAIN: f32 = 0.08;
const INK_DARKNESS: f32 = 0.14;

// v coordinate of the centre of `line` in `block`.
fn dyt_v(block: f32, line: f32) -> f32 {
    return (clamp(floor(block + 0.5), 0.0, DYT_BLOCKS - 1.0) * DYT_LINES + line + 0.5)
        / (DYT_BLOCKS * DYT_LINES);
}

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

// The scene image holds gamma-space colour, as in the game.
fn linear_to_srgb(linear: vec3<f32>) -> vec3<f32> {
    let c = clamp(linear, vec3<f32>(0.0), vec3<f32>(1.0));
    return select(
        1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055,
        c * 12.92,
        c <= vec3<f32>(0.0031308),
    );
}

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

struct FragmentOutput {
    @location(0) color: vec4<f32>,
    @location(1) glare: vec4<f32>,
};

@fragment
fn fs_main(in: VertexOutput) -> FragmentOutput {
    let flags = material.flags.x;
    let n = normalize(in.world_normal);
    let l = camera.light_dir.xyz;
    let v = normalize(camera.camera_pos.xyz - in.world_pos);
    let half_lambert = dot(n, l) * 0.5 + 0.5;

    let data = textureSample(data_tex, data_samp, in.uv);

    if ((flags & FLAG_EYE) != 0u) {
        let shade = 0.85 + 0.15 * half_lambert;
        return FragmentOutput(
            vec4<f32>(linear_to_srgb(data.rgb * shade), 1.0),
            vec4<f32>(0.0, 0.0, 0.0, 1.0),
        );
    }

    var color = vec3<f32>(0.85, 0.85, 0.85);
    if ((flags & FLAG_HAS_DYT) != 0u) {
        let band = material.params.x;

        // Diffuse: tone ramp lookup, tinted by MatDif0 (key light diffuse x MatDif).
        // DATA.g pushes the lookup towards shadow (engine approximation).
        let lit = clamp(half_lambert - data.g * SHADE_OFFSET_GAIN, 0.0, 1.0);
        let diffuse = material.mat_dif.rgb * camera.light_diffuse.rgb;
        color = textureSample(dyt_tex, dyt_samp, vec2<f32>(lit, dyt_v(band, DYT_LINE_DIFFUSE))).rgb * diffuse;

        // Specular: SpcCoeff * pow(N.H, SpcPower) through the specular ramp, masked by DATA.a,
        // coloured by MatSpc0 (key light specular x MatSpc).
        let h = normalize(l + v);
        let spc = material.params.y * pow(max(dot(n, h), 0.0), max(material.params.z, 1e-3));
        let spec_tone = textureSample(dyt_tex, dyt_samp, vec2<f32>(clamp(spc, 0.0, 1.0), dyt_v(band, DYT_LINE_SPECULAR))).r;
        let specular = material.mat_spc.rgb * camera.light_specular.rgb;
        color += specular * spec_tone * data.a * SPEC_GAIN;

        // Rim: the scene's view-dependent rim light plus the material's RimCoeff,
        // both shaped by RimPower.
        let fresnel = pow(clamp(1.0 - dot(n, v), 0.0, 1.0), max(material.rim.y, 1e-3));
        let rim = camera.rim_light.rgb + diffuse * material.rim.x;
        color += rim * fresnel * RIM_GAIN;
    }

    if ((flags & FLAG_HAS_DATA) != 0u) {
        // DATA.r encodes manga ink / crease lines (0 = clean, 1 = ink).
        color *= mix(1.0, INK_DARKNESS, clamp(data.r, 0.0, 1.0));
    }

    return FragmentOutput(
        vec4<f32>(linear_to_srgb(color), 1.0),
        vec4<f32>(0.0, 0.0, 0.0, 1.0),
    );
}

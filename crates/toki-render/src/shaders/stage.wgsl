// Engine stand-in for the game's stage shaders, used for the mirror image, the
// floor veil and techniques that cannot run: albedo × optional lightmap ×
// optional vertex color, with UV scrolling, alpha test, reflection clipping
// and distance fog. Like the game's U2_* and T1_* techniques it applies no
// directional light: that is baked into the lightmaps and vertex colors.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    // x: seconds elapsed
    params: vec4<f32>,
    light_diffuse: vec4<f32>,
    light_specular: vec4<f32>,
    rim_light: vec4<f32>,
    // w: 1 when fog is on
    fog_multiply: vec4<f32>,
    fog_add: vec4<f32>,
    // z + w * depth is 1 before the fog starts and 0 where it ends
    fog_range: vec4<f32>,
};

struct Material {
    // xy: uv tile, zw: uv2 tile
    tile: vec4<f32>,
    // xy: uv scroll per second, z: opacity
    scroll: vec4<f32>,
    // x: flags (see FLAG_*)
    flags: vec4<u32>,
    // x: alpha test reference. Eva::EmMaterial::BeginContext tests
    // alpha >= AlphaTest / 255 (D3D CMP_GREATEREQUAL).
    alpha: vec4<f32>,
};

const FLAG_ALPHA_TEST: u32 = 2u;
const FLAG_VERTEX_COLOR: u32 = 4u;
const FLAG_LIGHTMAP: u32 = 8u;
const FLAG_ADDITIVE: u32 = 16u;
const FLAG_OPAQUE: u32 = 32u;
const FLAG_REFLECTION: u32 = 64u;

@group(0) @binding(0) var<uniform> camera: CameraUniform;

@group(1) @binding(0) var<uniform> material: Material;
@group(1) @binding(1) var albedo_tex: texture_2d<f32>;
@group(1) @binding(2) var lightmap_tex: texture_2d<f32>;
@group(1) @binding(3) var samp: sampler;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv2: vec2<f32>,
    @location(4) color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) uv2: vec2<f32>,
    @location(4) color: vec4<f32>,
    @location(5) depth: f32,
};

// The game's fog works on gamma-space colours: blend towards c * multiply + add.
fn apply_fog(linear: vec3<f32>, depth: f32) -> vec3<f32> {
    if (camera.fog_multiply.w == 0.0) {
        return linear;
    }
    let c = pow(max(linear, vec3<f32>(0.0)), vec3<f32>(1.0 / 2.2));
    let clear = clamp(camera.fog_range.z + camera.fog_range.w * depth, 0.0, 1.0);
    let fogged = mix(c * camera.fog_multiply.rgb + camera.fog_add.rgb, c, clear);
    return pow(max(fogged, vec3<f32>(0.0)), vec3<f32>(2.2));
}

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
    var out: VertexOutput;
    out.clip = camera.view_proj * vec4<f32>(v.position, 1.0);
    out.depth = out.clip.w;
    out.world_pos = v.position;
    out.normal = v.normal;
    out.uv = v.uv * material.tile.xy + material.scroll.xy * camera.params.x;
    out.uv2 = v.uv2 * material.tile.zw;
    out.color = v.color;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let flags = material.flags.x;

    // Clip mirrored reflection geometry strictly below the mirror floor plane.
    if ((flags & FLAG_REFLECTION) != 0u && in.world_pos.y > -0.02) {
        discard;
    }

    var color = textureSample(albedo_tex, samp, in.uv);
    let lm = textureSample(lightmap_tex, samp, in.uv2);

    if ((flags & FLAG_VERTEX_COLOR) != 0u) {
        color *= in.color;
    }
    if ((flags & FLAG_LIGHTMAP) != 0u) {
        color = vec4<f32>(color.rgb * lm.rgb, color.a);
    }
    if ((flags & FLAG_ALPHA_TEST) != 0u && color.a < material.alpha.x) {
        discard;
    }

    color = vec4<f32>(linear_to_srgb(apply_fog(color.rgb, in.depth)), color.a);

    let alpha = color.a * material.scroll.z;
    if ((flags & FLAG_OPAQUE) != 0u) {
        return vec4<f32>(color.rgb, 1.0);
    }
    // Additive (AlphaBlendType 1) and subtractive (2) both weight the source by
    // its alpha (Eva BLEND_ADD / BLEND_SUB use SRC_ALPHA, ONE); the pipeline adds
    // or subtracts it.
    if ((flags & FLAG_ADDITIVE) != 0u) {
        return vec4<f32>(color.rgb * alpha, 1.0);
    }
    return vec4<f32>(color.rgb, alpha);
}

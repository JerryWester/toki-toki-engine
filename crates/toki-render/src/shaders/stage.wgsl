// Stage material shader: albedo × optional lightmap × optional vertex color,
// with UV scrolling, alpha test, reflection clipping, and soft directional shading.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    // x: seconds elapsed
    params: vec4<f32>,
    light_diffuse: vec4<f32>,
    light_specular: vec4<f32>,
    rim_light: vec4<f32>,
};

struct Material {
    // xy: uv tile, zw: uv2 tile
    tile: vec4<f32>,
    // xy: uv scroll per second, z: opacity, w: lightmap_scale (2.0 for U2_MUV)
    scroll: vec4<f32>,
    // x: flags (see FLAG_*)
    flags: vec4<u32>,
    // x: alpha test reference. Eva::EmMaterial::BeginContext tests
    // alpha >= AlphaTest / 255 (D3D CMP_GREATEREQUAL).
    alpha: vec4<f32>,
};

const FLAG_UNLIT: u32 = 1u;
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
};

@vertex
fn vs_main(v: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip = camera.view_proj * vec4<f32>(v.position, 1.0);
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
        color = vec4<f32>(color.rgb * lm.rgb * material.scroll.w, color.a);
    }
    if ((flags & FLAG_UNLIT) == 0u) {
        let n = normalize(in.normal);
        let ndotl = max(dot(n, normalize(camera.light_dir.xyz)), 0.0);
        // Lightmapped U2_MUV materials already have ambient/shadow baked in.
        let shade = select(0.76 + 0.24 * ndotl, 0.90 + 0.14 * ndotl, (flags & FLAG_LIGHTMAP) != 0u);
        color = vec4<f32>(color.rgb * shade, color.a);
    }
    if ((flags & FLAG_ALPHA_TEST) != 0u && color.a < material.alpha.x) {
        discard;
    }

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

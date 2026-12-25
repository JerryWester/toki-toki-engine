// VFX billboard, streak, cone, and ribbon/trace shader.
//
// Shares `@group(0) @binding(0)` CameraUniform with the stage and character passes
// and outputs gamma-space color directly into `SCENE_FORMAT` before `PostPass`.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
    params: vec4<f32>,
    light_diffuse: vec4<f32>,
    light_specular: vec4<f32>,
    rim_light: vec4<f32>,
    fog_multiply: vec4<f32>,
    fog_add: vec4<f32>,
    fog_range: vec4<f32>,
};

@group(0) @binding(0) var<uniform> camera: CameraUniform;
@group(1) @binding(0) var vfx_tex: texture_2d<f32>;
@group(1) @binding(1) var vfx_samp: sampler;

struct VertexIn {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(in: VertexIn) -> VertexOut {
    var out: VertexOut;
    out.clip_pos = camera.view_proj * vec4<f32>(in.position, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    let tex = textureSample(vfx_tex, vfx_samp, in.uv);
    let col = tex * in.color;
    if (col.a <= 0.002) {
        discard;
    }
    return col;
}

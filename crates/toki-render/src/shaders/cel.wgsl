// Starter Dragon Ball-inspired cel-shaded 3D shader.
// Combines stepped toon diffuse shading with a crisp rim highlight.

struct CameraUniform {
    view_proj: mat4x4<f32>,
    camera_pos: vec4<f32>,
    light_dir: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> camera: CameraUniform;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
};

struct InstanceInput {
    @location(2) model_0: vec4<f32>,
    @location(3) model_1: vec4<f32>,
    @location(4) model_2: vec4<f32>,
    @location(5) model_3: vec4<f32>,
    @location(6) color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_normal: vec3<f32>,
    @location(2) base_color: vec4<f32>,
};

@vertex
fn vs_main(v: VertexInput, inst: InstanceInput) -> VertexOutput {
    let model = mat4x4<f32>(inst.model_0, inst.model_1, inst.model_2, inst.model_3);
    let world_pos = (model * vec4<f32>(v.position, 1.0)).xyz;
    let normal_mat = mat3x3<f32>(inst.model_0.xyz, inst.model_1.xyz, inst.model_2.xyz);
    let world_normal = normalize(normal_mat * v.normal);

    var out: VertexOutput;
    out.clip_position = camera.view_proj * vec4<f32>(world_pos, 1.0);
    out.world_pos = world_pos;
    out.world_normal = world_normal;
    out.base_color = inst.color;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let n = normalize(in.world_normal);
    let l = normalize(camera.light_dir.xyz);
    let v = normalize(camera.camera_pos.xyz - in.world_pos);

    let ndotl = dot(n, l);

    // Three-band anime/XV2 cel-shading ramp.
    var shade: f32;
    if (ndotl > 0.55) {
        shade = 1.05;
    } else if (ndotl > 0.12) {
        shade = 0.78;
    } else {
        shade = 0.48;
    }

    // Cool sky-tinted ambient shadow + warm rim highlight.
    let rim = pow(clamp(1.0 - max(dot(n, v), 0.0), 0.0, 1.0), 3.2);
    let rim_boost = step(0.45, rim) * 0.25 * max(ndotl + 0.3, 0.0);

    let lit = in.base_color.rgb * shade + vec3<f32>(0.95, 0.92, 0.85) * rim_boost;
    return vec4<f32>(lit, in.base_color.a);
}

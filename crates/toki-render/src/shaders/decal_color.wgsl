// The game's `DecalColor`: the texture times the vertex colour. See builtin_shader.rs.

// `g_mWVP_VS`, by rows.
@group(0) @binding(0) var<uniform> world_view_projection: array<vec4<f32>, 4>;
@group(0) @binding(1) var image: texture_2d<f32>;
@group(0) @binding(2) var image_sampler: sampler;

struct Vertex {
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct Vary {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

struct Targets {
    @location(0) color: vec4<f32>,
    @location(1) glow: vec4<f32>,
};

@vertex
fn vs_main(v: Vertex) -> Vary {
    let p = vec4(v.position, 1.0);
    let m = world_view_projection;
    return Vary(vec4(dot(p, m[0]), dot(p, m[1]), dot(p, m[2]), dot(p, m[3])), v.uv, v.color);
}

@fragment
fn ps_main(v: Vary) -> Targets {
    // No glow of its own, and it covers the glow behind it whatever its alpha.
    return Targets(textureSample(image, image_sampler, v.uv) * v.color, vec4(0.0, 0.0, 0.0, 1.0));
}

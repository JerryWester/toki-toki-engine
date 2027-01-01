// The heat haze of moves: squares that show the scene from a place nearby, which a noise picture
// picks (`ps_HeatShimmerParticle_SM3_S3` of YEBIS). See heat_haze.rs.

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var depth: texture_depth_2d;
@group(0) @binding(2) var noise: texture_2d<f32>;
@group(0) @binding(3) var picture_sampler: sampler;
@group(0) @binding(4) var noise_sampler: sampler;

// The noise is read a second time at a finer scale and with less weight.
const FINE_SCALE: f32 = 2.7;
const FINE_WEIGHT: f32 = 0.28;

// A shorter way than this bends nothing.
const SHORTEST_WAY: f32 = 0.01;

struct Vertex {
    @location(0) position: vec4<f32>,
    // From -1 to 1 within the square.
    @location(1) corner: vec2<f32>,
    @location(2) noise_uv: vec2<f32>,
    // From the noise to a way on the picture.
    @location(3) turn: vec4<f32>,
    // How far the picture is bent, the depth of the square, and one divided by how much less deep
    // the haze ends in front of it.
    @location(4) strength: f32,
    @location(5) depth: f32,
    @location(6) softness: f32,
};

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) corner: vec2<f32>,
    @location(1) noise_uv: vec2<f32>,
    @location(2) turn: vec4<f32>,
    @location(3) strength: f32,
    @location(4) depth: f32,
    @location(5) softness: f32,
};

@vertex
fn vs_haze(v: Vertex) -> Varyings {
    return Varyings(v.position, v.corner, v.noise_uv, v.turn, v.strength, v.depth, v.softness);
}

// The round falloff of a square (the 64x64 picture made at 0x1800ce985).
fn falloff(corner: vec2<f32>) -> f32 {
    let r = length(corner);
    return exp(r * r / -0.346021) * clamp(4.0 * (1.0 - r), 0.0, 1.0);
}

fn noise_at(uv: vec2<f32>) -> vec2<f32> {
    return textureSampleLevel(noise, noise_sampler, uv, 0.0).rg * 2.0 - 1.0;
}

// How much of the haze is left in front of what the scene has at a pixel. It is below 0 where
// that is in front of all of the haze.
fn room(pixel: vec2<i32>, in: Varyings) -> f32 {
    return (textureLoad(depth, pixel, 0) - in.depth) * in.softness + 1.0;
}

@fragment
fn fs_haze(in: Varyings) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(picture));
    let n = noise_at(in.noise_uv) + noise_at(in.noise_uv * FINE_SCALE) * FINE_WEIGHT;
    let way = vec2<f32>(dot(in.turn.xy, n), dot(in.turn.zw, n));
    let long = length(way);
    let shown = clamp(room(vec2<i32>(in.position.xy), in), 0.0, 1.0) * falloff(in.corner);
    let amount = clamp(long - SHORTEST_WAY, 0.0, 1.0) * in.strength * shown;
    // Less than half a pixel.
    if amount * size.y < 0.5 {
        discard;
    }
    let uv = in.position.xy / size + way / long * amount;
    let pixel = clamp(vec2<i32>(uv * size), vec2<i32>(0), vec2<i32>(size) - 1);
    if room(pixel, in) < 0.0 {
        discard;
    }
    return textureSampleLevel(picture, picture_sampler, uv, 0.0);
}

// The scene itself, to read from while it is drawn into.
@vertex
fn vs_copy(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_copy(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(picture, vec2<i32>(position.xy), 0);
}

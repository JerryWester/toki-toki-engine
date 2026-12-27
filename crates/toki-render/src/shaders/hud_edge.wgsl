// The outline around the fighters while the player looks through the scouter.
// See hud_edge.rs.

struct Lens {
    near: f32,
    far: f32,
}

@group(0) @binding(0) var depth_buffer: texture_depth_2d;
@group(0) @binding(1) var without_fighters: texture_2d<f32>;
@group(0) @binding(2) var<uniform> lens: Lens;

@group(0) @binding(3) var outline: texture_2d<f32>;

// Pixels from a pixel to the ones that say how far away the fighter is.
const REACH: i32 = 6;
// The line is `WIDEST` pixels up to `NEAR` metres and `WIDEST - NARROWER` from
// `NEAR + RANGE` on.
const WIDEST: f32 = 6.0;
const NARROWER: f32 = 3.0;
const NEAR: f32 = 5.0;
const RANGE: f32 = 45.0;
const COLOR: vec3<f32> = vec3<f32>(1.0, 1.0, 0.0);

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@fragment
fn fs_copy_depth(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(depth_buffer, vec2<i32>(position.xy), 0), 0.0, 0.0, 1.0);
}

fn inside(at: vec2<i32>) -> vec2<i32> {
    return clamp(at, vec2<i32>(0), vec2<i32>(textureDimensions(depth_buffer)) - 1);
}

fn is_fighter(at: vec2<i32>) -> bool {
    let place = inside(at);
    return textureLoad(depth_buffer, place, 0) < textureLoad(without_fighters, place, 0).r;
}

@fragment
fn fs_outline(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    var ways = array<vec2<i32>, 4>(
        vec2<i32>(1, 0),
        vec2<i32>(-1, 0),
        vec2<i32>(0, 1),
        vec2<i32>(0, -1),
    );
    var depth = 1.0;
    for (var i = 0; i < 4; i++) {
        depth = min(depth, textureLoad(depth_buffer, inside(at + ways[i] * REACH), 0));
    }
    let distance = lens.near * lens.far / (lens.far - depth * (lens.far - lens.near));
    let width = i32(round(WIDEST - NARROWER * saturate((distance - NEAR) / RANGE)));
    var is_near_fighter = false;
    for (var i = 0; i < 4; i++) {
        is_near_fighter = is_near_fighter || is_fighter(at + ways[i] * width);
    }
    return vec4<f32>(f32(is_near_fighter && !is_fighter(at)), 0.0, 0.0, 1.0);
}

@fragment
fn fs_merge(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return vec4<f32>(COLOR, textureLoad(outline, vec2<i32>(position.xy), 0).r);
}

// The glowing outline around fighters. See chara_edge.rs.

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

@group(0) @binding(0) var<uniform> glow: vec4<f32>;

@fragment
fn fs_map() -> @location(0) vec4<f32> {
    return glow;
}

@group(0) @binding(1) var fighters: texture_2d<f32>;

// The defaults of `EffectEdgeCommonParam`, which the game never changes: how
// many pixels of the scene the outline reaches, and how bright it is.
const REACH: f32 = 4.0;
const BRIGHTNESS: f32 = 10.0;
// The picture that this is drawn into is a quarter as wide (`low_rez.rs`).
const HALVINGS: u32 = 2u;

fn fighter_at(place: vec2<f32>) -> vec4<f32> {
    let size = vec2<i32>(textureDimensions(fighters));
    return textureLoad(fighters, clamp(vec2<i32>(floor(place)), vec2<i32>(0), size - 1), 0);
}

// The technique `EDGELINE_VFX`.
@fragment
fn fs_glow(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = textureDimensions(fighters);
    let small = max(size >> vec2<u32>(HALVINGS), vec2<u32>(1u));
    let at = position.xy * vec2<f32>(size) / vec2<f32>(small);
    if (fighter_at(at).a > 0.0) {
        discard;
    }
    var sum = vec3<f32>(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            sum += fighter_at(at + vec2<f32>(f32(x), f32(y)) * REACH).rgb;
        }
    }
    return vec4<f32>(saturate(sum * BRIGHTNESS / 8.0), 0.0);
}

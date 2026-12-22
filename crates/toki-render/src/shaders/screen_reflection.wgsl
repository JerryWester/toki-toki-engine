// Mirrors the scenery on screen in the ground plane. See screen_reflection.rs.

struct Trace {
    // Up in view space, and the camera's height above the ground.
    plane: vec4<f32>,
    // Screen edge slopes (x, y), then depth = z + w / distance.
    lens: vec4<f32>,
}

@group(0) @binding(0) var<uniform> trace: Trace;
@group(0) @binding(1) var scene: texture_2d<f32>;
@group(0) @binding(2) var depth_buffer: texture_depth_2d;

@group(0) @binding(0) var traced: texture_2d<f32>;
@group(0) @binding(1) var traced_sampler: sampler;

struct Vary {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Vary {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Vary(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

// Steps up the screen, two screen heights' worth over 45 lines.
const STEPS: i32 = 45;
const LINES_PER_UNIT: f32 = 22.5;
// How far off the mirrored ray a surface may be: the detour through it, in
// world units.
const TOLERANCE: f32 = 0.05;
// Surfaces further away than this are backdrop, which the mirror scenery
// already covers.
const BACKDROP: f32 = 200.0;
// How much of the traced image shows, measured in a video of the game.
const STRENGTH: f32 = 0.5;

@fragment
fn fs_trace(in: Vary) -> @location(0) vec4<f32> {
    let ndc = in.uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let ray = vec3<f32>(ndc * trace.lens.xy, 1.0);
    let up = trace.plane.xyz;
    let floor_distance = -trace.plane.w / dot(ray, up);
    if floor_distance <= 0.0 {
        return vec4<f32>(0.0);
    }
    let origin = ray * floor_distance;
    let direction = reflect(normalize(ray), up);
    let size = vec2<f32>(textureDimensions(depth_buffer));

    for (var i = 1; i < STEPS; i++) {
        // Where the mirrored ray crosses this line of the screen.
        let slope = (ndc.y + f32(i) / LINES_PER_UNIT) * trace.lens.y;
        let along = (slope * origin.z - origin.y) / (direction.y - slope * direction.z);
        let point = origin + direction * along;
        if along < 0.0 || point.z <= 0.0 {
            break;
        }
        let at = point.xy / (point.z * trace.lens.xy);
        let uv = at * vec2<f32>(0.5, -0.5) + 0.5;
        if any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0)) {
            break;
        }
        let texel = vec2<i32>(uv * size);
        let depth = textureLoad(depth_buffer, texel, 0);
        if depth >= 1.0 {
            continue;
        }
        let distance = trace.lens.w / (depth - trace.lens.z);
        let surface = vec3<f32>(at * trace.lens.xy * distance, distance) - origin;
        if distance > BACKDROP {
            continue;
        }
        if point.z >= distance && length(surface) - dot(surface, direction) < TOLERANCE {
            // Fades out towards the top of the screen.
            return vec4<f32>(textureLoad(scene, texel, 0).rgb, smoothstep(0.0, 0.1, uv.y));
        }
    }
    return vec4<f32>(0.0);
}

// Averages the four diagonal neighbours (the game's CarrotBlur) as the traced
// image goes onto the mirror scenery. Colours are weighted by their alpha, so
// that empty pixels do not darken edges.
@fragment
fn fs_merge(in: Vary) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(traced));
    var sum = vec4<f32>(0.0);
    for (var i = 0u; i < 4u; i++) {
        let corner = vec2<f32>(vec2<u32>(i & 1u, i >> 1u)) * 2.0 - 1.0;
        let c = textureSampleLevel(traced, traced_sampler, in.uv + corner * texel, 0.0);
        sum += vec4<f32>(c.rgb * c.a, c.a) * 0.25;
    }
    return sum * STRENGTH;
}

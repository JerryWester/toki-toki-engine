// Draws the particles that fill a stage (XG::MassPtcl). Written by hand after
// the game's GPUParticleRenderRound, GPUParticleRenderConfetti and
// GPUParticleRenderGrass, whose vertex shaders read a structured buffer.

struct Look {
    view_proj: mat4x4<f32>,
    // The camera's right and up in world space.
    right: vec3<f32>,
    size: f32,
    up: vec3<f32>,
    glare: f32,
    // Unit vector towards the stage's light.
    light: vec3<f32>,
    color: vec3<f32>,
    // g_vTone_PS: colour and threshold of the glow.
    tone: vec4<f32>,
};

@group(0) @binding(0) var<uniform> look: Look;
@group(0) @binding(1) var picture: texture_2d<f32>;
@group(0) @binding(2) var picture_sampler: sampler;

struct Particle {
    @location(0) position: vec3<f32>,
    @location(1) random: u32,
    @location(2) previous: vec3<f32>,
};

struct Target {
    @location(0) color: vec4<f32>,
    @location(1) glare: vec4<f32>,
};

const PI: f32 = 3.1415927;
// 1 / 2^32
const SHARE: f32 = 2.3283064e-10;

fn target_of(color: vec4<f32>) -> Target {
    let glow = (color.rgb * look.glare - look.tone.w) * look.tone.xyz;
    return Target(color, vec4<f32>(glow, color.a));
}

// The corners of a square with sides of 1, as a strip.
fn corner(index: u32) -> vec2<f32> {
    return vec2<f32>(f32(index >> 1u) - 0.5, 0.5 - f32(index & 1u));
}

fn unit_or(v: vec3<f32>, fallback: vec3<f32>) -> vec3<f32> {
    let squared = dot(v, v);
    return select(fallback, v * inverseSqrt(max(squared, 1e-30)), squared > 1e-20);
}

// Snow and embers: discs that face the camera.

struct RoundVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) place: vec2<f32>,
};

@vertex
fn vs_round(@builtin(vertex_index) index: u32, p: Particle) -> RoundVertex {
    let c = corner(index);
    let world = p.position + (look.right * c.x + look.up * c.y) * look.size;
    return RoundVertex(look.view_proj * vec4<f32>(world, 1.0), c * 2.0);
}

@fragment
fn fs_round(in: RoundVertex) -> Target {
    if (dot(in.place, in.place) > 1.0) {
        discard;
    }
    return target_of(vec4<f32>(look.color, 1.0));
}

// Confetti: paper that tumbles over as it falls, half a turn for each of its
// own lengths, in one of seven colours.

struct ConfettiVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) @interpolate(flat) color: vec3<f32>,
    @location(1) @interpolate(flat) light: f32,
};

@vertex
fn vs_confetti(@builtin(vertex_index) index: u32, p: Particle) -> ConfettiVertex {
    let up = vec3<f32>(0.0, 1.0, 0.0);
    let moved = p.position - p.previous;
    let ahead = unit_or(vec3<f32>(moved.x, 0.0, moved.z), vec3<f32>(1.0, 0.0, 0.0));
    let side = cross(ahead, up);
    let tumble = p.position.y / look.size * PI;
    let normal = sin(tumble) * up - cos(tumble) * ahead;
    let along = cos(tumble) * up + sin(tumble) * ahead;
    let turn = f32(p.random) * SHARE * 2.0 * PI;
    let x = cos(turn) * side - sin(turn) * along;
    let y = sin(turn) * side + cos(turn) * along;

    let c = corner(index) * look.size;
    let world = p.position + x * c.x + y * c.y;
    // Red, green, yellow, blue, magenta, cyan and twice white.
    let k = min((p.random & 7u) + 1u, 7u);
    let color = vec3<f32>(f32(k & 1u), f32((k >> 1u) & 1u), f32(k >> 2u));
    return ConfettiVertex(
        look.view_proj * vec4<f32>(world, 1.0),
        color,
        -dot(normal, look.light),
    );
}

@fragment
fn fs_confetti(in: ConfettiVertex, @builtin(front_facing) front: bool) -> Target {
    let light = saturate(select(-in.light, in.light, front));
    return target_of(vec4<f32>(in.color * (light + 0.5), 1.0));
}

// Grass: one of four pictures of blades, which rolls around the way it flies.

struct GrassVertex {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_grass(@builtin(vertex_index) index: u32, p: Particle) -> GrassVertex {
    let behind = unit_or(p.previous - p.position, vec3<f32>(0.0, -1.0, 0.0));
    let a = unit_or(vec3<f32>(0.0, behind.z, -behind.y), vec3<f32>(0.0, 0.0, 1.0));
    let b = cross(behind, a);
    // Half a turn for eight of its lengths away from the middle of the stage.
    let way = select(-1.0, 1.0, (p.random & 2u) != 0u);
    let roll = length(p.position.xz) / look.size * way * PI / 8.0;
    let flat_side = cos(roll) * b + sin(roll) * a;
    // Up to an eighth of a turn askew.
    let skew = f32(p.random) * SHARE * PI / 2.0 - PI / 4.0;
    let x = cos(skew) * flat_side - sin(skew) * behind;
    let y = cos(skew) * behind + sin(skew) * flat_side;

    let c = corner(index);
    let world = p.position + (x * c.x + y * c.y) * look.size;
    let tile = vec2<f32>(f32((p.random >> 4u) & 1u), f32((p.random >> 5u) & 1u));
    let uv = (vec2<f32>(c.x + 0.5, 0.5 - c.y) + tile) * 0.5;
    return GrassVertex(look.view_proj * vec4<f32>(world, 1.0), uv);
}

@fragment
fn fs_grass(in: GrassVertex) -> Target {
    let color = textureSample(picture, picture_sampler, in.uv);
    return target_of(vec4<f32>(color.rgb * 0.5, color.a));
}

// Moves and emits the particles that fill a stage (XG::MassPtcl). Written by
// hand after the game's GPUParticleUpdate_CS and GPUParticleEmitCylinder_CS,
// which use append buffers and so have no direct counterpart in WGSL. All
// particles of a preset live equally long, so a ring of slots takes their place.

struct Particle {
    position: vec3<f32>,
    random: u32,
    velocity: vec3<f32>,
    // Where it was one step ago.
    previous: vec3<f32>,
};

struct Step {
    // First slot and number of the particles to move, then the same of those to emit.
    move_first: u32,
    move_count: u32,
    emit_first: u32,
    emit_count: u32,
    // Middle of the upright cylinder that particles start in.
    position: vec3<f32>,
    radius: f32,
    velocity: vec3<f32>,
    // Largest angle between `velocity` and the way a particle starts.
    spread: f32,
    gravity: vec3<f32>,
    height: f32,
    curl_scale: vec3<f32>,
    curl_velocity: f32,
    curl_offset: vec3<f32>,
    // Loudness of each octave of the noise, relative to the one before.
    persistence: f32,
    // The curl wears off between these speeds of the particle.
    fade_start: f32,
    fade_end: f32,
    octaves: u32,
    wavelength: f32,
    resistance: f32,
    seconds: f32,
    seed: u32,
};

@group(0) @binding(0) var<uniform> params: Step;
@group(0) @binding(1) var<storage, read_write> particles: array<Particle>;
// Ken Perlin's permutation of 0..256, four to a vector.
@group(0) @binding(2) var<uniform> permutation: array<vec4<u32>, 64>;

fn permute(i: u32) -> u32 {
    let k = i & 255u;
    return permutation[k / 4u][k % 4u];
}

// The dot product of `d` with one of the twelve directions to the edges of a cube.
fn gradient(hash: u32, d: vec3<f32>) -> f32 {
    let k = hash % 12u;
    let a = select(d.x, d.y, k >= 8u);
    let b = select(d.z, d.y, k < 4u);
    return select(-a, a, (k & 1u) == 0u) + select(-b, b, (k & 2u) == 0u);
}

// Perlin noise, with 3t^2 - 2t^3 between the lattice points.
fn noise(p: vec3<f32>) -> f32 {
    let cell = floor(p);
    let d = p - cell;
    let i = vec3<u32>(vec3<i32>(cell) & vec3<i32>(255));
    let t = d * d * (3.0 - 2.0 * d);
    // Values at the corners: x is the same within a vector, (y, z) goes
    // through (0, 0), (0, 1), (1, 0), (1, 1).
    var sides: array<vec4<f32>, 2>;
    for (var corner = 0u; corner < 8u; corner++) {
        let c = vec3<u32>(corner >> 2u, (corner >> 1u) & 1u, corner & 1u);
        let hash = permute(i.x + c.x + permute(i.y + c.y + permute(i.z + c.z)));
        sides[c.x][corner & 3u] = gradient(hash, d - vec3<f32>(c));
    }
    let along_x = mix(sides[0], sides[1], t.x);
    let along_y = mix(along_x.xy, along_x.zw, t.y);
    return mix(along_y.x, along_y.y, t.z);
}

// Three independent fields of noise; each octave has twice the frequency.
fn potential(p: vec3<f32>) -> vec3<f32> {
    var sum = vec3<f32>(0.0);
    var weight = 0.0;
    var amplitude = 1.0;
    var frequency = 1.0 / params.wavelength;
    for (var octave = 0u; octave < params.octaves; octave++) {
        sum += amplitude * vec3<f32>(
            noise(p * frequency),
            noise((p + 64.0) * frequency),
            noise((p + 128.0) * frequency),
        );
        weight += amplitude;
        amplitude *= params.persistence;
        frequency *= 2.0;
    }
    return sum / weight;
}

fn unit(v: vec3<f32>) -> vec3<f32> {
    return v * inverseSqrt(max(dot(v, v), 1e-30));
}

// The way the air swirls at a place: the curl of the potential, so that
// particles neither gather nor thin out.
fn swirl(position: vec3<f32>) -> vec3<f32> {
    let p = position / params.curl_scale - params.curl_offset;
    let one = vec2<f32>(1.0, 0.0);
    let dx = potential(p + one.xyy) - potential(p - one.xyy);
    let dy = potential(p + one.yxy) - potential(p - one.yxy);
    let dz = potential(p + one.yyx) - potential(p - one.yyx);
    return unit(vec3<f32>(dy.z - dz.y, dz.x - dx.z, dx.y - dy.x));
}

// How much of the swirl a particle with this speed feels.
fn swirl_share(speed: f32) -> f32 {
    if (params.fade_end == params.fade_start) {
        return select(1.0, 0.0, speed >= params.fade_start);
    }
    return 1.0 - smoothstep(params.fade_start, params.fade_end, speed);
}

fn slot(first: u32, i: u32) -> u32 {
    return (first + i) % arrayLength(&particles);
}

@compute @workgroup_size(64)
fn move_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.move_count) {
        return;
    }
    let at = slot(params.move_first, id.x);
    let p = particles[at];
    var flow = vec3<f32>(0.0);
    if (params.curl_velocity != 0.0) {
        flow = swirl(p.position) * params.curl_velocity * swirl_share(length(p.velocity));
    }
    let acceleration = params.gravity - p.velocity * params.resistance;
    let velocity = p.velocity + acceleration * params.seconds;
    particles[at].velocity = velocity;
    particles[at].previous = p.position;
    particles[at].position = p.position + (velocity + flow) * params.seconds;
}

fn xorshift(value: u32) -> u32 {
    var x = value;
    x ^= x << 13u;
    x ^= x >> 17u;
    x ^= x << 5u;
    return x;
}

const TURN: f32 = 6.2831853;

// 0 to 1.
fn share(random: u32) -> f32 {
    return f32(random) * 2.3283064e-10;
}

@compute @workgroup_size(64)
fn emit_particles(@builtin(global_invocation_id) id: vec3<u32>) {
    if (id.x >= params.emit_count) {
        return;
    }
    let a = xorshift((id.x * 0x9e3779b1u) ^ params.seed);
    let b = xorshift(a);
    let c = xorshift(b);
    let d = xorshift(c);
    let e = xorshift(d);

    let distance = sqrt(share(a)) * params.radius;
    let angle = share(b) * TURN;
    let place = vec3<f32>(
        distance * cos(angle),
        (share(c) - 0.5) * params.height,
        distance * sin(angle),
    );

    // Any way within the cone around `velocity`, all equally likely.
    var velocity = params.velocity;
    let speed = length(velocity);
    if (speed > 0.0 && params.spread > 0.0) {
        let ahead = velocity / speed;
        let up = select(vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, -1.0, 0.0), abs(ahead.x) > 0.5);
        let side = normalize(cross(up, ahead));
        let other = normalize(cross(side, ahead));
        let along = 1.0 - share(d) * (1.0 - cos(params.spread));
        let across = sqrt(max(1.0 - along * along, 0.0));
        let turn = share(e) * TURN;
        velocity = speed
            * (ahead * along + (other * sin(turn) + side * cos(turn)) * across);
    }

    let position = params.position + place;
    let at = slot(params.emit_first, id.x);
    particles[at].position = position;
    particles[at].random = e;
    particles[at].velocity = velocity;
    particles[at].previous = position;
}

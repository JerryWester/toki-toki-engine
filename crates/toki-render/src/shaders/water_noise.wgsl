// The moving height map of enhanced water. See water_noise.rs.
//
// Written from `CARROT_Noise_CS`, with the values the game gives it: type 0,
// plain gradient noise ("improved noise", Ken Perlin, 2002) with the time as
// its third axis. The other type, several octaves of it, is never picked.

struct Noise {
    // x: seconds.
    time: vec4<f32>,
}

@group(0) @binding(0) var<uniform> noise: Noise;

// Ken Perlin's permutation of 0 to 255, four to a vector.
const PERMUTATION = array<vec4<u32>, 64>(
    vec4(151, 160, 137, 91), vec4(90, 15, 131, 13), vec4(201, 95, 96, 53), vec4(194, 233, 7, 225),
    vec4(140, 36, 103, 30), vec4(69, 142, 8, 99), vec4(37, 240, 21, 10), vec4(23, 190, 6, 148),
    vec4(247, 120, 234, 75), vec4(0, 26, 197, 62), vec4(94, 252, 219, 203), vec4(117, 35, 11, 32),
    vec4(57, 177, 33, 88), vec4(237, 149, 56, 87), vec4(174, 20, 125, 136), vec4(171, 168, 68, 175),
    vec4(74, 165, 71, 134), vec4(139, 48, 27, 166), vec4(77, 146, 158, 231), vec4(83, 111, 229, 122),
    vec4(60, 211, 133, 230), vec4(220, 105, 92, 41), vec4(55, 46, 245, 40), vec4(244, 102, 143, 54),
    vec4(65, 25, 63, 161), vec4(1, 216, 80, 73), vec4(209, 76, 132, 187), vec4(208, 89, 18, 169),
    vec4(200, 196, 135, 130), vec4(116, 188, 159, 86), vec4(164, 100, 109, 198), vec4(173, 186, 3, 64),
    vec4(52, 217, 226, 250), vec4(124, 123, 5, 202), vec4(38, 147, 118, 126), vec4(255, 82, 85, 212),
    vec4(207, 206, 59, 227), vec4(47, 16, 58, 17), vec4(182, 189, 28, 42), vec4(223, 183, 170, 213),
    vec4(119, 248, 152, 2), vec4(44, 154, 163, 70), vec4(221, 153, 101, 155), vec4(167, 43, 172, 9),
    vec4(129, 22, 39, 253), vec4(19, 98, 108, 110), vec4(79, 113, 224, 232), vec4(178, 185, 112, 104),
    vec4(218, 246, 97, 228), vec4(251, 34, 242, 193), vec4(238, 210, 144, 12), vec4(191, 179, 162, 241),
    vec4(81, 51, 145, 235), vec4(249, 14, 239, 107), vec4(49, 192, 214, 31), vec4(181, 199, 106, 157),
    vec4(184, 84, 204, 176), vec4(115, 121, 50, 45), vec4(127, 4, 150, 254), vec4(138, 236, 205, 93),
    vec4(222, 114, 67, 29), vec4(24, 72, 243, 141), vec4(128, 195, 78, 66), vec4(215, 61, 156, 180),
);

const SIZE: f32 = 512.0;
// `tex_scale`: cells of noise across the image.
const CELLS: f32 = 20.0;
// Where in the noise the image begins: what the shader makes of `rand_seed` 1
// (a step of xorshift, 270369, over 100, its whole part kept below 256).
const START: f32 = 143.69;

fn permute(i: i32) -> i32 {
    let k = u32(i) & 255u;
    var table = PERMUTATION;
    return i32(table[k >> 2u][k & 3u]);
}

// The dot product with one of the 12 directions to the edges of a cube.
fn slope(hash: i32, p: vec3<f32>) -> f32 {
    let h = permute(hash) % 12;
    let signs = vec2<f32>(f32(1 - 2 * (h & 1)), f32(1 - (h & 2)));
    if h < 4 {
        return dot(p.xy, signs);
    } else if h < 8 {
        return dot(p.xz, signs);
    }
    return dot(p.yz, signs);
}

fn gradient_noise(p: vec3<f32>) -> f32 {
    let cell = vec3<i32>(floor(p)) & vec3<i32>(255);
    let f = fract(p);
    let t = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    var along_x: array<f32, 4>;
    for (var i = 0; i < 4; i++) {
        let y = i & 1;
        let z = i >> 1u;
        let h = cell.y + y + permute(cell.z + z);
        let q = f - vec3<f32>(0.0, f32(y), f32(z));
        let a = slope(cell.x + permute(h), q);
        let b = slope(cell.x + 1 + permute(h), q - vec3<f32>(1.0, 0.0, 0.0));
        along_x[i] = mix(a, b, t.x);
    }
    return mix(mix(along_x[0], along_x[1], t.y), mix(along_x[2], along_x[3], t.y), t.z);
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let uv = floor(position.xy) / SIZE;
    let at = uv * CELLS + START;
    // Blends into the noise one image further along, so that the image repeats
    // without a seam.
    var height = 0.0;
    for (var i = 0; i < 4; i++) {
        let next = vec2<f32>(f32(i & 1), f32(i >> 1u));
        let share = mix(uv, 1.0 - uv, next);
        height += gradient_noise(vec3<f32>(at + next * CELLS, noise.time.x)) * share.x * share.y;
    }
    return vec4<f32>(vec3<f32>(height * 0.5 + 0.5), 1.0);
}

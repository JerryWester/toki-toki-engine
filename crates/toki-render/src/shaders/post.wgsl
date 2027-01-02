// The passes of a battle frame's post-processing. `fs_radial_blur` runs while a
// move blurs the picture, `fs_fxaa` smooths edges, `fs_bright` finds what glows, glare.wgsl blurs it, and `fs_main` screens the
// result to the smoothed scene and applies the stage's colour correction matrix. The scene image holds
// gamma-space colour like the game's.

struct PostUniform {
    color_correction: mat4x4<f32>,
    // x: factor of the summed blur levels, y: threshold of the bright pass,
    // z: 1 / white point squared, w: 1 when there is bloom
    glare: vec4<f32>,
    // x: 1 when the output is an sRGB target, which encodes what it is given
    output: vec4<u32>,
    // Where the blur of each place ends, for x and y from -1 to 1
    blur: mat3x3<f32>,
    // x: factor of the light, 1 unless a move flashes
    // y: steepness of the logarithmic tone curve, 0 while a move flashes
    exposure: vec4<f32>,
};

@group(0) @binding(0) var<uniform> post: PostUniform;
// `fs_main`: the scene after `fs_fxaa`.
@group(0) @binding(1) var scene_tex: texture_2d<f32>;
// `fs_bright`: the picture of glow factors. `fs_main`: the blurred bloom.
@group(0) @binding(2) var glare_tex: texture_2d<f32>;
@group(0) @binding(3) var samp: sampler;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

// One triangle that covers the screen.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    var out: VsOut;
    out.position = vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
    out.uv = vec2<f32>(uv.x, 1.0 - uv.y);
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(
        pow((c + 0.055) / 1.055, vec3<f32>(2.4)),
        c / 12.92,
        c <= vec3<f32>(0.04045),
    );
}

// Inverse of extended Reinhard `y = x * (1 + x * inv_w2) / (1 + x)` for y in [0, 1].
// Rationalized form avoids cancellation near y = 0 and division by zero at y = 1.
fn inv_reinhard(y: vec3<f32>, inv_w2: f32) -> vec3<f32> {
    let c = clamp(y, vec3<f32>(0.0), vec3<f32>(1.0));
    let one_minus = 1.0 - c;
    return (2.0 * c) / (one_minus + sqrt(one_minus * one_minus + 4.0 * c * inv_w2));
}

// Extended Reinhard.
fn reinhard(x: vec3<f32>, inv_w2: f32) -> vec3<f32> {
    return min(x * (1.0 + x * inv_w2) / (1.0 + x), vec3<f32>(1.0));
}

// Undoes the scene's tone curve. Outside of flashes that is YEBIS's logarithmic
// one, `y = log(1 + x * (exp(k) - 1) / white) / k`.
fn undo_tone_curve(y: vec3<f32>) -> vec3<f32> {
    let k = post.exposure.y;
    if (k == 0.0) {
        return inv_reinhard(y, post.glare.z);
    }
    return (exp(y * k) - 1.0) / ((exp(k) - 1.0) * sqrt(post.glare.z));
}

// The bloom's source, far smaller than the scene: each pixel averages a grid of
// taps over the area it covers. The tone curve is undone before the threshold,
// so a white pixel counts about 14 times as much as a middle grey one.
@fragment
fn fs_bright(in: VsOut) -> @location(0) vec4<f32> {
    let area = fwidth(in.uv);
    var scene = vec3<f32>(0.0);
    var glow = vec3<f32>(0.0);
    for (var i = 0; i < 16; i++) {
        let cell = (vec2<f32>(f32(i % 4), f32(i / 4)) - 1.5) / 4.0;
        let uv = in.uv + cell * area;
        scene += textureSampleLevel(scene_tex, samp, uv, 0.0).rgb;
        glow += textureSampleLevel(glare_tex, samp, uv, 0.0).rgb;
    }
    let light = undo_tone_curve(scene / 16.0) * post.exposure.x;
    let level = dot(light, vec3<f32>(1.0 / 3.0));
    let kept = max(level - post.glare.y, 0.0) / (level + 1e-6);
    return vec4<f32>(light * kept * glow / 16.0, 1.0);
}

// Brightness as the game's edge smoothing weighs it.
fn brightness(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.298912, 0.586611, 0.114478));
}

// FXAA II: blurs along an edge, not across it. Written after the published
// algorithm with the numbers of `ps_Fxaa2` in render_pass_x64.dll. Where the
// four corners are read (vertex shader constants there) is the published
// default.
@fragment
fn fs_fxaa(in: VsOut) -> @location(0) vec4<f32> {
    let texel = 1.0 / vec2<f32>(textureDimensions(scene_tex));
    let near = in.uv - 0.75 * texel;
    let far = in.uv + 0.25 * texel;
    let nw = brightness(textureSampleLevel(scene_tex, samp, near, 0.0).rgb);
    let ne = brightness(textureSampleLevel(scene_tex, samp, vec2<f32>(far.x, near.y), 0.0).rgb);
    let sw = brightness(textureSampleLevel(scene_tex, samp, vec2<f32>(near.x, far.y), 0.0).rgb);
    let se = brightness(textureSampleLevel(scene_tex, samp, far, 0.0).rgb);
    let middle = textureSampleLevel(scene_tex, samp, in.uv, 0.0);
    let m = brightness(middle.rgb);

    let across = vec2<f32>((sw + se) - (nw + ne), (nw + sw) - (ne + se));
    let calm = max((nw + ne + sw + se) / 32.0, 1.0 / 128.0);
    let scale = 1.0 / (min(abs(across.x), abs(across.y)) + calm);
    let along = clamp(across * scale, vec2<f32>(-8.0), vec2<f32>(8.0)) * texel;

    let inner = 0.5 * (textureSampleLevel(scene_tex, samp, in.uv - along / 6.0, 0.0).rgb
        + textureSampleLevel(scene_tex, samp, in.uv + along / 6.0, 0.0).rgb);
    let outer = 0.5 * (textureSampleLevel(scene_tex, samp, in.uv - along * 0.5, 0.0).rgb
        + textureSampleLevel(scene_tex, samp, in.uv + along * 0.5, 0.0).rgb);
    let wide = 0.5 * (inner + outer);

    // The wide blur has left the edge when it finds something brighter or
    // darker than everything around the pixel.
    let level = brightness(wide);
    let low = min(m, min(min(nw, ne), min(sw, se)));
    let high = max(m, max(max(nw, ne), max(sw, se)));
    return vec4<f32>(select(wide, inner, level < low || level > high), middle.a);
}

// The average of the scene from each pixel to where the blur's matrix puts it,
// with a tap for every other pixel on the way.
@fragment
fn fs_radial_blur(in: VsOut) -> @location(0) vec4<f32> {
    let size = vec2<f32>(textureDimensions(scene_tex));
    let to_screen = vec2<f32>(0.5, -0.5);
    let start = vec3<f32>((in.uv - 0.5) / to_screen, 1.0);
    let way = post.blur * start - start;
    let end = (start.xy + way.xy) / (1.0 + way.z);
    let distance = length((end - start.xy) * to_screen * size);
    let steps = clamp(ceil(distance / 2.0), 1.0, 128.0);
    var sum = vec4<f32>(0.0);
    for (var i = 0.0; i <= steps; i += 1.0) {
        let place = start + way * (i / steps);
        let uv = place.xy / place.z * to_screen + 0.5;
        sum += textureSampleLevel(scene_tex, samp, uv, 0.0);
    }
    return sum / (steps + 1.0);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var scene = textureLoad(scene_tex, vec2<i32>(in.position.xy), 0).rgb;
    if (post.exposure.x != 1.0) {
        scene = reinhard(inv_reinhard(scene, post.glare.z) * post.exposure.x, post.glare.z);
    }
    if (post.glare.w > 0.5) {
        let sum = textureSampleLevel(glare_tex, samp, in.uv, 0.0).rgb;
        let bloom = sum * post.glare.x;
        if (post.exposure.y == 0.0) {
            // Screen: bloom brightens towards white and never past it.
            scene += (1.0 - scene) * clamp(bloom, vec3<f32>(0.0), vec3<f32>(1.0));
        } else {
            // The colour matrix sees what is brighter than white.
            scene += bloom;
        }
    }
    let corrected = (post.color_correction * vec4<f32>(scene, 1.0)).rgb;
    let color = clamp(corrected, vec3<f32>(0.0), vec3<f32>(1.0));
    if (post.output.x != 0u) {
        return vec4<f32>(srgb_to_linear(color), 1.0);
    }
    return vec4<f32>(color, 1.0);
}

// Placeholder fullscreen WebGPU loading screen (rendered while awaiting CPK assets).

struct LoadingUniform {
    // x: elapsed seconds, y: aspect ratio (width / height), zw: unused
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> loading: LoadingUniform;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VertexOutput {
    // Fullscreen triangle covering clip space [-1, 1]^2.
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var out: VertexOutput;
    let p = pos[idx];
    out.clip = vec4<f32>(p, 0.0, 1.0);
    out.uv = p * 0.5 + vec2<f32>(0.5, 0.5);
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let t = loading.params.x;
    let aspect = loading.params.y;

    // Centered aspect-corrected coordinates.
    let centered = (in.uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(aspect, 1.0);
    let r = length(centered);
    let angle = atan2(centered.y, centered.x);

    // Deep indigo / Conton-inspired background gradient.
    let bg_inner = vec3<f32>(0.055, 0.095, 0.19);
    let bg_outer = vec3<f32>(0.015, 0.025, 0.055);
    var col = mix(bg_inner, bg_outer, smoothstep(0.0, 0.95, r));

    // Subtle concentric energy rings pulsing outward.
    let ripple = sin(r * 28.0 - t * 2.2) * 0.5 + 0.5;
    let ripple_mask = exp(-r * 3.8) * smoothstep(0.75, 1.0, ripple);
    col += vec3<f32>(0.10, 0.24, 0.48) * ripple_mask * 0.25;

    // Animated golden-orange segmented loading spinner ring.
    let ring_r = 0.095;
    let ring_w = 0.011;
    let ring_dist = abs(r - ring_r);
    let ring_band = 1.0 - smoothstep(ring_w * 0.55, ring_w, ring_dist);

    // Sweeping highlight arc rotating clockwise.
    let sweep = fract((angle + t * 2.4) / 6.2831853);
    let arc_glow = pow(sweep, 2.2);
    let track = 0.16;

    // Outer subtle accent ring rotating slowly in reverse.
    let outer_dist = abs(r - 0.13);
    let outer_band = 1.0 - smoothstep(0.002, 0.004, outer_dist);
    let dashes = smoothstep(0.0, 0.2, sin(angle * 12.0 - t * 1.4));

    let gold = vec3<f32>(1.0, 0.62, 0.14);
    let warm_white = vec3<f32>(1.0, 0.92, 0.72);
    let cyan = vec3<f32>(0.24, 0.72, 1.0);

    col += mix(gold, warm_white, arc_glow) * ring_band * (track + arc_glow * 1.15);
    col += cyan * outer_band * dashes * 0.35;

    // Soft core aura behind spinner.
    let core_glow = exp(-r * 14.0) * (0.14 + 0.05 * sin(t * 3.0));
    col += gold * core_glow;

    return vec4<f32>(col, 1.0);
}

// The loading screen: a clock inside two gears, after the one behind Goku on the cover of
// the first Xenoverse. Lengths are in pixels of that picture (1512x1756), from the middle of
// the clock, with y down. Every shape is a signed distance, negative inside.

struct LoadingUniform {
    screen: vec2<f32>,
    // x: gear in front, y: gear behind it; clockwise in radians.
    gears: vec2<f32>,
    // x: hour hand, y: minute hand; clockwise from twelve o'clock.
    hands: vec2<f32>,
    center_y: f32,
    linear: f32,
};

@group(0) @binding(0) var<uniform> loading: LoadingUniform;

const TAU: f32 = 6.2831853;
/// From the middle to the tip of the minute hand, and a little air.
const REACH: f32 = 900.0;
const SHADE: vec3<f32> = vec3<f32>(0.420, 0.129, 0.047);
const YELLOW: vec3<f32> = vec3<f32>(1.0, 0.933, 0.133);

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    // One triangle that covers the screen.
    let x = f32(idx & 1u) * 4.0 - 1.0;
    let y = f32(idx >> 1u) * 4.0 - 1.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn rotate(p: vec2<f32>, angle: f32) -> vec2<f32> {
    let s = sin(angle);
    let c = cos(angle);
    return vec2<f32>(p.x * c - p.y * s, p.x * s + p.y * c);
}

/// Distance from the line through `a` and `b`, positive on the left when y is up.
fn line(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let d = normalize(b - a);
    return d.x * (p.y - a.y) - d.y * (p.x - a.x);
}

fn segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let d = b - a;
    return distance(p, a + d * clamp(dot(p - a, d) / dot(d, d), 0.0, 1.0));
}

/// A gear with rounded teeth, without a hole. `half_root` and `half_tip` are half the width of a tooth at the radii `root` and `tip`.
fn gear(
    p: vec2<f32>, teeth: f32, root: f32, tip: f32, half_root: f32, half_tip: f32, corner: f32,
) -> f32 {
    let r = length(p);
    let spacing = TAU / teeth;
    let angle = atan2(p.x, -p.y);
    let a = angle - spacing * round(angle / spacing);
    // The tooth points up, mirrored to one side.
    let q = vec2<f32>(abs(r * sin(a)), r * cos(a));
    let side = line(q, vec2<f32>(half_tip, tip), vec2<f32>(half_root, root));
    let d = vec2<f32>(side, q.y - tip) + corner;
    let tooth = length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0) - corner;
    return min(tooth, r - root);
}

fn band(r: f32, inner: f32, outer: f32) -> f32 {
    return max(r - outer, inner - r);
}

/// A quarter of an hourglass: straight from `start` to `corner`, closed by a circle around
/// (0, `middle`).
fn hourglass(q: vec2<f32>, start: vec2<f32>, corner: vec2<f32>, middle: f32) -> f32 {
    let radius = distance(corner, vec2<f32>(0.0, middle));
    let cap = distance(q, vec2<f32>(0.0, middle)) - radius;
    return max(line(q, corner, start), cap);
}

struct Hand {
    // With a dark line inside each half of the hourglass.
    fill: f32,
    // Without.
    outline: f32,
};

/// `cross` is where the hourglass crosses over, `scale` the size of the head and `half_width`
/// that of the shaft.
fn hand(p: vec2<f32>, angle: f32, cross: f32, scale: f32, half_width: f32) -> Hand {
    let up = rotate(p, -angle) * vec2<f32>(1.0, -1.0);
    // In units of the hour hand, right half.
    let h = vec2<f32>(abs(up.x), up.y - cross) / scale;
    let q = abs(h);

    let glass = hourglass(q, vec2<f32>(8.5, 0.0), vec2<f32>(42.3, 64.5), 37.84);
    let window = hourglass(q, vec2<f32>(0.0, 8.5), vec2<f32>(29.5, 64.0), 40.05);
    let pane = hourglass(q, vec2<f32>(0.0, 22.5), vec2<f32>(21.5, 62.8), 41.88);

    let a = vec2<f32>(0.0, 84.2);
    let b = vec2<f32>(23.0, 111.5);
    let c = vec2<f32>(0.0, 173.8);
    let inside = max(line(h, b, a), line(h, c, b));
    let edge = min(segment(h, a, b), segment(h, b, c));
    let spade = min(select(edge, -edge, inside < 0.0), max(h.x - 7.4, abs(h.y - 89.0) - 6.0));

    let shaft = max(abs(up.x) - half_width, max(-up.y, up.y - (cross - 84.0 * scale)));
    let rest = min(spade * scale, shaft);
    var out: Hand;
    out.outline = min(glass * scale, rest);
    out.fill = min(min(max(glass, -window), pane) * scale, rest);
    return out;
}

/// Three colours from the upper left to the lower right.
fn gradient(p: vec2<f32>, a: vec3<f32>, b: vec3<f32>, c: vec3<f32>) -> vec3<f32> {
    let axis = vec2<f32>(600.0, 250.0);
    let t = clamp(dot(p, axis) / dot(axis, axis) * 0.5 + 0.5, 0.0, 1.0);
    return mix(mix(a, b, min(t * 2.0, 1.0)), c, max(t * 2.0 - 1.0, 0.0));
}

fn to_linear(c: vec3<f32>) -> vec3<f32> {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3<f32>(2.4));
    return select(high, low, c <= vec3<f32>(0.04045));
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let center = vec2<f32>(0.5, loading.center_y) * loading.screen;
    // The hands reach past the gears, so the whole circle they sweep has to fit.
    let room = min(center.x, min(center.y, loading.screen.y - center.y));
    let pixel = REACH / room;
    let p = (position.xy - center) * pixel;
    let r = length(p);

    var col = mix(vec3<f32>(0.20, 0.065, 0.03), vec3<f32>(0.045, 0.015, 0.012),
        smoothstep(300.0, 1500.0, r));

    let dial = mix(vec3<f32>(0.769, 0.314, 0.102), vec3<f32>(0.373, 0.114, 0.047),
        smoothstep(0.0, 460.0, r));
    col = mix(col, dial, cover(r - 480.0, pixel));

    let back = max(gear(rotate(p, -loading.gears.y), 24.0, 569.0, 626.0, 41.7, 29.0, 7.0), 470.0 - r);
    let back_color = gradient(p, vec3<f32>(1.0, 0.176, 0.063), vec3<f32>(1.0, 0.478, 0.110),
        vec3<f32>(1.0, 0.710, 0.180));
    col = mix(col, back_color, cover(back, pixel));

    let front = max(gear(rotate(p, -loading.gears.x), 48.0, 502.5, 545.0, 19.9, 13.0, 2.0), 455.0 - r);
    let front_color = gradient(p, vec3<f32>(1.0, 0.455, 0.125), vec3<f32>(1.0, 0.745, 0.149),
        vec3<f32>(1.0, 0.941, 0.227));
    col = mix(col, front_color, cover(front, pixel));

    let rings = min(band(r, 455.0, 465.0), band(r, 389.4, 412.5));
    col = mix(col, YELLOW, cover(rings, pixel));

    let hour = hand(p, loading.hands.x, 299.0, 1.0, 11.0);
    col = mix(col, SHADE, cover(hour.outline - 9.0, pixel));
    col = mix(col, vec3<f32>(1.0, 0.541, 0.298), cover(hour.fill, pixel));

    let minute = hand(p, loading.hands.y, 550.0, 1.72, 12.6);
    col = mix(col, SHADE, cover(minute.outline - 9.0, pixel));
    col = mix(col, vec3<f32>(1.0, 1.0, 0.165), cover(minute.fill, pixel));

    col = mix(col, SHADE, cover(r - 29.5, pixel));
    col = mix(col, vec3<f32>(1.0, 1.0, 0.165), cover(r - 22.5, pixel));

    return vec4<f32>(select(col, to_linear(col), loading.linear > 0.5), 1.0);
}

/// How much of a pixel lies inside a shape.
fn cover(d: f32, pixel: f32) -> f32 {
    return clamp(0.5 - d / pixel, 0.0, 1.0);
}

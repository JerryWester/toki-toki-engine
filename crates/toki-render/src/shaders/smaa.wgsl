// SMAA 1x: smooths jagged edges by finding their shape. After SMAA.hlsl by
// Jorge Jimenez, Jose I. Echevarria, Belen Masia, Fernando Navarro and Diego
// Gutierrez (https://github.com/iryoku/smaa), whose license is in
// assets/SMAA-LICENSE.txt. The numbers are those of its preset ULTRA.
//
// 1. `fs_edges` marks pixels that differ from the one to the left (red) or
//    above (green).
// 2. `fs_weights` follows each edge to both of its ends, and looks up how much
//    of the pixels beside it a smooth line between them would cover.
// 3. `fs_blend` mixes each pixel with its neighbors by that.

const THRESHOLD = 0.05;
const MAX_SEARCH_STEPS = 32.0;
const MAX_SEARCH_STEPS_DIAG = 16.0;
// Share of the smoothing that the corners of things lose.
const CORNER_ROUNDING = 0.25;
// An edge next to one this many times as strong is not seen.
const LOCAL_CONTRAST = 2.0;

const AREA_MAX_DISTANCE = 16.0;
const AREA_MAX_DISTANCE_DIAG = 20.0;
const AREA_PIXEL = 1.0 / vec2<f32>(160.0, 560.0);

@group(0) @binding(0) var color_tex: texture_2d<f32>;
@group(0) @binding(1) var edges_tex: texture_2d<f32>;
@group(0) @binding(2) var weights_tex: texture_2d<f32>;
@group(0) @binding(3) var area_tex: texture_2d<f32>;
@group(0) @binding(4) var search_tex: texture_2d<f32>;
@group(0) @binding(5) var samp: sampler;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

fn color(at: vec2<i32>) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(color_tex)) - 1;
    return textureLoad(color_tex, clamp(at, vec2<i32>(0), last), 0);
}

fn difference(a: vec3<f32>, b: vec3<f32>) -> f32 {
    let d = abs(a - b);
    return max(max(d.r, d.g), d.b);
}

// "Color edge detection", the more thorough of its kinds.
@fragment
fn fs_edges(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    let here = color(at).rgb;
    let left = color(at - vec2<i32>(1, 0)).rgb;
    let top = color(at - vec2<i32>(0, 1)).rgb;
    let delta = vec2<f32>(difference(here, left), difference(here, top));
    let edges = step(vec2<f32>(THRESHOLD), delta);
    if edges.x + edges.y == 0.0 {
        discard;
    }
    let right = difference(here, color(at + vec2<i32>(1, 0)).rgb);
    let bottom = difference(here, color(at + vec2<i32>(0, 1)).rgb);
    let left_left = difference(left, color(at - vec2<i32>(2, 0)).rgb);
    let top_top = difference(top, color(at - vec2<i32>(0, 2)).rgb);
    let most = max(max(max(delta.x, delta.y), max(right, bottom)), max(left_left, top_top));
    return vec4<f32>(edges * step(vec2<f32>(most), LOCAL_CONTRAST * delta), 0.0, 0.0);
}

fn texel() -> vec2<f32> {
    return 1.0 / vec2<f32>(textureDimensions(edges_tex));
}

// Places are in pixels from here on. Between pixels, several are read at once.
fn edges(at: vec2<f32>) -> vec2<f32> {
    return textureSampleLevel(edges_tex, samp, at * texel(), 0.0).rg;
}

// Tells apart the two edges that were read a quarter of a pixel beside one.
fn decode_diag(e: vec2<f32>) -> vec2<f32> {
    return round(vec2<f32>(e.r * abs(5.0 * e.r - 5.0 * 0.75), e.g));
}

struct Diag {
    distance: f32,
    // Above 0.9 if the end was not reached.
    goes_on: f32,
    end: vec2<f32>,
}

fn search_diag(start: vec2<f32>, way: vec2<f32>, both_at_once: bool) -> Diag {
    var found = Diag(-1.0, 1.0, vec2<f32>(0.0));
    var at = start;
    if both_at_once {
        at.x += 0.25;
    }
    while found.distance < MAX_SEARCH_STEPS_DIAG - 1.0 && found.goes_on > 0.9 {
        at += way;
        found.distance += 1.0;
        found.end = edges(at);
        if both_at_once {
            found.end = decode_diag(found.end);
        }
        found.goes_on = 0.5 * (found.end.x + found.end.y);
    }
    return found;
}

fn area_diag(distance: vec2<f32>, crossing: vec2<f32>) -> vec2<f32> {
    let at = (AREA_MAX_DISTANCE_DIAG * crossing + distance + 0.5) * AREA_PIXEL;
    return textureSampleLevel(area_tex, samp, at + vec2<f32>(0.5, 0.0), 0.0).rg;
}

// The crossing edges at both ends as one number each, 0 where no end was found.
fn crossing(c: vec4<f32>, goes_on: vec2<f32>) -> vec2<f32> {
    return select(2.0 * c.xz + c.yw, vec2<f32>(0.0), goes_on >= vec2<f32>(0.9));
}

fn diag_weights(at: vec2<f32>, e: vec2<f32>) -> vec2<f32> {
    var weights = vec2<f32>(0.0);

    var a = Diag(0.0, 0.0, vec2<f32>(0.0));
    if e.r > 0.0 {
        a = search_diag(at, vec2<f32>(-1.0, 1.0), false);
        a.distance += f32(a.end.y > 0.9);
    }
    var b = search_diag(at, vec2<f32>(1.0, -1.0), false);
    if a.distance + b.distance > 2.0 {
        let first = edges(at + vec2<f32>(-a.distance + 0.25 - 1.0, a.distance));
        let second = edges(at + vec2<f32>(b.distance + 1.0, -b.distance - 0.25));
        let c = vec4<f32>(decode_diag(first).yx, decode_diag(second).yx);
        let ends = crossing(c, vec2<f32>(a.goes_on, b.goes_on));
        weights += area_diag(vec2<f32>(a.distance, b.distance), ends);
    }

    a = search_diag(at, vec2<f32>(-1.0, -1.0), true);
    b = Diag(0.0, 0.0, vec2<f32>(0.0));
    if edges(at + vec2<f32>(1.0, 0.0)).r > 0.0 {
        b = search_diag(at, vec2<f32>(1.0, 1.0), true);
        b.distance += f32(b.end.y > 0.9);
    }
    if a.distance + b.distance > 2.0 {
        let first = at - a.distance;
        let second = at + b.distance;
        let c = vec4<f32>(
            edges(first + vec2<f32>(-1.0, 0.0)).g,
            edges(first + vec2<f32>(0.0, -1.0)).r,
            edges(second + vec2<f32>(1.0, 0.0)).gr,
        );
        let ends = crossing(c, vec2<f32>(a.goes_on, b.goes_on));
        weights += area_diag(vec2<f32>(a.distance, b.distance), ends).gr;
    }
    return weights;
}

// How far the last step of a search went too far. The picture has one half for
// each direction, upside down and cut to its used part.
fn search_length(e: vec2<f32>, side: f32) -> f32 {
    let at = vec2<f32>(32.0, -32.0) * e + vec2<f32>(66.0 * side + 0.5, 32.5);
    let length = textureSampleLevel(search_tex, samp, at / vec2<f32>(64.0, 16.0), 0.0).r;
    return 3.25 - (255.0 / 127.0) * length;
}

// Follows an edge from `start`, two pixels at a time. `along` has a 1 on the
// axis it goes along, and `way` is the direction. Returns where it ends there.
fn search(start: vec2<f32>, along: vec2<f32>, way: f32) -> f32 {
    var at = start;
    // The edge itself, and edges that cross it.
    var e = vec2<f32>(0.0, 1.0);
    for (var i = 0.0; i < MAX_SEARCH_STEPS && e.y > 0.8281 && e.x == 0.0; i += 1.0) {
        let read = edges(at);
        e = select(read.yx, read, along.x > 0.0);
        at += 2.0 * way * along;
    }
    return dot(at, along) - way * search_length(e, select(0.0, 0.5, way > 0.0));
}

fn area(distance: vec2<f32>, first: f32, second: f32) -> vec2<f32> {
    let ends = round(4.0 * vec2<f32>(first, second));
    let at = (AREA_MAX_DISTANCE * ends + sqrt(distance) + 0.5) * AREA_PIXEL;
    return textureSampleLevel(area_tex, samp, at, 0.0).rg;
}

// Less smoothing where the edge turns. `c` has the crossing edges at the near
// end and the far end on one side, then the same on the other.
fn keep_corners(distance: vec2<f32>, c: vec4<f32>) -> vec2<f32> {
    let nearer = step(distance, distance.yx);
    let rounding = (1.0 - CORNER_ROUNDING) * nearer / (nearer.x + nearer.y);
    return saturate(1.0 - vec2<f32>(dot(rounding, c.xy), dot(rounding, c.zw)));
}

@fragment
fn fs_weights(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = position.xy;
    var e = textureLoad(edges_tex, vec2<i32>(at), 0).rg;
    var weights = vec4<f32>(0.0);

    // Above the pixel.
    if e.g > 0.0 {
        let diagonal = diag_weights(at, e);
        weights = vec4<f32>(diagonal, 0.0, 0.0);
        if diagonal.x + diagonal.y > 0.0 {
            e.r = 0.0;
        } else {
            let along = vec2<f32>(1.0, 0.0);
            let left = search(at + vec2<f32>(-0.25, -0.125), along, -1.0);
            let right = search(at + vec2<f32>(1.25, -0.125), along, 1.0);
            let distance = abs(round(vec2<f32>(left, right) - at.x));
            let first = edges(vec2<f32>(left, at.y - 0.25)).r;
            let second = edges(vec2<f32>(right + 1.0, at.y - 0.25)).r;
            let corners = keep_corners(distance, vec4<f32>(
                edges(vec2<f32>(left, at.y + 1.0)).r,
                edges(vec2<f32>(right + 1.0, at.y + 1.0)).r,
                edges(vec2<f32>(left, at.y - 2.0)).r,
                edges(vec2<f32>(right + 1.0, at.y - 2.0)).r,
            ));
            weights = vec4<f32>(area(distance, first, second) * corners, 0.0, 0.0);
        }
    }

    // Left of the pixel.
    if e.r > 0.0 {
        let along = vec2<f32>(0.0, 1.0);
        let top = search(at + vec2<f32>(-0.125, -0.25), along, -1.0);
        let bottom = search(at + vec2<f32>(-0.125, 1.25), along, 1.0);
        let distance = abs(round(vec2<f32>(top, bottom) - at.y));
        let first = edges(vec2<f32>(at.x - 0.25, top)).g;
        let second = edges(vec2<f32>(at.x - 0.25, bottom + 1.0)).g;
        let corners = keep_corners(distance, vec4<f32>(
            edges(vec2<f32>(at.x + 1.0, top)).g,
            edges(vec2<f32>(at.x + 1.0, bottom + 1.0)).g,
            edges(vec2<f32>(at.x - 2.0, top)).g,
            edges(vec2<f32>(at.x - 2.0, bottom + 1.0)).g,
        ));
        weights = vec4<f32>(weights.rg, area(distance, first, second) * corners);
    }
    return weights;
}

fn to_light(c: vec3<f32>) -> vec3<f32> {
    return select(
        pow((c + 0.055) / 1.055, vec3<f32>(2.4)),
        c / 12.92,
        c <= vec3<f32>(0.04045),
    );
}

fn from_light(c: vec3<f32>) -> vec3<f32> {
    return select(
        1.055 * pow(c, vec3<f32>(1.0 / 2.4)) - 0.055,
        c * 12.92,
        c <= vec3<f32>(0.0031308),
    );
}

fn weight(at: vec2<i32>) -> vec4<f32> {
    let last = vec2<i32>(textureDimensions(weights_tex)) - 1;
    return textureLoad(weights_tex, min(at, last), 0);
}

// Colors are mixed as light, which the original asks for.
@fragment
fn fs_blend(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let at = vec2<i32>(position.xy);
    let here = color(at);
    let own = weight(at);
    // Right and left, bottom and top.
    let across = vec2<f32>(weight(at + vec2<i32>(1, 0)).a, own.b);
    let down = vec2<f32>(weight(at + vec2<i32>(0, 1)).g, own.r);
    if across.x + across.y + down.x + down.y < 1e-5 {
        return here;
    }
    let is_across = max(across.x, across.y) > max(down.x, down.y);
    let share = select(down, across, is_across);
    let way = select(vec2<i32>(0, 1), vec2<i32>(1, 0), is_across);
    let middle = to_light(here.rgb);
    let after = mix(middle, to_light(color(at + way).rgb), share.x);
    let before = mix(middle, to_light(color(at - way).rgb), share.y);
    let mixed = (after * share.x + before * share.y) / (share.x + share.y);
    return vec4<f32>(from_light(mixed), here.a);
}

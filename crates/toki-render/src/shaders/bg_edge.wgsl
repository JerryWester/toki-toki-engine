// The ink outlines of the stage and the HDR Filter, see bg_edge.rs. After the
// game's BIRD_BG_ELINE_RGB_PS, _RGB_SUB_PS, _RGB_HF_PS and _RGB_HF_BL9_FD_PS.

struct BgEdge {
    // rgb: of the lines, a: their strength
    color: vec4<f32>,
    // xy: how far around a pixel it looks, as a share of the screen
    // z: 1 when the lines darken instead of taking on their color
    offset: vec4<f32>,
    // Black, white, saturation, contrast
    levels: vec4<f32>,
    // x: sharpening, y: 1 with the filter, z: 1 with the haze
    filter_: vec4<f32>,
    // x: size of the blur, yz: where it starts and ends, in meters
    blur: vec4<f32>,
    // xy: where the blurred picture starts to show and is all there is
    fade: vec4<f32>,
    // See scene_depth.rs
    depth_decode: vec4<f32>,
};

@group(0) @binding(0) var<uniform> edge: BgEdge;
// The scene. For `fs_main` with 1 in alpha where a fighter is.
@group(0) @binding(1) var scene_tex: texture_2d<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var depth_tex: texture_depth_2d;

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> VsOut {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return VsOut(vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0), uv);
}

@fragment
fn fs_fighters(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(scene_tex, vec2<u32>(in.position.xy), 0).rgb, 1.0);
}

@fragment
fn fs_stage(in: VsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(textureLoad(scene_tex, vec2<u32>(in.position.xy), 0).rgb, 0.0);
}

fn scene(uv: vec2<f32>) -> vec4<f32> {
    return textureSampleLevel(scene_tex, samp, uv, 0.0);
}

// A line lies where the colors around a pixel differ, unless a fighter is there.
fn with_lines(uv: vec2<f32>, here: vec4<f32>) -> vec3<f32> {
    let d = edge.offset.xy;
    let a = scene(uv + d);
    let b = scene(uv - d);
    let c = scene(uv + d * vec2<f32>(-1.0, 1.0));
    let e = scene(uv + d * vec2<f32>(1.0, -1.0));
    let ab = a.rgb - b.rgb;
    let ce = c.rgb - e.rgb;
    var line = saturate((dot(ab, ab) + dot(ce, ce)) * edge.color.a);
    if a.a + b.a + c.a + e.a + here.a > 0.0 {
        line = 0.0;
    }
    if edge.offset.z > 0.0 {
        return here.rgb - (1.0 - edge.color.rgb) * line;
    }
    return mix(here.rgb, edge.color.rgb, line);
}

fn hdr_filter(uv: vec2<f32>, here: vec4<f32>, lined: vec3<f32>) -> vec3<f32> {
    let black = edge.levels.x;
    let level = saturate((lined - black) / (edge.levels.y - black));
    let gray = dot(level, vec3<f32>(0.3086, 0.6094, 0.082));
    let colored = mix(vec3<f32>(gray), level, edge.levels.z);
    let curve = colored * colored * (3.0 - 2.0 * colored);
    let graded = saturate(colored + edge.levels.w * (curve - colored));

    let d = 1.0 / vec2<f32>(textureDimensions(scene_tex));
    let around = scene(uv + d) + scene(uv - d)
        + scene(uv + d * vec2<f32>(-1.0, 1.0)) + scene(uv + d * vec2<f32>(1.0, -1.0));
    var detail = saturate((around.rgb - 4.0 * here.rgb) * edge.filter_.x);
    if around.a + here.a > 0.0 {
        detail = vec3<f32>(0.0);
    }
    let layer = dot(detail * (here.rgb - 0.5) + 0.5, vec3<f32>(0.21, 0.72, 0.07));
    let overlaid = select(
        2.0 * graded * layer,
        1.0 - 2.0 * (1.0 - graded) * (1.0 - layer),
        graded >= vec3<f32>(0.5),
    );
    return mix(overlaid, lined, here.a);
}

// Far away, a blurred picture without lines and filter takes over.
fn with_haze(in: VsOut, here: vec4<f32>, color: vec3<f32>) -> vec3<f32> {
    let stored = 1.0 - textureLoad(depth_tex, vec2<u32>(in.position.xy), 0);
    let decode = edge.depth_decode;
    let distance = decode.z / (1.0 - (stored - decode.y) / decode.x);
    let size = edge.blur.x * saturate((distance - edge.blur.y) / (edge.blur.z - edge.blur.y));
    let share = saturate((distance - edge.fade.x) / (edge.fade.y - edge.fade.x));
    let near = 0.00035 * size;
    let far = 0.0005 * size;
    let blurred = here
        + scene(in.uv + vec2<f32>(near, near)) + scene(in.uv - vec2<f32>(near, near))
        + scene(in.uv + vec2<f32>(near, -near)) + scene(in.uv + vec2<f32>(-near, near))
        + scene(in.uv + vec2<f32>(far, 0.0)) + scene(in.uv - vec2<f32>(far, 0.0))
        + scene(in.uv + vec2<f32>(0.0, far)) + scene(in.uv - vec2<f32>(0.0, far));
    return mix(color, blurred.rgb / 9.0, share);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let here = scene(in.uv);
    var color = with_lines(in.uv, here);
    if edge.filter_.y > 0.0 {
        color = hdr_filter(in.uv, here, color);
    }
    if edge.filter_.z > 0.0 {
        color = with_haze(in, here, color);
    }
    return vec4<f32>(color, 1.0);
}

// The Eva engine's "Sprite" shader: textured rectangles over the finished
// frame. Colours are the game's own, in gamma space.

struct SpriteUniform {
    // xy: screen size in pixels, z: 1 when the target encodes sRGB, w: unused
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> sprite: SpriteUniform;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(2) @binding(0) var image_sampler: sampler;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) fade: vec4<f32>,
};

@vertex
fn vs_main(
    // In pixels from the top left.
    @location(0) place: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    // rgb: a colour, a: how much of it covers the texture's
    @location(3) fade: vec4<f32>,
) -> VertexOutput {
    let ndc = place / sprite.screen.xy * 2.0 - 1.0;
    var out: VertexOutput;
    out.clip = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = uv;
    out.color = color;
    out.fade = fade;
    return out;
}

fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {
    return select(
        pow((c + 0.055) / 1.055, vec3<f32>(2.4)),
        c / 12.92,
        c <= vec3<f32>(0.04045),
    );
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(image, image_sampler, in.uv);
    let tint = vec4<f32>(in.color.rgb * (1.0 - in.fade.a), in.color.a);
    var out = texel * tint + vec4<f32>(in.fade.rgb * in.fade.a, 0.0);
    out = clamp(out, vec4<f32>(0.0), vec4<f32>(1.0));
    if sprite.screen.z != 0.0 {
        out = vec4<f32>(srgb_to_linear(out.rgb), out.a);
    }
    return out;
}

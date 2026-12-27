// HUD text: a quad for the halo and the shape of each letter, drawn over the
// finished frame.

struct HudUniform {
    // xy: screen size in pixels, zw: unused
    screen: vec4<f32>,
};

@group(0) @binding(0) var<uniform> hud: HudUniform;
// r: how much a letter covers, g: how dark its halo is.
@group(0) @binding(1) var letters: texture_2d<f32>;
@group(0) @binding(2) var letters_sampler: sampler;

struct VertexOutput {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) @interpolate(flat) color: vec4<f32>,
    @location(2) @interpolate(flat) channel: vec2<f32>,
};

@vertex
fn vs_main(
    @builtin(vertex_index) idx: u32,
    // xy: top-left corner, zw: size, in pixels of the screen
    @location(0) place: vec4<f32>,
    // The same in the texture.
    @location(1) cell: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) channel: vec2<f32>,
) -> VertexOutput {
    let corner = vec2<f32>(f32(idx & 1u), f32(idx >> 1u));
    let ndc = (place.xy + corner * place.zw) / hud.screen.xy * 2.0 - 1.0;
    var out: VertexOutput;
    out.clip = vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
    out.uv = (cell.xy + corner * cell.zw) / vec2<f32>(textureDimensions(letters));
    out.color = color;
    out.channel = channel;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let shape = dot(textureSample(letters, letters_sampler, in.uv).rg, in.channel);
    return vec4<f32>(in.color.rgb, in.color.a * shape);
}

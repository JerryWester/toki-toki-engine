// Composites the translucent character sub-buffer over the scene image
// (`taskProcMergeCharaSubBufferTransparent` in `render_pass_x64.dll`), and its
// glow factors over the scene's.

@group(0) @binding(0) var sub_tex: texture_2d<f32>;
@group(0) @binding(1) var glare_tex: texture_2d<f32>;

struct FsOut {
    @location(0) color: vec4<f32>,
    @location(1) glare: vec4<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> FsOut {
    let texel = vec2<i32>(position.xy);
    let color = textureLoad(sub_tex, texel, 0);
    if (color.a <= 0.0) {
        discard;
    }
    return FsOut(color, textureLoad(glare_tex, texel, 0));
}

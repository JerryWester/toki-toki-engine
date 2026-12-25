// Composites the translucent character sub-buffer over the scene image
// (`taskProcMergeCharaSubBufferTransparent` in `render_pass_x64.dll`).

@group(0) @binding(0) var sub_tex: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

@fragment
fn fs_main(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let sample = textureLoad(sub_tex, vec2<i32>(position.xy), 0);
    if (sample.a <= 0.0) {
        discard;
    }
    return sample;
}

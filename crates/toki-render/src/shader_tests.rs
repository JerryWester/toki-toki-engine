//! Validates the WGSL shaders with naga and checks that the uniform structs they
//! declare have the same size as the Rust structs uploaded into them.

use naga::valid::{Capabilities, ValidationFlags, Validator};

fn parse(name: &str, src: &str) -> naga::Module {
    let module = naga::front::wgsl::parse_str(src)
        .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(src)));
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|e| panic!("{name}: {e:?}"));
    module
}

fn struct_size(module: &naga::Module, name: &str) -> u32 {
    let (_, ty) = module
        .types
        .iter()
        .find(|(_, t)| t.name.as_deref() == Some(name))
        .unwrap_or_else(|| panic!("struct {name} not found"));
    match ty.inner {
        naga::TypeInner::Struct { span, .. } => span,
        _ => panic!("{name} is not a struct"),
    }
}

#[test]
fn chara_shader_matches_uniforms() {
    let m = parse("chara.wgsl", include_str!("shaders/chara.wgsl"));
    assert_eq!(
        struct_size(&m, "CameraUniform") as usize,
        std::mem::size_of::<crate::camera::CameraUniform>()
    );
    assert_eq!(
        struct_size(&m, "CharaMaterial") as usize,
        crate::chara::GPU_CHARA_MATERIAL_SIZE
    );
}

#[test]
fn stage_shader_matches_uniforms() {
    let m = parse("stage.wgsl", include_str!("shaders/stage.wgsl"));
    assert_eq!(
        struct_size(&m, "CameraUniform") as usize,
        std::mem::size_of::<crate::camera::CameraUniform>()
    );
    assert_eq!(
        struct_size(&m, "Material") as usize,
        crate::stage::GPU_MATERIAL_SIZE
    );
}

#[test]
fn post_shader_matches_uniform() {
    let m = parse("post.wgsl", include_str!("shaders/post.wgsl"));
    assert_eq!(
        struct_size(&m, "PostUniform") as usize,
        std::mem::size_of::<crate::post::PostUniform>()
    );
}

#[test]
fn bg_edge_shader_matches_uniform() {
    let m = parse("bg_edge.wgsl", include_str!("shaders/bg_edge.wgsl"));
    assert_eq!(
        struct_size(&m, "BgEdge") as usize,
        std::mem::size_of::<crate::bg_edge::BgEdgeUniform>()
    );
}

#[test]
fn smaa_shader_validates() {
    parse("smaa.wgsl", include_str!("shaders/smaa.wgsl"));
}

#[test]
fn heat_haze_shader_validates() {
    parse("heat_haze.wgsl", include_str!("shaders/heat_haze.wgsl"));
}

#[test]
fn glare_shader_matches_uniform() {
    let m = parse("glare.wgsl", include_str!("shaders/glare.wgsl"));
    assert_eq!(
        struct_size(&m, "GlarePassUniform") as usize,
        std::mem::size_of::<crate::post::GlarePassUniform>()
    );
}

#[test]
fn vfx_fallback_shader_validates() {
    parse(
        "vfx_fallback.wgsl",
        include_str!("shaders/vfx_fallback.wgsl"),
    );
}

#[test]
fn shadow_shader_matches_uniforms() {
    let m = parse("shadow.wgsl", include_str!("shaders/shadow.wgsl"));
    assert_eq!(
        struct_size(&m, "ShadowUniform") as usize,
        std::mem::size_of::<crate::shadow::ShadowUniform>()
    );
    assert_eq!(
        struct_size(&m, "Material") as usize,
        crate::stage::GPU_MATERIAL_SIZE
    );
}

#[test]
fn hud_shader_matches_uniform() {
    let m = parse("hud.wgsl", include_str!("shaders/hud.wgsl"));
    assert_eq!(
        struct_size(&m, "HudUniform") as usize,
        std::mem::size_of::<crate::hud::HudUniform>()
    );
}

#[test]
fn sprite_shader_matches_uniform() {
    let m = parse("sprite.wgsl", include_str!("shaders/sprite.wgsl"));
    assert_eq!(
        struct_size(&m, "SpriteUniform") as usize,
        std::mem::size_of::<crate::sprite::SpriteUniform>()
    );
}

#[test]
fn loading_shader_matches_uniform() {
    let m = parse("loading.wgsl", include_str!("shaders/loading.wgsl"));
    assert_eq!(
        struct_size(&m, "LoadingUniform") as usize,
        std::mem::size_of::<crate::loading::LoadingUniform>()
    );
}

#[test]
fn sub_buffer_merge_shader_validates() {
    parse(
        "sub_buffer_merge.wgsl",
        include_str!("shaders/sub_buffer_merge.wgsl"),
    );
}

#[test]
fn sspl_shader_matches_uniform() {
    let m = parse("sspl.wgsl", include_str!("shaders/sspl.wgsl"));
    assert_eq!(
        struct_size(&m, "SsplUniform") as usize,
        std::mem::size_of::<crate::sspl::SsplUniform>()
    );
}

#[test]
fn screen_fill_shader_is_valid() {
    parse("screen_fill.wgsl", include_str!("shaders/screen_fill.wgsl"));
}

#[test]
fn low_rez_shader_is_valid() {
    parse("low_rez.wgsl", include_str!("shaders/low_rez.wgsl"));
}

#[test]
fn stage_particle_shaders_match_uniforms() {
    let sim = parse(
        "stage_particles_sim.wgsl",
        include_str!("shaders/stage_particles_sim.wgsl"),
    );
    assert_eq!(
        struct_size(&sim, "Step") as usize,
        std::mem::size_of::<crate::stage_particles::GpuStep>()
    );
    let draw = parse(
        "stage_particles.wgsl",
        include_str!("shaders/stage_particles.wgsl"),
    );
    assert_eq!(
        struct_size(&draw, "Look") as usize,
        std::mem::size_of::<crate::stage_particles::GpuLook>()
    );
}

#[test]
fn decal_color_matches_its_description() {
    let t = crate::builtin_shader::technique("decalcolor").expect("built in");
    let m = parse("decal_color.wgsl", &t.translated.source);
    let mut declared: Vec<u32> = m
        .global_variables
        .iter()
        .filter_map(|(_, v)| v.binding.map(|b| b.binding))
        .collect();
    declared.sort_unstable();
    let described: Vec<u32> = t.translated.bindings.iter().map(|b| b.binding).collect();
    assert_eq!(declared, described);
    for (stage, entry) in [
        (naga::ShaderStage::Vertex, t.translated.vertex_entry),
        (naga::ShaderStage::Fragment, t.translated.fragment_entry),
    ] {
        assert!(
            m.entry_points
                .iter()
                .any(|e| e.stage == stage && e.name == entry)
        );
    }
    assert!(crate::builtin_shader::technique("White").is_none());
}

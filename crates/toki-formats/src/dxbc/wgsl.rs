//! Translates decoded [`Shader`]s into WGSL source at load time.
//!
//! Registers are modelled the way the bytecode treats them: untyped 32-bit
//! lanes. Every temp, input and output register is a `vec4<u32>`; each
//! instruction bit-casts its sources to the type it operates on (`f32`, `i32`
//! or `u32`) and its result back, so integer and float data share registers
//! exactly as on D3D. Constant buffers become `array<vec4<u32>, N>` uniforms.
//!
//! A vertex and a pixel shader are translated together ([`translate_pair`]) so
//! their varyings get matching locations and interpolation. Each stage's
//! registers are module-scope `var<private>`s with a stage prefix, its program
//! is a function (`vs_body` / `ps_body`) that calls its parts, and the entry points copy the stage
//! inputs into registers, run the body, and read the outputs back.
//!
//! Bind group 0 holds every resource, at these binding numbers:
//! vertex `cb#` → `#`, pixel `cb#` → `16 + #`, pixel `t#` → `32 + #`,
//! pixel `s#` → `48 + #`, vertex `t#` → `64 + #`, vertex `s#` → `80 + #`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write as _};

use super::{
    BindingKind, Components, Index, Instruction, Modifier, Operand, Shader, SigElement, Stage, op,
    operand_type as ot,
};

/// Why a shader could not be translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslateError(pub String);

impl fmt::Display for TranslateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TranslateError {}

type Result<T> = std::result::Result<T, TranslateError>;

/// Raise this whenever the generated WGSL or its bindings change, so saved
/// translations ([`crate::wgsl_cache`]) are redone.
pub const TRANSLATOR_VERSION: u32 = 4;

/// How many instructions in a row, without flow control, become a function of
/// their own. The time that naga (wgpu's WGSL front end) takes for a function
/// grows with the square of its length, and the game's shaders have hundreds
/// of instructions: in one piece, one takes over 100 ms.
const PART_LEN: usize = 12;
/// The same where flow control follows.
const SHORT_PART_LEN: usize = 3;

fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(TranslateError(msg.into()))
}

#[derive(Debug, Clone)]
pub struct Options {
    /// How many `SV_Target` outputs the render pass has; writes to later
    /// targets (such as XV2's glare MRT) are dropped.
    pub color_targets: u32,
    /// Minimum sizes, in 16-byte rows, for constant buffers by reflected name.
    /// Lets a caller index past the game's limits, such as a bone palette
    /// sized for a whole skeleton instead of 24 bones.
    pub min_cbuffer_rows: Vec<(String, u32)>,
    /// The shaders work on gamma-encoded colour; decode `SV_Target0`'s RGB
    /// from sRGB so the result is right on an sRGB render target.
    pub linearize_target0: bool,
    /// Values of pixel shader inputs, by semantic, that the vertex shader
    /// does not write. Others read zero.
    pub unwritten: Vec<(String, u32, [f32; 4])>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            color_targets: 1,
            min_cbuffer_rows: Vec::new(),
            linearize_target0: false,
            unwritten: Vec::new(),
        }
    }
}

/// Texture sample types, as WGSL needs them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureSample {
    Float,
    Sint,
    Uint,
    Depth,
}

/// `D3D10_SB_RESOURCE_DIMENSION` values a translated shader can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextureDim {
    D1,
    D2,
    D2Array,
    D3,
    Cube,
    CubeArray,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResourceKind {
    /// A constant buffer of `size` bytes (a multiple of 16).
    Uniform {
        size: u32,
    },
    Texture {
        dim: TextureDim,
        sample: TextureSample,
    },
    Sampler {
        comparison: bool,
    },
}

/// One resource the generated module declares in bind group 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceBinding {
    pub binding: u32,
    pub stage: Stage,
    /// The D3D register number (`b#`, `t#` or `s#`).
    pub register: u32,
    /// The reflected name (`ps_common_cb`, `Texture_SamplerToon`, ...), if any.
    pub name: Option<String>,
    pub kind: ResourceKind,
}

/// One vertex attribute the generated vertex entry point reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VertexInput {
    pub location: u32,
    pub semantic: String,
    pub semantic_index: u32,
    /// 1 uint, 2 sint, 3 float.
    pub component_type: u32,
    /// 1..=4.
    pub components: u32,
}

#[derive(Debug, Clone)]
pub struct Translated {
    pub source: String,
    pub vertex_entry: &'static str,
    pub fragment_entry: &'static str,
    pub bindings: Vec<ResourceBinding>,
    pub vertex_inputs: Vec<VertexInput>,
}

/// Translates a vertex and pixel shader into one WGSL module with the entry
/// points `vs_main` and `ps_main`.
pub fn translate_pair(vs: &Shader, ps: &Shader, opts: &Options) -> Result<Translated> {
    if vs.stage != Stage::Vertex || ps.stage != Stage::Pixel {
        return err("translate_pair needs a vertex and a pixel shader");
    }
    let ps_interp = pixel_interpolation(ps);
    let varyings = Varyings::build(&vs.outputs, &ps.inputs, &ps_interp)?;
    let mut out = String::new();
    out.push_str(
        "// Translated at load time from Direct3D 11 bytecode by toki-formats::dxbc::wgsl.\n",
    );
    out.push_str("diagnostic(off, derivative_uniformity);\n\n");

    let mut bindings = Vec::new();
    let vs_t = StageWriter::new(vs, "vs_", opts)?.write(&mut out, &mut bindings)?;
    let ps_t = StageWriter::new(ps, "ps_", opts)?.write(&mut out, &mut bindings)?;

    let vertex_inputs = write_vertex_entry(&mut out, vs, &vs_t, &varyings, opts)?;
    write_pixel_entry(&mut out, ps, &ps_t, &varyings, opts)?;
    Ok(Translated {
        source: out,
        vertex_entry: "vs_main",
        fragment_entry: "ps_main",
        bindings,
        vertex_inputs,
    })
}

/// Translates one shader on its own (varyings get locations from its own
/// signature). Used to check whole archives; rendering uses [`translate_pair`].
pub fn translate_single(shader: &Shader, opts: &Options) -> Result<Translated> {
    let mut out = String::new();
    out.push_str("diagnostic(off, derivative_uniformity);\n\n");
    let mut bindings = Vec::new();
    match shader.stage {
        Stage::Vertex => {
            let interp = BTreeMap::new();
            let varyings = Varyings::build(&shader.outputs, &[], &interp)?;
            let t = StageWriter::new(shader, "vs_", opts)?.write(&mut out, &mut bindings)?;
            let vertex_inputs = write_vertex_entry(&mut out, shader, &t, &varyings, opts)?;
            Ok(Translated {
                source: out,
                vertex_entry: "vs_main",
                fragment_entry: "",
                bindings,
                vertex_inputs,
            })
        }
        Stage::Pixel => {
            let interp = pixel_interpolation(shader);
            let fake_vs: Vec<SigElement> = shader.inputs.clone();
            let varyings = Varyings::build(&fake_vs, &shader.inputs, &interp)?;
            let t = StageWriter::new(shader, "ps_", opts)?.write(&mut out, &mut bindings)?;
            write_pixel_entry(&mut out, shader, &t, &varyings, opts)?;
            Ok(Translated {
                source: out,
                vertex_entry: "",
                fragment_entry: "ps_main",
                bindings,
                vertex_inputs: Vec::new(),
            })
        }
        s => err(format!("unsupported shader stage {s:?}")),
    }
}

// ---------------------------------------------------------------------------
// Varyings

/// Interpolation of each pixel shader input register (`dcl_input_ps` mode).
fn pixel_interpolation(ps: &Shader) -> BTreeMap<u32, u32> {
    let mut map = BTreeMap::new();
    for i in &ps.instructions {
        if matches!(i.opcode, op::DCL_INPUT_PS | op::DCL_INPUT_PS_SIV)
            && let Some(reg) = i.operands.first().and_then(Operand::reg)
        {
            map.insert(reg, (i.token >> 11) & 0xf);
        }
    }
    map
}

struct Varying {
    semantic: String,
    index: u32,
    location: u32,
    /// WGSL type of the field, e.g. `vec3<f32>`.
    ty: String,
    first: u32,
    count: u32,
    component_type: u32,
    interpolation: String,
    /// Read by the pixel shader but not written by the vertex shader; D3D
    /// leaves it undefined, the vertex entry writes [`Options::unwritten`].
    unwritten: bool,
}

struct Varyings {
    list: Vec<Varying>,
}

fn mask_span(mask: u8) -> (u32, u32) {
    if mask == 0 {
        return (0, 4);
    }
    let mask = u32::from(mask & 0xf);
    let first = mask.trailing_zeros();
    let last = 31 - mask.leading_zeros();
    (first, last - first + 1)
}

fn scalar_type(component_type: u32) -> &'static str {
    match component_type {
        1 => "u32",
        2 => "i32",
        _ => "f32",
    }
}

fn vec_type(component_type: u32, count: u32) -> String {
    let s = scalar_type(component_type);
    if count == 1 {
        s.to_owned()
    } else {
        format!("vec{count}<{s}>")
    }
}

/// `SV_Target` (`D3D_NAME_TARGET`, or recognised by name for older compilers).
fn is_target(e: &SigElement) -> bool {
    e.system_value == 64 || e.semantic.eq_ignore_ascii_case("SV_Target")
}

fn is_system_value(e: &SigElement) -> bool {
    e.system_value != 0 || e.semantic.to_ascii_uppercase().starts_with("SV_")
}

impl Varyings {
    fn build(
        vs_out: &[SigElement],
        ps_in: &[SigElement],
        ps_interp: &BTreeMap<u32, u32>,
    ) -> Result<Self> {
        let key = |e: &SigElement| (e.semantic.to_ascii_uppercase(), e.semantic_index);
        let mut list: Vec<Varying> = Vec::new();
        for e in vs_out.iter().filter(|e| !is_system_value(e)) {
            let ps = ps_in.iter().find(|p| key(p) == key(e));
            let (first, count) = mask_span(e.mask);
            let component_type = ps.map(|p| p.component_type).unwrap_or(e.component_type);
            let mode = ps
                .and_then(|p| ps_interp.get(&p.register).copied())
                .unwrap_or(2);
            let interpolation = interpolation_attr(mode, component_type);
            list.push(Varying {
                semantic: e.semantic.to_ascii_uppercase(),
                index: e.semantic_index,
                location: list.len() as u32,
                ty: vec_type(component_type, count),
                first,
                count,
                component_type,
                interpolation,
                unwritten: false,
            });
        }
        for p in ps_in.iter().filter(|e| !is_system_value(e)) {
            if !list.iter().any(|v| (v.semantic.clone(), v.index) == key(p)) {
                let (first, count) = mask_span(p.mask);
                let mode = ps_interp.get(&p.register).copied().unwrap_or(2);
                list.push(Varying {
                    semantic: p.semantic.to_ascii_uppercase(),
                    index: p.semantic_index,
                    location: list.len() as u32,
                    ty: vec_type(p.component_type, count),
                    first,
                    count,
                    component_type: p.component_type,
                    interpolation: interpolation_attr(mode, p.component_type),
                    unwritten: true,
                });
            }
        }
        Ok(Self { list })
    }

    fn find(&self, e: &SigElement) -> Option<&Varying> {
        let name = e.semantic.to_ascii_uppercase();
        self.list
            .iter()
            .find(|v| v.semantic == name && v.index == e.semantic_index)
    }
}

fn interpolation_attr(mode: u32, component_type: u32) -> String {
    if component_type != 3 || mode == 1 {
        return "@interpolate(flat) ".to_owned();
    }
    match mode {
        3 => "@interpolate(perspective, centroid) ".to_owned(),
        4 => "@interpolate(linear) ".to_owned(),
        5 => "@interpolate(linear, centroid) ".to_owned(),
        6 => "@interpolate(perspective, sample) ".to_owned(),
        7 => "@interpolate(linear, sample) ".to_owned(),
        _ => String::new(),
    }
}

const LANES: [char; 4] = ['x', 'y', 'z', 'w'];

/// Copies a signature element into a `vec4<u32>` register (only its mask lanes).
fn copy_into_register(out: &mut String, reg: &str, field: &str, first: u32, count: u32, comp: u32) {
    for k in 0..count {
        let lane = LANES[(first + k) as usize];
        let src = if count == 1 {
            field.to_owned()
        } else {
            format!("{field}.{}", LANES[k as usize])
        };
        let src = if comp == 1 {
            src
        } else {
            format!("bitcast<u32>({src})")
        };
        let _ = writeln!(out, "    {reg}.{lane} = {src};");
    }
}

fn read_from_register(reg: &str, first: u32, count: u32, comp: u32) -> String {
    let lanes: String = (first..first + count).map(|i| LANES[i as usize]).collect();
    let raw = format!("{reg}.{lanes}");
    if comp == 1 {
        raw
    } else {
        let t = vec_type(comp, count);
        format!("bitcast<{t}>({raw})")
    }
}

fn write_vertex_entry(
    out: &mut String,
    vs: &Shader,
    t: &StageInfo,
    varyings: &Varyings,
    opts: &Options,
) -> Result<Vec<VertexInput>> {
    let mut inputs = Vec::new();
    out.push_str("struct VsIn {\n");
    for e in vs.inputs.iter() {
        if is_system_value(e) || !t.input_regs.contains(&e.register) {
            continue;
        }
        let (_, count) = mask_span(e.mask);
        let location = inputs.len() as u32;
        let _ = writeln!(
            out,
            "    @location({location}) a{location}: {},",
            vec_type(e.component_type, count)
        );
        inputs.push((e, location, count));
    }
    out.push_str("    @builtin(vertex_index) vertex_index: u32,\n");
    out.push_str("    @builtin(instance_index) instance_index: u32,\n");
    out.push_str("};\n\n");

    // Craters are drawn again at exactly the depth of an earlier pass.
    out.push_str("struct Varyings {\n    @invariant @builtin(position) position: vec4<f32>,\n");
    for v in &varyings.list {
        let _ = writeln!(
            out,
            "    @location({}) {}l{}: {},",
            v.location, v.interpolation, v.location, v.ty
        );
    }
    out.push_str("};\n\n");

    out.push_str("@vertex\nfn vs_main(i: VsIn) -> Varyings {\n");
    for (e, location, count) in &inputs {
        let (first, _) = mask_span(e.mask);
        copy_into_register(
            out,
            &format!("vs_v{}", e.register),
            &format!("i.a{location}"),
            first,
            *count,
            e.component_type,
        );
    }
    for (reg, sv) in &t.input_system_values {
        match sv {
            6 => {
                let _ = writeln!(out, "    vs_v{reg}.x = i.vertex_index;");
            }
            8 => {
                let _ = writeln!(out, "    vs_v{reg}.x = i.instance_index;");
            }
            sv => return err(format!("vertex input system value {sv}")),
        }
    }
    out.push_str("    vs_body();\n    var o: Varyings;\n");
    let mut wrote_position = false;
    for e in &vs.outputs {
        if e.system_value == 1 {
            let _ = writeln!(
                out,
                "    o.position = bitcast<vec4<f32>>(vs_o{});",
                e.register
            );
            wrote_position = true;
        } else if is_system_value(e) {
            continue;
        } else if let Some(v) = varyings.find(e) {
            let value = read_from_register(
                &format!("vs_o{}", e.register),
                v.first,
                v.count,
                v.component_type,
            );
            let _ = writeln!(out, "    o.l{} = {value};", v.location);
        }
    }
    for v in varyings.list.iter().filter(|v| v.unwritten) {
        let given = opts
            .unwritten
            .iter()
            .find(|(semantic, index, _)| *semantic == v.semantic && *index == v.index)
            .filter(|_| v.component_type == 3);
        let value = given.map_or_else(String::new, |(_, _, value)| {
            let parts = &value[v.first as usize..(v.first + v.count) as usize];
            parts
                .iter()
                .map(|x| float_literal(x.to_bits()))
                .collect::<Vec<_>>()
                .join(", ")
        });
        let _ = writeln!(out, "    o.l{} = {}({value});", v.location, v.ty);
    }
    if !wrote_position {
        return err("vertex shader writes no SV_Position");
    }
    out.push_str("    return o;\n}\n\n");
    Ok(inputs
        .into_iter()
        .map(|(e, location, count)| VertexInput {
            location,
            semantic: e.semantic.to_ascii_uppercase(),
            semantic_index: e.semantic_index,
            component_type: e.component_type,
            components: count,
        })
        .collect())
}

fn write_pixel_entry(
    out: &mut String,
    ps: &Shader,
    t: &StageInfo,
    varyings: &Varyings,
    opts: &Options,
) -> Result<()> {
    out.push_str("struct PsIn {\n    @builtin(position) position: vec4<f32>,\n");
    out.push_str("    @builtin(front_facing) front_facing: bool,\n");
    for e in ps.inputs.iter().filter(|e| !is_system_value(e)) {
        let v = varyings
            .find(e)
            .ok_or_else(|| TranslateError(format!("no varying for {}", e.semantic)))?;
        let _ = writeln!(
            out,
            "    @location({}) {}l{}: {},",
            v.location, v.interpolation, v.location, v.ty
        );
    }
    out.push_str("};\n\n");

    let targets: Vec<&SigElement> = ps
        .outputs
        .iter()
        .filter(|e| is_target(e) && e.semantic_index < opts.color_targets)
        .collect();
    let depth = t.writes_depth;
    out.push_str("struct PsOut {\n");
    for e in &targets {
        let _ = writeln!(
            out,
            "    @location({}) c{}: vec4<{}>,",
            e.semantic_index,
            e.semantic_index,
            scalar_type(e.component_type)
        );
    }
    if depth {
        out.push_str("    @builtin(frag_depth) depth: f32,\n");
    }
    if targets.is_empty() && !depth {
        return err("pixel shader writes no kept output");
    }
    out.push_str("};\n\n");

    if opts.linearize_target0 {
        out.push_str(
            "fn srgb_to_linear(c: vec3<f32>) -> vec3<f32> {\n    let x = clamp(c, vec3<f32>(0.0), vec3<f32>(1.0));\n    return select(pow((x + 0.055) / 1.055, vec3<f32>(2.4)), x / 12.92, x <= vec3<f32>(0.04045));\n}\n\n",
        );
    }
    out.push_str("@fragment\nfn ps_main(i: PsIn) -> PsOut {\n");
    for e in &ps.inputs {
        let reg = format!("ps_v{}", e.register);
        match e.system_value {
            0 if !is_system_value(e) => {
                let v = varyings.find(e).unwrap();
                // The same semantic can sit in other lanes of the register than
                // where the vertex shader writes it.
                let (first, count) = mask_span(e.mask);
                let first = if count == v.count { first } else { v.first };
                copy_into_register(
                    out,
                    &reg,
                    &format!("i.l{}", v.location),
                    first,
                    v.count,
                    v.component_type,
                );
            }
            // SV_Position: D3D's w is clip w, WGSL's is its reciprocal.
            1 => {
                let _ = writeln!(
                    out,
                    "    {reg} = bitcast<vec4<u32>>(vec4<f32>(i.position.xyz, 1.0 / i.position.w));"
                );
            }
            // SV_IsFrontFace.
            9 => {
                let (first, _) = mask_span(e.mask);
                let _ = writeln!(
                    out,
                    "    {reg}.{} = select(0u, 0xffffffffu, i.front_facing);",
                    LANES[first as usize]
                );
            }
            sv => return err(format!("pixel input system value {sv} ({})", e.semantic)),
        }
    }
    out.push_str("    ps_body();\n    var o: PsOut;\n");
    for e in &targets {
        let value = format!(
            "bitcast<vec4<{}>>(ps_o{})",
            scalar_type(e.component_type),
            e.register
        );
        if opts.linearize_target0 && e.semantic_index == 0 && e.component_type == 3 {
            let _ = writeln!(
                out,
                "    let c{0} = {value};\n    o.c{0} = vec4<f32>(srgb_to_linear(c{0}.rgb), c{0}.a);",
                e.semantic_index
            );
        } else {
            let _ = writeln!(out, "    o.c{} = {value};", e.semantic_index);
        }
    }
    if depth {
        out.push_str("    o.depth = bitcast<f32>(ps_odepth);\n");
    }
    out.push_str("    return o;\n}\n");
    Ok(())
}

// ---------------------------------------------------------------------------
// Stage bodies

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ty {
    F,
    I,
    U,
}

impl Ty {
    fn vec(self) -> &'static str {
        match self {
            Ty::F => "vec4<f32>",
            Ty::I => "vec4<i32>",
            Ty::U => "vec4<u32>",
        }
    }
}

fn is_flow_control(opcode: u16) -> bool {
    matches!(
        opcode,
        op::IF
            | op::ELSE
            | op::ENDIF
            | op::LOOP
            | op::ENDLOOP
            | op::BREAK
            | op::BREAKC
            | op::CONTINUE
            | op::CONTINUEC
            | op::RET
            | op::RETC
            | op::SWITCH
            | op::CASE
            | op::DEFAULT
            | op::ENDSWITCH
    )
}

struct TextureDecl {
    dim: TextureDim,
    sample: TextureSample,
}

/// What the entry points need to know about a translated stage.
struct StageInfo {
    input_regs: BTreeSet<u32>,
    input_system_values: Vec<(u32, u32)>,
    writes_depth: bool,
}

enum Block {
    If,
    Loop,
    Switch {
        open: bool,
        labels: Vec<String>,
        has_default: bool,
    },
}

struct StageWriter<'a> {
    shader: &'a Shader,
    p: &'static str,
    opts: &'a Options,
    temps: u32,
    indexable: BTreeMap<u32, (u32, u32)>,
    textures: BTreeMap<u32, TextureDecl>,
    samplers: BTreeMap<u32, bool>,
    cbuffers: BTreeMap<u32, u32>,
    inputs: BTreeSet<u32>,
    input_svs: Vec<(u32, u32)>,
    outputs: BTreeSet<u32>,
    writes_depth: bool,
    body: String,
    /// Pieces taken out of `body`, which calls them ([`PART_LEN`]).
    parts: Vec<String>,
    /// Where in `body` the last instructions without flow control start.
    run_start: usize,
    run_len: usize,
    indent: usize,
    blocks: Vec<Block>,
    last_terminates: bool,
}

impl<'a> StageWriter<'a> {
    fn new(shader: &'a Shader, p: &'static str, opts: &'a Options) -> Result<Self> {
        let mut w = Self {
            shader,
            p,
            opts,
            temps: 0,
            indexable: BTreeMap::new(),
            textures: BTreeMap::new(),
            samplers: BTreeMap::new(),
            cbuffers: BTreeMap::new(),
            inputs: BTreeSet::new(),
            input_svs: Vec::new(),
            outputs: BTreeSet::new(),
            writes_depth: false,
            body: String::new(),
            parts: Vec::new(),
            run_start: 0,
            run_len: 0,
            indent: 1,
            blocks: Vec::new(),
            last_terminates: false,
        };
        w.scan_declarations()?;
        Ok(w)
    }

    fn scan_declarations(&mut self) -> Result<()> {
        let mut compare_textures = BTreeSet::new();
        let mut compare_samplers = BTreeSet::new();
        let mut plain_samplers = BTreeSet::new();
        for i in &self.shader.instructions {
            let reg = || i.operands.first().and_then(Operand::reg);
            match i.opcode {
                op::DCL_TEMPS => self.temps = i.extra.first().copied().unwrap_or(0),
                op::DCL_INDEXABLE_TEMP => {
                    if let [reg, count, comps, ..] = i.extra[..] {
                        self.indexable.insert(reg, (count, comps));
                    }
                }
                op::DCL_CONSTANT_BUFFER => {
                    let o = &i.operands[0];
                    if let [Index::Imm(slot), Index::Imm(size), ..] = o.indices[..] {
                        // Dynamically indexed buffers may be read past the declared
                        // size; use the reflected size when it is larger.
                        let cb = self.shader.cbuffer_at_slot(slot);
                        let reflected = cb.map(|c| c.size.div_ceil(16)).unwrap_or(0);
                        let wanted = cb
                            .and_then(|c| {
                                self.opts
                                    .min_cbuffer_rows
                                    .iter()
                                    .find(|(n, _)| *n == c.name)
                            })
                            .map(|&(_, rows)| rows)
                            .unwrap_or(0);
                        self.cbuffers
                            .insert(slot, size.max(reflected).max(wanted).max(1));
                    } else {
                        return err("constant buffer declaration without immediate slot");
                    }
                }
                op::DCL_RESOURCE => {
                    let slot = reg().ok_or_else(|| TranslateError("resource slot".into()))?;
                    let dim = match (i.token >> 11) & 0x1f {
                        2 => TextureDim::D1,
                        3 => TextureDim::D2,
                        5 => TextureDim::D3,
                        6 => TextureDim::Cube,
                        8 => TextureDim::D2Array,
                        10 => TextureDim::CubeArray,
                        d => return err(format!("resource dimension {d}")),
                    };
                    let ret = i.extra.first().copied().unwrap_or(0x5555) & 0xf;
                    let sample = match ret {
                        3 => TextureSample::Sint,
                        4 => TextureSample::Uint,
                        _ => TextureSample::Float,
                    };
                    self.textures.insert(slot, TextureDecl { dim, sample });
                }
                op::DCL_SAMPLER => {
                    let slot = reg().ok_or_else(|| TranslateError("sampler slot".into()))?;
                    self.samplers.insert(slot, false);
                }
                op::DCL_INPUT | op::DCL_INPUT_PS | op::DCL_INPUT_PS_SIV => {
                    if let Some(o) = i.operands.first() {
                        match o.ty {
                            ot::INPUT => {
                                self.inputs.insert(o.reg().unwrap_or(0));
                            }
                            ot::INPUT_PRIMITIVEID => return err("primitive id input"),
                            _ => {}
                        }
                    }
                }
                op::DCL_INPUT_SGV | op::DCL_INPUT_SIV | op::DCL_INPUT_PS_SGV => {
                    let r = reg().unwrap_or(0);
                    self.inputs.insert(r);
                    if self.shader.stage == Stage::Vertex {
                        self.input_svs
                            .push((r, i.extra.first().copied().unwrap_or(0)));
                    }
                }
                op::DCL_OUTPUT | op::DCL_OUTPUT_SIV | op::DCL_OUTPUT_SGV => {
                    if let Some(o) = i.operands.first() {
                        if o.ty == ot::OUTPUT_DEPTH {
                            self.writes_depth = true;
                        } else if o.ty == ot::OUTPUT {
                            self.outputs.insert(o.reg().unwrap_or(0));
                        } else {
                            return err(format!("output operand type {}", o.ty));
                        }
                    }
                }
                op::SAMPLE_C | op::SAMPLE_C_LZ => {
                    if let (Some(t), Some(s)) = (i.operands.get(2), i.operands.get(3)) {
                        compare_textures.insert(t.reg().unwrap_or(0));
                        compare_samplers.insert(s.reg().unwrap_or(0));
                    }
                }
                op::SAMPLE | op::SAMPLE_L | op::SAMPLE_B | op::SAMPLE_D => {
                    if let Some(s) = i.operands.get(3) {
                        plain_samplers.insert(s.reg().unwrap_or(0));
                    }
                }
                _ => {}
            }
        }
        for s in &compare_samplers {
            if plain_samplers.contains(s) {
                return err(format!(
                    "sampler s{s} used for both compare and plain sampling"
                ));
            }
            self.samplers.insert(*s, true);
        }
        for t in &compare_textures {
            if let Some(d) = self.textures.get_mut(t) {
                d.sample = TextureSample::Depth;
            }
        }
        // Pixel shaders' system value inputs are handled by the entry point.
        Ok(())
    }

    fn binding_base(&self) -> (u32, u32, u32) {
        match self.shader.stage {
            Stage::Vertex => (0, 64, 80),
            _ => (16, 32, 48),
        }
    }

    fn write(mut self, out: &mut String, bindings: &mut Vec<ResourceBinding>) -> Result<StageInfo> {
        let p = self.p;
        let (cb_base, tex_base, samp_base) = self.binding_base();
        let stage = self.shader.stage;
        for (&slot, &size) in &self.cbuffers {
            let binding = cb_base + slot;
            let _ = writeln!(
                out,
                "@group(0) @binding({binding}) var<uniform> {p}cb{slot}: array<vec4<u32>, {size}>;"
            );
            bindings.push(ResourceBinding {
                binding,
                stage,
                register: slot,
                name: self
                    .shader
                    .bindings
                    .iter()
                    .find(|b| b.kind == BindingKind::ConstantBuffer && b.slot == slot)
                    .map(|b| b.name.clone()),
                kind: ResourceKind::Uniform { size: size * 16 },
            });
        }
        for (&slot, decl) in &self.textures {
            let binding = tex_base + slot;
            let s = match decl.sample {
                TextureSample::Float | TextureSample::Depth => "f32",
                TextureSample::Sint => "i32",
                TextureSample::Uint => "u32",
            };
            let ty = match (decl.dim, decl.sample) {
                (TextureDim::D2, TextureSample::Depth) => "texture_depth_2d".to_owned(),
                (TextureDim::D2Array, TextureSample::Depth) => "texture_depth_2d_array".to_owned(),
                (TextureDim::Cube, TextureSample::Depth) => "texture_depth_cube".to_owned(),
                (_, TextureSample::Depth) => return err("depth texture dimension"),
                (TextureDim::D1, _) => format!("texture_1d<{s}>"),
                (TextureDim::D2, _) => format!("texture_2d<{s}>"),
                (TextureDim::D2Array, _) => format!("texture_2d_array<{s}>"),
                (TextureDim::D3, _) => format!("texture_3d<{s}>"),
                (TextureDim::Cube, _) => format!("texture_cube<{s}>"),
                (TextureDim::CubeArray, _) => format!("texture_cube_array<{s}>"),
            };
            let _ = writeln!(out, "@group(0) @binding({binding}) var {p}t{slot}: {ty};");
            bindings.push(ResourceBinding {
                binding,
                stage,
                register: slot,
                name: self
                    .shader
                    .binding_name(BindingKind::Texture, slot)
                    .map(str::to_owned),
                kind: ResourceKind::Texture {
                    dim: decl.dim,
                    sample: decl.sample,
                },
            });
        }
        for (&slot, &comparison) in &self.samplers {
            let binding = samp_base + slot;
            let ty = if comparison {
                "sampler_comparison"
            } else {
                "sampler"
            };
            let _ = writeln!(out, "@group(0) @binding({binding}) var {p}s{slot}: {ty};");
            bindings.push(ResourceBinding {
                binding,
                stage,
                register: slot,
                name: self
                    .shader
                    .binding_name(BindingKind::Sampler, slot)
                    .map(str::to_owned),
                kind: ResourceKind::Sampler { comparison },
            });
        }
        for r in 0..self.temps {
            let _ = writeln!(out, "var<private> {p}r{r}: vec4<u32>;");
        }
        for (r, (count, _)) in &self.indexable {
            let _ = writeln!(out, "var<private> {p}x{r}: array<vec4<u32>, {count}>;");
        }
        let input_regs: BTreeSet<u32> = self
            .inputs
            .iter()
            .copied()
            .chain(self.shader.inputs.iter().map(|e| e.register))
            .collect();
        for r in &input_regs {
            let _ = writeln!(out, "var<private> {p}v{r}: vec4<u32>;");
        }
        let output_regs: BTreeSet<u32> = self
            .outputs
            .iter()
            .copied()
            .chain(
                self.shader
                    .outputs
                    .iter()
                    .filter(|e| {
                        e.system_value != 65 && !e.semantic.eq_ignore_ascii_case("SV_DEPTH")
                    })
                    .map(|e| e.register),
            )
            .collect();
        for r in &output_regs {
            let _ = writeln!(out, "var<private> {p}o{r}: vec4<u32>;");
        }
        if self.writes_depth {
            let _ = writeln!(out, "var<private> {p}odepth: u32;");
        }
        out.push('\n');

        let instructions = &self.shader.instructions;
        for inst in instructions {
            let is_flow_control = is_flow_control(inst.opcode);
            let longest = if is_flow_control {
                SHORT_PART_LEN
            } else {
                PART_LEN
            };
            if self.run_len >= longest {
                self.move_run_to_part();
            }
            self.instruction(inst)?;
            if is_flow_control {
                self.start_run();
            } else {
                self.run_len += 1;
            }
        }
        if !self.blocks.is_empty() {
            return err("unterminated control flow block");
        }
        for (i, part) in self.parts.iter().enumerate() {
            let _ = writeln!(out, "fn {p}body{i}() {{\n{part}}}\n");
        }
        let _ = writeln!(out, "fn {p}body() {{");
        out.push_str(&self.body);
        out.push_str("}\n\n");
        let _ = self.opts;
        Ok(StageInfo {
            input_regs: self.inputs.clone(),
            input_system_values: self.input_svs.clone(),
            writes_depth: self.writes_depth,
        })
    }

    // -- emission helpers ----------------------------------------------------

    fn line(&mut self, s: &str) {
        self.open_pending_case();
        for _ in 0..self.indent {
            self.body.push_str("    ");
        }
        self.body.push_str(s);
        self.body.push('\n');
        self.last_terminates = false;
    }

    fn raw_line(&mut self, s: &str) {
        for _ in 0..self.indent {
            self.body.push_str("    ");
        }
        self.body.push_str(s);
        self.body.push('\n');
    }

    /// Opens a `case` clause if a switch has labels waiting for a body.
    fn open_pending_case(&mut self) {
        let Some(Block::Switch { open, labels, .. }) = self.blocks.last_mut() else {
            return;
        };
        if *open || labels.is_empty() {
            return;
        }
        let head = format!("case {}: {{", labels.join(", "));
        labels.clear();
        *open = true;
        self.raw_line(&head);
        self.indent += 1;
        self.start_run();
    }

    fn start_run(&mut self) {
        (self.run_start, self.run_len) = (self.body.len(), 0);
    }

    /// Has `body` call the last instructions instead of holding them.
    fn move_run_to_part(&mut self) {
        let part = self.body.split_off(self.run_start);
        if !part.is_empty() {
            self.raw_line(&format!("{}body{}();", self.p, self.parts.len()));
            self.parts.push(part);
        }
        self.start_run();
    }

    fn index_expr(&self, idx: &Index) -> Result<String> {
        Ok(match idx {
            Index::Imm(i) => format!("{i}u"),
            Index::Relative(base, o) => {
                let r = self.src(o, Ty::U)?;
                if *base == 0 {
                    format!("{r}.x")
                } else {
                    format!("({base}u + {r}.x)")
                }
            }
        })
    }

    /// The register a source or destination operand names, as a `vec4<u32>` place.
    fn place(&self, o: &Operand) -> Result<String> {
        let p = self.p;
        let reg = |k: usize| -> Result<String> {
            o.indices
                .get(k)
                .ok_or_else(|| TranslateError("operand index".into()))
                .and_then(|i| self.index_expr(i))
        };
        let imm = |k: usize| match o.indices.get(k) {
            Some(Index::Imm(i)) => Ok(*i),
            _ => err("register operand needs an immediate register number"),
        };
        Ok(match o.ty {
            ot::TEMP => format!("{p}r{}", imm(0)?),
            ot::INPUT => format!("{p}v{}", imm(0)?),
            ot::OUTPUT => format!("{p}o{}", imm(0)?),
            ot::INDEXABLE_TEMP => format!("{p}x{}[{}]", imm(0)?, reg(1)?),
            ot::CONSTANT_BUFFER => format!("{p}cb{}[{}]", imm(0)?, reg(1)?),
            t => return err(format!("operand type {t} as a register")),
        })
    }

    fn swizzle(o: &Operand) -> String {
        match o.components {
            Components::Swizzle(s) if s != [0, 1, 2, 3] => {
                format!(
                    ".{}",
                    s.iter().map(|&c| LANES[c as usize]).collect::<String>()
                )
            }
            Components::Select(c) => {
                let l = LANES[c as usize];
                format!(".{l}{l}{l}{l}")
            }
            _ => String::new(),
        }
    }

    /// A source operand as a 4-lane value of type `ty`, modifiers applied.
    fn src(&self, o: &Operand, ty: Ty) -> Result<String> {
        let base = if o.ty == ot::IMM32 {
            let vals: Vec<u32> = if o.components == Components::One {
                vec![o.imm[0]; 4]
            } else {
                o.imm.to_vec()
            };
            match ty {
                Ty::F => {
                    let parts: Vec<String> = vals.iter().map(|&v| float_literal(v)).collect();
                    format!("vec4<f32>({})", parts.join(", "))
                }
                Ty::I => {
                    let parts: Vec<String> =
                        vals.iter().map(|&v| format!("{}i", v as i32)).collect();
                    format!("vec4<i32>({})", parts.join(", "))
                        .replace("-2147483648i", "i32(-2147483647 - 1)")
                }
                Ty::U => {
                    let parts: Vec<String> = vals.iter().map(|&v| format!("{v}u")).collect();
                    format!("vec4<u32>({})", parts.join(", "))
                }
            }
        } else {
            let mut raw = self.place(o)?;
            if o.components == Components::One {
                raw = format!("vec4<u32>({raw}.x)");
            } else {
                raw.push_str(&Self::swizzle(o));
            }
            match ty {
                Ty::U => raw,
                t => format!("bitcast<{}>({raw})", t.vec()),
            }
        };
        Ok(match (o.modifier, ty) {
            (Modifier::None, _) => base,
            (Modifier::Neg, Ty::U) => format!("(vec4<u32>(0u) - {base})"),
            (Modifier::Neg, _) => format!("(-{base})"),
            (Modifier::Abs, Ty::U) => base,
            (Modifier::Abs, _) => format!("abs({base})"),
            (Modifier::AbsNeg, Ty::U) => format!("(vec4<u32>(0u) - {base})"),
            (Modifier::AbsNeg, _) => format!("(-abs({base}))"),
        })
    }

    /// The first lane of a source, as a scalar of type `ty`.
    fn scalar(&self, o: &Operand, ty: Ty) -> Result<String> {
        Ok(format!("{}.x", self.src(o, ty)?))
    }

    /// Writes a 4-lane value of type `ty` to a destination, honouring the
    /// write mask and the saturate flag.
    fn store(&mut self, dst: &Operand, value: String, ty: Ty, saturate: bool) -> Result<()> {
        if dst.ty == ot::NULL {
            return Ok(());
        }
        let value = if saturate && ty == Ty::F {
            format!("clamp({value}, vec4<f32>(0.0), vec4<f32>(1.0))")
        } else {
            value
        };
        let value = match ty {
            Ty::U => value,
            _ => format!("bitcast<vec4<u32>>({value})"),
        };
        if dst.ty == ot::OUTPUT_DEPTH {
            let line = format!("{}odepth = ({value}).x;", self.p);
            self.line(&line);
            return Ok(());
        }
        if dst.ty == ot::OUTPUT && self.shader.stage == Stage::Pixel {
            // Drop writes to render targets the pass does not have.
            if let Some(reg) = dst.reg() {
                let is_dropped = self.shader.outputs.iter().any(|e| {
                    e.register == reg
                        && e.system_value == 64
                        && e.semantic_index >= self.opts.color_targets
                });
                if is_dropped {
                    return Ok(());
                }
            }
        }
        let place = self.place(dst)?;
        let mask = match dst.components {
            Components::Mask(m) => m,
            Components::One => 1,
            _ => 0xf,
        };
        if mask == 0xf {
            self.line(&format!("{place} = {value};"));
        } else {
            let mut s = format!("{{ let t = {value};");
            for (k, lane) in LANES.iter().enumerate() {
                if mask & (1 << k) != 0 {
                    let _ = write!(s, " {place}.{lane} = t.{lane};");
                }
            }
            s.push_str(" }");
            self.line(&s);
        }
        Ok(())
    }

    fn cond(&self, inst: &Instruction, k: usize) -> Result<String> {
        let o = inst
            .operands
            .get(k)
            .ok_or_else(|| TranslateError("missing condition".into()))?;
        let s = self.scalar(o, Ty::U)?;
        Ok(if inst.test_nonzero() {
            format!("{s} != 0u")
        } else {
            format!("{s} == 0u")
        })
    }

    fn ops(&self, inst: &Instruction, n: usize) -> Result<()> {
        if inst.operands.len() < n {
            return err(format!("opcode {} needs {n} operands", inst.opcode));
        }
        Ok(())
    }

    // -- instructions --------------------------------------------------------

    fn instruction(&mut self, inst: &Instruction) -> Result<()> {
        use Ty::*;
        let o = &inst.operands;
        let sat = inst.saturate();
        let bin = |w: &Self, f: &dyn Fn(String, String) -> String, t: Ty| -> Result<String> {
            Ok(f(w.src(&o[1], t)?, w.src(&o[2], t)?))
        };
        let cmp = |w: &Self, opr: &str, t: Ty| -> Result<String> {
            Ok(format!(
                "select(vec4<u32>(0u), vec4<u32>(0xffffffffu), {} {opr} {})",
                w.src(&o[1], t)?,
                w.src(&o[2], t)?
            ))
        };
        let un = |w: &Self, f: &str, t: Ty| -> Result<String> {
            Ok(format!("{f}({})", w.src(&o[1], t)?))
        };

        match inst.opcode {
            op::DCL_RESOURCE
            | op::DCL_CONSTANT_BUFFER
            | op::DCL_SAMPLER
            | op::DCL_INDEX_RANGE
            | op::DCL_INPUT
            | op::DCL_INPUT_SGV
            | op::DCL_INPUT_SIV
            | op::DCL_INPUT_PS
            | op::DCL_INPUT_PS_SGV
            | op::DCL_INPUT_PS_SIV
            | op::DCL_OUTPUT
            | op::DCL_OUTPUT_SGV
            | op::DCL_OUTPUT_SIV
            | op::DCL_TEMPS
            | op::DCL_INDEXABLE_TEMP
            | op::DCL_GLOBAL_FLAGS
            | op::NOP
            | op::CUSTOMDATA => {
                if inst.opcode == op::CUSTOMDATA && (inst.token >> 11) & 0x1fffff == 3 {
                    return err("immediate constant buffer");
                }
            }

            // Float arithmetic.
            op::ADD => {
                self.ops(inst, 3)?;
                let v = bin(self, &|a, b| format!("({a} + {b})"), F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::MUL => {
                self.ops(inst, 3)?;
                let v = bin(self, &|a, b| format!("({a} * {b})"), F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::DIV => {
                self.ops(inst, 3)?;
                let v = bin(self, &|a, b| format!("({a} / {b})"), F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::MIN => {
                self.ops(inst, 3)?;
                let v = bin(self, &|a, b| format!("min({a}, {b})"), F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::MAX => {
                self.ops(inst, 3)?;
                let v = bin(self, &|a, b| format!("max({a}, {b})"), F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::MAD => {
                self.ops(inst, 4)?;
                let v = format!(
                    "({} * {} + {})",
                    self.src(&o[1], F)?,
                    self.src(&o[2], F)?,
                    self.src(&o[3], F)?
                );
                self.store(&o[0], v, F, sat)?;
            }
            op::DP2 | op::DP3 | op::DP4 => {
                self.ops(inst, 3)?;
                let lanes = match inst.opcode {
                    op::DP2 => "xy",
                    op::DP3 => "xyz",
                    _ => "",
                };
                let (a, b) = (self.src(&o[1], F)?, self.src(&o[2], F)?);
                let d = if lanes.is_empty() {
                    format!("dot({a}, {b})")
                } else {
                    format!("dot({a}.{lanes}, {b}.{lanes})")
                };
                self.store(&o[0], format!("vec4<f32>({d})"), F, sat)?;
            }
            op::EXP => {
                let v = un(self, "exp2", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::LOG => {
                let v = un(self, "log2", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::RSQ => {
                let v = un(self, "inverseSqrt", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::SQRT => {
                let v = un(self, "sqrt", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::FRC => {
                let v = un(self, "fract", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::ROUND_NE => {
                let v = un(self, "round", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::ROUND_NI => {
                let v = un(self, "floor", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::ROUND_PI => {
                let v = un(self, "ceil", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::ROUND_Z => {
                let v = un(self, "trunc", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::RCP => {
                let v = format!("(vec4<f32>(1.0) / {})", self.src(&o[1], F)?);
                self.store(&o[0], v, F, sat)?;
            }
            op::DERIV_RTX | op::DERIV_RTX_COARSE => {
                let v = un(self, "dpdx", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::DERIV_RTY | op::DERIV_RTY_COARSE => {
                let v = un(self, "dpdy", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::DERIV_RTX_FINE => {
                let v = un(self, "dpdxFine", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::DERIV_RTY_FINE => {
                let v = un(self, "dpdyFine", F)?;
                self.store(&o[0], v, F, sat)?;
            }
            op::SINCOS => {
                self.ops(inst, 3)?;
                let a = self.src(&o[2], F)?;
                self.store(&o[0], format!("sin({a})"), F, sat)?;
                self.store(&o[1], format!("cos({a})"), F, sat)?;
            }
            op::EQ => {
                let v = cmp(self, "==", F)?;
                self.store(&o[0], v, U, false)?;
            }
            op::NE => {
                let v = cmp(self, "!=", F)?;
                self.store(&o[0], v, U, false)?;
            }
            op::LT => {
                let v = cmp(self, "<", F)?;
                self.store(&o[0], v, U, false)?;
            }
            op::GE => {
                let v = cmp(self, ">=", F)?;
                self.store(&o[0], v, U, false)?;
            }

            // Moves.
            op::MOV => {
                self.ops(inst, 2)?;
                if sat || o[1].modifier != Modifier::None {
                    let v = self.src(&o[1], F)?;
                    self.store(&o[0], v, F, sat)?;
                } else {
                    let v = self.src(&o[1], U)?;
                    self.store(&o[0], v, U, false)?;
                }
            }
            op::MOVC => {
                self.ops(inst, 4)?;
                let c = self.src(&o[1], U)?;
                if sat || o[2].modifier != Modifier::None || o[3].modifier != Modifier::None {
                    let v = format!(
                        "select({}, {}, {c} != vec4<u32>(0u))",
                        self.src(&o[3], F)?,
                        self.src(&o[2], F)?
                    );
                    self.store(&o[0], v, F, sat)?;
                } else {
                    let v = format!(
                        "select({}, {}, {c} != vec4<u32>(0u))",
                        self.src(&o[3], U)?,
                        self.src(&o[2], U)?
                    );
                    self.store(&o[0], v, U, false)?;
                }
            }
            op::SWAPC => return err("swapc"),

            // Integer arithmetic and bit operations.
            op::IADD => {
                let v = bin(self, &|a, b| format!("({a} + {b})"), I)?;
                self.store(&o[0], v, I, false)?;
            }
            op::IMAD => {
                self.ops(inst, 4)?;
                let v = format!(
                    "({} * {} + {})",
                    self.src(&o[1], I)?,
                    self.src(&o[2], I)?,
                    self.src(&o[3], I)?
                );
                self.store(&o[0], v, I, false)?;
            }
            op::UMAD => {
                self.ops(inst, 4)?;
                let v = format!(
                    "({} * {} + {})",
                    self.src(&o[1], U)?,
                    self.src(&o[2], U)?,
                    self.src(&o[3], U)?
                );
                self.store(&o[0], v, U, false)?;
            }
            op::IMUL | op::UMUL => {
                self.ops(inst, 4)?;
                if o[0].ty != ot::NULL {
                    return err("imul/umul high result");
                }
                let t = if inst.opcode == op::IMUL { I } else { U };
                let v = format!("({} * {})", self.src(&o[2], t)?, self.src(&o[3], t)?);
                self.store(&o[1], v, t, false)?;
            }
            op::UDIV => {
                self.ops(inst, 4)?;
                let (a, b) = (self.src(&o[2], U)?, self.src(&o[3], U)?);
                self.store(&o[0], format!("({a} / {b})"), U, false)?;
                self.store(&o[1], format!("({a} % {b})"), U, false)?;
            }
            op::IMAX => {
                let v = bin(self, &|a, b| format!("max({a}, {b})"), I)?;
                self.store(&o[0], v, I, false)?;
            }
            op::IMIN => {
                let v = bin(self, &|a, b| format!("min({a}, {b})"), I)?;
                self.store(&o[0], v, I, false)?;
            }
            op::UMAX => {
                let v = bin(self, &|a, b| format!("max({a}, {b})"), U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::UMIN => {
                let v = bin(self, &|a, b| format!("min({a}, {b})"), U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::INEG => {
                let v = format!("(vec4<i32>(0) - {})", self.src(&o[1], I)?);
                self.store(&o[0], v, I, false)?;
            }
            op::AND => {
                let v = bin(self, &|a, b| format!("({a} & {b})"), U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::OR => {
                let v = bin(self, &|a, b| format!("({a} | {b})"), U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::XOR => {
                let v = bin(self, &|a, b| format!("({a} ^ {b})"), U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::NOT => {
                let v = format!("(~{})", self.src(&o[1], U)?);
                self.store(&o[0], v, U, false)?;
            }
            op::ISHL => {
                let v = bin(self, &|a, b| format!("({a} << ({b} & vec4<u32>(31u)))"), U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::USHR => {
                let v = bin(self, &|a, b| format!("({a} >> ({b} & vec4<u32>(31u)))"), U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::ISHR => {
                self.ops(inst, 3)?;
                let v = format!(
                    "({} >> ({} & vec4<u32>(31u)))",
                    self.src(&o[1], I)?,
                    self.src(&o[2], U)?
                );
                self.store(&o[0], v, I, false)?;
            }
            op::IEQ => {
                let v = cmp(self, "==", I)?;
                self.store(&o[0], v, U, false)?;
            }
            op::INE => {
                let v = cmp(self, "!=", I)?;
                self.store(&o[0], v, U, false)?;
            }
            op::ILT => {
                let v = cmp(self, "<", I)?;
                self.store(&o[0], v, U, false)?;
            }
            op::IGE => {
                let v = cmp(self, ">=", I)?;
                self.store(&o[0], v, U, false)?;
            }
            op::ULT => {
                let v = cmp(self, "<", U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::UGE => {
                let v = cmp(self, ">=", U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::FTOI => {
                let v = format!("vec4<i32>({})", self.src(&o[1], F)?);
                self.store(&o[0], v, I, false)?;
            }
            op::FTOU => {
                let v = format!("vec4<u32>({})", self.src(&o[1], F)?);
                self.store(&o[0], v, U, false)?;
            }
            op::ITOF => {
                let v = format!("vec4<f32>({})", self.src(&o[1], I)?);
                self.store(&o[0], v, F, sat)?;
            }
            op::UTOF => {
                let v = format!("vec4<f32>({})", self.src(&o[1], U)?);
                self.store(&o[0], v, F, sat)?;
            }
            op::COUNTBITS => {
                let v = un(self, "countOneBits", U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::BFREV => {
                let v = un(self, "reverseBits", U)?;
                self.store(&o[0], v, U, false)?;
            }
            op::F32TOF16 => {
                let a = self.src(&o[1], F)?;
                let v = format!(
                    "vec4<u32>(pack2x16float(vec2<f32>({a}.x, 0.0)), pack2x16float(vec2<f32>({a}.y, 0.0)), pack2x16float(vec2<f32>({a}.z, 0.0)), pack2x16float(vec2<f32>({a}.w, 0.0)))"
                );
                self.store(&o[0], v, U, false)?;
            }
            op::F16TOF32 => {
                let a = self.src(&o[1], U)?;
                let v = format!(
                    "vec4<f32>(unpack2x16float({a}.x).x, unpack2x16float({a}.y).x, unpack2x16float({a}.z).x, unpack2x16float({a}.w).x)"
                );
                self.store(&o[0], v, F, sat)?;
            }

            // Flow control.
            op::IF => {
                let c = self.cond(inst, 0)?;
                self.line(&format!("if ({c}) {{"));
                self.indent += 1;
                self.blocks.push(Block::If);
            }
            op::ELSE => {
                if !matches!(self.blocks.last(), Some(Block::If)) {
                    return err("else outside if");
                }
                self.indent -= 1;
                self.raw_line("} else {");
                self.indent += 1;
                self.last_terminates = false;
            }
            op::ENDIF => {
                if !matches!(self.blocks.pop(), Some(Block::If)) {
                    return err("endif outside if");
                }
                self.indent -= 1;
                self.raw_line("}");
                self.last_terminates = false;
            }
            op::LOOP => {
                self.line("loop {");
                self.indent += 1;
                self.blocks.push(Block::Loop);
            }
            op::ENDLOOP => {
                if !matches!(self.blocks.pop(), Some(Block::Loop)) {
                    return err("endloop outside loop");
                }
                self.indent -= 1;
                self.raw_line("}");
                self.last_terminates = false;
            }
            op::BREAK => {
                self.line("break;");
                self.last_terminates = true;
            }
            op::BREAKC => {
                let c = self.cond(inst, 0)?;
                self.line(&format!("if ({c}) {{ break; }}"));
            }
            op::CONTINUE => {
                if self.innermost_breakable_is_switch() {
                    return err("continue inside switch");
                }
                self.line("continue;");
                self.last_terminates = true;
            }
            op::CONTINUEC => {
                if self.innermost_breakable_is_switch() {
                    return err("continue inside switch");
                }
                let c = self.cond(inst, 0)?;
                self.line(&format!("if ({c}) {{ continue; }}"));
            }
            op::RET => {
                if self.blocks.is_empty() {
                    // The final `ret`: the body function simply ends.
                    self.last_terminates = true;
                } else {
                    self.line("return;");
                    self.last_terminates = true;
                }
            }
            op::RETC => {
                let c = self.cond(inst, 0)?;
                self.line(&format!("if ({c}) {{ return; }}"));
            }
            op::DISCARD => {
                let c = self.cond(inst, 0)?;
                self.line(&format!("if ({c}) {{ discard; }}"));
            }
            op::SWITCH => {
                let s = self.scalar(&o[0], I)?;
                self.line(&format!("switch ({s}) {{"));
                self.indent += 1;
                self.blocks.push(Block::Switch {
                    open: false,
                    labels: Vec::new(),
                    has_default: false,
                });
            }
            op::CASE | op::DEFAULT => {
                let label = if inst.opcode == op::CASE {
                    let v = o.first().map(|x| x.imm[0] as i32).unwrap_or(0);
                    if v == i32::MIN {
                        "i32(-2147483647 - 1)".to_owned()
                    } else {
                        format!("{v}i")
                    }
                } else {
                    "default".to_owned()
                };
                let terminated = self.last_terminates;
                let Some(Block::Switch { open, .. }) = self.blocks.last_mut() else {
                    return err("case outside switch");
                };
                if *open {
                    if !terminated {
                        return err("switch case falls through");
                    }
                    *open = false;
                    self.indent -= 1;
                    self.raw_line("}");
                }
                let Some(Block::Switch {
                    labels,
                    has_default,
                    ..
                }) = self.blocks.last_mut()
                else {
                    unreachable!()
                };
                if label == "default" {
                    *has_default = true;
                }
                labels.push(label);
            }
            op::ENDSWITCH => {
                let Some(Block::Switch {
                    open,
                    labels,
                    has_default,
                }) = self.blocks.pop()
                else {
                    return err("endswitch outside switch");
                };
                if open {
                    self.indent -= 1;
                    self.raw_line("}");
                }
                if !labels.is_empty() {
                    // Labels with no body before endswitch.
                    self.raw_line(&format!("case {}: {{}}", labels.join(", ")));
                }
                if !has_default {
                    self.raw_line("default: {}");
                }
                self.indent -= 1;
                self.raw_line("}");
                self.last_terminates = false;
            }

            // Resources.
            op::SAMPLE
            | op::SAMPLE_L
            | op::SAMPLE_B
            | op::SAMPLE_D
            | op::SAMPLE_C
            | op::SAMPLE_C_LZ => {
                self.sample(inst)?;
            }
            op::LD => self.load(inst)?,
            op::RESINFO => self.resinfo(inst)?,

            other => return err(format!("unsupported opcode {other}")),
        }
        Ok(())
    }

    fn innermost_breakable_is_switch(&self) -> bool {
        self.blocks
            .iter()
            .rev()
            .find(|b| !matches!(b, Block::If))
            .is_some_and(|b| matches!(b, Block::Switch { .. }))
    }

    fn texture(&self, o: &Operand) -> Result<(u32, &TextureDecl)> {
        let slot = o
            .reg()
            .ok_or_else(|| TranslateError("texture slot".into()))?;
        let decl = self
            .textures
            .get(&slot)
            .ok_or_else(|| TranslateError(format!("undeclared texture t{slot}")))?;
        Ok((slot, decl))
    }

    fn coords(dim: TextureDim, c: &str) -> (String, Option<String>) {
        match dim {
            TextureDim::D1 => (format!("{c}.x"), None),
            TextureDim::D2 => (format!("{c}.xy"), None),
            TextureDim::D2Array => (format!("{c}.xy"), Some(format!("i32(round({c}.z))"))),
            TextureDim::D3 | TextureDim::Cube => (format!("{c}.xyz"), None),
            TextureDim::CubeArray => (format!("{c}.xyz"), Some(format!("i32(round({c}.w))"))),
        }
    }

    fn offset_arg(inst: &Instruction, dim: TextureDim) -> String {
        match (inst.texel_offset, dim) {
            (Some([u, v, _]), TextureDim::D2 | TextureDim::D2Array) if (u, v) != (0, 0) => {
                format!(", vec2<i32>({u}, {v})")
            }
            (Some([u, v, w]), TextureDim::D3) if (u, v, w) != (0, 0, 0) => {
                format!(", vec3<i32>({u}, {v}, {w})")
            }
            _ => String::new(),
        }
    }

    fn sample(&mut self, inst: &Instruction) -> Result<()> {
        let o = &inst.operands;
        self.ops(inst, 4)?;
        let (slot, decl) = self.texture(&o[2])?;
        let dim = decl.dim;
        let depth = decl.sample == TextureSample::Depth;
        let samp = o[3]
            .reg()
            .ok_or_else(|| TranslateError("sampler slot".into()))?;
        let p = self.p;
        let c = self.src(&o[1], Ty::F)?;
        let (coord, layer) = Self::coords(dim, &c);
        let layer = layer.map(|l| format!(", {l}")).unwrap_or_default();
        let offset = Self::offset_arg(inst, dim);
        let tex = format!("{p}t{slot}, {p}s{samp}, {coord}{layer}");
        let call = match inst.opcode {
            op::SAMPLE => format!("textureSample({tex}{offset})"),
            op::SAMPLE_L => {
                self.ops(inst, 5)?;
                format!(
                    "textureSampleLevel({tex}, {}{offset})",
                    self.scalar(&o[4], Ty::F)?
                )
            }
            op::SAMPLE_B => {
                self.ops(inst, 5)?;
                format!(
                    "textureSampleBias({tex}, {}{offset})",
                    self.scalar(&o[4], Ty::F)?
                )
            }
            op::SAMPLE_D => {
                self.ops(inst, 6)?;
                let lanes = match dim {
                    TextureDim::D1 => "x",
                    TextureDim::D2 | TextureDim::D2Array => "xy",
                    _ => "xyz",
                };
                let dx = format!("{}.{lanes}", self.src(&o[4], Ty::F)?);
                let dy = format!("{}.{lanes}", self.src(&o[5], Ty::F)?);
                format!("textureSampleGrad({tex}, {dx}, {dy}{offset})")
            }
            op::SAMPLE_C => {
                self.ops(inst, 5)?;
                format!(
                    "vec4<f32>(textureSampleCompare({tex}, {}{offset}))",
                    self.scalar(&o[4], Ty::F)?
                )
            }
            _ => {
                self.ops(inst, 5)?;
                format!(
                    "vec4<f32>(textureSampleCompareLevel({tex}, {}{offset}))",
                    self.scalar(&o[4], Ty::F)?
                )
            }
        };
        if depth && !matches!(inst.opcode, op::SAMPLE_C | op::SAMPLE_C_LZ) {
            return err(format!(
                "texture t{slot} used for both compare and plain sampling"
            ));
        }
        if matches!(dim, TextureDim::D1) && inst.opcode != op::SAMPLE {
            return err("1D texture with sample_l/b/d");
        }
        let value = format!("({call}){}", Self::swizzle(&o[2]));
        let (ty, sat) = (self.texel_type(decl.sample), inst.saturate());
        self.store(&o[0], value, ty, sat)
    }

    fn texel_type(&self, s: TextureSample) -> Ty {
        match s {
            TextureSample::Sint => Ty::I,
            TextureSample::Uint => Ty::U,
            _ => Ty::F,
        }
    }

    fn load(&mut self, inst: &Instruction) -> Result<()> {
        let o = &inst.operands;
        self.ops(inst, 3)?;
        let (slot, decl) = self.texture(&o[2])?;
        let (dim, sample) = (decl.dim, decl.sample);
        let c = self.src(&o[1], Ty::I)?;
        let p = self.p;
        let call = match dim {
            TextureDim::D1 => format!("textureLoad({p}t{slot}, {c}.x, {c}.y)"),
            TextureDim::D2 => format!("textureLoad({p}t{slot}, {c}.xy, {c}.w)"),
            TextureDim::D2Array => format!("textureLoad({p}t{slot}, {c}.xy, {c}.z, {c}.w)"),
            TextureDim::D3 => format!("textureLoad({p}t{slot}, {c}.xyz, {c}.w)"),
            _ => return err("ld from a cube texture"),
        };
        let call = if sample == TextureSample::Depth {
            format!("vec4<f32>({call})")
        } else {
            call
        };
        let value = format!("({call}){}", Self::swizzle(&o[2]));
        let ty = self.texel_type(sample);
        self.store(&o[0], value, ty, inst.saturate())
    }

    fn resinfo(&mut self, inst: &Instruction) -> Result<()> {
        let o = &inst.operands;
        self.ops(inst, 3)?;
        let (slot, decl) = self.texture(&o[2])?;
        let dim = decl.dim;
        let p = self.p;
        let mip = self.scalar(&o[1], Ty::U)?;
        let t = format!("{p}t{slot}");
        let size = match dim {
            TextureDim::D1 => format!("vec3<u32>(textureDimensions({t}, {mip}), 0u, 0u)"),
            TextureDim::D2 | TextureDim::Cube => {
                format!("vec3<u32>(textureDimensions({t}, {mip}), 0u)")
            }
            TextureDim::D2Array | TextureDim::CubeArray => {
                format!("vec3<u32>(textureDimensions({t}, {mip}), textureNumLayers({t}))")
            }
            TextureDim::D3 => format!("textureDimensions({t}, {mip})"),
        };
        let levels = format!("textureNumLevels({t})");
        let swz = Self::swizzle(&o[2]);
        match (inst.token >> 11) & 3 {
            2 => self.store(
                &o[0],
                format!("vec4<u32>({size}, {levels}){swz}"),
                Ty::U,
                false,
            ),
            1 => {
                let v =
                    format!("vec4<f32>(vec3<f32>(1.0) / vec3<f32>({size}), f32({levels})){swz}");
                self.store(&o[0], v, Ty::F, inst.saturate())
            }
            _ => {
                let v = format!("vec4<f32>(vec3<f32>({size}), f32({levels})){swz}");
                self.store(&o[0], v, Ty::F, inst.saturate())
            }
        }
    }
}

/// An exact WGSL `f32` literal for a bit pattern.
fn float_literal(bits: u32) -> String {
    let f = f32::from_bits(bits);
    if f.is_finite() && (f == 0.0 || f.abs() >= f32::MIN_POSITIVE) {
        let mut s = format!("{f:?}");
        if !s.contains(['.', 'e', 'E']) {
            s.push_str(".0");
        }
        // Keep -0.0 and very large values exact via the shortest round-trip form.
        if f == 0.0 && f.is_sign_negative() {
            return "-0.0".to_owned();
        }
        s
    } else {
        format!("bitcast<f32>({bits}u)")
    }
}

#[cfg(test)]
mod tests;

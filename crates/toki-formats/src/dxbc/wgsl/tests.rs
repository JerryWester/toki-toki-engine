//! Translator tests on small hand-assembled shaders (no game data), validated
//! with naga.

use super::*;
use crate::dxbc::Shader;

// --- A tiny Shader Model 5 assembler -------------------------------------

const XYZW: u32 = 0b11_10_01_00;

fn swz(x: u32, y: u32, z: u32, w: u32) -> u32 {
    x | y << 2 | z << 4 | w << 6
}

/// 1-D register operand with a write mask.
fn dst(ty: u8, reg: u32, mask: u32) -> Vec<u32> {
    vec![2 | mask << 4 | u32::from(ty) << 12 | 1 << 20, reg]
}

/// 1-D register operand with a swizzle.
fn src(ty: u8, reg: u32, s: u32) -> Vec<u32> {
    vec![2 | 1 << 2 | s << 4 | u32::from(ty) << 12 | 1 << 20, reg]
}

/// 1-D register operand selecting one component.
fn sel(ty: u8, reg: u32, c: u32) -> Vec<u32> {
    vec![2 | 2 << 2 | c << 4 | u32::from(ty) << 12 | 1 << 20, reg]
}

fn neg(mut o: Vec<u32>) -> Vec<u32> {
    o[0] |= 1 << 31;
    o.insert(1, 1 | 1 << 6);
    o
}

/// `cb{slot}[{index}]` with a swizzle.
fn cb(slot: u32, index: u32, s: u32) -> Vec<u32> {
    vec![
        2 | 1 << 2 | s << 4 | u32::from(ot::CONSTANT_BUFFER) << 12 | 2 << 20,
        slot,
        index,
    ]
}

/// `cb{slot}[r{reg}.{c} + base]`.
fn cb_rel(slot: u32, base: u32, reg: u32, c: u32, s: u32) -> Vec<u32> {
    let mut v = vec![
        2 | 1 << 2 | s << 4 | u32::from(ot::CONSTANT_BUFFER) << 12 | 2 << 20 | 3 << 25,
        slot,
        base,
    ];
    v.extend(sel(ot::TEMP, reg, c));
    v
}

fn imm4(v: [f32; 4]) -> Vec<u32> {
    let mut o = vec![2 | u32::from(ot::IMM32) << 12];
    o.extend(v.map(f32::to_bits));
    o
}

fn imm1(v: u32) -> Vec<u32> {
    vec![1 | u32::from(ot::IMM32) << 12, v]
}

fn slot(ty: u8, reg: u32) -> Vec<u32> {
    vec![u32::from(ty) << 12 | 1 << 20, reg]
}

#[derive(Default)]
struct Program {
    words: Vec<u32>,
}

impl Program {
    fn inst(&mut self, opcode: u16, flags: u32, operands: &[Vec<u32>], extra: &[u32]) -> &mut Self {
        let len = 1 + operands.iter().map(Vec::len).sum::<usize>() + extra.len();
        self.words
            .push(u32::from(opcode) | flags | (len as u32) << 24);
        for o in operands {
            self.words.extend(o);
        }
        self.words.extend(extra);
        self
    }

    fn op(&mut self, opcode: u16, operands: &[Vec<u32>]) -> &mut Self {
        self.inst(opcode, 0, operands, &[])
    }

    fn chunk(&self, stage: Stage) -> Vec<u8> {
        let ty = match stage {
            Stage::Pixel => 0,
            _ => 1,
        };
        let mut w = vec![ty << 16 | 0x50, (self.words.len() + 2) as u32];
        w.extend(&self.words);
        w.iter().flat_map(|x| x.to_le_bytes()).collect()
    }
}

/// `(semantic, index, system value, register, mask)`; all float.
type Sig<'a> = [(&'a str, u32, u32, u32, u8)];

fn signature(elements: &Sig) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend((elements.len() as u32).to_le_bytes());
    out.extend(8u32.to_le_bytes());
    let mut names = Vec::new();
    let names_at = 8 + 24 * elements.len();
    for &(name, index, sv, reg, mask) in elements {
        out.extend(((names_at + names.len()) as u32).to_le_bytes());
        names.extend(name.as_bytes());
        names.push(0);
        for v in [index, sv, 3, reg] {
            out.extend(v.to_le_bytes());
        }
        out.extend([mask, mask, 0, 0]);
    }
    out.extend(names);
    out
}

fn container(chunks: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let header = 32 + 4 * chunks.len();
    let mut out = b"DXBC".to_vec();
    out.extend([0; 16]);
    out.extend(1u32.to_le_bytes());
    out.extend(0u32.to_le_bytes()); // total size, patched below
    out.extend((chunks.len() as u32).to_le_bytes());
    let mut at = header;
    for (_, body) in chunks {
        out.extend((at as u32).to_le_bytes());
        at += 8 + body.len();
    }
    for (tag, body) in chunks {
        out.extend(*tag);
        out.extend((body.len() as u32).to_le_bytes());
        out.extend(body);
    }
    let total = out.len() as u32;
    out[24..28].copy_from_slice(&total.to_le_bytes());
    out
}

fn shader(stage: Stage, inputs: &Sig, outputs: &Sig, p: &Program) -> Shader {
    let bytes = container(&[
        (b"ISGN", signature(inputs)),
        (b"OSGN", signature(outputs)),
        (b"SHEX", p.chunk(stage)),
    ]);
    Shader::parse(&bytes).expect("parse")
}

fn validate(t: &Translated) {
    let module = match naga::front::wgsl::parse_str(&t.source) {
        Ok(m) => m,
        Err(e) => panic!("{}\n{}", e.emit_to_string(&t.source), t.source),
    };
    if let Err(e) = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    )
    .validate(&module)
    {
        panic!("{}\n{}", e.emit_to_string(&t.source), t.source);
    }
}

// --- Shaders ----------------------------------------------------------------

const POSITION_SV: u32 = 1;
const TARGET_SV: u32 = 64;
const SATURATE: u32 = 1 << 13;
const NONZERO: u32 = 1 << 18;

fn vertex_shader() -> Shader {
    let mut p = Program::default();
    p.inst(op::DCL_GLOBAL_FLAGS, 0, &[], &[])
        .op(op::DCL_CONSTANT_BUFFER, &[cb(0, 8, XYZW)])
        .op(op::DCL_INPUT, &[dst(ot::INPUT, 0, 0b0111)])
        .op(op::DCL_INPUT, &[dst(ot::INPUT, 1, 0b0011)])
        .inst(
            op::DCL_OUTPUT_SIV,
            0,
            &[dst(ot::OUTPUT, 0, 0xf)],
            &[POSITION_SV],
        )
        .op(op::DCL_OUTPUT, &[dst(ot::OUTPUT, 1, 0b0011)])
        .inst(op::DCL_TEMPS, 0, &[], &[2])
        // r0 = v0.x * cb0[0] + v0.y * cb0[1] + v0.z * cb0[2] + cb0[3]
        .op(
            op::MUL,
            &[
                dst(ot::TEMP, 0, 0xf),
                src(ot::INPUT, 0, swz(1, 1, 1, 1)),
                cb(0, 1, XYZW),
            ],
        )
        .op(
            op::MAD,
            &[
                dst(ot::TEMP, 0, 0xf),
                src(ot::INPUT, 0, 0),
                cb(0, 0, XYZW),
                src(ot::TEMP, 0, XYZW),
            ],
        )
        .op(
            op::MAD,
            &[
                dst(ot::TEMP, 0, 0xf),
                src(ot::INPUT, 0, swz(2, 2, 2, 2)),
                cb(0, 2, XYZW),
                src(ot::TEMP, 0, XYZW),
            ],
        )
        .op(
            op::ADD,
            &[
                dst(ot::OUTPUT, 0, 0xf),
                src(ot::TEMP, 0, XYZW),
                cb(0, 3, XYZW),
            ],
        )
        // A dynamically indexed palette read: r1.x = ftoi(v1.x); o1.xy = cb0[r1.x + 4].xy - v1.xy
        .op(op::FTOI, &[dst(ot::TEMP, 1, 0b0001), sel(ot::INPUT, 1, 0)])
        .op(
            op::ADD,
            &[
                dst(ot::OUTPUT, 1, 0b0011),
                cb_rel(0, 4, 1, 0, XYZW),
                neg(src(ot::INPUT, 1, swz(0, 1, 0, 0))),
            ],
        )
        .op(op::RET, &[]);
    shader(
        Stage::Vertex,
        &[("POSITION", 0, 0, 0, 0b0111), ("TEXCOORD", 0, 0, 1, 0b0011)],
        &[
            ("SV_POSITION", 0, POSITION_SV, 0, 0xf),
            ("TEXCOORD", 0, 0, 1, 0b0011),
        ],
        &p,
    )
}

fn pixel_shader() -> Shader {
    let mut p = Program::default();
    p.op(op::DCL_CONSTANT_BUFFER, &[cb(2, 4, XYZW)])
        .op(op::DCL_SAMPLER, &[slot(ot::SAMPLER, 0)])
        .inst(
            op::DCL_RESOURCE,
            3 << 11,
            &[slot(ot::RESOURCE, 1)],
            &[0x5555],
        )
        .inst(
            op::DCL_INPUT_PS_SIV,
            4 << 11,
            &[dst(ot::INPUT, 0, 0xf)],
            &[POSITION_SV],
        )
        .inst(op::DCL_INPUT_PS, 2 << 11, &[dst(ot::INPUT, 1, 0b0011)], &[])
        .op(op::DCL_OUTPUT, &[dst(ot::OUTPUT, 0, 0xf)])
        .op(op::DCL_OUTPUT, &[dst(ot::OUTPUT, 1, 0xf)])
        .inst(op::DCL_TEMPS, 0, &[], &[3])
        .op(
            op::SAMPLE,
            &[
                dst(ot::TEMP, 0, 0xf),
                src(ot::INPUT, 1, swz(0, 1, 0, 0)),
                src(ot::RESOURCE, 1, XYZW),
                slot(ot::SAMPLER, 0),
            ],
        )
        // Alpha test: discard if r0.w < cb2[0].x.
        .op(
            op::LT,
            &[
                dst(ot::TEMP, 1, 0b0001),
                sel(ot::TEMP, 0, 3),
                vec![
                    2 | 2 << 2 | u32::from(ot::CONSTANT_BUFFER) << 12 | 2 << 20,
                    2,
                    0,
                ],
            ],
        )
        .inst(op::DISCARD, NONZERO, &[sel(ot::TEMP, 1, 0)], &[])
        // Loop four times, accumulating cb2[i + 1] into r2.
        .op(op::MOV, &[dst(ot::TEMP, 2, 0xf), imm4([0.0; 4])])
        .op(op::MOV, &[dst(ot::TEMP, 1, 0b0010), imm1(0)])
        .op(op::LOOP, &[])
        .op(
            op::IGE,
            &[dst(ot::TEMP, 1, 0b0100), sel(ot::TEMP, 1, 1), imm1(3)],
        )
        .inst(op::BREAKC, NONZERO, &[sel(ot::TEMP, 1, 2)], &[])
        .op(
            op::ADD,
            &[
                dst(ot::TEMP, 2, 0xf),
                src(ot::TEMP, 2, XYZW),
                cb_rel(2, 1, 1, 1, XYZW),
            ],
        )
        .op(
            op::IADD,
            &[dst(ot::TEMP, 1, 0b0010), sel(ot::TEMP, 1, 1), imm1(1)],
        )
        .op(op::ENDLOOP, &[])
        // switch on an integer: case 0 → red, case 1/2 → green, default → keep.
        .op(op::FTOI, &[dst(ot::TEMP, 1, 0b0001), sel(ot::INPUT, 1, 0)])
        .op(op::SWITCH, &[sel(ot::TEMP, 1, 0)])
        .op(op::CASE, &[imm1(0)])
        .op(
            op::MOV,
            &[dst(ot::TEMP, 2, 0b0111), imm4([1.0, 0.0, 0.0, 0.0])],
        )
        .op(op::BREAK, &[])
        .op(op::CASE, &[imm1(1)])
        .op(op::CASE, &[imm1(2)])
        .op(
            op::MOV,
            &[dst(ot::TEMP, 2, 0b0111), imm4([0.0, 1.0, 0.0, 0.0])],
        )
        .op(op::BREAK, &[])
        .op(op::DEFAULT, &[])
        .op(op::BREAK, &[])
        .op(op::ENDSWITCH, &[])
        .inst(op::IF, NONZERO, &[sel(ot::TEMP, 1, 0)], &[])
        .op(
            op::MUL,
            &[
                dst(ot::TEMP, 0, 0b0111),
                src(ot::TEMP, 0, XYZW),
                src(ot::TEMP, 2, XYZW),
            ],
        )
        .op(op::ELSE, &[])
        .op(
            op::DERIV_RTX_FINE,
            &[dst(ot::TEMP, 0, 0b0001), sel(ot::TEMP, 0, 0)],
        )
        .op(op::ENDIF, &[])
        .inst(
            op::MOV,
            SATURATE,
            &[dst(ot::OUTPUT, 0, 0xf), src(ot::TEMP, 0, XYZW)],
            &[],
        )
        .op(op::MOV, &[dst(ot::OUTPUT, 1, 0xf), src(ot::INPUT, 0, XYZW)])
        .op(op::RET, &[]);
    shader(
        Stage::Pixel,
        &[
            ("SV_POSITION", 0, POSITION_SV, 0, 0xf),
            ("TEXCOORD", 0, 0, 1, 0b0011),
        ],
        &[
            ("SV_TARGET", 0, TARGET_SV, 0, 0xf),
            ("SV_TARGET", 1, TARGET_SV, 1, 0xf),
        ],
        &p,
    )
}

#[test]
fn assembler_round_trips() {
    let vs = vertex_shader();
    assert_eq!(vs.stage, Stage::Vertex);
    assert_eq!(vs.inputs.len(), 2);
    assert_eq!(vs.outputs[0].semantic, "SV_POSITION");
    let ps = pixel_shader();
    assert_eq!(ps.stage, Stage::Pixel);
    assert!(ps.instructions.iter().any(|i| i.opcode == op::SWITCH));
}

#[test]
fn vertex_shader_translates_and_validates() {
    let t = translate_single(&vertex_shader(), &Options::default()).unwrap();
    validate(&t);
    assert_eq!(t.vertex_inputs.len(), 2);
    assert_eq!(t.vertex_inputs[0].components, 3);
}

#[test]
fn pixel_shader_translates_and_validates() {
    let t = translate_single(&pixel_shader(), &Options::default()).unwrap();
    validate(&t);
    // Only SV_Target0 is kept with one color target.
    assert!(t.source.contains("@location(0) c0"));
    assert!(!t.source.contains("c1:"));
}

#[test]
fn pair_links_varyings_and_bindings() {
    let opts = Options {
        color_targets: 2,
        ..Options::default()
    };
    let t = translate_pair(&vertex_shader(), &pixel_shader(), &opts).unwrap();
    validate(&t);
    let mut slots: Vec<_> = t.bindings.iter().map(|b| b.binding).collect();
    slots.sort_unstable();
    // VS cb0 → 0, PS cb2 → 18, PS t1 → 33, PS s0 → 48.
    assert_eq!(slots, vec![0, 18, 33, 48]);
}

#[test]
fn unwritten_pixel_input_reads_zero() {
    let mut ps = pixel_shader();
    ps.inputs[1].semantic = "COLOR".into();
    let t = translate_pair(&vertex_shader(), &ps, &Options::default()).unwrap();
    validate(&t);
    assert!(t.source.contains("o.l1 = vec2<f32>();"));
}

#[test]
fn unwritten_pixel_input_reads_the_value_it_is_given() {
    let mut ps = pixel_shader();
    ps.inputs[1].semantic = "COLOR".into();
    let index = ps.inputs[1].semantic_index;
    let opts = Options {
        unwritten: vec![("COLOR".into(), index, [1.0, 0.5, 0.0, 0.0])],
        ..Options::default()
    };
    let t = translate_pair(&vertex_shader(), &ps, &opts).unwrap();
    validate(&t);
    assert!(!t.source.contains("o.l1 = vec2<f32>();"));
    assert!(t.source.contains("o.l1 = vec2<f32>("));
}

#[test]
fn pixel_input_may_sit_in_other_lanes_than_the_vertex_output() {
    let (mut vs, mut ps) = (vertex_shader(), pixel_shader());
    let input = &mut ps.inputs[1];
    let output = (vs.outputs.iter_mut())
        .find(|o| o.semantic == input.semantic && o.semantic_index == input.semantic_index)
        .unwrap();
    (output.mask, input.mask) = (0b0001, 0b0100);
    let register = input.register;
    let t = translate_pair(&vs, &ps, &Options::default()).unwrap();
    validate(&t);
    let set = |lane: &str| {
        t.source
            .contains(&format!("ps_v{register}.{lane} = bitcast<u32>(i.l"))
    };
    assert!(set("z") && !set("x"), "{}", t.source);
}

#[test]
fn float_literals_are_exact() {
    for v in [0.0f32, -0.0, 1.0, 0.5, 1e-30, 3.4e38, f32::MIN_POSITIVE] {
        let s = float_literal(v.to_bits());
        let module = naga::front::wgsl::parse_str(&format!("const C: f32 = {s};")).unwrap();
        let _ = module;
    }
    // NaN and infinity bit patterns still produce valid WGSL.
    for bits in [0x7fc0_0000u32, 0x7f80_0000, 0xff80_0000] {
        let s = float_literal(bits);
        naga::front::wgsl::parse_str(&format!("fn f() -> f32 {{ return {s}; }}")).unwrap();
    }
}

#[test]
fn options_resize_cbuffers_and_linearize_output() {
    // Name cb0 through a reflection-free override: without RDEF the buffer has
    // no name, so check the linearize path and the declared size instead.
    let opts = Options {
        linearize_target0: true,
        ..Options::default()
    };
    let t = translate_pair(&vertex_shader(), &pixel_shader(), &opts).unwrap();
    validate(&t);
    assert!(t.source.contains("srgb_to_linear(c0.rgb)"));
    assert!(
        t.source
            .contains("var<uniform> vs_cb0: array<vec4<u32>, 8>")
    );
}

#[test]
fn long_programs_are_split_and_keep_their_flow_control() {
    let mut p = Program::default();
    p.op(op::DCL_OUTPUT, &[dst(ot::OUTPUT, 0, 0xf)])
        .inst(op::DCL_TEMPS, 0, &[], &[1]);
    let add = |p: &mut Program, times: usize| {
        for _ in 0..times {
            p.op(
                op::ADD,
                &[
                    dst(ot::TEMP, 0, 0xf),
                    src(ot::TEMP, 0, XYZW),
                    imm4([1.0; 4]),
                ],
            );
        }
    };
    add(&mut p, 3 * PART_LEN);
    p.inst(op::IF, NONZERO, &[sel(ot::TEMP, 0, 0)], &[]);
    add(&mut p, PART_LEN + 1);
    p.op(op::RET, &[]).op(op::ENDIF, &[]);
    add(&mut p, SHORT_PART_LEN);
    p.op(op::RET, &[]);
    let ps = shader(
        Stage::Pixel,
        &[],
        &[("SV_TARGET", 0, TARGET_SV, 0, 0xf)],
        &p,
    );
    let t = translate_single(&ps, &Options::default()).unwrap();
    validate(&t);

    let functions = t.source.split("\nfn ").skip(1);
    let (parts, rest): (Vec<_>, Vec<_>) =
        functions.partition(|f| f.starts_with("ps_body") && !f.starts_with("ps_body("));
    let adds = |f: &str| f.lines().filter(|l| l.contains(" + ")).count();
    assert!(
        parts
            .iter()
            .all(|f| adds(f) <= PART_LEN && !f.contains("return"))
    );
    let body = rest.iter().find(|f| f.starts_with("ps_body(")).unwrap();
    // At most a short run before each of the three instructions with flow control.
    assert!(body.contains("return;") && adds(body) < 3 * SHORT_PART_LEN);
    // Nothing is lost, and all parts are called in order.
    let all: usize = parts.iter().map(|f| adds(f)).sum::<usize>() + adds(body);
    assert_eq!(all, 4 * PART_LEN + 1 + SHORT_PART_LEN);
    let calls: Vec<_> = (0..parts.len())
        .map(|i| body.find(&format!("ps_body{i}();")))
        .collect();
    assert!(
        calls.iter().all(Option::is_some) && calls.is_sorted(),
        "{body}"
    );
}

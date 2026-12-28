//! Direct3D 11 shader bytecode (`DXBC`), as stored in XV2's shader archives
//! (`adam_shader/shader_*_{vs,ps}.emz`, one `.xvu` / `.xpu` per shader).
//!
//! This module reads the parts a translator needs: the resource and constant
//! buffer reflection (`RDEF`), the input and output signatures (`ISGN`, `OSGN`)
//! and the shader model 4/5 token stream (`SHEX` / `SHDR`), decoded into
//! [`Instruction`]s. It is a reader only; [`wgsl`] turns a decoded shader into
//! WGSL at load time, so no game shader ever has to ship with the engine.
//!
//! The token encoding follows Microsoft's public `d3d11TokenizedProgramFormat.hpp`.

pub mod wgsl;

use crate::bin_util::*;
use crate::{FormatError, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Pixel,
    Vertex,
    Geometry,
    Hull,
    Domain,
    Compute,
}

/// One element of an input or output signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigElement {
    pub semantic: String,
    pub semantic_index: u32,
    /// `D3D_NAME`: 0 for plain semantics, 1 `SV_Position`, 64 `SV_Target`, ...
    pub system_value: u32,
    /// `D3D_REGISTER_COMPONENT_TYPE`: 1 uint, 2 sint, 3 float.
    pub component_type: u32,
    pub register: u32,
    pub mask: u8,
    pub rw_mask: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CbVariable {
    pub name: String,
    pub offset: u32,
    pub size: u32,
    /// The shader reads this variable.
    pub used: bool,
    pub default: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConstantBuffer {
    pub name: String,
    pub size: u32,
    pub variables: Vec<CbVariable>,
}

impl ConstantBuffer {
    pub fn variable(&self, name: &str) -> Option<&CbVariable> {
        self.variables.iter().find(|v| v.name == name)
    }
}

/// `D3D_SHADER_INPUT_TYPE` subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingKind {
    ConstantBuffer,
    Texture,
    Sampler,
    Other(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub name: String,
    pub kind: BindingKind,
    pub slot: u32,
    pub count: u32,
}

/// Operand types (`D3D10_SB_OPERAND_TYPE`).
pub mod operand_type {
    pub const TEMP: u8 = 0;
    pub const INPUT: u8 = 1;
    pub const OUTPUT: u8 = 2;
    pub const INDEXABLE_TEMP: u8 = 3;
    pub const IMM32: u8 = 4;
    pub const IMM64: u8 = 5;
    pub const SAMPLER: u8 = 6;
    pub const RESOURCE: u8 = 7;
    pub const CONSTANT_BUFFER: u8 = 8;
    pub const IMMEDIATE_CONSTANT_BUFFER: u8 = 9;
    pub const LABEL: u8 = 10;
    pub const INPUT_PRIMITIVEID: u8 = 11;
    pub const OUTPUT_DEPTH: u8 = 12;
    pub const NULL: u8 = 13;
}

/// How an operand picks its components.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Components {
    /// No components (samplers, labels, null).
    None,
    /// A scalar.
    One,
    /// A write mask (destinations), bit `i` = component `i`.
    Mask(u8),
    /// A swizzle (sources): component `i` reads `swizzle[i]`.
    Swizzle([u8; 4]),
    /// One component, replicated.
    Select(u8),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Index {
    Imm(u32),
    /// `base + operand` (the operand is a scalar register component).
    Relative(u32, Box<Operand>),
}

/// Operand modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Modifier {
    #[default]
    None,
    Neg,
    Abs,
    AbsNeg,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Operand {
    pub ty: u8,
    pub components: Components,
    pub indices: Vec<Index>,
    pub modifier: Modifier,
    /// Immediate values for [`operand_type::IMM32`] (1 or 4 used).
    pub imm: [u32; 4],
}

impl Operand {
    /// The first index as an immediate (register number), if it is one.
    pub fn reg(&self) -> Option<u32> {
        match self.indices.first() {
            Some(Index::Imm(i)) => Some(*i),
            _ => None,
        }
    }
}

/// A decoded instruction or declaration.
#[derive(Debug, Clone, PartialEq)]
pub struct Instruction {
    pub opcode: u16,
    /// The raw opcode token (control bits: saturate, test, resinfo type, ...).
    pub token: u32,
    pub operands: Vec<Operand>,
    /// Extra literal dwords of declarations (temp counts, system value names,
    /// resource return types, indexable temp sizes).
    pub extra: Vec<u32>,
    /// `aoffimmi` texel offsets from a sample-controls extended opcode.
    pub texel_offset: Option<[i8; 3]>,
}

impl Instruction {
    pub fn saturate(&self) -> bool {
        self.token & (1 << 13) != 0
    }

    /// The "test non-zero" bit of conditional instructions (`if_nz`, `breakc_nz`, ...).
    pub fn test_nonzero(&self) -> bool {
        self.token & (1 << 18) != 0
    }

    /// Bits 11..=23 of the opcode token: declaration and opcode-specific controls.
    pub fn controls(&self) -> u32 {
        (self.token >> 11) & 0x1fff
    }
}

/// Opcode numbers (`D3D10_SB_OPCODE_TYPE` / `D3D11_SB_OPCODE_TYPE`).
pub mod op {
    pub const ADD: u16 = 0;
    pub const AND: u16 = 1;
    pub const BREAK: u16 = 2;
    pub const BREAKC: u16 = 3;
    pub const CALL: u16 = 4;
    pub const CALLC: u16 = 5;
    pub const CASE: u16 = 6;
    pub const CONTINUE: u16 = 7;
    pub const CONTINUEC: u16 = 8;
    pub const CUT: u16 = 9;
    pub const DEFAULT: u16 = 10;
    pub const DERIV_RTX: u16 = 11;
    pub const DERIV_RTY: u16 = 12;
    pub const DISCARD: u16 = 13;
    pub const DIV: u16 = 14;
    pub const DP2: u16 = 15;
    pub const DP3: u16 = 16;
    pub const DP4: u16 = 17;
    pub const ELSE: u16 = 18;
    pub const EMIT: u16 = 19;
    pub const EMITTHENCUT: u16 = 20;
    pub const ENDIF: u16 = 21;
    pub const ENDLOOP: u16 = 22;
    pub const ENDSWITCH: u16 = 23;
    pub const EQ: u16 = 24;
    pub const EXP: u16 = 25;
    pub const FRC: u16 = 26;
    pub const FTOI: u16 = 27;
    pub const FTOU: u16 = 28;
    pub const GE: u16 = 29;
    pub const IADD: u16 = 30;
    pub const IF: u16 = 31;
    pub const IEQ: u16 = 32;
    pub const IGE: u16 = 33;
    pub const ILT: u16 = 34;
    pub const IMAD: u16 = 35;
    pub const IMAX: u16 = 36;
    pub const IMIN: u16 = 37;
    pub const IMUL: u16 = 38;
    pub const INE: u16 = 39;
    pub const INEG: u16 = 40;
    pub const ISHL: u16 = 41;
    pub const ISHR: u16 = 42;
    pub const ITOF: u16 = 43;
    pub const LABEL: u16 = 44;
    pub const LD: u16 = 45;
    pub const LD_MS: u16 = 46;
    pub const LOG: u16 = 47;
    pub const LOOP: u16 = 48;
    pub const LT: u16 = 49;
    pub const MAD: u16 = 50;
    pub const MIN: u16 = 51;
    pub const MAX: u16 = 52;
    pub const CUSTOMDATA: u16 = 53;
    pub const MOV: u16 = 54;
    pub const MOVC: u16 = 55;
    pub const MUL: u16 = 56;
    pub const NE: u16 = 57;
    pub const NOP: u16 = 58;
    pub const NOT: u16 = 59;
    pub const OR: u16 = 60;
    pub const RESINFO: u16 = 61;
    pub const RET: u16 = 62;
    pub const RETC: u16 = 63;
    pub const ROUND_NE: u16 = 64;
    pub const ROUND_NI: u16 = 65;
    pub const ROUND_PI: u16 = 66;
    pub const ROUND_Z: u16 = 67;
    pub const RSQ: u16 = 68;
    pub const SAMPLE: u16 = 69;
    pub const SAMPLE_C: u16 = 70;
    pub const SAMPLE_C_LZ: u16 = 71;
    pub const SAMPLE_L: u16 = 72;
    pub const SAMPLE_D: u16 = 73;
    pub const SAMPLE_B: u16 = 74;
    pub const SQRT: u16 = 75;
    pub const SWITCH: u16 = 76;
    pub const SINCOS: u16 = 77;
    pub const UDIV: u16 = 78;
    pub const ULT: u16 = 79;
    pub const UGE: u16 = 80;
    pub const UMUL: u16 = 81;
    pub const UMAD: u16 = 82;
    pub const UMAX: u16 = 83;
    pub const UMIN: u16 = 84;
    pub const USHR: u16 = 85;
    pub const UTOF: u16 = 86;
    pub const XOR: u16 = 87;
    pub const DCL_RESOURCE: u16 = 88;
    pub const DCL_CONSTANT_BUFFER: u16 = 89;
    pub const DCL_SAMPLER: u16 = 90;
    pub const DCL_INDEX_RANGE: u16 = 91;
    pub const DCL_INPUT: u16 = 95;
    pub const DCL_INPUT_SGV: u16 = 96;
    pub const DCL_INPUT_SIV: u16 = 97;
    pub const DCL_INPUT_PS: u16 = 98;
    pub const DCL_INPUT_PS_SGV: u16 = 99;
    pub const DCL_INPUT_PS_SIV: u16 = 100;
    pub const DCL_OUTPUT: u16 = 101;
    pub const DCL_OUTPUT_SGV: u16 = 102;
    pub const DCL_OUTPUT_SIV: u16 = 103;
    pub const DCL_TEMPS: u16 = 104;
    pub const DCL_INDEXABLE_TEMP: u16 = 105;
    pub const DCL_GLOBAL_FLAGS: u16 = 106;
    pub const LOD: u16 = 107;
    pub const GATHER4: u16 = 108;
    pub const DERIV_RTX_COARSE: u16 = 121;
    pub const DERIV_RTX_FINE: u16 = 122;
    pub const DERIV_RTY_COARSE: u16 = 123;
    pub const DERIV_RTY_FINE: u16 = 124;
    pub const RCP: u16 = 128;
    pub const F32TOF16: u16 = 129;
    pub const F16TOF32: u16 = 130;
    pub const COUNTBITS: u16 = 133;
    pub const FIRSTBIT_HI: u16 = 134;
    pub const FIRSTBIT_LO: u16 = 135;
    pub const FIRSTBIT_SHI: u16 = 136;
    pub const UBFE: u16 = 137;
    pub const IBFE: u16 = 138;
    pub const BFI: u16 = 139;
    pub const BFREV: u16 = 140;
    pub const SWAPC: u16 = 141;
}

/// A parsed shader.
#[derive(Debug, Clone)]
pub struct Shader {
    pub stage: Stage,
    pub major: u8,
    pub minor: u8,
    pub inputs: Vec<SigElement>,
    pub outputs: Vec<SigElement>,
    pub bindings: Vec<Binding>,
    /// Constant buffers in `RDEF` order; [`Shader::cbuffer_slot`] gives their slots.
    pub cbuffers: Vec<ConstantBuffer>,
    pub instructions: Vec<Instruction>,
}

impl Shader {
    pub fn parse(d: &[u8]) -> Result<Self> {
        expect_magic(d, b"DXBC")?;
        let count = u32_at(d, 28)? as usize;
        let mut rdef = None;
        let mut isgn = None;
        let mut osgn = None;
        let mut shex = None;
        for i in 0..count {
            let off = u32_at(d, 32 + i * 4)? as usize;
            let size = u32_at(d, off + 4)? as usize;
            let body = slice_at(d, off + 8, size)?;
            match slice_at(d, off, 4)? {
                b"RDEF" => rdef = Some(body),
                b"ISGN" => isgn = Some(body),
                b"OSGN" => osgn = Some(body),
                b"SHEX" | b"SHDR" => shex = Some(body),
                _ => {}
            }
        }
        let shex = shex.ok_or(FormatError::Unsupported("DXBC: no SHEX/SHDR chunk"))?;
        let version = u32_at(shex, 0)?;
        let stage = match version >> 16 {
            0 => Stage::Pixel,
            1 => Stage::Vertex,
            2 => Stage::Geometry,
            3 => Stage::Hull,
            4 => Stage::Domain,
            5 => Stage::Compute,
            _ => return Err(FormatError::Unsupported("DXBC: unknown program type")),
        };
        let (bindings, cbuffers) = match rdef {
            Some(r) => parse_rdef(r)?,
            None => (Vec::new(), Vec::new()),
        };
        Ok(Self {
            stage,
            major: ((version >> 4) & 0xf) as u8,
            minor: (version & 0xf) as u8,
            inputs: isgn.map(parse_signature).transpose()?.unwrap_or_default(),
            outputs: osgn.map(parse_signature).transpose()?.unwrap_or_default(),
            bindings,
            cbuffers,
            instructions: parse_program(shex)?,
        })
    }

    /// The constant buffer bound at register `b{slot}`, from the reflection data.
    pub fn cbuffer_at_slot(&self, slot: u32) -> Option<&ConstantBuffer> {
        let name = &self
            .bindings
            .iter()
            .find(|b| b.kind == BindingKind::ConstantBuffer && b.slot == slot)?
            .name;
        self.cbuffers.iter().find(|c| &c.name == name)
    }

    /// The register slot of a reflected constant buffer.
    pub fn cbuffer_slot(&self, name: &str) -> Option<u32> {
        self.bindings
            .iter()
            .find(|b| b.kind == BindingKind::ConstantBuffer && b.name == name)
            .map(|b| b.slot)
    }

    /// The reflected name of the texture or sampler at a slot.
    pub fn binding_name(&self, kind: BindingKind, slot: u32) -> Option<&str> {
        self.bindings
            .iter()
            .find(|b| b.kind == kind && slot >= b.slot && slot < b.slot + b.count.max(1))
            .map(|b| b.name.as_str())
    }
}

fn parse_signature(s: &[u8]) -> Result<Vec<SigElement>> {
    let count = u32_at(s, 0)? as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let e = 8 + i * 24;
        out.push(SigElement {
            semantic: cstr_at(s, u32_at(s, e)? as usize)?,
            semantic_index: u32_at(s, e + 4)?,
            system_value: u32_at(s, e + 8)?,
            component_type: u32_at(s, e + 12)?,
            register: u32_at(s, e + 16)?,
            mask: u8_at(s, e + 20)?,
            rw_mask: u8_at(s, e + 21)?,
        });
    }
    Ok(out)
}

fn parse_rdef(r: &[u8]) -> Result<(Vec<Binding>, Vec<ConstantBuffer>)> {
    let cb_count = u32_at(r, 0)? as usize;
    let cb_off = u32_at(r, 4)? as usize;
    let bind_count = u32_at(r, 8)? as usize;
    let bind_off = u32_at(r, 12)? as usize;
    let version = u32_at(r, 16)?;
    // RD11 (shader model 5) uses 40-byte variable records, older RDEF 24.
    let var_stride = if version >> 8 & 0xff >= 5 { 40 } else { 24 };

    let mut bindings = Vec::with_capacity(bind_count);
    for i in 0..bind_count {
        let b = bind_off + i * 32;
        let ty = u32_at(r, b + 4)?;
        bindings.push(Binding {
            name: cstr_at(r, u32_at(r, b)? as usize)?,
            kind: match ty {
                0 => BindingKind::ConstantBuffer,
                2 => BindingKind::Texture,
                3 => BindingKind::Sampler,
                t => BindingKind::Other(t),
            },
            slot: u32_at(r, b + 20)?,
            count: u32_at(r, b + 24)?,
        });
    }

    let mut cbuffers = Vec::with_capacity(cb_count);
    for i in 0..cb_count {
        let c = cb_off + i * 24;
        let var_count = u32_at(r, c + 4)? as usize;
        let var_off = u32_at(r, c + 8)? as usize;
        let mut variables = Vec::with_capacity(var_count);
        for j in 0..var_count {
            let v = var_off + j * var_stride;
            let size = u32_at(r, v + 8)?;
            let default_off = u32_at(r, v + 20)? as usize;
            variables.push(CbVariable {
                name: cstr_at(r, u32_at(r, v)? as usize)?,
                offset: u32_at(r, v + 4)?,
                size,
                used: u32_at(r, v + 12)? & 2 != 0,
                default: (default_off != 0)
                    .then(|| slice_at(r, default_off, size as usize).map(<[u8]>::to_vec))
                    .transpose()?,
            });
        }
        cbuffers.push(ConstantBuffer {
            name: cstr_at(r, u32_at(r, c)? as usize)?,
            size: u32_at(r, c + 12)?,
            variables,
        });
    }
    Ok((bindings, cbuffers))
}

fn parse_program(shex: &[u8]) -> Result<Vec<Instruction>> {
    let len = u32_at(shex, 4)? as usize;
    let words: Vec<u32> = (0..len)
        .map(|i| u32_at(shex, i * 4))
        .collect::<Result<_>>()?;
    let mut out = Vec::new();
    let mut i = 2;
    while i < words.len() {
        let token = words[i];
        let opcode = (token & 0x7ff) as u16;
        let length = if opcode == op::CUSTOMDATA {
            *words
                .get(i + 1)
                .ok_or(FormatError::Unsupported("DXBC: truncated customdata"))? as usize
        } else {
            ((token >> 24) & 0x7f) as usize
        };
        if length == 0 || i + length > words.len() {
            return Err(FormatError::Unsupported("DXBC: bad instruction length"));
        }
        let body = &words[i..i + length];
        i += length;
        if opcode == op::CUSTOMDATA {
            out.push(Instruction {
                opcode,
                token,
                operands: Vec::new(),
                extra: body[2..].to_vec(),
                texel_offset: None,
            });
            continue;
        }
        out.push(decode_instruction(opcode, token, body)?);
    }
    Ok(out)
}

fn decode_instruction(opcode: u16, token: u32, body: &[u32]) -> Result<Instruction> {
    let mut p = 1;
    let mut texel_offset = None;
    if token >> 31 != 0 {
        loop {
            let ext = *body
                .get(p)
                .ok_or(FormatError::Unsupported("DXBC: truncated opcode"))?;
            p += 1;
            if ext & 0x3f == 1 {
                // Sample controls: 4-bit signed offsets at bits 9, 13, 17.
                let get = |shift: u32| (((ext >> shift) & 0xf) as i8) << 4 >> 4;
                texel_offset = Some([get(9), get(13), get(17)]);
            }
            if ext >> 31 == 0 {
                break;
            }
        }
    }

    let mut inst = Instruction {
        opcode,
        token,
        operands: Vec::new(),
        extra: Vec::new(),
        texel_offset,
    };
    let rest = |p: usize| body.get(p..).unwrap_or(&[]).to_vec();
    match opcode {
        op::DCL_TEMPS | op::DCL_GLOBAL_FLAGS => inst.extra = rest(p),
        op::DCL_INDEXABLE_TEMP => inst.extra = rest(p),
        op::DCL_INDEX_RANGE => {
            inst.operands.push(read_operand(body, &mut p)?);
            inst.extra = rest(p);
        }
        op::DCL_RESOURCE
        | op::DCL_INPUT_SGV
        | op::DCL_INPUT_SIV
        | op::DCL_INPUT_PS_SGV
        | op::DCL_INPUT_PS_SIV
        | op::DCL_OUTPUT_SGV
        | op::DCL_OUTPUT_SIV => {
            inst.operands.push(read_operand(body, &mut p)?);
            inst.extra = rest(p);
        }
        _ => {
            while p < body.len() {
                inst.operands.push(read_operand(body, &mut p)?);
            }
        }
    }
    Ok(inst)
}

fn read_operand(w: &[u32], p: &mut usize) -> Result<Operand> {
    let next = |p: &mut usize| -> Result<u32> {
        let v = *w
            .get(*p)
            .ok_or(FormatError::Unsupported("DXBC: truncated operand"))?;
        *p += 1;
        Ok(v)
    };
    let t = next(p)?;
    let ty = ((t >> 12) & 0xff) as u8;
    let components = match t & 3 {
        0 => Components::None,
        1 => Components::One,
        2 => match (t >> 2) & 3 {
            0 => Components::Mask(((t >> 4) & 0xf) as u8),
            1 => Components::Swizzle([
                ((t >> 4) & 3) as u8,
                ((t >> 6) & 3) as u8,
                ((t >> 8) & 3) as u8,
                ((t >> 10) & 3) as u8,
            ]),
            _ => Components::Select(((t >> 4) & 3) as u8),
        },
        _ => return Err(FormatError::Unsupported("DXBC: N-component operand")),
    };
    let mut modifier = Modifier::None;
    if t >> 31 != 0 {
        let ext = next(p)?;
        if ext & 0x3f == 1 {
            modifier = match (ext >> 6) & 0xff {
                1 => Modifier::Neg,
                2 => Modifier::Abs,
                3 => Modifier::AbsNeg,
                _ => Modifier::None,
            };
        }
    }
    let mut imm = [0u32; 4];
    if ty == operand_type::IMM32 {
        let n = if components == Components::One { 1 } else { 4 };
        for v in imm.iter_mut().take(n) {
            *v = next(p)?;
        }
    } else if ty == operand_type::IMM64 {
        return Err(FormatError::Unsupported("DXBC: 64-bit immediates"));
    }
    let dims = ((t >> 20) & 3) as usize;
    let mut indices = Vec::with_capacity(dims);
    for k in 0..dims {
        let rep = (t >> (22 + 3 * k)) & 7;
        indices.push(match rep {
            0 => Index::Imm(next(p)?),
            2 => Index::Relative(0, Box::new(read_operand(w, p)?)),
            3 => {
                let base = next(p)?;
                Index::Relative(base, Box::new(read_operand(w, p)?))
            }
            _ => return Err(FormatError::Unsupported("DXBC: 64-bit operand index")),
        });
    }
    Ok(Operand {
        ty,
        components,
        indices,
        modifier,
        imm,
    })
}

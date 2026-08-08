//! Decoded-instruction representation for the block cache.
//!
//! Every RV32IMAC(+Zicsr+Zkn) encoding — 16- and 32-bit alike — is decoded once
//! into a flat 8-byte [`Op`] with the fields already extracted, and the CPU then
//! re-executes from that instead of re-deriving `rd`/`rs1`/`rs2`/immediates out
//! of the raw word on every pass. RVC instructions are expanded here, so the
//! executor has a single uniform op set and no separate 16-bit path.
//!
//! Decoding never traps: an unrecognised encoding becomes [`K_ILLEGAL`] with the
//! trap value it must report, so a block can be built without executing it.

/// A decoded instruction. 8 bytes so a block of them streams through L1d.
#[derive(Clone, Copy)]
pub struct Op {
    pub kind: u8,
    /// bits 0..5 = `rd` (32 = the x0-discard slot, see [`rdx`]); bit 7 set when
    /// the instruction is 4 bytes wide.
    pub rd: u8,
    pub rs1: u8,
    /// second source register, or `funct3` for [`K_CSR`].
    pub rs2: u8,
    pub imm: i32,
}

impl Op {
    /// Instruction width in bytes (2 or 4), from bit 7 of `rd`.
    #[inline]
    pub fn width(self) -> u32 {
        2 + ((self.rd >> 6) & 2) as u32
    }
}

/// Rewrite a *destination* of `x0` to the register file's discard slot 32, so
/// the executor never has to re-zero `x0` after a write. Source registers are
/// never remapped — `x[0]` stays 0 for them.
#[inline]
fn rdx(r: u32) -> u8 {
    if r == 0 {
        32
    } else {
        r as u8
    }
}

// Kind numbering is load-bearing in two places, so keep the groups contiguous:
//   * `K_MEM_FIRST..=K_MEM_LAST` are the ops that can reach the bus (the CPU
//     publishes `cur_pc` for them);
//   * `>= K_TERM_FIRST` ends a block — anything that redirects control flow or
//     can change the interrupt/translation state. Branches deliberately do NOT
//     end a block: the fall-through path stays in the block and a taken branch
//     is caught by the executor's `pc` check.
pub const K_ADD: u8 = 0;
pub const K_SUB: u8 = 1;
pub const K_SLL: u8 = 2;
pub const K_SLT: u8 = 3;
pub const K_SLTU: u8 = 4;
pub const K_XOR: u8 = 5;
pub const K_SRL: u8 = 6;
pub const K_SRA: u8 = 7;
pub const K_OR: u8 = 8;
pub const K_AND: u8 = 9;
pub const K_ADDI: u8 = 10;
pub const K_SLTI: u8 = 11;
pub const K_SLTIU: u8 = 12;
pub const K_XORI: u8 = 13;
pub const K_ORI: u8 = 14;
pub const K_ANDI: u8 = 15;
pub const K_SLLI: u8 = 16;
pub const K_SRLI: u8 = 17;
pub const K_SRAI: u8 = 18;
pub const K_LUI: u8 = 19;
pub const K_AUIPC: u8 = 20;
pub const K_BEQ: u8 = 21;
pub const K_BNE: u8 = 22;
pub const K_BLT: u8 = 23;
pub const K_BGE: u8 = 24;
pub const K_BLTU: u8 = 25;
pub const K_BGEU: u8 = 26;
pub const K_MUL: u8 = 27;
pub const K_MULH: u8 = 28;
pub const K_MULHSU: u8 = 29;
pub const K_MULHU: u8 = 30;
pub const K_DIV: u8 = 31;
pub const K_DIVU: u8 = 32;
pub const K_REM: u8 = 33;
pub const K_REMU: u8 = 34;
pub const K_AES_ESI: u8 = 35;
pub const K_AES_ESMI: u8 = 36;
pub const K_AES_DSI: u8 = 37;
pub const K_AES_DSMI: u8 = 38;

pub const K_LB: u8 = 39;
pub const K_LH: u8 = 40;
pub const K_LW: u8 = 41;
pub const K_LBU: u8 = 42;
pub const K_LHU: u8 = 43;
pub const K_SB: u8 = 44;
pub const K_SH: u8 = 45;
pub const K_SW: u8 = 46;
pub const K_LR: u8 = 47;
pub const K_SC: u8 = 48;
pub const K_AMOSWAP: u8 = 49;
pub const K_AMOADD: u8 = 50;
pub const K_AMOXOR: u8 = 51;
pub const K_AMOAND: u8 = 52;
pub const K_AMOOR: u8 = 53;
pub const K_AMOMIN: u8 = 54;
pub const K_AMOMAX: u8 = 55;
pub const K_AMOMINU: u8 = 56;
pub const K_AMOMAXU: u8 = 57;

pub const K_JAL: u8 = 58;
pub const K_JALR: u8 = 59;
pub const K_ECALL: u8 = 60;
pub const K_EBREAK: u8 = 61;
pub const K_MRET: u8 = 62;
pub const K_SRET: u8 = 63;
pub const K_WFI: u8 = 64;
pub const K_SFENCE: u8 = 65;
pub const K_CSR: u8 = 66;
pub const K_FENCE: u8 = 67;
pub const K_FENCEI: u8 = 68;
pub const K_ILLEGAL: u8 = 69;

pub const K_MEM_FIRST: u8 = K_LB;
pub const K_MEM_LAST: u8 = K_AMOMAXU;
pub const K_TERM_FIRST: u8 = K_JAL;

const W4: u8 = 0x80; // "instruction is 4 bytes" flag, stored in bit 7 of `rd`

#[inline]
fn sext(v: u32, bits: u32) -> i32 {
    let shift = 32 - bits;
    ((v << shift) as i32) >> shift
}

#[inline]
fn ill32(instr: u32) -> Op {
    Op { kind: K_ILLEGAL, rd: W4, rs1: 0, rs2: 0, imm: instr as i32 }
}

#[inline]
fn ill16(cu: u32) -> Op {
    Op { kind: K_ILLEGAL, rd: 0, rs1: 0, rs2: 0, imm: cu as i32 }
}

/// Decode a 32-bit instruction word.
pub fn decode32(instr: u32) -> Op {
    let opcode = instr & 0x7f;
    let rd = rdx((instr >> 7) & 31) | W4;
    let f3 = (instr >> 12) & 7;
    let rs1 = ((instr >> 15) & 31) as u8;
    let rs2 = ((instr >> 20) & 31) as u8;
    let f7 = instr >> 25;
    let op = |kind: u8, imm: i32| Op { kind, rd, rs1, rs2, imm };
    match opcode {
        0x37 => op(K_LUI, (instr & 0xffff_f000) as i32),
        0x17 => op(K_AUIPC, (instr & 0xffff_f000) as i32),
        0x6f => op(
            K_JAL,
            sext(
                (instr >> 20 & 0x7fe)
                    | (instr >> 9 & 0x800)
                    | (instr & 0xff000)
                    | (instr >> 11 & 0x100000),
                21,
            ),
        ),
        0x67 => op(K_JALR, sext(instr >> 20, 12)),
        0x63 => {
            let imm = sext(
                (instr >> 20 & 0x7e0)
                    | (instr >> 7 & 0x1e)
                    | (instr << 4 & 0x800)
                    | (instr >> 19 & 0x1000),
                13,
            );
            match f3 {
                0 => op(K_BEQ, imm),
                1 => op(K_BNE, imm),
                4 => op(K_BLT, imm),
                5 => op(K_BGE, imm),
                6 => op(K_BLTU, imm),
                7 => op(K_BGEU, imm),
                _ => ill32(instr),
            }
        }
        0x03 => {
            let imm = sext(instr >> 20, 12);
            match f3 {
                0 => op(K_LB, imm),
                1 => op(K_LH, imm),
                2 => op(K_LW, imm),
                4 => op(K_LBU, imm),
                5 => op(K_LHU, imm),
                _ => ill32(instr),
            }
        }
        0x23 => {
            let imm = sext((instr >> 25 << 5) | (instr >> 7 & 31), 12);
            match f3 {
                0 => op(K_SB, imm),
                1 => op(K_SH, imm),
                2 => op(K_SW, imm),
                _ => ill32(instr),
            }
        }
        0x13 => {
            let imm = sext(instr >> 20, 12);
            let sh = ((instr >> 20) & 31) as i32;
            match f3 {
                0 => op(K_ADDI, imm),
                1 => {
                    if f7 != 0 {
                        ill32(instr)
                    } else {
                        op(K_SLLI, sh)
                    }
                }
                2 => op(K_SLTI, imm),
                3 => op(K_SLTIU, imm),
                4 => op(K_XORI, imm),
                5 => match f7 {
                    0x00 => op(K_SRLI, sh),
                    0x20 => op(K_SRAI, sh),
                    _ => ill32(instr),
                },
                6 => op(K_ORI, imm),
                _ => op(K_ANDI, imm),
            }
        }
        0x33 => match f7 {
            0x00 => op(
                match f3 {
                    0 => K_ADD,
                    1 => K_SLL,
                    2 => K_SLT,
                    3 => K_SLTU,
                    4 => K_XOR,
                    5 => K_SRL,
                    6 => K_OR,
                    _ => K_AND,
                },
                0,
            ),
            0x20 => match f3 {
                0 => op(K_SUB, 0),
                5 => op(K_SRA, 0),
                _ => ill32(instr),
            },
            0x01 => op(
                match f3 {
                    0 => K_MUL,
                    1 => K_MULH,
                    2 => K_MULHSU,
                    3 => K_MULHU,
                    4 => K_DIV,
                    5 => K_DIVU,
                    6 => K_REM,
                    _ => K_REMU,
                },
                0,
            ),
            // Zkn scalar AES (see cpu.rs): `f7 & 0x19 == 0x11` covers all twelve
            // aes32 encodings; D=f7 bit2, M=f7 bit1 select the transform and
            // f7[6:5] the byte lane.
            n if n & 0x19 == 0x11 => {
                if f3 != 0 {
                    return ill32(instr);
                }
                let shamt = (((f7 >> 5) & 3) * 8) as i32;
                op(
                    match f7 & 0x6 {
                        0x0 => K_AES_ESI,
                        0x2 => K_AES_ESMI,
                        0x4 => K_AES_DSI,
                        _ => K_AES_DSMI,
                    },
                    shamt,
                )
            }
            _ => ill32(instr),
        },
        // FENCE / FENCE.I / VexRiscv custom dcache flush (0x500f) are all NOPs
        // for this cache-less core, but FENCE.I and the dcache flush also mean
        // "code may have changed", so they get their own kind.
        0x0f => {
            if f3 == 1 || instr == 0x500f {
                op(K_FENCEI, 0)
            } else {
                op(K_FENCE, 0)
            }
        }
        0x2f => {
            if f3 != 2 {
                return ill32(instr);
            }
            match f7 >> 2 {
                0x02 => {
                    if rs2 != 0 {
                        ill32(instr)
                    } else {
                        op(K_LR, 0)
                    }
                }
                0x03 => op(K_SC, 0),
                0x01 => op(K_AMOSWAP, 0),
                0x00 => op(K_AMOADD, 0),
                0x04 => op(K_AMOXOR, 0),
                0x0c => op(K_AMOAND, 0),
                0x08 => op(K_AMOOR, 0),
                0x10 => op(K_AMOMIN, 0),
                0x14 => op(K_AMOMAX, 0),
                0x18 => op(K_AMOMINU, 0),
                0x1c => op(K_AMOMAXU, 0),
                _ => ill32(instr),
            }
        }
        0x73 => match f3 {
            0 => match instr >> 20 {
                0x000 => op(K_ECALL, 0),
                0x001 => op(K_EBREAK, 0),
                0x302 => op(K_MRET, 0),
                // SRET/SFENCE.VMA can trap as illegal, and the trap value is
                // the raw word, so keep it in `imm` (they have no other use
                // for it).
                0x102 => op(K_SRET, instr as i32),
                0x105 => op(K_WFI, 0),
                0x120 => op(K_SFENCE, instr as i32),
                _ => ill32(instr),
            },
            1 | 2 | 3 | 5 | 6 | 7 => Op {
                kind: K_CSR,
                rd,
                rs1,
                rs2: f3 as u8,
                imm: ((instr >> 20) & 0xfff) as i32,
            },
            _ => ill32(instr),
        },
        _ => ill32(instr),
    }
}

/// Decode a 16-bit (RVC) instruction, expanding it to the same op set.
pub fn decode16(cu: u32) -> Op {
    let op3 = cu & 3;
    let f3 = (cu >> 13) & 7;
    let r_dp = (((cu >> 2) & 7) + 8) as u8; // rd' / rs2'
    let r_s1p = (((cu >> 7) & 7) + 8) as u8; // rs1'
    let mk = |kind: u8, rd: u8, rs1: u8, rs2: u8, imm: i32| Op { kind, rd, rs1, rs2, imm };
    match (op3, f3) {
        (0, 0) => {
            // c.addi4spn -> addi rd', x2, nzuimm
            let imm =
                ((cu >> 1) & 0x3c0) | ((cu >> 7) & 0x30) | ((cu >> 2) & 0x8) | ((cu >> 4) & 0x4);
            if imm == 0 {
                return ill16(cu);
            }
            mk(K_ADDI, r_dp, 2, 0, imm as i32)
        }
        (0, 2) => {
            // c.lw
            let imm = ((cu << 1) & 0x40) | ((cu >> 7) & 0x38) | ((cu >> 4) & 0x4);
            mk(K_LW, r_dp, r_s1p, 0, imm as i32)
        }
        (0, 6) => {
            // c.sw
            let imm = ((cu << 1) & 0x40) | ((cu >> 7) & 0x38) | ((cu >> 4) & 0x4);
            mk(K_SW, 0, r_s1p, r_dp, imm as i32)
        }
        (1, 0) => {
            // c.addi / c.nop
            let rd = ((cu >> 7) & 31) as u8;
            let imm = sext(((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20), 6);
            mk(K_ADDI, rdx(rd as u32), rd, 0, imm)
        }
        (1, 1) => mk(K_JAL, 1, 0, 0, cj_imm(cu)), // c.jal (RV32)
        (1, 2) => {
            // c.li -> addi rd, x0, imm
            let rd = ((cu >> 7) & 31) as u32;
            mk(K_ADDI, rdx(rd), 0, 0, sext(((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20), 6))
        }
        (1, 3) => {
            let rd = ((cu >> 7) & 31) as u8;
            if rd == 2 {
                // c.addi16sp
                let imm = sext(
                    ((cu >> 3) & 0x200)
                        | ((cu >> 2) & 0x10)
                        | ((cu << 1) & 0x40)
                        | ((cu << 4) & 0x180)
                        | ((cu << 3) & 0x20),
                    10,
                );
                if imm == 0 {
                    return ill16(cu);
                }
                mk(K_ADDI, 2, 2, 0, imm)
            } else if rd != 0 {
                // c.lui
                mk(K_LUI, rd, 0, 0, sext((((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20)) << 12, 18))
            } else {
                ill16(cu)
            }
        }
        (1, 4) => {
            let f2 = (cu >> 10) & 3;
            match f2 {
                // c.srli / c.srai: the shift amount keeps bit 5 exactly as the
                // original interpreter computed it (RV32 requires it to be 0).
                0 => mk(K_SRLI, r_s1p, r_s1p, 0, (((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20)) as i32),
                1 => mk(K_SRAI, r_s1p, r_s1p, 0, (((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20)) as i32),
                2 => mk(
                    K_ANDI,
                    r_s1p,
                    r_s1p,
                    0,
                    sext(((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20), 6),
                ),
                _ => {
                    if cu >> 10 & 0x3f != 0b100011 {
                        return ill16(cu);
                    }
                    let kind = match (cu >> 5) & 3 {
                        0 => K_SUB,
                        1 => K_XOR,
                        2 => K_OR,
                        _ => K_AND,
                    };
                    mk(kind, r_s1p, r_s1p, r_dp, 0)
                }
            }
        }
        (1, 5) => mk(K_JAL, 32, 0, 0, cj_imm(cu)), // c.j
        (1, 6) | (1, 7) => {
            // c.beqz / c.bnez
            let imm = sext(
                ((cu >> 4) & 0x100)
                    | ((cu >> 7) & 0x18)
                    | ((cu << 1) & 0xc0)
                    | ((cu >> 2) & 0x6)
                    | ((cu << 3) & 0x20),
                9,
            );
            mk(if f3 == 6 { K_BEQ } else { K_BNE }, 0, r_s1p, 0, imm)
        }
        (2, 0) => {
            // c.slli
            let rd = ((cu >> 7) & 31) as u8;
            mk(K_SLLI, rdx(rd as u32), rd, 0, (((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20)) as i32)
        }
        (2, 2) => {
            // c.lwsp
            let rd = ((cu >> 7) & 31) as u8;
            if rd == 0 {
                return ill16(cu);
            }
            let imm = ((cu << 4) & 0xc0) | ((cu >> 7) & 0x20) | ((cu >> 2) & 0x1c);
            mk(K_LW, rd, 2, 0, imm as i32)
        }
        (2, 4) => {
            let rs2 = ((cu >> 2) & 31) as u8;
            let rd = ((cu >> 7) & 31) as u8;
            match (cu >> 12 & 1, rd == 0, rs2 == 0) {
                (0, false, true) => mk(K_JALR, 32, rd, 0, 0), // c.jr
                (0, false, false) => mk(K_ADDI, rd, rs2, 0, 0), // c.mv
                (1, true, true) => mk(K_EBREAK, 0, 0, 0, 0), // c.ebreak
                (1, false, true) => mk(K_JALR, 1, rd, 0, 0), // c.jalr
                (1, false, false) => mk(K_ADD, rd, rd, rs2, 0), // c.add
                _ => ill16(cu),
            }
        }
        (2, 6) => {
            // c.swsp
            let imm = ((cu >> 7) & 0x3c) | ((cu >> 1) & 0xc0);
            mk(K_SW, 0, 2, ((cu >> 2) & 31) as u8, imm as i32)
        }
        _ => ill16(cu),
    }
}

#[inline]
fn cj_imm(cu: u32) -> i32 {
    sext(
        ((cu >> 1) & 0x800)
            | ((cu >> 7) & 0x10)
            | ((cu >> 1) & 0x300)
            | ((cu << 2) & 0x400)
            | ((cu >> 1) & 0x40)
            | ((cu << 1) & 0x80)
            | ((cu >> 2) & 0xe)
            | ((cu << 3) & 0x20),
        12,
    )
}

/// Decode a straight-line run of instructions starting at `off` bytes into the
/// 4 KiB page that begins at `page` bytes into `data`, appending to `out`.
///
/// Stops after a block-ending op, at the end of the page, or after `max` ops.
/// Returns the number of ops appended — 0 only when the very first instruction
/// is a 32-bit word straddling the page end, which the caller must handle with
/// the two-halfword fetch path.
pub fn build_block(out: &mut Vec<Op>, data: &[u8], page: u32, off: u32, max: usize) -> u32 {
    let mut o = off;
    let mut n = 0usize;
    while n < max && o < 0x1000 {
        let p = (page + o) as usize;
        let lo = u16::from_le_bytes([data[p], data[p + 1]]);
        let op = if lo & 3 != 3 {
            o += 2;
            decode16(lo as u32)
        } else {
            if o > 0xffc {
                break;
            }
            let w = u32::from_le_bytes([data[p], data[p + 1], data[p + 2], data[p + 3]]);
            o += 4;
            decode32(w)
        };
        let term = op.kind >= K_TERM_FIRST;
        out.push(op);
        n += 1;
        if term {
            break;
        }
    }
    n as u32
}

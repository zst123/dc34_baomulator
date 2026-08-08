//! Validate the VexRiscv AesZknPlugin aes32esi/esmi/dsi/dsmi semantics with
//! FIPS-197 AES-128 vectors (encrypt AND decrypt), running the actual emulated
//! instructions on the Cpu.
//!
//! VexRiscv encoding "SS10DM1 rs2 rs1 000 rd 0110011" (NON-ratified):
//!   bs = instr[31:30] (funct7[6:5]), D = instr[27], M = instr[26],
//!   rs2 is a real source register; semantics rd = rs1 ^ transform(rs2.byte[bs]).
//!   funct7 = bs<<5 | kind, kind = 0x11(esi) 0x13(esmi) 0x15(dsi) 0x17(dsmi).

use baomulator::bus::Machine;
use baomulator::cpu::*;

const RAM: u32 = 0x1000_0000;

const ESI: u32 = 0x11;
const ESMI: u32 = 0x13;
const DSI: u32 = 0x15;
const DSMI: u32 = 0x17;

/// Execute one aes32 instruction: rd(x3) = rs1_val ^ transform(rs2_val.byte[bs]).
fn aes32(kind: u32, rs1_val: u32, rs2_val: u32, bs: u32) -> u32 {
    let mut mach = Machine::new();
    mach.add_region(RAM, 0x1000, true);
    let f7 = kind | bs << 5;
    // aes32* x3, x1, x2 with bs in funct7[6:5]
    let instr = f7 << 25 | 2 << 20 | 1 << 15 | 0 << 12 | 3 << 7 | 0x33;
    mach.write32_phys(RAM, instr);
    mach.write32_phys(RAM + 4, 0x00000073); // ecall
    let mut cpu = Cpu::new(RAM);
    cpu.x[1] = rs1_val;
    cpu.x[2] = rs2_val;
    cpu.step(&mut mach, 0);
    cpu.x[3]
}

fn sbox(x: u8) -> u8 {
    aes32(ESI, 0, x as u32, 0) as u8
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut p = 0u8;
    while b != 0 {
        if b & 1 != 0 {
            p ^= a;
        }
        a = (a << 1) ^ if a & 0x80 != 0 { 0x1b } else { 0 };
        b >>= 1;
    }
    p
}

/// InvMixColumns of one 4-byte column (LE bytes in a u32).
fn inv_mix_col(v: u32) -> u32 {
    let b = v.to_le_bytes();
    let mix = |i: usize| -> u8 {
        let c = [14u8, 11, 13, 9];
        (0..4).fold(0u8, |acc, k| acc ^ gf_mul(c[(4 + k - i) % 4], b[k]))
    };
    u32::from_le_bytes([mix(0), mix(1), mix(2), mix(3)])
}

fn key_expand(key: &[u8; 16]) -> [u32; 44] {
    let mut w = [0u32; 44];
    for i in 0..4 {
        w[i] = u32::from_le_bytes([key[4 * i], key[4 * i + 1], key[4 * i + 2], key[4 * i + 3]]);
    }
    let rcon = [0x01u32, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36];
    for i in 4..44 {
        let mut t = w[i - 1];
        if i % 4 == 0 {
            let tb = t.to_le_bytes();
            t = u32::from_le_bytes([
                sbox(tb[1]) ^ rcon[i / 4 - 1] as u8,
                sbox(tb[2]),
                sbox(tb[3]),
                sbox(tb[0]),
            ]);
        }
        w[i] = w[i - 4] ^ t;
    }
    w
}

fn aes128_encrypt_block(key: &[u8; 16], pt: &[u8; 16]) -> [u8; 16] {
    let w = key_expand(key);
    let mut s = [0u32; 4];
    for c in 0..4 {
        s[c] = u32::from_le_bytes([pt[4 * c], pt[4 * c + 1], pt[4 * c + 2], pt[4 * c + 3]]) ^ w[c];
    }
    for round in 1..10 {
        let mut ns = [0u32; 4];
        for j in 0..4 {
            ns[j] = aes32(ESMI, w[round * 4 + j], s[j], 0);
            ns[j] = aes32(ESMI, ns[j], s[(j + 1) % 4], 1);
            ns[j] = aes32(ESMI, ns[j], s[(j + 2) % 4], 2);
            ns[j] = aes32(ESMI, ns[j], s[(j + 3) % 4], 3);
        }
        s = ns;
    }
    let mut out = [0u8; 16];
    for j in 0..4 {
        let mut v = aes32(ESI, w[40 + j], s[j], 0);
        v = aes32(ESI, v, s[(j + 1) % 4], 1);
        v = aes32(ESI, v, s[(j + 2) % 4], 2);
        v = aes32(ESI, v, s[(j + 3) % 4], 3);
        out[4 * j..4 * j + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

/// AES-128 decryption via the equivalent inverse cipher, using only the
/// emulated aes32dsi/dsmi instructions for the S-box/MixColumns work.
fn aes128_decrypt_block(key: &[u8; 16], ct: &[u8; 16]) -> [u8; 16] {
    let w = key_expand(key);
    let mut s = [0u32; 4];
    for c in 0..4 {
        s[c] = u32::from_le_bytes([ct[4 * c], ct[4 * c + 1], ct[4 * c + 2], ct[4 * c + 3]])
            ^ w[40 + c];
    }
    for round in (1..10).rev() {
        let mut ns = [0u32; 4];
        for j in 0..4 {
            // InvShiftRows: output byte r of column j comes from column (j - r) mod 4.
            // AddRoundKey uses InvMixColumns(w[round]).
            ns[j] = aes32(DSMI, inv_mix_col(w[round * 4 + j]), s[j], 0);
            ns[j] = aes32(DSMI, ns[j], s[(j + 3) % 4], 1);
            ns[j] = aes32(DSMI, ns[j], s[(j + 2) % 4], 2);
            ns[j] = aes32(DSMI, ns[j], s[(j + 1) % 4], 3);
        }
        s = ns;
    }
    let mut out = [0u8; 16];
    for j in 0..4 {
        let mut v = aes32(DSI, w[j], s[j], 0);
        v = aes32(DSI, v, s[(j + 3) % 4], 1);
        v = aes32(DSI, v, s[(j + 2) % 4], 2);
        v = aes32(DSI, v, s[(j + 1) % 4], 3);
        out[4 * j..4 * j + 4].copy_from_slice(&v.to_le_bytes());
    }
    out
}

const KEY: [u8; 16] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
];
const PT: [u8; 16] = [
    0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
];
const CT: [u8; 16] = [
    0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4, 0xc5, 0x5a,
];

#[test]
fn aes_fips197_encrypt() {
    assert_eq!(aes128_encrypt_block(&KEY, &PT), CT);
}

#[test]
fn aes_fips197_decrypt() {
    assert_eq!(aes128_decrypt_block(&KEY, &CT), PT);
}

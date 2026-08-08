//! SCE combohash engine @ 0x4002b000 + segment RAM @ 0x40020000-0x40022600.
//! Implements the unkeyed SHA-256/SHA-512 paths (CRFUNC 0/1), which is what
//! the loader's signature checks drive (see research: sha2-bao1x compress()).
//!
//! Protocol (from bao1x-boot/sha2-bao1x/src/sha512.rs compress()):
//!   - message blocks copied into SEG_MSG (0x40020400, 512 B)
//!   - SEGID_MSG=0, SEGID_HOUT=0, OPT1 = nblocks-1, CRFUNC = hash id,
//!     OPT3 = endian-swap flags, SFR_FR <- 0xf (clear), SFR_AR <- 0x5a (kick)
//!   - wait SFR_FR bit0 (MFSM_DONE); OPT2.IFSTART set for the first chunk
//!     (loads IV), cleared afterwards (chaining).

pub const SEG_BASE: u32 = 0x4002_0000;
pub const SEG_SIZE: usize = 0x2600;
pub const COMBO_BASE: u32 = 0x4002_b000;

const SEG_MSG_OFF: usize = 0x400; // HW_SEG_MSG_MEM = 0x40020400, 512 B
const SEG_HOUT_OFF: usize = 0x600; // HW_SEG_HOUT_MEM = 0x40020600, 256 B

// register offsets (word index * 4)
const R_CRFUNC: usize = 0x00 / 4;
const R_AR: usize = 0x04 / 4;
const R_SRMFSM: usize = 0x08 / 4;
const R_FR: usize = 0x0c / 4;
const R_OPT1: usize = 0x10 / 4;
const R_OPT2: usize = 0x14 / 4;
const R_OPT3: usize = 0x18 / 4;

pub struct ComboHash {
    regs: [u32; 32],
    pub seg: Vec<u8>,
    state512: [u64; 8],
    state256: [u32; 8],
    pub kicks: u32,
    pub last_digest: [u8; 64],
    log: bool,
}

const SHA512_IV: [u64; 8] = [
    0x6a09e667f3bcc908,
    0xbb67ae8584caa73b,
    0x3c6ef372fe94f82b,
    0xa54ff53a5f1d36f1,
    0x510e527fade682d1,
    0x9b05688c2b3e6c1f,
    0x1f83d9abfb41bd6b,
    0x5be0cd19137e2179,
];

const SHA256_IV: [u32; 8] = [
    0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const SHA512_K: [u64; 80] = [
    0x428a2f98d728ae22, 0x7137449123ef65cd, 0xb5c0fbcfec4d3b2f, 0xe9b5dba58189dbbc,
    0x3956c25bf348b538, 0x59f111f1b605d019, 0x923f82a4af194f9b, 0xab1c5ed5da6d8118,
    0xd807aa98a3030242, 0x12835b0145706fbe, 0x243185be4ee4b28c, 0x550c7dc3d5ffb4e2,
    0x72be5d74f27b896f, 0x80deb1fe3b1696b1, 0x9bdc06a725c71235, 0xc19bf174cf692694,
    0xe49b69c19ef14ad2, 0xefbe4786384f25e3, 0x0fc19dc68b8cd5b5, 0x240ca1cc77ac9c65,
    0x2de92c6f592b0275, 0x4a7484aa6ea6e483, 0x5cb0a9dcbd41fbd4, 0x76f988da831153b5,
    0x983e5152ee66dfab, 0xa831c66d2db43210, 0xb00327c898fb213f, 0xbf597fc7beef0ee4,
    0xc6e00bf33da88fc2, 0xd5a79147930aa725, 0x06ca6351e003826f, 0x142929670a0e6e70,
    0x27b70a8546d22ffc, 0x2e1b21385c26c926, 0x4d2c6dfc5ac42aed, 0x53380d139d95b3df,
    0x650a73548baf63de, 0x766a0abb3c77b2a8, 0x81c2c92e47edaee6, 0x92722c851482353b,
    0xa2bfe8a14cf10364, 0xa81a664bbc423001, 0xc24b8b70d0f89791, 0xc76c51a30654be30,
    0xd192e819d6ef5218, 0xd69906245565a910, 0xf40e35855771202a, 0x106aa07032bbd1b8,
    0x19a4c116b8d2d0c8, 0x1e376c085141ab53, 0x2748774cdf8eeb99, 0x34b0bcb5e19b48a8,
    0x391c0cb3c5c95a63, 0x4ed8aa4ae3418acb, 0x5b9cca4f7763e373, 0x682e6ff3d6b2b8a3,
    0x748f82ee5defb2fc, 0x78a5636f43172f60, 0x84c87814a1f0ab72, 0x8cc702081a6439ec,
    0x90befffa23631e28, 0xa4506cebde82bde9, 0xbef9a3f7b2c67915, 0xc67178f2e372532b,
    0xca273eceea26619c, 0xd186b8c721c0c207, 0xeada7dd6cde0eb1e, 0xf57d4f7fee6ed178,
    0x06f067aa72176fba, 0x0a637dc5a2c898a6, 0x113f9804bef90dae, 0x1b710b35131c471b,
    0x28db77f523047d84, 0x32caab7b40c72493, 0x3c9ebe0a15c9bebc, 0x431d67c49c100d4c,
    0x4cc5d4becb3e42b6, 0x597f299cfc657e2a, 0x5fcb6fab3ad6faec, 0x6c44198c4a475817,
];

impl ComboHash {
    pub fn new() -> ComboHash {
        ComboHash {
            regs: [0; 32],
            seg: vec![0; SEG_SIZE],
            state512: SHA512_IV,
            state256: SHA256_IV,
            kicks: 0,
            last_digest: [0; 64],
            log: std::env::var_os("CHLOG").is_some(),
        }
    }

    // ---- SEG RAM byte access (addr relative to SEG_BASE) ----
    pub fn seg_read(&self, off: u32, size: u8) -> u32 {
        let o = off as usize;
        let mut v = 0u32;
        for i in 0..size as usize {
            v |= (self.seg.get(o + i).copied().unwrap_or(0) as u32) << (8 * i);
        }
        v
    }

    pub fn seg_write(&mut self, off: u32, size: u8, val: u32) {
        let o = off as usize;
        for i in 0..size as usize {
            if let Some(b) = self.seg.get_mut(o + i) {
                *b = (val >> (8 * i)) as u8;
            }
        }
    }

    // ---- register access (offset relative to COMBO_BASE) ----
    pub fn read(&mut self, off: u32) -> u32 {
        let idx = (off / 4) as usize;
        if idx == R_FR {
            // MFSM_DONE | HASH_DONE are always complete in the emulator
            return self.regs[idx] | 0x3;
        }
        self.regs.get(idx).copied().unwrap_or(0)
    }

    pub fn write(&mut self, off: u32, val: u32) {
        let idx = (off / 4) as usize;
        if idx >= self.regs.len() {
            return;
        }
        if idx == R_FR {
            // write-1-clear
            self.regs[idx] &= !val;
            return;
        }
        self.regs[idx] = val;
        if idx == R_AR && val == 0x5a {
            self.kick();
        }
    }

    pub fn tick(&mut self, _ns: u64) {}

    pub fn regs_get(&self, off: u32) -> u32 {
        self.regs[(off / 4) as usize]
    }

    fn kick(&mut self) {
        let ifstart = self.regs[R_OPT2] & 4 != 0;
        let func = self.regs[R_CRFUNC] & 0xff;
        let nblocks = (self.regs[R_OPT1] & 0xffff).wrapping_add(1) as usize;
        match func {
            0 => {
                if ifstart {
                    self.state256 = SHA256_IV;
                }
                for b in 0..nblocks.min(8) {
                    let blk = &self.seg[SEG_MSG_OFF + b * 64..SEG_MSG_OFF + (b + 1) * 64];
                    sha256_compress(&mut self.state256, blk);
                }
                // digest: 32 bytes, standard BE byte order
                for (i, w) in self.state256.iter().enumerate() {
                    self.seg[SEG_HOUT_OFF + i * 4..SEG_HOUT_OFF + i * 4 + 4]
                        .copy_from_slice(&w.to_be_bytes());
                }
            }
            1 => {
                if ifstart {
                    self.state512 = SHA512_IV;
                }
                for b in 0..nblocks.min(4) {
                    let blk = &self.seg[SEG_MSG_OFF + b * 128..SEG_MSG_OFF + (b + 1) * 128];
                    sha512_compress(&mut self.state512, blk);
                }
                for (i, w) in self.state512.iter().enumerate() {
                    self.seg[SEG_HOUT_OFF + i * 8..SEG_HOUT_OFF + i * 8 + 8]
                        .copy_from_slice(&w.to_be_bytes());
                }
            }
            0xff => {
                // Init: load constants
                self.state512 = SHA512_IV;
                self.state256 = SHA256_IV;
            }
            _ => {}
        }
        self.kicks += 1;
        self.last_digest.copy_from_slice(&self.seg[SEG_HOUT_OFF..SEG_HOUT_OFF + 64]);
        if self.log {
            let nmsg = nblocks.min(8) * if func == 1 { 128 } else { 64 };
            let msg = &self.seg[SEG_MSG_OFF..SEG_MSG_OFF + nmsg.min(512)];
            eprintln!(
                "CHLOG kick={} func={:#x} ifstart={} nblocks={} msg[0..16]={} digest={}",
                self.kicks,
                func,
                ifstart,
                nblocks,
                msg[..16.min(msg.len())].iter().map(|b| format!("{b:02x}")).collect::<String>(),
                self.last_digest.iter().map(|b| format!("{b:02x}")).collect::<String>(),
            );
        }
        self.regs[R_FR] |= 0x3; // MFSM_DONE | HASH_DONE
    }
}

fn sha256_compress(state: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 64];
    for i in 0..16 {
        w[i] = u32::from_be_bytes([block[i * 4], block[i * 4 + 1], block[i * 4 + 2], block[i * 4 + 3]]);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..64 {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

fn sha512_compress(state: &mut [u64; 8], block: &[u8]) {
    let mut w = [0u64; 80];
    for i in 0..16 {
        let mut v = [0u8; 8];
        v.copy_from_slice(&block[i * 8..i * 8 + 8]);
        w[i] = u64::from_be_bytes(v);
    }
    for i in 16..80 {
        let s0 = w[i - 15].rotate_right(1) ^ w[i - 15].rotate_right(8) ^ (w[i - 15] >> 7);
        let s1 = w[i - 2].rotate_right(19) ^ w[i - 2].rotate_right(61) ^ (w[i - 2] >> 6);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for i in 0..80 {
        let s1 = e.rotate_right(14) ^ e.rotate_right(18) ^ e.rotate_right(41);
        let ch = (e & f) ^ (!e & g);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA512_K[i])
            .wrapping_add(w[i]);
        let s0 = a.rotate_right(28) ^ a.rotate_right(34) ^ a.rotate_right(39);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
    state[5] = state[5].wrapping_add(f);
    state[6] = state[6].wrapping_add(g);
    state[7] = state[7].wrapping_add(h);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha512_abc() {
        // one-block SHA-512 of "abc" incl. padding, done manually
        let mut seg = vec![0u8; SEG_SIZE];
        let mut msg = b"abc".to_vec();
        msg.push(0x80);
        while msg.len() % 128 != 112 {
            msg.push(0);
        }
        msg.extend_from_slice(&(24u128).to_be_bytes());
        let mut h = ComboHash::new();
        h.seg[SEG_MSG_OFF..SEG_MSG_OFF + 128].copy_from_slice(&msg);
        h.write(0x14, 4); // OPT2 IFSTART
        h.write(0x10, 0); // OPT1: 1 block
        h.write(0x00, 1); // CRFUNC sha512
        h.write(0x04, 0x5a);
        let digest = &h.seg[SEG_HOUT_OFF..SEG_HOUT_OFF + 64];
        let expected = [
            0xdd, 0xaf, 0x35, 0xa1, 0x93, 0x61, 0x7a, 0xba, 0xcc, 0x41, 0x73, 0x49, 0xae, 0x20,
            0x41, 0x31, 0x12, 0xe6, 0xfa, 0x4e, 0x89, 0xa9, 0x7e, 0xa2, 0x0a, 0x9e, 0xee, 0xe6,
            0x4b, 0x55, 0xd3, 0x9a, 0x21, 0x92, 0x99, 0x2a, 0x27, 0x4f, 0xc1, 0xa8, 0x36, 0xba,
            0x3c, 0x23, 0xa3, 0xfe, 0xeb, 0xbd, 0x45, 0x4d, 0x44, 0x23, 0x64, 0x3c, 0xe8, 0x0e,
            0x2a, 0x9a, 0xc9, 0x4f, 0xa5, 0x4c, 0xa4, 0x9f,
        ];
        assert_eq!(digest, &expected[..]);
        let _ = &mut seg;
    }

    #[test]
    fn sha256_abc() {
        let mut msg = b"abc".to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&(24u64).to_be_bytes());
        let mut h = ComboHash::new();
        h.seg[SEG_MSG_OFF..SEG_MSG_OFF + 64].copy_from_slice(&msg);
        h.write(0x14, 4);
        h.write(0x10, 0);
        h.write(0x00, 0);
        h.write(0x04, 0x5a);
        let digest = &h.seg[SEG_HOUT_OFF..SEG_HOUT_OFF + 32];
        let expected = [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae,
            0x22, 0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61,
            0xf2, 0x00, 0x15, 0xad,
        ];
        assert_eq!(digest, &expected[..]);
    }
}

#[cfg(test)]
mod tests2 {
    use super::*;

    #[test]
    fn sha512_four_blocks() {
        // 4 chained 128-byte blocks (raw compression state, no padding):
        // 0x00..=0xff pattern x2, OPT1 = nblocks-1 = 3.
        let mut msg = Vec::new();
        for _ in 0..2 {
            msg.extend(0u32..=255u32);
        }
        let msg: Vec<u8> = msg.iter().map(|v| *v as u8).collect();
        assert_eq!(msg.len(), 512);
        let mut h = ComboHash::new();
        h.seg[SEG_MSG_OFF..SEG_MSG_OFF + 512].copy_from_slice(&msg);
        h.write(0x14, 4);
        h.write(0x10, 3); // 4 blocks
        h.write(0x00, 1);
        h.write(0x04, 0x5a);
        let d = &h.seg[SEG_HOUT_OFF..SEG_HOUT_OFF + 64];
        // raw 4-block compression chain (unpadded), cross-checked against an
        // independent Python SHA-512 compression implementation:
        let expected: [u8; 64] = [
            0x98, 0xc1, 0x7f, 0x6b, 0xb0, 0x98, 0x23, 0x53, 0x17, 0x21, 0x5e, 0x49, 0x38, 0x58,
            0xd3, 0x1f, 0x0e, 0xfd, 0x8f, 0x04, 0xbf, 0x4c, 0xe6, 0x98, 0x43, 0xb6, 0xcb, 0xcd,
            0x39, 0x52, 0x74, 0xc6, 0x95, 0xb7, 0x2d, 0xb4, 0xec, 0x22, 0xc5, 0x5b, 0x7c, 0xd4,
            0x9e, 0xe2, 0x2b, 0x9f, 0x79, 0xcd, 0x33, 0x55, 0x2c, 0x99, 0x32, 0xd7, 0x7f, 0x3b,
            0x66, 0x1e, 0x9e, 0xde, 0x69, 0x29, 0xc4, 0xdb,
        ];
        assert_eq!(d, &expected[..], "sha512 4-block mismatch");
    }
}

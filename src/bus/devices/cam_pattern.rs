//! Deterministic built-in camera image: a real, decodable QR code.
//!
//! The emulator has no webcam of its own, and the native harnesses and KATs
//! must be able to drive bao-video's whole QR path without one. A grey test
//! card would be enough to end the "Retrying camera start-up sequence" loop,
//! but it would leave the interesting half of the feature — `find_finders`,
//! `rqrr::detect_grids`, the "Success!" screen — permanently untested. So the
//! built-in frame is a genuine QR symbol, generated here rather than pasted in
//! as a blob so the payload can be changed without a toolchain.
//!
//! It is a version-1, EC level L, byte-mode symbol. Version 1 is 21x21 modules
//! and holds 19 data codewords: 4 mode bits + 8 length bits + 17 payload bytes
//! + a 4-bit terminator is exactly 152 bits, so the default payload fills it
//! with no padding. The mask is pinned rather than chosen by penalty score —
//! see `DEFAULT_MASK` for why that choice is not cosmetic here.
//!
//! Reference for the placement/format/RS steps: ISO/IEC 18004. The structure
//! below follows the canonical ordering (function patterns, then codewords in
//! the two-column zigzag, then mask, then format info).

/// Default payload. bao-video logs any decode that starts with `test://`
/// between its BOOKEND markers, which makes a successful scan unmistakable in
/// the console. Exactly 17 bytes = the version-1-L byte-mode capacity.
pub const DEFAULT_PAYLOAD: &[u8] = b"test://baomulator";

const VERSION: usize = 1;
const SIZE: usize = 17 + 4 * VERSION; // 21
const TOTAL_CODEWORDS: usize = 26;
const DATA_CODEWORDS: usize = 19;
const ECC_CODEWORDS: usize = TOTAL_CODEWORDS - DATA_CODEWORDS; // 7
const EC_LEVEL_BITS: u32 = 1; // "L" in the format-information encoding
/// Mask pattern used for `DEFAULT_PAYLOAD`.
///
/// Pinned rather than chosen by penalty score, because the penalty rules
/// optimise for something this image does not need (a real scanner, at an
/// angle, in bad light) and cost a full eight-way render. The one property
/// that *does* matter is checked instead: bao-video only calls the decoder
/// when its own `qr::find_finders` returns **exactly three** candidates, so a
/// data region that grows a fourth 1:1:3:1:1 crossing makes the frame silently
/// undecodable. `every_mask_yields_exactly_three_finders` in
/// tests/camera_frame.rs verifies that for all eight masks; if a future
/// payload breaks it, pin a different mask here rather than changing the
/// payload.
pub const DEFAULT_MASK: u32 = 3;
/// Modules of white margin around the symbol. The spec asks for 4.
const QUIET: usize = 4;

/// A rendered symbol: `SIZE * SIZE` booleans, `true` = dark.
pub struct Pattern {
    modules: [bool; SIZE * SIZE],
}

impl Pattern {
    pub fn new() -> Pattern {
        Pattern::with_payload(DEFAULT_PAYLOAD, DEFAULT_MASK)
    }

    /// Build the symbol for `payload` under `mask` (0..=7). Payloads longer
    /// than the version-1-L capacity are truncated rather than rejected: this
    /// is a test image, and a silently wrong-sized frame is worse than a
    /// shorter message.
    pub fn with_payload(payload: &[u8], mask: u32) -> Pattern {
        let mask = mask & 7;
        let n = payload.len().min(17);
        let payload = &payload[..n];

        // ---- 1. data codewords: mode 0100, 8-bit length, payload, terminator
        let mut bits = BitBuf::new();
        bits.push(0b0100, 4);
        bits.push(n as u32, 8);
        for &b in payload {
            bits.push(b as u32, 8);
        }
        // terminator, then pad to a byte boundary, then the alternating pad
        // codewords 0xEC / 0x11 (spec 8.4.9)
        let room = DATA_CODEWORDS * 8 - bits.len().min(DATA_CODEWORDS * 8);
        bits.push(0, room.min(4));
        while bits.len() % 8 != 0 {
            bits.push(0, 1);
        }
        let mut data = bits.into_bytes();
        let mut pad = 0xECu8;
        while data.len() < DATA_CODEWORDS {
            data.push(pad);
            pad ^= 0xEC ^ 0x11;
        }
        data.truncate(DATA_CODEWORDS);

        // ---- 2. Reed-Solomon parity over GF(256), x^8 + x^4 + x^3 + x^2 + 1
        let divisor = rs_divisor(ECC_CODEWORDS);
        let ecc = rs_remainder(&data, &divisor);
        let mut code = data;
        code.extend_from_slice(&ecc);

        // ---- 3. function patterns
        let mut modules = [false; SIZE * SIZE];
        let mut function = [false; SIZE * SIZE];
        let mut set = |m: &mut [bool; SIZE * SIZE],
                       f: &mut [bool; SIZE * SIZE],
                       row: usize,
                       col: usize,
                       dark: bool| {
            m[row * SIZE + col] = dark;
            f[row * SIZE + col] = true;
        };
        for i in 0..SIZE {
            set(&mut modules, &mut function, 6, i, i % 2 == 0);
            set(&mut modules, &mut function, i, 6, i % 2 == 0);
        }
        for &(cy, cx) in &[(3usize, 3usize), (SIZE - 4, 3), (3, SIZE - 4)] {
            for dy in -4i32..=4 {
                for dx in -4i32..=4 {
                    let dist = dx.abs().max(dy.abs());
                    let (yy, xx) = (cy as i32 + dy, cx as i32 + dx);
                    if (0..SIZE as i32).contains(&yy) && (0..SIZE as i32).contains(&xx) {
                        set(
                            &mut modules,
                            &mut function,
                            yy as usize,
                            xx as usize,
                            dist != 2 && dist != 4,
                        );
                    }
                }
            }
        }
        // Format-information cells are reserved now and filled in step 6. The
        // cell *set* is symmetric about the diagonal but the bit-to-cell map is
        // not, so `format_cells` is the single source of truth for both.
        for &(row, col) in format_cells().iter() {
            set(&mut modules, &mut function, row, col, false);
        }
        set(&mut modules, &mut function, SIZE - 8, 8, true); // always dark

        // ---- 4. codewords, two columns at a time, boustrophedon
        let mut bit = 0usize;
        let total_bits = code.len() * 8;
        let mut right = SIZE as i32 - 1;
        while right >= 1 {
            if right == 6 {
                right = 5; // the vertical timing pattern is not a data column
            }
            for vert in 0..SIZE {
                for j in 0..2 {
                    let x = (right - j) as usize;
                    let upward = ((right + 1) & 2) == 0;
                    let y = if upward { SIZE - 1 - vert } else { vert };
                    if !function[y * SIZE + x] && bit < total_bits {
                        modules[y * SIZE + x] = code[bit >> 3] >> (7 - (bit & 7)) & 1 != 0;
                        bit += 1;
                    }
                }
            }
            right -= 2;
        }

        // ---- 5. mask (data modules only)
        for y in 0..SIZE {
            for x in 0..SIZE {
                if !function[y * SIZE + x] && mask_bit(mask, y, x) {
                    modules[y * SIZE + x] ^= true;
                }
            }
        }

        // ---- 6. format information: 5 data bits, BCH(15,5), XOR 0x5412
        let fmt = EC_LEVEL_BITS << 3 | mask;
        let mut rem = fmt;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let f = (fmt << 10 | rem) ^ 0x5412;
        for (i, &(row, col)) in format_cells().iter().enumerate() {
            modules[row * SIZE + col] = f >> (i % 15) & 1 != 0;
        }
        modules[(SIZE - 8) * SIZE + 8] = true;

        Pattern { modules }
    }

    /// Symbol side in modules (not counting the quiet zone).
    pub const fn size() -> usize {
        SIZE
    }

    pub fn module(&self, row: usize, col: usize) -> bool {
        self.modules[row * SIZE + col]
    }

    /// Luma for output pixel (x, y) of a `w * h` frame: the symbol centred and
    /// scaled to the largest whole number of pixels per module that fits,
    /// white (0xff) everywhere else.
    pub fn luma(&self, x: u32, y: u32, w: u32, h: u32) -> u8 {
        let span = (SIZE + 2 * QUIET) as u32;
        let scale = (w.min(h) / span).max(1);
        let side = scale * span;
        let ox = (w.saturating_sub(side)) / 2;
        let oy = (h.saturating_sub(side)) / 2;
        if x < ox || y < oy || x >= ox + side || y >= oy + side {
            return 0xff;
        }
        let mx = (x - ox) / scale;
        let my = (y - oy) / scale;
        if mx < QUIET as u32 || my < QUIET as u32 {
            return 0xff;
        }
        let (mx, my) = (mx - QUIET as u32, my - QUIET as u32);
        if mx >= SIZE as u32 || my >= SIZE as u32 {
            return 0xff;
        }
        if self.module(my as usize, mx as usize) { 0x00 } else { 0xff }
    }
}

/// `(row, col)` of format-information bit `i`, both copies, in bit order
/// (index 0..15 = copy 1 bits 0..14, index 15..30 = copy 2 bits 0..14).
///
/// Getting this transposed is not loudly wrong — the cell *set* is symmetric
/// about the main diagonal, so the reserved region and hence the data layout
/// come out identical, and the symbol still detects and still resolves a grid.
/// It only shows up as the decoder reading the wrong mask and then failing the
/// Reed-Solomon check, which bao-video reports as a bare `DataEcc`.
fn format_cells() -> [(usize, usize); 30] {
    let mut c = [(0usize, 0usize); 30];
    // copy 1: down column 8 beside the top-left finder, then left along row 8
    for i in 0..6 {
        c[i] = (i, 8);
    }
    c[6] = (7, 8);
    c[7] = (8, 8);
    c[8] = (8, 7);
    for i in 9..15 {
        c[i] = (8, 14 - i);
    }
    // copy 2: row 8 leftwards from the right edge, then column 8 down to the
    // bottom-left finder
    for i in 0..8 {
        c[15 + i] = (8, SIZE - 1 - i);
    }
    for i in 8..15 {
        c[15 + i] = (SIZE - 15 + i, 8);
    }
    c
}

#[inline]
fn mask_bit(mask: u32, row: usize, col: usize) -> bool {
    match mask {
        0 => (row + col) % 2 == 0,
        1 => row % 2 == 0,
        2 => col % 3 == 0,
        3 => (row + col) % 3 == 0,
        4 => (row / 2 + col / 3) % 2 == 0,
        5 => (row * col) % 2 + (row * col) % 3 == 0,
        6 => ((row * col) % 2 + (row * col) % 3) % 2 == 0,
        _ => ((row + col) % 2 + (row * col) % 3) % 2 == 0,
    }
}

struct BitBuf {
    bytes: Vec<u8>,
    nbits: usize,
}

impl BitBuf {
    fn new() -> BitBuf {
        BitBuf { bytes: Vec::new(), nbits: 0 }
    }
    fn len(&self) -> usize {
        self.nbits
    }
    fn push(&mut self, val: u32, n: usize) {
        for i in (0..n).rev() {
            if self.nbits % 8 == 0 {
                self.bytes.push(0);
            }
            let b = (val >> i) & 1;
            let last = self.bytes.len() - 1;
            self.bytes[last] |= (b as u8) << (7 - (self.nbits % 8));
            self.nbits += 1;
        }
    }
    fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

/// GF(256) multiply, primitive polynomial 0x11d.
fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z = 0u32;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11d);
        z ^= ((y as u32 >> i) & 1) * x as u32;
    }
    (z & 0xff) as u8
}

/// Generator polynomial for `degree` parity codewords, most significant term
/// implicit (the divisor is monic).
fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0u8; degree];
    result[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for i in 0..degree {
            result[i] = gf_mul(result[i], root);
            if i + 1 < degree {
                result[i] ^= result[i + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    result
}

fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; divisor.len()];
    for &b in data {
        let factor = b ^ result[0];
        result.remove(0);
        result.push(0);
        for i in 0..divisor.len() {
            result[i] ^= gf_mul(divisor[i], factor);
        }
    }
    result
}

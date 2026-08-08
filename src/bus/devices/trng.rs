//! TRNG @ 0x4002_e000: random number generator. Deterministic xorshift32
//! model — every read of a random register returns a fresh value and the
//! generator is never "not ready".

pub struct Trng {
    state: u32,
    regs: [u32; 20], // read-as-written storage for the config registers
}

impl Trng {
    pub fn new() -> Trng {
        Trng { state: 0x01de_ce5e, regs: [0; 20] }
    }

    fn next(&mut self) -> u32 {
        // xorshift32
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        x
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            // SFR_SR: bit30 BUFREADY must always read 1 — the kernel's
            // rand::init() spins on it (research/soc-map.md §4.5).
            0x10 => self.next() | 1 << 30,
            0x14 | 0x24 | 0x30 => self.next(), // SFR_AR_GEN / SFR_DRGEN / SFR_BUF
            _ => {
                let idx = (off / 4) as usize;
                if idx < self.regs.len() {
                    self.regs[idx]
                } else {
                    0
                }
            }
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        let idx = (off / 4) as usize;
        if idx < self.regs.len() {
            self.regs[idx] = val;
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

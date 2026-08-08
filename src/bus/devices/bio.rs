//! Minimal BIO (programmable IO) model @ 0x5012_4000, covering the host
//! register block (0x5012_4000) and the four core FIFO windows
//! (0x5012_9000/0xa000/0xb000/0xc000). The real BIO runs small RISC-V cores
//! with shared FIFOs; we fake the FIFO level/data behavior needed by:
//! - lightgenes (dc34-console LEDs): host writes LED data into TX FIFOs and
//!   expects the core to drain them (level returns to 0). This is the ONLY
//!   BIO client in the DC34 firmware — verified with `src/bin/biotrace.rs`
//!   over a full boot (research/notes-bio.md). In particular the firmware's
//!   TRNG server does NOT use the BIO: bio-lib's avalanche-TRNG driver is not
//!   compiled into this image.
//! - a FIFO0 producer (bio-lib's AvTrng on other boards): core 0 pushes
//!   random words into FIFO0; host spins `while FLEVEL.LEVEL0 == 0` then
//!   reads RXF0. Modelled anyway, since it costs nothing.
//! Everything else (event regs, code RAM) is read-as-written.
//!
//! SFR_CTRL is NOT read-as-written: per research/bao1x-utra.rs the register is
//! `SFR_CTRL_EN` = bits [3:0] (persistent core run-enables), `SFR_CTRL_RESTART`
//! = bits [7:4] and `SFR_CTRL_CLKDIV_RESTART` = bits [11:8]. The latter two are
//! one-shot strobes in hardware: they pulse the core/clock-divider restart and
//! read back as 0. bao1x-hal `bio_hw::set_core_run_states` / `set_core_state`
//! write `code | code<<4 | code<<8` and then spin on
//! `while (SFR_CTRL & 0xFF0) != 0`, followed by `SFR_CTRL == code`. Modelling
//! the strobes as sticky makes both the spin and the equality check fail (the
//! firmware takes a 1000/100000-iteration timeout and prints warnings), and
//! makes every read-modify-write of SFR_CTRL (load_code, de_init_core,
//! set_core_state) re-strobe a restart.

const HOST_BASE: u32 = 0x5012_4000;
const FIFO0_BASE: u32 = 0x5012_9000;
pub const BIO_LEN: u32 = 0xc000;

const SFR_CTRL: u32 = 0x00;
/// Persistent portion of SFR_CTRL (SFR_CTRL_EN, bits [3:0]). Bits [11:4] are
/// the RESTART / CLKDIV_RESTART strobes and always read back as 0.
const SFR_CTRL_EN_MASK: u32 = 0x0000_000f;
const SFR_FLEVEL: u32 = 0x0c;
const SFR_TXF0: u32 = 0x10;
const SFR_RXF0: u32 = 0x20;

pub struct Bio {
    regs: Vec<u32>, // host block (0x5012_4000..0x5012_9000) read-as-written
    pub level: [u8; 4],
    pub kicked: [bool; 4],
    /// debug: (addr, val, pc, asid) of the last 32 writes
    pub wlog: std::collections::VecDeque<(u32, u32, u32, u32)>,
    /// debug: when true, every access (read and write) is appended to `alog`
    pub trace: bool,
    /// debug: (addr, val, is_write, pc, asid) of every traced access
    pub alog: Vec<(u32, u32, bool, u32, u32)>,
    drain_ctr: u32,
    rng: u32,
}

impl Bio {
    pub fn new() -> Bio {
        Bio {
            regs: vec![0; (FIFO0_BASE - HOST_BASE) as usize / 4],
            level: [0; 4],
            kicked: [false; 4],
            drain_ctr: 0,
            wlog: std::collections::VecDeque::new(),
            trace: false,
            alog: Vec::new(),
            rng: 0x1dec_e5e0,
        }
    }

    fn next_rng(&mut self) -> u32 {
        // xorshift32
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        x
    }

    fn packed_levels(&self) -> u32 {
        (self.level[0] as u32)
            | (self.level[1] as u32) << 4
            | (self.level[2] as u32) << 8
            | (self.level[3] as u32) << 12
    }

    pub fn read(&mut self, addr: u32) -> u32 {
        if addr >= FIFO0_BASE && addr < HOST_BASE + BIO_LEN {
            let fifo = ((addr - FIFO0_BASE) / 0x1000) as usize;
            let off = addr % 0x1000;
            return match off {
                SFR_FLEVEL => self.packed_levels(),
                _ if (SFR_RXF0..SFR_RXF0 + 16).contains(&off) => {
                    if self.level[fifo] > 0 {
                        self.level[fifo] -= 1;
                    }
                    // FIFO0 (AvTrng): keep data flowing so the host never
                    // starves mid-read
                    if fifo == 0 && self.kicked[0] && self.level[0] == 0 {
                        self.level[0] = 1;
                    }
                    self.next_rng()
                }
                _ => self.regs[((FIFO0_BASE - HOST_BASE) / 4 + (addr - FIFO0_BASE) / 4) as usize],
            };
        }
        let off = addr - HOST_BASE;
        match off {
            SFR_FLEVEL => self.packed_levels(),
            _ => self.regs[(off / 4) as usize],
        }
    }

    pub fn write(&mut self, addr: u32, val: u32) {
        // note: the write log is filled by soc.rs (which has the caller context)
        if addr >= FIFO0_BASE && addr < HOST_BASE + BIO_LEN {
            let fifo = ((addr - FIFO0_BASE) / 0x1000) as usize;
            let off = addr % 0x1000;
            if (SFR_TXF0..SFR_TXF0 + 16).contains(&off) {
                self.kicked[fifo] = true;
                if fifo != 0 {
                    // TX FIFOs (LED data): enqueue, the "core" drains on ticks
                    self.level[fifo] = (self.level[fifo] + 1).min(8);
                } else {
                    // AvTrng FIFO0 kick: the "core" starts producing
                    self.level[0] = self.level[0].max(2);
                }
                return;
            }
            self.regs[((FIFO0_BASE - HOST_BASE) / 4 + (addr - FIFO0_BASE) / 4) as usize] = val;
            return;
        }
        let off = addr - HOST_BASE;
        if off == SFR_CTRL {
            // RESTART / CLKDIV_RESTART strobes ([11:4]) are self-clearing; only
            // the EN bits ([3:0]) latch.
            self.regs[0] = val & SFR_CTRL_EN_MASK;
            return;
        }
        self.regs[(off / 4) as usize] = val;
    }

    pub fn log_write(&mut self, addr: u32, val: u32, pc: u32, asid: u32) {
        self.wlog.push_back((addr, val, pc, asid));
        if self.wlog.len() > 32 {
            self.wlog.pop_front();
        }
        self.log_access(addr, val, true, pc, asid);
    }

    /// Debug: record an access in the full trace log (no-op unless `trace`).
    pub fn log_access(&mut self, addr: u32, val: u32, is_write: bool, pc: u32, asid: u32) {
        if self.trace && self.alog.len() < 4_000_000 {
            self.alog.push((addr, val, is_write, pc, asid));
        }
    }

    pub fn tick(&mut self, _ns: u64) {
        self.tick_n(1);
    }

    /// `n` back-to-back `tick`s, collapsed. The BIO model advances per tick
    /// *call* rather than per nanosecond, so the SoC's deferred-time batching
    /// hands it the call count and this reproduces the loop exactly.
    pub fn tick_n(&mut self, n: u64) {
        if n == 0 {
            return;
        }
        // FIFO0 (AvTrng): core produces data continuously once kicked
        if self.kicked[0] && self.level[0] < 4 {
            self.level[0] = (self.level[0] as u64 + n).min(4) as u8;
        }
        // TX FIFOs (LED data): the core drains them steadily
        let before = self.drain_ctr;
        // (a >4-billion-call batch cannot happen; clamp so the arithmetic
        // below stays exact rather than silently truncating)
        self.drain_ctr = self.drain_ctr.wrapping_add(n.min(u32::MAX as u64) as u32);
        // number of multiples of 4 crossed by (before, before + n]
        let drains = (self.drain_ctr / 4).wrapping_sub(before / 4);
        if drains != 0 {
            let d = drains.min(u8::MAX as u32) as u8;
            for f in 1..4 {
                self.level[f] = self.level[f].saturating_sub(d);
            }
        }
    }
}

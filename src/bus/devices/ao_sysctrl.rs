//! AO_SYSCTRL @ 0x4006_0000: always-on system controller. Mostly a
//! read-as-written register file (0x00..0x64); special cases:
//! - SFR_PMUSR (0x38) / SFR_PMUFR (0x3c) read 0x1f: all power domains good.
//! - SFR_AOFR (0x40): 10-bit wakeup/event flag register. Bits are set by
//!   hardware sources (e.g. DKPC sets bit3) via `set_flag`; firmware clears
//!   by writing 1 to the bit (write-1-clear).

pub struct AoSysctrl {
    regs: [u32; 26], // 0x00..=0x64, word-indexed
    aofr: u16,       // SFR_AOFR flags, bits[9:0]
}

impl AoSysctrl {
    pub fn new() -> AoSysctrl {
        AoSysctrl { regs: [0; 26], aofr: 0 }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x38 | 0x3c => 0x1f, // SFR_PMUSR / SFR_PMUFR: all power good
            0x40 => self.aofr as u32,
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
        match off {
            0x38 | 0x3c => {} // read-only status
            0x40 => self.aofr &= !(val as u16) & 0x3ff, // SFR_AOFR: write-1-clear
            _ => {
                let idx = (off / 4) as usize;
                if idx < self.regs.len() {
                    self.regs[idx] = val;
                }
            }
        }
    }

    /// Hardware source raises an AO flag (e.g. DKPC event → bit3).
    pub fn set_flag(&mut self, bit: u8) {
        self.aofr |= 1 << (bit & 15);
    }

    pub fn flag(&self, bit: u8) -> bool {
        self.aofr >> (bit & 15) & 1 != 0
    }

    pub fn tick(&mut self, _ns: u64) {}
}

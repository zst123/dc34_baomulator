//! SYSCTRL @ 0x40040000: clock/reset control. Read-as-written with hardware
//! reset values; SFR_CGUSEL0 bit0 must read 1 or the loader dies
//! (research/soc-map.md §7).

pub struct Sysctrl {
    regs: [u32; 64],
    pub reset_request: bool,
}

impl Sysctrl {
    pub fn new() -> Sysctrl {
        let mut regs = [0u32; 64];
        regs[0x10 / 4] = 0x3; // SFR_CGUSEL0: oscillator/PLL select — bit0 must read 1
        regs[0x30 / 4] = 0x1; // SFR_CGUSEL1
        // PLL/clock-divider state as boot1 leaves it (bao1x-hal clocks.rs
        // reads these to compute fclk/perclk; all-zero => m=0 divide-by-zero
        // panic in bao1x-hal-service). vco = 48MHz*n/m = 1392MHz; q0=q1=0;
        // fd=128 => fclk/aclk/hclk/iclk/pclk ~= 701MHz; perclk fd=36 + /2
        // => ~100MHz.
        regs[0xa0 / 4] = (1 << 12) | 29; // SFR_IPCPLLMN: m=1, n=29
        regs[0xa4 / 4] = 0; // SFR_IPCPLLF: fracen=0
        regs[0xa8 / 4] = 0; // SFR_IPCPLLQ: q0=0, q1=0
        for r in 0x14..=0x24 {
            regs[(r / 4) as usize] = 128; // SFR_CGUFD_CFGFDCR_0_4_0..=4
        }
        regs[0x3c / 4] = 36; // SFR_CGUFDPER
        Sysctrl { regs, reset_request: false }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        self.regs.get((off / 4) as usize).copied().unwrap_or(0)
    }

    pub fn write(&mut self, off: u32, val: u32) {
        if off == 0x80 {
            // SFR_RCURST0: 0x55AA = system reset request
            if val == 0x55aa {
                self.reset_request = true;
            }
            return;
        }
        if let Some(r) = self.regs.get_mut((off / 4) as usize) {
            *r = val;
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

//! DUART @ 0x4004_2000: debug UART, betrusted-style. TX is a byte sink:
//! writes to SFR_TXD are returned to the caller via `write_tx` so the SoC
//! can append them to the console. TX is always idle/ready.

pub struct Duart {
    cr: u32,   // SFR_CR (enable)
    etuc: u32, // SFR_ETUC (baud divisor)
}

impl Duart {
    pub fn new() -> Duart {
        Duart { cr: 0, etuc: 0 }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x04 => self.cr,
            // SFR_SR bit0 = txbusy (RO): always 0 (never busy) — the kernel's
            // putc spins `while SR != 0` (research/soc-map.md §4.4).
            0x08 => 0,
            0x0c => self.etuc,
            _ => 0,
        }
    }

    /// Handle a bus write; returns Some(byte) when a TX byte was emitted.
    pub fn write_tx(&mut self, off: u32, val: u32) -> Option<u8> {
        match off {
            0x00 => Some(val as u8), // SFR_TXD
            0x04 => {
                self.cr = val;
                None
            }
            0x0c => {
                self.etuc = val;
                None
            }
            _ => None,
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

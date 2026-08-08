//! IRQARRAY @ 0xe000_4000 + n*0x1000: 16-line event collector.
//! Registers: EV_SOFT 0x00, EV_EDGE_TRIGGERED 0x04, EV_POLARITY 0x08,
//! EV_STATUS 0x0c, EV_PENDING 0x10 (write-1-clear), EV_ENABLE 0x14.
//! A line is "active" when its level equals its EV_POLARITY bit. Level
//! lines (edge bit = 0) make pending follow the active condition; edge
//! lines latch pending on a transition into the active state.

pub struct IrqArray {
    lines: u16,     // raw input line levels
    driven: u16,    // bits actively driven by an SoC device via set_line()
    edge: u16,      // 1 = edge-triggered
    polarity: u16,  // level a line must equal to be active
    pending: u16,
    enable: u16,
}

impl IrqArray {
    pub fn new() -> IrqArray {
        // utra reset: edge/polarity all-ones
        IrqArray { lines: 0, driven: 0, edge: 0xffff, polarity: 0xffff, pending: 0, enable: 0 }
    }

    fn active_mask(&self) -> u16 {
        // bit set where line level == polarity bit
        !(self.lines ^ self.polarity)
    }

    /// Re-apply level-triggered sources to the pending register.
    fn apply_levels(&mut self) {
        let level = !self.edge;
        let active = self.active_mask();
        // pending follows the line: set where active, clear where inactive
        self.pending = (self.pending & !level) | (active & level);
    }

    pub fn set_line(&mut self, bit: u8, level: bool) {
        let m = 1u16 << (bit & 15);
        self.driven |= m;
        let was_active = self.active_mask() & m != 0;
        if level {
            self.lines |= m;
        } else {
            self.lines &= !m;
        }
        let is_active = self.active_mask() & m != 0;
        if self.edge & m != 0 {
            if !was_active && is_active {
                self.pending |= m;
            }
        } else {
            self.apply_levels();
        }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => 0, // EV_SOFT is write-only
            0x04 => self.edge as u32,
            0x08 => self.polarity as u32,
            0x0c => self.active_mask() as u32, // EV_STATUS: raw active lines
            0x10 => self.pending as u32,
            0x14 => self.enable as u32,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00 => {
                self.pending |= val as u16; // EV_SOFT: soft-trigger
            }
            0x04 => {
                self.edge = val as u16;
                self.apply_levels();
            }
            0x08 => {
                self.polarity = val as u16;
                // undriven lines park at the INACTIVE level (a real source
                // holds its output deasserted); only SoC-driven bits keep
                // their device level
                let undriven = !self.driven;
                self.lines = (self.lines & !undriven) | (!self.polarity & undriven);
                self.apply_levels();
            }
            0x10 => {
                self.pending &= !(val as u16); // write-1-clear
                self.apply_levels();
            }
            0x14 => self.enable = val as u16,
            _ => {}
        }
    }

    pub fn irq_pending(&self) -> u32 {
        if self.pending & self.enable != 0 {
            1
        } else {
            0
        }
    }
}

//! IOX @ 0x5012_f000: GPIO expander, 6 ports (A..F) x 16 pins
//! (utra `iox`, research/lcd-buttons.md §3). Pin state per port:
//!   pins = (GPIOOUT & GPIOOE) | (external_inputs & !GPIOOE)
//! External inputs default high (pull-ups). The 2x3 button matrix lives on
//! port F: rows PF6/PF7 (driven by firmware as outputs), cols PF2/PF3/PF4
//! (inputs, pulled up). A pressed button pulls its column low only while
//! its row is being driven low (row-qualified, recomputed on every access).

pub struct Iox {
    afsel: [u32; 12],  // 0x00..0x2c, read-as-written
    intcr: [u32; 8],   // 0x100..0x11c, read-as-written
    intfr: u32,        // 0x120, read-as-written
    out: [u16; 6],     // 0x130 + 4*port
    oe: [u16; 6],      // 0x148 + 4*port
    pu: [u16; 6],      // 0x160 + 4*port
    inputs: [u16; 6],  // external pin levels; reset = all high
    buttons: [[bool; 3]; 2], // [row][col]
}

impl Iox {
    pub const PORT_A: usize = 0;
    pub const PORT_B: usize = 1;
    pub const PORT_C: usize = 2;
    pub const PORT_D: usize = 3;
    pub const PORT_E: usize = 4;
    pub const PORT_F: usize = 5;

    pub fn new() -> Iox {
        Iox {
            afsel: [0; 12],
            intcr: [0; 8],
            intfr: 0,
            // Port C bit4 = OLED power rail, left driven HIGH by boot1 (which
            // we don't emulate): the loader only calls setup_oled_power_pin(),
            // which configures direction/function but never writes GPIOOUT.
            // All later GPIOOUT accesses are read-modify-write (bao1x-hal
            // set_gpio_pin/set_gpio_bank), so the bit persists until
            // Oled128x128::powerdown() clears it.
            //
            // NOTE: peripheral reset is PA6 *active high* on this badge
            // (oem-baosec-lite), so its de-asserted state is the 0 default —
            // nothing to preload. PC6 is SAO_GPIO[1], an input, not the reset.
            out: {
                let mut o = [0u16; 6];
                o[2] = 1 << 4;
                o
            },
            oe: [0; 6],
            pu: [0; 6],
            inputs: [0xffff; 6],
            buttons: [[false; 3]; 2],
        }
    }

    /// Current pin levels for a port, including button-matrix effects.
    fn pin_state(&self, port: usize) -> u16 {
        let mut pins = (self.out[port] & self.oe[port]) | (self.inputs[port] & !self.oe[port]);
        if port == Self::PORT_F {
            // row-qualified button matrix: pressed + row driven low => col low
            for row in 0..2usize {
                let row_bit = 6 + row; // PF6 = row0, PF7 = row1
                let row_driven_low = self.oe[port] >> row_bit & 1 == 1
                    && self.out[port] >> row_bit & 1 == 0;
                if row_driven_low {
                    for col in 0..3usize {
                        if self.buttons[row][col] {
                            pins &= !(1 << (2 + col)); // PF2/PF3/PF4 = cols
                        }
                    }
                }
            }
        }
        pins
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00..=0x2c => self.afsel[(off / 4) as usize],
            0x100..=0x11c => self.intcr[((off - 0x100) / 4) as usize],
            0x120 => self.intfr,
            0x130..=0x144 => self.out[((off - 0x130) / 4) as usize] as u32,
            0x148..=0x15c => self.oe[((off - 0x148) / 4) as usize] as u32,
            0x160..=0x174 => self.pu[((off - 0x160) / 4) as usize] as u32,
            0x178..=0x18c => self.pin_state(((off - 0x178) / 4) as usize) as u32,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00..=0x2c => self.afsel[(off / 4) as usize] = val,
            0x100..=0x11c => self.intcr[((off - 0x100) / 4) as usize] = val,
            0x120 => self.intfr = val,
            0x130..=0x144 => self.out[((off - 0x130) / 4) as usize] = val as u16,
            0x148..=0x15c => self.oe[((off - 0x148) / 4) as usize] = val as u16,
            0x160..=0x174 => self.pu[((off - 0x160) / 4) as usize] = val as u16,
            _ => {}
        }
    }

    /// Drive an external pin level (host-side input model).
    pub fn set_pin(&mut self, port: usize, bit: u8, level: bool) {
        if port < 6 {
            if level {
                self.inputs[port] |= 1 << (bit & 15);
            } else {
                self.inputs[port] &= !(1 << (bit & 15));
            }
        }
    }

    /// Host-side button state for the badge key matrix on port F.
    pub fn set_button_matrix(&mut self, row: u8, col: u8, pressed: bool) {
        if row < 2 && col < 3 {
            self.buttons[row as usize][col as usize] = pressed;
        }
    }

    /// Pins driven as outputs by firmware (used for OLED C/D = PC2 etc.).
    pub fn port_out(&self, port: usize) -> u16 {
        if port < 6 {
            self.out[port] & self.oe[port]
        } else {
            0
        }
    }

    /// Raw GPIOOUT latch, ignoring the output-enable mask. Used for pins whose
    /// level is meaningful before the firmware (re)configures their direction
    /// — e.g. the OLED power/reset rails held over from boot1.
    pub fn port_out_raw(&self, port: usize) -> u16 {
        if port < 6 { self.out[port] } else { 0 }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

//! USB device controller (UDC) @ 0x5020_0000, minimal "unplugged" model.
//! Just enough for usb-bao1x to boot and idle (kernel-side.md §7):
//! - USBCMD @0x420 SOFT_RESET (bit1): write sets, self-clears (reset done)
//! - CMDCTRL @0x478 ACTIVE (bit0): command written → auto-clears (done),
//!   STATUS reads 0 (success)
//! - EPRUNNING @0x464 = 0, PORTSC @0x430 = 0 (no connection)
//! - all other registers read-as-written

pub struct Udc {
    regs: Vec<u32>, // 0x5020_0000 .. 0x5021_0000
}

impl Udc {
    pub fn new() -> Udc {
        Udc { regs: vec![0; 0x1000 / 4] }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        let idx = (off / 4) as usize;
        if idx >= self.regs.len() {
            return 0;
        }
        match off {
            0x420 => self.regs[idx] & !0x2, // SOFT_RESET self-clears
            0x478 => self.regs[idx] & !0x1, // CMDCTRL.ACTIVE auto-clears
            0x464 => 0,                     // EPRUNNING: nothing running
            0x430 => 0,                     // PORTSC: unplugged
            0x460 => 0,                     // STATUS (cmd status: success)
            _ => self.regs[idx],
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

//! UDMA_CTRL @ 0x5010_0000: UDMA global control. Trivial read-as-written:
//! REG_CG 0x00 (per-peripheral clock gate), REG_CFG_EVT 0x04, REG_RST 0x08.

pub struct UdmaCtrl {
    cg: u32,
    cfg_evt: u32,
    rst: u32,
}

impl UdmaCtrl {
    pub fn new() -> UdmaCtrl {
        UdmaCtrl { cg: 0, cfg_evt: 0, rst: 0 }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.cg,
            0x04 => self.cfg_evt,
            0x08 => self.rst,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00 => self.cg = val,
            0x04 => self.cfg_evt = val,
            0x08 => self.rst = val,
            _ => {}
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

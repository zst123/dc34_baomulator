//! COREUSER @ 0xe000_2000: per-process user-value lookup unit. Simplified
//! model: STATUS (0x04) reads 0 (no process lookup), everything else is
//! read-as-written. Offsets per utra `coreuser`: CONTROL 0x00, STATUS 0x04,
//! MAP_LO 0x08, MAP_HI 0x0c, USERVALUE 0x10, PROTECT 0x14.

pub struct Coreuser {
    control: u32,
    map_lo: u32,
    map_hi: u32,
    uservalue: u32,
    protect: u32,
}

impl Coreuser {
    pub fn new() -> Coreuser {
        Coreuser { control: 0, map_lo: 0, map_hi: 0, uservalue: 0, protect: 0 }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.control,
            0x04 => 0, // STATUS: current user value (no process model)
            0x08 => self.map_lo,
            0x0c => self.map_hi,
            0x10 => self.uservalue,
            0x14 => self.protect,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00 => self.control = val,
            0x08 => self.map_lo = val,
            0x0c => self.map_hi = val,
            0x10 => self.uservalue = val,
            0x14 => self.protect = val,
            _ => {}
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

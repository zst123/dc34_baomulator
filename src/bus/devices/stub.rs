//! Stub device: swallows writes, returns 0, and logs accesses into a small
//! ring buffer so the host JS can show what the firmware poked. Used for
//! peripherals we have not modeled yet.

use super::Device;

pub struct Stub {
    base: u32,
    size: u32,
    pub name: &'static str,
    pub log: Vec<(u32, bool, u32)>, // (offset, is_write, value), capped
}

impl Stub {
    pub fn new(base: u32, size: u32, name: &'static str) -> Stub {
        Stub { base, size, name, log: Vec::new() }
    }

    fn record(&mut self, offset: u32, is_write: bool, val: u32) {
        if self.log.len() < 256 {
            self.log.push((offset, is_write, val));
        }
    }

    pub fn take_log(&mut self) -> Vec<(u32, bool, u32)> {
        core::mem::take(&mut self.log)
    }
}

impl Device for Stub {
    fn base(&self) -> u32 {
        self.base
    }
    fn size(&self) -> u32 {
        self.size
    }
    fn read(&mut self, offset: u32) -> u32 {
        self.record(offset, false, 0);
        0
    }
    fn write(&mut self, offset: u32, val: u32) {
        self.record(offset, true, val);
    }
    fn tick(&mut self, _ns: u64) {}
}

//! MAILBOX @ 0xe001_8000: inter-core mailbox. Inert model: the peer never
//! sends words (RDATA/STATUS read 0), so only the EV_PENDING/EV_ENABLE
//! plumbing is live. Offsets per utra `mailbox`: WDATA 0x00, RDATA 0x04,
//! EV_STATUS 0x08, EV_PENDING 0x0c, EV_ENABLE 0x10, STATUS 0x14,
//! CONTROL 0x18, DONE 0x1c, LOOPBACK 0x20.

pub struct Mailbox {
    wdata: u32,
    ev_pending: u32,
    ev_enable: u32,
    control: u32,
    done: u32,
    loopback: u32,
}

impl Mailbox {
    pub fn new() -> Mailbox {
        Mailbox { wdata: 0, ev_pending: 0, ev_enable: 0, control: 0, done: 0, loopback: 0 }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.wdata,
            0x04 => 0,              // RDATA: no words available
            0x08 => self.ev_pending, // EV_STATUS: raw line = latched pending here
            0x0c => self.ev_pending,
            0x10 => self.ev_enable,
            0x14 => 0,              // STATUS: rx/tx word counts all zero
            0x18 => self.control,
            0x1c => self.done,
            0x20 => self.loopback,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00 => self.wdata = val,
            0x0c => self.ev_pending &= !val & 0xf, // write-1-clear
            0x10 => self.ev_enable = val & 0xf,
            0x18 => self.control = val,
            0x1c => self.done = val,
            0x20 => self.loopback = val,
            _ => {}
        }
    }

    pub fn irq_pending(&self) -> u32 {
        if self.ev_pending & self.ev_enable != 0 {
            1 << 22
        } else {
            0
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

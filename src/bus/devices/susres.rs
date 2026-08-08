//! SUSRES @ 0xe000_1000: suspend/resume timer. TIME (0x0c/0x10) mirrors a
//! free-running microsecond counter (like d11ctime). CONTROL bit0 = PAUSE
//! stops the counter and STATUS bit0 = PAUSED acknowledges it; CONTROL bit1
//! = LOAD reloads the counter from RESUME_TIME. INTERRUPT (0x1c) write-1 sets
//! the soft-int pending bit; EV_PENDING is write-1-clear. Offsets per utra
//! `susres`.
//!
//! The PAUSE/PAUSED handshake is load-bearing: bao1x-hal `clocks.rs` wfi()
//! does `wfo(CONTROL_PAUSE, 1); while rf(STATUS_PAUSED) == 0 {}` before
//! entering WFI, so a STATUS that never reports paused hangs the hal-service
//! susres thread on the first `susres.initiate_suspend()` (the dc34-console
//! power manager's idle path).

pub struct Susres {
    control: u32,
    resume_time: u64,
    time_us: u64,
    ns_acc: u64,
    state: u32,
    ev_pending: u32,
    ev_enable: u32,
}

impl Susres {
    pub fn new() -> Susres {
        Susres {
            control: 0,
            resume_time: 0,
            time_us: 0,
            ns_acc: 0,
            state: 0,
            ev_pending: 0,
            ev_enable: 0,
        }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.control,
            0x04 => (self.resume_time >> 32) as u32,
            0x08 => self.resume_time as u32,
            0x0c => (self.time_us >> 32) as u32, // TIME1
            0x10 => self.time_us as u32,         // TIME0
            0x14 => self.control & 1,            // STATUS.PAUSED acks CONTROL.PAUSE
            0x18 => self.state,
            0x1c => 0,                           // INTERRUPT is write-only
            0x20 => self.ev_pending & 1,         // EV_STATUS: raw soft-int line
            0x24 => self.ev_pending,
            0x28 => self.ev_enable,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00 => {
                self.control = val;
                if val & 2 != 0 {
                    // CONTROL.LOAD: reload the counter from RESUME_TIME
                    self.time_us = self.resume_time;
                    self.ns_acc = 0;
                }
            }
            0x04 => self.resume_time = (self.resume_time & 0xffff_ffff) | (val as u64) << 32,
            0x08 => self.resume_time = (self.resume_time & !0xffff_ffffu64) | val as u64,
            0x18 => self.state = val,
            0x1c => {
                if val & 1 != 0 {
                    self.ev_pending |= 1; // soft interrupt
                }
            }
            0x24 => self.ev_pending &= !val, // write-1-clear
            0x28 => self.ev_enable = val & 1,
            _ => {}
        }
    }

    pub fn tick(&mut self, ns: u64) {
        if self.control & 1 != 0 {
            return; // paused: the counter (and hence system time) is frozen
        }
        self.ns_acc += ns;
        let us = self.ns_acc / 1_000;
        self.ns_acc %= 1_000;
        self.time_us = self.time_us.wrapping_add(us);
    }

    pub fn irq_pending(&self) -> u32 {
        if self.ev_pending & self.ev_enable & 1 != 0 {
            1 << 21
        } else {
            0
        }
    }
}

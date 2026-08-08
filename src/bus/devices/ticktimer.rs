//! TICKTIMER @ 0xe001_b000: 64-bit free-running millisecond counter with a
//! 64-bit alarm compare. Betrusted-style msleep timer.
//! Register offsets (utra `ticktimer`): CONTROL 0x00, TIME1 0x04, TIME0 0x08,
//! MSLEEP_TARGET1 0x0c, MSLEEP_TARGET0 0x10, EV_STATUS 0x14, EV_PENDING 0x18,
//! EV_ENABLE 0x1c, CLOCKS_PER_TICK 0x20.

pub struct TickTimer {
    /// free-running time in ms ticks
    time: u64,
    /// sub-millisecond nanosecond accumulator
    ns_acc: u64,
    /// 64-bit alarm target (ms)
    target: u64,
    ev_pending: u32,
    ev_enable: u32,
    control: u32,
}

const NS_PER_TICK: u64 = 1_000_000; // 1 tick = 1 ms

impl TickTimer {
    pub fn new() -> TickTimer {
        TickTimer { time: 0, ns_acc: 0, target: 0, ev_pending: 0, ev_enable: 0, control: 0 }
    }

    fn alarm_active(&self) -> bool {
        self.time >= self.target
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.control,
            0x04 => (self.time >> 32) as u32,
            0x08 => self.time as u32,
            0x0c => (self.target >> 32) as u32,
            0x10 => self.target as u32,
            0x14 => self.alarm_active() as u32, // EV_STATUS: raw line
            0x18 => self.ev_pending,
            0x1c => self.ev_enable,
            0x20 => 100_000,                    // CLOCKS_PER_TICK: 100 MHz perclk / 1 kHz
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00 => {
                self.control = val;
                if val & 1 != 0 {
                    // CONTROL.RESET: restart the counter
                    self.time = 0;
                    self.ns_acc = 0;
                }
            }
            0x0c => self.target = (self.target & 0xffff_ffff) | (val as u64) << 32,
            0x10 => self.target = (self.target & !0xffff_ffffu64) | val as u64,
            0x18 => {
                self.ev_pending &= !val; // write-1-clear
                // level source: re-latch if the condition still holds
                if self.alarm_active() {
                    self.ev_pending |= 1;
                }
            }
            0x1c => self.ev_enable = val & 1,
            _ => {}
        }
    }

    pub fn tick(&mut self, ns: u64) {
        self.ns_acc += ns;
        let ticks = self.ns_acc / NS_PER_TICK;
        self.ns_acc %= NS_PER_TICK;
        if ticks > 0 {
            self.time = self.time.wrapping_add(ticks);
            if self.alarm_active() {
                self.ev_pending |= 1;
            }
        }
    }

    pub fn irq_pending(&self) -> u32 {
        if self.ev_pending & self.ev_enable & 1 != 0 {
            1 << 20
        } else {
            0
        }
    }

    /// Nanoseconds of further `tick` after which `irq_pending` could change;
    /// `u64::MAX` = never (only a register write can move it). Lets the SoC
    /// memoize the aggregate interrupt state (see `Soc::irq_cache`).
    ///
    /// `tick` can only ever *set* EV_PENDING, and only on a millisecond
    /// boundary at which the alarm is active, so the answer is the time to the
    /// boundary that first makes `time >= target` — and, when the alarm is
    /// already active, simply the next boundary (`tick` needs `ticks > 0`).
    pub fn irq_change_dt(&self) -> u64 {
        if self.ev_enable & 1 == 0 || self.ev_pending & 1 != 0 {
            return u64::MAX; // output already pinned for any amount of time
        }
        let ticks_needed = self.target.saturating_sub(self.time).max(1);
        ticks_needed.saturating_mul(NS_PER_TICK).saturating_sub(self.ns_acc)
    }
}

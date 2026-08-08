//! TIMER0 @ 0xe001c000: LiteX-style countdown timer, IRQ bit 30.

pub struct Timer0 {
    pub load: u32,
    pub reload: u32,
    pub en: bool,
    pub value: u32,
    pub ev_pending: bool,
    pub ev_enable: bool,
    ns_acc: u64,
}

impl Timer0 {
    pub fn new() -> Timer0 {
        Timer0 {
            load: 0,
            reload: 0,
            en: false,
            value: 0,
            ev_pending: false,
            ev_enable: false,
            ns_acc: 0,
        }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.load,
            0x04 => self.reload,
            0x08 => self.en as u32,
            0x10 => self.value,
            0x14 => (self.value == 0) as u32, // EV_STATUS
            0x18 => self.ev_pending as u32,
            0x1c => self.ev_enable as u32,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00 => self.load = val,
            0x04 => self.reload = val,
            0x08 => self.en = val & 1 != 0,
            0x0c => self.value = self.load, // UPDATE_VALUE
            0x18 => {
                if val & 1 != 0 {
                    self.ev_pending = false;
                }
            }
            0x1c => self.ev_enable = val & 1 != 0,
            _ => {}
        }
    }

    pub fn tick(&mut self, ns: u64) {
        // TIMER0 counts at fclk (700 MHz): 0.7 counts per ns
        if self.en && !self.ev_pending {
            self.ns_acc += ns * 7;
            let counts = self.ns_acc / 10;
            self.ns_acc %= 10;
            if counts == 0 {
                return;
            }
            if (self.value as u64) <= counts {
                self.ev_pending = true;
                self.value = self.reload;
                self.ns_acc = 0;
            } else {
                self.value -= counts as u32;
            }
        }
    }

    pub fn irq_pending(&self) -> u32 {
        if self.ev_pending && self.ev_enable {
            1 << 30
        } else {
            0
        }
    }

    /// Nanoseconds of further `tick` after which `irq_pending` could change;
    /// `u64::MAX` = never (only a register write can move it). Lets the SoC
    /// memoize the aggregate interrupt state (see `Soc::irq_cache`).
    ///
    /// `tick` only ever *sets* EV_PENDING, and only once `counts` — the fclk
    /// counts accrued in `tick`, `(ns_acc + ns*7)/10` — reaches the current
    /// value (with `counts > 0` required, so a `value` of 0 still needs one
    /// count).
    pub fn irq_change_dt(&self) -> u64 {
        if !self.ev_enable || self.ev_pending || !self.en {
            return u64::MAX; // output already pinned for any amount of time
        }
        let need_acc = (self.value as u64).max(1).saturating_mul(10);
        (need_acc.saturating_sub(self.ns_acc) + 6) / 7
    }
}

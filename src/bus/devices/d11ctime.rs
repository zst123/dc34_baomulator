//! D11CTIME @ 0xe000_0000: free-running wall clock for the D11c core.
//! CONTROL_COUNT (0x00) counts microseconds; HEARTBEAT (0x04) bit0 toggles
//! every ~500 ms so firmware can see the clock block is alive.

pub struct D11cTime {
    count_us: u64,
    ns_acc: u64,
    hb_acc: u64,
    heartbeat: u32,
}

const HEARTBEAT_PERIOD_NS: u64 = 500_000_000;

impl D11cTime {
    pub fn new() -> D11cTime {
        D11cTime { count_us: 0, ns_acc: 0, hb_acc: 0, heartbeat: 0 }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.count_us as u32, // CONTROL_COUNT
            0x04 => self.heartbeat,       // HEARTBEAT
            _ => 0,
        }
    }

    pub fn write(&mut self, _off: u32, _val: u32) {
        // counters are read-only from the bus
    }

    pub fn tick(&mut self, ns: u64) {
        self.ns_acc += ns;
        let us = self.ns_acc / 1_000;
        self.ns_acc %= 1_000;
        self.count_us = self.count_us.wrapping_add(us);
        self.hb_acc += ns;
        while self.hb_acc >= HEARTBEAT_PERIOD_NS {
            self.hb_acc -= HEARTBEAT_PERIOD_NS;
            self.heartbeat ^= 1;
        }
    }
}

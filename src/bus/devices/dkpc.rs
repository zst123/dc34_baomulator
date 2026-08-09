//! DKPC @ 0x4006_4000: keypad matrix controller (see research/lcd-buttons.md
//! §2.4). 2x3 badge matrix on a 4x4-capable scan unit; node = row*4 + col,
//! so badge keys map to nodes {0,1,2,4,5,6} = {Down,Select,Up,Right,Left,
//! Center}. SR0 bits[15:0] are debounced node state (0 = pressed); event
//! FIFO entries are {ms_timestamp[15:0]<<16, code} with code = 0x10+node on
//! press, node on release. The SoC routes our irq edge to AO_SYSCTRL bit3.

use std::collections::VecDeque;

const FIFO_CAP: usize = 8;

pub struct Dkpc {
    cfg0: u32,
    cfg1: u32,
    cfg2: u32,
    cfg3: u32,
    cfg4: u32,
    /// debounced node state, bits[15:0]; 0 = pressed. Reset: nothing pressed.
    nodes: u16,
    fifo: VecDeque<u32>,
    /// edge flag consumed by the SoC to raise AO_SYSCTRL SFR_AOFR bit3
    irq_edge: bool,
    /// debug counters
    pub push_count: u32,
    pub pop_count: u32,
    pub irq_count: u32,
}

impl Dkpc {
    pub fn new() -> Dkpc {
        Dkpc {
            cfg0: 0,
            cfg1: 0,
            cfg2: 0,
            cfg3: 0,
            cfg4: 0,
            nodes: 0xffff,
            fifo: VecDeque::new(),
            irq_edge: false,
            push_count: 0,
            pop_count: 0,
            irq_count: 0,
        }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            0x00 => self.cfg0,
            0x04 => self.cfg1,
            0x08 => self.cfg2,
            0x0c => self.cfg3,
            // SFR_SR0: bits[15:0] node state (0=pressed); bits[19:16] raw KPI
            // inputs — model them high (pulled up) like the node lines.
            0x10 => (self.nodes as u32) | 0xf_0000,
            0x14 => (self.fifo.is_empty() as u32) ^ 1, // SFR_SR1 bit0: FIFO non-empty
            0x20..=0x3c => {
                if off == 0x30 {
                    self.cfg4 // SFR_CFG4 lives in the FIFO window per utra
                } else {
                    let v = self.fifo.pop_front().unwrap_or(0);
                    if v != 0 || self.pop_count > 0 || !self.fifo.is_empty() {
                        self.pop_count += 1;
                    }
                    v
                }
            }
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            0x00 => self.cfg0 = val,
            0x04 => self.cfg1 = val,
            0x08 => self.cfg2 = val,
            0x0c => self.cfg3 = val,
            0x30 => self.cfg4 = val,
            _ => {}
        }
    }

    /// Host input injection: a key was pressed or released.
    pub fn key_event(&mut self, node: u8, pressed: bool, now_ms: u32) {
        let m = 1u16 << (node & 15);
        if pressed {
            self.nodes &= !m; // 0 = pressed
        } else {
            self.nodes |= m;
        }
        let code = if pressed { 0x10 + node as u32 } else { node as u32 };
        let entry = (now_ms & 0xffff) << 16 | code;
        if self.fifo.len() >= FIFO_CAP {
            self.fifo.pop_front(); // drop oldest
        }
        self.fifo.push_back(entry);
        self.irq_edge = true;
        self.push_count += 1;
        self.irq_count += 1;
    }

    /// True while `node` is held down (the matrix stores 0 = pressed).
    pub fn node_pressed(&self, node: u8) -> bool {
        self.nodes & (1u16 << (node & 15)) == 0
    }

    /// Consume the one-shot irq edge (Soc calls this every sync).
    pub fn take_irq(&mut self) -> bool {
        core::mem::take(&mut self.irq_edge)
    }

    /// Level view of the interrupt source: event FIFO non-empty.
    pub fn irq_level(&self) -> bool {
        !self.fifo.is_empty()
    }

    pub fn tick(&mut self, _ns: u64) {}
}

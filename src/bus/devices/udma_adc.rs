//! UDMA ADC @ 0x5011_4000: minimal model. dc34-console's power thread does
//! `adc.read_raw` which RX-DMAs a sample and busy-spins with no timeout
//! (kernel-side.md §12) — RX must complete (EN/SADDR/SIZE clear) and the
//! sample value must be plausible (battery voltage, not 0 or 0xffffffff).

pub const REG_RX_SADDR: u32 = 0x00;
pub const REG_RX_SIZE: u32 = 0x04;
pub const REG_RX_CFG: u32 = 0x08;
pub const REG_CMD_SADDR: u32 = 0x20;
pub const REG_CMD_SIZE: u32 = 0x24;
pub const REG_CMD_CFG: u32 = 0x28;
pub const REG_STATUS: u32 = 0x30;

pub struct UdmaAdc {
    /// R_BUSY: set when a conversion is armed, reported once on the next
    /// REG_STATUS read, then cleared
    pub r_busy: bool,
    pub rx_saddr: u32,
    pub rx_size: u32,
    pub rx_cfg: u32,
    pub cmd_saddr: u32,
    pub cmd_size: u32,
    pub cmd_cfg: u32,
}

impl UdmaAdc {
    pub fn new() -> UdmaAdc {
        UdmaAdc { r_busy: false, rx_saddr: 0, rx_size: 0, rx_cfg: 0, cmd_saddr: 0, cmd_size: 0, cmd_cfg: 0 }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            REG_RX_SADDR => self.rx_saddr,
            REG_RX_SIZE => self.rx_size,
            REG_RX_CFG => self.rx_cfg,
            REG_CMD_SADDR => self.cmd_saddr,
            REG_CMD_SIZE => self.cmd_size,
            REG_CMD_CFG => self.cmd_cfg,
            REG_STATUS => {
                let b = self.r_busy as u32;
                self.r_busy = false;
                b
            }
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            REG_RX_SADDR => self.rx_saddr = val,
            REG_RX_SIZE => self.rx_size = val,
            REG_RX_CFG => self.rx_cfg = val,
            REG_CMD_SADDR => self.cmd_saddr = val,
            REG_CMD_SIZE => self.cmd_size = val,
            REG_CMD_CFG => self.cmd_cfg = val,
            _ => {}
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

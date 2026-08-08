//! UDMA I2C controller @ 0x5010_9000 (+3 more channels), minimal model.
//! The camera (GC2145) and accelerometer (LIS2DH12) drivers spin
//! `REG_STATUS.R_BUSY == 0 || REG_CMD_SIZE != 0` with NO timeout
//! (kernel-side.md §9/§13) — so transactions must complete: CFG.EN and
//! CMD_SIZE self-clear after a transfer, R_BUSY reads 0. NAK is tolerated
//! by the drivers, so we always NAK (no devices modeled).

pub const REG_RX_SADDR: u32 = 0x00;
pub const REG_RX_SIZE: u32 = 0x04;
pub const REG_RX_CFG: u32 = 0x08;
pub const REG_TX_SADDR: u32 = 0x10;
pub const REG_TX_SIZE: u32 = 0x14;
pub const REG_TX_CFG: u32 = 0x18;
pub const REG_CMD_SADDR: u32 = 0x20;
pub const REG_CMD_SIZE: u32 = 0x24;
pub const REG_CMD_CFG: u32 = 0x28;
pub const REG_STATUS: u32 = 0x30;
pub const REG_SETUP: u32 = 0x34;

pub struct UdmaI2c {
    /// R_BUSY: set when a transfer is armed, reported once on the next
    /// REG_STATUS read, then cleared (drivers wait for both busy==1 and
    /// busy==0 in no-timeout spins)
    pub r_busy: bool,
    pub channel: u8,
    pub rx_saddr: u32,
    pub rx_size: u32,
    pub rx_cfg: u32,
    pub tx_saddr: u32,
    pub tx_size: u32,
    pub tx_cfg: u32,
    pub cmd_saddr: u32,
    pub cmd_size: u32,
    pub cmd_cfg: u32,
    pub setup: u32,
}

impl UdmaI2c {
    pub fn new(channel: u8) -> UdmaI2c {
        UdmaI2c {
            r_busy: false,
            channel,
            rx_saddr: 0,
            rx_size: 0,
            rx_cfg: 0,
            tx_saddr: 0,
            tx_size: 0,
            tx_cfg: 0,
            cmd_saddr: 0,
            cmd_size: 0,
            cmd_cfg: 0,
            setup: 0,
        }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            REG_RX_SADDR => self.rx_saddr,
            REG_RX_SIZE => self.rx_size,
            REG_RX_CFG => self.rx_cfg,
            REG_TX_SADDR => self.tx_saddr,
            REG_TX_SIZE => self.tx_size,
            REG_TX_CFG => self.tx_cfg,
            REG_CMD_SADDR => self.cmd_saddr,
            REG_CMD_SIZE => self.cmd_size,
            REG_CMD_CFG => self.cmd_cfg,
            REG_STATUS => {
                // R_BUSY: report in-flight once, then idle (transfers
                // complete synchronously in this model); error/NAK = 0
                let b = self.r_busy as u32;
                self.r_busy = false;
                b
            }
            REG_SETUP => self.setup,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) {
        match off {
            REG_RX_SADDR => self.rx_saddr = val,
            REG_RX_SIZE => self.rx_size = val,
            REG_RX_CFG => self.rx_cfg = val,
            REG_TX_SADDR => self.tx_saddr = val,
            REG_TX_SIZE => self.tx_size = val,
            REG_TX_CFG => self.tx_cfg = val,
            REG_CMD_SADDR => self.cmd_saddr = val,
            REG_CMD_SIZE => self.cmd_size = val,
            REG_CMD_CFG => self.cmd_cfg = val,
            REG_SETUP => self.setup = val,
            _ => {}
        }
    }

    /// Called by the SoC after any write: complete all armed channels.
    pub fn complete(&mut self) {
        if self.rx_cfg & 0x10 != 0 || self.tx_cfg & 0x10 != 0 || self.cmd_cfg & 0x10 != 0 {
            self.r_busy = true;
        }
        if self.rx_cfg & 0x10 != 0 {
            self.rx_cfg &= !0x10;
            self.rx_saddr = 0;
            self.rx_size = 0;
        }
        if self.tx_cfg & 0x10 != 0 {
            self.tx_cfg &= !0x10;
            self.tx_saddr = 0;
            self.tx_size = 0;
        }
        if self.cmd_cfg & 0x10 != 0 {
            self.cmd_cfg &= !0x10;
            self.cmd_saddr = 0;
            self.cmd_size = 0;
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

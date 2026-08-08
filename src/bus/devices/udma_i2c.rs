//! UDMA I2C controller @ 0x5010_9000 (+3 more channels), minimal model.
//! The camera (GC2145) and accelerometer (LIS2DH12) drivers spin
//! `REG_STATUS.R_BUSY == 0 || REG_CMD_SIZE != 0` with NO timeout
//! (kernel-side.md §9/§13) — so transactions must complete: CFG.EN and
//! CMD_SIZE self-clear after a transfer, R_BUSY reads 0.
//!
//! Bus traffic itself is modelled only far enough to answer the **GC2145
//! camera** (device 0x3C). The driver builds a command-word stream in IFRAM
//! and hands it to the "custom" uDMA channel; `exec` walks that stream, and
//! for read commands addressed to 0x3C it deposits response bytes into the
//! armed RX buffer. Every other device is still left silent (nothing written
//! to RX), which is what the drivers already tolerate.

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

/// 7-bit I2C address of the GC2145 camera (`GC2145_DEV`, bao1x-hal
/// `gc2145/gc2145.rs`).
pub const GC2145_DEV: u8 = 0x3C;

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
    /// Descriptors latched when a bank was armed. The driver arms RX/TX
    /// *before* the command stream, and arming clears the live registers
    /// (drivers poll SADDR==0 for completion), so the addresses have to be
    /// kept aside for `exec`.
    arm_rx: (u32, u32),
    arm_tx: (u32, u32),
    arm_cmd: (u32, u32),
    /// a command stream was armed and has not been walked yet
    cmd_ready: bool,
    /// GC2145 register file: last value written, seeded with the identity
    /// registers. The chip is banked (0xFE selects the page) but nothing the
    /// firmware reads back is bank-dependent, so one flat file is enough.
    cam_regs: [u8; 256],
    /// number of GC2145 register reads served (test/debug visibility)
    pub cam_reads: u32,
}

impl UdmaI2c {
    pub fn new(channel: u8) -> UdmaI2c {
        let mut cam_regs = [0u8; 256];
        // GC2145_PIDH/GC2145_PIDL = 0x2155, GC2145_I2C_ID = 0x78
        cam_regs[0xF0] = 0x21;
        cam_regs[0xF1] = 0x55;
        cam_regs[0xFB] = 0x78;
        // GC2145_REG_OUTPUT_FMT power-on default (YCbYCr bits get RMW'd by init)
        cam_regs[0x84] = 0x02;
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
            arm_rx: (0, 0),
            arm_tx: (0, 0),
            arm_cmd: (0, 0),
            cmd_ready: false,
            cam_regs,
            cam_reads: 0,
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
            self.arm_rx = (self.rx_saddr, self.rx_size);
            self.rx_cfg &= !0x10;
            self.rx_saddr = 0;
            self.rx_size = 0;
        }
        if self.tx_cfg & 0x10 != 0 {
            self.arm_tx = (self.tx_saddr, self.tx_size);
            self.tx_cfg &= !0x10;
            self.tx_saddr = 0;
            self.tx_size = 0;
        }
        if self.cmd_cfg & 0x10 != 0 {
            self.arm_cmd = (self.cmd_saddr, self.cmd_size);
            self.cmd_ready = true;
            self.cmd_cfg &= !0x10;
            self.cmd_saddr = 0;
            self.cmd_size = 0;
        }
    }

    /// Take a pending command stream descriptor, if any: (cmd base, cmd bytes,
    /// rx base, rx bytes, tx base, tx bytes).
    pub fn take_pending(&mut self) -> Option<(u32, u32, u32, u32, u32, u32)> {
        if !self.cmd_ready {
            return None;
        }
        self.cmd_ready = false;
        let (cb, cs) = self.arm_cmd;
        let (rb, rs) = self.arm_rx;
        let (tb, ts) = self.arm_tx;
        self.arm_rx = (0, 0);
        self.arm_tx = (0, 0);
        Some((cb, cs, rb, rs, tb, ts))
    }

    /// A register write seen on the wire for `dev`.
    pub fn dev_write(&mut self, dev: u8, reg: u8, val: u8) {
        if dev == GC2145_DEV {
            self.cam_regs[reg as usize] = val;
        }
    }

    /// The byte `dev` drives for `reg`, or `None` if nothing answers at that
    /// address (bus stays silent, exactly as before this model existed).
    pub fn dev_read(&mut self, dev: u8, reg: u8) -> Option<u8> {
        if dev == GC2145_DEV {
            self.cam_reads = self.cam_reads.wrapping_add(1);
            Some(self.cam_regs[reg as usize])
        } else {
            None
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

//! UDMA SPIM register state. Transaction execution lives in soc.rs (needs
//! access to memory + attached SPI devices); this is the dumb register file.
//! Layout per utralib udma_spim_0 (RX/TX/CMD banks of SADDR/SIZE/CFG).

pub const FLASH_DEV: u8 = 0;
pub const OLED_DEV: u8 = 1;
pub const SPIRAM_DEV: u8 = 2;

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

pub const CFG_EN: u32 = 1 << 4;

pub struct Spim {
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
    /// device selected by soc for this channel's transfers
    pub dev: u8,
    /// chip-select asserted (via SOT opcode), and which CS number
    pub cs_asserted: bool,
    pub cs_num: u8,
    /// uDMA command-stream execution state: byte offset of the next op to
    /// execute (the stream SUSPENDS at TX_DATA/RX_DATA/FULL_DUPL until the
    /// corresponding channel is armed, like the real clocked engine), plus
    /// RPT loop state.
    pub cmd_pos: usize,
    pub rpt_count: u32,
    pub rpt_start: usize,
}

impl Spim {
    pub fn new(channel: u8) -> Spim {
        Spim {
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
            dev: FLASH_DEV,
            cs_asserted: false,
            cs_num: 0,
            cmd_pos: 0,
            rpt_count: 0,
            rpt_start: 0,
        }
    }

    pub fn set_spi_device(&mut self, dev: u8) {
        self.dev = dev;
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
            REG_STATUS => 0,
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
            REG_CMD_CFG => {
                // arming a (new) command stream starts execution from op 0
                if val & CFG_EN != 0 {
                    self.cmd_pos = 0;
                    self.rpt_count = 0;
                    self.rpt_start = 0;
                }
                self.cmd_cfg = val;
            }
            _ => {}
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

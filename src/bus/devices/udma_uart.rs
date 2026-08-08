//! UDMA UART register state; TX/RX DMA execution lives in soc.rs.
//! Layout per utralib udma_uart_0.

pub const REG_RX_SADDR: u32 = 0x00;
pub const REG_RX_SIZE: u32 = 0x04;
pub const REG_RX_CFG: u32 = 0x08;
pub const REG_TX_SADDR: u32 = 0x10;
pub const REG_TX_SIZE: u32 = 0x14;
pub const REG_TX_CFG: u32 = 0x18;
pub const REG_STATUS: u32 = 0x20;
pub const REG_UART_SETUP: u32 = 0x24;
pub const REG_ERROR: u32 = 0x28;
pub const REG_IRQ_EN: u32 = 0x2c;
pub const REG_VALID: u32 = 0x30;
pub const REG_DATA: u32 = 0x34;

pub const CFG_EN: u32 = 1 << 4;

pub struct UdmaUart {
    pub channel: u8,
    pub rx_saddr: u32,
    pub rx_size: u32,
    pub rx_cfg: u32,
    pub tx_saddr: u32,
    pub tx_size: u32,
    pub tx_cfg: u32,
    pub setup: u32,
    pub irq_en: u32,
    /// RX bytes queued by the host (serial input)
    pub rx_queue: Vec<u8>,
}

impl UdmaUart {
    pub fn new(channel: u8) -> UdmaUart {
        UdmaUart {
            channel,
            rx_saddr: 0,
            rx_size: 0,
            rx_cfg: 0,
            tx_saddr: 0,
            tx_size: 0,
            tx_cfg: 0,
            setup: 0,
            irq_en: 0,
            rx_queue: Vec::new(),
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
            REG_STATUS => 0,
            REG_UART_SETUP => self.setup,
            REG_ERROR => 0,
            REG_IRQ_EN => self.irq_en,
            REG_VALID => !self.rx_queue.is_empty() as u32,
            REG_DATA => {
                if self.rx_queue.is_empty() {
                    0
                } else {
                    self.rx_queue.remove(0) as u32
                }
            }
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
            REG_UART_SETUP => self.setup = val,
            REG_IRQ_EN => self.irq_en = val,
            _ => {}
        }
    }

    pub fn tick(&mut self, _ns: u64) {}
}

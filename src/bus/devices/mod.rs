//! Device models for Baochip-1x peripherals.
//! Register layouts come from utralib's generated bao1x headers
//! (research/bao1x-utra.rs).

pub mod ao_sysctrl;
pub mod bio;
pub mod combohash;
pub mod coreuser;
pub mod stub;
pub mod d11ctime;
pub mod dkpc;
pub mod duart;
pub mod iox;
pub mod irqarray;
pub mod mailbox;
pub mod sh1107;
pub mod spi_flash;
pub mod spim;
pub mod susres;
pub mod sysctrl;
pub mod ticktimer;
pub mod timer0;
pub mod udc;
pub mod cam_pattern;
pub mod udma_adc;
pub mod udma_cam;
pub mod udma_i2c;
pub mod trng;
pub mod udma_ctrl;
pub mod udma_uart;

/// Common interface for address-mapped devices. Currently used by the
/// generic `Stub`; the SoC fabric calls concrete device types directly.
pub trait Device {
    fn base(&self) -> u32;
    fn size(&self) -> u32;
    fn read(&mut self, offset: u32) -> u32;
    fn write(&mut self, offset: u32, val: u32);
    fn tick(&mut self, ns: u64);
}

impl crate::bus::Machine {}

pub use ao_sysctrl::AoSysctrl;
pub use combohash::ComboHash;
pub use coreuser::Coreuser;
pub use d11ctime::D11cTime;
pub use dkpc::Dkpc;
pub use duart::Duart;
pub use iox::Iox;
pub use irqarray::IrqArray;
pub use mailbox::Mailbox;
pub use sh1107::Sh1107;
pub use spi_flash::{SpiFlash, SpiRam};
pub use spim::{Spim, FLASH_DEV, OLED_DEV, SPIRAM_DEV};
pub use stub::Stub;
pub use susres::Susres;
pub use sysctrl::Sysctrl;
pub use ticktimer::TickTimer;
pub use timer0::Timer0;
pub use udc::Udc;
pub use udma_adc::UdmaAdc;
pub use udma_cam::UdmaCam;
pub use udma_i2c::UdmaI2c;
pub use trng::Trng;
pub use udma_ctrl::UdmaCtrl;
pub use udma_uart::UdmaUart;

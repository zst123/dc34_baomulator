//! GC2145 camera identity over UDMA I2C — KAT for the command-stream model.
//!
//! Replays exactly the transaction bao1x-hal's `I2cDriver::i2c_read_async`
//! builds for `Gc2145::peek(GC2145_PIDH)` (`gc2145/gc2145.rs:290`,
//! `udma/i2c.rs:444`) and checks the byte the model puts in the RX buffer.
//! `read_id` peeks 0xF0 then 0xF1 and expects 0x2155, then 0xFB for the
//! manufacturer id (0x78).

use baomulator::bus::Machine;

const I2C0: u32 = 0x5010_9000;
const REG_RX_SADDR: u32 = 0x00;
const REG_RX_SIZE: u32 = 0x04;
const REG_RX_CFG: u32 = 0x08;
const REG_TX_SADDR: u32 = 0x10;
const REG_TX_SIZE: u32 = 0x14;
const REG_TX_CFG: u32 = 0x18;
const REG_CMD_SADDR: u32 = 0x20;
const REG_CMD_SIZE: u32 = 0x24;
const REG_CMD_CFG: u32 = 0x28;
const CFG_EN: u32 = 0x10;

/// IFRAM0 scratch: command words at +0, rx bytes at +0x800, tx bytes at +0xc00
const CMD: u32 = 0x5000_0000;
const RX: u32 = 0x5000_0800;
const TX: u32 = 0x5000_0c00;

/// Arm RX then the command stream, exactly in the driver's order.
fn read_reg(m: &mut Machine, dev: u8, reg: u8) -> u8 {
    let words: [u32; 8] = [
        0xE000_0000 | 100,                     // Config(divider)
        0x0000_0000,                           // Start
        0x7000_0000 | ((dev as u32) << 1),     // WriteByte(dev << 1) — write mode
        0x7000_0000 | reg as u32,              // WriteByte(reg)
        0x2000_0000,                           // Stop
        0x0000_0000,                           // Start (restart, read mode)
        0x7000_0000 | ((dev as u32) << 1) | 1, // WriteByte(dev << 1 | 1)
        0x6000_0000,                           // RdNack (single byte)
    ];
    for (i, w) in words.iter().enumerate() {
        m.write32_phys(CMD + 4 * i as u32, *w);
    }
    m.write32_phys(RX, 0xdead_beef); // poison, so a silent bus is visible
    m.write32_phys(I2C0 + REG_RX_SADDR, RX);
    m.write32_phys(I2C0 + REG_RX_SIZE, 1);
    m.write32_phys(I2C0 + REG_RX_CFG, CFG_EN);
    m.write32_phys(I2C0 + REG_CMD_SADDR, CMD);
    m.write32_phys(I2C0 + REG_CMD_SIZE, 4 * words.len() as u32);
    m.write32_phys(I2C0 + REG_CMD_CFG, CFG_EN);
    m.read32_phys(RX) as u8
}

fn write_reg(m: &mut Machine, dev: u8, reg: u8, val: u8) {
    let words: [u32; 6] = [
        0xE000_0000 | 100,                 // Config
        0x0000_0000,                       // Start
        0x7000_0000 | ((dev as u32) << 1), // WriteByte(dev << 1)
        0x7000_0000 | reg as u32,          // WriteByte(reg)
        0x8000_0000,                       // Write (one byte from TX)
        0x2000_0000,                       // Stop
    ];
    for (i, w) in words.iter().enumerate() {
        m.write32_phys(CMD + 4 * i as u32, *w);
    }
    m.write32_phys(TX, val as u32);
    m.write32_phys(I2C0 + REG_TX_SADDR, TX);
    m.write32_phys(I2C0 + REG_TX_SIZE, 1);
    m.write32_phys(I2C0 + REG_TX_CFG, CFG_EN);
    m.write32_phys(I2C0 + REG_CMD_SADDR, CMD);
    m.write32_phys(I2C0 + REG_CMD_SIZE, 4 * words.len() as u32);
    m.write32_phys(I2C0 + REG_CMD_CFG, CFG_EN);
}

#[test]
fn gc2145_identity_registers() {
    let mut m = Machine::new();
    // read_id(): PIDH/PIDL are peeked one byte at a time (the chip has no
    // sequential read), then the manufacturer id.
    let pidh = read_reg(&mut m, 0x3C, 0xF0);
    let pidl = read_reg(&mut m, 0x3C, 0xF1);
    let mid = read_reg(&mut m, 0x3C, 0xFB);
    assert_eq!(u16::from_be_bytes([pidh, pidl]), 0x2155, "camera pid");
    assert_eq!(mid, 0x78, "camera mid");
}

#[test]
fn gc2145_register_writes_read_back() {
    let mut m = Machine::new();
    // init() does a read-modify-write of GC2145_REG_OUTPUT_FMT (0x84)
    write_reg(&mut m, 0x3C, 0x84, 0xA2);
    assert_eq!(read_reg(&mut m, 0x3C, 0x84), 0xA2, "output fmt read-back");
    // ...and the identity registers must survive it
    assert_eq!(read_reg(&mut m, 0x3C, 0xF0), 0x21);
}

#[test]
fn other_i2c_devices_stay_silent() {
    let mut m = Machine::new();
    // Nothing else on the bus is modelled: the RX buffer must be left exactly
    // as the driver found it (the accelerometer/PMIC paths depend on this).
    m.write32_phys(RX, 0xdead_beef);
    let v = read_reg(&mut m, 0x18, 0x0F); // LIS2DH12 WHO_AM_I
    assert_eq!(v, 0xef, "non-camera address must not drive the bus");
}

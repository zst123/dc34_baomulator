//! External SPI devices behind UDMA SPIM0: a 16 MiB NOR flash holding the
//! swap partition (also mapped read-only into the XIP aperture at
//! 0x7000_0000) on CS0, and a SPI pseudo-RAM on CS1.
//! Flash JEDEC ID C2 20 18 (Macronix MX25L12833F -> 0x1820c2; matches
//! SPI_FLASH_IDS in libs/bao1x-api/src/lib.rs).

pub const FLASH_SIZE: usize = 8 * 1024 * 1024;
pub const SPIRAM_SIZE: usize = 8 * 1024 * 1024;
const SECTOR: usize = 4096;

/// SPI command interpreter state shared by flash and SPI RAM.
#[derive(Default)]
struct CmdState {
    cmd: u8,
    addr: u32,
    byte_count: usize,
    mode: u8,
    wel: bool, // write enable latch (flash)
}

pub struct SpiFlash {
    pub data: Vec<u8>,
    cmd: CmdState,
}

impl SpiFlash {
    pub fn new() -> SpiFlash {
        SpiFlash { data: vec![0xff; FLASH_SIZE], cmd: CmdState::default() }
    }

    /// Load an image at a flash offset (used to preload swap.uf2 contents).
    pub fn load_image(&mut self, off: u32, bytes: &[u8]) -> bool {
        let off = off as usize;
        if off + bytes.len() > self.data.len() {
            return false;
        }
        self.data[off..off + bytes.len()].copy_from_slice(bytes);
        true
    }

    /// XIP aperture access (read-only).
    pub fn read32(&self, off: u32) -> u32 {
        let o = off as usize;
        if o + 4 > self.data.len() {
            return 0;
        }
        u32::from_le_bytes([self.data[o], self.data[o + 1], self.data[o + 2], self.data[o + 3]])
    }

    pub fn write32(&mut self, _off: u32, _val: u32) {
        // XIP aperture is read-only; programming happens over SPI commands.
    }

    /// CS asserted: start of a new SPI transaction. The write-enable latch
    /// (WEL) is a device-level state and survives CS cycles.
    pub fn cs_start(&mut self) {
        let wel = self.cmd.wel;
        self.cmd = CmdState::default();
        self.cmd.wel = wel;
    }

    /// One SPI byte clocked out to the flash; returns the flash's response.
    /// `tx` = host transmitting (cmd/addr/dummy/program clocks); `!tx` = host
    /// receiving. Read data is only emitted on !tx clocks, and tx clocks in
    /// read-data state (the dummy window between address and data) do NOT
    /// advance the read address — matching real flash dummy-cycle behavior.
    pub fn xfer(&mut self, out: u8, tx: bool) -> u8 {
        let c = &mut self.cmd;
        if c.byte_count == 0 {
            c.cmd = out;
            c.byte_count = 1;
            c.mode = match out {
                0x9f | 0xaf => 2, // JEDEC ID (0xaf = QPI-mode RDID, Macronix)
                0x03 | 0x0b | 0xeb => 1, // read / fast read / quad read
                0x02 => 1,        // page program
                0x20 | 0xd8 => 1, // sector erase (4 KiB) / block erase (64 KiB)
                0x35 => 6,        // enter QPI mode (no response; byte iface is transparent)
                0xf5 => 6,        // exit QPI mode
                0x06 => 3,        // write enable
                0x04 => 4,        // write disable
                0x05 => 5,        // read status
                _ => 6,           // unknown: eat bytes
            };
            // WREN/WRDI take effect on the command byte itself
            match out {
                0x06 => c.wel = true,
                0x04 => c.wel = false,
                _ => {}
            }
            return 0xff;
        }
        c.byte_count += 1;
        match c.mode {
            1 => {
                // 3-byte address phase
                c.addr = (c.addr << 8) | out as u32;
                if c.byte_count == 4 {
                    match c.cmd {
                        0x03 | 0x0b | 0xeb => c.mode = 2,
                        0x02 => c.mode = 7,
                        0x20 | 0xd8 => {
                            if c.wel {
                                let span = if c.cmd == 0xd8 { 65536 } else { SECTOR };
                                let base = (c.addr as usize) & !(span - 1);
                                let end = (base + span).min(self.data.len());
                                for b in &mut self.data[base..end] {
                                    *b = 0xff;
                                }
                            }
                            c.mode = 6;
                        }
                        _ => c.mode = 6,
                    }
                }
                0xff
            }
            2 => {
                if tx {
                    // dummy window: host still driving, no data emitted,
                    // read address does not advance
                    return 0xff;
                }
                if c.cmd == 0x9f || c.cmd == 0xaf {
                    let id = [0xc2, 0x20, 0x18]; // Macronix MX25L12833F -> 0x1820c2 (SPI_FLASH_IDS)
                    return id[(c.byte_count - 2) % 3];
                }
                let v = self.data.get(c.addr as usize).copied().unwrap_or(0xff);
                c.addr = c.addr.wrapping_add(1);
                v
            }
            3 => 0xff,
            4 => 0xff,
            5 => {
                if tx {
                    0xff
                } else {
                    (c.wel as u8) << 1 // status: bit1=WEL, bit0=busy(0)
                }
            }
            7 => {
                // page program: NOR AND semantics, needs WEL; data on tx clocks
                if tx && c.wel {
                    let a = c.addr as usize;
                    if a < self.data.len() {
                        self.data[a] &= out;
                    }
                    c.addr = c.addr.wrapping_add(1);
                }
                0xff
            }
            _ => 0xff,
        }
    }
}

/// SPI pseudo-RAM (CS1): plain byte array.
/// Commands used by bao1x-hal `udma::spim`:
///   0x03 read / 0x02 write (SPI mode), 0xEB quad read (`mem_read`),
///   0x38 quad write (`mem_ram_write`) — this is the ONLY write path the
///   swapper and the loader ever use for the swap backing store, so dropping
///   it silently zeroes all of swap.
pub struct SpiRam {
    pub data: Vec<u8>,
    cmd: CmdState,
}

impl SpiRam {
    pub fn new() -> SpiRam {
        SpiRam { data: vec![0; SPIRAM_SIZE], cmd: CmdState::default() }
    }

    pub fn cs_start(&mut self) {
        self.cmd = CmdState::default();
    }

    pub fn xfer(&mut self, out: u8, tx: bool) -> u8 {
        let c = &mut self.cmd;
        if c.byte_count == 0 {
            c.cmd = out;
            c.byte_count = 1;
            c.mode = match out {
                0x03 => 1, // read
                0x02 => 1, // write
                // quad I/O read (0xEB, used by the swap driver in QPI mode):
                // same byte-level semantics as 0x03 here (cmd + 3 addr + data)
                0xeb => 1, // quad read
                // quad write (mem_ram_write): cmd + 3 addr bytes + data, same
                // byte-level semantics as 0x02.  A lone 0x38 with no address
                // (the Xtx/Zetta "enter QPI" encoding) is harmless here: the
                // CS deassert resets the state machine before any data moves.
                0x38 => 1, // quad write
                _ => 6,
            };
            return 0xff;
        }
        c.byte_count += 1;
        match c.mode {
            1 => {
                c.addr = (c.addr << 8) | out as u32;
                if c.byte_count == 4 {
                    c.mode = if c.cmd == 0x03 || c.cmd == 0xeb { 2 } else { 7 };
                }
                0xff
            }
            2 => {
                if tx {
                    // dummy window: no data emitted, address does not advance
                    return 0xff;
                }
                let v = self.data.get(c.addr as usize).copied().unwrap_or(0);
                c.addr = c.addr.wrapping_add(1);
                v
            }
            7 => {
                if tx {
                    let a = c.addr as usize;
                    if a < self.data.len() {
                        self.data[a] = out;
                    }
                    c.addr = c.addr.wrapping_add(1);
                }
                0xff
            }
            _ => 0xff,
        }
    }
}

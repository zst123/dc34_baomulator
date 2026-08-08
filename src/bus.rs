//! Memory bus: flat RAM regions + the SoC device fabric.
//! Region base addresses and device set match the Baochip-1x memory map
//! (see research/soc-map.md, research/bao1x-utra.rs).

pub mod devices;
pub mod soc;

pub use soc::Soc;

pub struct MemRegion {
    pub base: u32,
    pub data: Vec<u8>,
    pub writable: bool,
}

pub struct Machine {
    pub regions: Vec<MemRegion>,
    pub soc: Soc,
    /// virtual clock in nanoseconds since reset
    pub time_ns: u64,
    /// debug: current pc (set by Cpu each step) + write watchpoint
    pub cur_pc: u32,
    pub satp: u32,
    pub watch_addr: u32,
    pub watch_lo: u32,
    pub watch_hi: u32,
    pub watch_log: Vec<(u32, u32)>, // (pc, value written)
}

impl Machine {
    pub fn new() -> Machine {
        let mut mach = Machine {
            regions: Vec::new(),
            soc: Soc::new(),
            time_ns: 0,
            cur_pc: 0,
            satp: 0,
            watch_addr: 0,
            watch_lo: 0,
            watch_hi: 0,
            watch_log: Vec::new(),
        };
        // Baochip-1x memory regions (utralib/src/generated/bao1x.rs)
        mach.add_region(0x5000_0000, 0x20000, true); // IFRAM0 (128 KiB)
        mach.add_region(0x5002_0000, 0x20000, true); // IFRAM1 (128 KiB)
        mach.add_region(0x5030_0000, 0x4000, true); // AORAM (16 KiB)
        mach.add_region(0x6000_0000, 0x400000, true); // RERAM (4 MiB, firmware lives here)
        mach.add_region(0x6100_0000, 0x200000, true); // SRAM (2 MiB, system RAM)
        mach
    }

    pub fn add_region(&mut self, base: u32, size: usize, writable: bool) {
        self.regions.push(MemRegion { base, data: vec![0u8; size], writable });
    }

    /// Load raw bytes into a memory region at an absolute physical address.
    /// Falls through to the SoC (SPI flash image) for 0x7000_0000+ addresses.
    pub fn load_bytes(&mut self, addr: u32, bytes: &[u8]) -> bool {
        for r in &mut self.regions {
            if addr >= r.base && (addr - r.base) as usize + bytes.len() <= r.data.len() {
                let off = (addr - r.base) as usize;
                r.data[off..off + bytes.len()].copy_from_slice(bytes);
                return true;
            }
        }
        self.soc.load_bytes(addr, bytes)
    }

    fn region(&self, addr: u32) -> Option<&MemRegion> {
        self.regions
            .iter()
            .find(|r| addr >= r.base && (addr - r.base) < r.data.len() as u32)
    }

    fn region_mut(&mut self, addr: u32) -> Option<&mut MemRegion> {
        self.regions
            .iter_mut()
            .find(|r| addr >= r.base && (addr - r.base) < r.data.len() as u32)
    }

    #[inline]
    fn is_owc(addr: u32) -> bool {
        (soc::ONEWAY_BASE..soc::ONEWAY_BASE + 256 * soc::ONEWAY_STRIDE).contains(&addr)
    }

    // ---- physical access (post-MMU) ----
    pub fn read8_phys(&mut self, addr: u32) -> u8 {
        if Self::is_owc(addr) {
            return self.soc.owc_read(addr & !3) as u8;
        }
        if let Some(r) = self.region(addr) {
            return r.data[(addr - r.base) as usize];
        }
        self.soc.read8(addr)
    }

    pub fn read16_phys(&mut self, addr: u32) -> u16 {
        if Self::is_owc(addr) {
            return self.soc.owc_read(addr & !3) as u16;
        }
        if let Some(r) = self.region(addr) {
            let o = (addr - r.base) as usize;
            return u16::from_le_bytes([r.data[o], r.data[o + 1]]);
        }
        self.soc.read16(addr)
    }

    pub fn read32_phys(&mut self, addr: u32) -> u32 {
        if Self::is_owc(addr) {
            return self.soc.owc_read(addr);
        }
        if let Some(r) = self.region(addr) {
            let o = (addr - r.base) as usize;
            return u32::from_le_bytes([r.data[o], r.data[o + 1], r.data[o + 2], r.data[o + 3]]);
        }
        self.soc.read32(addr)
    }

    pub fn write8_phys(&mut self, addr: u32, val: u8) {
        if Self::is_owc(addr) {
            self.soc.owc_write(addr & !3, val as u32);
            return;
        }
        if let Some(r) = self.region_mut(addr) {
            if r.writable {
                r.data[(addr - r.base) as usize] = val;
            }
            return;
        }
        let Machine { regions, soc, .. } = self;
        soc.write8(addr, val, regions);
    }

    pub fn write16_phys(&mut self, addr: u32, val: u16) {
        if Self::is_owc(addr) {
            self.soc.owc_write(addr & !3, val as u32);
            return;
        }
        if let Some(r) = self.region_mut(addr) {
            if r.writable {
                let o = (addr - r.base) as usize;
                r.data[o..o + 2].copy_from_slice(&val.to_le_bytes());
            }
            return;
        }
        let Machine { regions, soc, .. } = self;
        soc.write16(addr, val, regions);
    }

    pub fn write32_phys(&mut self, addr: u32, val: u32) {
        if addr & !3 == self.watch_addr && self.watch_log.len() < 256 {
            self.watch_log.push((self.cur_pc, val));
        }
        if self.watch_hi > self.watch_lo
            && addr >= self.watch_lo
            && addr < self.watch_hi
            && self.watch_log.len() < 4096
        {
            self.watch_log.push((self.cur_pc, addr));
        }
        if Self::is_owc(addr) {
            self.soc.owc_write(addr, val);
            return;
        }
        // RRC write-protocol filter (see Soc::rrc_write_cmd_active): in
        // WRITE_CMD mode the magic words are commands, not array data.
        if (0x6000_0000..0x6040_0000).contains(&addr)
            && (val == 0x5200 || val == 0x9528)
            && self.soc.rrc_write_cmd_active()
        {
            return;
        }
        if let Some(r) = self.region_mut(addr) {
            if r.writable {
                let o = (addr - r.base) as usize;
                r.data[o..o + 4].copy_from_slice(&val.to_le_bytes());
            }
            return;
        }
        let Machine { regions, soc, .. } = self;
        soc.cur_pc = self.cur_pc;
        soc.satp = self.satp;
        soc.write32(addr, val, regions);
    }

    /// Advance the virtual clock and all devices. The wall clock is exact per
    /// call; the peripherals absorb the time lazily (see `Soc::tick`).
    #[inline]
    pub fn tick(&mut self, ns: u64) {
        self.time_ns += ns;
        self.soc.tick(ns);
    }

    /// Force the peripherals to catch up with the virtual clock. Only needed
    /// before inspecting device state through something other than an MMIO
    /// access or `irq_pending` (both of which settle themselves).
    #[inline]
    pub fn settle(&mut self) {
        self.soc.settle();
    }

    /// Aggregate pending bits for the custom 0xDC0 CSR.
    pub fn irq_pending(&mut self) -> u32 {
        self.soc.irq_pending()
    }

    /// Current virtual time in microseconds (CSR `time` reads).
    pub fn time(&self) -> u64 {
        self.time_ns / 1000
    }

    /// DMA helper for devices: read a physical byte (memory regions only).
    pub fn dma_read(&mut self, addr: u32, buf: &mut [u8]) {
        for (i, b) in buf.iter_mut().enumerate() {
            *b = self.read8_phys(addr.wrapping_add(i as u32));
        }
    }

    /// DMA helper for devices: write physical bytes (memory regions only).
    pub fn dma_write(&mut self, addr: u32, buf: &[u8]) {
        for (i, b) in buf.iter().enumerate() {
            self.write8_phys(addr.wrapping_add(i as u32), *b);
        }
    }
}

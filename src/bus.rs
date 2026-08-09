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

/// 64 KiB granularity of the physical-address → region index table.
const RIDX_SHIFT: u32 = 16;
const RIDX_LEN: usize = 1 << (32 - RIDX_SHIFT);
const RIDX_NONE: u8 = 0xff;

/// Size of the "this physical page holds decoded code" flag table. Physical
/// page numbers are folded with `& CODE_PG_MASK`; 17 bits keeps every backing
/// region distinct (RERAM 0x00000.., SRAM 0x01000.., IFRAM/AORAM 0x10000..) so
/// ordinary data writes never alias a code page. A fold collision could only
/// ever cause an *extra* invalidation, never a missed one.
const CODE_PG_MASK: u32 = 0x1_ffff;
const CODE_PG_LEN: usize = (CODE_PG_MASK as usize) + 1;

pub struct Machine {
    pub regions: Vec<MemRegion>,
    /// addr>>16 → index into `regions` (RIDX_NONE = no region). Regions are
    /// 64 KiB-aligned but not always a multiple of 64 KiB long, so a hit here
    /// is only a *candidate*: the offset is still range-checked.
    region_idx: Vec<u8>,
    pub soc: Soc,
    /// debug: current pc (set by Cpu each step) + write watchpoint
    pub cur_pc: u32,
    pub satp: u32,
    pub watch_addr: u32,
    pub watch_lo: u32,
    pub watch_hi: u32,
    pub watch_log: Vec<(u32, u32)>, // (pc, value written)
    /// Generation counter for the CPU's decoded-block cache. Every event that
    /// can invalidate previously decoded code bumps it; the cache compares it
    /// and drops everything, so invalidation is O(1) and can never be missed.
    pub code_gen: u32,
    /// `code_pg[(pa >> 12) & CODE_PG_MASK] != 0` ⇒ some decoded block lives on
    /// that physical page. A write there clears the flag and bumps `code_gen`;
    /// the flag is re-set when code on the page is decoded again. Because the
    /// flag is only ever cleared together with a `code_gen` bump (which kills
    /// every block), "block exists ⇒ page flagged" holds at all times.
    code_pg: Box<[u8]>,
    /// instrumentation: number of code-invalidation events
    pub code_inval: u64,
}

impl Machine {
    pub fn new() -> Machine {
        let mut mach = Machine {
            regions: Vec::new(),
            region_idx: vec![RIDX_NONE; RIDX_LEN],
            soc: Soc::new(),
            cur_pc: 0,
            satp: 0,
            watch_addr: 0,
            watch_lo: 0,
            watch_hi: 0,
            watch_log: Vec::new(),
            code_gen: 1,
            code_pg: vec![0u8; CODE_PG_LEN].into_boxed_slice(),
            code_inval: 0,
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
        let idx = self.regions.len();
        assert!(idx < RIDX_NONE as usize, "too many memory regions");
        self.regions.push(MemRegion { base, data: vec![0u8; size], writable });
        // index every 64 KiB block the region touches
        let first = (base >> RIDX_SHIFT) as usize;
        let last = (base.wrapping_add(size.saturating_sub(1) as u32) >> RIDX_SHIFT) as usize;
        for b in first..=last.min(RIDX_LEN - 1) {
            debug_assert!(
                self.region_idx[b] == RIDX_NONE,
                "memory regions must not share a 64 KiB index block"
            );
            self.region_idx[b] = idx as u8;
        }
    }

    /// Index of the region containing `addr`, if any. O(1).
    #[inline]
    fn region_of(&self, addr: u32) -> Option<usize> {
        let i = self.region_idx[(addr >> RIDX_SHIFT) as usize];
        if i == RIDX_NONE {
            return None;
        }
        let r = &self.regions[i as usize];
        if addr.wrapping_sub(r.base) < r.data.len() as u32 {
            Some(i as usize)
        } else {
            None
        }
    }

    /// For the CPU's fetch/load fast paths: if `pa`'s 4 KiB page lies wholly
    /// inside a plain memory region, return (region index, byte offset of the
    /// page base within that region). `None` means the access must go through
    /// the normal `*_phys` routing (device aperture, XIP flash, OWC window).
    #[inline]
    pub(crate) fn page_slice(&self, pa: u32) -> Option<(u32, u32)> {
        // the one-way-counter window shadows part of RERAM: those addresses
        // must keep going through the device path, never the raw bytes.
        if (pa & !0xfff).wrapping_sub(soc::ONEWAY_BASE & !0xfff) < 0x1000 + 256 * soc::ONEWAY_STRIDE
        {
            return None;
        }
        let i = self.region_of(pa)?;
        let r = &self.regions[i];
        let off = (pa & !0xfff).wrapping_sub(r.base);
        if (off as usize) + 0x1000 <= r.data.len() {
            Some((i as u32, off))
        } else {
            None
        }
    }

    /// Note that physical page `pa` now backs decoded instructions.
    #[inline]
    pub(crate) fn mark_code_page(&mut self, pa: u32) {
        self.code_pg[((pa >> 12) & CODE_PG_MASK) as usize] = 1;
    }

    /// Invalidate every decoded block (fence.i, dcache flush, bulk image load,
    /// decoded-op arena recycling).
    #[inline]
    pub fn invalidate_code(&mut self) {
        self.code_gen = self.code_gen.wrapping_add(1);
        self.code_inval += 1;
    }

    /// Drain the UDMA write range recorded by the SoC and invalidate any
    /// decoded code on the pages it covers. Called after every SoC write,
    /// which is the only thing that can start a transfer.
    #[inline]
    fn drain_dma_writes(&mut self) {
        let (lo, hi) = (self.soc.dma_lo, self.soc.dma_hi);
        if lo > hi {
            return;
        }
        self.soc.dma_lo = u32::MAX;
        self.soc.dma_hi = 0;
        let mut p = lo & !0xfff;
        loop {
            self.note_write(p);
            if p >= (hi & !0xfff) {
                break;
            }
            p += 0x1000;
        }
    }

    /// Called on every physical write. Only pages that actually hold decoded
    /// code pay anything beyond one table probe.
    #[inline]
    fn note_write(&mut self, pa: u32) {
        let i = ((pa >> 12) & CODE_PG_MASK) as usize;
        if self.code_pg[i] != 0 {
            self.code_pg[i] = 0;
            self.invalidate_code();
        }
    }

    /// Raw byte access for the fetch/load fast paths (indices come from
    /// `page_slice`, so they are always in range).
    #[inline]
    pub(crate) fn region_bytes(&self, idx: u32) -> &[u8] {
        &self.regions[idx as usize].data
    }

    /// Store fast path for a page already resolved by `page_slice`. Returns
    /// false when the access must go through `write*_phys` instead: debug
    /// watchpoints are armed, or the RRC write-command filter may apply.
    #[inline]
    pub(crate) fn write_region(&mut self, idx: u32, off: u32, size: u8, val: u32, pa: u32) -> bool {
        if self.watch_addr != 0 || self.watch_hi > self.watch_lo {
            return false;
        }
        // RRC write-protocol filter (see write32_phys); only 32-bit stores to
        // the RERAM array can be command words.
        if size == 4 && (val == 0x5200 || val == 0x9528) && (0x6000_0000..0x6040_0000).contains(&pa)
        {
            return false;
        }
        self.note_write(pa);
        let r = &mut self.regions[idx as usize];
        if r.writable {
            let o = off as usize;
            match size {
                1 => r.data[o] = val as u8,
                2 => r.data[o..o + 2].copy_from_slice(&(val as u16).to_le_bytes()),
                _ => r.data[o..o + 4].copy_from_slice(&val.to_le_bytes()),
            }
        }
        true
    }

    /// Load raw bytes into a memory region at an absolute physical address.
    /// Falls through to the SoC (SPI flash image) for 0x7000_0000+ addresses.
    pub fn load_bytes(&mut self, addr: u32, bytes: &[u8]) -> bool {
        self.invalidate_code();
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
        self.region_of(addr).map(|i| &self.regions[i])
    }

    #[inline]
    fn is_owc(addr: u32) -> bool {
        addr.wrapping_sub(soc::ONEWAY_BASE) < 256 * soc::ONEWAY_STRIDE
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
            let b: [u8; 4] = r.data[o..o + 4].try_into().unwrap();
            return u32::from_le_bytes(b);
        }
        self.soc.read32(addr)
    }

    pub fn write8_phys(&mut self, addr: u32, val: u8) {
        if Self::is_owc(addr) {
            self.soc.owc_write(addr & !3, val as u32);
            return;
        }
        if let Some(i) = self.region_of(addr) {
            self.note_write(addr);
            let r = &mut self.regions[i];
            if r.writable {
                r.data[(addr - r.base) as usize] = val;
            }
            return;
        }
        let Machine { regions, soc, .. } = self;
        soc.write8(addr, val, regions);
        self.drain_dma_writes();
    }

    pub fn write16_phys(&mut self, addr: u32, val: u16) {
        if Self::is_owc(addr) {
            self.soc.owc_write(addr & !3, val as u32);
            return;
        }
        if let Some(i) = self.region_of(addr) {
            self.note_write(addr);
            let r = &mut self.regions[i];
            if r.writable {
                let o = (addr - r.base) as usize;
                r.data[o..o + 2].copy_from_slice(&val.to_le_bytes());
            }
            return;
        }
        let Machine { regions, soc, .. } = self;
        soc.write16(addr, val, regions);
        self.drain_dma_writes();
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
        if let Some(i) = self.region_of(addr) {
            self.note_write(addr);
            let r = &mut self.regions[i];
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
        self.drain_dma_writes();
    }

    /// Advance the virtual clock and all devices. The wall clock is exact per
    /// call; the peripherals absorb the time lazily (see `Soc::tick`).
    #[inline]
    pub fn tick(&mut self, ns: u64) {
        self.soc.tick(ns);
    }

    /// `tick` applied `calls` times for a total of `ns` nanoseconds. Identical
    /// to the loop of individual calls (`Soc::tick` only accumulates the pair),
    /// but lets `emu_run` collapse an idle WFI stretch in closed form.
    #[inline]
    pub fn tick_n(&mut self, ns: u64, calls: u64) {
        self.soc.tick_n(ns, calls);
    }

    /// Virtual time in nanoseconds since reset.
    ///
    /// The clock lives in `Soc` next to the deferred `(pend_ns, pend_calls)`
    /// pair rather than in `Machine`, so `tick` — which runs on every single
    /// emulated instruction — dirties one cache line instead of two. The total
    /// is `settled + still-deferred`; `settle` moves time from the second to
    /// the first without changing the sum, so this is exact at every point,
    /// settled or not.
    #[inline]
    pub fn time_ns(&self) -> u64 {
        self.soc.time_ns()
    }

    /// Force the peripherals to catch up with the virtual clock. Only needed
    /// before inspecting device state through something other than an MMIO
    /// access or `irq_pending` (both of which settle themselves).
    #[inline]
    pub fn settle(&mut self) {
        self.soc.settle();
    }

    /// Aggregate pending bits for the custom 0xDC0 CSR.
    ///
    /// Memoized inside the SoC. Every bus access invalidates the memo itself,
    /// but code that reaches *around* the bus into a device model — host input
    /// injection, tests driving `soc.dkpc`/`soc.irqarray` by hand — must call
    /// `irq_invalidate` afterwards or it can miss a wake-up.
    pub fn irq_pending(&mut self) -> u32 {
        self.cam_service();
        self.soc.irq_pending()
    }

    /// Hand the camera port its next frame if the virtual clock says one is
    /// due. Hung off `irq_pending` because that is the one thing the run loop
    /// already polls on a fixed cadence (every 64 instructions) *and* the point
    /// at which the resulting CAM_RX interrupt gets noticed — delivering a
    /// frame anywhere else would just wait here anyway.
    ///
    /// When no capture is armed `cam_due` is a compare against `u64::MAX`, so
    /// a machine that never touches the camera pays two loads per sample and
    /// its timeline is bit-identical to one without this hook.
    #[inline]
    pub fn cam_service(&mut self) {
        if !self.soc.cam_due() {
            return;
        }
        let Machine { regions, soc, .. } = self;
        soc.cam_deliver(regions);
        self.drain_dma_writes();
    }

    /// Declare that a device's interrupt state may have been changed behind the
    /// bus's back, so the next `irq_pending` must recompute. See `Soc::irq_cache`.
    #[inline]
    /// Nanoseconds until a device could next raise an interrupt by itself.
    /// `u64::MAX` = nothing is armed. See `Soc::next_irq_dt`.
    #[inline]
    pub fn next_irq_dt(&self) -> u64 {
        self.soc.next_irq_dt()
    }

    pub fn irq_invalidate(&mut self) {
        self.soc.irq_invalidate();
    }

    /// Current virtual time in microseconds (CSR `time` reads).
    pub fn time(&self) -> u64 {
        self.time_ns() / 1000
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

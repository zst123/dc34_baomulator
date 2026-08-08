//! RV32IMAC + Zicsr CPU interpreter with M/S/U privilege and Sv32 MMU.
//! Single-hart, in-order, cycle-inaccurate. Aimed at VexRiscv-class cores
//! as used on the Baochip-1x SoC.

use crate::bus::Machine;

pub const PRV_U: u8 = 0;
pub const PRV_S: u8 = 1;
pub const PRV_M: u8 = 3;

// CSR addresses
pub const CSR_SSTATUS: usize = 0x100;
pub const CSR_SIE: usize = 0x104;
pub const CSR_STVEC: usize = 0x105;
pub const CSR_SSCRATCH: usize = 0x140;
pub const CSR_SEPC: usize = 0x141;
pub const CSR_SCAUSE: usize = 0x142;
pub const CSR_STVAL: usize = 0x143;
pub const CSR_SIP: usize = 0x144;
pub const CSR_SATP: usize = 0x180;
pub const CSR_MSTATUS: usize = 0x300;
pub const CSR_MISA: usize = 0x301;
pub const CSR_MEDELEG: usize = 0x302;
pub const CSR_MIDELEG: usize = 0x303;
pub const CSR_MIE: usize = 0x304;
pub const CSR_MTVEC: usize = 0x305;
pub const CSR_MSCRATCH: usize = 0x340;
pub const CSR_MEPC: usize = 0x341;
pub const CSR_MCAUSE: usize = 0x342;
pub const CSR_MTVAL: usize = 0x343;
pub const CSR_MIP: usize = 0x344;
pub const CSR_MCYCLE: usize = 0xB00;
pub const CSR_MINSTRET: usize = 0xB02;
pub const CSR_MHARTID: usize = 0xF14;
pub const CSR_CYCLE: usize = 0xC00;
pub const CSR_INSTRET: usize = 0xC02;

// exception causes
pub const EX_IADDR_MISALIGNED: u32 = 0;
pub const EX_IACCESS: u32 = 1;
pub const EX_ILLEGAL: u32 = 2;
pub const EX_BREAKPOINT: u32 = 3;
pub const EX_LOAD_ACCESS: u32 = 5;
pub const EX_STORE_ACCESS: u32 = 7;
pub const EX_ECALL_U: u32 = 8;
pub const EX_ECALL_S: u32 = 9;
pub const EX_ECALL_M: u32 = 11;
pub const EX_IPAGE: u32 = 12;
pub const EX_LPAGE: u32 = 13;
pub const EX_SPAGE: u32 = 15;

const IRQ_BIT: u32 = 0x8000_0000;
pub const IRQ_S_SOFT: u32 = 1;
pub const IRQ_M_SOFT: u32 = 3;
pub const IRQ_S_TIMER: u32 = 5;
pub const IRQ_M_TIMER: u32 = 7;
pub const IRQ_S_EXT: u32 = 9;
pub const IRQ_M_EXT: u32 = 11;

// mstatus bit masks
const MSTATUS_SIE: u32 = 1 << 1;
const MSTATUS_MIE: u32 = 1 << 3;
const MSTATUS_SPIE: u32 = 1 << 5;
const MSTATUS_MPIE: u32 = 1 << 7;
const MSTATUS_SPP: u32 = 1 << 8;
const MSTATUS_MPP: u32 = 3 << 11;
const MSTATUS_MXR: u32 = 1 << 19;
const MSTATUS_SUM: u32 = 1 << 18;
const MSTATUS_TVM: u32 = 1 << 20;

const SSTATUS_MASK: u32 = MSTATUS_SIE
    | MSTATUS_SPIE
    | MSTATUS_SPP
    | MSTATUS_SUM
    | MSTATUS_MXR
    | (1 << 13) // FS
    | (1 << 14)
    | (1 << 15) // XS
    | (1 << 16);

// interrupt bits writable from M in mip (SSIP/STIP/SEIP are hw-driven here,
// but we allow SSIP/STIP software writes like many cores do)
const MIP_WRITE_MASK: u32 = (1 << IRQ_S_SOFT) | (1 << IRQ_S_TIMER);
const SIP_READ_MASK: u32 = (1 << IRQ_S_SOFT) | (1 << IRQ_S_TIMER) | (1 << IRQ_S_EXT);
const SIE_MASK: u32 = SIP_READ_MASK;

// Baochip-1x / VexRiscv ExternalInterruptArray custom CSRs
pub const CSR_SIM: usize = 0x9C0; // supervisor IRQ mask (1 = enabled)
pub const CSR_MIM: usize = 0xBC0; // machine IRQ mask
pub const CSR_SPEND: usize = 0xDC0; // supervisor IRQ pending (read-only)
pub const CSR_MPEND: usize = 0xFC0; // machine IRQ pending (read-only)

pub struct Trap {
    pub cause: u32,
    pub tval: u32,
}

impl Trap {
    fn ex(cause: u32, tval: u32) -> Trap {
        Trap { cause, tval }
    }
}

#[derive(Clone, Copy, Default)]
struct TlbEntry {
    vpn: u32,
    ppn: u32, // physical base of the 4KiB page
    flags: u8,
    valid: bool,
    /// Resolved host backing store for `ppn`: index into `Machine::regions`
    /// plus the byte offset of the page base, or `NO_REGION` when the page
    /// is a device aperture and must go through the `*_phys` routing.
    region: u32,
    roff: u32,
}

const NO_REGION: u32 = u32::MAX;

const TLB_SIZE: usize = 64;

pub struct Cpu {
    pub x: [u32; 32],
    pub pc: u32,
    pub csr: [u32; 4096],
    pub prv: u8,
    pub reservation: u32, // 0 = none (address 0 can't be reserved legitimately here)
    pub instret: u64,
    pub wfi: bool,
    pub trap_log: Vec<(u32, u32, u32)>, // (pc, cause, tval)
    pub trap_regs: Option<[u32; 32]>,
    pub last_wfi_pc: u32,
    pub pc_ring: [u32; 4096],
    pub pc_ring_pos: usize,
    /// debug: record every pc into `pc_ring` (see `step`). Off by default.
    pub pc_ring_on: bool,
    tlb_i: [TlbEntry; TLB_SIZE],
    tlb_d: [TlbEntry; TLB_SIZE],
    /// Instruction-fetch page cache. Valid only while (vpn, satp, prv) all
    /// match, and only for pages that live wholly inside a plain memory
    /// region, so a hit skips both the page walk and the physical routing.
    /// Cleared by `flush_tlb` (satp write / SFENCE.VMA) like the TLB.
    fc_valid: bool,
    fc_vpn: u32,
    fc_satp: u32,
    fc_prv: u8,
    fc_region: u32,
    fc_off: u32,
    /// Host backing store resolved by the last `translate` call. Kept in the
    /// struct rather than returned so the hot translate path can stay a
    /// register-sized `Result<u32, Trap>`.
    xl_region: u32,
    xl_roff: u32,
}

impl Cpu {
    pub fn new(reset_pc: u32) -> Cpu {
        let mut cpu = Cpu {
            x: [0; 32],
            pc: reset_pc,
            csr: [0; 4096],
            prv: PRV_M,
            reservation: 0,
            instret: 0,
            wfi: false,
            trap_log: Vec::new(),
            trap_regs: None,
            last_wfi_pc: 0,
            pc_ring: [0; 4096],
            pc_ring_pos: 0,
            pc_ring_on: false,
            tlb_i: [TlbEntry::default(); TLB_SIZE],
            tlb_d: [TlbEntry::default(); TLB_SIZE],
            fc_valid: false,
            fc_vpn: 0,
            fc_satp: 0,
            fc_prv: 0,
            fc_region: 0,
            fc_off: 0,
            xl_region: NO_REGION,
            xl_roff: 0,
        };
        // misa: RV32 + I M A C
        cpu.csr[CSR_MISA] = (1 << 30) | ext('i') | ext('m') | ext('a') | ext('c') | ext('s') | ext('u');
        cpu.csr[CSR_MHARTID] = 0;
        cpu
    }

    fn flush_tlb(&mut self) {
        for e in self.tlb_i.iter_mut() {
            e.valid = false;
        }
        for e in self.tlb_d.iter_mut() {
            e.valid = false;
        }
        self.fc_valid = false;
    }

    // ---- Sv32 translation ----
    /// Translate `vaddr`. As a side effect `self.xl_region` / `self.xl_roff`
    /// describe the host backing store of the page (`NO_REGION` = device
    /// aperture, use the `*_phys` routing).
    fn translate(
        &mut self,
        mach: &mut Machine,
        vaddr: u32,
        acc: u8, // 0=fetch 1=read 2=write
    ) -> Result<u32, Trap> {
        let satp = self.csr[CSR_SATP];
        let use_vm = satp & 0x8000_0000 != 0 && self.prv <= PRV_S;
        if !use_vm {
            let (region, roff) = mach.page_slice(vaddr).unwrap_or((NO_REGION, 0));
            self.xl_region = region;
            self.xl_roff = roff;
            return Ok(vaddr);
        }
        let sum = self.csr[CSR_MSTATUS] & MSTATUS_SUM != 0;
        let mxr = self.csr[CSR_MSTATUS] & MSTATUS_MXR != 0;
        let vpn = vaddr >> 12;
        let idx = (vpn as usize) & (TLB_SIZE - 1);
        {
            let e = if acc == 0 { self.tlb_i[idx] } else { self.tlb_d[idx] };
            if e.valid && e.vpn == vpn {
                if Self::perm_ok(self.prv, e.flags, acc, sum, mxr) {
                    self.xl_region = e.region;
                    self.xl_roff = e.roff;
                    return Ok(e.ppn | (vaddr & 0xfff));
                }
                return Err(self.page_fault(acc, vaddr));
            }
        }
        // page table walk
        let a = (satp & 0x3ff_ffff) << 12;
        let vpn1 = (vaddr >> 22) & 0x3ff;
        let vpn0 = (vaddr >> 12) & 0x3ff;
        let pte1_addr = a.wrapping_add(vpn1 << 2);
        let pte1 = mach.read32_phys(pte1_addr);
        if pte1 & 1 == 0 || (pte1 & 0x8 != 0 && pte1 & 0x2 == 0) {
            // invalid, or writable-but-not-readable (reserved)
            return Err(self.page_fault(acc, vaddr));
        }
        let (ppn, mut flags, pte_addr, mut pte);
        if pte1 & 0xE == 0 {
            // pointer to next level
            pte_addr = (pte1 >> 10 << 12).wrapping_add(vpn0 << 2);
            pte = mach.read32_phys(pte_addr);
            if pte & 1 == 0 || (pte & 0x8 != 0 && pte & 0x2 == 0) {
                return Err(self.page_fault(acc, vaddr));
            }
            ppn = pte >> 10 << 12;
            flags = (pte >> 1) as u8 & 0x7f;
        } else {
            // megapage (4 MiB)
            pte_addr = pte1_addr;
            pte = pte1;
            ppn = (pte >> 10 & !0x3ff) << 12 | ((vaddr >> 12) & 0x3ff) << 12;
            flags = (pte >> 1) as u8 & 0x7f;
        }
        if !Self::perm_ok(self.prv, flags, acc, sum, mxr) {
            return Err(self.page_fault(acc, vaddr));
        }
        // hardware A/D update: set A on any access, D on store
        if flags & 0x20 == 0 || (acc == 2 && flags & 0x40 == 0) {
            flags |= 0x20;
            if acc == 2 {
                flags |= 0x40;
            }
            pte |= 1 << 5; // A
            if acc == 2 {
                pte |= 1 << 7; // D
            }
            mach.write32_phys(pte_addr, pte);
        }
        let (region, roff) = mach.page_slice(ppn).unwrap_or((NO_REGION, 0));
        self.xl_region = region;
        self.xl_roff = roff;
        let tlb = if acc == 0 { &mut self.tlb_i } else { &mut self.tlb_d };
        tlb[idx] = TlbEntry { vpn, ppn, flags, valid: true, region, roff };
        Ok(ppn | (vaddr & 0xfff))
    }

    fn perm_ok(prv: u8, flags: u8, acc: u8, sum: bool, mxr: bool) -> bool {
        // flags: bit0 R, bit1 W, bit2 X, bit3 U, bit4 G, bit5 A, bit6 D
        let r = flags & 0x01 != 0;
        let w = flags & 0x02 != 0;
        let x = flags & 0x04 != 0;
        let u = flags & 0x08 != 0;
        match prv {
            PRV_U => {
                if !u {
                    return false;
                }
            }
            PRV_S => {
                // S may touch U pages only via SUM, and never execute them
                if u && (!sum || acc == 0) {
                    return false;
                }
            }
            _ => {}
        }
        match acc {
            0 => x,
            1 => r || (mxr && x),
            _ => w,
        }
    }

    fn page_fault(&self, acc: u8, vaddr: u32) -> Trap {
        match acc {
            0 => Trap::ex(EX_IPAGE, vaddr),
            1 => Trap::ex(EX_LPAGE, vaddr),
            _ => Trap::ex(EX_SPAGE, vaddr),
        }
    }

    // ---- CSR access ----
    fn csr_read(&mut self, addr: usize, mach: &mut Machine) -> Result<u32, Trap> {
        Ok(match addr {
            CSR_SSTATUS => self.csr[CSR_MSTATUS] & SSTATUS_MASK,
            CSR_SIE => self.csr[CSR_MIE] & self.csr[CSR_MIDELEG] & SIE_MASK,
            CSR_SIP => self.csr[CSR_MIP] & self.csr[CSR_MIDELEG] & SIP_READ_MASK,
            CSR_SPEND | CSR_MPEND => mach.irq_pending(),
            CSR_CYCLE | CSR_MCYCLE => self.instret as u32,
            CSR_INSTRET | CSR_MINSTRET => self.instret as u32,
            0xC01 | 0xB01 => mach.time() as u32, // time / mtime low — via device
            0xC81 | 0xB81 => (mach.time() >> 32) as u32,
            0xC80 | 0xB80 => (self.instret >> 32) as u32,
            0xF11 | 0xF12 | 0xF13 => 0, // mvendorid/marchid/mimpid
            0x3A0..=0x3AF | 0x3B0..=0x3EF => 0, // pmpcfg/pmpaddr: no PMP = all allowed
            _ => self.csr[addr],
        })
    }

    fn csr_write(&mut self, addr: usize, val: u32) {
        match addr {
            CSR_SSTATUS => {
                let m = &mut self.csr[CSR_MSTATUS];
                *m = (*m & !SSTATUS_MASK) | (val & SSTATUS_MASK);
            }
            CSR_SIE => {
                let mask = self.csr[CSR_MIDELEG] & SIE_MASK;
                let m = &mut self.csr[CSR_MIE];
                *m = (*m & !mask) | (val & mask);
            }
            CSR_SIP => {
                let mask = self.csr[CSR_MIDELEG] & MIP_WRITE_MASK;
                let m = &mut self.csr[CSR_MIP];
                *m = (*m & !mask) | (val & mask);
            }
            CSR_MSTATUS => {
                // MPP/SPP legalize: keep only legal privilege encodings
                let mut v = val;
                if (v >> 11) & 3 == 2 {
                    v = (v & !MSTATUS_MPP) | (3 << 11);
                }
                self.csr[CSR_MSTATUS] = v & !(1 << 31); // SD read-only 0
            }
            CSR_MIP => {
                let m = &mut self.csr[CSR_MIP];
                *m = (*m & !MIP_WRITE_MASK) | (val & MIP_WRITE_MASK);
            }
            CSR_SATP => {
                // Keep MODE (bit 31), ASID (bits 30:22) and PPN. The Xous
                // kernel encodes the CURRENT PID in satp.ASID
                // (current_pid() = PID::new(satp.asid()).unwrap()) — masking
                // it off makes the kernel panic right after init.
                self.csr[CSR_SATP] = val;
                self.flush_tlb();
            }
            CSR_MCYCLE | CSR_MINSTRET | CSR_CYCLE | CSR_INSTRET | 0xC01 | 0xC81 | 0xB01 | 0xB81
            | 0xB80 | 0xC80 | 0xF11 | 0xF12 | 0xF13 | 0xF14 => {}
            0x3A0..=0x3AF | 0x3B0..=0x3EF => {}
            _ => self.csr[addr] = val,
        }
    }

    // ---- trap entry ----
    fn trap(&mut self, cause: u32, tval: u32) {
        if self.trap_log.len() < 512 {
            self.trap_log.push((self.pc, cause, tval));
        }
        if self.trap_regs.is_none() {
            self.trap_regs = Some(self.x);
        }
        let is_irq = cause & IRQ_BIT != 0;
        let deleg = if is_irq { self.csr[CSR_MIDELEG] } else { self.csr[CSR_MEDELEG] };
        let bit = cause & 31;
        let to_s = self.prv <= PRV_S && (deleg >> bit) & 1 == 1;
        if to_s {
            let m = &mut self.csr[CSR_MSTATUS];
            let sie = *m & MSTATUS_SIE;
            *m = (*m & !(MSTATUS_SIE | MSTATUS_SPIE | MSTATUS_SPP))
                | (if sie != 0 { MSTATUS_SPIE } else { 0 })
                | (if self.prv == PRV_S { MSTATUS_SPP } else { 0 });
            self.prv = PRV_S;
            self.csr[CSR_SEPC] = self.pc;
            self.csr[CSR_SCAUSE] = cause;
            self.csr[CSR_STVAL] = tval;
            let tvec = self.csr[CSR_STVEC];
            let base = tvec & !3;
            self.pc = if tvec & 3 == 1 && is_irq { base + 4 * bit } else { base };
        } else {
            let m = &mut self.csr[CSR_MSTATUS];
            let mie = *m & MSTATUS_MIE;
            *m = (*m & !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP))
                | (if mie != 0 { MSTATUS_MPIE } else { 0 })
                | ((self.prv as u32) << 11);
            self.prv = PRV_M;
            self.csr[CSR_MEPC] = self.pc;
            self.csr[CSR_MCAUSE] = cause;
            self.csr[CSR_MTVAL] = tval;
            let tvec = self.csr[CSR_MTVEC];
            let base = tvec & !3;
            self.pc = if tvec & 3 == 1 && is_irq { base + 4 * bit } else { base };
        }
        self.reservation = 0;
    }

    // returns true if an interrupt was taken
    fn check_interrupts(&mut self, mip_ext: u32) -> bool {
        // merge device-driven bits into mip
        let hw = (1 << IRQ_M_TIMER) | (1 << IRQ_M_EXT) | (1 << IRQ_M_SOFT) | (1 << IRQ_S_EXT);
        self.csr[CSR_MIP] = (self.csr[CSR_MIP] & !hw) | (mip_ext & hw);
        let pending = self.csr[CSR_MIP] & self.csr[CSR_MIE];
        if pending == 0 {
            return false;
        }
        let mstatus = self.csr[CSR_MSTATUS];
        let mie = mstatus & MSTATUS_MIE != 0;
        let sie = mstatus & MSTATUS_SIE != 0;
        let mideleg = self.csr[CSR_MIDELEG];
        // M-interrupts: taken if prv<M, or (prv==M && mstatus.MIE)
        let m_en = self.prv < PRV_M || (self.prv == PRV_M && mie);
        // S-interrupts (delegated): taken if prv<S, or (prv==S && mstatus.SIE)
        let s_en = self.prv < PRV_S || (self.prv == PRV_S && sie);
        let order = [IRQ_M_EXT, IRQ_M_SOFT, IRQ_M_TIMER, IRQ_S_EXT, IRQ_S_SOFT, IRQ_S_TIMER];
        for &i in &order {
            if pending >> i & 1 == 0 {
                continue;
            }
            let delegated = mideleg >> i & 1 == 1;
            if delegated {
                if s_en {
                    self.trap(IRQ_BIT | i, 0);
                    return true;
                }
            } else if m_en {
                self.trap(IRQ_BIT | i, 0);
                return true;
            }
        }
        false
    }

    /// Debug helper: translate a virtual address per current satp/prv.
    pub fn translate_va(&mut self, mach: &mut Machine, va: u32) -> Option<u32> {
        self.translate(mach, va, 1).ok()
    }

    // ---- memory helpers ----
    #[inline]
    fn fetch16(&mut self, mach: &mut Machine, vaddr: u32) -> Result<u16, Trap> {
        if self.fc_valid
            && self.fc_vpn == vaddr >> 12
            && self.fc_satp == self.csr[CSR_SATP]
            && self.fc_prv == self.prv
        {
            let o = (self.fc_off + (vaddr & 0xffe)) as usize;
            let d = mach.region_bytes(self.fc_region);
            return Ok(u16::from_le_bytes([d[o], d[o + 1]]));
        }
        self.fetch16_slow(mach, vaddr)
    }

    /// Grab all four instruction bytes in one go when the fetch page cache is
    /// hot and the 4 bytes lie inside that page (so both halves share the same
    /// translation and permissions). Returns None to use the 2 × fetch16 path.
    #[inline]
    fn fetch32_fast(&self, mach: &Machine, vaddr: u32) -> Option<u32> {
        if self.fc_valid
            && self.fc_vpn == vaddr >> 12
            && self.fc_satp == self.csr[CSR_SATP]
            && self.fc_prv == self.prv
            && (vaddr & 0xfff) <= 0xffc
        {
            let o = (self.fc_off + (vaddr & 0xfff)) as usize;
            let d = mach.region_bytes(self.fc_region);
            let b: [u8; 4] = d[o..o + 4].try_into().unwrap();
            return Some(u32::from_le_bytes(b));
        }
        None
    }

    fn fetch16_slow(&mut self, mach: &mut Machine, vaddr: u32) -> Result<u16, Trap> {
        let pa = self.translate(mach, vaddr, 0)?;
        let (region, roff) = (self.xl_region, self.xl_roff);
        if region != NO_REGION {
            self.fc_valid = true;
            self.fc_vpn = vaddr >> 12;
            self.fc_satp = self.csr[CSR_SATP];
            self.fc_prv = self.prv;
            self.fc_region = region;
            self.fc_off = roff;
            let o = (roff + (vaddr & 0xffe)) as usize;
            let d = mach.region_bytes(region);
            return Ok(u16::from_le_bytes([d[o], d[o + 1]]));
        }
        self.fc_valid = false;
        Ok(mach.read16_phys(pa))
    }

    fn load(&mut self, mach: &mut Machine, vaddr: u32, size: u8, sign: bool) -> Result<u32, Trap> {
        let pa = self.translate(mach, vaddr, 1)?;
        let (region, roff) = (self.xl_region, self.xl_roff);
        // Fast path: page is plain memory, so read the host bytes directly.
        // Offsets past the page end stay inside the same region and hit the
        // same bytes `read*_phys` would have returned for `pa`.
        let v = if region != NO_REGION {
            let o = (roff + (vaddr & 0xfff)) as usize;
            let d = mach.region_bytes(region);
            match size {
                1 => d[o] as u32,
                2 => u16::from_le_bytes([d[o], d[o + 1]]) as u32,
                _ => {
                    let b: [u8; 4] = d[o..o + 4].try_into().unwrap();
                    u32::from_le_bytes(b)
                }
            }
        } else {
            match size {
                1 => mach.read8_phys(pa) as u32,
                2 => mach.read16_phys(pa) as u32,
                _ => mach.read32_phys(pa),
            }
        };
        Ok(if sign {
            match size {
                1 => v as i8 as i32 as u32,
                2 => v as i16 as i32 as u32,
                _ => v,
            }
        } else {
            v
        })
    }

    fn store(&mut self, mach: &mut Machine, vaddr: u32, size: u8, val: u32) -> Result<(), Trap> {
        let pa = self.translate(mach, vaddr, 2)?;
        let (region, roff) = (self.xl_region, self.xl_roff);
        let done = region != NO_REGION
            && mach.write_region(region, roff + (vaddr & 0xfff), size, val, pa);
        if !done {
            match size {
                1 => mach.write8_phys(pa, val as u8),
                2 => mach.write16_phys(pa, val as u16),
                _ => mach.write32_phys(pa, val),
            }
        }
        self.reservation = 0;
        Ok(())
    }

    /// Wake mask consulted while parked in WFI: the device-driven bits that can
    /// end the sleep.
    const WFI_WAKE: u32 = (1 << IRQ_M_TIMER) | (1 << IRQ_M_EXT) | (1 << IRQ_S_EXT);

    /// True if `step` would find the CPU still asleep, i.e. it is in WFI and no
    /// enabled interrupt is pending. Exactly the test `step` makes below; split
    /// out so `emu_run` can collapse a whole run of sleeping instructions
    /// (nothing observable changes until `mip_ext` does).
    #[inline]
    pub fn wfi_blocked(&self, mip_ext: u32) -> bool {
        self.wfi && (self.csr[CSR_MIP] | (mip_ext & Self::WFI_WAKE)) & self.csr[CSR_MIE] == 0
    }

    /// Execute one instruction (or take a pending interrupt). `mip_ext` carries
    /// device-driven interrupt pending bits (MTIP/MEIP/MSIP/SEIP).
    pub fn step(&mut self, mach: &mut Machine, mip_ext: u32) {
        if self.wfi {
            // sleep until any enabled interrupt is pending
            let merged = self.csr[CSR_MIP] | (mip_ext & Self::WFI_WAKE);
            if merged & self.csr[CSR_MIE] == 0 {
                self.instret += 1;
                return; // still asleep
            }
            self.wfi = false;
        }
        if self.check_interrupts(mip_ext) {
            self.instret += 1;
            return;
        }
        let pc0 = self.pc;
        // The pc ring is debug-only instrumentation: a 4-byte store into a
        // 16 KiB circular buffer on EVERY instruction, which churns a third of
        // L1d every 4096 instructions for a view nothing but the debug bins
        // read. Off by default; `emu_pc_ring_enable` turns it on (the bins that
        // call `emu_pc_ring` do so themselves). The predicted-false branch is
        // far cheaper than the store it guards.
        if self.pc_ring_on {
            self.pc_ring[self.pc_ring_pos & 4095] = pc0;
            self.pc_ring_pos = self.pc_ring_pos.wrapping_add(1);
        }
        // Debug context for device-side logs (watchpoints, BIO trace, OLED
        // caller ring). Two stores per instruction; gating them behind a
        // runtime flag was tried and measured no faster, so they stay
        // unconditional — see PROGRESS_LOG.
        mach.cur_pc = pc0;
        mach.satp = self.csr[CSR_SATP];
        // fast path: whole instruction word from the cached fetch page
        if let Some(w) = self.fetch32_fast(mach, pc0) {
            let lo = w as u16;
            if lo & 3 != 3 {
                self.pc = pc0.wrapping_add(2);
                match self.exec16(mach, lo) {
                    Ok(()) | Err(Trap { cause: u32::MAX, .. }) => {}
                    Err(t) => {
                        self.pc = pc0;
                        self.trap(t.cause, t.tval);
                    }
                }
            } else {
                self.pc = pc0.wrapping_add(4);
                match self.exec32(mach, w) {
                    Ok(()) => {}
                    Err(t) => {
                        self.pc = pc0;
                        self.trap(t.cause, t.tval);
                    }
                }
            }
            self.x[0] = 0;
            self.instret += 1;
            return;
        }
        match self.fetch16(mach, pc0) {
            Err(t) => {
                self.trap(t.cause, t.tval);
                return;
            }
            Ok(lo) => {
                if lo & 3 != 3 {
                    // compressed
                    self.pc = pc0.wrapping_add(2);
                    match self.exec16(mach, lo) {
                        Ok(()) | Err(Trap { cause: u32::MAX, .. }) => {}
                        Err(t) => {
                            self.pc = pc0;
                            self.trap(t.cause, t.tval);
                        }
                    }
                } else {
                    match self.fetch16(mach, pc0.wrapping_add(2)) {
                        Err(t) => {
                            self.trap(t.cause, t.tval);
                            return;
                        }
                        Ok(hi) => {
                            let instr = (hi as u32) << 16 | lo as u32;
                            self.pc = pc0.wrapping_add(4);
                            match self.exec32(mach, instr) {
                                Ok(()) => {}
                                Err(t) => {
                                    self.pc = pc0;
                                    self.trap(t.cause, t.tval);
                                }
                            }
                        }
                    }
                }
            }
        }
        self.x[0] = 0;
        self.instret += 1;
    }

    // ---- RV32C: expand to 32-bit equivalents and dispatch ----
    fn exec16(&mut self, mach: &mut Machine, c: u16) -> Result<(), Trap> {
        let cu = c as u32;
        let op = cu & 3;
        let f3 = (cu >> 13) & 7;
        // immediate helpers
        let r_dp = ((cu >> 2) & 7) as usize + 8; // rd' (quadrant 0)
        let r_s1p = ((cu >> 7) & 7) as usize + 8; // rs1'
        match (op, f3) {
            (0, 0) => {
                // c.addi4spn: nzuimm[5:4|9:6|2|3] -> addi rd', x2, nzuimm
                let imm = ((cu >> 1) & 0x3c0) | ((cu >> 7) & 0x30) | ((cu >> 2) & 0x8) | ((cu >> 4) & 0x4);
                if imm == 0 {
                    return Err(Trap::ex(EX_ILLEGAL, cu));
                }
                let rd = r_dp;
                self.x[rd] = self.x[2].wrapping_add(imm);
                Ok(())
            }
            (0, 2) => {
                // c.lw: uimm[5:3|2|6]
                let imm = ((cu << 1) & 0x40) | ((cu >> 7) & 0x38) | ((cu >> 4) & 0x4);
                let addr = self.x[r_s1p].wrapping_add(imm);
                let v = self.load(mach, addr, 4, false)?;
                self.x[r_dp] = v;
                Ok(())
            }
            (0, 6) => {
                // c.sw
                let imm = ((cu << 1) & 0x40) | ((cu >> 7) & 0x38) | ((cu >> 4) & 0x4);
                let addr = self.x[r_s1p].wrapping_add(imm);
                self.store(mach, addr, 4, self.x[r_dp])
            }
            (1, 0) => {
                // c.addi / c.nop
                let rd = ((cu >> 7) & 31) as usize;
                let imm = sext(((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20), 6);
                self.x[rd] = self.x[rd].wrapping_add(imm as u32);
                Ok(())
            }
            (1, 1) => {
                // c.jal (RV32)
                let imm = cj_imm(cu);
                let target = self.pc.wrapping_sub(2).wrapping_add(imm as u32);
                self.x[1] = self.pc;
                self.pc = target;
                Ok(())
            }
            (1, 2) => {
                // c.li
                let rd = ((cu >> 7) & 31) as usize;
                let imm = sext(((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20), 6);
                self.x[rd] = imm as u32;
                Ok(())
            }
            (1, 3) => {
                let rd = ((cu >> 7) & 31) as usize;
                if rd == 2 {
                    // c.addi16sp
                    let imm = sext(
                        ((cu >> 3) & 0x200)
                            | ((cu >> 2) & 0x10)
                            | ((cu << 1) & 0x40)
                            | ((cu << 4) & 0x180)
                            | ((cu << 3) & 0x20),
                        10,
                    );
                    if imm == 0 {
                        return Err(Trap::ex(EX_ILLEGAL, cu));
                    }
                    self.x[2] = self.x[2].wrapping_add(imm as u32);
                } else if rd != 0 {
                    // c.lui
                    let imm = sext((((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20)) << 12, 18);
                    self.x[rd] = imm as u32;
                } else {
                    return Err(Trap::ex(EX_ILLEGAL, cu));
                }
                Ok(())
            }
            (1, 4) => {
                let f2 = (cu >> 10) & 3;
                match f2 {
                    0 | 1 => {
                        // c.srli / c.srai
                        let sh = ((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20);
                        if f2 == 0 {
                            self.x[r_s1p] = self.x[r_s1p] >> sh;
                        } else {
                            self.x[r_s1p] = (self.x[r_s1p] as i32 >> sh) as u32;
                        }
                    }
                    2 => {
                        // c.andi
                        let imm = sext(((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20), 6);
                        self.x[r_s1p] &= imm as u32;
                    }
                    _ => {
                        // register ops
                        let f6 = cu >> 10 & 0x3f;
                        match f6 {
                            0b100011 => match (cu >> 5) & 3 {
                                0 => self.x[r_s1p] = self.x[r_s1p].wrapping_sub(self.x[r_dp]),
                                1 => self.x[r_s1p] ^= self.x[r_dp],
                                2 => self.x[r_s1p] |= self.x[r_dp],
                                _ => self.x[r_s1p] &= self.x[r_dp],
                            },
                            _ => return Err(Trap::ex(EX_ILLEGAL, cu)),
                        }
                    }
                }
                Ok(())
            }
            (1, 5) => {
                // c.j
                let imm = cj_imm(cu);
                self.pc = self.pc.wrapping_sub(2).wrapping_add(imm as u32);
                Ok(())
            }
            (1, 6) | (1, 7) => {
                // c.beqz / c.bnez
                // CB imm[8|4:3|7:6|2:1|5] = inst[12|11:10|6:5|4:3|2]
                let imm = sext(
                    ((cu >> 4) & 0x100)
                        | ((cu >> 7) & 0x18)
                        | ((cu << 1) & 0xc0)
                        | ((cu >> 2) & 0x6)
                        | ((cu << 3) & 0x20),
                    9,
                );
                let take = if f3 == 6 { self.x[r_s1p] == 0 } else { self.x[r_s1p] != 0 };
                if take {
                    self.pc = self.pc.wrapping_sub(2).wrapping_add(imm as u32);
                }
                Ok(())
            }
            (2, 0) => {
                // c.slli
                let rd = ((cu >> 7) & 31) as usize;
                let sh = ((cu >> 2) & 0x1f) | ((cu >> 7) & 0x20);
                self.x[rd] = self.x[rd] << sh;
                Ok(())
            }
            (2, 2) => {
                // c.lwsp
                let rd = ((cu >> 7) & 31) as usize;
                if rd == 0 {
                    return Err(Trap::ex(EX_ILLEGAL, cu));
                }
                let imm = ((cu << 4) & 0xc0) | ((cu >> 7) & 0x20) | ((cu >> 2) & 0x1c);
                let addr = self.x[2].wrapping_add(imm);
                let v = self.load(mach, addr, 4, false)?;
                self.x[rd] = v;
                Ok(())
            }
            (2, 4) => {
                let rs2 = ((cu >> 2) & 31) as usize;
                let rd = ((cu >> 7) & 31) as usize;
                let bit12 = cu >> 12 & 1;
                match (bit12, rd == 0, rs2 == 0) {
                    (0, false, true) => {
                        // c.jr
                        self.pc = self.x[rd] & !1;
                    }
                    (0, false, false) => {
                        // c.mv
                        self.x[rd] = self.x[rs2];
                    }
                    (1, true, true) => {
                        // c.ebreak
                        return Err(Trap::ex(EX_BREAKPOINT, self.pc.wrapping_sub(2)));
                    }
                    (1, false, true) => {
                        // c.jalr
                        let t = self.x[rd] & !1;
                        self.x[1] = self.pc;
                        self.pc = t;
                    }
                    (1, false, false) => {
                        // c.add
                        self.x[rd] = self.x[rd].wrapping_add(self.x[rs2]);
                    }
                    _ => return Err(Trap::ex(EX_ILLEGAL, cu)),
                }
                Ok(())
            }
            (2, 6) => {
                // c.swsp
                let imm = ((cu >> 7) & 0x3c) | ((cu >> 1) & 0xc0);
                let addr = self.x[2].wrapping_add(imm);
                self.store(mach, addr, 4, self.x[((cu >> 2) & 31) as usize])
            }
            _ => Err(Trap::ex(EX_ILLEGAL, cu)),
        }
    }

    // ---- RV32IMA + Zicsr + privilege ----
    fn exec32(&mut self, mach: &mut Machine, instr: u32) -> Result<(), Trap> {
        let opcode = instr & 0x7f;
        let rd = ((instr >> 7) & 31) as usize;
        let f3 = (instr >> 12) & 7;
        let rs1 = ((instr >> 15) & 31) as usize;
        let rs2 = ((instr >> 20) & 31) as usize;
        let f7 = instr >> 25;
        match opcode {
            0x37 => self.x[rd] = instr & 0xffff_f000,                       // LUI
            0x17 => self.x[rd] = self.pc.wrapping_sub(4).wrapping_add(instr & 0xffff_f000), // AUIPC
            0x6f => {
                // JAL: imm[20|10:1|11|19:12] = instr[31|30:21|20|19:12]
                let imm = sext(
                    (instr >> 20 & 0x7fe)
                        | (instr >> 9 & 0x800)
                        | (instr & 0xff000)
                        | (instr >> 11 & 0x100000),
                    21,
                );
                self.x[rd] = self.pc;
                self.pc = self.pc.wrapping_sub(4).wrapping_add(imm as u32);
            }
            0x67 => {
                // JALR
                let imm = sext(instr >> 20, 12);
                let t = self.x[rs1].wrapping_add(imm as u32) & !1;
                self.x[rd] = self.pc;
                self.pc = t;
            }
            0x63 => {
                // branches
                let imm = sext(
                    (instr >> 20 & 0x7e0)
                        | (instr >> 7 & 0x1e)
                        | (instr << 4 & 0x800)
                        | (instr >> 19 & 0x1000),
                    13,
                );
                let (a, b) = (self.x[rs1], self.x[rs2]);
                let take = match f3 {
                    0 => a == b,
                    1 => a != b,
                    4 => (a as i32) < (b as i32),
                    5 => (a as i32) >= (b as i32),
                    6 => a < b,
                    7 => a >= b,
                    _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
                };
                if take {
                    self.pc = self.pc.wrapping_sub(4).wrapping_add(imm as u32);
                }
            }
            0x03 => {
                // loads
                let imm = sext(instr >> 20, 12);
                let addr = self.x[rs1].wrapping_add(imm as u32);
                let (size, sign) = match f3 {
                    0 => (1, true),
                    1 => (2, true),
                    2 => (4, true),
                    4 => (1, false),
                    5 => (2, false),
                    _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
                };
                self.x[rd] = self.load(mach, addr, size, sign)?;
            }
            0x23 => {
                // stores
                let imm = sext((instr >> 25 << 5) | (instr >> 7 & 31), 12);
                let addr = self.x[rs1].wrapping_add(imm as u32);
                let size = match f3 {
                    0 => 1,
                    1 => 2,
                    2 => 4,
                    _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
                };
                self.store(mach, addr, size, self.x[rs2])?;
            }
            0x13 => {
                // OP-IMM
                let imm = sext(instr >> 20, 12);
                let sh = (instr >> 20) & 31;
                let a = self.x[rs1];
                self.x[rd] = match f3 {
                    0 => a.wrapping_add(imm as u32),
                    1 => {
                        if f7 != 0 {
                            return Err(Trap::ex(EX_ILLEGAL, instr));
                        }
                        a << sh
                    }
                    2 => ((a as i32) < imm) as u32,
                    3 => (a < imm as u32) as u32,
                    4 => a ^ (imm as u32),
                    5 => {
                        if f7 == 0x20 {
                            (a as i32 >> sh) as u32
                        } else if f7 == 0 {
                            a >> sh
                        } else {
                            return Err(Trap::ex(EX_ILLEGAL, instr));
                        }
                    }
                    6 => a | (imm as u32),
                    _ => a & (imm as u32),
                };
            }
            0x33 => {
                // OP
                let (a, b) = (self.x[rs1], self.x[rs2]);
                self.x[rd] = match f7 {
                    0x00 => match f3 {
                        0 => a.wrapping_add(b),
                        1 => a << (b & 31),
                        2 => ((a as i32) < (b as i32)) as u32,
                        3 => (a < b) as u32,
                        4 => a ^ b,
                        5 => a >> (b & 31),
                        6 => a | b,
                        _ => a & b,
                    },
                    0x20 => match f3 {
                        0 => a.wrapping_sub(b),
                        5 => (a as i32 >> (b & 31)) as u32,
                        _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
                    },
                    0x01 => {
                        // M extension
                        match f3 {
                            0 => a.wrapping_mul(b),                        // MUL
                            1 => (((a as i32 as i64) * (b as i32 as i64)) >> 32) as u32, // MULH
                            2 => ((a as i32 as i128 * b as i128) >> 32) as u64 as u32, // MULHSU
                            3 => (((a as u64) * (b as u64)) >> 32) as u32, // MULHU
                            4 => {
                                if b == 0 {
                                    u32::MAX
                                } else if a == 0x8000_0000 && b == u32::MAX {
                                    a
                                } else {
                                    ((a as i32) / (b as i32)) as u32
                                }
                            }
                            5 => {
                                if b == 0 {
                                    u32::MAX
                                } else {
                                    a / b
                                }
                            }
                            6 => {
                                if b == 0 {
                                    a
                                } else if a == 0x8000_0000 && b == u32::MAX {
                                    0
                                } else {
                                    ((a as i32) % (b as i32)) as u32
                                }
                            }
                            _ => {
                                if b == 0 {
                                    a
                                } else {
                                    a % b
                                }
                            }
                        }
                    }
                    // Zkn scalar AES (VexRiscv AesZknPlugin): aes32esi/esmi/dsi/dsmi.
                    // Encoding "SS10DM1 rs2 rs1 000 rd 0110011": byte select SS is in
                    // funct7[6:5] (instr[31:30]), D=instr[27] decrypt, M=instr[26] middle
                    // round; rs2 is a REAL source register. Semantics:
                    //   rd = rs1 ^ transform(rs2.byte[bs])   (NOT the ratified-spec form)
                    // funct7 bits 4,3,0 are the fixed "10...1" pattern, so
                    // `f7 & 0x19 == 0x11` recognises all twelve encodings at once.
                    n if n & 0x19 == 0x11 => {
                        if f3 != 0 {
                            return Err(Trap::ex(EX_ILLEGAL, instr));
                        }
                        let shamt = ((f7 >> 5) & 3) * 8;
                        let byte = ((b >> shamt) & 0xff) as usize;
                        // *si: SBox byte only, placed at byte position.
                        // *smi: SBox byte through the MixColumns row, rotated into place
                        // (the row word is a pure function of the input byte: tabled).
                        let t = match f7 & 0x6 {
                            0x0 => (AES_SBOX[byte] as u32) << shamt,
                            0x2 => AES_ENC_MC[byte].rotate_left(shamt),
                            0x4 => (AES_SBOX_INV[byte] as u32) << shamt,
                            _ => AES_DEC_MC[byte].rotate_left(shamt),
                        };
                        a ^ t
                    }
                    _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
                };
            }
            0x0f => {
                // FENCE / FENCE.I / VexRiscv custom dcache flush (0x500f):
                // all NOPs for our single-hart, cache-less core
            }
            0x2f => {
                // A extension
                let f5 = f7 >> 2;
                let addr = self.x[rs1];
                match f5 {
                    0x02 => {
                        // LR.W
                        if f3 != 2 || rs2 != 0 {
                            return Err(Trap::ex(EX_ILLEGAL, instr));
                        }
                        let v = self.load(mach, addr, 4, false)?;
                        self.reservation = addr;
                        self.x[rd] = v;
                    }
                    0x03 => {
                        // SC.W
                        if f3 != 2 {
                            return Err(Trap::ex(EX_ILLEGAL, instr));
                        }
                        if self.reservation == addr && addr != 0 {
                            self.store(mach, addr, 4, self.x[rs2])?;
                            self.x[rd] = 0;
                        } else {
                            self.x[rd] = 1;
                        }
                        self.reservation = 0;
                    }
                    _ => {
                        if f3 != 2 {
                            return Err(Trap::ex(EX_ILLEGAL, instr));
                        }
                        let old = self.load(mach, addr, 4, false)?;
                        let b = self.x[rs2];
                        let new = match f5 {
                            0x01 => b,                             // AMOSWAP
                            0x00 => old.wrapping_add(b),           // AMOADD
                            0x04 => old ^ b,                       // AMOXOR
                            0x0c => old & b,                       // AMOAND
                            0x08 => old | b,                       // AMOOR
                            0x10 => (old as i32).min(b as i32) as u32,   // AMOMIN
                            0x14 => (old as i32).max(b as i32) as u32,   // AMOMAX
                            0x18 => old.min(b),                    // AMOMINU
                            0x1c => old.max(b),                    // AMOMAXU
                            _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
                        };
                        self.store(mach, addr, 4, new)?;
                        self.x[rd] = old;
                    }
                }
            }
            0x73 => {
                // SYSTEM
                match f3 {
                    0 => {
                        let imm = instr >> 20;
                        match imm {
                            0x000 => {
                                // ECALL
                                let cause = match self.prv {
                                    PRV_U => EX_ECALL_U,
                                    PRV_S => EX_ECALL_S,
                                    _ => EX_ECALL_M,
                                };
                                return Err(Trap::ex(cause, 0));
                            }
                            0x001 => return Err(Trap::ex(EX_BREAKPOINT, self.pc.wrapping_sub(4))),
                            0x302 => {
                                // MRET
                                let m = &mut self.csr[CSR_MSTATUS];
                                let mpie = *m & MSTATUS_MPIE;
                                let mpp = (*m >> 11) & 3;
                                *m = (*m & !(MSTATUS_MIE | MSTATUS_MPIE | MSTATUS_MPP))
                                    | (if mpie != 0 { MSTATUS_MIE } else { 0 })
                                    | MSTATUS_MPIE;
                                self.prv = mpp as u8;
                                self.pc = self.csr[CSR_MEPC];
                                self.reservation = 0;
                            }
                            0x102 => {
                                // SRET
                                if self.prv < PRV_S
                                    || (self.prv == PRV_S
                                        && self.csr[CSR_MSTATUS] & MSTATUS_TVM != 0)
                                {
                                    return Err(Trap::ex(EX_ILLEGAL, instr));
                                }
                                let m = &mut self.csr[CSR_MSTATUS];
                                let spie = *m & MSTATUS_SPIE;
                                let spp = *m & MSTATUS_SPP;
                                *m = (*m & !(MSTATUS_SIE | MSTATUS_SPIE | MSTATUS_SPP))
                                    | (if spie != 0 { MSTATUS_SIE } else { 0 })
                                    | MSTATUS_SPIE;
                                self.prv = if spp != 0 { PRV_S } else { PRV_U };
                                self.pc = self.csr[CSR_SEPC];
                                self.reservation = 0;
                            }
                            0x105 => {
                                // WFI
                                self.last_wfi_pc = self.pc.wrapping_sub(4);
                                self.wfi = true;
                            }
                            0x120 => {
                                // SFENCE.VMA
                                if self.prv < PRV_S
                                    || (self.prv == PRV_S
                                        && self.csr[CSR_MSTATUS] & MSTATUS_TVM != 0)
                                {
                                    return Err(Trap::ex(EX_ILLEGAL, instr));
                                }
                                self.flush_tlb();
                            }
                            0x002 => {
                                // URET (N extension rarely used; treat as illegal)
                                return Err(Trap::ex(EX_ILLEGAL, instr));
                            }
                            _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
                        }
                    }
                    1 | 2 | 3 | 5 | 6 | 7 => {
                        // CSR ops
                        let addr = (instr >> 20) as usize & 0xfff;
                        // privilege check: top 2 bits of csr addr encode lowest prv.
                        // VexRiscv ExternalInterruptArray custom CSRs (0x9C0,
                        // 0xBC0, 0xDC0, 0xFC0) are NOT gated by those bits —
                        // xous-log writes 0xBC0 (mim) from S-mode.
                        let custom_irq = matches!(addr, CSR_SIM | CSR_MIM | CSR_SPEND | CSR_MPEND);
                        if !custom_irq && ((addr >> 8) & 3) > self.prv as usize {
                            return Err(Trap::ex(EX_ILLEGAL, instr));
                        }
                        let write = match f3 {
                            1 | 5 => true,              // CSRRW(I)
                            _ => rs1 != 0,              // CSRRS/C only write if rs1 != x0
                        };
                        if write && (addr >> 10) & 3 == 3 {
                            return Err(Trap::ex(EX_ILLEGAL, instr)); // read-only CSR
                        }
                        let old = self.csr_read(addr, mach)?;
                        let src = if f3 >= 5 { rs1 as u32 } else { self.x[rs1] };
                        if write {
                            let v = match f3 & 3 {
                                1 => src,
                                2 => old | src,
                                _ => old & !src,
                            };
                            self.csr_write(addr, v);
                        }
                        if rd != 0 {
                            self.x[rd] = old;
                        }
                    }
                    _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
                }
            }
            _ => return Err(Trap::ex(EX_ILLEGAL, instr)),
        }
        Ok(())
    }
}

#[inline]
fn ext(c: char) -> u32 {
    1 << ((c as u32) - ('a' as u32))
}

// ---- Zkn AES helpers ----
#[inline]
const fn aes_xtime(x: u32) -> u32 {
    (x << 1 & 0xff) ^ if x & 0x80 != 0 { 0x1b } else { 0 }
}

const fn aes_gf_mul(mut a: u32, mut b: u32) -> u32 {
    let mut r = 0;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = aes_xtime(a);
        b >>= 1;
    }
    r
}

/// MixColumns row word for the aes32esmi transform, indexed by the raw input
/// byte (SBox applied inside). Rotated by 8*bs at execute time.
static AES_ENC_MC: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let sb = AES_SBOX[i] as u32;
        let x = aes_xtime(sb);
        let y = x ^ sb;
        t[i] = y << 24 | sb << 16 | sb << 8 | x;
        i += 1;
    }
    t
};

/// InvMixColumns row word for aes32dsmi, indexed by the raw input byte.
static AES_DEC_MC: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let sb = AES_SBOX_INV[i] as u32;
        t[i] = aes_gf_mul(sb, 0x0b) << 24
            | aes_gf_mul(sb, 0x0d) << 16
            | aes_gf_mul(sb, 0x09) << 8
            | aes_gf_mul(sb, 0x0e);
        i += 1;
    }
    t
};

static AES_SBOX: [u8; 256] = [
    0x63, 0x7c, 0x77, 0x7b, 0xf2, 0x6b, 0x6f, 0xc5, 0x30, 0x01, 0x67, 0x2b, 0xfe, 0xd7, 0xab, 0x76,
    0xca, 0x82, 0xc9, 0x7d, 0xfa, 0x59, 0x47, 0xf0, 0xad, 0xd4, 0xa2, 0xaf, 0x9c, 0xa4, 0x72, 0xc0,
    0xb7, 0xfd, 0x93, 0x26, 0x36, 0x3f, 0xf7, 0xcc, 0x34, 0xa5, 0xe5, 0xf1, 0x71, 0xd8, 0x31, 0x15,
    0x04, 0xc7, 0x23, 0xc3, 0x18, 0x96, 0x05, 0x9a, 0x07, 0x12, 0x80, 0xe2, 0xeb, 0x27, 0xb2, 0x75,
    0x09, 0x83, 0x2c, 0x1a, 0x1b, 0x6e, 0x5a, 0xa0, 0x52, 0x3b, 0xd6, 0xb3, 0x29, 0xe3, 0x2f, 0x84,
    0x53, 0xd1, 0x00, 0xed, 0x20, 0xfc, 0xb1, 0x5b, 0x6a, 0xcb, 0xbe, 0x39, 0x4a, 0x4c, 0x58, 0xcf,
    0xd0, 0xef, 0xaa, 0xfb, 0x43, 0x4d, 0x33, 0x85, 0x45, 0xf9, 0x02, 0x7f, 0x50, 0x3c, 0x9f, 0xa8,
    0x51, 0xa3, 0x40, 0x8f, 0x92, 0x9d, 0x38, 0xf5, 0xbc, 0xb6, 0xda, 0x21, 0x10, 0xff, 0xf3, 0xd2,
    0xcd, 0x0c, 0x13, 0xec, 0x5f, 0x97, 0x44, 0x17, 0xc4, 0xa7, 0x7e, 0x3d, 0x64, 0x5d, 0x19, 0x73,
    0x60, 0x81, 0x4f, 0xdc, 0x22, 0x2a, 0x90, 0x88, 0x46, 0xee, 0xb8, 0x14, 0xde, 0x5e, 0x0b, 0xdb,
    0xe0, 0x32, 0x3a, 0x0a, 0x49, 0x06, 0x24, 0x5c, 0xc2, 0xd3, 0xac, 0x62, 0x91, 0x95, 0xe4, 0x79,
    0xe7, 0xc8, 0x37, 0x6d, 0x8d, 0xd5, 0x4e, 0xa9, 0x6c, 0x56, 0xf4, 0xea, 0x65, 0x7a, 0xae, 0x08,
    0xba, 0x78, 0x25, 0x2e, 0x1c, 0xa6, 0xb4, 0xc6, 0xe8, 0xdd, 0x74, 0x1f, 0x4b, 0xbd, 0x8b, 0x8a,
    0x70, 0x3e, 0xb5, 0x66, 0x48, 0x03, 0xf6, 0x0e, 0x61, 0x35, 0x57, 0xb9, 0x86, 0xc1, 0x1d, 0x9e,
    0xe1, 0xf8, 0x98, 0x11, 0x69, 0xd9, 0x8e, 0x94, 0x9b, 0x1e, 0x87, 0xe9, 0xce, 0x55, 0x28, 0xdf,
    0x8c, 0xa1, 0x89, 0x0d, 0xbf, 0xe6, 0x42, 0x68, 0x41, 0x99, 0x2d, 0x0f, 0xb0, 0x54, 0xbb, 0x16,
];

static AES_SBOX_INV: [u8; 256] = [
    0x52, 0x09, 0x6a, 0xd5, 0x30, 0x36, 0xa5, 0x38, 0xbf, 0x40, 0xa3, 0x9e, 0x81, 0xf3, 0xd7, 0xfb,
    0x7c, 0xe3, 0x39, 0x82, 0x9b, 0x2f, 0xff, 0x87, 0x34, 0x8e, 0x43, 0x44, 0xc4, 0xde, 0xe9, 0xcb,
    0x54, 0x7b, 0x94, 0x32, 0xa6, 0xc2, 0x23, 0x3d, 0xee, 0x4c, 0x95, 0x0b, 0x42, 0xfa, 0xc3, 0x4e,
    0x08, 0x2e, 0xa1, 0x66, 0x28, 0xd9, 0x24, 0xb2, 0x76, 0x5b, 0xa2, 0x49, 0x6d, 0x8b, 0xd1, 0x25,
    0x72, 0xf8, 0xf6, 0x64, 0x86, 0x68, 0x98, 0x16, 0xd4, 0xa4, 0x5c, 0xcc, 0x5d, 0x65, 0xb6, 0x92,
    0x6c, 0x70, 0x48, 0x50, 0xfd, 0xed, 0xb9, 0xda, 0x5e, 0x15, 0x46, 0x57, 0xa7, 0x8d, 0x9d, 0x84,
    0x90, 0xd8, 0xab, 0x00, 0x8c, 0xbc, 0xd3, 0x0a, 0xf7, 0xe4, 0x58, 0x05, 0xb8, 0xb3, 0x45, 0x06,
    0xd0, 0x2c, 0x1e, 0x8f, 0xca, 0x3f, 0x0f, 0x02, 0xc1, 0xaf, 0xbd, 0x03, 0x01, 0x13, 0x8a, 0x6b,
    0x3a, 0x91, 0x11, 0x41, 0x4f, 0x67, 0xdc, 0xea, 0x97, 0xf2, 0xcf, 0xce, 0xf0, 0xb4, 0xe6, 0x73,
    0x96, 0xac, 0x74, 0x22, 0xe7, 0xad, 0x35, 0x85, 0xe2, 0xf9, 0x37, 0xe8, 0x1c, 0x75, 0xdf, 0x6e,
    0x47, 0xf1, 0x1a, 0x71, 0x1d, 0x29, 0xc5, 0x89, 0x6f, 0xb7, 0x62, 0x0e, 0xaa, 0x18, 0xbe, 0x1b,
    0xfc, 0x56, 0x3e, 0x4b, 0xc6, 0xd2, 0x79, 0x20, 0x9a, 0xdb, 0xc0, 0xfe, 0x78, 0xcd, 0x5a, 0xf4,
    0x1f, 0xdd, 0xa8, 0x33, 0x88, 0x07, 0xc7, 0x31, 0xb1, 0x12, 0x10, 0x59, 0x27, 0x80, 0xec, 0x5f,
    0x60, 0x51, 0x7f, 0xa9, 0x19, 0xb5, 0x4a, 0x0d, 0x2d, 0xe5, 0x7a, 0x9f, 0x93, 0xc9, 0x9c, 0xef,
    0xa0, 0xe0, 0x3b, 0x4d, 0xae, 0x2a, 0xf5, 0xb0, 0xc8, 0xeb, 0xbb, 0x3c, 0x83, 0x53, 0x99, 0x61,
    0x17, 0x2b, 0x04, 0x7e, 0xba, 0x77, 0xd6, 0x26, 0xe1, 0x69, 0x14, 0x63, 0x55, 0x21, 0x0c, 0x7d,
];

#[inline]
fn sext(v: u32, bits: u32) -> i32 {
    let shift = 32 - bits;
    ((v << shift) as i32) >> shift
}

#[inline]
fn cj_imm(cu: u32) -> i32 {
    sext(
        ((cu >> 1) & 0x800)
            | ((cu >> 7) & 0x10)
            | ((cu >> 1) & 0x300)
            | ((cu << 2) & 0x400)
            | ((cu >> 1) & 0x40)
            | ((cu << 1) & 0x80)
            | ((cu >> 2) & 0xe)
            | ((cu << 3) & 0x20),
        12,
    )
}

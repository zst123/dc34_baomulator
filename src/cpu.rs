//! RV32IMAC + Zicsr CPU interpreter with M/S/U privilege and Sv32 MMU.
//! Single-hart, in-order, cycle-inaccurate. Aimed at VexRiscv-class cores
//! as used on the Baochip-1x SoC.

use crate::bus::Machine;
use crate::dec::{self, Op};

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

/// `Cpu::fc_tag` value meaning "no cached fetch page".
const FC_EMPTY: u64 = u64::MAX;

/// Entries in the translation-off page cache (see `translate`). Direct-mapped
/// on the physical page number; agent-DATA measured 99.2% hits at 16 entries
/// against 81.4% at one, over the full 3e9 boot.
const BARE_SIZE: usize = 16;

// ---- decoded-block cache ----

/// Direct-mapped block table size (entries). Blocks are keyed by the PHYSICAL
/// address of their first instruction, so the same code reached through two
/// different mappings shares one decode and a write through any mapping is
/// caught by a single physical-page check.
const NBLK: usize = 1 << 14;
/// Longest run of instructions decoded into one block.
const MAX_BLOCK_OPS: usize = 48;
/// Decoded-op arena cap; hitting it recycles the whole cache.
const OPS_CAP: usize = 1 << 20;

#[derive(Clone, Copy)]
struct BlkEnt {
    pa: u32,
    /// `Machine::code_gen` when this entry was built; any mismatch = stale.
    gen: u32,
    start: u32,
    n: u32,
}

/// Decoded-instruction cache: a flat arena of [`Op`]s plus a direct-mapped
/// index from physical address to the straight-line run starting there.
///
/// Invalidation is O(1): `Machine::code_gen` is bumped and every entry (and the
/// arena itself) becomes unreachable, so no table has to be walked or cleared.
struct Blocks {
    ops: Vec<Op>,
    tab: Box<[BlkEnt]>,
    /// `code_gen` the arena contents belong to
    gen: u32,
}

impl Blocks {
    fn new() -> Blocks {
        Blocks {
            ops: Vec::new(),
            tab: vec![BlkEnt { pa: 0, gen: 0, start: 0, n: 0 }; NBLK].into_boxed_slice(),
            gen: 0,
        }
    }
}

pub struct Cpu {
    /// Integer register file. **33 entries**: the decoder rewrites a
    /// destination of `x0` to index 32, a scratch slot nothing ever reads, so
    /// the hot path drops the "re-zero x0 after every instruction" store.
    /// `x[0]` therefore stays 0 forever and sources need no special case.
    pub x: [u32; 33],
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
    /// Translation-off page cache: physical page number → `page_slice` result.
    /// Needs no invalidation condition — the physical map is fixed after
    /// `Machine::new` — but `flush_tlb` clears it anyway so a cached host page
    /// can never outlive the `Machine` it came from.
    bare_tag: [u32; BARE_SIZE],
    bare_region: [u32; BARE_SIZE],
    bare_roff: [u32; BARE_SIZE],
    tlb_i: [TlbEntry; TLB_SIZE],
    tlb_d: [TlbEntry; TLB_SIZE],
    /// Instruction-fetch page cache. Valid only while (vpn, satp, prv) all
    /// match, and only for pages that live wholly inside a plain memory
    /// region, so a hit skips both the page walk and the physical routing.
    /// Cleared by `flush_tlb` (satp write / SFENCE.VMA) like the TLB.
    /// `fc_tag` packs the whole validity condition — satp, page number and
    /// privilege — into one u64 (see `fc_tag_for`), so the check is a single
    /// load and compare instead of four and invalidation is a single store of
    /// `FC_EMPTY`. It cannot collide with a real tag, whose bits 54.. are 0.
    fc_tag: u64,
    fc_region: u32,
    fc_off: u32,
    /// physical base address of the cached fetch page (block-cache key input)
    fc_ppn: u32,
    blocks: Blocks,
    /// Host backing store resolved by the last `translate` call. Kept in the
    /// struct rather than returned so the hot translate path can stay a
    /// register-sized `Result<u32, Trap>`.
    xl_region: u32,
    xl_roff: u32,
    /// Where the previous `run_slice` was cut off *by its instruction budget*,
    /// so the next one can carry on inside the same decoded block. See
    /// `save_resume`; `resume_pc == 0` means nothing is saved.
    resume_pc: u32,
    resume_i: u32,
    resume_end: u32,
    resume_gen: u32,
    pub stat_blocks: u64,
    pub stat_builds: u64,
    /// Instrumentation: slices that carried on inside a block instead of
    /// re-entering it.
    pub stat_resumes: u64,
}

impl Cpu {
    pub fn new(reset_pc: u32) -> Cpu {
        let mut cpu = Cpu {
            x: [0; 33],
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
            bare_tag: [u32::MAX; BARE_SIZE],
            bare_region: [NO_REGION; BARE_SIZE],
            bare_roff: [0; BARE_SIZE],
            tlb_i: [TlbEntry::default(); TLB_SIZE],
            tlb_d: [TlbEntry::default(); TLB_SIZE],
            fc_tag: FC_EMPTY,
            fc_region: 0,
            fc_off: 0,
            fc_ppn: 0,
            blocks: Blocks::new(),
            xl_region: NO_REGION,
            xl_roff: 0,
            resume_pc: 0,
            resume_i: 0,
            resume_end: 0,
            resume_gen: 0,
            stat_blocks: 0,
            stat_builds: 0,
            stat_resumes: 0,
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
        self.fc_tag = FC_EMPTY;
        // Not strictly required — `bare_*` is keyed on a *physical* page and
        // the memory map never changes after `Machine::new` — but clearing it
        // here means no cached host page can outlive the `Machine` it came from
        // if a Cpu is ever reused (the debug harnesses build both together).
        self.bare_tag = [u32::MAX; BARE_SIZE];
        // A saved mid-block position is keyed on the *virtual* pc, so it only
        // means anything while the mapping that produced it stands.
        self.resume_pc = 0;
    }

    // ---- Sv32 translation ----
    /// Translate `vaddr`. As a side effect `self.xl_region` / `self.xl_roff`
    /// describe the host backing store of the page (`NO_REGION` = device
    /// aperture, use the `*_phys` routing).
    ///
    /// Inlined into `load`/`store`/`fetch16_slow`/`fetch_page` on purpose: the
    /// overwhelming majority of calls are answered by the TLB or the bare-mode
    /// page cache, and as one out-of-line function every one of them paid a
    /// call plus a prologue and epilogue that exist only for the walk. The walk
    /// itself stays out of line.
    #[inline(always)]
    fn translate(
        &mut self,
        mach: &mut Machine,
        vaddr: u32,
        acc: u8, // 0=fetch 1=read 2=write
    ) -> Result<u32, Trap> {
        let satp = self.csr[CSR_SATP];
        let use_vm = satp & 0x8000_0000 != 0 && self.prv <= PRV_S;
        if !use_vm {
            // Translation off: `page_slice` is a pure function of the fixed
            // memory map, so cache it. This is not a rare path — every M-mode
            // trap handler and the whole loader run bare — and each call
            // otherwise re-ran the OWC range test, the addr>>16 region lookup
            // and the page-fit test, four dependent loads deep.
            let vpn = vaddr >> 12;
            let i = (vpn as usize) & (BARE_SIZE - 1);
            if self.bare_tag[i] == vpn {
                self.xl_region = self.bare_region[i];
                self.xl_roff = self.bare_roff[i];
                return Ok(vaddr);
            }
            let (region, roff) = mach.page_slice(vaddr).unwrap_or((NO_REGION, 0));
            self.bare_tag[i] = vpn;
            self.bare_region[i] = region;
            self.bare_roff[i] = roff;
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
        self.translate_walk(mach, vaddr, acc, satp, sum, mxr)
    }

    /// TLB-miss half of `translate`: the Sv32 page walk, the A/D update and the
    /// TLB fill. Out of line so the fast path stays small enough to inline.
    #[inline(never)]
    fn translate_walk(
        &mut self,
        mach: &mut Machine,
        vaddr: u32,
        acc: u8,
        satp: u32,
        sum: bool,
        mxr: bool,
    ) -> Result<u32, Trap> {
        let vpn = vaddr >> 12;
        let idx = (vpn as usize) & (TLB_SIZE - 1);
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
            self.trap_regs = Some(self.x[..32].try_into().unwrap());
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
        let old = self.csr[CSR_MIP];
        let mip = (old & !hw) | (mip_ext & hw);
        if mip != old {
            self.csr[CSR_MIP] = mip;
        }
        let pending = mip & self.csr[CSR_MIE];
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
    /// The fetch page cache's whole validity condition as one comparable word:
    /// satp in bits 63..32, page number in 31..2, privilege in 1..0.
    #[inline(always)]
    fn fc_tag_for(&self, vaddr: u32) -> u64 {
        ((self.csr[CSR_SATP] as u64) << 32) | ((vaddr >> 12) as u64) << 2 | self.prv as u64
    }

    #[inline]
    fn fetch16(&mut self, mach: &mut Machine, vaddr: u32) -> Result<u16, Trap> {
        if self.fc_tag == self.fc_tag_for(vaddr) {
            let o = (self.fc_off + (vaddr & 0xffe)) as usize;
            let d = mach.region_bytes(self.fc_region);
            return Ok(u16::from_le_bytes([d[o], d[o + 1]]));
        }
        self.fetch16_slow(mach, vaddr)
    }

    fn fetch16_slow(&mut self, mach: &mut Machine, vaddr: u32) -> Result<u16, Trap> {
        let pa = self.translate(mach, vaddr, 0)?;
        let (region, roff) = (self.xl_region, self.xl_roff);
        if region != NO_REGION {
            self.fc_tag = self.fc_tag_for(vaddr);
            self.fc_region = region;
            self.fc_off = roff;
            self.fc_ppn = pa & !0xfff;
            let o = (roff + (vaddr & 0xffe)) as usize;
            let d = mach.region_bytes(region);
            return Ok(u16::from_le_bytes([d[o], d[o + 1]]));
        }
        self.fc_tag = FC_EMPTY;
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

    // ---- decoded-block engine ----
    //
    // Instructions are decoded once into `dec::Op`s, chained into straight-line
    // blocks keyed by the PHYSICAL address of the first instruction, and
    // re-executed from there. `run_slice` walks a block with a tight loop; the
    // per-instruction fetch, decode, immediate extraction and dispatch chain of
    // the old `step`/`exec16`/`exec32` are gone.

    #[inline]
    fn note_pc(&mut self, pc: u32) {
        self.pc_ring[self.pc_ring_pos & 4095] = pc;
        self.pc_ring_pos = self.pc_ring_pos.wrapping_add(1);
    }

    /// Resolve the host page backing `self.pc`, as (region, page offset,
    /// physical page base). `Ok(None)` means the page is not plain memory (a
    /// device aperture) and must go through the two-halfword fetch path.
    #[inline]
    fn fetch_page(&mut self, mach: &mut Machine) -> Result<Option<(u32, u32, u32)>, Trap> {
        let pc = self.pc;
        if self.fc_tag == self.fc_tag_for(pc) {
            return Ok(Some((self.fc_region, self.fc_off, self.fc_ppn)));
        }
        let pa = self.translate(mach, pc, 0)?;
        let region = self.xl_region;
        if region == NO_REGION {
            self.fc_tag = FC_EMPTY;
            return Ok(None);
        }
        let roff = self.xl_roff;
        self.fc_tag = self.fc_tag_for(pc);
        self.fc_region = region;
        self.fc_off = roff;
        self.fc_ppn = pa & !0xfff;
        Ok(Some((region, roff, pa & !0xfff)))
    }

    /// Decoded block starting at physical address `pa`, building it on a miss.
    /// `None` when the first instruction is a 32-bit word straddling the page
    /// end (the caller falls back to the two-halfword path).
    #[inline]
    fn find_or_build(
        &mut self,
        mach: &mut Machine,
        pa: u32,
        region: u32,
        page_off: u32,
    ) -> Option<(u32, u32)> {
        let idx = ((pa >> 1) as usize) & (NBLK - 1);
        let e = self.blocks.tab[idx];
        if e.gen == mach.code_gen && e.pa == pa {
            return Some((e.start, e.n));
        }
        self.build_block(mach, pa, region, page_off, idx)
    }

    #[inline(never)]
    fn build_block(
        &mut self,
        mach: &mut Machine,
        pa: u32,
        region: u32,
        page_off: u32,
        idx: usize,
    ) -> Option<(u32, u32)> {
        // Flag the page first: "a block exists ⇒ its page is flagged" is what
        // makes write invalidation airtight.
        self.stat_builds += 1;
        mach.mark_code_page(pa);
        if self.blocks.ops.len() + MAX_BLOCK_OPS > OPS_CAP {
            mach.invalidate_code();
        }
        let gen = mach.code_gen;
        if self.blocks.gen != gen {
            self.blocks.ops.clear();
            self.blocks.gen = gen;
        }
        let start = self.blocks.ops.len() as u32;
        let n = {
            let d = mach.region_bytes(region);
            dec::build_block(&mut self.blocks.ops, d, page_off, pa & 0xfff, MAX_BLOCK_OPS)
        };
        if n == 0 {
            return None;
        }
        self.blocks.tab[idx] = BlkEnt { pa, gen, start, n };
        Some((start, n))
    }

    /// Advance past `op`, execute it, and take any trap it raises.
    #[inline]
    fn run_op(&mut self, mach: &mut Machine, op: Op, pc: u32) {
        self.pc = pc.wrapping_add(op.width());
        if let Err(t) = self.exec_op(mach, op, pc) {
            self.pc = pc;
            self.trap(t.cause, t.tval);
        }
        self.instret += 1;
    }

    /// One instruction fetched a halfword at a time — used for pages that are
    /// not plain memory and for a 32-bit instruction straddling a page end.
    fn step_uncached(&mut self, mach: &mut Machine) {
        let pc0 = self.pc;
        let lo = match self.fetch16(mach, pc0) {
            Ok(v) => v,
            Err(t) => {
                self.trap(t.cause, t.tval);
                return;
            }
        };
        let op = if lo & 3 != 3 {
            dec::decode16(lo as u32)
        } else {
            match self.fetch16(mach, pc0.wrapping_add(2)) {
                Ok(hi) => dec::decode32((hi as u32) << 16 | lo as u32),
                Err(t) => {
                    self.trap(t.cause, t.tval);
                    return;
                }
            }
        };
        self.run_op(mach, op, pc0);
    }

    /// Fetch/decode/execute exactly one instruction at `self.pc`.
    fn exec_one(&mut self, mach: &mut Machine) {
        let pc0 = self.pc;
        match self.fetch_page(mach) {
            Err(t) => self.trap(t.cause, t.tval),
            Ok(None) => self.step_uncached(mach),
            Ok(Some((region, page_off, ppn))) => {
                let pa = ppn | (pc0 & 0xfff);
                match self.find_or_build(mach, pa, region, page_off) {
                    None => self.step_uncached(mach),
                    Some((start, _)) => {
                        let op = self.blocks.ops[start as usize];
                        self.run_op(mach, op, pc0);
                    }
                }
            }
        }
    }

    /// Execute one instruction (or take a pending interrupt). `mip_ext` carries
    /// device-driven interrupt pending bits (MTIP/MEIP/MSIP/SEIP).
    pub fn step(&mut self, mach: &mut Machine, mip_ext: u32) {
        if self.wfi {
            // sleep until any enabled interrupt is pending
            let merged = self.csr[CSR_MIP]
                | (mip_ext & ((1 << IRQ_M_TIMER) | (1 << IRQ_M_EXT) | (1 << IRQ_S_EXT)));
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
        // The pc ring is debug-only instrumentation: a 4-byte store into a
        // 16 KiB circular buffer on EVERY instruction, for a view nothing but
        // the debug bins read. Off by default (`emu_pc_ring_enable`).
        if self.pc_ring_on {
            let p = self.pc;
            self.note_pc(p);
        }
        self.exec_one(mach);
    }

    /// Run up to `budget` instructions, advancing device time by `ns` per
    /// instruction. Returns (instructions retired, "ended asleep" flag).
    ///
    /// This is `step` + `Machine::tick`, `budget` times, with the interrupt
    /// evaluation hoisted to block boundaries — which is **exact**, not an
    /// approximation, because nothing inside a block can change its outcome:
    ///
    /// * `mip_ext` is fixed for the whole call (the caller re-samples it on the
    ///   same cadence it always did);
    /// * every instruction that can alter `mip`/`mie`/`mstatus`/`prv`/`satp` —
    ///   all of SYSTEM, i.e. CSR ops, ECALL/EBREAK, MRET/SRET, WFI, SFENCE —
    ///   ends its block, so the check runs again before the next one;
    /// * a taken branch or any trap leaves the block through the `pc` check
    ///   below, which also re-runs the check.
    ///
    /// Device time still advances once per instruction, so `settle` replays
    /// exactly as before.
    ///
    /// `budget` is an interrupt-sampling window (64 instructions), not a block
    /// length, so it usually expires in the *middle* of a block. Picking the
    /// block up again from its middle is what `resume_pc` is for — see
    /// `save_resume` for why doing it the obvious way was expensive.
    pub fn run_slice(
        &mut self,
        mach: &mut Machine,
        mip_ext: u32,
        budget: u32,
        ns: u64,
    ) -> (u32, u32) {
        let mut n = 0u32;
        let mut asleep = 0u32;
        // Consume any saved mid-block position. Taking it here means a stale
        // one can never survive a slice: it is only ever re-armed below.
        let rpc = core::mem::take(&mut self.resume_pc);
        let mut resume =
            if rpc != 0 { Some((rpc, self.resume_i, self.resume_end, self.resume_gen)) } else { None };
        'outer: while n < budget {
            if self.wfi {
                let merged = self.csr[CSR_MIP]
                    | (mip_ext & ((1 << IRQ_M_TIMER) | (1 << IRQ_M_EXT) | (1 << IRQ_S_EXT)));
                if merged & self.csr[CSR_MIE] == 0 {
                    // Asleep with nothing pending. Skip to the instant a device
                    // could actually raise a line, rather than creeping forward
                    // in arbitrary 2048-instruction lumps.
                    //
                    // The old `tick(ns * 2048)` had two problems. It overshot:
                    // a 20.48 us quantum means a timer whose deadline falls
                    // inside it fires up to 20 us late, every time. And the
                    // quantum was invented, not derived — it existed only to
                    // stop an idle core burning host CPU at 10 ns a step.
                    //
                    // `next_irq_dt` is exact: only TICKTIMER and TIMER0 have
                    // time-driven interrupt outputs (see Soc::irq_cache), so
                    // nothing else can wake the core while it sits here. Jump
                    // exactly to the earlier of the two and let the caller
                    // re-sample: `mip_ext` is fixed for this call, so we must
                    // return for the wake-up to be seen.
                    //
                    // u64::MAX means nothing is armed and no amount of elapsed
                    // time can wake the core — only host input or an MMIO write
                    // can. Fall back to the old quantum there; it is bounded
                    // work, and the browser paces wall-clock time separately.
                    let dt = mach.next_irq_dt();
                    self.instret += 1;
                    n += 1;
                    asleep = 1;
                    if dt == u64::MAX {
                        mach.tick(ns * 2048);
                        continue;
                    }
                    mach.tick(dt.max(ns));
                    break;
                }
                self.wfi = false;
            }
            if self.check_interrupts(mip_ext) {
                self.instret += 1;
                n += 1;
                mach.tick(ns);
                asleep = 0;
                continue;
            }
            let mut pc = self.pc;
            // Carrying on inside the block the previous slice was cut off in.
            // Nothing has retired since, so the translation that produced it is
            // still in force; `pc` is re-checked anyway (a trap taken by
            // `check_interrupts` just above moves it) and so is `code_gen`,
            // above, which covers any invalidation of the decoded code.
            let (mut i, end) = match resume.take() {
                Some((rpc, ri, rend, rgen)) if rpc == pc && rgen == mach.code_gen => {
                    self.stat_resumes += 1;
                    (ri, rend)
                }
                _ => {
                    let (start, cnt) = match self.fetch_page(mach) {
                        Err(t) => {
                            // instruction page fault: `instret` does not advance
                            self.trap(t.cause, t.tval);
                            n += 1;
                            mach.tick(ns);
                            asleep = 0;
                            continue;
                        }
                        Ok(None) => {
                            if self.pc_ring_on {
                                self.note_pc(pc);
                            }
                            self.step_uncached(mach);
                            n += 1;
                            mach.tick(ns);
                            asleep = 0;
                            continue;
                        }
                        Ok(Some((region, page_off, ppn))) => {
                            let pa = ppn | (pc & 0xfff);
                            match self.find_or_build(mach, pa, region, page_off) {
                                Some(v) => v,
                                None => {
                                    if self.pc_ring_on {
                                        self.note_pc(pc);
                                    }
                                    self.step_uncached(mach);
                                    n += 1;
                                    mach.tick(ns);
                                    asleep = 0;
                                    continue;
                                }
                            }
                        }
                    };
                    self.stat_blocks += 1;
                    (start, start + cnt)
                }
            };
            asleep = 0;
            let gen = mach.code_gen;
            // Device time owed for instructions already retired in this block.
            // Handing it over in one lump is exact as long as nothing observes
            // device state in between, so the batch is flushed before every op
            // that can reach the bus or read a device-backed CSR (everything
            // from `K_MEM_FIRST` up) and on every exit from the block.
            let mut pend = 0u64;
            while i < end && n < budget {
                let op = self.blocks.ops[i as usize];
                let mem = op.kind >= dec::K_MEM_FIRST;
                if mem && pend != 0 {
                    mach.tick_n(ns * pend, pend);
                    pend = 0;
                }
                if self.pc_ring_on {
                    self.note_pc(pc);
                }
                let npc = pc.wrapping_add(op.width());
                self.pc = npc;
                if let Err(t) = self.exec_op(mach, op, pc) {
                    self.pc = pc;
                    self.trap(t.cause, t.tval);
                }
                self.instret += 1;
                n += 1;
                pend += 1;
                // taken branch, jump or trap: leave the block and re-evaluate
                if self.pc != npc {
                    mach.tick_n(ns * pend, pend);
                    continue 'outer;
                }
                // This store (or the DMA it kicked off) may have rewritten the
                // code we are in the middle of executing. Bailing out re-looks
                // up the block, which the generation bump has already
                // invalidated, so the rest is decoded from the new bytes.
                if mem && mach.code_gen != gen {
                    mach.tick_n(ns * pend, pend);
                    continue 'outer;
                }
                pc = npc;
                i += 1;
            }
            if pend != 0 {
                mach.tick_n(ns * pend, pend);
            }
            if i < end {
                // The budget expired mid-block. Remember where, so the next
                // slice picks the block up from here.
                //
                // This is pure caching — it changes no emulated state — but it
                // is worth a lot, because the obvious alternative is what the
                // code used to do: look the block up by the *physical address
                // of its middle*, miss, and **build a second block** covering
                // the tail. At a 64-instruction sampling window and 12.6
                // instructions per block entry that happens once per window, so
                // the cache filled with suffix blocks: 80 M block entries per
                // 1e9 instructions instead of 49 M, 5.4x the block builds, and
                // — because the decoded-op arena then fills 1.8x faster and
                // recycling it invalidates *everything* — 1.8x the full-cache
                // invalidations, each followed by a re-decode storm.
                self.resume_pc = pc;
                self.resume_i = i;
                self.resume_end = end;
                self.resume_gen = gen;
            }
        }
        (n, asleep)
    }

    /// Execute one decoded op. `pc` is the address of the instruction itself;
    /// `self.pc` has already been advanced past it.
    fn exec_op(&mut self, mach: &mut Machine, op: Op, pc: u32) -> Result<(), Trap> {
        let k = op.kind;
        // Publish the current pc/satp for the bus, which uses them for the
        // write watchpoint and the device access logs. Only bus-touching ops
        // can observe them, so the other ~76% of instructions skip the stores.
        if k.wrapping_sub(dec::K_MEM_FIRST) <= dec::K_MEM_LAST - dec::K_MEM_FIRST {
            mach.cur_pc = pc;
            mach.satp = self.csr[CSR_SATP];
        }
        let rd = (op.rd & 63) as usize; // 32 = the x0-discard slot
        let rs1 = op.rs1 as usize;
        let rs2 = op.rs2 as usize;
        let imm = op.imm as u32;
        match k {
            dec::K_ADD => self.x[rd] = self.x[rs1].wrapping_add(self.x[rs2]),
            dec::K_SUB => self.x[rd] = self.x[rs1].wrapping_sub(self.x[rs2]),
            dec::K_SLL => self.x[rd] = self.x[rs1] << (self.x[rs2] & 31),
            dec::K_SLT => self.x[rd] = ((self.x[rs1] as i32) < (self.x[rs2] as i32)) as u32,
            dec::K_SLTU => self.x[rd] = (self.x[rs1] < self.x[rs2]) as u32,
            dec::K_XOR => self.x[rd] = self.x[rs1] ^ self.x[rs2],
            dec::K_SRL => self.x[rd] = self.x[rs1] >> (self.x[rs2] & 31),
            dec::K_SRA => self.x[rd] = (self.x[rs1] as i32 >> (self.x[rs2] & 31)) as u32,
            dec::K_OR => self.x[rd] = self.x[rs1] | self.x[rs2],
            dec::K_AND => self.x[rd] = self.x[rs1] & self.x[rs2],
            dec::K_ADDI => self.x[rd] = self.x[rs1].wrapping_add(imm),
            dec::K_SLTI => self.x[rd] = ((self.x[rs1] as i32) < op.imm) as u32,
            dec::K_SLTIU => self.x[rd] = (self.x[rs1] < imm) as u32,
            dec::K_XORI => self.x[rd] = self.x[rs1] ^ imm,
            dec::K_ORI => self.x[rd] = self.x[rs1] | imm,
            dec::K_ANDI => self.x[rd] = self.x[rs1] & imm,
            dec::K_SLLI => self.x[rd] = self.x[rs1] << imm,
            dec::K_SRLI => self.x[rd] = self.x[rs1] >> imm,
            dec::K_SRAI => self.x[rd] = (self.x[rs1] as i32 >> imm) as u32,
            dec::K_LUI => self.x[rd] = imm,
            dec::K_AUIPC => self.x[rd] = pc.wrapping_add(imm),
            dec::K_BEQ => {
                if self.x[rs1] == self.x[rs2] {
                    self.pc = pc.wrapping_add(imm);
                }
            }
            dec::K_BNE => {
                if self.x[rs1] != self.x[rs2] {
                    self.pc = pc.wrapping_add(imm);
                }
            }
            dec::K_BLT => {
                if (self.x[rs1] as i32) < (self.x[rs2] as i32) {
                    self.pc = pc.wrapping_add(imm);
                }
            }
            dec::K_BGE => {
                if (self.x[rs1] as i32) >= (self.x[rs2] as i32) {
                    self.pc = pc.wrapping_add(imm);
                }
            }
            dec::K_BLTU => {
                if self.x[rs1] < self.x[rs2] {
                    self.pc = pc.wrapping_add(imm);
                }
            }
            dec::K_BGEU => {
                if self.x[rs1] >= self.x[rs2] {
                    self.pc = pc.wrapping_add(imm);
                }
            }
            dec::K_MUL => self.x[rd] = self.x[rs1].wrapping_mul(self.x[rs2]),
            dec::K_MULH => {
                self.x[rd] =
                    (((self.x[rs1] as i32 as i64) * (self.x[rs2] as i32 as i64)) >> 32) as u32
            }
            dec::K_MULHSU => {
                self.x[rd] =
                    ((self.x[rs1] as i32 as i128 * self.x[rs2] as i128) >> 32) as u64 as u32
            }
            dec::K_MULHU => {
                self.x[rd] = (((self.x[rs1] as u64) * (self.x[rs2] as u64)) >> 32) as u32
            }
            dec::K_DIV => {
                let (a, b) = (self.x[rs1], self.x[rs2]);
                self.x[rd] = if b == 0 {
                    u32::MAX
                } else if a == 0x8000_0000 && b == u32::MAX {
                    a
                } else {
                    ((a as i32) / (b as i32)) as u32
                };
            }
            dec::K_DIVU => {
                let (a, b) = (self.x[rs1], self.x[rs2]);
                self.x[rd] = if b == 0 { u32::MAX } else { a / b };
            }
            dec::K_REM => {
                let (a, b) = (self.x[rs1], self.x[rs2]);
                self.x[rd] = if b == 0 {
                    a
                } else if a == 0x8000_0000 && b == u32::MAX {
                    0
                } else {
                    ((a as i32) % (b as i32)) as u32
                };
            }
            dec::K_REMU => {
                let (a, b) = (self.x[rs1], self.x[rs2]);
                self.x[rd] = if b == 0 { a } else { a % b };
            }
            // Zkn scalar AES: rd = rs1 ^ transform(rs2.byte[bs]); `imm` is the
            // byte-lane shift (0/8/16/24).
            dec::K_AES_ESI => {
                let b = ((self.x[rs2] >> imm) & 0xff) as usize;
                self.x[rd] = self.x[rs1] ^ ((AES_SBOX[b] as u32) << imm);
            }
            dec::K_AES_ESMI => {
                let b = ((self.x[rs2] >> imm) & 0xff) as usize;
                self.x[rd] = self.x[rs1] ^ AES_ENC_MC[b].rotate_left(imm);
            }
            dec::K_AES_DSI => {
                let b = ((self.x[rs2] >> imm) & 0xff) as usize;
                self.x[rd] = self.x[rs1] ^ ((AES_SBOX_INV[b] as u32) << imm);
            }
            dec::K_AES_DSMI => {
                let b = ((self.x[rs2] >> imm) & 0xff) as usize;
                self.x[rd] = self.x[rs1] ^ AES_DEC_MC[b].rotate_left(imm);
            }
            dec::K_LB => {
                let a = self.x[rs1].wrapping_add(imm);
                self.x[rd] = self.load(mach, a, 1, true)?;
            }
            dec::K_LH => {
                let a = self.x[rs1].wrapping_add(imm);
                self.x[rd] = self.load(mach, a, 2, true)?;
            }
            dec::K_LW => {
                let a = self.x[rs1].wrapping_add(imm);
                self.x[rd] = self.load(mach, a, 4, true)?;
            }
            dec::K_LBU => {
                let a = self.x[rs1].wrapping_add(imm);
                self.x[rd] = self.load(mach, a, 1, false)?;
            }
            dec::K_LHU => {
                let a = self.x[rs1].wrapping_add(imm);
                self.x[rd] = self.load(mach, a, 2, false)?;
            }
            dec::K_SB => {
                let a = self.x[rs1].wrapping_add(imm);
                self.store(mach, a, 1, self.x[rs2])?;
            }
            dec::K_SH => {
                let a = self.x[rs1].wrapping_add(imm);
                self.store(mach, a, 2, self.x[rs2])?;
            }
            dec::K_SW => {
                let a = self.x[rs1].wrapping_add(imm);
                self.store(mach, a, 4, self.x[rs2])?;
            }
            dec::K_LR => {
                let a = self.x[rs1];
                let v = self.load(mach, a, 4, false)?;
                self.reservation = a;
                self.x[rd] = v;
            }
            dec::K_SC => {
                let a = self.x[rs1];
                if self.reservation == a && a != 0 {
                    self.store(mach, a, 4, self.x[rs2])?;
                    self.x[rd] = 0;
                } else {
                    self.x[rd] = 1;
                }
                self.reservation = 0;
            }
            dec::K_AMOSWAP
            | dec::K_AMOADD
            | dec::K_AMOXOR
            | dec::K_AMOAND
            | dec::K_AMOOR
            | dec::K_AMOMIN
            | dec::K_AMOMAX
            | dec::K_AMOMINU
            | dec::K_AMOMAXU => {
                let a = self.x[rs1];
                let old = self.load(mach, a, 4, false)?;
                let b = self.x[rs2];
                let new = match k {
                    dec::K_AMOSWAP => b,
                    dec::K_AMOADD => old.wrapping_add(b),
                    dec::K_AMOXOR => old ^ b,
                    dec::K_AMOAND => old & b,
                    dec::K_AMOOR => old | b,
                    dec::K_AMOMIN => (old as i32).min(b as i32) as u32,
                    dec::K_AMOMAX => (old as i32).max(b as i32) as u32,
                    dec::K_AMOMINU => old.min(b),
                    _ => old.max(b),
                };
                self.store(mach, a, 4, new)?;
                self.x[rd] = old;
            }
            dec::K_JAL => {
                self.x[rd] = self.pc;
                self.pc = pc.wrapping_add(imm);
            }
            dec::K_JALR => {
                let t = self.x[rs1].wrapping_add(imm) & !1;
                self.x[rd] = self.pc;
                self.pc = t;
            }
            dec::K_ECALL => {
                let cause = match self.prv {
                    PRV_U => EX_ECALL_U,
                    PRV_S => EX_ECALL_S,
                    _ => EX_ECALL_M,
                };
                return Err(Trap::ex(cause, 0));
            }
            dec::K_EBREAK => return Err(Trap::ex(EX_BREAKPOINT, pc)),
            dec::K_MRET => {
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
            dec::K_SRET => {
                if self.prv < PRV_S
                    || (self.prv == PRV_S && self.csr[CSR_MSTATUS] & MSTATUS_TVM != 0)
                {
                    return Err(Trap::ex(EX_ILLEGAL, imm));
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
            dec::K_WFI => {
                self.last_wfi_pc = pc;
                self.wfi = true;
            }
            dec::K_SFENCE => {
                if self.prv < PRV_S
                    || (self.prv == PRV_S && self.csr[CSR_MSTATUS] & MSTATUS_TVM != 0)
                {
                    return Err(Trap::ex(EX_ILLEGAL, imm));
                }
                self.flush_tlb();
            }
            dec::K_CSR => {
                let addr = op.imm as usize;
                let f3 = op.rs2 as u32;
                // privilege check: top 2 bits of csr addr encode lowest prv.
                // VexRiscv ExternalInterruptArray custom CSRs (0x9C0, 0xBC0,
                // 0xDC0, 0xFC0) are NOT gated by those bits — xous-log writes
                // 0xBC0 (mim) from S-mode.
                let custom_irq = matches!(addr, CSR_SIM | CSR_MIM | CSR_SPEND | CSR_MPEND);
                let raw = ((addr as u32) << 20)
                    | ((op.rs1 as u32) << 15)
                    | (f3 << 12)
                    | (((rd as u32) & 31) << 7)
                    | 0x73;
                if !custom_irq && ((addr >> 8) & 3) > self.prv as usize {
                    return Err(Trap::ex(EX_ILLEGAL, raw));
                }
                let write = match f3 {
                    1 | 5 => true,  // CSRRW(I)
                    _ => rs1 != 0,  // CSRRS/C only write if rs1 != x0
                };
                if write && (addr >> 10) & 3 == 3 {
                    return Err(Trap::ex(EX_ILLEGAL, raw)); // read-only CSR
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
                if rd != 32 {
                    self.x[rd] = old;
                }
            }
            // FENCE and the VexRiscv custom dcache flush are NOPs for this
            // single-hart, cache-less core; FENCE.I additionally means the
            // decoded blocks may no longer match memory.
            dec::K_FENCE => {}
            dec::K_FENCEI => mach.invalidate_code(),
            _ => return Err(Trap::ex(EX_ILLEGAL, imm)),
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

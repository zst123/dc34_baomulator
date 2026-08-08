//! WASM interface for the Baomulator (Baochip-1x / DC34 badge emulator).
//! Plain extern "C" ABI — no wasm-bindgen; JS talks to linear memory directly.

pub mod bus;
pub mod cpu;
pub mod dec;

use bus::devices::sh1107;
use bus::Machine;
use cpu::Cpu;

/// DKPC node indices (row*4+col): (r0,c0)=Down, (r0,c1)=Select, (r0,c2)=Up,
/// (r1,c0)=Right, (r1,c1)=Left, (r1,c2)=Center — research/lcd-buttons.md.
/// (node, row, col) per host button index.
const BUTTONS: [(u8, u8, u8); 6] = [
    (0, 0, 0), // Down
    (1, 0, 1), // Select
    (2, 0, 2), // Up
    (4, 1, 0), // Right
    (5, 1, 1), // Left
    (6, 1, 2), // Center
];

pub struct Emulator {
    pub cpu: Cpu,
    pub mach: Machine,
    /// console (UART) output mirror, drained by the host
    pub console: Vec<u8>,
    /// LCD framebuffer mirror (RGBA8888, 128x128)
    pub fb: Vec<u8>,
    pub fb_dirty: bool,
    /// patch points: when pc == from, force pc = to (boot-hardening bypass,
    /// see PROGRESS_LOG.md — mirrors what a real chip's checks would pass)
    pub patches: Vec<(u32, u32, &'static str)>,
    /// stop emu_run early when pc == this (debug harnesses)
    pub break_pc: u32,
    /// debug: last user-mode pc per (ASID, stack page) — a direct-mapped table
    /// indexed by `asid * 64 + ((sp >> 12) & 63)`, so different threads of the
    /// same process land in different slots. Each entry is (pc, sp, insn
    /// index). A slot whose index stops advancing is a thread parked in a
    /// syscall, and its pc is the call site. Enabled by `emu_lastpc_enable`.
    pub lastpc: Option<Box<[(u32, u32, u64)]>>,
    /// debug: a0..a7 of the last U-mode `ecall` made from each `lastpc` slot,
    /// i.e. the syscall the thread is parked in (a0 = SysCallNumber).
    pub lastcall: Option<Box<[[u32; 8]]>>,
    /// global instruction counter, only maintained while `lastpc` is on
    pub insn_ctr: u64,
    /// Tier B: how many instructions may run between device-interrupt-line
    /// samples. 64 is the historical (and default) cadence and is what the
    /// golden console output was recorded with; raising it changes *when* an
    /// IRQ is taken and therefore the emulated timeline. Opt in with
    /// `emu_set_fast`.
    irq_sample_every: u32,
    kick1_dumped: bool,
}

impl Emulator {
    fn new() -> Box<Emulator> {
        let mach = Machine::new();
        let mut emu = Box::new(Emulator {
            cpu: Cpu::new(0x6006_0000),
            mach,
            console: Vec::new(),
            fb: vec![0; sh1107::WIDTH * sh1107::HEIGHT * 4],
            fb_dirty: true,
            patches: vec![],
            kick1_dumped: false,
            break_pc: 0,
            lastpc: None,
            lastcall: None,
            insn_ctr: 0,
            irq_sample_every: 64,
        });
        // OWC slot 81 (BoardType = 2/Oem) is initialized in the Soc's owc
        // shadow array — no RRAM preload needed.
        emu
    }

    fn dump_kick1(&mut self) {
        if self.mach.soc.combohash.kicks >= 1 && !self.kick1_dumped {
            self.kick1_dumped = true;
            let sp = self.cpu.x[2];
            let ra = self.cpu.x[1];
            let mut s = format!("[kick1] pc={:#x} ra={:#x} sp={:#x}\n", self.cpu.pc, ra, sp);
            for k in 0..2048u32 {
                let a = sp.wrapping_add(4 * k);
                let v = self.mach.read32_phys(a);
                if (0x6006_0000..0x6008_b200).contains(&v) {
                    s.push_str(&format!("  sp+{:#x} = {:#x}\n", 4 * k, v));
                }
            }
            self.console.extend_from_slice(s.as_bytes());
        }
    }

    fn sync_host(&mut self) {
        if !self.mach.soc.console.is_empty() {
            let mut bytes = core::mem::take(&mut self.mach.soc.console);
            self.console.append(&mut bytes);
            if self.console.len() > 1 << 20 {
                let keep = self.console.split_off(self.console.len() - (1 << 19));
                self.console = keep;
            }
        }
        if self.mach.soc.oled.dirty {
            self.fb.copy_from_slice(&self.mach.soc.oled.fb);
            self.mach.soc.oled.dirty = false;
            self.fb_dirty = true;
        }
    }

    /// Compute device-driven mip bits: VexRiscv custom pending (0xDC0) gated
    /// by the S/M masks (0x9C0/0xBC0) drives SEIP/MEIP.
    fn mip_ext(&mut self) -> u32 {
        let pending = self.mach.irq_pending();
        let mut v = 0;
        if pending & self.cpu.csr[cpu::CSR_SIM] != 0 {
            v |= 1 << cpu::IRQ_S_EXT;
        }
        if pending & self.cpu.csr[cpu::CSR_MIM] != 0 {
            v |= 1 << cpu::IRQ_M_EXT;
        }
        v
    }
}

// ---------- WASM exports ----------

#[no_mangle]
pub extern "C" fn emu_new() -> *mut Emulator {
    Box::into_raw(Emulator::new())
}

#[no_mangle]
pub extern "C" fn emu_alloc(len: usize) -> *mut u8 {
    let mut v: Vec<u8> = Vec::with_capacity(len);
    let p = v.as_mut_ptr();
    core::mem::forget(v);
    p
}

#[no_mangle]
pub extern "C" fn emu_free(ptr: *mut u8, len: usize) {
    unsafe { drop(Vec::from_raw_parts(ptr, 0, len)) }
}

/// Copy a chunk of `len` bytes (already written into wasm memory at `src`)
/// into machine memory at physical `addr`.
#[no_mangle]
pub extern "C" fn emu_load(e: *mut Emulator, addr: u32, src: *const u8, len: usize) -> bool {
    let e = unsafe { &mut *e };
    let bytes = unsafe { core::slice::from_raw_parts(src, len) };
    let ok = e.mach.load_bytes(addr, bytes);
    if ok && addr == 0x6006_0000 && len >= 768 {
        // Mirror the loader's sigblock into BOOT1_START (0x6002_0000). The
        // IniS (swap-resident) sigcheck reads its verifying key record from
        // boot1's sigblock (phase1.rs: `pk_src = BOOT1_START as *const
        // SignatureInFlash`); boot1 itself is factory-flashed and not
        // distributed, but its pubkey record is the same initial factory key
        // set (bao1/bao2/beta/dev) the loader's own sigblock carries.
        e.mach.load_bytes(0x6002_0000, &bytes[..768]);
    }
    ok
}

#[no_mangle]
pub extern "C" fn emu_set_log_sce(e: *mut Emulator, on: bool) {
    unsafe { &mut *e }.mach.soc.log_sce = on;
}

#[no_mangle]
pub extern "C" fn emu_set_pc(e: *mut Emulator, pc: u32) {
    unsafe { &mut *e }.cpu.pc = pc;
}

/// Press/release a badge button (index 0..5: Down, Select, Up, Right, Left,
/// Center).
#[no_mangle]
pub extern "C" fn emu_set_button(e: *mut Emulator, idx: u32, pressed: bool) {
    let e = unsafe { &mut *e };
    if let Some(&(node, row, col)) = BUTTONS.get(idx as usize) {
        // let the peripherals catch up *before* the event lands, so the wire
        // propagation (DKPC -> AOFR -> IRQARRAY2) happens on the following
        // tick exactly as it would without deferred time
        e.mach.settle();
        let now_ms = (e.mach.time_ns() / 1_000_000) as u32;
        e.mach.soc.dkpc.key_event(node, pressed, now_ms);
        e.mach.soc.iox.set_button_matrix(row, col, pressed);
        // these reach around the bus, so the memoized interrupt aggregate has
        // to be told; without this a wake-on-keypress can be missed entirely
        e.mach.irq_invalidate();
    }
}

/// Drive an external IOX pin level. `port` is 0..5 = A..F, `bit` is 0..15.
/// Out-of-range ports/bits are ignored by `Iox::set_pin`.
///
/// This is the host-side model of what is physically attached to a pin, i.e.
/// it only shows through where the firmware has NOT enabled the output driver
/// (`pins = (out & oe) | (inputs & !oe)`), which is correct for real inputs.
///
/// Needed to exercise the power-management path, which cannot be reached
/// otherwise (see PROGRESS_LOG "NEXT SESSION"):
///   - **VBUS = port A bit 4.** Reads high at reset, so dc34-console's
///     `power.rs:297` resets the idle timer on every poll and the 60 s idle
///     timeout can never fire. Drive it low to let the screen time out.
///   - **badge-type pins** feed `read_badgetype_pins()`; all-high yields
///     `BadgeType::None` -> `FactoryNew` -> `VaultMode::FactoryTest`, which
///     maps to `(false, 0)` = power management DISABLED. So VBUS alone is not
///     enough — the badge-type pins must be driven too.
#[no_mangle]
pub extern "C" fn emu_set_pin(e: *mut Emulator, port: u32, bit: u32, level: bool) {
    let e = unsafe { &mut *e };
    e.mach.settle();
    e.mach.soc.iox.set_pin(port as usize, bit as u8, level);
    // reaches around the bus — see `emu_set_button`
    e.mach.irq_invalidate();
}

/// Read back the resolved level of an IOX pin (output drive, external input
/// and the port F button matrix all applied) — the same value the firmware
/// would see reading GPIOIN. Returns false for out-of-range ports.
#[no_mangle]
pub extern "C" fn emu_get_pin(e: *mut Emulator, port: u32, bit: u32) -> bool {
    if port >= 6 {
        return false;
    }
    let pins = unsafe { &mut *e }.mach.soc.iox.read(0x178 + port * 4);
    pins >> (bit & 15) & 1 == 1
}

/// Run up to `max_insns` instructions, advancing virtual time by
/// `ns_per_insn` nanoseconds each. Fast-forwards the clock while the CPU
/// sleeps in WFI. Returns 1 if the CPU ended the slice asleep, else 0.
///
/// The body is monomorphized on the two loop-invariant switches that are off
/// in every non-debug run: the per-instruction debug slots (`patches`,
/// `lastpc`/`lastcall`) and the breakpoint. Left as runtime tests they cost a
/// reload of `e.cpu.pc` plus a pair of compares on every instruction, which is
/// measurable next to a `step` that is only ~950 bytes of code. As `const`
/// generics they vanish from the hot monomorphization entirely - the same
/// treatment the pc ring got in `Cpu::step` (commit 97e8e8b).
#[no_mangle]
pub extern "C" fn emu_run(e: *mut Emulator, max_insns: u32, ns_per_insn: u32) -> u32 {
    let e = unsafe { &mut *e };
    let mut asleep = 0;
    let mut mip = 0;
    let brk = e.break_pc;
    // Fast path: no breakpoint, no pc patches and no last-pc tracing, so the
    // whole per-instruction preamble collapses and the CPU can run decoded
    // blocks. Instruction-for-instruction identical to the loop below (see
    // `Cpu::run_slice`); the debug loop stays as the reference.
    if brk == 0 && e.patches.is_empty() && e.lastpc.is_none() {
        let step = e.irq_sample_every;
        let ns = ns_per_insn as u64;
        let mut i = 0u32;
        while i < max_insns {
            let budget = step.min(max_insns - i);
            let mip = e.mip_ext();
            let (n, a) = e.cpu.run_slice(&mut e.mach, mip, budget, ns);
            i += n;
            asleep = a;
        }
        e.mach.settle();
        e.dump_kick1();
        e.sync_host();
        return asleep;
    }
    for i in 0..max_insns {
        if brk != 0 && e.cpu.pc == brk {
            return 2; // breakpoint hit
        }
        // patch points (boot-hardening bypasses, see patches in Emulator::new)
        for &(from, to, _) in &e.patches {
            if e.cpu.pc == from {
                e.cpu.pc = to;
            }
        }
        // recompute device interrupt lines periodically (not per-instruction)
        if i & 63 == 0 {
            mip = e.mip_ext();
        }
        let mut slot = usize::MAX;
        if e.lastpc.is_some() {
            e.insn_ctr += 1;
            if e.cpu.prv == 0 {
                let asid = ((e.cpu.csr[cpu::CSR_SATP] >> 22) & 0x1ff) as usize;
                let sp = e.cpu.x[2];
                slot = asid * 64 + ((sp >> 12) & 63) as usize;
                let (pc, ctr) = (e.cpu.pc, e.insn_ctr);
                e.lastpc.as_mut().unwrap()[slot] = (pc, sp, ctr);
            }
        }
        let was_wfi = e.cpu.wfi;
        e.cpu.step(&mut e.mach, mip);
        if slot != usize::MAX && e.cpu.prv != 0 && e.cpu.csr[cpu::CSR_SCAUSE] == 8 {
            // U-mode ecall just trapped: a0..a7 are the Xous syscall args
            let mut args = [0u32; 8];
            args.copy_from_slice(&e.cpu.x[10..18]);
            if let Some(t) = e.lastcall.as_mut() {
                t[slot] = args;
            }
        }
        if was_wfi && e.cpu.wfi {
            // stayed asleep: fast-forward virtual time
            e.mach.tick(ns_per_insn as u64 * 2048);
            asleep = 1;
        } else {
            e.mach.tick(ns_per_insn as u64);
            asleep = 0;
        }
    }
    // settle at the slice boundary so any host inspection of device state
    // between `emu_run` calls sees a fully advanced machine
    e.mach.settle();
    e.dump_kick1();
    e.sync_host();
    asleep
}

/// How often the device interrupt lines are recomputed, in instructions. The
/// block structure below reproduces the old flat `i & 63 == 0` test exactly:
/// blocks start at instruction 0 of each slice and run `MIP_BLOCK` long, so
/// `mip_ext` fires on precisely the same instructions as before.
///
/// **This interval is emulated-behaviour-visible** - it decides when a device
/// interrupt can first be taken. Do not tune it for speed.
const MIP_BLOCK: u32 = 64;

/// Run one `emu_run` slice of at most `max_insns` instructions.
///
/// Shaped as an outer loop over `MIP_BLOCK`-instruction blocks around a tight
/// inner loop, rather than one flat loop carrying an `i & 63` test on every
/// instruction. The per-instruction ordering is identical to the flat version -
/// breakpoint test, patches, then (only on a block boundary) the `mip_ext`
/// refresh, then the instruction - which is why the block's first instruction
/// is peeled out above the inner loop: its two tests belong *before* the
/// refresh, and the inner loop runs them for the following instructions.
fn run_slice<const DBG: bool, const BRK: bool>(
    e: &mut Emulator,
    max_insns: u32,
    ns_per_insn: u32,
) -> u32 {
    let mut asleep = 0;
    let brk = e.break_pc;
    let ns = ns_per_insn as u64;
    // A patch can chain (pc == from -> to, where `to` is itself another
    // `from`), which the flat loop resolved one instruction at a time; skipping
    // instructions would skip those steps. Nothing else in the WFI batch below
    // depends on per-instruction work, so only patches inhibit it.
    let batch_wfi = !DBG || e.patches.is_empty();
    let mut i = 0u32;
    while i < max_insns {
        // ---- block boundary: `i` is a multiple of MIP_BLOCK ----
        if BRK && e.cpu.pc == brk {
            return 2; // breakpoint hit
        }
        if DBG {
            // patch points (boot-hardening bypasses, see `Emulator::patches`)
            for &(from, to, _) in &e.patches {
                if e.cpu.pc == from {
                    e.cpu.pc = to;
                }
            }
        }
        let mip = e.mip_ext();
        let end = i.saturating_add(MIP_BLOCK).min(max_insns);
        loop {
            let mut slot = usize::MAX;
            if DBG {
                if e.lastpc.is_some() {
                    e.insn_ctr += 1;
                    if e.cpu.prv == 0 {
                        let asid = ((e.cpu.csr[cpu::CSR_SATP] >> 22) & 0x1ff) as usize;
                        let sp = e.cpu.x[2];
                        slot = asid * 64 + ((sp >> 12) & 63) as usize;
                        let (pc, ctr) = (e.cpu.pc, e.insn_ctr);
                        e.lastpc.as_mut().unwrap()[slot] = (pc, sp, ctr);
                    }
                }
            }
            let was_wfi = e.cpu.wfi;
            e.cpu.step(&mut e.mach, mip);
            if DBG && slot != usize::MAX && e.cpu.prv != 0 && e.cpu.csr[cpu::CSR_SCAUSE] == 8 {
                // U-mode ecall just trapped: a0..a7 are the Xous syscall args
                let mut args = [0u32; 8];
                args.copy_from_slice(&e.cpu.x[10..18]);
                if let Some(t) = e.lastcall.as_mut() {
                    t[slot] = args;
                }
            }
            if was_wfi && e.cpu.wfi {
                // Stayed asleep. Fast-forward virtual time - and, since the CPU
                // is demonstrably parked, the rest of this block with it.
                //
                // Nothing the CPU can observe changes until `mip` is recomputed:
                // the wake test is `(csr[MIP] | mip_ext) & csr[MIE]`, both CSRs
                // can only be written by an instruction (and none retire while
                // asleep), and `pc` is frozen - so the breakpoint and patch
                // tests are frozen with it. Every remaining per-instruction
                // effect is a counter: `instret`, and the deferred (ns,
                // tick-call) pair the devices absorb in `settle`, which is
                // replay-exact under batching. So the run to the end of the
                // block collapses into closed form, leaving byte-identical
                // device state.
                //
                // This sits inside the already-cold "still asleep" arm on
                // purpose: the hot path pays nothing for it. (Idle is a rounding
                // error in the `boot_test` workload - 0.07% of instructions -
                // but a badge sitting on its idle UI is mostly WFI.)
                let stop = if batch_wfi { end } else { i + 1 };
                let n = (stop - i) as u64;
                e.cpu.instret += n - 1; // `step` already counted instruction `i`
                e.mach.tick_n(ns * 2048 * n, n);
                if DBG && n > 1 {
                    if e.lastpc.is_some() {
                        e.insn_ctr += n - 1;
                        if e.cpu.prv == 0 {
                            let sp = e.cpu.x[2];
                            let (pc, ctr) = (e.cpu.pc, e.insn_ctr);
                            // every skipped iteration rewrote this same slot;
                            // only the last write survives
                            e.lastpc.as_mut().unwrap()[slot] = (pc, sp, ctr);
                        }
                    }
                }
                asleep = 1;
                i = stop;
                break;
            }
            e.mach.tick(ns);
            asleep = 0;
            i += 1;
            if i >= end {
                break;
            }
            if BRK && e.cpu.pc == brk {
                return 2; // breakpoint hit
            }
            if DBG {
                for &(from, to, _) in &e.patches {
                    if e.cpu.pc == from {
                        e.cpu.pc = to;
                    }
                }
            }
        }
    }
    asleep
}

/// **Tier B, opt-in, OFF by default.** Widen the device-interrupt sampling
/// window from 64 instructions to 4096. This is the one knob that is *not*
/// semantically transparent: an IRQ raised by a peripheral is noticed later, so
/// the emulated timeline shifts and the golden console output changes. Only for
/// throughput-only uses (fast-forwarding to a state, headless soak runs); the
/// default 64 stays the regression oracle.
#[no_mangle]
pub extern "C" fn emu_set_fast(e: *mut Emulator, on: bool) {
    unsafe { &mut *e }.irq_sample_every = if on { 4096 } else { 64 };
}

/// Debug/perf instrumentation: how many times decoded code had to be thrown
/// away (fence.i, dcache flush, a write or DMA landing on a code page).
#[no_mangle]
pub extern "C" fn emu_code_inval(e: *mut Emulator) -> u64 {
    unsafe { &*e }.mach.code_inval
}

#[no_mangle]
pub extern "C" fn emu_stat_blocks(e: *mut Emulator) -> u64 { unsafe { &*e }.cpu.stat_blocks }
#[no_mangle]
pub extern "C" fn emu_stat_builds(e: *mut Emulator) -> u64 { unsafe { &*e }.cpu.stat_builds }
/// How many interrupt samples missed the memoized aggregate. The run loop asks
/// every `irq_sample_every` instructions; this is what it actually cost.
#[no_mangle]
pub extern "C" fn emu_stat_irq_recomputes(e: *mut Emulator) -> u64 {
    unsafe { &*e }.mach.soc.irq_recomputes
}
/// How many interrupt-sampling windows resumed inside the block they had cut in
/// half, instead of entering (and building) a block starting in its middle.
#[no_mangle]
pub extern "C" fn emu_stat_resumes(e: *mut Emulator) -> u64 { unsafe { &*e }.cpu.stat_resumes }

#[no_mangle]
pub extern "C" fn emu_time_ns(e: *mut Emulator) -> u64 {
    unsafe { &mut *e }.mach.time_ns()
}

// ---------- debug / inspection ----------

#[no_mangle]
pub extern "C" fn emu_dbg_pc(e: *mut Emulator) -> u32 {
    unsafe { &mut *e }.cpu.pc
}

#[no_mangle]
pub extern "C" fn emu_dbg_reg(e: *mut Emulator, idx: u32) -> u32 {
    unsafe { &mut *e }.cpu.x[(idx & 31) as usize]
}

#[no_mangle]
pub extern "C" fn emu_dbg_csr(e: *mut Emulator, addr: u32) -> u32 {
    unsafe { &mut *e }.cpu.csr[(addr & 0xfff) as usize]
}

#[no_mangle]
pub extern "C" fn emu_dbg_read32(e: *mut Emulator, addr: u32) -> u32 {
    unsafe { &mut *e }.mach.read32_phys(addr)
}

#[no_mangle]
pub extern "C" fn emu_dbg_read_va(e: *mut Emulator, va: u32) -> u32 {
    let e = unsafe { &mut *e };
    match e.cpu.translate_va(&mut e.mach, va) {
        Some(pa) => e.mach.read32_phys(pa),
        None => 0,
    }
}

#[no_mangle]
pub extern "C" fn emu_set_break_pc(e: *mut Emulator, pc: u32) {
    unsafe { &mut *e }.break_pc = pc;
}

#[no_mangle]
pub extern "C" fn emu_dbg_wfi_pc(e: *mut Emulator) -> u32 {
    unsafe { &*e }.cpu.last_wfi_pc
}

#[no_mangle]
pub extern "C" fn emu_dbg_prv(e: *mut Emulator) -> u32 {
    unsafe { &*e }.cpu.prv as u32
}

#[no_mangle]
pub extern "C" fn emu_dbg_wfi(e: *mut Emulator) -> bool {
    unsafe { &*e }.cpu.wfi
}

#[no_mangle]
pub extern "C" fn emu_dbg_irq_pending(e: *mut Emulator) -> u32 {
    unsafe { &mut *e }.mach.irq_pending()
}

#[no_mangle]
pub extern "C" fn emu_trap_reg(e: *mut Emulator, idx: u32) -> u32 {
    match &unsafe { &*e }.cpu.trap_regs {
        Some(r) => r[(idx & 31) as usize],
        None => 0,
    }
}

/// Enable/disable recording every pc into the debug pc ring. OFF by default:
/// the ring costs a store into a 16 KiB buffer on every instruction. Debug
/// bins that call `emu_pc_ring` must enable it first, otherwise they read a
/// ring that was never written.
#[no_mangle]
pub extern "C" fn emu_pc_ring_enable(e: *mut Emulator, on: bool) {
    unsafe { &mut *e }.cpu.pc_ring_on = on;
}

#[no_mangle]
pub extern "C" fn emu_pc_ring(e: *mut Emulator, idx: u32) -> u32 {
    let cpu = &unsafe { &*e }.cpu;
    let pos = cpu.pc_ring_pos.wrapping_sub(4096).wrapping_add(idx as usize) & 4095;
    cpu.pc_ring[pos]
}

#[no_mangle]
pub extern "C" fn emu_trap_count(e: *mut Emulator) -> u32 {
    unsafe { &*e }.cpu.trap_log.len() as u32
}

#[no_mangle]
pub extern "C" fn emu_watch_set(e: *mut Emulator, addr: u32) {
    unsafe { &mut *e }.mach.watch_addr = addr;
}

#[no_mangle]
pub extern "C" fn emu_watch_set_range(e: *mut Emulator, lo: u32, hi: u32) {
    let e = unsafe { &mut *e };
    e.mach.watch_lo = lo;
    e.mach.watch_hi = hi;
}

/// Debug: DKPC counters (pushes, pops, irq edges).
#[no_mangle]
pub extern "C" fn emu_dbg_dkpc(e: *mut Emulator) -> (u32, u32, u32) {
    let d = &unsafe { &*e }.mach.soc.dkpc;
    (d.push_count, d.pop_count, d.irq_count)
}

/// Debug: BIO FIFO model state — (packed levels, kicked mask).
#[no_mangle]
pub extern "C" fn emu_dbg_bio(e: *mut Emulator) -> (u32, u32) {
    let b = &unsafe { &*e }.mach.soc.bio;
    let lv = (b.level[0] as u32) | (b.level[1] as u32) << 4 | (b.level[2] as u32) << 8 | (b.level[3] as u32) << 12;
    let k = b.kicked.iter().enumerate().fold(0u32, |a, (i, &x)| a | ((x as u32) << i));
    (lv, k)
}

/// Debug: BIO write log entry (addr, val, pc, asid) at index.
#[no_mangle]
pub extern "C" fn emu_dbg_bio_wlog(e: *mut Emulator, idx: u32) -> (u32, u32, u32, u32) {
    let l = &unsafe { &*e }.mach.soc.bio.wlog;
    match l.get(idx as usize) {
        Some(&e) => e,
        None => (0, 0, 0, 0),
    }
}

/// Debug: enable per-ASID last-user-pc tracking (see `Emulator::lastpc`).
#[no_mangle]
pub extern "C" fn emu_lastpc_enable(e: *mut Emulator, on: bool) {
    let e = unsafe { &mut *e };
    e.lastpc = if on { Some(vec![(0u32, 0u32, 0u64); 512 * 64].into_boxed_slice()) } else { None };
    e.lastcall = if on { Some(vec![[0u32; 8]; 512 * 64].into_boxed_slice()) } else { None };
}

/// Debug: a0..a7 of the last U-mode ecall from `lastpc` slot `idx`, as
/// (a0 = SysCallNumber, a1, a2, a3).
#[no_mangle]
pub extern "C" fn emu_lastcall_get(e: *mut Emulator, idx: u32) -> (u32, u32, u32, u32) {
    match &unsafe { &*e }.lastcall {
        Some(t) => {
            let a = t[(idx as usize) % t.len()];
            (a[0], a[1], a[2], a[3])
        }
        None => (0, 0, 0, 0),
    }
}

/// Debug: last-pc table slot `idx` (0..512*64) — (pc, sp, insn index).
#[no_mangle]
pub extern "C" fn emu_lastpc_get(e: *mut Emulator, idx: u32) -> (u32, u32, u64) {
    match &unsafe { &*e }.lastpc {
        Some(t) => t[(idx as usize) % t.len()],
        None => (0, 0, 0),
    }
}

/// Debug: total instructions counted while last-pc tracking has been on.
#[no_mangle]
pub extern "C" fn emu_insn_ctr(e: *mut Emulator) -> u64 {
    unsafe { &*e }.insn_ctr
}

/// Debug: enable/disable the full BIO access trace (reads and writes).
#[no_mangle]
pub extern "C" fn emu_bio_trace(e: *mut Emulator, on: bool) {
    let b = &mut unsafe { &mut *e }.mach.soc.bio;
    b.trace = on;
    if !on {
        b.alog.clear();
    }
}

/// Debug: number of entries in the BIO access trace.
#[no_mangle]
pub extern "C" fn emu_bio_trace_len(e: *mut Emulator) -> u32 {
    unsafe { &*e }.mach.soc.bio.alog.len() as u32
}

/// Debug: BIO access trace entry (addr, val, is_write, pc, asid) at index.
#[no_mangle]
pub extern "C" fn emu_bio_trace_get(e: *mut Emulator, idx: u32) -> (u32, u32, bool, u32, u32) {
    match unsafe { &*e }.mach.soc.bio.alog.get(idx as usize) {
        Some(&v) => v,
        None => (0, 0, false, 0, 0),
    }
}

/// Debug: clear the BIO access trace without disabling it.
#[no_mangle]
pub extern "C" fn emu_bio_trace_clear(e: *mut Emulator) {
    unsafe { &mut *e }.mach.soc.bio.alog.clear();
}

/// Debug: OLED state — (on, cd, nonzero gddram bytes, total SPI bytes).
/// Packed second result: (oled.fb nonzero bytes, emulator fb nonzero bytes).
#[no_mangle]
pub extern "C" fn emu_dbg_oled(e: *mut Emulator) -> (bool, bool, u32, u64) {
    let o = &unsafe { &*e }.mach.soc.oled;
    (
        o.on,
        o.cd,
        o.gddram.iter().filter(|&&b| b != 0).count() as u32,
        o.xfer_count,
    )
}

#[no_mangle]
pub extern "C" fn emu_dbg_oled_log(e: *mut Emulator, idx: u32) -> (bool, u32) {
    let o = &unsafe { &*e }.mach.soc.oled;
    match o.log.get(idx as usize) {
        Some(&(cd, b)) => (cd, b as u32),
        None => (false, 0),
    }
}

#[no_mangle]
pub extern "C" fn emu_dbg_oled_addr(e: *mut Emulator, idx: u32) -> u32 {
    let l = &unsafe { &*e }.mach.soc.addr_log;
    *l.get(idx as usize).unwrap_or(&0)
}

#[no_mangle]
pub extern "C" fn emu_dbg_oled_satp(e: *mut Emulator, idx: u32) -> u32 {
    let l = &unsafe { &*e }.mach.soc.satp_log;
    *l.get(idx as usize).unwrap_or(&0)
}

#[no_mangle]
pub extern "C" fn emu_dbg_oled_cs(e: *mut Emulator, idx: u32) -> u32 {
    let l = &unsafe { &*e }.mach.soc.cs_log;
    *l.get(idx as usize).unwrap_or(&0xff) as u32
}

#[no_mangle]
pub extern "C" fn emu_dbg_oled_pc(e: *mut Emulator, idx: u32) -> u32 {
    let l = &unsafe { &*e }.mach.soc.oled_pc_log;
    *l.get(idx as usize).unwrap_or(&0)
}

#[no_mangle]
pub extern "C" fn emu_dbg_oled_log_clear(e: *mut Emulator) {
    unsafe { &mut *e }.mach.soc.oled.log.clear();
}

#[no_mangle]
pub extern "C" fn emu_dbg_oled_fb(e: *mut Emulator) -> (u32, u32) {
    let e = unsafe { &*e };
    let o = &e.mach.soc.oled;
    (
        o.fb.chunks(4).filter(|p| p[0] != 0).count() as u32,
        e.fb.chunks(4).filter(|p| p[0] != 0).count() as u32,
    )
}

/// Raw GDDRAM byte at `idx` (= page * 128 + column), for the `shot` harness.
#[no_mangle]
pub extern "C" fn emu_dbg_oled_gddram(e: *mut Emulator, idx: u32) -> u8 {
    let o = &unsafe { &*e }.mach.soc.oled;
    o.gddram.get(idx as usize).copied().unwrap_or(0)
}

/// Full SH1107 controller state. Native-only (Rust ABI): the `shot` harness
/// prints it; the web UI only needs the framebuffer.
#[derive(Clone, Copy, Debug)]
pub struct OledState {
    pub on: bool,
    pub powered: bool,
    pub in_reset: bool,
    pub inverse: bool,
    pub col_mode: bool,
    pub seg_remap: bool,
    pub com_remap: bool,
    pub force_entire: bool,
    pub contrast: u8,
    pub start_line: u8,
    pub display_offset: u8,
    pub mux_ratio: u16,
    pub page: u8,
    pub col: u8,
    pub cd: bool,
    pub cmd_bytes: u64,
    pub data_bytes: u64,
    pub lit_pixels: u32,
}

pub fn emu_dbg_oled_state(e: *mut Emulator) -> OledState {
    let o = &unsafe { &*e }.mach.soc.oled;
    OledState {
        on: o.on,
        powered: o.powered,
        in_reset: o.in_reset,
        inverse: o.inverse,
        col_mode: o.col_mode,
        seg_remap: o.seg_remap,
        com_remap: o.com_remap,
        force_entire: o.force_entire,
        contrast: o.contrast,
        start_line: o.start_line,
        display_offset: o.display_offset,
        mux_ratio: o.mux_ratio,
        page: o.page,
        col: o.col,
        cd: o.cd,
        cmd_bytes: o.cmd_count,
        data_bytes: o.xfer_count - o.cmd_count,
        lit_pixels: o.lit_pixels(),
    }
}

#[no_mangle]
pub extern "C" fn emu_watch_count(e: *mut Emulator) -> u32 {
    unsafe { &*e }.mach.watch_log.len() as u32
}

#[no_mangle]
pub extern "C" fn emu_watch_get(e: *mut Emulator, idx: u32) -> (u32, u32) {
    let log = &unsafe { &*e }.mach.watch_log;
    log.get(idx as usize).copied().unwrap_or((0, 0))
}

#[no_mangle]
pub extern "C" fn emu_trap_get(e: *mut Emulator, idx: u32) -> (u32, u32, u32) {
    let log = &unsafe { &*e }.cpu.trap_log;
    log.get(idx as usize).copied().unwrap_or((0, 0, 0))
}

#[no_mangle]
pub extern "C" fn emu_console_ptr(e: *mut Emulator) -> *const u8 {
    unsafe { &*e }.console.as_ptr()
}

#[no_mangle]
pub extern "C" fn emu_console_len(e: *mut Emulator) -> usize {
    unsafe { &*e }.console.len()
}

#[no_mangle]
pub extern "C" fn emu_console_clear(e: *mut Emulator) {
    unsafe { &mut *e }.console.clear();
}

#[no_mangle]
pub extern "C" fn emu_fb_ptr(e: *mut Emulator) -> *const u8 {
    unsafe { &*e }.fb.as_ptr()
}

#[no_mangle]
pub extern "C" fn emu_fb_len(e: *mut Emulator) -> usize {
    unsafe { &*e }.fb.len()
}

#[no_mangle]
pub extern "C" fn emu_fb_take_dirty(e: *mut Emulator) -> bool {
    let e = unsafe { &mut *e };
    core::mem::take(&mut e.fb_dirty)
}

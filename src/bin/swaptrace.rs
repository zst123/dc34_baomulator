//! Swap-handler call-chain tracer.
//!
//! Runs to kernel handoff, coarse-runs to just before the known PID2 crash,
//! then single-steps recording every sp change and every `ra` change while in
//! ASID 2 (xous-swapper).  When sp drops below the mapped swap-stack region
//! (0xE7FFE000) the recorded event log is dumped so the call chain that ate
//! 24 KB of an 8 KB stack can be reconstructed.
//!
//! Usage: swaptrace [max_post_handoff_insns] [coarse_insns]

use baomulator::cpu;

fn read_va(e: &mut baomulator::Emulator, va: u32) -> u32 {
    match e.cpu.translate_va(&mut e.mach, va) {
        Some(pa) => e.mach.read32_phys(pa),
        None => 0,
    }
}

fn read_u8(e: &mut baomulator::Emulator, va: u32) -> u8 {
    let w = read_va(e, va & !3);
    (w >> (8 * (va & 3))) as u8
}

fn main() {
    let max: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(8_000_000);
    let coarse: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(4_900_000);

    let e = baomulator::emu_new();
    let fw = [
        (0x6006_0000u32, "web/fw/loader.0.bin"),
        (0x6009_fd00, "web/fw/xous.0.bin"),
        (0x7000_0000, "web/fw/swap.0.bin"),
    ];
    for (addr, path) in fw {
        let data = std::fs::read(path).unwrap();
        let ptr = baomulator::emu_alloc(data.len());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
        assert!(baomulator::emu_load(e, addr, ptr, data.len()));
        baomulator::emu_free(ptr, data.len());
    }
    while baomulator::emu_dbg_csr(e, 0x180) == 0 {
        baomulator::emu_run(e, 1_000_000, 10);
    }
    eprintln!("handoff done");
    let mut total = 0u64;
    while total < coarse {
        baomulator::emu_run(e, 65_536, 10);
        total += 65_536;
    }
    eprintln!("coarse done at {total}, single-stepping");

    let e = unsafe { &mut *e };
    // event kinds
    const K_ENTRY: u8 = 0; // sp == SWAP_STACK_TOP (handler entry)
    const K_SP: u8 = 1; // sp changed
    const K_CALL: u8 = 2; // ra changed (link register write)
    let mut log: Vec<(u64, u8, u32, u32, u32)> = Vec::with_capacity(1 << 22); // (insn, kind, pc, sp, ra)
    let mut recording = false;
    let mut prev_sp = 0u32;
    let mut prev_ra = 0u32;
    let mut mip = 0u32;
    let mut i = 0u64;
    let mut min_sp = u32::MAX;
    let mut entries = 0u64;
    while total < max {
        if i & 63 == 0 {
            let pending = e.mach.irq_pending();
            mip = 0;
            if pending & e.cpu.csr[cpu::CSR_SIM] != 0 {
                mip |= 1 << cpu::IRQ_S_EXT;
            }
            if pending & e.cpu.csr[cpu::CSR_MIM] != 0 {
                mip |= 1 << cpu::IRQ_M_EXT;
            }
        }
        i += 1;
        total += 1;
        let asid = (e.cpu.csr[0x180] >> 22) & 0x1ff;
        let pc = e.cpu.pc;
        e.cpu.step(&mut e.mach, mip);
        e.mach.tick(10);
        if asid != 2 {
            continue;
        }
        let sp = e.cpu.x[2];
        let ra = e.cpu.x[1];
        if sp == 0xE800_0000 && prev_sp != 0xE800_0000 {
            recording = true;
            entries += 1;
            if entries > 1 {
                eprintln!("  handler entry #{entries} @insn {total} pc={pc:#x} prev min_sp={min_sp:#x}");
            } else {
                eprintln!("  handler entry #1 @insn {total} pc={pc:#x}");
            }
            log.clear();
            log.push((total, K_ENTRY, pc, sp, ra));
            min_sp = u32::MAX;
        }
        if recording {
            if sp != prev_sp {
                log.push((total, K_SP, pc, sp, ra));
                if (0xE000_0000..=0xE800_0000).contains(&sp) && sp < min_sp {
                    min_sp = sp;
                }
            }
            if ra != prev_ra {
                log.push((total, K_CALL, pc, sp, ra));
            }
            if (0xE000_0000..0xE7FF_E000).contains(&sp) {
                eprintln!(
                    "OVERFLOW at insn {total}: pc={pc:#x} sp={sp:#x} ra={ra:#x} entries={entries} events={}",
                    log.len()
                );
                // dump the mapped part of the swap stack, annotating rodata &str
                eprintln!("--- swap stack dump (rodata pointers decoded) ---");
                let mut va = prev_sp & !3;
                while va < 0xE800_0000 {
                    let w = read_va(e, va);
                    let mut note = String::new();
                    if (0x1_0000..0x1_c000).contains(&w) {
                        let mut s = String::new();
                        for k in 0..72u32 {
                            let b = read_u8(e, w + k);
                            if b == 0 {
                                break;
                            }
                            s.push(if (0x20..0x7f).contains(&b) { b as char } else { '.' });
                        }
                        if s.len() > 3 {
                            note = format!("  \"{s}\"");
                        }
                    }
                    eprintln!("  {va:#010x}: {w:#010x}{note}");
                    va += 4;
                }
                break;
            }
        }
        prev_sp = sp;
        prev_ra = ra;
    }
    eprintln!("stopped at {total}, min_sp={min_sp:#x}, {} events, {entries} handler entries", log.len());
    // dump
    let mut out = String::new();
    for (n, k, pc, sp, ra) in &log {
        let kind = match *k {
            K_ENTRY => "ENTRY",
            K_SP => "SP   ",
            _ => "CALL ",
        };
        out.push_str(&format!("{n:>10} {kind} pc={pc:#010x} sp={sp:#010x} ra={ra:#010x}\n"));
    }
    print!("{out}");
}

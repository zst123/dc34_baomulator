//! Two-pass kernel-entry probe: pass 1 runs 1M slices until satp != 0
//! (loader -> kernel handoff). Pass 2 re-runs deterministically to the last
//! slice boundary, then 64-insn steps with a full pc+ra trace through the
//! kernel's first instructions.

fn main() {
    let max_trace: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(30000);
    let mk = |e: &mut *mut baomulator::Emulator| {
        *e = baomulator::emu_new();
        for (addr, path) in [
            (0x6006_0000u32, "web/fw/loader.0.bin"),
            (0x6009_fd00, "web/fw/xous.0.bin"),
            (0x7000_0000, "web/fw/swap.0.bin"),
        ] {
            let data = std::fs::read(path).unwrap();
            let ptr = baomulator::emu_alloc(data.len());
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
            assert!(baomulator::emu_load(*e, addr, ptr, data.len()));
            baomulator::emu_free(ptr, data.len());
        }
    };
    let mut e = baomulator::emu_new();
    mk(&mut e);
    let mut total = 0u64;
    while baomulator::emu_dbg_csr(e, 0x180) == 0 {
        baomulator::emu_run(e, 1_000_000, 10);
        total += 1_000_000;
        assert!(total < 3_000_000_000, "satp never set");
    }
    println!("pass1: satp set within slice ending {total}");
    // pass 2: re-run to just before the last slice, then fine steps
    let mut e2 = baomulator::emu_new();
    mk(&mut e2);
    let pre = total - 1_000_000;
    let mut done = 0u64;
    while done < pre {
        let n = (pre - done).min(10_000_000) as u32;
        baomulator::emu_run(e2, n, 10);
        done += n as u64;
    }
    println!("pass2: at {done}, starting fine trace");
    // close in: 1000-insn steps until satp != 0 (handoff happens in-window)
    while baomulator::emu_dbg_csr(e2, 0x180) == 0 {
        baomulator::emu_run(e2, 1000, 10);
        done += 1000;
    }
    println!("pass2: satp set by {done}, single-stepping");
    let stop_at = u32::from_str_radix(
        &std::env::args().nth(2).unwrap_or_else(|| "0".into()),
        16,
    )
    .unwrap_or(0);
    let mut printed = 0u32;
    let mut last_pc = u32::MAX;
    let mut same = 0u32;
    while printed < max_trace {
        let pc = baomulator::emu_dbg_pc(e2);
        let ra = baomulator::emu_dbg_reg(e2, 1);
        if pc == last_pc {
            same += 1;
            if same > 200000 {
                println!("pc stable at {pc:#x} — stopping");
                break;
            }
        } else {
            if same > 0 {
                println!("    ... (repeated x{same})");
            }
            same = 0;
            let satp = baomulator::emu_dbg_csr(e2, 0x180);
            println!("{done:>12} pc={pc:#010x} ra={ra:#010x} satp={satp:#x}");
            printed += 1;
            if stop_at != 0 && pc == stop_at {
                print!("REGS:");
                for r in 0..32 {
                    print!(" x{r}={:#x}", baomulator::emu_dbg_reg(e2, r));
                }
                println!();
                let sp = baomulator::emu_dbg_reg(e2, 2);
                for i in 0..8u32 {
                    println!("  sp+{:#x} = {:#010x}", i * 4, baomulator::emu_dbg_read32(e2, sp + i * 4));
                }
                println!("stopping at watch pc");
                break;
            }
        }
        last_pc = pc;
        baomulator::emu_run(e2, 1, 10);
        done += 1;
    }
}

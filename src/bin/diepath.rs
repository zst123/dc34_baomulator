//! Localize a loader die: run until the console contains a marker string,
//! then fine-step, recording pcs into a ring, until pc enters a die range
//! (default 0x6007b290..0x6007b3c0). Dumps the path taken.
//! Usage: diepath [marker] [lo] [hi]

fn main() {
    let marker = std::env::args().nth(1).unwrap_or_else(|| "Zeroing out DATA".into());
    let lo = u32::from_str_radix(
        &std::env::args().nth(2).unwrap_or_else(|| "6007b290".into()),
        16,
    )
    .unwrap();
    let hi = u32::from_str_radix(
        &std::env::args().nth(3).unwrap_or_else(|| "6007b3c0".into()),
        16,
    )
    .unwrap();
    let mut e = baomulator::emu_new();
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
    let console_contains = |e: *mut baomulator::Emulator, s: &str| -> bool {
        let clen = baomulator::emu_console_len(e);
        let ptr = baomulator::emu_console_ptr(e);
        let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
        String::from_utf8_lossy(bytes).contains(s)
    };
    // phase 1: coarse run until marker appears ("satp" = break on handoff)
    let mut total = 0u64;
    if marker == "satp" {
        while baomulator::emu_dbg_csr(e, 0x180) == 0 {
            baomulator::emu_run(e, 1_000_000, 10);
            total += 1_000_000;
            if total > 2_000_000_000 {
                println!("satp never set");
                return;
            }
        }
        // back up to fine granularity: the handoff happened inside the last
        // 1M slice; re-run is deterministic but expensive, so just proceed
        // with 64-insn steps from here — the kernel entry path is short.
        println!("satp set after ~{total} insns");
    } else {
        while !console_contains(e, &marker) {
            baomulator::emu_run(e, 1_000_000, 10);
            total += 1_000_000;
            if total > 2_000_000_000 {
                println!("marker never appeared");
                return;
            }
        }
        println!("marker found after ~{total} insns");
    }
    // phase 2: medium-step until pc enters the caller function range
    let clo = u32::from_str_radix(
        &std::env::args().nth(4).unwrap_or_else(|| "60078000".into()),
        16,
    )
    .unwrap();
    let chi = u32::from_str_radix(
        &std::env::args().nth(5).unwrap_or_else(|| "6007a000".into()),
        16,
    )
    .unwrap();
    loop {
        let pc = baomulator::emu_dbg_pc(e);
        if (clo..chi).contains(&pc) {
            println!("entered caller range at ~{total}, pc={pc:#x} ra={:#x}", baomulator::emu_dbg_reg(e, 1));
            break;
        }
        if (lo..hi).contains(&pc) {
            println!("entered die range directly at ~{total}, pc={pc:#x}", );
            return;
        }
        baomulator::emu_run(e, 500, 10);
        total += 500;
        if total > 2_100_000_000 {
            println!("never entered ranges");
            return;
        }
    }
    // phase 3: single-step with full pc+ra trace until die range
    let mut count = 0u32;
    loop {
        let pc = baomulator::emu_dbg_pc(e);
        let ra = baomulator::emu_dbg_reg(e, 1);
        if (lo..hi).contains(&pc) {
            println!("DIE at ~{total}: pc={pc:#010x} ra={ra:#010x}");
            break;
        }
        println!("{total:>12} pc={pc:#010x} ra={ra:#010x}");
        baomulator::emu_run(e, 64, 10);
        total += 64;
        count += 1;
        if count > 60000 {
            println!("gave up tracing");
            break;
        }
    }
}

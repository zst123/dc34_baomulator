//! Watch for supervisor traps after kernel handoff: log scause/sepc/stval/satp.
fn main() {
    let mut e = baomulator::emu_new();
    for (addr, path) in [
        (0x6006_0000u32, "web/fw/loader.0.bin"),
        (0x6009_fd00, "web/fw/xous.0.bin"),
        (0x7000_0000, "web/fw/swap.0.bin"),
    ] {
        let data = std::fs::read(path).unwrap();
        let ptr = baomulator::emu_alloc(data.len());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
        assert!(baomulator::emu_load(e, addr, ptr, data.len()));
        baomulator::emu_free(ptr, data.len());
    }
    while baomulator::emu_dbg_csr(e, 0x180) == 0 {
        baomulator::emu_run(e, 1_000_000, 10);
    }
    println!("handoff; watching for S-traps");
    let mut total = 0u64;
    let mut last_count = 0u32;
    let mut shown = 0;
    while total < 3_000_000_000 && shown < 100000 {
        baomulator::emu_run(e, 65_536, 10);
        total += 65_536;
        let n = baomulator::emu_trap_count(e);
        if n > last_count {
            for i in last_count..n {
                let (pc, cause, tval) = baomulator::emu_trap_get(e, i);
                let satp = baomulator::emu_dbg_csr(e, 0x180);
                println!("{total:>12} trap pc={pc:#010x} cause={cause:#010x} tval={tval:#010x} satp={satp:#x}");
            }
            shown += n - last_count;
            last_count = n;
        }
    }
    println!("done; {} traps total", baomulator::emu_trap_count(e));
    let n = baomulator::emu_trap_count(e);
    for i in n.saturating_sub(12)..n {
        let (pc, cause, tval) = baomulator::emu_trap_get(e, i);
        println!("  tail trap pc={pc:#010x} cause={cause:#010x} tval={tval:#010x}");
    }
    println!("final pc={:#010x} wfi={} fb check", baomulator::emu_dbg_pc(e), baomulator::emu_dbg_wfi(e));
}

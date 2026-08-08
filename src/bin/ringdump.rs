//! Run to a point, dump the CPU pc ring (last 4096 pcs, deduped runs).
//! Usage: ringdump [total_millions]
fn main() {
    let total_m: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(2400);
    let mut e = baomulator::emu_new();
    // pc ring is off by default (per-instruction cost); this bin reads it
    baomulator::emu_pc_ring_enable(e, true);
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
    let mut total = 0u64;
    while total < total_m * 1_000_000 {
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
    }
    println!("pc ring at {total} (satp={:#x}):", baomulator::emu_dbg_csr(e, 0x180));
    let mut last = u32::MAX;
    let mut run = 0u32;
    for i in 0..4096u32 {
        let pc = baomulator::emu_pc_ring(e, i);
        if pc == last {
            run += 1;
            continue;
        }
        if run > 0 {
            println!("    x{run}");
            run = 0;
        }
        println!("  {pc:#010x}");
        last = pc;
    }
    if run > 0 {
        println!("    x{run}");
    }
}

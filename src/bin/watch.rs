//! Watchpoint harness: watch writes to ADDR (arg1, hex) for N insns, dump log.

fn main() {
    let addr = u32::from_str_radix(std::env::args().nth(1).unwrap().trim_start_matches("0x"), 16).unwrap();
    let max: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(20_000_000);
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
    baomulator::emu_watch_set(e, addr);
    baomulator::emu_run(e, max as u32, 10);
    let n = baomulator::emu_watch_count(e);
    println!("--- {n} writes to {addr:#x} ---");
    for i in 0..n {
        let (pc, val) = baomulator::emu_watch_get(e, i);
        println!("pc={pc:#010x} wrote {val:#010x}");
    }
    println!("final pc={:#010x} console_len={}", baomulator::emu_dbg_pc(e), baomulator::emu_console_len(e));
}

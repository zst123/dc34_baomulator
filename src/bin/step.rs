//! Single-step harness: print every pc for the first N instructions.

fn main() {
    let n: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(300);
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
    let mut last = u32::MAX;
    let mut run = 1u32;
    for _ in 0..n {
        let pc = baomulator::emu_dbg_pc(e);
        if pc != last {
            run = 1;
            last = pc;
        } else {
            run += 1;
        }
        let w = baomulator::emu_dbg_read32(e, pc);
        println!("pc={pc:#010x}  instr={w:#010x}{}", if run > 1 { "  (loop)" } else { "" });
        baomulator::emu_run(e, 1, 10);
    }
}

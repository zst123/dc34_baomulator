fn main() {
    let mut e = baomulator::emu_new();
    for (addr, path) in [(0x6006_0000u32, "web/fw/loader.0.bin"), (0x6009_fd00, "web/fw/xous.0.bin"), (0x7000_0000, "web/fw/swap.0.bin")] {
        let data = std::fs::read(path).unwrap();
        let ptr = baomulator::emu_alloc(data.len());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
        assert!(baomulator::emu_load(e, addr, ptr, data.len()));
        baomulator::emu_free(ptr, data.len());
    }
    let mut total = 0u64;
    while total < 1_600_000_000 {
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
    }
    // PID2 root 0x611b8000; VA 0xe7ff9ffc -> L1 idx 0x39f; L2 page from L1 pte
    let root = 0x611b_8000u32;
    let pte1 = baomulator::emu_dbg_read32(e, root + 0x39f * 4);
    let l2 = (pte1 >> 10) << 12;
    println!("L1[0x39f] = {pte1:#x} (l2 page {l2:#x})");
    for i in (0x3c0..0x400u32).step_by(4) {
        let pte = baomulator::emu_dbg_read32(e, l2 + i * 4);
        if pte != 0 {
            println!("  L2[{i:#x}] = {pte:#010x}");
        }
    }
}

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
    // InitialProcess table at 0x611efa2c (from CFG debug print), 16 bytes each
    for pid in 1..=13u32 {
        let base = 0x611e_fa2c + (pid - 1) * 16;
        let satp = baomulator::emu_dbg_read32(e, base);
        let entry = baomulator::emu_dbg_read32(e, base + 4);
        let sp = baomulator::emu_dbg_read32(e, base + 8);
        let env = baomulator::emu_dbg_read32(e, base + 12);
        println!("pid {pid:2}: satp={satp:#010x} entry={entry:#010x} sp={sp:#010x} env={env:#010x}");
    }
}

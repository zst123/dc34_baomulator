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
    while total < 4_300_000_000 {
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
    }
    for i in 0..4 {
        let base = 0xe001_b000u32;
        let lo = baomulator::emu_dbg_read32(e, base + 0x08) as u64;
        let hi = baomulator::emu_dbg_read32(e, base + 0x04) as u64;
        let t0 = baomulator::emu_dbg_read32(e, base + 0x10) as u64;
        let t1 = baomulator::emu_dbg_read32(e, base + 0x0c) as u64;
        let evp = baomulator::emu_dbg_read32(e, base + 0x18);
        let eve = baomulator::emu_dbg_read32(e, base + 0x1c);
        let ctl = baomulator::emu_dbg_read32(e, base);
        let emu_ms = baomulator::emu_time_ns(e) / 1_000_000;
        println!("TIME={}ms target={} ev_pend={evp:#x} ev_en={eve:#x} ctl={ctl:#x} emu_ms={emu_ms}", (hi << 32) | lo, (t1 << 32) | t0);
        baomulator::emu_run(e, 50_000_000, 10);
    }
}

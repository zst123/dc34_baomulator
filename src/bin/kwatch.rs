//! After handoff (satp!=0), watch for any pc outside loader/kernel text.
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
    // run to handoff
    while baomulator::emu_dbg_csr(e, 0x180) == 0 {
        baomulator::emu_run(e, 1_000_000, 10);
    }
    println!("handoff reached");
    let mut total = 0u64;
    let mut hits = 0u32;
    while total < 2_000_000_000 && hits < 40 {
        baomulator::emu_run(e, 256, 10);
        total += 256;
        let pc = baomulator::emu_dbg_pc(e);
        let kernel = (0xffd0_0000..0xffd9_0000).contains(&pc);
        let loader = (0x6006_0000..0x6009_0000).contains(&pc);
        if !kernel && !loader {
            println!("{total:>12} non-kernel pc={pc:#010x} ra={:#010x}", baomulator::emu_dbg_reg(e, 1));
            hits += 1;
        }
    }
    println!("done, hits={hits}");
    // also dump sie/sstatus/sip
    println!("sie={:#x} sstatus={:#x} sip={:#x} scause={:#x}",
        baomulator::emu_dbg_csr(e, 0x104), baomulator::emu_dbg_csr(e, 0x100),
        baomulator::emu_dbg_csr(e, 0x144), baomulator::emu_dbg_csr(e, 0x142));
}

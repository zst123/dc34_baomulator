//! Dump kernel process-table state after a long run.
//! Kernel DATA vaddr 0xffd80000 maps to phys 0x611b9000 (loader print:
//! "Copying DATA ... to 611b9000"). Process entries are 60 bytes; state byte
//! at +56 (per scheduler disasm: `lbu s1, 56(a4)`).

fn main() {
    let insns: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_500_000_000);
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
    let mut total = 0u64;
    while total < insns as u64 {
        baomulator::emu_run(e, 10_000_000, 10);
        total += 10_000_000;
    }
    println!("after {total} insns pc={:#x}", baomulator::emu_dbg_pc(e));
    // walk satp (root PT phys 0x6116b000 per handoff print) for VA 0xffd80000
    let root = 0x6116_b000u32;
    let va = 0xffd8_0000u32;
    let pte1 = baomulator::emu_dbg_read32(e, root + ((va >> 22) & 0x3ff) * 4);
    println!("L1 pte for 0xffd80000: {pte1:#010x}");
    if pte1 & 1 != 0 {
        if pte1 & 0xe != 0 {
            println!("megapage -> phys {:#010x}", ((pte1 >> 10) << 12) | (va & 0x3fffff));
        } else {
            let l2 = (pte1 >> 10) << 12;
            let pte0 = baomulator::emu_dbg_read32(e, l2 + ((va >> 12) & 0x3ff) * 4);
            println!("L2 pte: {pte0:#010x} -> phys {:#010x}", ((pte0 >> 10) << 12) | (va & 0xfff));
        }
    }
    // process table: entries of 60 bytes at 0x611b9000 (kernel data)
    for pid in 0..14u32 {
        let base = 0x611b_9000 + pid * 60;
        let w0 = baomulator::emu_dbg_read32(e, base);
        let w3 = baomulator::emu_dbg_read32(e, base + 12);
        let state = baomulator::emu_dbg_read32(e, base + 56) & 0xff;
        let b57 = baomulator::emu_dbg_read32(e, base + 56) >> 8 & 0xff;
        println!("pid {:2}: w0={w0:#010x} w3={w3:#010x} state={state:#x} b57={b57:#x}", pid + 1);
    }
}

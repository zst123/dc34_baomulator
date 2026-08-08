//! Skip to N M insns, then break at pc==BP and dump regs+stack+ring.
//! Usage: latebreak <skip_m> <bp_hex>
fn main() {
    let skip_m: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(2300);
    let bp = u32::from_str_radix(std::env::args().nth(2).unwrap().trim_start_matches("0x"), 16).unwrap();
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
    while total < skip_m * 1_000_000 {
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
    }
    baomulator::emu_set_break_pc(e, bp);
    loop {
        let r = baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
        if r == 2 {
            break;
        }
        assert!(total < skip_m * 1_000_000 + 2_000_000_000, "bp not hit");
    }
    println!("hit bp {bp:#x} at {total}");
    let satp = baomulator::emu_dbg_csr(e, 0x180);
    print!("REGS:");
    for r in 0..32 {
        print!(" x{r}={:#x}", baomulator::emu_dbg_reg(e, r));
    }
    println!("\nsatp={satp:#x}");
    // translate sp and dump 64 words
    let sp = baomulator::emu_dbg_reg(e, 2);
    let root = (satp & 0x3f_ffff) << 12;
    let pte1 = baomulator::emu_dbg_read32(e, root + ((sp >> 22) & 0x3ff) * 4);
    let mut base = 0u32;
    if pte1 & 1 != 0 {
        if pte1 & 0xe == 0 {
            let l2 = (pte1 >> 10) << 12;
            let pte0 = baomulator::emu_dbg_read32(e, l2 + ((sp >> 12) & 0x3ff) * 4);
            base = (pte0 >> 10) << 12;
        } else {
            base = (pte1 >> 10 & !0x3ff) << 12;
        }
    }
    let sppa = base | (sp & 0xfff);
    println!("stack va {sp:#x} pa {sppa:#x} nonzero words:");
    for i in 0..64u32 {
        let w = baomulator::emu_dbg_read32(e, sppa + i * 4);
        if w != 0 {
            println!("  sp+{:#04x} {w:#010x}", i * 4);
        }
    }
    println!("pc ring (last 96):");
    let mut last = u32::MAX;
    let mut run = 0u32;
    for i in (4096 - 96)..4096u32 {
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

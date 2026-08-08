//! Run until pc == BP (arg1 hex), then print the next N (arg2) executed pcs.

fn main() {
    let bp = u32::from_str_radix(std::env::args().nth(1).unwrap().trim_start_matches("0x"), 16).unwrap();
    let n: u32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(300);
    let mut e = baomulator::emu_new();
    // pc ring is off by default (per-instruction cost); this bin reads it
    baomulator::emu_pc_ring_enable(e, true);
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
    baomulator::emu_set_break_pc(e, bp);
    let mut total = 0u64;
    loop {
        let r = baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
        if r == 2 {
            println!("reached bp at ~{total}");
            break;
        }
        if total > 2_000_000_000 {
            println!("bp not reached");
            return;
        }
    }
    baomulator::emu_set_break_pc(e, 0);
    {
        print!("REGS:");
        for r in 0..16 {
            print!(" x{r}={:#x}", baomulator::emu_dbg_reg(e, r));
        }
        println!();
        let satp = baomulator::emu_dbg_csr(e, 0x180);
        println!("satp={satp:#x}");
        // translate the bp va too
        let va = bp;
        {
            let root = (satp & 0x3f_ffff) << 12;
            let pte1 = baomulator::emu_dbg_read32(e, root + ((va >> 22) & 0x3ff) * 4);
            if pte1 & 1 != 0 {
                if pte1 & 0xe == 0 {
                    let l2 = (pte1 >> 10) << 12;
                    let pte0 = baomulator::emu_dbg_read32(e, l2 + ((va >> 12) & 0x3ff) * 4);
                    println!("bp va {va:#x} -> pa {:#x}", ((pte0 >> 10) << 12) | (va & 0xfff));
                } else {
                    println!("bp va {va:#x} -> pa {:#x} (mega)", ((pte1 >> 10 & !0x3ff) << 12) | (va & 0x3f_ffff));
                }
            }
        }
        // translate sp and dump 32 words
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
        let sppa = base | (sp & 0x3ff_ffff & 0xfff);
        println!("stack @ va {sp:#x} pa {sppa:#x}:");
        for i in 0..32u32 {
            let w = baomulator::emu_dbg_read32(e, sppa + i * 4);
            if w != 0 { println!("  sp+{:#04x} {w:#010x}", i * 4); }
        }
        println!("pc ring (last 128):");
        let mut last = u32::MAX;
        let mut run = 0u32;
        for i in (4096 - 128)..4096u32 {
            let pc = baomulator::emu_pc_ring(e, i);
            if pc == last { run += 1; continue; }
            if run > 0 { println!("    x{run}"); run = 0; }
            println!("  {pc:#010x}");
            last = pc;
        }
        if run > 0 { println!("    x{run}"); }
    }
    for _ in 0..n {
        let pc = baomulator::emu_dbg_pc(e);
        let w = baomulator::emu_dbg_read_va(e, pc);
        let sc = baomulator::emu_dbg_csr(e, 0x142);
        let se = baomulator::emu_dbg_csr(e, 0x141);
        let st = baomulator::emu_dbg_csr(e, 0x143);
        println!("pc={pc:#010x} instr={w:#010x} prv={} scause={sc:#x} sepc={se:#x} stval={st:#x}", baomulator::emu_dbg_prv(e));
        baomulator::emu_run(e, 1, 10);
    }
}

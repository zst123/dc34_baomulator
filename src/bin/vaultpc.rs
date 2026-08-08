//! vaultpc — break the instant the CPU's pc reaches the bad VA that kills
//! PID 13 (dc34-vault) and dump the full 4096-entry pc ring + regs + CSRs.
//! Usage: vaultpc [bp_hex=0xffd12dd0]
fn main() {
    let bp = std::env::args()
        .nth(1)
        .map(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap())
        .unwrap_or(0xffd1_2dd0);
    let e = baomulator::emu_new();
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
    // returns Some(pa) if `va` is mapped under the *current* satp
    let mapped = |va: u32| -> Option<u32> {
        let satp = baomulator::emu_dbg_csr(e, 0x180);
        let root = (satp & 0x3f_ffff) << 12;
        let pte1 = baomulator::emu_dbg_read32(e, root + ((va >> 22) & 0x3ff) * 4);
        if pte1 & 1 == 0 {
            return None;
        }
        if pte1 & 0xe != 0 {
            return Some((((pte1 >> 10) & !0x3ff) << 12) | (va & 0x3f_ffff));
        }
        let l2 = (pte1 >> 10) << 12;
        let pte0 = baomulator::emu_dbg_read32(e, l2 + ((va >> 12) & 0x3ff) * 4);
        if pte0 & 1 == 0 { None } else { Some(((pte0 >> 10) << 12) | (va & 0xfff)) }
    };
    baomulator::emu_set_break_pc(e, bp);
    let mut total = 0u64;
    let mut hit = false;
    let mut hits = 0u32;
    let mut by_asid: std::collections::BTreeMap<u32, u32> = Default::default();
    while total < 3_000_000_000 {
        let r = baomulator::emu_run(e, 1_000_000, 10);
        total = baomulator::emu_time_ns(e) / 10;
        if r != 2 {
            continue;
        }
        hits += 1;
        let satp = baomulator::emu_dbg_csr(e, 0x180);
        let prv = baomulator::emu_dbg_prv(e);
        *by_asid.entry((((satp >> 22) & 0x1ff) << 4) | prv).or_default() += 1;
        // fatal iff the fetch must fault: user mode fetching a U=0 kernel page,
        // or the page is not mapped at all
        if prv == 0 || mapped(bp).is_none() {
            hit = true;
            break;
        }
        // legit execution of this address: step past it and keep going
        baomulator::emu_set_break_pc(e, 0);
        baomulator::emu_run(e, 1, 10);
        baomulator::emu_set_break_pc(e, bp);
    }
    println!("bp hits: {hits} by asid {by_asid:?}");
    if !hit {
        println!("bp {bp:#x} never hit UNMAPPED after {total} insns");
        return;
    }
    println!("== FATAL hit bp {bp:#x} (page UNMAPPED) at ~{total} insns ==");
    let satp = baomulator::emu_dbg_csr(e, 0x180);
    println!(
        "satp={satp:#x} (asid={}) prv={} sepc={:#x} scause={:#x} stval={:#x} sstatus={:#x} stvec={:#x}",
        (satp >> 22) & 0x1ff,
        baomulator::emu_dbg_prv(e),
        baomulator::emu_dbg_csr(e, 0x141),
        baomulator::emu_dbg_csr(e, 0x142),
        baomulator::emu_dbg_csr(e, 0x143),
        baomulator::emu_dbg_csr(e, 0x100),
        baomulator::emu_dbg_csr(e, 0x105),
    );
    const NAMES: [&str; 32] = [
        "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4", "a5",
        "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4", "t5", "t6",
    ];
    for r in 0..32u32 {
        print!("{}={:#x} ", NAMES[r as usize], baomulator::emu_dbg_reg(e, r));
        if r % 6 == 5 {
            println!();
        }
    }
    println!();
    // PT walk helper for the *current* satp
    let root = (satp & 0x3f_ffff) << 12;
    let walk = |va: u32| -> Option<u32> {
        let pte1 = baomulator::emu_dbg_read32(e, root + ((va >> 22) & 0x3ff) * 4);
        if pte1 & 1 == 0 {
            return None;
        }
        if pte1 & 0xe != 0 {
            return Some((((pte1 >> 10) & !0x3ff) << 12) | (va & 0x3f_ffff));
        }
        let l2 = (pte1 >> 10) << 12;
        let pte0 = baomulator::emu_dbg_read32(e, l2 + ((va >> 12) & 0x3ff) * 4);
        if pte0 & 1 == 0 {
            return None;
        }
        Some(((pte0 >> 10) << 12) | (va & 0xfff))
    };
    println!("== kernel-text page mapping (satp root {root:#x}) ==");
    for p in [0xffd00000u32, 0xffd0f000, 0xffd10000, 0xffd11000, 0xffd12000, 0xffd13000, 0xffd14000] {
        let l1i = (p >> 22) & 0x3ff;
        let pte1 = baomulator::emu_dbg_read32(e, root + l1i * 4);
        let l2 = (pte1 >> 10) << 12;
        let pte0 = baomulator::emu_dbg_read32(e, l2 + ((p >> 12) & 0x3ff) * 4);
        println!("  va {p:#010x}: L1[{l1i:#x}]={pte1:#010x} L2={pte0:#010x} pa={:?}", walk(p));
    }
    println!("== code dumps (va: raw words) ==");
    for (lbl, lo, hi) in [
        ("stvec/trap-entry", 0xffd0_0720u32, 0xffd0_07e4u32),
        ("ra-site", 0xffd0_f240, 0xffd0_f290),
        ("caller-0xffd04410", 0xffd0_43f0, 0xffd0_4420),
        ("target-region", 0xffd1_2d80, 0xffd1_2e00),
        ("live-0xffd13060", 0xffd1_3050, 0xffd1_30a0),
    ] {
        println!("-- {lbl} --");
        let mut a = lo;
        while a < hi {
            let pa = walk(a);
            let w = match pa {
                Some(p) => baomulator::emu_dbg_read32(e, p),
                None => 0xdead_dead,
            };
            println!("  {a:#010x} {w:08x}{}", if pa.is_none() { "  <UNMAPPED>" } else { "" });
            a += 4;
        }
    }
    println!("== pc ring (oldest..newest, run-length collapsed) ==");
    let mut last = u32::MAX;
    let mut run = 0u32;
    let mut out: Vec<(u32, u32)> = Vec::new();
    for i in 0..4096u32 {
        let pc = baomulator::emu_pc_ring(e, i);
        if pc == last {
            run += 1;
        } else {
            if last != u32::MAX {
                out.push((last, run));
            }
            last = pc;
            run = 1;
        }
    }
    out.push((last, run));
    for (pc, n) in &out {
        if *n > 1 {
            println!("  {pc:#010x} x{n}");
        } else {
            println!("  {pc:#010x}");
        }
    }
}

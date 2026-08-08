//! Swap-stack forensics: run until PID2's fatal store page fault on the swap
//! handler stack (tval in 0xe7ff0000..0xe7ffdfff), then dump the pc ring and
//! the full mapped swap-stack contents (saved ra values = call chain).
//! Usage: swapstk [max_post_handoff_insns]

fn main() {
    let max: u64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(40_000_000);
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
    // skip loader: wait for kernel handoff (satp != 0)
    while baomulator::emu_dbg_csr(e, 0x180) == 0 {
        baomulator::emu_run(e, 1_000_000, 10);
    }
    eprintln!("handoff done");
    // coarse-run to just before the known fatal region (~5.08M post-handoff)
    let mut total = 0u64;
    while total < 4_900_000 {
        baomulator::emu_run(e, 65_536, 10);
        total += 65_536;
    }
    eprintln!("coarse done, breaking at wrapper entry 0x2b8ac");
    baomulator::emu_set_break_pc(e, 0x2b8ac);
    let names = [
        "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4",
        "a5", "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4",
        "t5", "t6",
    ];
    while total < max {
        let rc = baomulator::emu_run(e, 2048, 10);
        total += 2048;
        if rc == 2 {
            let sp = baomulator::emu_dbg_reg(e, 2);
            let satp = baomulator::emu_dbg_csr(e, 0x180);
            let asid = (satp >> 22) & 0x1ff;
            if asid == 2 && (0xe7ff0000..0xe7ffe000).contains(&sp) {
                println!("=== UNDERFLOWED wrapper call @insn {total}: sp={sp:#010x} satp={satp:#x}");
                for i in 0..32 {
                    let v = baomulator::emu_dbg_reg(e, i);
                    if v != 0 {
                        print!("{}={:#010x} ", names[i as usize], v);
                    }
                }
                println!();
                println!("--- swap stack 0xe7ffe000..0xe8000000 (* = plausible text VA) ---");
                let mut va = 0xe7ffe000u32;
                while va < 0xe800_0000u32 {
                    let w = baomulator::emu_dbg_read_va(e, va);
                    let mark = if (0x1_0000..0x40_0000).contains(&w) { " *" } else { "" };
                    println!("  {va:#010x}: {w:#010x}{mark}");
                    va += 4;
                }
                println!("--- pc ring ---");
                for i in 0..4096u32 {
                    let pc = baomulator::emu_pc_ring(e, i);
                    if pc != 0 {
                        println!("  ring[{i}] {pc:#010x}");
                    }
                }
                return;
            }
        }
    }
    println!("no underflowed wrapper call in {max} post-handoff insns");
}

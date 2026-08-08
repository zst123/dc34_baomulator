//! Trap-log harness: run a slice, then dump the recorded trap chain.

fn main() {
    let insns: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_000_000);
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
    let mut done = 0u64;
    while done < insns as u64 {
        baomulator::emu_run(e, 64, 10);
        done += 64;
        if baomulator::emu_trap_count(e) > 0 {
            println!("trap at insn {done}");
            break;
        }
    }
    let clen = baomulator::emu_console_len(e);
    if clen > 0 {
        let ptr = baomulator::emu_console_ptr(e);
        let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
        println!("console: {}", String::from_utf8_lossy(bytes));
    }
    let n = baomulator::emu_trap_count(e);
    println!("--- {n} traps ---");
    for i in 0..n {
        let (pc, cause, tval) = baomulator::emu_trap_get(e, i);
        println!("pc={pc:#010x} cause={cause:#010x} tval={tval:#010x}");
    }
    println!("final pc={:#010x}", baomulator::emu_dbg_pc(e));
    let names = ["zero","ra","sp","gp","tp","t0","t1","t2","s0","s1","a0","a1","a2","a3","a4","a5","a6","a7","s2","s3","s4","s5","s6","s7","s8","s9","s10","s11","t3","t4","t5","t6"];
    for i in 0..32u32 {
        let v = baomulator::emu_trap_reg(e, i);
        if v != 0 {
            print!("{}={:#x} ", names[i as usize], v);
        }
    }
    println!();
    let sp = baomulator::emu_trap_reg(e, 2);
    for base in [sp, sp + 0x2d0] {
        print!("mem[{:#x}]:", base);
        for k in 0..16 {
            print!(" {:#010x}", baomulator::emu_dbg_read32(e, base + 4 * k));
        }
        println!();
    }
    for i in 96..128u32 {
        let pc = baomulator::emu_pc_ring(e, i);
        if pc != 0 {
            println!("  ring {pc:#010x}");
        }
    }
}

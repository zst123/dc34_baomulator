//! Breakpoint harness: run until pc == BP (arg1, hex), dump registers and
//! memory around interesting pointers.

fn main() {
    let bp = u32::from_str_radix(std::env::args().nth(1).unwrap().trim_start_matches("0x"), 16).unwrap();
    let watch_str = std::env::args().nth(2).unwrap_or_default();
    let max: u64 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(20_000_000);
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
    let names = ["zero","ra","sp","gp","tp","t0","t1","t2","s0","s1","a0","a1","a2","a3","a4","a5","a6","a7","s2","s3","s4","s5","s6","s7","s8","s9","s10","s11","t3","t4","t5","t6"];
    let mut total = 0u64;
    let mut seen = 0usize;
    let mut skip_after: u64 = std::env::args().nth(4).and_then(|s| s.parse().ok()).unwrap_or(0);
    while total < max {
        baomulator::emu_run(e, 64, 10);
        total += 64;
        let clen = baomulator::emu_console_len(e);
        if total % (1<<20) == 0 && clen > 0 {
            eprintln!("dbg {total} clen={clen} seen={seen}");
        }
        if clen > seen {
            eprintln!("dbg-growth {total} seen={seen} clen={clen} ws={watch_str:?}");
            let ptr = baomulator::emu_console_ptr(e);
            let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
            let text = String::from_utf8_lossy(&bytes[..clen]);
            if !watch_str.is_empty() && text.contains(&watch_str) {
                println!("console matched {watch_str:?} at insn {total}");
                for i in 0..4096u32 {
                    let pc = baomulator::emu_pc_ring(e, i);
                    if pc != 0 {
                        println!("  {pc:#010x}");
                    }
                }
                return;
            }
            seen = clen;
        }
        if baomulator::emu_dbg_pc(e) == bp && total > skip_after {
            skip_after = u64::MAX;
            println!("hit bp at insn {total}");
            for i in 0..32 {
                let v = baomulator::emu_dbg_reg(e, i);
                if v != 0 {
                    print!("{}={:#010x} ", names[i as usize], v);
                }
            }
            println!();
            for i in 0..4096u32 {
                let pc = baomulator::emu_pc_ring(e, i);
                if pc != 0 {
                    println!("  ring {pc:#010x}");
                }
            }
            // dump words at a few pointer regs
            for i in [10u32, 11, 12, 13, 8, 9] {
                let base = baomulator::emu_dbg_reg(e, i);
                if base >= 0x1000 {
                    print!("x{} [{:#010x}]:", i, base);
                    for k in 0..6 {
                        print!(" {:#010x}", baomulator::emu_dbg_read32(e, base.wrapping_add(4 * k)));
                    }
                    println!();
                }
            }
            let clen = baomulator::emu_console_len(e);
            if clen > 0 {
                let ptr = baomulator::emu_console_ptr(e);
                let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
                println!("console: {}", String::from_utf8_lossy(bytes));
            }
            return;
        }
    }
    println!("bp not reached in {max} insns, pc={:#x}", baomulator::emu_dbg_pc(e));
    let clen = baomulator::emu_console_len(e);
    let ptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
    println!("console({}): {}", clen, String::from_utf8_lossy(bytes));
}

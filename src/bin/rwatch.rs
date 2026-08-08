//! Watch a phys address RANGE for writes, after skipping ahead.
//! Usage: rwatch <lo> <hi> <skip_millions> [run_millions]
fn main() {
    let lo = u32::from_str_radix(std::env::args().nth(1).unwrap().trim_start_matches("0x"), 16).unwrap();
    let hi = u32::from_str_radix(std::env::args().nth(2).unwrap().trim_start_matches("0x"), 16).unwrap();
    let skip_m: u64 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(2000);
    let run_m: u64 = std::env::args().nth(4).and_then(|s| s.parse().ok()).unwrap_or(1500);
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
    while total < skip_m * 1_000_000 {
        baomulator::emu_run(e, 10_000_000, 10);
        total += 10_000_000;
    }
    baomulator::emu_watch_set_range(e, lo, hi);
    let mut done = 0u64;
    while done < run_m * 1_000_000 && baomulator::emu_watch_count(e) < 4000 {
        baomulator::emu_run(e, 1_000_000, 10);
        done += 1_000_000;
    }
    let n = baomulator::emu_watch_count(e);
    println!("--- {n} writes to [{lo:#x}, {hi:#x}) (skip={skip_m}M run={done}M) ---");
    let mut last = (0u32, 0u32);
    let mut run = 0u32;
    for i in 0..n {
        let (pc, addr) = baomulator::emu_watch_get(e, i);
        if (pc, addr) == last {
            run += 1;
            continue;
        }
        if run > 0 {
            println!("    ... x{}", run + 1);
            run = 0;
        }
        println!("pc={pc:#010x} wrote {addr:#010x}");
        last = (pc, addr);
    }
    if run > 0 {
        println!("    ... x{}", run + 1);
    }
    let clen = baomulator::emu_console_len(e);
    let cptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(cptr, clen) };
    println!("console tail:\n{}", String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(400)..]));
}

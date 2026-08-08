//! Scan a process's page tables for mappings to a physical address range.
//! Usage: ptscan <root_hex> <phys_prefix_hex> [total_millions]
fn main() {
    let root = u32::from_str_radix(std::env::args().nth(1).unwrap().trim_start_matches("0x"), 16).unwrap();
    let want = std::env::args()
        .nth(2)
        .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .unwrap_or(0);
    let total_m: u64 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(2500);
    let va_mode = std::env::args().nth(4).map(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap());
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
    while total < total_m * 1_000_000 {
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
    }
    println!("scanning PT root {root:#x} after {total} insns");
    if let Some(va) = va_mode {
        let pte1 = baomulator::emu_dbg_read32(e, root + ((va >> 22) & 0x3ff) * 4);
        println!("VA {va:#x}: L1={pte1:#x}");
        if pte1 & 1 != 0 && pte1 & 0xe == 0 {
            let l2 = (pte1 >> 10) << 12;
            let pte0 = baomulator::emu_dbg_read32(e, l2 + ((va >> 12) & 0x3ff) * 4);
            println!("  L2={pte0:#x} -> {:#x}", ((pte0 >> 10) << 12) | (va & 0xfff));
        }
        return;
    }
    let mut hits = 0;
    for i in 0..1024u32 {
        let pte1 = baomulator::emu_dbg_read32(e, root + i * 4);
        if pte1 & 1 == 0 {
            continue;
        }
        if pte1 & 0xe != 0 {
            // megapage
            let pa = (pte1 >> 10) << 12;
            if want == 0 || pa >> 12 == want {
                println!("  mega L1[{i:#x}] -> {pa:#x} pte={pte1:#x}");
                hits += 1;
            }
        } else {
            let l2 = (pte1 >> 10) << 12;
            for j in 0..1024u32 {
                let pte0 = baomulator::emu_dbg_read32(e, l2 + j * 4);
                if pte0 & 1 == 0 {
                    continue;
                }
                let pa = (pte0 >> 10) << 12;
                if want == 0 || pa >> 12 == want {
                    println!("  L1[{i:#x}] L2[{j:#x}] -> {pa:#x} pte={pte0:#x}");
                    hits += 1;
                }
            }
        }
    }
    println!("{hits} mappings found");
}

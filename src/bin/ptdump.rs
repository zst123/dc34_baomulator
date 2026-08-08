//! Dump the Sv32 translation of a VA at the current machine state.
fn main() {
    let va = u32::from_str_radix(std::env::args().nth(1).unwrap().trim_start_matches("0x"), 16).unwrap();
    let max: u32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(600_000_000);
    let mut e = baomulator::emu_new();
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
    baomulator::emu_run(e, max, 10);
    for pa in [0x611f4000u32, 0x611f4100, 0x611f4200] {
        print!("PA {pa:#x}:");
        for k in 0..6 {
            print!(" {:#x}", baomulator::emu_dbg_read32(e, pa + 4 * k));
        }
        println!();
    }
    let satp = baomulator::emu_dbg_csr(e, 0x180);
    println!("satp={satp:#x}");
    let root = (satp & 0x3f_ffff) << 12;
    let vpn1 = (va >> 22) & 0x3ff;
    let vpn0 = (va >> 12) & 0x3ff;
    let pte1 = baomulator::emu_dbg_read32(e, root + vpn1 * 4);
    println!("L1[{vpn1:#x}] = {pte1:#x} (@ {:#x})", root + vpn1 * 4);
    if pte1 & 1 != 0 {
        if pte1 & 0xE == 0 {
            let l2 = (pte1 >> 10) << 12;
            let pte0 = baomulator::emu_dbg_read32(e, l2 + vpn0 * 4);
            println!("L2[{vpn0:#x}] = {pte0:#x} (@ {:#x})", l2 + vpn0 * 4);
            if pte0 & 1 != 0 {
                println!("VA {va:#x} -> PA {:#x}", ((pte0 >> 10) << 12) | (va & 0xfff));
            }
        } else {
            let pa = ((pte1 >> 10 & !0x3ff) << 12) | ((va >> 12 & 0x3ff) << 12) | (va & 0xfff);
            println!("VA {va:#x} -> PA {pa:#x} (megapage)");
        }
    }
}

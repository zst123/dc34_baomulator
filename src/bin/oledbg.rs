//! Run to N M insns, dump OLED state periodically.
//! Usage: oledbg [total_millions]
fn main() {
    let total_m: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(3500);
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
    let step_m: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(100);
    let mut total = 0u64;
    let mut last_xfer = 0u64;
    while total < total_m * 1_000_000 {
        baomulator::emu_run(e, (step_m * 1_000_000) as u32, 10);
        total += step_m * 1_000_000;
        let (on, cd, nonzero, xfer) = baomulator::emu_dbg_oled(e);
        if xfer != last_xfer || total % 250_000_000 == 0 {
            let (ofb, efb) = baomulator::emu_dbg_oled_fb(e);
            println!("{total:>6}M oled: on={on} cd={cd} gddram_nonzero={nonzero} xfers={xfer} oled_fb_lit={ofb} emu_fb_lit={efb}");
            last_xfer = xfer;
        }
    }
    let (on, cd, nonzero, xfer) = baomulator::emu_dbg_oled(e);
    let (ofb, efb) = baomulator::emu_dbg_oled_fb(e);
    println!("final: on={on} cd={cd} gddram_nonzero={nonzero} xfers={xfer} oled_fb_lit={ofb} emu_fb_lit={efb}");
    println!("last 64 transfers (cd, byte):");
    let mut out = String::new();
    for i in 0..64u32 {
        let (cd, b) = baomulator::emu_dbg_oled_log(e, i);
        out.push_str(&format!("{}{:02x} ", if cd { 'D' } else { 'C' }, b));
        if i % 16 == 15 { out.push('\n'); }
    }
    println!("{out}");
    print!("xfer addrs:");
    for i in 0..64u32 {
        print!(" {:#x}", baomulator::emu_dbg_oled_addr(e, i));
    }
    println!();
    print!("xfer asids:");
    for i in 0..64u32 {
        print!(" {}", (baomulator::emu_dbg_oled_satp(e, i) >> 22) & 0x1ff);
    }
    println!();
    print!("xfer cs#:");
    for i in 0..64u32 {
        print!(" {}", baomulator::emu_dbg_oled_cs(e, i));
    }
    println!();
    println!("spim2 regs: rx_saddr={:#x} rx_size={:#x} rx_cfg={:#x} tx_saddr={:#x} tx_size={:#x} tx_cfg={:#x} cmd_saddr={:#x} cmd_size={:#x} cmd_cfg={:#x}",
        baomulator::emu_dbg_read32(e, 0x50107000), baomulator::emu_dbg_read32(e, 0x50107004), baomulator::emu_dbg_read32(e, 0x50107008),
        baomulator::emu_dbg_read32(e, 0x50107010), baomulator::emu_dbg_read32(e, 0x50107014), baomulator::emu_dbg_read32(e, 0x50107018),
        baomulator::emu_dbg_read32(e, 0x50107020), baomulator::emu_dbg_read32(e, 0x50107024), baomulator::emu_dbg_read32(e, 0x50107028));
    print!("xfer caller pcs:");
    for i in 0..16u32 {
        print!(" {:#x}", baomulator::emu_dbg_oled_pc(e, i));
    }
    println!();
}
// (fb probe appended via edit below)

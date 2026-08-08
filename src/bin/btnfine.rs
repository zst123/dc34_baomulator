//! Fine-grained button/IRQ/OLED trace: boot to N M, press a button,
//! sample DKPC + irqarray2 + OLED every 1M insns for a window.
//! Usage: btnfine [pre_m] [btn_idx]
fn main() {
    let pre_m: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(2500);
    let btn: u32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(5);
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
    while total < pre_m * 1_000_000 {
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
    }
    let dump = |e: *mut baomulator::Emulator, tag: &str| {
        let base = 0xe001_0000u32;
        let pend = baomulator::emu_dbg_read32(e, base + 0x10);
        let fifo_stat = baomulator::emu_dbg_read32(e, 0x4006_4014);
        let irq = baomulator::emu_dbg_irq_pending(e);
        let (on, cd, nz, xfer) = baomulator::emu_dbg_oled(e);
        let (ofb, _) = baomulator::emu_dbg_oled_fb(e);
        println!("{tag}: irq2_pend={pend:#x} dkpc_fifo_ne={fifo_stat:#x} cpu_irq={irq:#x} | oled on={on} gddram={nz} xfers={xfer} fb_lit={ofb}");
    };
    println!("press btn {btn}");
    baomulator::emu_set_button(e, btn, true);
    for i in 0..20 {
        baomulator::emu_run(e, 100_000, 10);
        dump(e, &format!("+{}00k", i + 1));
    }
    baomulator::emu_set_button(e, btn, false);
    for i in 0..20 {
        baomulator::emu_run(e, 10_000_000, 10);
        if i % 5 == 4 {
            dump(e, &format!("+{}M", (i + 1) * 10));
        }
    }
    let clen = baomulator::emu_console_len(e);
    let ptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
    let (pc, qc, ic) = baomulator::emu_dbg_dkpc(e);
    println!("dkpc: pushes={pc} pops={qc} irq_edges={ic}");
    println!("console tail:\n{}", String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(400)..]));
}

//! Probe DKPC/keyboard IRQ chain around a button press.
fn main() {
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
    while total < 2_500_000_000 {
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
    }
    let dump = |e: *mut baomulator::Emulator, tag: &str| {
        let base = 0xe001_0000u32; // IRQARRAY2
        let edge = baomulator::emu_dbg_read32(e, base + 4);
        let pol = baomulator::emu_dbg_read32(e, base + 8);
        let status = baomulator::emu_dbg_read32(e, base + 0xc);
        let pend = baomulator::emu_dbg_read32(e, base + 0x10);
        let en = baomulator::emu_dbg_read32(e, base + 0x14);
        let dkpc_sr0 = baomulator::emu_dbg_read32(e, 0x4006_4000);
        let dkpc_fifo = baomulator::emu_dbg_read32(e, 0x4006_4020);
        let dkpc_sr1 = baomulator::emu_dbg_read32(e, 0x4006_4004);
        let irq = baomulator::emu_dbg_irq_pending(e);
        let aofr = baomulator::emu_dbg_read32(e, 0x4006_1000 + 0x10);
        println!("{tag}: irqarray2 edge={edge:#06x} pol={pol:#06x} status={status:#06x} pend={pend:#06x} en={en:#06x} | dkpc sr0={dkpc_sr0:#x} sr1={dkpc_sr1:#x} fifo={dkpc_fifo:#x} aofr={aofr:#x} cpu_irq_pending={irq:#x}");
    };
    {
        let (lv, k) = baomulator::emu_dbg_bio(e);
        println!("bio: levels={lv:#x} kicked={k:#x}");
        println!("bio writes:");
        for i in 0..32u32 {
            let (a, v, pc, asid) = baomulator::emu_dbg_bio_wlog(e, i);
            if a != 0 { println!("  asid {asid:>2} pc={pc:#010x} {a:#010x} <- {v:#x}"); }
        }
    }
    dump(e, "pre-press");
    baomulator::emu_set_button(e, 5, true);
    baomulator::emu_run(e, 5_000_000, 10);
    dump(e, "pressed");
    baomulator::emu_run(e, 45_000_000, 10);
    dump(e, "+50M");
    baomulator::emu_set_button(e, 5, false);
    baomulator::emu_run(e, 50_000_000, 10);
    dump(e, "released+50M");
    let clen = baomulator::emu_console_len(e);
    let ptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
    println!("console tail:\n{}", String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(300)..]));
}

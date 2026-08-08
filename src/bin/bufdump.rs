//! Dump the display IFRAM tx buffer region (frame buffer + sideband).
//! Usage: bufdump [total_millions] [base_hex] [len]
fn main() {
    let total_m: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(2600);
    let base = u32::from_str_radix(
        &std::env::args().nth(2).unwrap_or_else(|| "5001b900".into()),
        16,
    )
    .unwrap();
    let len: u32 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(64);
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
    println!("tx_buf @ {base:#x} after {total} insns:");
    for row in 0..len / 16 {
        let a = base + row * 16;
        print!("{a:#x}:");
        for k in 0..16u32 {
            print!(" {:02x}", baomulator::emu_dbg_read32(e, a + k * 4) & 0xff);
        }
        println!();
    }
    // sideband at base+8192
    let sb = base + 8192;
    println!("sideband @ {sb:#x}:");
    for k in 0..4u32 {
        print!("{:#x}: ", sb + k * 16);
        for j in 0..16u32 {
            print!(" {:02x}", baomulator::emu_dbg_read32(e, sb + k * 16 + j * 4) & 0xff);
        }
        println!();
    }
    // frame buffer stats
    let mut nz = 0u32;
    let mut ff = 0u32;
    for i in 0..2048u32 {
        let b = baomulator::emu_dbg_read32(e, base + i * 4) & 0xff;
        if b != 0 {
            nz += 1;
        }
        if b == 0xff {
            ff += 1;
        }
    }
    println!("frame buffer: {nz} nonzero bytes, {ff} 0xff bytes");
}

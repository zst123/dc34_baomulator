//! SPI-RAM (swap store) content check: after the loader hands off to the
//! kernel, the encrypted swap image + MAC area should be resident in the SPI
//! pseudo-RAM on SPIM1/CS1.  Reports how much of it is non-zero.

fn main() {
    let e = baomulator::emu_new();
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
    while baomulator::emu_dbg_csr(e, 0x180) == 0 {
        baomulator::emu_run(e, 1_000_000, 10);
    }
    let extra: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let mut n = 0;
    while n < extra {
        baomulator::emu_run(e, 1_000_000, 10);
        n += 1_000_000;
    }
    let e = unsafe { &mut *e };
    {
        let f = &e.mach.soc.flash.data;
        let r = &e.mach.soc.spiram.data;
        let same = r[..0x120000].iter().zip(f[..0x120000].iter()).filter(|(a, b)| a == b).count();
        println!("spiram==flash over first 0x120000 bytes: {same}");
        println!("  spiram[0..16] = {:02x?}", &r[..16]);
        println!("  flash [0..16] = {:02x?}", &f[..16]);
        println!("  spiram[0x7f0000..0x7f0010] = {:02x?}", &r[0x7f_0000..0x7f_0010]);
    }
    let d = &e.mach.soc.spiram.data;
    let nz = d.iter().filter(|&&b| b != 0).count();
    println!("spiram len={:#x} nonzero={nz}", d.len());
    // per-64KiB-block summary of the first 1 MiB and the MAC area
    for blk in 0..(d.len() / 0x10000) {
        let s = &d[blk * 0x10000..(blk + 1) * 0x10000];
        let c = s.iter().filter(|&&b| b != 0).count();
        if c != 0 {
            println!("  blk {:#x}: {c} nonzero", blk * 0x10000);
        }
    }
}

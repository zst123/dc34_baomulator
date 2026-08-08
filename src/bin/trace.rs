//! PC-trace harness: runs the emulator in small slices, printing pc so we can
//! see where the firmware spins.

fn main() {
    let slices: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(50);
    let per: u32 = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(100_000);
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
    let mut last_console = 0usize;
    for i in 0..slices {
        baomulator::emu_run(e, per, 10);
        let pc = baomulator::emu_dbg_pc(e);
        let clen = baomulator::emu_console_len(e);
        if clen > last_console {
            let ptr = baomulator::emu_console_ptr(e);
            let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
            print!("<<< {} >>>", String::from_utf8_lossy(&bytes[last_console..]));
            last_console = clen;
        }
        println!("{:>6}M pc={pc:#010x} prv={} wfi={} wfipc={:#x} mcause={:#x} mepc={:#x}",
            (i as u64 + 1) * per as u64 / 1_000_000,
            baomulator::emu_dbg_prv(e), baomulator::emu_dbg_wfi(e), baomulator::emu_dbg_wfi_pc(e),
            baomulator::emu_dbg_csr(e, 0x342),
            baomulator::emu_dbg_csr(e, 0x341));
    }
}

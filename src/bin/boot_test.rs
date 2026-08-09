//! Native boot harness: loads the real DC34 firmware images and runs the
//! emulator, printing console output and periodic state. Debug tool for the
//! browser build.
//! Usage: cargo run --release --bin boot_test [max_insns]

use std::path::Path;

fn main() {
    // u64, and a hard error on a bad argument. This used to be a u32 parsed
    // with `.ok().unwrap_or(200_000_000)`, so any value above 4.29e9 overflowed,
    // silently fell back to 200M, and produced a measurement of something other
    // than what was asked for — two runs at 6e9 and 7e9 quietly measured the
    // same 200M window.
    let max: u64 = match std::env::args().nth(1) {
        None => 200_000_000,
        Some(s) => match s.parse() {
            Ok(v) => v,
            Err(e) => {
                eprintln!("boot_test: bad instruction count {s:?}: {e}");
                std::process::exit(2);
            }
        },
    };
    let mut e = baomulator::emu_new();
    let fw = [
        (0x6006_0000u32, "web/fw/loader.0.bin"),
        (0x6009_fd00, "web/fw/xous.0.bin"),
        (0x7000_0000, "web/fw/swap.0.bin"),
    ];
    for (addr, path) in fw {
        let data = std::fs::read(Path::new(path)).expect(path);
        let ptr = baomulator::emu_alloc(data.len());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
        let ok = baomulator::emu_load(e, addr, ptr, data.len());
        baomulator::emu_free(ptr, data.len());
        assert!(ok, "load {path}");
        println!("loaded {path} @ {addr:#x} ({} bytes)", data.len());
    }
    if std::env::var("LOG_SCE").is_ok() {
        baomulator::emu_set_log_sce(e, true);
    }
    // Tier B throughput mode (changes IRQ timing, so it changes the console
    // output — never use it for the golden comparison).
    if std::env::var("BAOFAST").is_ok() {
        baomulator::emu_set_fast(e, true);
    }
    let mut total = 0u64;
    let mut last_console = 0usize;
    let mut printed_kernel = false;
    while total < max {
        let slice = 1_000_000u64.min(max - total) as u32;
        baomulator::emu_run(e, slice, 10);
        total += slice as u64;
        let satp = baomulator::emu_dbg_csr(e, 0x180);
        if satp != 0 && !printed_kernel {
            printed_kernel = true;
            println!("=== KERNEL HANDOFF: satp={satp:#x} pc={:#x} ===", baomulator::emu_dbg_pc(e));
        }
        let clen = baomulator::emu_console_len(e);
        if clen > last_console {
            let ptr = baomulator::emu_console_ptr(e);
            let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
            print!("{}", String::from_utf8_lossy(&bytes[last_console..]));
            use std::io::Write;
            std::io::stdout().flush().ok();
            last_console = clen;
        }
    }
    let fblen = baomulator::emu_fb_len(e);
    let fbptr = baomulator::emu_fb_ptr(e);
    let fb = unsafe { std::slice::from_raw_parts(fbptr, fblen) };
    let lit = fb.chunks(4).filter(|p| p[0] != 0).count();
    println!("fb: {lit} lit pixels");
    let pc = baomulator::emu_dbg_pc(e);
    let irq = baomulator::emu_dbg_irq_pending(e);
    println!("\n=== after {total} insns: pc={pc:#010x} irq_pending={irq:#x} t={}ms ===",
        baomulator::emu_time_ns(e) / 1_000_000);
    for i in 0..8 {
        print!("x{}={:#010x} ", i, baomulator::emu_dbg_reg(e, i));
    }
    println!();
    if std::env::var("BAOSTATS").is_ok() {
        println!(
            "stats: blocks={} builds={} code_inval={} irq_recomputes={} resumes={}",
            baomulator::emu_stat_blocks(e),
            baomulator::emu_stat_builds(e),
            baomulator::emu_code_inval(e),
            baomulator::emu_stat_irq_recomputes(e),
            baomulator::emu_stat_resumes(e)
        );
    }
    println!("wfi={} scause={:#x} sepc={:#x} stval={:#x} satp={:#x} sim={:#x}",
        baomulator::emu_dbg_wfi(e),
        baomulator::emu_dbg_csr(e, 0x142),
        baomulator::emu_dbg_csr(e, 0x141),
        baomulator::emu_dbg_csr(e, 0x143),
        baomulator::emu_dbg_csr(e, 0x180),
        baomulator::emu_dbg_csr(e, 0x9c0));
}

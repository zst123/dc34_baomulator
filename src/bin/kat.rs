//! KAT harness: load a raw RV32 binary @ 0x60100000, run, print console.
//! Usage: kat <path-to-kat.bin> [max_insns]

fn main() {
    let path = std::env::args().nth(1).unwrap_or("/tmp/kat.bin".into());
    let max: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(50_000_000);
    let mut e = baomulator::emu_new();
    let data = std::fs::read(&path).unwrap();
    let ptr = baomulator::emu_alloc(data.len());
    unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
    assert!(baomulator::emu_load(e, 0x6010_0000, ptr, data.len()));
    baomulator::emu_free(ptr, data.len());
    baomulator::emu_set_pc(e, 0x6010_0000);
    if std::env::args().nth(3).as_deref() == Some("step") {
        for _ in 0..64 {
            let pc = baomulator::emu_dbg_pc(e);
            let w = baomulator::emu_dbg_read32(e, pc);
            let a0 = baomulator::emu_dbg_reg(e, 10);
            let a1 = baomulator::emu_dbg_reg(e, 11);
            println!("pc={pc:#010x} instr={w:#010x} a0={a0:#010x} a1={a1:#010x}");
            baomulator::emu_run(e, 1, 10);
        }
        let clen = baomulator::emu_console_len(e);
        let ptr = baomulator::emu_console_ptr(e);
        let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
        println!("console: {:?}", String::from_utf8_lossy(bytes));
        return;
    }
    let mut total = 0u64;
    while total < max {
        baomulator::emu_run(e, 1024, 10);
        total += 1024;
        let clen = baomulator::emu_console_len(e);
        if clen > 0 {
            let ptr = baomulator::emu_console_ptr(e);
            let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
            let text = String::from_utf8_lossy(bytes);
            if text.contains("KAT-END") || text.contains("PANIC") {
                println!("{text}");
                println!("=== after {total} insns pc={:#x} ===", baomulator::emu_dbg_pc(e));
                return;
            }
        }
    }
    let clen = baomulator::emu_console_len(e);
    let ptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
    println!("{}", String::from_utf8_lossy(bytes));
    println!("=== timeout after {total} insns pc={:#x} ===", baomulator::emu_dbg_pc(e));
}

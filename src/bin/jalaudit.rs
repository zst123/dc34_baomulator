//! JAL audit: step the boot, log every executed 32-bit JAL whose imm[4:1]!=0,
//! and whether the emulator jumped to the architecturally correct target.

fn main() {
    let n: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(2_000_000);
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
    let mut jals = 0u64;
    let mut bad = 0u64;
    let mut shown = 0u32;
    for _ in 0..n {
        let pc = baomulator::emu_dbg_pc(e);
        let w = baomulator::emu_dbg_read32(e, pc);
        if w & 0x7f == 0x6f {
            // correct JAL imm decode
            let imm21 = ((w >> 20) & 0x7fe) | ((w >> 9) & 0x800) | (w & 0xff000) | ((w >> 11) & 0x100000);
            let imm = (((imm21 << 11) as i32) >> 11) as i64;
            let correct = (pc as i64).wrapping_add(imm) as u32 as u64 & 0xffff_ffff;
            jals += 1;
            baomulator::emu_run(e, 1, 10);
            let npc = baomulator::emu_dbg_pc(e) as u64;
            if imm & 0x1e != 0 {
                bad += 1;
                if shown < 20 {
                    println!("pc={pc:#010x} jal imm={imm:#x} correct={correct:#010x} emu_next={npc:#010x} rd={}", w >> 7 & 31);
                    shown += 1;
                }
            }
        } else {
            baomulator::emu_run(e, 1, 10);
        }
    }
    println!("executed 32-bit JALs: {jals}, with imm[4:1]!=0: {bad}");
    let clen = baomulator::emu_console_len(e);
    let ptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
    println!("console: {}", String::from_utf8_lossy(bytes));
}

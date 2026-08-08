//! Boot to N M insns, press+release each button in turn with pauses,
//! then run on and report fb lit pixels + console tail.
//! Usage: btnwake [pre_m] [post_m]
fn main() {
    let pre_m: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(2500);
    let post_m: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(1500);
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
    let (on, cd, nz, xfer) = baomulator::emu_dbg_oled(e);
    println!("pre-press: on={on} cd={cd} gddram_nonzero={nz} xfers={xfer}");
    let mut last_console = baomulator::emu_console_len(e);
    for btn in [5u32, 2, 5, 1] {
        println!("press btn {btn}");
        baomulator::emu_set_button(e, btn, true);
        baomulator::emu_run(e, 20_000_000, 10);
        total += 20_000_000;
        baomulator::emu_set_button(e, btn, false);
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
        let clen = baomulator::emu_console_len(e);
        if clen > last_console {
            let ptr = baomulator::emu_console_ptr(e);
            let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
            print!("console+: {}", String::from_utf8_lossy(&bytes[last_console..]));
            last_console = clen;
        }
        let (on, cd, nz, xfer) = baomulator::emu_dbg_oled(e);
        let (ofb, efb) = baomulator::emu_dbg_oled_fb(e);
        println!("  after btn {btn}: on={on} cd={cd} gddram={nz} xfers={xfer} oled_fb_lit={ofb} emu_fb_lit={efb}");
    }
    while total < pre_m * 1_000_000 + post_m * 1_000_000 {
        baomulator::emu_run(e, 100_000_000, 10);
        total += 100_000_000;
    }
    let (on, cd, nz, xfer) = baomulator::emu_dbg_oled(e);
    let (ofb, efb) = baomulator::emu_dbg_oled_fb(e);
    println!("final: on={on} cd={cd} gddram={nz} xfers={xfer} oled_fb_lit={ofb} emu_fb_lit={efb}");
    let clen = baomulator::emu_console_len(e);
    let ptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
    println!("console tail:\n{}", String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(600)..]));
}

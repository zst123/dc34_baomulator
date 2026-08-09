//! `camshot` — drive the badge's camera/QR path headlessly.
//!
//! Boots the firmware, presses Center (button 5 = the '🔥' shortcut straight
//! into camera/QR mode) and reports how far bao-video gets: the camera console
//! lines with instruction/time stamps, how many frames the capture port
//! actually DMA'd, whether `emu_camera_active` tracked the guest, and whether
//! the retry/reboot path was hit. It also dumps the luma plane the guest
//! received so the frame path can be inspected without a browser.
//!
//! Usage: camshot [PRESS_AT=3.5G] [MAX=6G] [--pgm FILE] [--out DIR]
//!
//!   --pgm FILE   push FILE (binary P5) through `emu_camera_frame` as the host
//!                webcam instead of using the built-in QR test image
//!   --out DIR    write `cam.pgm` (the 256x240 luma plane read back out of
//!                IFRAM at CAM_IFRAM_ADDR) and `oled.pgm`
//!
//! Exit status is 0 if a frame was delivered and the retry loop was not
//! entered, 1 otherwise — so this is usable as a regression gate.

/// `board::CAM_IFRAM_ADDR`: IFRAM1 top minus 30 pages.
const FB: u32 = 0x5002_2000;
const W: usize = 256;
const H: usize = 240;

fn parse(s: &str, dflt: u64) -> u64 {
    let s = s.trim();
    if s.is_empty() {
        return dflt;
    }
    let (n, m) = match s.as_bytes()[s.len() - 1] {
        b'k' | b'K' => (&s[..s.len() - 1], 1_000f64),
        b'm' | b'M' => (&s[..s.len() - 1], 1e6),
        b'g' | b'G' => (&s[..s.len() - 1], 1e9),
        _ => (s, 1.0),
    };
    n.parse::<f64>().map(|v| (v * m) as u64).unwrap_or(dflt)
}

/// Minimal binary-PGM reader (P5, maxval 255). Returns (w, h, grey bytes).
fn read_pgm(path: &str) -> Result<(u32, u32, Vec<u8>), String> {
    let raw = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if !raw.starts_with(b"P5") {
        return Err(format!("{path}: not a binary PGM (P5)"));
    }
    let mut fields = Vec::new();
    let mut i = 2;
    while fields.len() < 3 {
        while i < raw.len() && (raw[i] as char).is_whitespace() {
            i += 1;
        }
        if i < raw.len() && raw[i] == b'#' {
            while i < raw.len() && raw[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < raw.len() && !(raw[i] as char).is_whitespace() {
            i += 1;
        }
        fields.push(
            std::str::from_utf8(&raw[start..i])
                .ok()
                .and_then(|s| s.parse::<u32>().ok())
                .ok_or_else(|| format!("{path}: bad header"))?,
        );
    }
    i += 1; // single whitespace byte after maxval
    let (w, h) = (fields[0], fields[1]);
    let need = (w * h) as usize;
    if raw.len() < i + need {
        return Err(format!("{path}: truncated ({} < {})", raw.len() - i, need));
    }
    Ok((w, h, raw[i..i + need].to_vec()))
}

/// Grey plane -> UYVY, luma in the odd byte offsets (see udma_cam.rs).
fn grey_to_uyvy(grey: &[u8]) -> Vec<u8> {
    let mut out = vec![0x80u8; grey.len() * 2];
    for (i, &g) in grey.iter().enumerate() {
        out[i * 2 + 1] = g;
    }
    out
}

fn write_pgm(path: &str, w: usize, h: usize, data: &[u8]) {
    let mut out = format!("P5\n{w} {h}\n255\n").into_bytes();
    out.extend_from_slice(data);
    if let Err(e) = std::fs::write(path, out) {
        eprintln!("warning: {path}: {e}");
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut pos: Vec<&str> = Vec::new();
    let mut pgm: Option<String> = None;
    let mut out: Option<String> = None;
    let mut i = 0;
    while i < argv.len() {
        match argv[i].as_str() {
            "--pgm" => {
                i += 1;
                pgm = argv.get(i).cloned();
            }
            "--out" => {
                i += 1;
                out = argv.get(i).cloned();
            }
            "--help" | "-h" => {
                println!("usage: camshot [PRESS_AT=3.5G] [MAX=6G] [--pgm FILE] [--out DIR]");
                return;
            }
            s => pos.push(s),
        }
        i += 1;
    }
    let press_at = pos.first().map(|s| parse(s, 3_500_000_000)).unwrap_or(3_500_000_000);
    let max = pos.get(1).map(|s| parse(s, 6_000_000_000)).unwrap_or(6_000_000_000);

    let host = match pgm.as_deref() {
        Some(p) => match read_pgm(p) {
            Ok((w, h, g)) => {
                println!("[camshot] host frame {p}: {w}x{h}");
                Some((w, h, grey_to_uyvy(&g)))
            }
            Err(e) => {
                eprintln!("error: {e}");
                std::process::exit(2);
            }
        },
        None => None,
    };

    let e = baomulator::emu_new();
    for (addr, path) in [
        (0x6006_0000u32, "web/fw/loader.0.bin"),
        (0x6009_fd00, "web/fw/xous.0.bin"),
        (0x7000_0000, "web/fw/swap.0.bin"),
    ] {
        let data = std::fs::read(path).expect(path);
        let ptr = baomulator::emu_alloc(data.len());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
        assert!(baomulator::emu_load(e, addr, ptr, data.len()));
        baomulator::emu_free(ptr, data.len());
    }

    const SLICE: u32 = 200_000;
    let mut total = 0u64;
    let mut last = 0usize;
    let mut pressed = false;
    let mut released = false;
    let mut console = String::new();
    // instruction count at which emu_camera_active first went true/false again
    let mut active_from = 0u64;
    let mut active_to = 0u64;
    let mut was_active = false;
    let mut host_pushes = 0u64;

    while total < max {
        if !pressed && total >= press_at {
            baomulator::emu_set_button(e, 5, true);
            pressed = true;
            println!("[{total:>12} insn / {:>9} us] >>> PRESS Center", baomulator::emu_time_ns(e) / 1000);
        }
        if pressed && !released && total >= press_at + 20_000_000 {
            baomulator::emu_set_button(e, 5, false);
            released = true;
        }
        baomulator::emu_run(e, SLICE, 10);
        total += SLICE as u64;

        // The host side of the contract: only push while the guest wants
        // frames, exactly as web/main.js is expected to.
        let active = baomulator::emu_camera_active(e);
        if active && !was_active {
            active_from = total;
            println!("[{total:>12} insn / {:>9} us] emu_camera_active -> true", baomulator::emu_time_ns(e) / 1000);
        }
        if !active && was_active {
            active_to = total;
            println!("[{total:>12} insn / {:>9} us] emu_camera_active -> false", baomulator::emu_time_ns(e) / 1000);
        }
        was_active = active;
        if active {
            if let Some((w, h, buf)) = host.as_ref() {
                if baomulator::emu_camera_frame(e, buf.as_ptr(), *w, *h) {
                    host_pushes += 1;
                }
            }
        }

        let clen = baomulator::emu_console_len(e);
        if clen > last {
            let ptr = baomulator::emu_console_ptr(e);
            let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
            let s = String::from_utf8_lossy(&bytes[last..]).to_string();
            for line in s.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                console.push_str(line);
                console.push('\n');
                if pressed {
                    println!(
                        "[{total:>12} insn / {:>9} us] {line}",
                        baomulator::emu_time_ns(e) / 1000
                    );
                }
            }
            last = clen;
        }
    }

    // ---- read the luma plane back out of IFRAM
    let mut luma = vec![0u8; W * H];
    let mut nonzero = 0usize;
    for p in 0..W * H {
        let byte = FB + (p as u32) * 2 + 1;
        let word = baomulator::emu_dbg_read32(e, byte & !3);
        let v = (word >> (8 * (byte & 3))) as u8;
        luma[p] = v;
        if v != 0 {
            nonzero += 1;
        }
    }

    println!("\n=== camera ===");
    println!("frames DMA'd:       {}", baomulator::emu_camera_frames(e));
    println!("host frames pushed: {host_pushes}");
    println!("camera_active:      {} .. {} insn", active_from, active_to);
    println!("luma plane @ {FB:#x}: {nonzero}/{} bytes non-zero", W * H);

    // Note "Decoding..." and "Success!" are drawn on the OLED, not logged, so
    // the only console evidence of a decode is bao-video echoing the payload:
    // `test://` content goes out between the _|TT|_ / _|TE|_ bookends, anything
    // else through the `*** content ***` line.
    let milestones: [(&str, bool); 5] = [
        ("320x240 resolution setup", true),
        ("Retrying camera start-up sequence", false),
        ("Couldn't start camera", false),
        ("SYSCTRL reset requested", false),
        ("test://", true),
    ];
    let mut ok = true;
    for (needle, want) in milestones {
        let got = console.contains(needle);
        let verdict = if got == want { "ok  " } else { "FAIL" };
        if got != want && !want {
            ok = false;
        }
        println!("[{verdict}] {:<40} {}", needle, if got { "seen" } else { "-" });
    }
    if baomulator::emu_camera_frames(e) == 0 {
        println!("[FAIL] no frames were DMA'd at all");
        ok = false;
    }

    if let Some(dir) = out {
        std::fs::create_dir_all(&dir).ok();
        write_pgm(&format!("{dir}/cam.pgm"), W, H, &luma);
        // the host framebuffer is 128x128 RGBA; take the red channel
        let len = baomulator::emu_fb_len(e);
        let fb = unsafe { std::slice::from_raw_parts(baomulator::emu_fb_ptr(e), len) };
        let grey: Vec<u8> = (0..len / 4).map(|i| fb[i * 4]).collect();
        write_pgm(&format!("{dir}/oled.pgm"), 128, grey.len() / 128, &grey);
        println!("wrote {dir}/cam.pgm, {dir}/oled.pgm");
    }

    std::process::exit(if ok { 0 } else { 1 });
}

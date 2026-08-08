//! `shot` — headless screen-capture harness for the SH1107 OLED.
//!
//! Boots the real firmware, runs to one or more instruction checkpoints, and
//! at each one dumps the panel as ASCII art + a binary PGM, along with a
//! lit-pixel count and the full SH1107 controller state. Buttons can be
//! injected at chosen instruction counts so you can capture "before press",
//! "just after press" and "settled" frames in a single run.
//!
//! Usage:
//!   shot [CHECKPOINTS] [OPTIONS]
//!
//!   CHECKPOINTS  comma-separated instruction counts, e.g.
//!                `500000000,1000000000,2000000000`. Suffixes k/M/G are
//!                accepted: `500M,1G,2.5G` is the same as the above.
//!                Default: 500M,1G,2G,3G
//!
//! Options:
//!   --press N@T[+D]   press button N at instruction count T, release it D
//!                     instructions later (default D = 20M). Repeatable.
//!                     Buttons: 0=Down 1=Select 2=Up 3=Right 4=Left 5=Center
//!   --tap N@T         alias for --press N@T (default hold)
//!   --out DIR         write PGM frames to DIR (default /tmp/baomulator-shots)
//!   --prefix NAME     PGM filename prefix (default "shot")
//!   --no-ascii        skip the ASCII-art dump
//!   --no-pgm          skip writing PGM files
//!   --console N       print the last N bytes of console output at each
//!                     checkpoint (default 0 = off; final checkpoint always
//!                     prints `--console-final` bytes)
//!   --console-final N last N console bytes at the end (default 800)
//!   --gddram          also dump the raw GDDRAM page/column occupancy map
//!   --fw DIR          firmware directory (default web/fw)
//!   --quiet           only print the summary table
//!
//! Examples:
//!   shot 500M,1G,2G
//!   shot 2.5G,2.6G,3G --press 5@2500000000 --press 2@2700000000
//!   shot 3G --out /tmp/frames --prefix wake --console 400
//!
//! Exit status is 0 unless the firmware images could not be loaded.

use baomulator::Emulator;

const W: usize = 128;
const H: usize = 128;

const BUTTON_NAMES: [&str; 6] = ["Down", "Select", "Up", "Right", "Left", "Center"];

#[derive(Clone, Copy)]
struct Press {
    btn: u32,
    at: u64,
    release_at: u64,
}

struct Args {
    checkpoints: Vec<u64>,
    presses: Vec<Press>,
    out_dir: String,
    prefix: String,
    ascii: bool,
    pgm: bool,
    console_each: usize,
    console_final: usize,
    gddram: bool,
    fw_dir: String,
    quiet: bool,
}

/// Parse "500M" / "2.5G" / "1500000000" / "250k" into an instruction count.
fn parse_count(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let (num, mult) = match s.as_bytes()[s.len() - 1] {
        b'k' | b'K' => (&s[..s.len() - 1], 1_000u64),
        b'm' | b'M' => (&s[..s.len() - 1], 1_000_000),
        b'g' | b'G' => (&s[..s.len() - 1], 1_000_000_000),
        _ => (s, 1),
    };
    // support one decimal point without pulling in float math
    if let Some(dot) = num.find('.') {
        let whole: u64 = num[..dot].parse().ok()?;
        let frac_s = &num[dot + 1..];
        let frac: u64 = frac_s.parse().ok()?;
        let scale = 10u64.checked_pow(frac_s.len() as u32)?;
        Some(whole * mult + frac * mult / scale)
    } else {
        Some(num.parse::<u64>().ok()? * mult)
    }
}

/// Parse `N@T` or `N@T+D`.
fn parse_press(s: &str) -> Option<Press> {
    let (btn_s, rest) = s.split_once('@')?;
    let btn: u32 = btn_s.trim().parse().ok()?;
    let (at_s, dur_s) = match rest.split_once('+') {
        Some((a, d)) => (a, Some(d)),
        None => (rest, None),
    };
    let at = parse_count(at_s)?;
    let dur = match dur_s {
        Some(d) => parse_count(d)?,
        None => 20_000_000,
    };
    Some(Press { btn, at, release_at: at + dur })
}

fn parse_args() -> Args {
    let mut a = Args {
        checkpoints: Vec::new(),
        presses: Vec::new(),
        out_dir: "/tmp/baomulator-shots".into(),
        prefix: "shot".into(),
        ascii: true,
        pgm: true,
        console_each: 0,
        console_final: 800,
        gddram: false,
        fw_dir: "web/fw".into(),
        quiet: false,
    };
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {
        let arg = &argv[i];
        let mut next = |i: &mut usize| -> String {
            *i += 1;
            argv.get(*i).cloned().unwrap_or_default()
        };
        match arg.as_str() {
            "--press" | "--tap" => {
                let v = next(&mut i);
                match parse_press(&v) {
                    Some(p) => a.presses.push(p),
                    None => eprintln!("shot: bad --press spec {v:?} (want N@T or N@T+D)"),
                }
            }
            "--out" => a.out_dir = next(&mut i),
            "--prefix" => a.prefix = next(&mut i),
            "--fw" => a.fw_dir = next(&mut i),
            "--no-ascii" => a.ascii = false,
            "--no-pgm" => a.pgm = false,
            "--gddram" => a.gddram = true,
            "--quiet" => {
                a.quiet = true;
                a.ascii = false;
            }
            "--console" => a.console_each = parse_count(&next(&mut i)).unwrap_or(0) as usize,
            "--console-final" => a.console_final = parse_count(&next(&mut i)).unwrap_or(0) as usize,
            "-h" | "--help" => {
                print_help();
                std::process::exit(0);
            }
            other if other.starts_with("--") => eprintln!("shot: unknown option {other}"),
            other => {
                for tok in other.split(',') {
                    match parse_count(tok) {
                        Some(n) => a.checkpoints.push(n),
                        None => eprintln!("shot: bad checkpoint {tok:?}"),
                    }
                }
            }
        }
        i += 1;
    }
    if a.checkpoints.is_empty() {
        a.checkpoints = vec![500_000_000, 1_000_000_000, 2_000_000_000, 3_000_000_000];
    }
    a.checkpoints.sort_unstable();
    a.checkpoints.dedup();
    a
}

fn print_help() {
    // The module doc is the manual; keep this short and in sync.
    println!(
        "shot [CHECKPOINTS] [--press N@T[+D]] [--out DIR] [--prefix NAME]\n\
         \x20    [--no-ascii] [--no-pgm] [--gddram] [--console N] [--console-final N]\n\
         \x20    [--fw DIR] [--quiet]\n\
         \n\
         CHECKPOINTS: comma-separated instruction counts, k/M/G suffixes ok.\n\
         \x20            default 500M,1G,2G,3G\n\
         Buttons: 0=Down 1=Select 2=Up 3=Right 4=Left 5=Center\n\
         Example: shot 2.5G,2.6G,3G --press 5@2.5G --press 2@2.7G"
    );
}

fn load_firmware(e: *mut Emulator, fw_dir: &str) -> Result<(), String> {
    for (addr, name) in [
        (0x6006_0000u32, "loader.0.bin"),
        (0x6009_fd00, "xous.0.bin"),
        (0x7000_0000, "swap.0.bin"),
    ] {
        let path = format!("{fw_dir}/{name}");
        let data = std::fs::read(&path).map_err(|err| format!("{path}: {err}"))?;
        let ptr = baomulator::emu_alloc(data.len());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
        let ok = baomulator::emu_load(e, addr, ptr, data.len());
        baomulator::emu_free(ptr, data.len());
        if !ok {
            return Err(format!("{path}: emu_load rejected {} bytes at {addr:#x}", data.len()));
        }
    }
    Ok(())
}

/// Snapshot of everything worth reporting about the panel at a checkpoint.
struct Frame {
    insns: u64,
    fb: Vec<u8>,
    lit: u32,
    gddram_nonzero: u32,
    on: bool,
    cd: bool,
    xfers: u64,
}

fn capture(e: *mut Emulator, insns: u64) -> Frame {
    let len = baomulator::emu_fb_len(e);
    let fb = unsafe { std::slice::from_raw_parts(baomulator::emu_fb_ptr(e), len) }.to_vec();
    let (on, cd, gddram_nonzero, xfers) = baomulator::emu_dbg_oled(e);
    let lit = fb.chunks(4).filter(|p| p[0] != 0).count() as u32;
    Frame { insns, fb, lit, gddram_nonzero, on, cd, xfers }
}

/// 128x128 rendered at 1 char per pixel is unreadable in a terminal; render
/// 2 pixels per char horizontally is still 128 wide, so use full resolution
/// but with a dense/blank glyph pair. Also emit a half-scale version so the
/// frame fits an 80-column terminal.
fn ascii_art(fb: &[u8], half: bool) -> String {
    let step = if half { 2 } else { 1 };
    let mut s = String::new();
    // top border
    s.push('+');
    for _ in 0..(W / step) {
        s.push('-');
    }
    s.push_str("+\n");
    let mut y = 0;
    while y < H {
        s.push('|');
        let mut x = 0;
        while x < W {
            // when halving, a cell is lit if any of its source pixels are lit
            let mut n = 0;
            for dy in 0..step {
                for dx in 0..step {
                    let o = ((y + dy) * W + (x + dx)) * 4;
                    if fb[o] != 0 {
                        n += 1;
                    }
                }
            }
            s.push(match (n, step * step) {
                (0, _) => ' ',
                (a, b) if a == b => '#',
                (a, b) if a * 2 >= b => '+',
                _ => '.',
            });
            x += step;
        }
        s.push_str("|\n");
        y += step;
    }
    s.push('+');
    for _ in 0..(W / step) {
        s.push('-');
    }
    s.push('+');
    s
}

/// Binary PGM (P5), 8-bit gray, 128x128 — readable by any image tool.
fn write_pgm(path: &str, fb: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = Vec::with_capacity(20 + W * H);
    out.extend_from_slice(format!("P5\n{W} {H}\n255\n").as_bytes());
    for i in 0..W * H {
        out.push(fb[i * 4]);
    }
    std::fs::File::create(path)?.write_all(&out)
}

/// Page/column occupancy map of raw GDDRAM (before any remapping), 16 rows of
/// 128 columns: '.' = 0x00, '#' = 0xff, 'o' = anything else.
fn gddram_map(e: *mut Emulator) -> String {
    let mut s = String::new();
    for page in 0..16u32 {
        s.push_str(&format!("p{page:<2} "));
        for col in 0..128u32 {
            let b = baomulator::emu_dbg_oled_gddram(e, page * 128 + col);
            s.push(match b {
                0x00 => '.',
                0xff => '#',
                _ => 'o',
            });
        }
        s.push('\n');
    }
    s
}

fn console_tail(e: *mut Emulator, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    let len = baomulator::emu_console_len(e);
    let bytes = unsafe { std::slice::from_raw_parts(baomulator::emu_console_ptr(e), len) };
    String::from_utf8_lossy(&bytes[len.saturating_sub(n)..]).into_owned()
}

fn main() {
    let a = parse_args();
    let e = baomulator::emu_new();
    if let Err(err) = load_firmware(e, &a.fw_dir) {
        eprintln!("shot: {err}");
        eprintln!("shot: run ./build.sh first, or pass --fw DIR");
        std::process::exit(1);
    }
    if a.pgm {
        if let Err(err) = std::fs::create_dir_all(&a.out_dir) {
            eprintln!("shot: cannot create {}: {err} (disabling --pgm)", a.out_dir);
        }
    }

    // Build a single ordered event timeline: presses, releases, checkpoints.
    #[derive(PartialEq, Eq, PartialOrd, Ord)]
    enum Kind {
        Press,
        Release,
        Checkpoint,
    }
    let mut events: Vec<(u64, Kind, u32)> = Vec::new();
    for p in &a.presses {
        events.push((p.at, Kind::Press, p.btn));
        events.push((p.release_at, Kind::Release, p.btn));
    }
    for &c in &a.checkpoints {
        events.push((c, Kind::Checkpoint, 0));
    }
    // at the same instruction count: press/release before capture
    events.sort_by(|x, y| x.0.cmp(&y.0).then(x.1.cmp(&y.1)));

    if !a.quiet {
        println!("shot: firmware {}, {} checkpoint(s), {} press(es)", a.fw_dir, a.checkpoints.len(), a.presses.len());
        for p in &a.presses {
            println!(
                "  press {} ({}) at {} insns, release at {}",
                p.btn,
                BUTTON_NAMES.get(p.btn as usize).copied().unwrap_or("?"),
                p.at,
                p.release_at
            );
        }
    }

    let mut frames: Vec<Frame> = Vec::new();
    let mut total: u64 = 0;
    // Run in slices so virtual time advances the same way as the web UI does.
    const SLICE: u64 = 10_000_000;
    for (at, kind, btn) in events {
        while total < at {
            let chunk = SLICE.min(at - total);
            baomulator::emu_run(e, chunk as u32, 10);
            total += chunk;
        }
        match kind {
            Kind::Press => {
                baomulator::emu_set_button(e, btn, true);
                if !a.quiet {
                    println!(
                        "[{total:>13}] press button {btn} ({})",
                        BUTTON_NAMES.get(btn as usize).copied().unwrap_or("?")
                    );
                }
            }
            Kind::Release => {
                baomulator::emu_set_button(e, btn, false);
                if !a.quiet {
                    println!("[{total:>13}] release button {btn}");
                }
            }
            Kind::Checkpoint => {
                let f = capture(e, total);
                report(e, &a, &f);
                frames.push(f);
            }
        }
    }

    // ---- summary ----
    println!();
    println!("== shot summary ==");
    println!("{:>14}  {:>9}  {:>8}  {:>4}  {:>4}  {:>12}", "insns", "lit_px", "gddram", "on", "cd", "spi_bytes");
    for f in &frames {
        println!(
            "{:>14}  {:>9}  {:>8}  {:>4}  {:>4}  {:>12}",
            f.insns, f.lit, f.gddram_nonzero, f.on as u8, f.cd as u8, f.xfers
        );
    }
    let st = oled_state(e);
    println!("\ncontroller: {st}");
    let (pushes, pops, edges) = baomulator::emu_dbg_dkpc(e);
    println!("dkpc: pushes={pushes} pops={pops} irq_edges={edges}  cpu_irq_pending={:#x}", baomulator::emu_dbg_irq_pending(e));
    if a.console_final > 0 {
        println!("\nconsole tail:\n{}", console_tail(e, a.console_final));
    }
}

fn oled_state(e: *mut Emulator) -> String {
    let s = baomulator::emu_dbg_oled_state(e);
    format!(
        "on={} powered={} reset={} inverse={} col_mode={} seg_remap={} com_remap={} \
         force_all={} contrast={:#04x} start_line={} offset={} mux={} page={} col={} cd={} \
         cmd_bytes={} data_bytes={} lit={}",
        s.on,
        s.powered,
        s.in_reset,
        s.inverse,
        s.col_mode,
        s.seg_remap,
        s.com_remap,
        s.force_entire,
        s.contrast,
        s.start_line,
        s.display_offset,
        s.mux_ratio,
        s.page,
        s.col,
        s.cd,
        s.cmd_bytes,
        s.data_bytes,
        s.lit_pixels,
    )
}

fn report(e: *mut Emulator, a: &Args, f: &Frame) {
    if !a.quiet {
        println!();
        println!(
            "=== checkpoint {} insns: lit={} gddram_nonzero={} on={} cd={} spi_bytes={} ===",
            f.insns, f.lit, f.gddram_nonzero, f.on, f.cd, f.xfers
        );
        println!("    {}", oled_state(e));
    }
    if a.ascii {
        println!("{}", ascii_art(&f.fb, true));
    }
    if a.gddram {
        println!("{}", gddram_map(e));
    }
    if a.pgm {
        let path = format!("{}/{}-{:013}.pgm", a.out_dir, a.prefix, f.insns);
        match write_pgm(&path, &f.fb) {
            Ok(()) => {
                if !a.quiet {
                    println!("    wrote {path}");
                }
            }
            Err(err) => eprintln!("shot: {path}: {err}"),
        }
    }
    if a.console_each > 0 {
        println!("--- console tail ---\n{}", console_tail(e, a.console_each));
    }
}

//! `camprof` — profile the camera start-up / QR-acquisition phase.
//!
//! Boots the firmware, presses Center (button 5) to enter camera/QR mode, and
//! reports, per console line, the instruction count and emulated time at which
//! it was emitted — so the cost of the `Retrying camera start-up sequence`
//! loop can be attributed exactly. While the camera phase is running it also
//! samples the pc ring into a histogram so the hot loop can be located.
//!
//! Usage: camprof [PRESS_AT=3.5G] [MAX=8G]

use std::collections::BTreeMap;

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

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let press_at = a.get(0).map(|s| parse(s, 3_500_000_000)).unwrap_or(3_500_000_000);
    let max = a.get(1).map(|s| parse(s, 8_000_000_000)).unwrap_or(8_000_000_000);
    let start_marker = std::env::var("PHASE_START").unwrap_or_else(|_| "warmed up decoder".into());
    let end_marker = std::env::var("PHASE_END").unwrap_or_else(|_| "Couldn't start camera".into());
    let e = baomulator::emu_new();
    baomulator::emu_pc_ring_enable(e, true);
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
    // histogram of pc samples taken while the camera phase is live
    let mut hist: BTreeMap<u32, u64> = BTreeMap::new();
    let mut by_asid: BTreeMap<u32, u64> = BTreeMap::new();
    let mut user: BTreeMap<(u32, u32), u64> = BTreeMap::new();
    let mut samples = 0u64;
    let mut phase = false;
    let mut asleep_slices = 0u64;
    let mut busy_slices = 0u64;
    let mut phase_start = (0u64, 0u64);
    let mut phase_end = (0u64, 0u64);

    while total < max {
        if !pressed && total >= press_at {
            baomulator::emu_set_button(e, 5, true);
            pressed = true;
            println!("[{:>12} insn / {:>10} us] >>> PRESS Center", total, baomulator::emu_time_ns(e) / 1000);
        }
        if pressed && !released && total >= press_at + 20_000_000 {
            baomulator::emu_set_button(e, 5, false);
            released = true;
        }
        let asleep = baomulator::emu_run(e, SLICE, 10);
        total += SLICE as u64;
        if phase {
            if asleep != 0 {
                asleep_slices += 1;
            } else {
                busy_slices += 1;
            }
            let asid = (baomulator::emu_dbg_csr(e, 0x180) >> 22) & 0x1ff;
            for i in 0..4096 {
                let pc = baomulator::emu_pc_ring(e, i);
                if pc != 0 {
                    *hist.entry(pc & !0xf).or_default() += 1;
                    *by_asid.entry(asid).or_default() += 1;
                    if pc < 0x8000_0000 {
                        *user.entry((asid, pc & !0xf)).or_default() += 1;
                    }
                    samples += 1;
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
                println!(
                    "[{:>12} insn / {:>10} us] {}",
                    total,
                    baomulator::emu_time_ns(e) / 1000,
                    line
                );
                if line.contains(&start_marker) && phase_start.0 == 0 {
                    phase = true;
                    phase_start = (total, baomulator::emu_time_ns(e));
                }
                if line.contains(&end_marker) && phase {
                    phase = false;
                    phase_end = (total, baomulator::emu_time_ns(e));
                }
            }
            last = clen;
        }
    }
    let end = if phase_end.0 != 0 { phase_end } else { (total, baomulator::emu_time_ns(e)) };
    println!("\n=== camera phase ===");
    if phase_start.0 != 0 {
        println!(
            "start {} insn / {} us   end {} insn / {} us   span {} insn / {} us",
            phase_start.0,
            phase_start.1 / 1000,
            end.0,
            end.1 / 1000,
            end.0 - phase_start.0,
            (end.1 - phase_start.1) / 1000
        );
    }
    println!("slices: busy={} asleep={}", busy_slices, asleep_slices);
    println!("pc samples={} distinct16={}", samples, hist.len());
    let mut av: Vec<_> = by_asid.iter().collect();
    av.sort_by_key(|&(_, c)| std::cmp::Reverse(*c));
    for (asid, c) in av.into_iter().take(8) {
        println!("  asid {:>3}: {:>10}  {:>6.2}%", asid, c, 100.0 * *c as f64 / samples as f64);
    }
    let mut v: Vec<_> = hist.into_iter().collect();
    v.sort_by_key(|&(_, c)| std::cmp::Reverse(c));
    for (pc, c) in v.into_iter().take(30) {
        println!("  {:#010x}  {:>10}  {:>6.2}%", pc, c, 100.0 * c as f64 / samples as f64);
    }
    println!("--- user-mode pcs (asid, pc) ---");
    let mut uv: Vec<_> = user.into_iter().collect();
    uv.sort_by_key(|&(_, c)| std::cmp::Reverse(c));
    for ((asid, pc), c) in uv.into_iter().take(25) {
        println!("  asid {:>3} {:#010x}  {:>10}  {:>6.2}%", asid, pc, c, 100.0 * c as f64 / samples as f64);
    }
}

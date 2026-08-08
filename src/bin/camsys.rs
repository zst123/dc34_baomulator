//! `camsys` — identify the loop that burns the camera start-up retry window.
//!
//! Runs to the Center press, then switches the emulator into the debug loop
//! (`emu_lastpc_enable`) and samples, per slice, the last user-mode pc and the
//! last U-mode ecall args for every ASID slot. Histogramming those over the
//! window between two console markers names the loop: which process, which pc,
//! and which Xous syscall it is spinning on.
//!
//! Usage: PHASE_START=... PHASE_END=... camsys [PRESS_AT] [MAX]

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
    let max = a.get(1).map(|s| parse(s, 4_300_000_000)).unwrap_or(4_300_000_000);
    let start_marker = std::env::var("PHASE_START").unwrap_or_else(|_| "320x240 resolution setup".into());
    let end_marker =
        std::env::var("PHASE_END").unwrap_or_else(|_| "Retrying camera start-up sequence 1/3".into());
    // start sampling this many insns before the press so lastpc is warm
    let arm_at = press_at.saturating_sub(10_000_000);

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

    const SLICE: u32 = 50_000;
    let mut total = 0u64;
    let mut last = 0usize;
    let mut pressed = false;
    let mut armed = false;
    let mut phase = false;
    let mut phase_start = (0u64, 0u64);
    let mut phase_end = (0u64, 0u64);
    // (asid, pc) -> count, sampled from the lastpc table
    let mut pcs: BTreeMap<(u32, u32), u64> = BTreeMap::new();
    // (asid, syscall a0) -> count
    let mut calls: BTreeMap<(u32, u32), u64> = BTreeMap::new();
    // (asid, a0, a1) -> count, to separate opcodes within SendMessage
    let mut callarg: BTreeMap<(u32, u32, u32), u64> = BTreeMap::new();
    let mut callarg2: BTreeMap<(u32, u32, u32), u64> = BTreeMap::new();
    let mut prev: BTreeMap<usize, u64> = BTreeMap::new();

    while total < max {
        if !armed && total >= arm_at {
            baomulator::emu_lastpc_enable(e, true);
            armed = true;
        }
        if !pressed && total >= press_at {
            baomulator::emu_set_button(e, 5, true);
            pressed = true;
            println!("[{:>12}] >>> PRESS Center", total);
        }
        if pressed && total >= press_at + 20_000_000 {
            baomulator::emu_set_button(e, 5, false);
        }
        let step = if armed { SLICE } else { 1_000_000 };
        baomulator::emu_run(e, step, 10);
        total += step as u64;
        if phase {
            // walk the whole lastpc table; slots whose insn counter advanced
            // since the previous sample were executed during this slice
            for slot in 0..(512 * 64u32) {
                let (pc, _sp, ctr) = baomulator::emu_lastpc_get(e, slot);
                if pc == 0 || ctr == 0 {
                    continue;
                }
                let p = prev.entry(slot as usize).or_insert(0);
                if ctr == *p {
                    continue;
                }
                *p = ctr;
                let asid = slot / 64;
                *pcs.entry((asid, pc & !0x3f)).or_default() += 1;
                let (a0, a1, a2, a3) = baomulator::emu_lastcall_get(e, slot);
                *calls.entry((asid, a0)).or_default() += 1;
                *callarg.entry((asid, a0, a1)).or_default() += 1;
                *callarg2.entry((asid, a2, a3)).or_default() += 1;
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
                println!("[{:>12} / {:>9}us] {}", total, baomulator::emu_time_ns(e) / 1000, line);
                if line.contains(&start_marker) && phase_start.0 == 0 {
                    phase = true;
                    phase_start = (total, baomulator::emu_time_ns(e));
                    prev.clear();
                }
                if line.contains(&end_marker) && phase {
                    phase = false;
                    phase_end = (total, baomulator::emu_time_ns(e));
                }
            }
            last = clen;
        }
        if phase_end.0 != 0 {
            break;
        }
    }
    println!(
        "\nwindow {} -> {} insn ({} us)",
        phase_start.0,
        phase_end.0,
        (phase_end.1.saturating_sub(phase_start.1)) / 1000
    );
    println!("--- last-user-pc samples by (asid, pc&!0x3f) ---");
    let mut v: Vec<_> = pcs.into_iter().collect();
    v.sort_by_key(|&(_, c)| std::cmp::Reverse(c));
    for ((asid, pc), c) in v.into_iter().take(20) {
        println!("  asid {:>3}  pc {:#010x}  {:>8}", asid, pc, c);
    }
    println!("--- last U-mode ecall a0 (SysCallNumber) by asid ---");
    let mut cv: Vec<_> = calls.into_iter().collect();
    cv.sort_by_key(|&(_, c)| std::cmp::Reverse(c));
    for ((asid, a0), c) in cv.into_iter().take(20) {
        println!("  asid {:>3}  a0={:<4}  {:>8}", asid, a0, c);
    }
    println!("--- (asid, a0, a1=cid) ---");
    let mut av: Vec<_> = callarg.into_iter().collect();
    av.sort_by_key(|&(_, c)| std::cmp::Reverse(c));
    for ((asid, a0, x), c) in av.into_iter().take(15) {
        println!("  asid {:>3}  a0={:<4} a1={:#x}  {:>8}", asid, a0, x, c);
    }
    println!("--- (asid, a2, a3) ---");
    let mut bv: Vec<_> = callarg2.into_iter().collect();
    bv.sort_by_key(|&(_, c)| std::cmp::Reverse(c));
    for ((asid, a2, a3), c) in bv.into_iter().take(15) {
        println!("  asid {:>3}  a2={:#x} a3={:#x}  {:>8}", asid, a2, a3, c);
    }
}

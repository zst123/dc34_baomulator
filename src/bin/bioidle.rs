//! Find the moment the system goes permanently idle (kernel wfi) and dump the
//! last 4096 executed pcs + the ASID timeline leading up to it. Used to find
//! which process was the last to run and where it blocked.
//!
//! Usage: bioidle [max_insns] [chunk_insns]

use std::collections::BTreeMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let max: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3_000_000_000);
    let chunk: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(200_000);

    let e = baomulator::emu_new();
    // pc ring is off by default (per-instruction cost); this bin reads it
    baomulator::emu_pc_ring_enable(e, true);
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
    let mut last_busy = 0u64;
    let mut last_ring: Vec<u32> = Vec::new();
    // last instruction count at which each ASID was observed running
    let mut last_seen: BTreeMap<u32, u64> = BTreeMap::new();
    let mut consec_idle = 0u32;
    while total < max {
        baomulator::emu_run(e, chunk as u32, 10);
        total += chunk;
        let wfi = baomulator::emu_dbg_wfi(e);
        let satp = baomulator::emu_dbg_csr(e, 0x180);
        let asid = (satp >> 22) & 0x1ff;
        last_seen.insert(asid, total);
        if !wfi {
            last_busy = total;
            consec_idle = 0;
            last_ring = (0..4096).map(|i| baomulator::emu_pc_ring(e, i)).collect();
        } else {
            consec_idle += 1;
        }
    }
    println!("total={total} last_busy={last_busy} consec_idle_chunks={consec_idle} (chunk={chunk})");
    println!("last chunk each ASID was sampled at:");
    for (a, t) in last_seen.iter() {
        println!("  asid {a:>3}: {t}");
    }

    // Summarize the captured ring: collapse runs, and split kernel vs user pcs.
    println!("\nlast 4096 pcs before permanent idle (collapsed):");
    let mut i = 0usize;
    let mut out = Vec::new();
    while i < last_ring.len() {
        let pc = last_ring[i];
        let mut j = i + 1;
        while j < last_ring.len() && last_ring[j] == pc {
            j += 1;
        }
        out.push((pc, j - i));
        i = j;
    }
    // print the tail (most recent) first-to-last
    for (pc, n) in out.iter() {
        let zone = if *pc >= 0xffc0_0000 {
            "kernel"
        } else if *pc >= 0x6000_0000 {
            "xip"
        } else {
            "user"
        };
        if *n > 1 {
            println!("  {pc:#010x} [{zone}] x{n}");
        } else {
            println!("  {pc:#010x} [{zone}]");
        }
    }

    let clen = baomulator::emu_console_len(e);
    let ptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
    let s = String::from_utf8_lossy(bytes);
    println!("\n=== console tail ===\n{}", &s[s.len().saturating_sub(800)..]);
}

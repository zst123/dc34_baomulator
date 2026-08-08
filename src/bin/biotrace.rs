//! BIO access tracer: dumps every BIO register access (read + write) with the
//! faulting pc/asid, run-length-collapsed. Used to trace the hal-service TRNG
//! (AvTrng) bring-up: claim -> init_core -> setup_io_config -> set_core_run_state
//! -> get_core_handle -> TXF0 kick.
//!
//! Usage: biotrace [max_insns] [start_insns]
//!   max_insns   total instructions to run (default 3e9)
//!   start_insns don't record before this point (default 0)

fn regname(addr: u32) -> String {
    const HOST: u32 = 0x5012_4000;
    const NAMES: [&str; 64] = [
        "SFR_CTRL", "SFR_CFGINFO", "SFR_CONFIG", "SFR_FLEVEL", "SFR_TXF0", "SFR_TXF1", "SFR_TXF2",
        "SFR_TXF3", "SFR_RXF0", "SFR_RXF1", "SFR_RXF2", "SFR_RXF3", "SFR_ELEVEL", "SFR_ETYPE",
        "SFR_EVENT_SET", "SFR_EVENT_CLR", "SFR_EVENT_STATUS", "SFR_EXTCLOCK", "SFR_FIFO_CLR", "r19",
        "SFR_QDIV0", "SFR_QDIV1", "SFR_QDIV2", "SFR_QDIV3", "SFR_SYNC_BYPASS", "SFR_IO_OE_INV",
        "SFR_IO_O_INV", "SFR_IO_I_INV", "SFR_IRQMASK_0", "SFR_IRQMASK_1", "SFR_IRQMASK_2",
        "SFR_IRQMASK_3", "SFR_IRQ_EDGE", "SFR_DBG_PADOUT", "SFR_DBG_PADOE", "r35", "SFR_DBG0",
        "SFR_DBG1", "SFR_DBG2", "SFR_DBG3", "SFR_MEM_GUTTER", "SFR_PERI_GUTTER", "r42", "r43",
        "EVMAP0", "EVMAP1", "EVMAP2", "EVMAP3", "EVMAP4", "EVMAP5", "EVSTAT0", "EVSTAT1", "EVSTAT2",
        "EVSTAT3", "EVSTAT4", "EVSTAT5", "FILT_BASE0", "FILT_BND0", "FILT_BASE1", "FILT_BND1",
        "FILT_BASE2", "FILT_BND2", "FILT_BASE3", "FILT_BND3",
    ];
    if addr >= 0x5012_9000 {
        let fifo = (addr - 0x5012_9000) / 0x1000;
        let off = (addr % 0x1000) / 4;
        let n = if (off as usize) < NAMES.len() { NAMES[off as usize] } else { "?" };
        return format!("FIFO{fifo}.{n}");
    }
    if addr >= 0x5012_5000 {
        return format!("IMEM+{:#x}", addr - 0x5012_5000);
    }
    let off = ((addr - HOST) / 4) as usize;
    if off < NAMES.len() { NAMES[off].to_string() } else { format!("host+{:#x}", addr - HOST) }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let max: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3_000_000_000);
    let start: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);

    let e = baomulator::emu_new();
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

    const CHUNK: u64 = 50_000_000;
    let mut total = 0u64;
    let mut on = false;
    // (marker index in trace, insn count) so we can time-stamp trace entries
    let mut marks: Vec<(u32, u64)> = Vec::new();
    while total < max {
        if !on && total >= start {
            baomulator::emu_bio_trace(e, true);
            on = true;
        }
        baomulator::emu_run(e, CHUNK as u32, 10);
        total += CHUNK;
        if on {
            marks.push((baomulator::emu_bio_trace_len(e), total));
        }
    }

    let n = baomulator::emu_bio_trace_len(e);
    eprintln!("# {n} BIO accesses over {total} insns");

    // run-length collapse on (addr, is_write, pc, asid); values printed for the
    // first and last of a run.
    let mut i = 0u32;
    let mut mi = 0usize;
    while i < n {
        while mi < marks.len() && marks[mi].0 <= i {
            println!("--- t={}M insns ---", marks[mi].1 / 1_000_000);
            mi += 1;
        }
        let (a, v, w, pc, asid) = baomulator::emu_bio_trace_get(e, i);
        let mut j = i + 1;
        let mut lastv = v;
        while j < n {
            let (a2, v2, w2, pc2, asid2) = baomulator::emu_bio_trace_get(e, j);
            if a2 != a || w2 != w || pc2 != pc || asid2 != asid {
                break;
            }
            lastv = v2;
            j += 1;
        }
        let cnt = j - i;
        let dir = if w { "W" } else { "R" };
        let val = if cnt > 1 && lastv != v {
            format!("{v:#x}..{lastv:#x}")
        } else {
            format!("{v:#x}")
        };
        let rep = if cnt > 1 { format!(" x{cnt}") } else { String::new() };
        println!("[{i:>7}] asid{asid:>3} pc={pc:#010x} {dir} {:<18} {val}{rep}", regname(a));
        i = j;
    }

    let (lv, k) = baomulator::emu_dbg_bio(e);
    println!("\nbio final: levels={lv:#x} kicked={k:#x} SFR_CTRL={:#x}",
        baomulator::emu_dbg_read32(e, 0x5012_4000));

    let clen = baomulator::emu_console_len(e);
    let ptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, clen) };
    let s = String::from_utf8_lossy(bytes);
    println!("\n=== console lines mentioning bio/trng/run-state ===");
    for line in s.lines() {
        let l = line.to_ascii_lowercase();
        if l.contains("trng") || l.contains("bio") || l.contains("run-state") || l.contains("timeout on set_core")
        {
            println!("{line}");
        }
    }
    println!("\n=== console tail ===\n{}", &s[s.len().saturating_sub(1200)..]);
}

//! Sample (satp, pc) after a point to see which process spins and where.
//! Usage: aspid [skip_millions] [samples]
fn main() {
    let skip_m: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(2800);
    let nsamp: u32 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(4000);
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
    while total < skip_m * 1_000_000 {
        baomulator::emu_run(e, 10_000_000, 10);
        total += 10_000_000;
    }
    let clen = baomulator::emu_console_len(e);
    let cptr = baomulator::emu_console_ptr(e);
    let bytes = unsafe { std::slice::from_raw_parts(cptr, clen) };
    println!("console tail: {}", String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(200)..]));
    // irqarray1 (0xe0005000) / irqarray3 (0xe0007000) state
    for arr in [1u32, 2, 3] {
        let base = 0xe000_4000 + arr * 0x1000;
        let soft = baomulator::emu_dbg_read32(e, base);
        let edge = baomulator::emu_dbg_read32(e, base + 4);
        let pol = baomulator::emu_dbg_read32(e, base + 8);
        let status = baomulator::emu_dbg_read32(e, base + 0xc);
        let pend = baomulator::emu_dbg_read32(e, base + 0x10);
        let en = baomulator::emu_dbg_read32(e, base + 0x14);
        println!("irqarray{arr}: edge={edge:#06x} pol={pol:#06x} status={status:#06x} pending={pend:#06x} enable={en:#06x} (soft reads {soft:#x})");
    }
    use std::collections::BTreeMap;
    let mut by_asid: BTreeMap<u32, u32> = BTreeMap::new();
    let mut pcs: BTreeMap<(u32, u32), u32> = BTreeMap::new();
    for _ in 0..nsamp {
        baomulator::emu_run(e, 4096, 10);
        let satp = baomulator::emu_dbg_csr(e, 0x180);
        let asid = (satp >> 22) & 0x1ff;
        let pc = baomulator::emu_dbg_pc(e);
        *by_asid.entry(asid).or_default() += 1;
        *pcs.entry((asid, pc)).or_insert(0) += 1;
    }
    println!("samples by ASID (pid):");
    for (a, n) in by_asid.iter() {
        println!("  asid {a}: {n}");
    }
    println!("top pcs:");
    let mut v: Vec<_> = pcs.into_iter().collect();
    v.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for ((a, pc), n) in v.iter().take(25) {
        println!("  asid {a} pc={pc:#010x} x{n}");
    }
}

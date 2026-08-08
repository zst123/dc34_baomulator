//! Where is every userspace thread parked? Records the last user-mode pc per
//! (ASID, stack page) and prints them ordered by how recently they ran, so a
//! thread blocked in a syscall shows up as a stale entry whose pc is the call
//! site.
//!
//! Usage: biostuck [max_insns]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let max: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(3_000_000_000);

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
    baomulator::emu_lastpc_enable(e, true);

    const CHUNK: u64 = 100_000_000;
    let mut total = 0u64;
    while total < max {
        baomulator::emu_run(e, CHUNK as u32, 10);
        total += CHUNK;
    }
    let last = baomulator::emu_insn_ctr(e);
    println!("# ran {total} insns ({last} counted)");

    let scname = |n: u32| -> &'static str {
        match n {
            2 => "MapMemory", 3 => "Yield", 5 => "ClaimInterrupt", 9 => "WaitEvent",
            10 => "IncreaseHeap", 14 => "CreateServerWithAddress", 15 => "ReceiveMessage",
            16 => "SendMessage", 17 => "Connect", 18 => "CreateThread", 19 => "UnmapMemory",
            20 => "ReturnMemory", 21 => "CreateProcess", 22 => "TerminateProcess",
            24 => "TrySendMessage", 25 => "TryConnect", 26 => "ReturnScalar1",
            27 => "ReturnScalar2", 28 => "TryReceiveMessage", 29 => "CreateServer",
            31 => "CreateServerId", 32 => "GetThreadId", 33 => "GetProcessId",
            36 => "JoinThread", 37 => "SetExceptionHandler", 40 => "ReturnScalar5",
            41 => "ReplyAndReceiveNext", 43 => "RegisterSwapper", 44 => "SwapOp",
            45 => "RawTrng", 46 => "PlatformSpecific",
            _ => "?",
        }
    };

    let mut rows: Vec<(u32, u32, u32, u32, u64, (u32, u32, u32, u32))> = Vec::new();
    for idx in 0..(512u32 * 64) {
        let (pc, sp, ctr) = baomulator::emu_lastpc_get(e, idx);
        if ctr != 0 {
            rows.push((idx / 64, idx, pc, sp, ctr, baomulator::emu_lastcall_get(e, idx)));
        }
    }
    rows.sort_by_key(|r| (r.0, std::cmp::Reverse(r.4)));
    println!(
        "{:>5} {:>10} {:>10} {:>14} {:>12}  syscall (a0..a3)",
        "asid", "last pc", "sp", "insn", "age"
    );
    for (asid, _idx, pc, sp, ctr, (a0, a1, a2, a3)) in rows {
        println!(
            "{asid:>5} {pc:#010x} {sp:#010x} {ctr:>14} {:>12}  {:>24}({a0}) a1={a1:#x} a2={a2:#x} a3={a3:#x}",
            last - ctr,
            scname(a0)
        );
    }
}

//! vaultkill — causal test for "does PID 13 (dc34-vault) die *because* the
//! swapper (PID 2) died?".
//!
//! Kills one process by forcing its pc to an unmapped kernel VA (0xfff00000),
//! so the kernel terminates it exactly as if it had faulted on its own, then
//! runs on and prints the console so we can see the downstream cascade.
//!
//! Usage: vaultkill <max_insns> <kill_pc_hex> <kill_asid>
//!   kill_pc = 0xffffffff : trigger mode - once the console prints
//!             "dc34-vault PID is 13", single-step until `kill_asid` is the
//!             running (User-mode) context, then kill it. This is the mode
//!             used for the causal test, because XIP processes share text VAs
//!             so a bare pc breakpoint hits the wrong PID.
//!   kill_pc = <addr>     : break at that pc, kill only if satp.ASID matches.
//!   kill_pc = 0 or kill_asid = 0 : control run, no kill.
//!
//! Result (2026-08-08): killing ONLY ASID 2 (xous-swapper) reproduces
//! "PROGRAM HALT: CPU Exception on PID 13: Instruction page fault of
//! 0xffd12dd0" verbatim - see research/notes-vault.md.
fn main() {
    let max: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(1_500_000_000);
    let kill_pc = std::env::args()
        .nth(2)
        .map(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap())
        .unwrap_or(0x2_b8ae);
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
    // ASID to kill (0 = control run, no kill). XIP processes share text VAs,
    // so the kill must be gated on satp.ASID (== PID in Xous).
    let kill_asid: u32 = std::env::args().nth(3).and_then(|s| s.parse().ok()).unwrap_or(2);
    if kill_pc != 0 && kill_asid != 0 && kill_pc != 0xffff_ffff {
        baomulator::emu_set_break_pc(e, kill_pc);
        println!("[vaultkill] arming: kill ASID {kill_asid} when pc reaches {kill_pc:#x}");
    } else {
        println!("[vaultkill] control run (no kill)");
    }
    let mut total = 0u64;
    let mut last = 0usize;
    let mut armed = kill_pc != 0 && kill_asid != 0;
    let mut skipped = 0u32;
    while total < max {
        let r = baomulator::emu_run(e, 1_000_000, 10);
        total = baomulator::emu_time_ns(e) / 10;
        // trigger mode: once the console shows `trigger`, kill `kill_asid` at
        // the next instruction it executes (no pc dependency).
        if armed && kill_pc == 0xffff_ffff {
            let clen = baomulator::emu_console_len(e);
            let bytes = unsafe { std::slice::from_raw_parts(baomulator::emu_console_ptr(e), clen) };
            if String::from_utf8_lossy(bytes).contains("dc34-vault PID is 13") {
                for _ in 0..2_000_000u32 {
                    baomulator::emu_run(e, 1, 10);
                    if (baomulator::emu_dbg_csr(e, 0x180) >> 22) & 0x1ff == kill_asid
                        && baomulator::emu_dbg_prv(e) == 0
                    {
                        println!(
                            "\n[vaultkill] KILL ASID {kill_asid} at pc {:#x} (~{} insns)",
                            baomulator::emu_dbg_pc(e),
                            baomulator::emu_time_ns(e) / 10
                        );
                        baomulator::emu_set_pc(e, 0xfff0_0000);
                        armed = false;
                        break;
                    }
                }
                if armed {
                    println!("\n[vaultkill] ASID {kill_asid} never scheduled - giving up");
                    armed = false;
                }
            }
        }
        if r == 2 && armed {
            let asid = (baomulator::emu_dbg_csr(e, 0x180) >> 22) & 0x1ff;
            if asid == kill_asid {
                // 0xfff0_0000 is in the kernel VA window but unmapped in every
                // process -> fetch faults -> kernel terminates the process.
                println!("\n[vaultkill] KILL: pc {kill_pc:#x} in ASID {asid} at ~{total} insns");
                baomulator::emu_set_pc(e, 0xfff0_0000);
                baomulator::emu_set_break_pc(e, 0);
                armed = false;
            } else {
                skipped += 1;
                baomulator::emu_set_break_pc(e, 0);
                baomulator::emu_run(e, 1, 10);
                baomulator::emu_set_break_pc(e, kill_pc);
            }
        }
        let clen = baomulator::emu_console_len(e);
        if clen > last {
            let bytes = unsafe { std::slice::from_raw_parts(baomulator::emu_console_ptr(e), clen) };
            print!("{}", String::from_utf8_lossy(&bytes[last..]));
            use std::io::Write;
            std::io::stdout().flush().ok();
            last = clen;
        }
    }
    let fb = unsafe { std::slice::from_raw_parts(baomulator::emu_fb_ptr(e), baomulator::emu_fb_len(e)) };
    println!("\n[vaultkill] fb lit = {} (bp skips: {skipped})", fb.chunks(4).filter(|p| p[0] != 0).count());
}

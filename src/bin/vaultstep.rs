//! vaultstep — single-step the machine across the PID-13 death window and
//! break the instant a *user-mode* pc lands in kernel text (>= 0xffc00000),
//! which is the fatal "Instruction page fault of 0xffd12dd0" event.
//! Records a (pc, satp, sepc, prv) ring so the transfer of control that got
//! us there can be identified exactly.
//!
//! Usage: vaultstep [skip_m=540] [span_m=40]
use baomulator::cpu::{CSR_MIM, CSR_SIM, IRQ_M_EXT, IRQ_S_EXT};

const CSR_SATP: usize = 0x180;
const CSR_SEPC: usize = 0x141;
const CSR_SCAUSE: usize = 0x142;
const CSR_STVAL: usize = 0x143;
const CSR_STVEC: usize = 0x105;

const RING: usize = 1 << 21;

fn main() {
    let skip_m: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(540);
    let span_m: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(40);
    let ep = unsafe { &mut *baomulator::emu_new() };
    for (addr, path) in [
        (0x6006_0000u32, "web/fw/loader.0.bin"),
        (0x6009_fd00, "web/fw/xous.0.bin"),
        (0x7000_0000, "web/fw/swap.0.bin"),
    ] {
        let data = std::fs::read(path).unwrap();
        assert!(ep.mach.load_bytes(addr, &data));
        if addr == 0x6006_0000 {
            ep.mach.load_bytes(0x6002_0000, &data[..768]);
        }
    }
    // fast-forward
    let mut total = 0u64;
    while total < skip_m * 1_000_000 {
        baomulator::emu_run(ep, 1_000_000, 10);
        total += 1_000_000;
    }
    eprintln!("fast-forward done at {total}");

    // ring of (pc, satp, sepc, prv|scause<<8)
    let mut ring: Vec<[u32; 4]> = vec![[0; 4]; RING];
    let mut rp = 0usize;
    let mut mip = 0u32;
    let mut hit = false;
    let end = total + span_m * 1_000_000;
    let mut i = 0u64;
    let mut seen: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    while total < end {
        if i & 63 == 0 {
            let pending = ep.mach.irq_pending();
            mip = 0;
            if pending & ep.cpu.csr[CSR_SIM] != 0 {
                mip |= 1 << IRQ_S_EXT;
            }
            if pending & ep.cpu.csr[CSR_MIM] != 0 {
                mip |= 1 << IRQ_M_EXT;
            }
        }
        i += 1;
        seen.insert(ep.cpu.csr[CSR_SATP]);
        ring[rp & (RING - 1)] = [ep.cpu.pc, ep.cpu.csr[CSR_SATP], ep.cpu.csr[CSR_SEPC], ep.cpu.prv as u32];
        rp += 1;
        let was_wfi = ep.cpu.wfi;
        ep.cpu.step(&mut ep.mach, mip);
        ep.mach.tick(if was_wfi && ep.cpu.wfi { 10 * 2048 } else { 10 });
        total += 1;
        if ep.cpu.prv == 0 && ep.cpu.pc >= 0xffc0_0000 {
            hit = true;
            break;
        }
    }
    if !hit {
        println!("no U-mode jump into kernel text within {span_m}M insns (ended {total})");
        return;
    }
    let satp = ep.cpu.csr[CSR_SATP];
    println!("== U-MODE pc={:#010x} at insn {total} ==", ep.cpu.pc);
    println!(
        "satp={satp:#x} asid={} prv={} sepc={:#x} scause={:#x} stval={:#x} stvec={:#x}",
        (satp >> 22) & 0x1ff,
        ep.cpu.prv,
        ep.cpu.csr[CSR_SEPC],
        ep.cpu.csr[CSR_SCAUSE],
        ep.cpu.csr[CSR_STVAL],
        ep.cpu.csr[CSR_STVEC],
    );
    const N: [&str; 32] = [
        "zero", "ra", "sp", "gp", "tp", "t0", "t1", "t2", "s0", "s1", "a0", "a1", "a2", "a3", "a4", "a5",
        "a6", "a7", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9", "s10", "s11", "t3", "t4", "t5", "t6",
    ];
    for r in 0..32 {
        print!("{}={:#x} ", N[r], ep.cpu.x[r]);
        if r % 6 == 5 {
            println!();
        }
    }
    println!();

    // --- memory dumps around the interesting VAs (current satp = PID13) ---
    let root = (satp & 0x3f_ffff) << 12;
    fn walk(m: &mut baomulator::bus::Machine, root: u32, va: u32) -> Option<u32> {
        let pte1 = m.read32_phys(root + ((va >> 22) & 0x3ff) * 4);
        if pte1 & 1 == 0 {
            return None;
        }
        if pte1 & 0xe != 0 {
            return Some(((pte1 >> 10 & !0x3ff) << 12) | (va & 0x3f_ffff));
        }
        let l2 = (pte1 >> 10) << 12;
        let pte0 = m.read32_phys(l2 + ((va >> 12) & 0x3ff) * 4);
        if pte0 & 1 == 0 {
            return None;
        }
        Some(((pte0 >> 10) << 12) | (va & 0xfff))
    }
    println!("== PID13 PT: kernel-text pages ==");
    for p in [0xff800000u32, 0xff801000, 0xffc00000, 0xffd00000, 0xffd12000, 0xffd13000] {
        let l1i = (p >> 22) & 0x3ff;
        let pte1 = ep.mach.read32_phys(root + l1i * 4);
        let l2 = (pte1 >> 10) << 12;
        let pte0 = if pte1 & 1 != 0 && pte1 & 0xe == 0 {
            ep.mach.read32_phys(l2 + ((p >> 12) & 0x3ff) * 4)
        } else {
            0
        };
        println!("  va {p:#010x} L1[{l1i:#x}]={pte1:#010x} L2pte={pte0:#010x} (V={} X={} U={})", pte0 & 1, (pte0 >> 3) & 1, (pte0 >> 4) & 1);
    }
    // --- ProcessImpl (0xff801000) comparison across all satps seen ---
    println!("== ProcessImpl @0xff801000 per satp seen ==");
    let mut satps: Vec<u32> = seen.iter().copied().collect();
    satps.sort_by_key(|s| (s >> 22) & 0x1ff);
    for s in satps {
        let r = (s & 0x3f_ffff) << 12;
        let pa = match walk(&mut ep.mach, r, 0xff80_1000) {
            Some(p) => p,
            None => {
                println!("  asid {:<3} satp={s:#010x} root={r:#010x}  0xff801000 UNMAPPED", (s >> 22) & 0x1ff);
                continue;
            }
        };
        let scratch = ep.mach.read32_phys(pa);
        let hwthread = ep.mach.read32_phys(pa + 4);
        print!(
            "  asid {:<3} satp={s:#010x} root={r:#010x} PROCpage_pa={pa:#010x} scratch={scratch:#x} hardware_thread={hwthread}\n    thread sepc:",
            (s >> 22) & 0x1ff
        );
        for t in 0..31u32 {
            let sepc = ep.mach.read32_phys(pa + 128 + t * 128 + 124);
            if sepc != 0 {
                print!(" t{t}={sepc:#x}");
            }
        }
        println!();
    }
    println!("== code dumps ==");
    for (lbl, lo, hi) in [
        ("0xffd12dc0 (pre-fault site)", 0xffd1_2dc0u32, 0xffd1_2de0u32),
        ("0xffd13060", 0xffd1_3060, 0xffd1_30a8),
        ("0xffd04b40", 0xffd0_4b40, 0xffd0_4b80),
        ("0xffd0a950 (ra)", 0xffd0_a950, 0xffd0_a978),
    ] {
        println!("-- {lbl} --");
        let mut a = lo;
        while a < hi {
            match walk(&mut ep.mach, root, a) {
                None => println!("  {a:#010x} <UNMAPPED>"),
                Some(pa) => println!("  {a:#010x} {:08x}", ep.mach.read32_phys(pa)),
            }
            a += 4;
        }
    }

    // Walk back through the ring: show the last N records with satp/prv/sepc,
    // collapsing runs of same (pc,satp,prv).
    let want = 30000usize.min(rp);
    println!("== trace (last {want} steps: pc satp asid prv sepc) ==");
    let mut prev: Option<[u32; 4]> = None;
    let mut run = 0u32;
    let mut lines: Vec<String> = Vec::new();
    for k in (rp - want)..rp {
        let r = ring[k & (RING - 1)];
        if Some(r) == prev {
            run += 1;
            continue;
        }
        if run > 1 {
            lines.push(format!("      x{run}"));
        }
        lines.push(format!(
            "  pc={:#010x} satp={:#010x} asid={:<3} prv={} sepc={:#010x}",
            r[0],
            r[1],
            (r[1] >> 22) & 0x1ff,
            r[3],
            r[2]
        ));
        prev = Some(r);
        run = 1;
    }
    if run > 1 {
        lines.push(format!("      x{run}"));
    }
    for l in &lines {
        println!("{l}");
    }

    // console tail
    let c = String::from_utf8_lossy(&ep.mach.soc.console).to_string();
    let tail: String = c.chars().rev().take(1500).collect::<Vec<_>>().into_iter().rev().collect();
    println!("== console tail ==\n{tail}");
}

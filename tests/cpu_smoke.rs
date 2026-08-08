//! CPU smoke tests using hand-encoded RV32 instructions.
//! Run natively: cargo test

use baomulator::bus::Machine;
use baomulator::cpu::*;

const RAM: u32 = 0x1000_0000;

fn setup(program: &[u32], c_instrs: &[(u32, u16)]) -> (Cpu, Machine) {
    let mut mach = Machine::new();
    mach.add_region(RAM, 0x1_0000, true);
    for (i, w) in program.iter().enumerate() {
        mach.write32_phys(RAM + 4 * i as u32, *w);
    }
    for (off, h) in c_instrs {
        mach.write16_phys(RAM + off, *h);
    }
    (Cpu::new(RAM), mach)
}

fn run(cpu: &mut Cpu, mach: &mut Machine, n: usize) {
    for _ in 0..n {
        cpu.step(mach, 0);
    }
}

// encoding helpers
fn r(op: u32, rd: u32, f3: u32, rs1: u32, rs2: u32, f7: u32) -> u32 {
    f7 << 25 | rs2 << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
}
fn i(op: u32, rd: u32, f3: u32, rs1: u32, imm: i32) -> u32 {
    ((imm as u32) & 0xfff) << 20 | rs1 << 15 | f3 << 12 | rd << 7 | op
}
fn s(op: u32, f3: u32, rs1: u32, rs2: u32, imm: i32) -> u32 {
    let u = imm as u32;
    (u >> 5) << 25 | rs2 << 20 | rs1 << 15 | f3 << 12 | (u & 31) << 7 | op
}
fn b(op: u32, f3: u32, rs1: u32, rs2: u32, imm: i32) -> u32 {
    let u = imm as u32;
    (u >> 12 & 1) << 31
        | (u >> 5 & 0x3f) << 25
        | rs2 << 20
        | rs1 << 15
        | f3 << 12
        | (u >> 1 & 0xf) << 8
        | (u >> 11 & 1) << 7
        | op
}
fn u(op: u32, rd: u32, imm20: u32) -> u32 {
    imm20 << 12 | rd << 7 | op
}

#[test]
fn alu_and_branches() {
    // addi x1, x0, 5 ; addi x2, x0, 7 ; add x3, x1, x2 ; sub x4, x2, x1
    // mul x5, x1, x2 ; div x6, x2, x1 ; rem x7, x2, x1
    // bne x1, x2, +8 (skip next) ; addi x8, x0, 99 ; addi x8, x0, 42
    let prog = [
        i(0x13, 1, 0, 0, 5),
        i(0x13, 2, 0, 0, 7),
        r(0x33, 3, 0, 1, 2, 0),
        r(0x33, 4, 0, 2, 1, 0x20), // sub x4 = x2 - x1
        r(0x33, 5, 0, 1, 2, 1),
        r(0x33, 6, 4, 2, 1, 1),
        r(0x33, 7, 6, 2, 1, 1),
        b(0x63, 1, 1, 2, 8),
        i(0x13, 8, 0, 0, 99),
        i(0x13, 8, 0, 0, 42),
    ];
    let (mut cpu, mut mach) = setup(&prog, &[]);
    run(&mut cpu, &mut mach, 10);
    assert_eq!(cpu.x[3], 12);
    assert_eq!(cpu.x[4], 2);
    assert_eq!(cpu.x[5], 35);
    assert_eq!(cpu.x[6], 1);
    assert_eq!(cpu.x[7], 2);
    assert_eq!(cpu.x[8], 42);
}

#[test]
fn loads_stores() {
    // lui x1, %hi(RAM+0x400); addi x1, x1, %lo; addi x2, x0, -1
    // sw x2, 0(x1); lhu x3, 0(x1); lb x4, 0(x1); lw x5, 0(x1)
    let prog = [
        u(0x37, 1, (RAM + 0x400) >> 12),
        i(0x13, 2, 0, 0, -1),
        s(0x23, 2, 1, 2, 0),
        i(0x03, 3, 5, 1, 0),
        i(0x03, 4, 0, 1, 0),
        i(0x03, 5, 2, 1, 0),
    ];
    let (mut cpu, mut mach) = setup(&prog, &[]);
    run(&mut cpu, &mut mach, 6);
    assert_eq!(cpu.x[3], 0xffff);
    assert_eq!(cpu.x[4], 0xffff_ffff);
    assert_eq!(cpu.x[5], 0xffff_ffff);
}

#[test]
fn compressed() {
    // c.li x8, 7; c.addi x8, 1; c.swsp x8, 0(sp); c.lwsp x9, 0(sp)
    let c_li_x8_7: u16 = 0b010_0_01000_00111_01;
    let c_addi_x8_1: u16 = 0b000_0_01000_00001_01;
    let c_swsp_x8_0: u16 = 0b110_00_0000_01000_10;
    let c_lwsp_x9_0: u16 = 0b010_0_01001_00000_10;
    let (mut cpu, mut mach) = setup(&[], &[
        (0, c_li_x8_7),
        (2, c_addi_x8_1),
        (4, c_swsp_x8_0),
        (6, c_lwsp_x9_0),
    ]);
    cpu.x[2] = RAM + 0x800; // sp
    run(&mut cpu, &mut mach, 4);
    assert_eq!(cpu.x[8], 8);
    assert_eq!(cpu.x[9], 8);
}

#[test]
fn compressed_immediates() {
    // c.lw with uimm 0x0c: encoding 0x465c = c.lw a5, 0xc(a2)
    // uimm[5:3]=inst[12:10], uimm[2]=inst[6], uimm[6]=inst[5]
    let (mut cpu, mut mach) = setup(&[], &[]);
    cpu.x[12] = RAM + 0x100; // a2
    mach.write32_phys(RAM + 0x10c, 0xdead_beef);
    mach.write16_phys(RAM, 0x465c);
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.x[15], 0xdead_beef);

    // c.sw with uimm 0x24: funct3=110, uimm[5:3]=100, rs1'=a2, uimm[2]=1, uimm[6]=0, rd'=a5
    let c_sw: u16 = 0b110_100_011_10_111_00;
    cpu.pc = RAM;
    cpu.x[11] = RAM + 0x200;
    cpu.x[15] = 0x1234_5678;
    mach.write16_phys(RAM, c_sw);
    cpu.step(&mut mach, 0);
    assert_eq!(mach.read32_phys(RAM + 0x224), 0x1234_5678);

    // c.beqz taken: encode imm 0x48 like the real instruction 0xc5a1
    // (imm[8|4:3|7:6|2:1|5] = inst[12|11:10|6:5|4:3|2])
    let c_beqz: u16 = 0xc5a1; // c.beqz a1, +0x48
    cpu.pc = RAM;
    cpu.x[11] = 0; // a1 = 0 -> branch taken
    mach.write16_phys(RAM, c_beqz);
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.pc, RAM + 0x48);
    // not taken
    cpu.pc = RAM;
    cpu.x[11] = 1;
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.pc, RAM + 2);
}

#[test]
fn atomics_and_ecall() {
    // x1 = RAM+0x100; x2 = 5; amoswap.w x3, x2, (x1); lr.w x4, (x1); sc.w x5, x2, (x1)
    let prog = [
        u(0x37, 1, (RAM + 0x1000) >> 12),
        i(0x13, 2, 0, 0, 5),
        r(0x2f, 3, 2, 1, 2, 0x04), // amoswap.w (f5=00001 -> f7=0x04)
        r(0x2f, 4, 2, 1, 0, 0x08), // lr.w (f5=00010 -> f7=0x08)
        r(0x2f, 5, 2, 1, 2, 0x0c), // sc.w (f5=00011 -> f7=0x0c)
        i(0x73, 0, 0, 0, 0),        // ecall
    ];
    let (mut cpu, mut mach) = setup(&prog, &[]);
    run(&mut cpu, &mut mach, 5);
    assert_eq!(cpu.x[3], 0); // old value
    assert_eq!(cpu.x[4], 5);
    assert_eq!(cpu.x[5], 0); // sc success
    assert_eq!(mach.read32_phys(RAM + 0x1000), 5);
    // ecall from M: mepc set, mcause=11, pc=mtvec base (0 default)
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.csr[CSR_MCAUSE], 11);
    assert_eq!(cpu.csr[CSR_MEPC], RAM + 20);
}

#[test]
fn mret_and_vm() {
    // Set up Sv32 with an identity megapage over RAM, drop to S via mret,
    // enable satp, fetch through translation.
    let (mut cpu, mut mach) = setup(&[], &[]);
    // page table at RAM+0x2000: L1 entry for VA 0x1000_0000 (vpn1 = 0x40)
    let pt = RAM + 0x2000;
    let pte = ((RAM >> 12) << 10) | 0xCF; // ppn, D|A|G|U? flags: V|R|W|X|A|D
    mach.write32_phys(pt + 4 * ((RAM >> 22) & 0x3ff), pte);
    cpu.csr[CSR_SATP] = 0x8000_0000 | (pt >> 12);
    // mret to S at RAM
    cpu.csr[CSR_MEPC] = RAM;
    cpu.csr[CSR_MSTATUS] = 1 << 11; // MPP=S
    mach.write32_phys(RAM, i(0x13, 1, 0, 0, 3)); // addi x1, x0, 3
    mach.write32_phys(RAM + 4, 0x10200073); // sret -> stays in S, sepc must be set... skip
    // execute mret
    mach.write32_phys(RAM + 0x1000, 0x30200073);
    cpu.pc = RAM + 0x1000;
    cpu.step(&mut mach, 0); // mret
    assert_eq!(cpu.prv, PRV_S);
    assert_eq!(cpu.pc, RAM);
    cpu.step(&mut mach, 0); // addi via translation
    assert_eq!(cpu.x[1], 3);
}

fn j(op: u32, rd: u32, imm: i32) -> u32 {
    let u = imm as u32;
    (u >> 20 & 1) << 31
        | (u >> 1 & 0x3ff) << 21
        | (u >> 11 & 1) << 20
        | (u >> 12 & 0xff) << 12
        | rd << 7
        | op
}

#[test]
fn jal_low_imm_bits() {
    // Regression: JAL imm[10:1] comes from instr[30:21]; after `instr >> 20`
    // the mask must be 0x7fe (bits 1..=10). A 0x7e0 mask silently drops
    // imm[4:1], sending 2-byte-aligned jump targets up to 30 bytes off.
    // This bug broke the loader's ed25519 kernel sigcheck (see
    // research/sigcheck-truth.md and PROGRESS_LOG.md, sigcheck agent).
    let mut mach = Machine::new();
    mach.add_region(RAM, 0x1_0000, true);
    // forward: jal ra, +0x2e (imm[4:1] = 0b0111 != 0)
    mach.write32_phys(RAM, j(0x6f, 1, 0x2e));
    mach.write32_phys(RAM + 0x2e, i(0x13, 5, 0, 0, 0x55)); // addi x5, x0, 0x55
    // backward with imm[4:1] != 0: jal x0, -0x12 from 0x40 -> 0x2e
    mach.write32_phys(RAM + 0x40, j(0x6f, 0, -0x12));
    let mut cpu = Cpu::new(RAM);
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.pc, RAM + 0x2e, "forward jal must honor imm[4:1]");
    assert_eq!(cpu.x[1], RAM + 4, "link address");
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.x[5], 0x55);
    cpu.pc = RAM + 0x40;
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.pc, RAM + 0x2e, "backward jal must honor imm[4:1]");
}


// ---- decoded-block cache: invalidation and step/run_slice equivalence ----

#[test]
fn rewritten_instruction_is_re_decoded() {
    // The decoded-block cache keys on physical address, so a plain store over
    // previously executed code must invalidate it. Without that the boot
    // corrupts silently: the guest demand-pages and the swapper decrypts code
    // straight into RAM.
    let mut mach = Machine::new();
    mach.add_region(RAM, 0x1_0000, true);
    let mut cpu = Cpu::new(RAM);
    mach.write32_phys(RAM, i(0x13, 3, 0, 0, 1)); // addi x3, x0, 1
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.x[3], 1);

    cpu.pc = RAM;
    mach.write32_phys(RAM, i(0x13, 3, 0, 0, 2)); // addi x3, x0, 2
    cpu.step(&mut mach, 0);
    assert_eq!(cpu.x[3], 2, "stale decoded op was re-executed");
}

#[test]
fn store_into_the_running_block_takes_effect() {
    // Hardest case: an instruction *inside the block being executed* rewrites a
    // later instruction of that same block. The block runner has to notice and
    // bail out mid-block rather than finish walking the stale decode.
    let prog = [
        u(0x37, 5, RAM >> 12),     // lui  x5, RAM        (x5 = RAM)
        u(0x37, 6, 0x00200),       // lui  x6, 0x200
        i(0x13, 6, 0, 6, 0x193),   // addi x6, x6, 0x193  (word = addi x3,x0,2)
        s(0x23, 2, 5, 6, 20),      // sw   x6, 20(x5)
        i(0x13, 3, 0, 0, 1),       // addi x3, x0, 1
        i(0x13, 3, 0, 0, 9),       // addi x3, x0, 9   <- overwritten above
    ];
    let (mut cpu, mut mach) = setup(&prog, &[]);
    let (n, _) = cpu.run_slice(&mut mach, 0, 6, 0);
    assert_eq!(n, 6);
    assert_eq!(cpu.x[6], i(0x13, 3, 0, 0, 2), "test built the wrong word");
    assert_eq!(cpu.x[3], 2, "the block kept running its stale decoded ops");
}

#[test]
fn run_slice_matches_step_instruction_for_instruction() {
    // `run_slice` (blocks, hoisted interrupt check, batched device ticks) must
    // be indistinguishable from the per-instruction `step` + `tick` loop.
    let prog = [
        i(0x13, 1, 0, 0, 10),    // addi x1, x0, 10
        i(0x13, 2, 0, 0, 0),     // addi x2, x0, 0
        r(0x33, 2, 0, 2, 1, 0),  // add  x2, x2, x1    <- loop body
        i(0x13, 1, 0, 1, -1),    // addi x1, x1, -1
        b(0x63, 1, 1, 0, -8),    // bne  x1, x0, -8
        u(0x17, 7, 1),           // auipc x7, 1
        j(0x6f, 8, 8),           // jal  x8, +8
        i(0x13, 9, 0, 0, 0x77),  // (jumped over)
        i(0x13, 10, 0, 0, 0x11), // addi x10, x0, 0x11
        j(0x6f, 0, 0),           // jal  x0, 0   (spin here)
    ];
    let (mut a, mut ma) = setup(&prog, &[]);
    let (mut c, mut mb) = setup(&prog, &[]);
    for _ in 0..64 {
        a.step(&mut ma, 0);
        ma.tick(10);
    }
    let (n, _) = c.run_slice(&mut mb, 0, 64, 10);
    assert_eq!(n, 64);
    assert_eq!(a.pc, c.pc);
    assert_eq!(a.instret, c.instret);
    assert_eq!(a.x, c.x);
    assert_eq!(ma.time_ns(), mb.time_ns());
    assert_eq!(a.x[2], 55, "sum 10..1");
    assert_eq!(a.x[10], 0x11);
}

#[test]
fn run_slice_resumes_mid_block_exactly() {
    // `emu_run` cuts the run into interrupt-sampling windows, which land in the
    // *middle* of a decoded block far more often than not; `run_slice` saves the
    // position and carries on there next time. Chopping the same program at
    // every window size from 1 to 17 must produce the identical machine — and
    // the identical virtual clock, since device time is batched inside a block
    // and the cut flushes it.
    let prog = [
        i(0x13, 1, 0, 0, 40),    // addi x1, x0, 40
        i(0x13, 2, 0, 0, 0),     // addi x2, x0, 0
        r(0x33, 2, 0, 2, 1, 0),  // add  x2, x2, x1    <- loop body
        i(0x13, 1, 0, 1, -1),    // addi x1, x1, -1
        b(0x63, 1, 1, 0, -8),    // bne  x1, x0, -8
        u(0x17, 7, 1),           // auipc x7, 1
        j(0x6f, 8, 8),           // jal  x8, +8
        i(0x13, 9, 0, 0, 0x77),  // (jumped over)
        i(0x13, 10, 0, 0, 0x11), // addi x10, x0, 0x11
        j(0x6f, 0, 0),           // jal  x0, 0   (spin here)
    ];
    const N: u32 = 300;
    let (mut a, mut ma) = setup(&prog, &[]);
    for _ in 0..N {
        a.step(&mut ma, 0);
        ma.tick(10);
    }
    for window in 1..=17u32 {
        let (mut c, mut mb) = setup(&prog, &[]);
        let mut done = 0;
        while done < N {
            let (got, _) = c.run_slice(&mut mb, 0, window.min(N - done), 10);
            assert!(got > 0, "run_slice made no progress at window {window}");
            done += got;
        }
        assert_eq!(done, N, "window {window}");
        assert_eq!(a.pc, c.pc, "pc, window {window}");
        assert_eq!(a.instret, c.instret, "instret, window {window}");
        assert_eq!(a.x, c.x, "registers, window {window}");
        assert_eq!(ma.time_ns(), mb.time_ns(), "virtual clock, window {window}");
    }
}

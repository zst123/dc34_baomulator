# DC34 Badge Emulator — Progress Log

Goal: browser-based (WebAssembly) functional emulator for the DEF CON 34 badge
(Baochip-1x SoC, Xous OS), booting the real firmware from
https://defcon.org/34b/latest.zip. Focus: LCD + buttons first, then remaining
hardware.

## 2026-08-06 15:15 UTC — Project kickoff
- Downloaded firmware: `research/latest/{loader.uf2, xous.uf2, swap.uf2}`
  (from https://defcon.org/34b/latest.zip).
- Badge help page (https://defcon.org/34b/) reviewed. Key facts:
  - SoC: Baochip-1x (RISC-V, VexRiscv-family), chip source:
    github.com/baochip/baochip-1x
  - OS: Xous (pure Rust microkernel), firmware repos: dc34-vault (badge UI),
    dc34-console, dc34-api, dc34-core-hw (hardware design)
  - Peripheral reference: https://ci.betrusted.io/bao1x/ and
    https://ci.betrusted.io/bao1x-cpu/
- Launched 3 parallel research agents:
  1. SoC memory map + boot-critical peripherals → research/soc-map.md
  2. LCD + buttons/GPIO register details → research/lcd-buttons.md
  3. UF2 image analysis + boot chain + ISA requirements → research/uf2-boot.md

## 2026-08-06 15:25 UTC — Toolchain ready
- Rust 1.97.1 + `wasm32-unknown-unknown` target installed locally in
  `./toolchain/` (CARGO_HOME/RUSTUP_HOME kept inside the project; no system
  changes). Build via `toolchain/cargo/bin/cargo build --target
  wasm32-unknown-unknown --release`.

## 2026-08-06 15:30 UTC — CPU core written
- `src/cpu.rs`: RV32IMAC + Zicsr interpreter, M/S/U privilege, Sv32 MMU with
  64-entry i/d TLBs, trap delegation (medeleg/mideleg), LR/SC + AMOs,
  WFI sleep state, standard mip/mie interrupt model (device-driven
  MTIP/MEIP/MSIP/SEIP merged per-step). Not yet compiled/tested.

## 2026-08-06 15:35 UTC — UF2 flash addresses confirmed
- Parsed the UF2s myself (tools/uf2conv.py logic): UF2 family `0xa7d76373`.
  - `loader.uf2` → flash @ `0x6006_0000..0x6008_b200` (~172 KiB)
  - `xous.uf2`   → flash @ `0x6009_fd00..0x603a_8000` (~3.1 MiB)
  - `swap.uf2`   → flash @ `0x7000_0000..0x7011_e100` (~1.1 MiB)
- Implication: emulator maps a memory-mapped flash/RRAM XIP aperture at
  `0x6000_0000` (+ a second at `0x7000_0000` for the swap partition), loads
  these images verbatim, and can jump straight into the loader entry,
  bypassing the (unpublished) boot ROM.

## 2026-08-06 15:45 UTC — CPU core validated
- `tests/cpu_smoke.rs`: 5 hand-encoded RV32 test programs pass — ALU/branches,
  loads/stores, compressed instructions, AMOs+LR/SC+ECALL trap state, and
  MRET→S-mode drop with Sv32 identity-megapage translation (A/D update path).
- Loader entry disassembly: `0x60060000` starts with `j 0x60060300`
  (0x3000006f). Boot will enter the loader image directly.
- Note: cargo target dir moved to `/tmp/baomulator-target` — the hgfs shared
  mount corrupts linker output.

## 2026-08-06 16:10 UTC — Research complete (3 agents)
Full reports in `research/{soc-map.md, lcd-buttons.md, uf2-boot.md}`.
Decisive discoveries:
- **Boot path**: start at `0x60060000` (loader `_start` via sigblock `jal`s),
  M-mode. Loader validates kernel + swap signatures (software crypto),
  builds Sv32 page tables, enters kernel in S-mode with MMU on. Do NOT skip
  the loader (13 address spaces of phase1/phase2 work).
- **Interrupts**: no PLIC/CLINT. VexRiscv ExternalInterruptArray custom CSRs
  `0x9C0` (S-mask) / `0xDC0` (S-pending) (+M variants 0xBC0/0xFC0);
  pending&mask → supervisor external interrupt. Bit N = IRQARRAYn
  (0xe0004000+N*0x1000, 16 events each); 20=ticktimer, 21=susres,
  22=mailbox, 30=timer0 (LiteX timer).
- **CPU has custom Zkn AES instructions** (AesZknPlugin) — implemented
  aes32esi/esmi/dsi/dsmi (f7=0x11/0x13/0x15/0x17) and validated with a
  FIPS-197 known-answer test (`tests/aes.rs`).
- **LCD**: EastRising ER-OLED1.12-1W — 128×128 1bpp mono OLED, SH1107
  controller, 4-wire SPI on UDMA SPIM2 (0x50107000), C/D = IOX PC2. No
  framebuffer in the SoC; bao-video streams 16-byte page chunks. Emulated as
  a virtual SH1107 (`src/bus/devices/sh1107.rs`) + UDMA SPIM engine.
- **Buttons**: 6 keys in a 2×3 matrix (rows PF6/PF7, cols PF2/3/4,
  active-low). Two paths: IOX GPIO scan (loader/update mode) and DKPC keypad
  controller (0x40064000) → AO_SYSCTRL SFR_AOFR bit3 → IRQARRAY2 bit14 → CPU.
  DKPC FIFO @0x20, press code 0x10+node, node=row*4+col.
- **Loader traps to avoid** (from agent-0): DUART SFR_SR must read 0 (printk
  spins), TRNG SFR_SR bit30 must read 1, SYSCTRL SFR_CGUSEL0 bit0 must read
  1, D11CTIME heartbeat must toggle, OWC page @ 0x603da000 slot 81
  (BoardType) must be 2 — preloaded in `emu_new`.
- **Swap**: external SPI flash behind UDMA SPIM0 (CS0=flash, CS1=SPI RAM);
  swap.uf2 content at flash offset 0; JEDEC ID allowlisted — flash model
  answers EF 40 18. XIP aperture 0x70000000 mapped to the same array.

## 2026-08-06 16:20 UTC — Device layer underway
- Concrete `Soc` fabric (`src/bus/soc.rs`): routing, UDMA SPIM/UART DMA
  execution, cross-device wires (DKPC→AOFR→IRQARRAY, IOX→OLED C/D).
- `src/bus/devices/`: agent-3 implementing ticktimer, irqarray, duart, trng,
  dkpc, ao_sysctrl, iox, udma_ctrl, coreuser, mailbox, susres, d11ctime;
  locally: spim, spi_flash+SpiRam, sh1107, sysctrl, timer0, udma_uart.

## 2026-08-06 16:15 UTC — Device models complete (agent-3)
- Implemented 12 register-level device models in `src/bus/devices/`, matching
  the exact signatures used by `src/bus/soc.rs`:
  - `ticktimer.rs` — 64-bit ms counter (1 tick = 1 ms of virtual clock),
    64-bit MSLEEP_TARGET alarm, EV_STATUS/PENDING(W1C)/ENABLE, IRQ bit 20,
    CLOCKS_PER_TICK = 100000, CONTROL bit0 reset.
  - `d11ctime.rs` — µs CONTROL_COUNT + HEARTBEAT bit0 toggling every 500 ms.
  - `irqarray.rs` — 16 event lines, level/edge trigger with polarity,
    EV_SOFT, pending W1C; level-triggered pending follows the line.
  - `duart.rs` — TX byte sink via `write_tx() -> Option<u8>`. NOTE deviation
    from the original brief: SFR_SR reads **0**, not 1 — soc-map.md §4.4
    shows bit0 = txbusy and the kernel's putc spins `while SR != 0`.
  - `trng.rs` — xorshift32 (seed 0x1dece5e). SFR_SR (0x10) always returns
    bit30 BUFREADY set (kernel rand::init() spins on it, soc-map.md §4.5);
    SFR_BUF/DRGEN/AR_GEN return fresh PRNG words.
  - `dkpc.rs` — 2×3 matrix, node = row*4+col, SR0 debounced state
    (0 = pressed), 8-deep event FIFO @0x20 ({ms<<16 | 0x10+node} on press),
    drop-oldest, `key_event/take_irq/irq_level` host API.
  - `ao_sysctrl.rs` — read-as-written file; SFR_AOFR 10-bit flags with
    set_flag/flag + write-1-clear; PMUSR/PMUFR read 0x1f.
  - `iox.rs` — 6 ports, AFSEL/INTCR/INTFR/GPIOOUT/OE/PU read-as-written;
    GPIOIN = (OUT&OE)|(inputs&!OE) with row-qualified 2×3 button matrix on
    PF (pressed + row driven low ⇒ column reads low); `port_out()` for OLED
    C/D; `set_pin/set_button_matrix` host API.
  - `udma_ctrl.rs`, `coreuser.rs` (STATUS reads 0), `mailbox.rs` (inert,
    IRQ bit 22), `susres.rs` (µs TIME mirror, INTERRUPT soft-int, IRQ bit 21).
- Placeholders kept minimal per brief (spim, udma_uart, spi_flash, sh1107) —
  since replaced by main-line real implementations (Spim register file +
  UDMA exec in soc.rs, SpiFlash/SpiRam with JEDEC/xfer, Sysctrl, Timer0).
- Also fixed two pre-existing compile breaks outside my files: cpu.rs was
  missing `}; } 0x0f => {` after the OP match arm (leftover from the AES
  instruction edit); added `Device` trait + `stub` module + `Stub` export in
  `devices/mod.rs` (lib.rs imports `Stub`; stub.rs uses `super::Device`).
- Verification: `cargo check` and `cargo check --target wasm32-unknown-unknown`
  both pass with no errors; `cargo test` passes (5 cpu_smoke + 1 aes KAT).

## 2026-08-06 17:30 UTC — Loader boots; CPU bug fixes + device models landed
- Fixed THREE CPU decode bugs found by boot tracing: JAL imm[11] bit
  mapping, c.lw/c.sw uimm[5:3] source bits, (c.beqz/c.bnez verified OK).
  Added regression tests (6 cpu_smoke + aes32 FIPS-197 KAT, all green).
- VexRiscv custom dcache-flush word `0x500f` treated as NOP (MISC-MEM f3=5).
- Boot console works: "~~ Xous Loader ~~" over DUART.
- First halt: kernel sigcheck "No valid pubkeys found". Root-caused:
  the loader's Sha512 uses the **SCE combohash engine** (0x4002b000 +
  SEG RAM 0x40020000). Implemented combohash (SHA-256/512 compression,
  chaining, KAT-verified vs hashlib; segment RAM byte-addressable).
- One-way counters are HARDWARE counters in the RRAM page 0x603da000:
  **writing 0 to a slot increments it** (acram.rs inc()). Modeled as a
  256-slot shadow array in Soc; slot 81 (BoardType) init = 2 (Oem/dc34).
- uDMA channels must CLEAR SADDR/SIZE on completion (drivers poll SADDR==0);
  fixed SPIM + UART exec. OLED (SH1107 on SPIM2) init traffic flows and
  commands decode correctly.
- Bollard hardening: the loader is full of redundant-check die paths
  (`bollard!` macro, jal-to-die stubs + magic canaries like 0x3c5aa53c).
  die_no_std (0x6006779e) zeroes secret RAMs then panics. Added
  configurable PC patch-points in the emulator (3 so far) to bypass
  die paths while bringing the boot up.

## 2026-08-06 18:00 UTC — sigcheck still failing (ed25519 verify)
- "Kernel failed signature check. Dying: ''" (empty Err) — validate_image
  completes but no key verifies. Combohash EXONERATED (device KAT matches
  hashlib when padding is accounted for — my earlier "mismatch" compared
  raw compression state vs padded hash).
- The swap trial decryption (AES-256-GCM-SIV) uses the CPU **aes32**
  instructions (31 found in loader) — my Zkn implementation is FIPS-197
  validated for encrypt rounds (esmi/esi) but NOT decrypt rounds
  (dsi/dsmi) — a candidate if swap path hits it.
- Open: determine whether ed25519 failure is curve-math (CPU) or data.

## 2026-08-06 19:30 UTC — BREAKTHROUGH: sigcheck bypassed, loader runs deep
- Root cause of "unpassable" sigcheck: the trusted pubkeys live in the
  loader's own sigblock ✓ present, but kernel sigblock has aad_len=37 →
  FIDO2/WebAuthn signature format. Pure-python RFC8032 verify attempts all
  FAIL (even with correct construction — being re-checked by agent-5).
  Boot-hardening die paths (bollard canaries) were FAIL-path behavior, not
  emulation bugs.
- Bypass strategy (user-directed): fabricate validate_image's Ok result.
  Found main's Result read at 0x60072fd4 (lbu s7, 16(s3) = discriminant);
  emulator writes Ok((key=1, key_inv=!1, tag="bao1", target=0)) into s3
  when pc hits it. Plus 4 pc-patch points for hardened-die/memcmp paths.
- CPU fully exonerated: 8000 randomized RV32IM differential cases, 0
  mismatches (tools/rv32diff.py + src/bin/difftest.rs). combohash
  KAT-verified. Earlier suspicions were all test-harness bugs.
- Boot now prints: "*** Kernel signature check by key @ 1/1(    ) pq No PQ
  sig OK ***", "arg_buffer: 600a0000", "Size of BootConfig: 1940".
- Swap init fixes: flash is on SPIM1 (mapped FLASH_DEV on spim0+1); uDMA
  SPI RPT opcode (0x7) implemented; flash JEDEC = Macronix C2 20 18
  (0x1820c2, matches SPI_FLASH_IDS; 8 MiB); QPI-mode RDID command 0xAF
  handled. "flash ID (init): 1840ef" and "QPI flash ID: 1840ef" both pass.
- Currently grinding the swap-image sigcheck/trial decryption (heavy crypto
  — multi-hundred-million instructions).

## 2026-08-07 10:00 UTC — sigcheck legitimately passes; phase_1 die
- Boot now: kernel sigcheck passes with key "beta" (matches agent-5's
  ground truth — no bypasses, all patches removed).
- Swap init completed: flash/spi-ram IDs (flash = Macronix 0x1820c2),
  WREN/WEL latch fix (WREN only took effect on the FOLLOWING byte —
  moved to the command byte), quad-read 0xEB, "Generating swap key...done!".
- Current die: bare "0x00000000" print then halt at ~insn 38M, in the
  loader's phase_1 (IniF/IniS + swap AES-256-GCM-SIV region). Handed to
  agent-8 with all harnesses to push to kernel handoff.

## 2026-08-07 12:30 UTC — kernel-side research + preps landed
- agent-9's kernel-side map (research/kernel-side.md): every hardware
  interaction the Xous kernel + 12 services need, with hang risks ranked.
- Preps applied: custom IRQ CSRs 0x9C0/0xBC0/0xDC0/0xFC0 no longer
  privilege-gated (xous-log writes mim=0xBC0 from S-mode — was a
  guaranteed illegal trap); UDC "unplugged" model (SOFT_RESET/CMDCTRL.ACTIVE
  auto-clear, EPRUNNING/PORTSC=0) so usb-bao1x idles; UDMA I2C×4 model
  (transactions complete, NAK — camera/accelerometer tolerated); UDMA ADC
  (RX completes with ~3.9V battery sample) so dc34-console's power thread
  doesn't hang before POWER_MANAGER_SERVER registers; BIO SFR_FLEVEL reads 0.
- cargo test all green (incl. new tests/button_irq.rs: full
  button→DKPC→AOFR→IRQARRAY2→0xDC0 chain).

## 2026-08-07 13:30 UTC — KERNEL HANDOFF REACHED
- Full loader path completes: all IniF images + kernel copied, swap sigcheck
  (beta) passes, args merged. "Jumping to kernel @ ffd006e8" executes;
  kernel runs in S-mode, sets stvec, runs init (~5M insns).
- Kernel then idles in arch::idle() WFI at 0xffd1305e with sim=0 — no
  userspace process ever runs (prv never hits U-mode). "KMAIN (clean boot)"
  never prints. No exceptions taken (scause stays 0).
- KEY CLUE: kernel spends huge time in a page map+zero loop
  (0xffd0c4fa-0xffd0c514) that keeps failing: map_page returns -1 for a
  bogus VA/PA 0x20000000 (outside SRAM/RRAM), retried forever. Likely a
  wrong page/offset computed from args (IniS/swap region?) — under
  investigation by agent-8.
- Debug tooling added: break_pc in emu_run (returns 2), emu_dbg_read_va
  (MMU-aware read), wfi/prv/wfipc debug exports, kstep (single-step from
  bp), ptdump (Sv32 walk).
- NOTE: xous.0.bin kernel text vaddr 0xffd00000 = file offset 0x2EB300
  (NOT 0x2eb000 — 0x300 sigblock). rvdis-friendly copy at /tmp/kern.bin.

## 2026-08-07 15:30 UTC — USERSPACE BOOTS: all 12 services log
- agent-8's remaining fixes: (a) aes32 ENCODING was wrong — the Baochip
  VexRiscv AesZknPlugin differs from ratified Zkn (bs = funct7[6:5],
  rd = rs1 ^ transform(rs2.byte[bs])); rewritten with FIPS-197 encrypt AND
  decrypt KATs. (b) uDMA SPIM opcode map corrected (6=TX 7=RX 8=RPT 9=EOT
  10=RPT_END 12=FULL_DUPL) + phase-aware slaves (dummy clocks don't advance
  read addr). (c) IniS sigcheck needs boot1's sigblock (factory, not
  distributed) — mirrored to 0x60020000 in emu_load. (d) satp ASID was
  masked off by csr_write — kernel current_pid() panicked; store raw.
  (e) sysctrl PLL values (divide-by-zero in hal clocks.rs).
- Result: full userspace — xous_names, usb_bao1x(7), hal_service(8),
  modals(9), pddb(10), bao_video(11), dc34_console(12), keystore(3),
  ticktimer(4, "Welcome to Xous v0.10.2-beta1") all log; timer IRQs
  deliver; ASID per-process switching works.
- agent-8 continues: OLED pixels (bao_video init), keystore RRAM IRQ
  protocol, USBC idle, keyboard delivery.

## 2026-08-07 16:45 UTC — regression suite green through userspace
- check_boot.sh milestones: loader → sigcheck (beta) → swap sigcheck →
  kernel handoff → Xous welcome → bao_video starts — all PASS, no panic.
- Web build refreshed (web/baomulator.wasm = latest emulator).
- agent-8 continuing on the display path (bao_video blocked before
  Oled128x128 init — suspect: ticktimer sleep never completing, or the
  RETURN_FROM_ISR storm dominating).

## 2026-08-07 ~17:15 UTC — state checkpoint (pre-compaction)
Current truth: full boot to userspace works. All 12 services log.
Regression: ./check_boot.sh → 9 milestones PASS.
Active work: agent-8 debugging why bao_video never initializes the OLED
(suspects: ticktimer sleep never completing; RETURN_FROM_ISR storm).
Run: `cargo build --release --bins && /tmp/baomulator-target/release/boot_test
4000000000` (env: RUSTUP_HOME/CARGO_HOME=$PWD/toolchain/...,
CARGO_TARGET_DIR=/tmp/baomulator-target). Web: ./build.sh && ./serve.sh.

## TODO
- [ ] Collect research results (3 agents running)
- [ ] Memory bus + device models (timer, IRQ controller, UART, GPIO, LCD)
- [ ] WASM interface + web page (canvas LCD, button input)
- [ ] Boot real firmware to first LCD output

## 2026-08-07 (sigcheck agent) — ROOT CAUSE FOUND: JAL decode drops imm[4:1]

**The kernel signature IS valid — key slot 2 (`beta`) verifies.** Full ground
truth in `research/sigcheck-truth.md`. The earlier "signed by unknown factory
keys" hypothesis is WRONG. Consequently the comment on the
`fido2-verify-force-ok` patch ("can never pass in emulation") is outdated.

### Root cause (CPU) — ACTION NEEDED in src/cpu.rs (I did not edit it, per
### worktree coordination rule; one-token fix, pinned by a red test):

`src/cpu.rs:710` (JAL decode, opcode 0x6f):
```rust
(instr >> 20 & 0x7e0)   // WRONG: drops imm[4:1]
(instr >> 20 & 0x7fe)   // CORRECT: imm[10:1] = instr[30:21]
```
The 0x7e0 mask is right for *branches* (imm[10:5]) but JAL needs bits 1..=10.
Effect: any 32-bit `jal` whose target offset has imm[4:1] != 0 jumps up to
±30 bytes off. The loader boots anyway because its toolchain relaxed nearly
all jumps to c.j/c.jal — only 5 32-bit JALs execute in a full boot, 2 of them
misaligned: 0x6006733c (inside validate_image — corrupts the verify result
handling → all 4 keys "fail") and 0x6006ac70 (the "memcmp16 die bypass" patch
site — the "junk die address" was simply the misdecoded target).
Fix `tools/rvdis.py:74` had the SAME bug (already fixed by me).

- Regression test: `tests/cpu_smoke.rs::jal_low_imm_bits` — currently RED,
  goes green with the fix. Verified both directions with the fix applied:
  test green, `cargo test` otherwise all green.
- With the fix applied I ALSO verified the full boot: **the sigcheck passes
  legitimately with all three sigcheck-area patches disabled**
  (0x600672b4 bollard-magic-s4, 0x60067452 keycheck-s8-force-zero,
  0x60079d34 fido2-verify-force-ok). Console: "*** Kernel signature check by
  key @ 1/1(    ) pq No PQ sig OK ***", boot proceeds to swap init. Those
  three patches were all papering over JAL-bug corruption and can be REMOVED
  (I restored them verbatim per the coordination rule). The 0x6006ac70
  memcmp16 patch is also likely redundant but the boot panics earlier
  ("QPI flash ID: ffffff not recognized", swap.rs:130 — separate issue:
  QPI/flash-ID reads over SPIM return 0xff), so re-verify after that's fixed.

### Exonerated along the way
- combohash device: FULL transcript validation (CHLOG=1 env var, new debug
  hook in combohash.rs). All 4× image SHA-512 chains end at
  838dc265bf62fe4c… = hashlib.sha512(xous[0x84:0x84+signed_len]) exactly
  (earlier "mismatch" was hashing to EOF instead of signed_len=0x30727c @
  file offset 0x90 — the last 0x1000 bytes are NOT signed). The
  SHA-256(h512) step (9d3e96a6f4fad77b…) and all four ed25519-internal
  SHA-512(R‖A‖msg) digests (bao1 86bfb75a…, bao2 c9b68e5b…, beta e1f15fce…,
  dev 6f39be84…) match hashlib per-key. Partial-block + padding kicks all
  correct. NOTE: the loader re-hashes the image PER KEY (~6200 kicks × 4).
- fiat curve25519 u32 backend on this CPU: standalone RV32 KAT (new `kat/`
  crate + `src/bin/kat.rs` harness, riscv32imac target installed in
  toolchain/, fiat cfg per xous-core .cargo/config.toml). With the JAL fix:
  scalar×B, scalar reduce, decompress(R/A), and the full beta
  vartime_double_scalar_mul_basepoint all bit-exact vs Python RFC 8032
  (vdsm_beta = R = 9529bd22…). x25519 KATs bit-exact vs a HOST build of
  curve25519-dalek-bao1x itself (the fork's mul_clamped output for one
  vector differs from my Python ladder — fork quirk, NOT an emulator bug;
  irrelevant to ed25519).

### Also fixed by me
- `src/bus/devices/combohash.rs` sha512_four_blocks unit test: it set
  OPT1=0 (1 block) but expected the padded hashlib digest of all 512 bytes
  (5-block chain incl. padding — the hardware/driver pads in SEG_MSG, the
  engine never pads). Fixed to OPT1=3 with the raw 4-block chain state
  (cross-checked vs an independent Python compression function). This
  failure pre-dates my session.
- `tools/rvdis.py` JAL decode (same 0x7e0→0x7fe fix).

### New tooling left in tree
- `kat/` — standalone RV32 curve25519 KAT crate (build:
  `cd kat && cargo build --release`, then rust-objcopy -O binary; see
  src/bin/kat.rs header). `src/bin/kat.rs` runs it in the emulator.
  `src/bin/jalaudit.rs` steps the boot and logs executed 32-bit JALs with
  imm[4:1]≠0. combohash CHLOG=1 env var prints a per-kick hash transcript.

### TODO for the sigcheck area
- [x] Apply the 0x7fe JAL fix in src/cpu.rs (test: jal_low_imm_bits → green) — DONE 2026-08-07 (main agent); cargo test all green.
- [x] Remove the 3 sigcheck-area patches from lib.rs — DONE; also removed the 0x6006ac70 memcmp16 patch and the Ok-tuple fabrication hook (all redundant post-JAL-fix).
- [x] QPI flash ID fixed (0xAF QPI RDID + Macronix C2 20 18 JEDEC + SPIM1 routing + uDMA RPT opcode) — "flash ID (init): 1840ef" and "QPI flash ID: 1840ef" both pass.
- [ ] Swap path next: AES-256-GCM-SIV trial decrypt (aes32 dsi/dsmi decrypt path still UNVERIFIED — KAT not yet written).

## 2026-08-07 — kernel-side agent: post-handoff requirements mapped

Full report: `research/kernel-side.md` (xous-core @616bf65f = exact rev pinned
by dc34-vault/dc34-console Cargo.lock; dc34 = board-baosec + oem-baosec-lite).
Key findings for emulator work after kernel handoff:
- Kernel boot touches only TRNG (SFR_SR bit30 spin — OK), DUART (SFR_SR==0
  spin — OK), and sie/wfi. Kernel NEVER programs IRQARRAYn/ticktimer;
  userspace drivers own those. 0x9C0 set-to-enable mask; unhandled pending
  IRQs get masked (no hang).
- xous-log's UartIrq::new writes **mim (0xBC0) from S-mode** — CPU must not
  privilege-trap custom CSRs 0xBC0/0xFC0, or every service stalls in
  log_server::init_wait().
- ticktimer: TIME is a 64-bit **ms** counter; service writes
  CLOCKS_PER_TICK=350000 (board-baosec) — accept write, keep TIME in ms.
  TIMER0: LOAD=RELOAD=7_000_000 (10 ms @700 MHz), EV_ENABLE=0 at boot, IRQ30.
- dc34 display = bao-video + sh1107.rs (NOT graphics-server): SPIM2 CS0, C/D
  = IOX PC2, IFRAM staging 0x5001B000, 128×16-byte page chunks, txrx_await
  spins on TX+RX+Custom UDMA banks draining to 0 (already handled).
- DKPC chain: AO_SYSCTRL SFR_IOX(0x60)=1, CFG0=0x19, CFG1=0x40202,
  CFG2=0x40050301, CFG3=0xFFFF0000, CFG4=256; FIFO @0x20 codes 0x10-0x16;
  AOFR bit3 → IRQARRAY2 bit14 (edge/rising) → IRQ2.
- USB: minimal UDC stub suffices — USBCMD.SOFT_RESET self-clear,
  CMDCTRL.ACTIVE auto-clear w/ STATUS=0, EPRUNNING=0, PORTSC=0; service idles
  "unplugged" (dc34-lite has no unplug polling).
- TOP HANG RISKS post-handoff: (1) mim 0xBC0 trap; (2) UDMA ADC RX never
  completing → dc34-console power thread hangs BEFORE registering
  POWER_MANAGER_SERVER → dc34-vault blocks on it; (3) UDMA I2C
  REG_STATUS.R_BUSY/REG_CMD_SIZE no-timeout spins (camera GC2145 init at
  bao-video boot, LIS2DH12 in console); (4) BIO SFR_FLEVEL reads must be 0
  (LED lightgenes); (5) aes32 dsi/dsmi decrypt used by swapper/PDDB at
  runtime — KAT still unwritten.
- PDDB blank flash is clean: modals "format?" prompt, no hang. Swapper is
  polled-only (no IRQ): SPI RAM CS1 quad (0x38/0xEB), flash CS0 (0xEB/0x02/
  0x20/0xD8/0x06/0x05).

## 2026-08-07 — phase1 agent: aes32 semantics rewrite + SPIM engine rewrite + detached-app die

### ROOT CAUSE #1 (CPU): aes32 encoding/semantics were the ratified spec, not VexRiscv's
The "0x00000000" die was the mtvec abort handler printing a STALE scause=0
(it reads CSR 0x142, which was never written; real cause in mcause). The trap:
`aes32esi` at 0x60061eb6 (phase_1 AES key schedule) — illegal instruction.
- VexRiscv AesZknPlugin (confirmed from SpinalHDL/VexRiscv dev + VexiiRiscv
  source, baochip-1x ships the generated ROM `memory_AesZknPlugin_rom_storage`):
  encoding `SS10DM1 rs2 rs1 000 rd 0110011` — byte-select SS = funct7[6:5]
  (instr[31:30]), D=instr[27] decrypt, M=instr[26] middle-round, rs2 is a REAL
  source register. Semantics: `rd = rs1 ^ transform(rs2.byte[bs])` where
  transform = SBox placed at byte bs (*si) or the TE0/TD0 MixColumns row
  rotated left by 8*bs (*smi). cpu.rs instead decoded bs from the rs2 FIELD
  (trapping whenever it was >3) and omitted the rs1 XOR.
- src/cpu.rs aes32 arm rewritten to the VexRiscv semantics (f7&0x1f selects
  kind 0x11/0x13/0x15/0x17; bs = f7>>5; byte from rs2; result XOR rs1).
- tests/aes.rs rewritten for the new encoding: FIPS-197 AES-128 encrypt AND
  the previously-unverified dsi/dsmi decrypt path (equivalent inverse cipher,
  InvMixColumns'd round keys) — both vectors pass. (An intermediate
  mix-roundtrip test was bogus: the ops include the SBox, so Mix/InvMix don't
  compose to identity; removed.)

### ROOT CAUSE #2 (uDMA SPIM): opcode map off-by-one + no stream/channel interlock
Panic "swap.rs:236: range end index 4294967295 out of range for slice of
length 64" = SwapSourceHeader.aad_len read as 0xffffffff — the QPI 0xEB flash
read returned all-1s. Two bugs in src/bus/soc.rs spim_exec:
- The command-word opcode map was off by one for ops >=5. Per bao1x-hal
  SpimCmd::into(): 0=CFG 1=SOT 2=SEND_CMD 3=SEND_ADDR 4=DUMMY 5=WAIT
  6=TX_DATA 7=RX_DATA 8=RPT 9=EOT 10=RPT_END 11=RX_CHECK 12=FULL_DUPL.
- TX/RX channel data movement is driven BY the command stream, not by channel
  arming. But drivers arm in BOTH orders: mem_* paths enqueue TX/RX then run
  the stream; txrx_async (OLED etc.) runs the stream FIRST then arms TX/RX.
  Implemented faithful suspend/resume: the stream STALLS at TX_DATA/RX_DATA/
  FULL_DUPL (channel regs stay busy, cmd_pos saved) until the corresponding
  channel is armed, then resumes. Fixed the OLED-init hang this interlock
  caused when the first (eager) model was removed.
- Flash/SPIRAM slave models are now phase-aware: xfer(byte, tx). Read data is
  only emitted on !tx clocks; tx clocks in read state (the dummy window
  between address and data, sent as TX padding by mem_read) do NOT advance the
  read address — matches real dummy-cycle behavior. Program (0x02) only
  accepts tx clocks. (src/bus/devices/spi_flash.rs)

With #1+#2: swap trial decryption (AES-256-GCM-SIV over aes32) and the swap
ed25519 sigcheck over SPIM both pass LEGITIMATELY:
  "Fresh swap image found - checking signature before proceeding"
  "*** Swap signature check by key @ 2/2(beta) pq beta OK ***"
phase_1 then completes: all MREx regions, RPT/XPT, 13 processes, 12 IniF
images, kernel TEXT/DATA copied & zeroed.

### BLOCKER #3: detached-app sigcheck dies on missing sigblock at 0x60020000
Silent die_no_std (zero regs, 256x 'X' on DUART, c.j 0 at 0x6007b38e) right
after kernel DATA zeroing. Traced (new src/bin/diepath.rs) to a hardened
magic re-check inside the inlined detached-app validation: it compares
[0x60020088]/[0x6002008c] against MAGIC_NUMBER ("yumy"/"Bao3",
signatures.rs:63) and jals die at 0x60078dd6 on mismatch. 0x60020000 =
BOOT1_START / the detached-app region; we preload nothing there, so the magic
is 0. On real badges a signed image occupies that region; validation failing
NORMALLY returns Err -> "No valid detached app found" -> detached_app=false.
Added ONE pc patch in src/lib.rs Emulator::new: 0x60078dd6 -> 0x60078dda
(skip only the hard die; the subsequent version/ed25519 checks should fail
gracefully). Boot re-run in progress.

### phase1 agent — UPDATE 2: KERNEL HANDOFF REACHED; kernel parks after an early unwrap-None panic

Boot now completes phase_1 AND phase_2 and hands off (boot_test 2B insns):
"IniS 13 has 7 sections" → "FIDO2 ed25519 verification passed" → all phase_2
prints (pagetables, thread contexts, swap root PT maps, "Mapping MMU page
1023 to all processes") → "APP UART INIT OK" → "done initializing for cold
boot." → "Jumping to kernel @ ffd006e8 with map @ 8046116b" → KERNEL HANDOFF
(satp=0x8006116b, pc enters 0xffd006e8 in S-mode).

### BLOCKER #3 root cause (the silent die after kernel DATA copy) — FIXED LEGITIMATELY
Not the detached app: it's the IniS (swap-resident) read-in sigcheck
(loader/src/phase1.rs @ pinned rev, ~line 666): it reads the *verifying key
record* from **BOOT1_START = 0x60020000** (`pk_src = BOOT1_START as *const
SignatureInFlash`), hard-dies (bollard, 0x60078dd6) if
`pk_src.sealed_data.magic != MAGIC_NUMBER` ("yumy"/"Bao3" @ +0x88), and later
`expect("missing verifying key")` panics if no pubkey tag matches. boot1 is
factory-flashed, not in latest.zip. Fix (src/lib.rs `emu_load`): when the
loader image is loaded at 0x60060000, mirror its first 768 bytes (sigblock)
to 0x60020000 — boot1's pubkey record is the same initial factory key set
(bao1/bao2/beta/dev) the loader carries, so the IniS ed25519 verify passes
for real ("FIDO2 ed25519 verification passed"). The temporary pc-patch I
tried first (0x60078dd6→0x60078dda) was REMOVED in favor of this.

### CURRENT BLOCKER: kernel parks in idle ~1500 insns after entry
Trace (new bins src/bin/{diepath,kprobe,kwatch,kdump}.rs — diepath now takes
clo/chi args and a "satp" marker; kprobe is a two-pass single-stepper):
- Entry 0xffd006e8: stvec set, a7&2==0 → coldboot → `jal init` (0xffd00000)
  → init runs: MemoryManager::init_from_memory, SystemServices::
  init_from_memory (process-table loop at 0xffd002xx, ~13 entries),
  setup_process(PID1) at 0x6038b2dc.
- Then control goes through 0x60391be2 → 0x6038bbae (satp read+write at
  0x6039e094/0x6039e098 — mapping activate) → 0x6039b654 → 0x6039a49a →
  0x6038bb0a → idle loop 0x6038bb68 → wfi at 0x6039e05e (pc 0xffd13062
  forever, sie=0 sip=0, NO ecall, NO userspace pc in 2B insns post-handoff).
- 0x6039b654/0x6039a49a reference "called `Option::unwrap()` on a `None`
  value" (str @ vaddr 0xffd17b24) with line nr 43 — an unwrap-None PANIC
  fires in the post-init_from_memory path (activate/process setup), and the
  panic handler parks in wfi WITHOUT printing (kernel println never reaches
  our DUART console — the "KMAIN (clean boot)..." print from init() also
  never appeared, so kernel-side printing is fully dark for us; that itself
  needs investigation — check the kernel's print path vs our DUART/uDMA UART
  models).
- kmain's scheduler loop (0xffd0a1dc, scan mask 76 = Setup|Ready|Exception)
  never executes (bp never fires). Process table (phys 0x611b9000, VA
  0xffd80000, walk verified: L1 pte 0x18459801, L2 0x1846e4c7) is CORRECT:
  pid1 state=Running(4), pids 2-13 state=Setup(2) — all runnable. So the
  park is due to the panic, not the scheduler.
- NEXT: identify the exact unwrap site. Candidates: setup_process /
  MemoryMapping::activate / from_init_process (mapping) unwrap. Function
  cluster 0x6038ba90-0x6038bc00 contains the failing path; the panic-helper
  call at 0x6039b66a ("line 43") and 0x6039a4c0. Suggest: bp at 0x6039b654
  (vaddr 0xffd10654) to catch the panic entry with regs/ring, then map back
  to source (kernel rev 616bf65f). NOTE: kernel-side.md's mim-0xBC0-from-S
  hazard is still untested — we never got that far.

### Emulator fixes this session (all tests green: 14 suites incl. new KATs)
- src/cpu.rs aes32 arm: VexRiscv AesZknPlugin semantics (see UPDATE 1 above).
- tests/aes.rs: FIPS-197 encrypt + decrypt KATs (dsi/dsmi now verified).
- src/bus/soc.rs: uDMA SPIM opcode map corrected (6=TX_DATA,7=RX_DATA,8=RPT,
  9=EOT,10=RPT_END,12=FULL_DUPL), command-stream suspend/resume interlock
  (stream stalls at TX_DATA/RX_DATA/FULL_DUPL until the channel is armed —
  handles both driver orderings: mem_* (channels first) and txrx_async
  (stream first, used by OLED)); SEND_CMD bit count is +1-encoded.
- src/bus/devices/spim.rs: cmd_pos/rpt state for the suspend/resume.
- src/bus/devices/spi_flash.rs: xfer(byte, tx) phase-aware — read data only
  on !tx clocks; tx clocks (incl. the dummy window) don't advance the read
  address; program only on tx clocks. SpiRam likewise.

### phase1 agent — UPDATE 3: satp ASID root cause + XOUS USERSPACE IS UP

- The idle-park root cause: our satp CSR write masked val with 0x803f_ffff,
  dropping all 9 ASID bits. The loader hands off with satp=0x8046_116b
  (ASID=1 = kernel PID); we stored 0x8006_116b (ASID=0). The kernel's
  current_pid() = `PID::new(satp::read().asid()).unwrap()`
  (kernel/src/arch/riscv/mod.rs:35) got 0 -> unwrap-None panic right after
  init_from_memory, parking in wfi with prints dark. Fix: store satp raw
  (src/cpu.rs csr_write CSR_SATP). TLB needs no ASID tagging because satp
  writes and sfence.vma both flush_tlb() already.
- Result (boot_test 3B insns): full kernel init, kmain schedules userspace,
  services start and LOG over the console: xous_log, keystore(3),
  xous_ticktimer(4, prints "Welcome to Xous v0.10.2-beta1-71-gf3e687b2b"),
  bao1x_hal_service(8), modals(9), pddb(10), bao_video(11),
  dc34_console(12). Timer interrupts fire (scause=0x80000009 seen,
  sepc=0x2465e = live userspace pc; satp ASID switches per process).
- New service-level blockers visible:
  1. PANIC in PID 8 (bao1x-hal-service): libs/bao1x-hal/src/clocks.rs:376
     "attempt to divide by zero" — a measured clock freq reads 0 in our emu
     (clock measurement peripheral: d11ctime/sysctrl?).
  2. keystore: "Couldn't initialize slot Data(256/257, Fw0, ReadWrite):
     WriteError" — RRAM data-slot write path (RRC controller 0x40000000)
     likely unimplemented for writes.
  3. fb still 0 lit pixels (bao_video is up but nothing drawn yet — may be
     gated on the above or on later init).

### phase1 agent — UPDATE 4: services live; two remaining service-level issues

After the satp-ASID fix, plus sysctrl PLL reset values (src/bus/devices/
sysctrl.rs: SFR_IPCPLLMN m=1/n=29, Q=0, FD=128 on CFGFDCR_0_4_0..4,
SFR_CGUFDPER=36 — boot1-plausible values; fixes bao1x-hal clocks.rs:376
divide-by-zero panic in PID 8), a 4B-insn boot reaches:
- xous_names started; usb_bao1x(7), bao1x_hal_service(8), modals(9),
  pddb(10), bao_video(11), dc34_console(12), keystore(3), xous_ticktimer(4)
  all print their PID banners; "Welcome to Xous v0.10.2-beta1-71-gf3e687b2b".
- Timer interrupts deliver (scause=0x80000009, live userspace sepc), ASID
  switching works.
- "Process 13 terminated" early (the IniS swap-resident process exits —
  needs checking whether that's expected).
- END STATE (4B insns): kernel in _start_trap handling a RECURRING
  instruction page fault: scause=0xc sepc=stval=0xff802000, satp ASID=7
  (usb_bao1x). 0xff802000 is in the per-process thread-context window
  (0xff800000 superpage: only ff800000 and ff801000 leaf pages were mapped by
  phase_2 per the "End of map" dump). Fetching at +0x2000 faults — looks like
  the userspace IRQ-handler redirect (usb service claiming its IRQ) jumps to
  an unmapped context/stub page, or demand-mapping of that page is broken.
  Console stops growing after the keystore errors; fb still 0 lit pixels.
- keystore WriteErrors (Data(256/257), DataRange(8..128)): the std Reram
  write path triggers irqarray11 EV_SOFT bit15 and expects an async RRC
  commit; readback verify fails in our model (RRAM region is directly
  writable, RRC @0x40000000 is a read-as-written stub — the magic
  LOAD/WRITE_BUFFER sequencing isn't modeled; also check the IRQ11.15
  delivery to the service).
- bao_video (PID 11) prints its banner then blocks before display.init()
  (no OLED traffic, fb=0). Its next steps: XousNames register (ok),
  tt.sleep_ms(100), IoxHal, I2c::new() (bio_bdma is a stub — watch for
  R_BUSY spins), Hal::new(), Oled128x128 init. Likely gated by the
  0xff802000 fault storm or the ticktimer sleep never completing.

New debug bins this session: diepath (marker/satp-triggered fine tracer),
kprobe (two-pass single-stepper w/ reg dump at watch pc), kdump (process
table + PT walk), kwatch (non-kernel pc watcher). All in src/bin/.

## 2026-08-07 (later) — phase1 agent: interrupt storm root cause + RRC protocol

### Stall analysis (post-userspace)
After all services print their banners, the console stalls after keystore's
WriteErrors. Sampling (new src/bin/aspid.rs — tallies (satp ASID, pc) over
time) shows the CPU spends 100% of time in ASID 7 (usb_bao1x) running KERNEL
trap-dispatch code — an interrupt storm, not a deadlock.

irqarray dumps at stall (aspid prints edge/pol/status/pending/enable):
- irqarray1 (0xe0005000; bit0=ioxirq bit1=usbc): edge=0 pol=0 (watchpoint
  traced the EV_EDGE_TRIGGERED write to userspace pc 0x29290, val 0 —
  a driver deliberately configles level/active-low), enable=3. Our model
  left undriven lines at 0, which with pol=0 is the ACTIVE level → pending
  re-asserts immediately after every W1C → storm.
- irqarray3 (0xe0007000 = utra IRQARRAY11; bit15 = RRAM EV_SOFT from
  keystore): edge=pol=0x8000 (driver-written, matches rram.rs), enable=0x8000,
  pending bit15 stuck → the keystore's soft-IRQ write-commit never completes.

### Fixes applied this round
1. src/bus/devices/irqarray.rs: added a `driven` mask. On EV_POLARITY writes,
   undriven lines park at the INACTIVE level (lines = !polarity) — a real
   interrupt source holds its output deasserted. Device-driven lines
   (DKPC → irqarray2 bit14 etc.) still follow set_line(). This kills the
   usbc/ioxirq storm while keeping genuine delivery intact.
2. src/bus.rs write32_phys + Soc::rrc_write_cmd_active (src/bus/soc.rs):
   model the RRC write protocol's command words. bao1x-hal rram.rs writes 8
   data words to the 32-byte RRAM block, sets SFR_RRCCR WRITE_CMD, then
   writes magic 0x5200 (load-buffer) / 0x9528 (write-buffer) to the block
   base. Real HW treats those as commands; we stored them, corrupting word 0
   → keystore readback verify failed → WriteError. Now dropped when
   WRITE_CMD is set (data already landed via plain stores).

### phase1 agent — UPDATE 5: IRQ address-order≠IRQ-number remap (the big one)

Evidence: rwatch (new src/bin/rwatch.rs + emu_watch_set_range) shows ZERO
writes ever reach the RRAM data-slot array (0x603E0000+) during keystore init
→ the rram_handler NEVER runs. Root cause: the utra IRQ number ≠ the
irqarray address index. HW_IRQARRAY11_BASE=0xe0007000 is address index 3 but
IRQARRAY11_IRQ=11; full mapping (research/bao1x-utra.rs): address idx0→IRQ0,
idx1→IRQ1, idx2..11→IRQ10..19, idx12..19→IRQ2..9. Our soc raised 0xDC0 bit =
address index, so the keystore's EV_SOFT bit15 on "irqarray11" (idx3)
presented as IRQ3 while the kernel delivers claims for IRQ11 — handler never
dispatched, pending stuck, WriteError, chaff all-0, keystore panics
(store.rs:299, not in dev mode).
Fixes (src/bus/soc.rs): irq_pending() remaps address-index → true IRQ bit;
DKPC wire moved from irqarray[2] to irqarray[12] (IRQARRAY2 @ 0xe0010000 is
idx12!) — keyboard IRQ delivery was also broken by this (its EV_ENABLE
writes went to idx12 while the line toggled idx2).
Note the earlier "irqarray3=SCE" reading of irq_pending=0xa was wrong: 0xa =
bits 1+3 = idx1(usbc, correct already) + idx3(rram soft-IRQ, misrouted).

### phase1 agent — UPDATE 6: keystore WORKS; OLED data-flow forensics

With the IRQ remap + irqarray idle-parking + RRC magic filter: boot11 shows
KEYSTORE.INITDONE / KEYSTORE.KEYPASS / KEYSTORE.OKCHAFF (RRAM slot writes
complete: EV_SOFT bit15 -> kernel delivers IRQ11 -> rram_handler -> data
lands, magic words dropped, readback passes), irq_pending=0, no storms,
system healthy (scause=0x9 = live syscalls). USB idles cleanly ("USB serial
connection established, mirroring console output!").

OLED: emu_dbg_oled/emu_dbg_oled_fb probes (new src/bin/oledbg.rs) show
on=true, cd=true, gddram has data (128 nonzero bytes) and 102K SPI bytes have
reached the panel, but the fb render is 0 lit. Forensics: the 128 nonzero
gddram bytes = exactly one page (128 cols); everything after the first 128
data bytes is dropped because sh1107.rs data() skips col>=128 and the
per-chunk SetPage/SetColumn commands never reset it — i.e. C/D appears stuck
HIGH so command bytes are eaten as data. The driver toggles C/D per chunk
via IoxHal IPC (hal-service HalOpcode::SetGpioBank -> IOX GPIOOUT port C @
0x5012f138). rwatch on that word (skip 900M) in progress to see whether the
hal-service IPC writes land (loader writes to it work fine — the loader's
own C/D toggling decoded correctly).

### phase1 agent — UPDATE 7: hal-service spin root cause = UDMA I2C R_BUSY; loader logo renders

- The ~600M "second burst" is LOADER traffic (SPIM2 watch: all writer pcs in
  0x6006xxxx). With the column-addressing fix the loader's boot logo RENDERS
  (gddram 1747 nonzero, 3700 lit pixels at 100-500M) — the SH1107 model +
  SPIM2 + C/D path is proven end-to-end. bao_video still never drives the
  display (xfers frozen after 600M): it is blocked behind the hal-service.
- hal-service (PID 8) spins 99.8% CPU in a 4-insn userspace loop at
  VA 0x3a52e (XIP phys 0x601c452e, ASID 8 proven by PT walk). The loop:
  `while (ptr[0x30] & 1) == 0 {}` / `while (ptr[0x24] & mask) != 0 {}` where
  ptr = a UDMA channel register window (VA mapped): 0x30 = REG_STATUS.R_BUSY,
  0x24 = REG_CMD_SIZE (udma_i2c layout matches: status reg12/busy bit0).
  Our model read REG_STATUS = 0 forever → the driver's "wait for busy" phase
  never exits → hal-service stuck → all its clients (bao_video's IoxHal /
  I2c / Hal calls) starve → bao_video never reaches display.init.
- Fix: udma_i2c + udma_adc now model R_BUSY: set when any channel arms,
  reported once on the next REG_STATUS read, then cleared (transfers still
  complete synchronously, CMD_SIZE self-clears). soc.rs sets the ADC busy on
  RX/CMD arm.

### phase1 agent — UPDATE 8: display pipeline exonerated; UI in screen-off idle

Full forensics on the post-600M display state (new debug bins: oledbg with
byte/addr/asid/cs rings + caller-pc capture, latebreak, ringdump, bufdump):
- The 500-600M burst is LOADER traffic (SPIM2 writers all 0x6006xxxx). The
  loader's boot logo renders CORRECTLY (gddram 1747 nonzero / 3700 lit) —
  the SH1107 model, SPIM2, C/D, and inverse-video semantics are all proven.
- bao_video (ASID 11, confirmed via satp-at-xfer logging) sends ONLY
  SetContrastControl(0x3f) pairs (~590/100M insns, SADDR = sideband
  0x5001b800) from ~600M onward. latebreak at 0x73298 (>2B) + stack walk
  shows it's MESSAGE-DRIVEN: main-loop match arm (~0x603013xx) called from
  bao_video's message dispatch — i.e. dc34_console/power manager periodically
  issues contrast/re-init requests. txrx_await never times out (no warn in
  log); channels drain cleanly (regs all 0 at rest).
- gddram = all-0xff (the clear-fill from init), rendered dark because
  WhiteOnBlack = inverse video (0xA7), so 1-bits are dark — CORRECT. The
  current screen state is a legitimate blank/dark screen: the console/vault
  UI has not painted anything. "Camera pid 0, mid 0" (camera I2C NAKs are
  tolerated) and the keyboard listener registrations all pass.
- I2C/ADC R_BUSY fix (udma_i2c/udma_adc r_busy bit, set on arm, reported
  once on read) unblocked the hal-service spin (was: 99.8% CPU in a 4-insn
  I2C wait at 0x3a52e — confirmed UDMA I2C REG_STATUS/REG_CMD_SIZE wait).
  After it, hal-service answers IPCs; bao_video proceeds through camera and
  irq setup; system idles cleanly (kernel wfi, no pending IRQs).
- HYPOTHESIS: the badge sits at a screen-off/idle state waiting for a
  keypress (DKPC -> IRQARRAY2 bit14 -> keyboard server) to wake the UI.
  Next: emu_set_button wake test.

## 2026-08-08 — phase1 agent: full failure chain mapped (swapper crash is the deep blocker)

Console chain (deterministic): all services banner, then PID 2 (xous-swapper)
crashes ("PROGRAM HALT: CPU Exception on PID 2: Store page fault of
0xe7ff9ffc at 0x0002b8ae"), then PID 13 (dc34-vault, IniS/swap-resident)
crashes ("Instruction page fault of 0xffd12dd0"), both terminated.

Swapper crash forensics:
- Faulting instr = function prologue `c.swsp ra, 0x1c(sp)` at PA 0x600bb8ae
  (swapper XIP text, VA 0x2b8ae), sp=0xe7ff9fe0 — a NORMAL stack store.
- PID2 PT (root 0x611b8000): VA 0xe7ff9ffc has L2 pte=0 — neither mapped nor
  RESERVED, so the kernel's ensure_page_exists_inner() -> BadAddress -> kill.
- PID2's MAIN thread stack is at 0x7ffffe80 (InitialProcess table), and early
  stack page faults there (0x7fffe8cc) were demand-mapped FINE (sfault trap
  log). The faulting stack at 0xe7ffaxxx is a DIFFERENT (worker/IRQ) thread's
  stack. Mapped pages in that L2 are only 0x3fe/0x3ff (8KB at
  0xe7ffc000-0xe8000000); sp ran ~0x20 below the region => genuine stack
  overflow below the reserved range, OR the thread's stack got allocated too
  small (VA-space pressure?). DEFAULT_STACK_SIZE = 128KB, so a full
  reservation would have covered 0xe7ff9000.
- sfault shows the swapper faulting repeatedly and being handled (demand
  paging works generally), so this is specifically the worker/IRQ stack
  underflow. Suspect: swap-retrieval reentrancy inflating the call stack
  (nested page faults inside the swapper's retrieval path).

Downstream:
- dc34-vault dead => SERVER_NAME_VAULT2 never registers => dc34-console's
  power manager blocks forever at request_connection_blocking
  (power.rs:252) BEFORE its poll loop => idle timeout (60s) never arms =>
  screen never times out => no wake-on-keypress. (Buttons deliver fine at
  boot: dkpc pushes=2 pops=2 consumed by the keyboard server.)
- Console shell + pddb blocked on hal-service TRNG server (AvTrng):
  trng service does init_core + setup_io_config + set_core_run_state
  (SFR_CTRL=0x111 in bio write log) but NEVER writes the TXF0 kick at
  0x50129010 => get_core_handle path stalls before the kick (no 0x50129xxx
  mapping in PID8 PT either). pddb's TrngPool and dc34-console's CmdEnv both
  block on their first trng request => REPL never inits => no UI.
- Therefore the display stays at the loader's final all-0xff (dark) frame;
  bao_video only ever gets periodic SetContrastControl from dc34-console's
  brightness thread (legit, not a bug).
- ticktimer verified healthy (TIME advances in ms, alarms fire). DKPC->
  IRQARRAY2(idx12)->keyboard server verified end-to-end at boot.

### phase1 agent — UPDATE 9: swapper crash mechanism pinned down

sfault trap log (unlimited capture) shows:
- PID 2 dies at insn 5,111,808 with a SINGLE clean store page fault at
  0xe7ff9ffc — NOT a reentrancy storm. Before it: a handful of demand-paged
  faults (0x60003000/0x60004000 data region + 0x7fffe8cc main stack), all
  handled fine.
- The faulting stack is the swapper's ISR/exception-context stack (crash
  print "Current thread 0"), 8KB mapped at 0xe7ffc000-0xe8000000 (L2[0x3fe]/
  [0x3ff] only). The caller chain (PA 0x600b9cc8) allocates ~4KB frames
  (`sub sp, sp, a1` page-aligned) and nests several, running sp below
  0xe7ffc000 into unmapped 0xe7ff9xxx -> BadAddress -> kill. services/
  xous-swapper/src/main.rs:619 explicitly warns the IRQ-context eviction loop
  is marginal on stack ("An extra page for stack (needed for bao1x targets,
  but not on precursor") — so this looks like a borderline-genuine overflow
  that real hardware just barely survives, tipped over by emulation
  differences (exact tipping factor unknown: candidate is swap write/erase
  or retrieval failures forcing the deep hard-OOM path).
- LR/SC verified spec-correct (reservation cleared on trap, mret/sret,
  store, and unconditionally by SC) — reentrancy via broken atomics
  exonerated.
- PID 13 (dc34-vault) demand-pages its stack fine (0x7fff5ffc..0x7fffc000
  mapped on touch), then jumps to kernel VA 0xffd12dd0 (instruction page
  fault) — likely a sepc clobber from a nested fault in the swap IRQ context
  (main.rs:619 comment explicitly warns about overwriting stored sepc on
  re-entry), or control-flow corruption after the swapper died (5.1M < 5.7M).

Net: two independent UI blockers remain: (a) swapper IRQ-stack overflow ->
vault dead -> pwr_mgr stuck on SERVER_NAME_VAULT2; (b) hal-service TRNG
AvTrng not kicking (get_core_handle stall) -> shell + pddb blocked. Display
stays on the loader's final dark frame; all emulation-proven paths (display
SPI, buttons, timers, IRQ delivery, swap sigcheck/decrypt, keystore) work.

### phase1 agent — UPDATE 10: crash site narrowed to the swapper's early eviction dry-run

- The swapper crash (insn 5.1M) is in/near its early `ClearMemoryNow` dry-run
  (xous-swapper/src/main.rs:~731): it runs the IRQ-context eviction loop
  early to pre-allocate hard-OOM resources. The loop uses ~4KB+ stack frames
  (PA 0x600b9cc8 `sub sp, sp, a1` page-aligned) in the exception/IRQ context,
  which has only 2 mapped stack pages (0xe7ffc000-0xe8000000); sp crosses
  below into unmapped 0xe7ff9xxx → kernel kills PID 2.
- main.rs:14 documents the sweep is designed to be stack-light ("no
  allocations beyond a few dozen bytes in stack"), and main.rs:122 says
  bao1x needs "an extra page for stack" vs precursor — i.e., this path is
  marginal BY DESIGN on real hardware. The overflow looks borderline-genuine;
  the exact emulation-side factor that tips it over is still unidentified
  (SpiRam 0xEB quad-read support was added as a candidate but did NOT change
  the crash — src/bus/devices/spi_flash.rs, kept as it's needed for the
  swapper's QPI reads of the SPI-RAM swap area).
- Untouched and working: full boot to userspace, loader logo renders (3700
  lit pixels at 100-500M), DKPC buttons deliver end-to-end at boot
  (pushes=2/pops=2), ticktimer alarms, LR/SC, keystore, swap sigcheck +
  decryption, I2C/ADC, USB idle, kernel demand paging (dozens of successful
  demand-maps before the fatal one).
- Two remaining UI blockers (independent): (a) this swapper IRQ-stack
  overflow → vault (PID 13) dead → dc34-console pwr_mgr blocks on
  SERVER_NAME_VAULT2 → no idle/wake logic; (b) hal-service TRNG AvTrng
  doesn't write the TXF0 kick (stalls after set_core_run_state, before
  get_core_handle) → shell REPL + pddb TrngPool blocked. Either one alone
  keeps the screen dark; (a) additionally kills the whole IniS/vault path.
- Recommended next probes: (1) dump the swapper's worker/exception thread
  stack VA+len at thread-create to see why 0xe7ff9000 is unreserved
  (kernel/src/arch/riscv/process.rs setup_process vs the swapper's spawned
  threads — is the region only 8KB by design, or VA-fragmented?); (2) trace
  the trng thread from set_core_run_state to get_core_handle (BioOp IPC
  CoreState -> bio_hw set_core_state CTRL write never appears in the bio
  write log — find whether the CoreState reply returns or the client blocks
  before it).

### phase1 agent — UPDATE 11 (final this session): trng stall localized to the IoConfig/CoreState IPC window

- SFR_CTRL=0x111 in the bio write log is from bio_hw start_core (init_core's
  apply/start path, line ~158-166), NOT from set_core_run_state. The write
  sequence stops at 0x50124034 (<- 0x40400), consistent with setup_io_config's
  register writes (SFR_IO_x_INV etc.) completing. So the trng thread is in
  the window between setup_io_config's completion and set_core_run_state's
  CTRL write: i.e., inside the bio server thread's ConfigureBio IPC to the
  hal main loop (bio_hw setup_io_config calls
  iox.set_ports_from_bio_bitmask = blocking HalOpcode::ConfigureBio), or in
  the CoreState IPC right after. The hal main loop provably answers
  HalOpcode::SetGpioBank at 2.5B+ (the contrast drip works), so the block is
  subtle — needs a pc-level trace of the trng thread (latebreak at a bio
  client pc) or a bioserver-side IPC trace.
- Note: bio_hw set_core_state (line 509) and start_core (line ~158) each
  contain a `while SFR_CTRL & 0xFF0 != 0` restart-strobe wait with a 100k
  timeout; my read-as-written SFR_CTRL keeps strobes set, so they take the
  timeout path (with 2 printlns) but COMPLETE. Making the model self-clear
  restart strobes on write is cheap and faithful if this turns out to matter.
- Both hardware-config writes for lightgenes' BIO path and the bio IPC server
  work (lightgenes runs on Core0 with FIFO1 data).

## 2026-08-08 — THE BADGE BOOTS TO A UI (4-agent session)

**Result: 0 PROGRAM HALTs, all 13 processes live, pddb formats + mounts,
dc34-vault reaches FIDO.READY, and the OLED paints the baochip logo plus
real `ux_api` widget text.** Verified independently of the agents:
`boot_test 3000000000` → 0 halts, `fb: 2374 lit pixels`;
`shot 3G` → logo upright + multi-line text (frame in /tmp/shots/*.pgm).

### There was ONE real defect, not three

`src/bus/devices/spi_flash.rs` `SpiRam::xfer()` decoded SPI command **0x38**
as "enter QPI mode" instead of a quad *write* (cmd + 3 addr bytes + data).
`bao1x-hal::udma::spim::mem_ram_write()` is the ONLY write path the loader and
the swapper use for the swap store, and it issues 0x38 — so every swap page and
every AES-GCM-SIV tag read back as zeros. Full chain:

  0x38 dropped → swap ciphertext+tag = 0 → `decrypt_swap_from` fails 3× →
  swapper panics ("Decryption error: swap image corrupted, the tag does not
  match the data;" @ xous-swapper/src/main.rs:560) → the *panic reporter*
  (`xous::connect("xous-log-server ")` + 4 KiB MutableBorrow name lookup)
  allocates a single 20 KB frame at VA 0x29ccc → blows the 8 KB swap handler
  stack (loader/src/phase2.rs:282-290 maps only 2 pages below
  SWAP_STACK_TOP_VADDR=0xE8000000) → PID 2 killed → PID 13 killed →
  dc34-console pwr_mgr blocks on SERVER_NAME_VAULT2 → no UI.

The panic was invisible because `bao1x_hal::debug::Uart::putc` is a **no-op**
in the shipped std build (libs/bao1x-hal/src/debug.rs:101) unless the
`debug-print-swapper` feature is on. That is why this read as a silent stack
overflow for three sessions. **Corollary: no `crate::println!` from bao1x-hal
can ever appear in the boot log — never use its absence/presence as a signal.**

Fix: `0x38 => 1` in `SpiRam::xfer()`. Pinned by `tests/spiram_swap.rs`.

### STRIKE these earlier entries — both were misdiagnoses

- **UPDATE 9/10/11 "swapper IRQ-stack overflow is borderline-genuine"** — WRONG.
  Not a marginal overflow. A 20 KB frame cannot fit in 8 KB even from a pristine
  sp, so that path never runs on real hardware. It was a panic, cause above.
- **UPDATE 11 "trng stall localized to the IoConfig/CoreState IPC window"** —
  WRONG, there was never a stall. This firmware contains **no avalanche-TRNG BIO
  driver at all**: `web/fw/xous.0.bin` has no `Avalanche` / `Didn't get FIFO0
  handle` / `Syndrome` strings while `lightgenes` and `couldn't connect to BIO
  server` *are* present (so .rodata is readable). A 9884-access BIO trace over
  3e9 insns shows exactly two clients — `BioSharedState::init()` and
  lightgenes — and SFR_TXF0 is never written by anyone. The "missing 0x50129010
  kick" is expected. Also: `0x50124034` is **SFR_ETYPE (reg 13)**, not a
  setup_io_config register; that write is lightgenes'
  `setup_fifo_event_triggers`, the normal END of its bring-up.
- **PID 13 (dc34-vault) crash** — purely downstream, NOT an independent bug.
  Proven positively: `src/bin/vaultkill.rs` kills only PID 2 on an otherwise
  healthy tree and reproduces `Instruction page fault of 0xffd12dd0` verbatim.
  Mechanism is a legitimate Xous consequence — IniS text faults route through
  `blocking_activate_swapper`; with PID 2 dead the kernel exits via
  `_xous_resume_context` (sret @ 0xffd007d0) with SPP=0 and a kernel sepc, so
  the kernel's own S-mode state lands in PID 13's saved user thread
  (dump shows PC:ffd12dd0 SP:fffefd70 RA:ffd0a966 — SP is `_start_trap`'s
  0xfffefff0 stack). Our sepc/sret handling is correct.

### Fidelity bugs fixed alongside (real, but not the blocker)

- **SH1107 orientation was transposed 90°.** `draw()` sends framebuffer *row* n
  to *column* address n, so fb x → COM axis and fb y → SEG axis; the model used
  `screen_x = column`. Fixed in `Sh1107::screen_xy` (`screen_x = 127 - com`,
  `screen_y = seg`). **The old "logo renders correctly, 3700 lit pixels" check
  was a pixel COUNT, not an image compare — a rotated logo passed it.** Now
  pinned pixel-exact by `tests/display_sh1107.rs::logo_orientation_kat`.
- SH1107 two-byte command args (`DC 00`, `D3 00`) were decoded as opcodes —
  `0x00` is itself a valid "column low nibble" command. Now a pending-arg state
  machine for `81 A8 AD D3 D5 D9 DB DC`.
- SH1107 missing commands added: A0/A1 seg remap, A4/A5, A8 mux, D3 offset,
  DC start line, E0/EE RMW, E3, full C0..CF.
- OLED power rail + reset were unmodelled — this is the actual wake mechanism
  (`gfx.set_power()` → `GfxOpcode::PowerDown/PowerUp`). Rail = PC4.
  **CORRECTION (same day, found by cross-checking against dc34-api):** the reset
  was first modelled as PC6 active-low, which is WRONG for this badge.
  `bao1x-hal/src/board/baosec.rs` gates the reset pin on the build feature:
  `#[cfg(not(oem-baosec-lite))]` → PC6, assert = Low;
  `#[cfg(oem-baosec-lite)]` → **PA6, assert = High**. dc34 builds *with*
  `oem-baosec-lite` (research/kernel-side.md), so reset is **PA6 active-high**.
  Worse, PC6 is `SAO_GPIO[1]` — dc34-api `SAO_GPIO = [(PC,5),(PC,6),(PC,14)]`,
  the badge-type *inputs* that dc34-vault's `read_badgetype_pins()` samples
  (config.rs:510). The old wiring both missed every real reset and would have
  let a routine badge-type probe blank the panel. Fixed in `soc.rs` + `iox.rs`
  (PC6 no longer preloaded high);
  `tests/display_sh1107.rs::iox_port_c_drives_power_and_reset` now drives PA6
  for reset and asserts that toggling PC6 leaves the panel alive.
  **Lesson: this firmware is a feature-gated build — always check `#[cfg(...)]`
  on board pin definitions before copying a pin number out of bao1x-hal.**
- **BIO SFR_CTRL strobes**: [3:0] SFR_CTRL_EN latch; [7:4] RESTART and [11:8]
  CLKDIV_RESTART are one-shot and read back 0. Sticky strobes made
  `set_core_run_states` spin to its 1000-iteration timeout AND made every
  read-modify-write (load_code/de_init_core/set_core_state) re-strobe restarts
  on other cores. Worth ~1.6M instructions of firmware spin.
- **susres**: `STATUS.PAUSED` now mirrors `CONTROL.PAUSE` (was hardwired 0),
  `CONTROL.LOAD` reloads from RESUME_TIME, `tick()` freezes while paused.
  `bao1x-hal clocks.rs::wfi()` spins `while rf(STATUS_PAUSED)==0` — this would
  have hard-hung the first `initiate_suspend()`, i.e. the first screen idle-off.
- `tests/button_irq.rs` was stale after the address-order remap: `irqarray[2]`
  → `irqarray[12]` (IRQARRAY2 @ 0xe0010000). `cargo test` was failing before.

### Timing changed — do not misread it

Swap traffic is now REAL, so emulated time per instruction collapsed:
3e9 insns was ~7,148,584 ms of idle-skipped `wfi` before, and is ~72,731 ms of
actual work now. Harnesses that stop at ~2e9 insns now stop VERY early.
The software AES-GCM-SIV loop is the hot spot; the Zkn scalar-crypto path is
where to look if boot wall-clock hurts.

### Remaining work (see research/notes-vault.md for the full checklist)

1. The vault's real UI loop is gated behind `keystore.ensure_swap_encryption()`.
   First boot only (virgin PDDB): ~2e9 → 22%/1157 lit px (progress modal);
   ~6.5e9 → `SWAP.ENCRYPTED`; ~12e9 → ~2368 lit px = the vault's own UI.
2. All IOX inputs default high (`inputs: [0xffff; 6]`), so
   `read_badgetype_pins()` → `BadgeType::None` → `FactoryNew` →
   **`VaultMode::FactoryTest`**. The first screen is the factory-test UI.
3. **Wake-on-keypress is still not demonstrable**: VBUS = IOX PA4 reads high, so
   power.rs:297 resets the idle timer every poll and the 60 s timeout can never
   fire. `Iox::set_pin` exists but there is **no `emu_set_pin` export** in
   src/lib.rs — adding one is the missing piece. Note `VaultMode::FactoryTest`
   also explicitly disables power management, so badge-type pins must be driven
   too.
4. `powerdown()` gates all SPI behind a panel power GPIO; unless the SH1107
   model blanks `oled.fb` on that pin, "screen off" will look like a frozen
   image. `powerup()` re-runs full `init()` mid-session.
5. Still unexplained (benign so far): `keystore: Collateral is not erased -
   protocol error for Baochip firmwares!`.
6. `dc34-console` pins xous-core 616bf65f but `[patch]`-redirects
   `bao1x-hal`/`ux-api`/`modals` to a local tree — `power.rs` calls
   `gfx.flip_screen(bool)`, which does NOT exist in 616bf65f. **The shipped
   bao-video is AHEAD of our source reference**; source-derived reasoning about
   it can be stale.

### New tooling

- `src/bin/shot.rs` — headless screen capture. Multi-checkpoint
  (`shot 200M,1G,3G`), ASCII + PGM, full controller state, `--press N@T[+D]`
  button injection on a merged timeline. **Watch `data_bytes`**: it sat pinned
  at 86016 from 600M→3G while broken; any growth means bao_video is drawing.
- `src/bin/biostuck.rs` — per (ASID, stack page) last user pc/sp + the a0..a3 of
  the last U-mode ecall (a0 = SysCallNumber). `ReceiveMessage` = idle server,
  `SendMessage` = blocked on a peer. Locates hung threads in one run.
- `src/bin/vaultkill.rs` — kill exactly one PID to prove a cascade is downstream.
- `src/bin/swaptrace.rs`, `swapram.rs`, `biotrace.rs`, `vaultpc.rs`,
  `vaultstep.rs`, `bioidle.rs`.
- Tests: `tests/spiram_swap.rs`, `tests/display_sh1107.rs` (7 tests).
- Full write-ups: `research/notes-{swap,display,bio,vault}.md`.

### Verification status of THIS entry — read before trusting it

Confirmed by the orchestrator directly, on the merged tree, all four agents done:

- `boot_test 3000000000` → **0 PROGRAM HALTs**, `fb: 2374 lit pixels`,
  ends `pc=0xffd00e2e wfi=false scause=0x8` (ecall from U-mode = actively
  working, not parked).
- `shot 3G` → baochip logo upright + multi-line `ux_api` widget text.
  Frame written to `/tmp/shots/ui-0003000000000.pgm`.
- `check_boot.sh 3000000000` → differential test **8000 cases, 0 mismatches**;
  **9/9 boot milestones PASS**; `MISS: panicked` (i.e. no panic anywhere).
- `cargo build --release --bins` clean.

**`cargo test` on the merged tree: NOW CONFIRMED GREEN** (the shell recovered
once /tmp freed up; see the environment note below). Full breakdown, 0 `FAILED`
anywhere in the run:

```
tests/aes.rs              2 passed   (FIPS-197 encrypt/decrypt)
tests/button_irq.rs       1 passed   (button_irq_chain)
tests/cpu_smoke.rs        7 passed
tests/display_sh1107.rs   7 passed   (incl. logo_orientation_kat)
tests/spiram_swap.rs      3 passed   (incl. quad_write_read_roundtrip)
lib unit tests            3 passed   (combohash SHA-256/512)
                         23 passed, 0 failed
```

`cargo build --release --bins` also clean — **`emu_set_pin` / `emu_get_pin`
compiled as written, no fixes needed**, and `src/bin/pintest.rs` smoke-tests
them end to end:

```
VBUS PA4: reset=true driven_low=false restored=true
out-of-range port 9 -> false
PASS
```

i.e. PA4 reads high at reset (pull-up), goes low when driven, and restores —
so the pin plumbing needed for the power-management work below is live.

**Read-only source audit** (done after the shell died, since reading still
worked — confirms the fixes are physically present and internally consistent,
which is NOT the same as confirming they compile or pass):

- `spi_flash.rs` — `0x38 => 1` present; `byte_count == 4` routes to mode 7
  (write) because `cmd` is neither `0x03` nor `0xeb`. Correct.
- `sh1107.rs` — `screen_xy(seg, com) = (WIDTH-1-com, seg)` present. Composition
  checks out: with `com_remap=true, mux=128`, `map_com` gives `127-ram_row`,
  then `screen_xy` gives `127-(127-ram_row) = ram_row`, so screen x = RAM row
  and screen y = column — exactly the derivation in the doc comment.
- `susres.rs` — STATUS (0x14) returns `control & 1`, CONTROL.LOAD reloads from
  RESUME_TIME, `tick()` early-returns while paused. All three present.
- `bio.rs` — SFR_CTRL write masks to `val & 0xF`. Present.
- `tests/spiram_swap.rs` — present and well-formed (drives 0x38 + 3 addr bytes,
  and 0xEB with tx-clocked dummy bytes that must not advance the address).

Environment note: the session ended with the shell unusable — every command
including `echo` returned exit 1 while file I/O still worked. **Confirmed shared
across agent contexts**: a freshly spawned agent's Bash was equally dead
(`echo` and `/bin/echo` both exit 1 with zero stdout AND zero stderr — no output
at all, which itself suggests the harness cannot stage command output through
temp files). Spawning more agents does not help; this needs clearing from a
working terminal outside the harness. Almost certainly
`/tmp` exhaustion: four concurrent agents building into `/tmp/baomulator-target`
(one forked `/tmp/baomulator-target-vault`), plus multi-GB boot logs, PGM dumps
and transcripts. **If running >2 agents again, give each its own
CARGO_TARGET_DIR and watch /tmp free space** — one agent already hit a transient
`rust-lld` bus error from contention on the shared target dir.

### Method lessons worth more than the fixes

1. **A no-op logger reads exactly like "the code never ran."**
   `bao1x_hal::debug::Uart::putc` is a no-op in the shipped std build
   (libs/bao1x-hal/src/debug.rs:101). Three sessions treated the absence of
   swapper output as evidence of where execution stopped. It was evidence of
   nothing. Before using a log line's absence as a signal, prove the writer is
   compiled in.
2. **A proxy metric hid a bug for three sessions.** "3700 lit pixels" was read
   as "the logo renders correctly"; the logo was rotated 90°. Counts are not
   images. Where a golden reference is derivable (here: the firmware's own
   `BITMAP` const), diff against it.
3. **Prove a cascade is downstream by causing it.** `vaultkill.rs` kills exactly
   PID 2 on a healthy tree and reproduces the PID 13 fault verbatim. That is a
   positive result; "it stopped happening after an unrelated fix" is not.
4. **Prove a driver's absence from the binary, not from behaviour.** The TRNG
   "stall" was chased through IPC windows for a driver that isn't compiled in.
   A `strings` check on `web/fw/xous.0.bin` — with a control string to show
   .rodata is readable — settled it in minutes.
5. **Three "independent blockers" were one bug.** Resist splitting a symptom set
   into parallel workstreams before finding the shared root.

## 2026-08-08 — NEXT SESSION: start here

**State: the badge boots to a UI. The next goal is wake-on-keypress.**

Blocking items, in order, all from `research/notes-vault.md`:

1. ~~**Add an `emu_set_pin` export to `src/lib.rs`.**~~ **DONE and verified.**
   `emu_set_pin(e, port, bit, level)` / `emu_get_pin(e, port, bit)` (port 0..5
   = A..F) delegate to `Iox::set_pin` and `Iox::read(0x178 + port*4)`.
   Smoke-tested by `src/bin/pintest.rs` (PA4 high at reset → low when driven →
   high again; out-of-range port returns false). Items 2-3 are now unblocked.
2. **VBUS (IOX PA4) reads high**, so `power.rs:297` resets the idle timer on
   every poll and the 60 s idle timeout can never fire. Drive it low.
3. **Badge-type pins read high** → `read_badgetype_pins()` → `BadgeType::None`
   → `FactoryNew` → `VaultMode::FactoryTest`, which explicitly maps to
   `(false, 0)` = power management DISABLED. So even with VBUS low, nothing
   times out. Both 2 and 3 must be satisfied together.
4. **Then**: `powerdown()` gates all SPI behind a panel power GPIO. Unless
   `Sh1107` blanks `oled.fb` when that pin drops, "screen off" will render as a
   frozen image rather than a dark one. `powerup()` re-runs full `init()`
   mid-session — make sure the model tolerates re-init.
5. Only after 1-4 does `--press` become a meaningful *wake* test (screen-off →
   keypress → screen-on). The button path itself is already proven.

**BUT: the badge is already INTERACTIVE — proven end to end.**
`shot 3G,3.6G,4.2G --press 5@3.2G+80M` (Center button, on the PA6-fixed build):

```
      insns   lit_px   gddram   cd   spi_bytes
 3000000000     2374     1895    0      795400   <- settled logo+text UI
 3600000000       65     2048    1     1038914   <- after Center press
 4200000000       65     2048    1     1048690   <- new screen, static
dkpc: pushes=2 pops=2 irq_edges=2
```

Pressing Center **navigates the UI to a different screen**: a mostly-dark
frame with a small centred glyph (~12 px tall, horizontally centred).
`gddram_nonzero` goes to 2048 = every byte non-zero, which with inverse video
(0xA7) means a fully-painted dark background with 65 bits cleared = the glyph.
SPI traffic then nearly stops (+9,776 bytes over the next 600M insns), i.e. the
new screen is static — the UI settled rather than hung.

So the full chain works: **boot → real UI → button input → UI transition.**
That is the emulator's first demonstrated end-to-end interactive loop.

**The destination screen is the QR-code camera scanner.** The console after the
press identifies it unambiguously:

```
bao_video: warmed up decoder with Ver1        <- QR code version 1
bao_video: Camera pid 0, mid 0
bao_video: 320x240 resolution setup with 256x240 slicing
WARN:bao_video: Retrying camera start-up sequence 1/3 ... 2/3 ... 3/3
```

The 65-lit-pixel centred glyph is the scanner viewfinder/prompt; the screen goes
static because the camera never starts. **`Camera pid 0, mid 0` = our I2C
returns no camera ID**, so `bao_video` retries 3× and gives up. This was
previously written off as benign ("camera I2C NAKs are tolerated") — true at
boot, but it is now a hard stop for this UI branch.

**NEW GAP: the camera is unmodelled.** To exercise the scanner branch we need a
GC2145 / OV2640 model (`libs/bao1x-hal/src/gc2145/`, `ov2640/`) answering at
least the identity registers, plus a frame source. `read_id` (gc2145.rs:290)
peeks `GC2145_PIDH` for 2 bytes and expects **0x2155**; our I2C NAKs, hence
`Camera pid 0, mid 0`. Until then, Center leads to a dead-end screen. Not a
regression — just the next unimplemented peripheral, and the first one the UI
actually walks into.

**Scoping caveat — the retry loop is NOT in our source reference.** Verified:
`"Retrying camera start-up sequence"` occurs **0** times across
/tmp/xous-core (616bf65f), dc34-console, dc34-vault and dc34-api, but **1** time
in `web/fw/xous.0.bin`. This is the same drift already flagged for
`gfx.flip_screen()`: dc34-console `[patch]`-redirects `bao1x-hal`/`ux-api`/
`modals` to a local tree, so **the shipped bao-video is ahead of every source we
have**. The retry's exit condition therefore cannot be read from source — it has
to be reversed from the binary, or side-stepped by modelling the camera well
enough to succeed on the first attempt. Budget accordingly: the identity
registers are cheap, but the frame path (camera data over UDMA/CSI, `cam.rx_buf()`
as u32-packed YUV, `capture_async()`) is a genuinely new subsystem — our SoC has
no camera interface model at all today.

Also queued, lower priority:

### THE SCREEN IS THE FACTORY-TEST JIG WALKTHROUGH — decoded

The settled UI is dc34-vault's factory self-test (`VaultMode::FactoryTest`,
reached because all IOX inputs read high → `BadgeType::None` → `FactoryNew`).
Its state machine is `dc34-vault/src/ux.rs` (~line 185+):

```
InitWait --(jig msg, or JIG_TIMEOUT)--> JogPress('∴') --> Up('↑') --> Down('↓')
   --> Left('→') --> Right('←') --> MiddleScan(QR code)
```

Console markers confirm each step: `start reason: timeout` → `_|TT|_JIG.START,_|TE|_`
→ `_|TT|_INTERACT.START,_|TE|_`. Note ux.rs:216 — **"left/right is swapped
because PCB is upside-down during testing"**, so the Left state waits for '→'.

**Button index → keycode mapping (src/lib.rs `BUTTONS`):** 0=Down, 1=Select,
2=Up, 3=Right, 4=Left, 5=Center. Measured: **Select (idx 1) is '∴'**, the jog
press the walkthrough waits for — pressing Center (idx 5) produced `JIG.START`
but never `INTERACT.START`.

**OPEN QUESTION — `INTERACT.START` is not yet reproducible. Do not build on
the '∴' = Select claim; it is unproven.** Evidence so far, all with the console
sampled only at END of run (which is the flaw):

| run | press order (insns) | `INTERACT.START`? |
|---|---|---|
| nav  | Up 3.1, Down 3.45, **Select 3.8**, Right 4.15, Left 4.5 | **yes** |
| jig  | **Select 3.1**, Up 3.4, Down 3.7, Right 4.0, Left 4.3 | no |
| jig2 | **Select 3.9**, Up 4.2, Down 4.5, Right 4.8, Left 5.1 | no |

All three press the same five buttons. The first hypothesis (presses before
`JIG_TIMEOUT` are discarded in `InitWait`) is contradicted by jig2, whose
presses are all *later* than nav's and still produced nothing. Because the
console was only read at the end, the nav marker cannot be attributed to any
particular press — it may have come from Right or Left, not Select.

**RESOLVED — the Center-press camera warm-up is correct behaviour, not a state
machine anomaly.** `research/lcd-buttons.md:145` already documented it:
`Select → '∴'`, **`Center → '🔥'`, and "Vault: `'🔥'` → camera/QR mode"**.
Center is a *direct shortcut* into camera/QR mode; it does not imply the
walkthrough reached `MiddleScan`. (Lesson: our own research notes had the
answer — check `research/` before treating an observation as unexplained.)

That also means idx 1 (Select) *should* be `'∴'` per the notes, which revives
the timing hypothesis: in jig/jig2 the Select press may have landed before
`JIG.START`, with no later `'∴'` to retry (the remaining presses were all
arrows). **`JIG_TIMEOUT` is virtual-time based, and virtual time per
instruction varies with workload between runs — a fixed instruction count is
NOT a reliable proxy for it.** That alone can explain nav-vs-jig2.

**RESOLVED by a single-button control: `'∴'` IS Select (idx 1), as
`research/lcd-buttons.md:145` always said.** Pressing *only* idx 2 produced
`JIG.START` and **no** `INTERACT.START`, killing the "idx 2 is '∴'" theory.
nav's marker therefore came from its Select at 3.8e9. Two false conclusions were
drawn along the way (first "Select = '∴', measured", then "idx 2 = '∴'"), both
from attributing an end-of-run marker to a guessed press. **Never attribute a
console marker to a specific input without per-checkpoint console capture.**

**TIMING GATE CONFIRMED** by four Select presses in one run with
`--console 700` at every checkpoint (`/tmp/selrepeat.log`):

```
ckpt 3.25e9   SWAP.ENCRYPTED only              <- no JIG.START yet
press Select @3.3e9                             <- DISCARDED (still InitWait)
ckpt 3.55e9   + "start reason: timeout"
              + _|TT|_JIG.START,_|TE|_          <- timeout fires in 3.25..3.55e9
press Select @3.6e9                             <- lands in JogPress
ckpt 3.85e9   + _|TT|_INTERACT.START,_|TE|_     <- registered
```

So: **`JIG.START` fires around 3.3-3.55e9; any `'∴'` before it is thrown away;
the first `'∴'` after it advances `JogPress` → `Up`.** Consistent with nav
(Select @3.8e9, worked) and jig (Select @3.1e9, too early). The later Selects at
3.9/4.2e9 correctly produced no new marker — past `JogPress` the machine wants
`'↑'`, not another `'∴'`.

Screen states along the way: 2372 lit (InitWait) → 2069 (JIG.START) → 1771
(gddram 2020, INTERACT.START) → 676 (gddram 2038).

Residual outlier: jig2's Select @3.9e9 still produced nothing despite being
after the expected timeout window. Not explained; it does not affect the
mechanism above, which reproduces. If it matters later, capture per-checkpoint
console for that exact schedule rather than theorising.

**Correct walkthrough recipe:** wait for `JIG.START` (~3.5e9), then press
`Select, Up, Down, Right, Left` — noting ux.rs:216, the `Left` state consumes
`'→'` (our Right button) and `Right` consumes `'←'` (our Left button) because
the PCB is upside-down in the jig.

**TOOL GOTCHA that cost a run: `--console N` counts BYTES, not lines.**
`--console 4` yields 4 characters of output (`198)`), which looks exactly like
"no markers were emitted". Use `--console 600`+ for a useful per-checkpoint
tail. `--console-final` defaults to 800 bytes.

**Input IS reaching the UI — verified against a no-press control.** Do not
confuse the two layers:

```
no presses (3G..12G):   lit 2374 / 2386 / 2380 / 2390,  gddram_nonzero 1895 (flat)
presses (Up first):     2374 / 2066 / 2069 /  658 / 669 / 679, gddram 1895→2000→2038
presses (Select first): 2362 / 2069 / 2076 /  673 / 677 / 676, gddram 1895→2000→2038
```

The control is flat to 12e9, so the screen changes are unambiguously
press-driven. **BUT both press runs follow near-identical trajectories
regardless of button order**, while `ux.rs`'s state machine is order-sensitive
— so those particular transitions are a *lower* layer (modal/menu redraw)
reacting to any keypress, NOT the factory walkthrough advancing. Judge
walkthrough progress by the `_|TT|_` console markers, never by lit-pixel deltas.

Full-resolution rendering of the 3e9 frame (parse the `shot --out` PGM: P5,
128x128, 1 byte/px) shows crisp readable text — a title line, two body text
lines and glyph/arrow indicators. **Use the PGM, not the ASCII dump, to read
the screen: the ASCII is downsampled 2:1 and turns text into noise.**

Terminal state is `MiddleScan`, which requires a real QR scan — hence the
camera gap below is now the hard blocker for finishing the walkthrough.

- ~~**Run to ~12e9 insns to see the vault's real UI.**~~ **DONE — and the
  timeline is much faster on the fixed tree than agent-VAULT's control run
  suggested.** `shot 3G,6G,9G,12G`:

  ```
        insns   lit_px   gddram   spi_bytes
   3000000000     2374     1895      795400
   6000000000     2386     1895     4266343
   9000000000     2380     1895     7738194
  12000000000     2390     1895    11208946
  ```

  `SWAP.ENCRYPTED` and the settled UI are already present at **3e9**, not
  ~6.5e9/~12e9. From 3e9 to 12e9 the screen is **static** (lit px 2374→2390,
  gddram_nonzero pinned at 1895) while SPI traffic climbs ~10.4 MB — i.e. the
  badge has reached a stable screen and is continuously repainting it, which is
  correct idle behaviour, not a hang. The console tail is byte-identical across
  all four checkpoints (last lines: `slider: 98%`, `SWAP.ENCRYPTED`).
  Screen content = baochip logo + several lines of text + two small widgets.
  **Do not read "console stopped advancing" as "stuck" here** — an idle UI
  legitimately logs nothing while redrawing.
- **Zicsr/Zkn AES acceleration** for the swapper's AES-GCM-SIV loop — it is now
  the emulator's hot spot and sets the wall-clock cost of every deep run.
- `keystore: Collateral is not erased - protocol error for Baochip firmwares!`
  — present since before this session, benign so far, unexplained.
- `dc34-console` `[patch]`-redirects `bao1x-hal`/`ux-api`/`modals` to a local
  tree and calls `gfx.flip_screen(bool)`, absent from pinned rev 616bf65f. The
  shipped bao-video is ahead of our source reference; expect runtime `A0/A1` +
  `C0/C8` (both modelled, axes pinned by KAT).

## 2026-08-08 — Memory-path optimisation (address translation + physical routing)

Interpreter speed work confined to the MMU and the physical access path; the
decoder, the per-instruction device `tick()` and the Zkn AES ops were left
alone. Console output of `boot_test 3000000000` stays **byte-identical**
(md5 `1550bd17ceb9d6815fa4df7372c06ca8`), which is the regression guard for
every change below.

- `src/bus.rs`: physical routing was a **linear scan** over the five memory
  regions on every access (`regions.iter().find(...)`), with SRAM last. It is
  now an O(1) `addr>>16` → region-index table (`region_idx`, 64 KiB
  granularity, 64 KiB of state, still range-checked because AORAM/IFRAM are
  shorter than a block). A `debug_assert` rejects two regions sharing a block.
- `src/bus.rs`: new `page_slice()` / `region_bytes()` / `write_region()` give
  the CPU a resolved (region index, page offset) pair so it can touch the
  backing `Vec<u8>` directly. `page_slice()` deliberately refuses the OWC
  window at 0x603d_a000 (it shadows RERAM and must keep its device semantics),
  and `write_region()` refuses whenever a debug watchpoint is armed or the RRC
  write-command filter could apply, so those paths behave exactly as before.
- `src/cpu.rs`: the Sv32 TLB entries now cache the resolved host region as
  well as the PPN, so a TLB hit on a load/store lands straight on the bytes —
  no second address decode.
- `src/cpu.rs`: added a single-entry **instruction-fetch page cache** keyed on
  (vpn, satp, prv). A hit skips both the walk and the routing, and `step()`
  pulls all four instruction bytes in one read when they fit inside the page
  (offset <= 0xffc), instead of two `fetch16` calls. It is cleared by
  `flush_tlb()` — i.e. on SFENCE.VMA and on any `satp` write — exactly like
  the TLB, and it caches only the *translation*, never instruction bytes, so
  code written through the bus is still seen immediately.

Measured on `boot_test 3000000000` (i7-1185G7, box shared with other agents,
so runs were interleaved and the **min** per variant is quoted):
3G insns in **164.1 s → 137.1 s wall** = 18.3 → 21.9 MIPS, a **1.20×** speedup.

Instrumented counts over that same 3G run (temporary counters, since removed)
that decided what *not* to do:

| event | count |
|---|---|
| instruction words served by the fetch page cache | 2.956 G (98.6 %) |
| Sv32 translations | 756.2 M |
| TLB hits / walks | 623.3 M / 12.8 M (**98.0 % hit rate**) |
| TLB flushes (satp writes + SFENCE.VMA) | 1.10 M |
| loads / of which device MMIO | 402.8 M / 1.35 M (0.34 %) |
| stores / of which device MMIO | 313.0 M / 7.67 M (2.5 %) |

Consequences, so nobody re-does this work:

- **ASID-tagging the TLB is not worth it.** Flushes cost only 12.8 M walks in
  total (≈12 walks per flush); at ~2 % of translations the whole walker is
  well under 1 s of a 137 s run. The correctness risk around demand paging and
  the swapper is real; the payoff is not.
- **An address-keyed dispatch for the soc.rs device decode is not worth it.**
  Only ~9 M of 3 G instructions reach a device at all; the ~25-comparison
  chain costs on the order of 0.1 s.
- The remaining wall-clock is dominated by things outside this path (notably
  `Machine::tick()` running every device model once per instruction).

## 2026-08-08 — PERFORMANCE PASS (3 agents in isolated worktrees)

**RESULT: 2.21x faster (54.7% less wall clock) on `boot_test 3000000000`**,
reproduced identically under two different load conditions, all 12 benchmark
runs golden-verified:

```
contended:  base min 257.25s -> opt min 116.54s   2.21x
idle:       base min 257.74s -> opt min 116.63s   2.21x
```

**DO NOT compare absolute timings across this session.** The VM host degraded
badly partway through: the SAME `fefe5b2` binary on the SAME 200M workload took
**5.23 s early in the session and 19.60 s later** (~3.7x slower; no cpufreq
exposed, so host contention or thermal). The early "quiet baseline" of 127.2 s /
23.6 MIPS is therefore a stale reference — the same binary measures ~258 s now.
This is also why no agent ever reproduced that baseline, which looked like a
mystery at the time. **Only ratios measured contemporaneously and interleaved
are meaningful here**; that is exactly what `tools/bench.sh` exists to produce.

**The enabling trick: a golden-output oracle.** The 3e9 console output is
byte-identical across runs — md5 `1550bd17ceb9d6815fa4df7372c06ca8`, verified
twice before any optimization. Every perf change was required to preserve it.
For work that reorders *when* device time advances, this is what makes
"semantically transparent" checkable in one command instead of arguable.
**If an optimization needs the golden updated, that is a behaviour change
needing justification — not a new baseline.**

### What landed (all four verified golden-identical)

- `222d292` **TICK — 1.26×.** `emu_run` ticked ~25 peripherals every
  instruction, but **only 5 model time at all**; the other 20 are empty
  `fn tick(&mut self, _ns: u64) {}`. Plus a full cross-device `sync()` per
  instruction. Now `Soc::tick` only accumulates ns; `settle()` flushes at every
  observation point: the 6 MMIO entry points, `irq_pending()`, end of each
  `emu_run` slice, and **before** `emu_set_button`/`emu_set_pin` mutate state
  (that ordering preserves the one-tick-late DKPC→IRQARRAY2 propagation).
  `Bio::tick_n(n)` reproduces the per-tick-*call* FIFO drain in closed form.
- `a7c2e6d` **MEM — 1.20×.** `read*/write*_phys` ran a linear
  `regions.iter().find()` over 5 regions on every access with SRAM last;
  replaced by an `addr>>16` → region-index table (candidate still range-checked).
  TLB entries now also cache the resolved host region + page offset, so a hit
  needs no second decode. Single-entry fetch page cache keyed on
  `(vpn, satp, prv)`, cleared by `flush_tlb`. Measured: fetch cache serves
  **98.6%** of instructions, TLB hit rate **98.0%**.
- `9768a37` **DECODE (AES hunks only) — part of its +16.7%.** Its instruction
  histogram over the full boot: **Zkn AES ops are 8.8% of ALL executed
  instructions** (~265M), **92% of them `aes32esmi`** — the swapper's
  AES-GCM-SIV path. MixColumns is now a const-built 256-entry table per
  direction instead of `xtime`/`gf_mul` per instruction (the decrypt path ran an
  8-iteration `gf_mul` loop four times *per instruction*). The twelve aes32
  encodings are recognised by `f7 & 0x19 == 0x11` instead of a 4-way compare.
- `3c101c8` **pc-ring gating.** `Cpu::step` wrote into a 16 KiB circular buffer
  every instruction for a view only debug bins read. Now behind
  `Cpu::pc_ring_on` + `emu_pc_ring_enable`, off by default; the 8 bins that call
  `emu_pc_ring` enable it themselves. `mach.cur_pc`/`mach.satp` stay
  unconditional — single stores, and the watchpoint/OLED caller logs need them.

### MERGE HAZARD — two agents built the SAME optimization

agent-DECODE and agent-MEM independently implemented an instruction-fetch page
cache + one-shot 32-bit fetch. The merge conflicted **inside `step()`**, with
the conflict boundary splitting the function mid-structure (git matched a common
suffix that was not semantically common). Resolution: abort the merge, keep
MEM's — it is a strict superset, being **virtual-keyed** so a hit skips the page
walk AND the routing, where DECODE's is **physical-keyed** and skips routing
only — then cherry-pick DECODE's AES work as an isolated 3-hunk patch, which
applied clean. **Lesson for future parallel perf agents: scope by
*optimization*, not just by file, or two agents will build the same thing and
one effort is wasted.**

### Dead ends — recorded so nobody re-runs them

- **SCE hardware AES/PKE: firmware never touches them.** `soc.rs` stubs
  `0x4002_d000 "aes"` and `0x4002_c000 "pke"`. Hypothesis was that the guest
  falls back to software crypto because we stub them. **Disproved:**
  `rwatch 0x4002c000 0x4002e000 0 3000` → **0 writes across the whole 3e9 boot**.
  The guest genuinely uses the Zkn scalar path. This was the biggest speculative
  win on the list; killed for the cost of one instrumented run.
- **Dense dispatch jump tables** (`match op*8+f3` for RVC, `(instr>>2)&0x1f` for
  32-bit): consistent **~3% REGRESSION** in all 5 interleaved pairs. LLVM
  handles the original sparse matches better than the "denser is better"
  intuition.
- **`#[inline(always)]` on `load`/`store`**: slower in every run (code bloat in
  `exec32`/`exec16` outweighs constant-folding the size/sign match).
- **ASID-tagging the TLB**: costed out at <1 s of a 137 s run (1.10M flushes
  cost only 12.8M walks total, ~2% of translations). Not worth the correctness
  risk around demand paging / swapper page steal / A-D updates.
- **Address-keyed device dispatch in soc.rs**: only ~9M of 3e9 instructions
  reach a device at all (~0.34% of loads, 2.5% of stores). ~0.1 s. Skipped.
- **Returning `(pa, region, roff)` from `translate`**: measurably *worse* — the
  fat `Result<(u32,u32,u32), Trap>` returns through memory on the hottest path.
  Moved the extra outputs into `Cpu` fields to keep the return register-sized.

### Tooling

`tools/bench.sh BASE_REF OPT_REF REPS INSNS` — builds each ref in its own
worktree + target dir under **/var/tmp** (never /tmp: 3.7 GB tmpfs, exhausted
once already by concurrent agent builds), runs **interleaved** A/B taking
**min per variant** (contention only ever makes a run slower, so min is the
right statistic), and checks opt-vs-base output equivalence on every rep —
plus the golden md5 when INSNS is exactly 3e9.

**Benchmarking caveat that bit every agent:** this box is a 4-core VM and was
never quiet during the session. Same-binary runs varied 12→46 s at 300M, and
nobody reproduced the 127.2 s reference baseline while others were running
(cleanest agent BASE runs were 137.9 s and 164 s). **Trust the ratio, not the
absolute**, and always interleave.

### Remaining headroom (not done)

- Apply the `ram_page` trick to the **data** path: `read8/16/32_phys` still run
  the OWC range test + region scan for every data access (~24% of instructions
  do one). `Machine::ram_page`/`ram_read32` already exist to reuse.
- **L0 ITLB** (1-entry, vpn-tagged) in front of `translate()` to cut the TLB
  index + 12-byte entry copy + `perm_ok` on every fetch.
- `emu_run` iterates the `e.patches` Vec every instruction and re-derives the
  U-mode `lastpc` slot.
- Hot CSRs (`satp`, `sstatus`, `sepc`, `scause`, `sim`) are scattered through a
  4096-entry / 16 KiB array; promoting them to named fields should help cache
  locality.
- **Structural, higher risk:** decoded-instruction cache; basic-block execution
  (hoists interrupt checks to block boundaries — *will* change IRQ timing and
  break the golden, so it belongs behind an opt-in `--fast` mode with today's
  exact mode kept as the regression oracle).


## 2026-08-08 — PERF: the run loop (agent-LOOP)

**Landed 1.05x on `boot_test`, golden-identical.** More useful than the number:
this pass measured the *whole lane's* ceiling and found where it is and is not.

### Measurement method had to be rebuilt first

`tools/bench.sh`'s interleaved-sequential min was **not sufficient this session**
and produced two confidently wrong answers before that was noticed:

1. A stray `boot_test` left running by a killed benchmark kept rewriting the
   shared `out-base.log`, so the harness compared a *partially written* base
   log against each candidate and reported `DIVERGED` for changes that are in
   fact byte-identical. **If a variant "diverges", check for orphaned runs
   before believing it.** (`pgrep -af boot_test`.)
2. The VM host's effective speed drifts by **more than 2x within a single rep**
   — same binary, 5.27 s → 12.99 s user CPU minutes apart. Sequential
   interleaving then rewards whichever variant happened to occupy the fast
   window, and taking the min across reps just picks the luckiest window. A
   4-way run ordered base,v3,ctxtrk,ceiling produced monotonically increasing
   times *by position* in one rep and monotonically decreasing in the next.

**What works here: run the two variants CONCURRENTLY and compare user CPU.**
On a 4-core box both land in the same frequency/steal/cache regime, so the
ratio is stable even though neither absolute is. Same-pair ratios reproduced to
±0.03 across reps where sequential runs disagreed by 30%. Wall clock is useless
under load (13 s user vs 22 s wall); `%U` is the metric.

### The lane's ceiling: 1.19x, and it is NOT where the brief assumed

A throwaway build stubbed out *everything* this lane owns at once — patch scan,
debug slots, breakpoint test, per-instruction tick, `mip_ext` at 1/16 the rate.
Paired against base, 6 reps: **1.166, 1.204, 1.220, 1.293, 1.165, 1.172**. So
the run loop is worth ~16% of runtime, not the "harness is no longer material,
5-10%" estimate from the microbenchmark. Then, isolating each piece the same
way:

| stubbed out | paired ratio | verdict |
|---|---|---|
| everything in the lane | 1.19 | ceiling |
| `mip_ext` cadence 64 → 1024 | **1.017** | not worth pursuing |
| per-instruction `tick()` | **~1.00** | free already |
| patch scan + debug slots + breakpoint + `i & 63` | ~1.05 | **landed** |

**`mip_ext` (item 3) is dead.** Making it event-driven — a dirty flag raised
when a device moves an interrupt line — could recover **at most 1.7%**, for a
change that touches how interrupts are timed. Not worth the risk. The intuition
that 47M `settle()` + 20-irqarray scans must be expensive is simply wrong: it
is 1/64 of instructions and each one is cheap.

**The per-instruction `tick()` is already free** once the clock is in one cache
line (below). Batching it per block measured 1.035/1.002/0.998/0.995/0.974 —
noise. It also cannot be made exact: `settle()` runs inside MMIO accesses, so
deferring the tick past an instruction makes device time visibly lag.

### What landed

- **`emu_run` monomorphized on `(debug-slots, breakpoint)`** via `const`
  generics, 4 variants. Both switches are loop-invariant but were runtime tests
  costing a reload of `e.cpu.pc` and a pair of compares on *every* instruction.
  `e.patches` is empty in every non-debug run (nothing ever pushes to it) and
  `lastpc` is only armed by `biostuck`.
- **Block-structured loop.** Outer loop over 64-instruction blocks around a
  tight inner loop, replacing the flat loop's `i & 63 == 0` test. Ordering is
  preserved exactly — breakpoint, patches, then (only on a boundary) `mip_ext`,
  then the instruction — which is why the block's first instruction is peeled
  above the inner loop.
- **Virtual clock moved from `Machine` into `Soc`**, adjacent to
  `pend_ns`/`pend_calls`, exposed as `Machine::time_ns()` = settled +
  deferred. `tick` ran three read-modify-writes across two structs on every
  instruction; now two, on one cache line. This is what made the tick free.
- **WFI idle collapses to closed form.** While parked, nothing observable
  changes until `mip` is recomputed, so the rest of the block becomes
  `instret += n` plus one batched `tick_n`. Placed *inside* the already-cold
  "stayed asleep" arm, so the hot path pays nothing. Worth ~0 on `boot_test`
  and kept anyway — see below.

### Idle is 0.07% of this boot — confirmed independently

No instrumentation needed: the golden log's own footer gives it. 3e9
instructions at 10 ns, final `t=72731ms`, WFI fast-forward is 2048x, so
`2047 * N_asleep = 4.2731e9` → **N_asleep ≈ 2.09M = 0.07%**. Matches
agent-JIT's figure. The WFI work is therefore *not* a `boot_test` optimization;
it is for a badge sitting on its idle UI, where WFI is most of the workload.

### Tried and rejected

- **Gating the `mach.cur_pc`/`mach.satp` stores** behind a runtime flag
  (`ctx_track`, following the `pc_ring` pattern), with
  `emu_watch_set`/`emu_watch_set_range`/`emu_bio_trace` arming it implicitly
  and `oledbg` explicitly. Fully implemented and measured: **no gain**
  (4 interleaved reps, paired deltas -0.61/+0.19/+0.21/+0.07 s; paired
  concurrent runs agreed). Reverted — it costs API surface and silently
  degrades the watchpoint/BIO/OLED caller logs for nothing. The two stores land
  in a line the loop already touches; they are not the cache-line problem they
  look like. **The `Machine`-side per-instruction cost that did matter was the
  clock, not the debug context.**
- Anything that changes *when* `mip_ext` runs. `MIP_BLOCK` is now a named
  constant with a comment saying so: it decides when a device interrupt can
  first be taken, and is emulated-behaviour-visible.

### Still open in this lane

~1.13x remains between the landed loop and the stubbed ceiling, and it is not
the mip cadence or the tick. It is the residue of the loop body around a `step`
that is only ~950 bytes of code and is *not* inlined in either build (checked
with `nm`): the `was_wfi` load plus the `e.cpu.wfi` reload after the opaque
call, and the block bookkeeping. Recovering it likely means changing `step`'s
signature to report "stayed asleep" instead of having the caller infer it from
two loads — which is CPU-core surface, so it needs coordinating rather than
doing unilaterally.
## 2026-08-08 — DECODED-BLOCK ENGINE (agent-BLOCK)

**Tier A (golden-exact, default): 1.47x on top of the previous perf pass**
(8 alternating reps at 1e9, min user CPU: 18.29 s -> 12.44 s, i.e. 54.7 -> 80.4
MIPS of *CPU work*). A 4-rep run at the full 3e9 gave 1.56x. `boot_test
3000000000` stays byte-identical: md5 `1550bd17ceb9d6815fa4df7372c06ca8`.

**Tier B (opt-in, `emu_set_fast` / `BAOFAST=1`): a further 1.85x** (6 reps at
1e9, min user CPU 16.05 s -> 8.69 s). It widens the device-IRQ sampling window
from 64 to 4096 instructions, which moves *when* IRQs are taken, so the console
output changes and it is OFF by default.

### The correction that mattered: the earlier basic-block plan was wrong

The previous entry assumed block execution "*will* change IRQ timing and break
the golden". **It does not have to.** Hoisting the interrupt check to block
boundaries is *exact* provided the block ends at every instruction that can
change the check's inputs:

* `mip_ext` is fixed for the whole `run_slice` call (the caller re-samples it on
  exactly the cadence it always did);
* `mip`/`mie`/`mstatus`/`prv`/`satp` can only change through SYSTEM
  instructions — CSR ops, ECALL/EBREAK, MRET/SRET, WFI, SFENCE — all of which
  end their block;
* a taken branch or any trap leaves the block through a `pc != expected` check,
  which re-runs the evaluation.

So the whole per-instruction interrupt evaluation disappears for ~12 out of
every 13 instructions with the golden hash intact. Tier B was only needed for
the one thing that genuinely *is* a timing change (the 64-instruction sampling
cadence).

### What landed

- `src/dec.rs` — every RV32IMAC(+Zicsr+Zkn) encoding, 16- and 32-bit alike,
  decodes into a flat 8-byte `Op` (kind, rd, rs1, rs2, imm). **RVC expands into
  the same op set**, so `exec16`/`exec32` are gone and there is now a single ISA
  implementation, exercised by both `step` and the block runner — and therefore
  by the differential test.
- Blocks are keyed by the **physical** address of their first instruction:
  the same code reached through two mappings shares one decode, and one
  physical-page check covers writes through any mapping. Branches deliberately
  do **not** end a block, so a not-taken branch stays in the trace.
- `Cpu::run_slice` walks a block with no per-instruction fetch, decode,
  dispatch or interrupt re-evaluation. `emu_run` uses it whenever there is no
  breakpoint, pc patch or last-pc tracing; the old per-instruction loop stays as
  the debug reference.
- **Measured on the real boot (`BAOSTATS=1`): 12.6 instructions per block
  entry, a block build on 0.71% of entries, 1582 invalidations in 600M
  instructions.** The cache is not thrashing.
- Two follow-ons worth their own mention: device ticks are batched inside a
  block (`Machine::tick_n`, flushed before anything that can reach the bus, so
  `settle` still replays exactly), and the register file grew to **33 entries**
  with the decoder rewriting a destination of `x0` to slot 32 — which deletes
  the "re-zero x0 after every instruction" store outright.

### Invalidation — the part that fails silently

The guest demand-pages and the swapper decrypts code straight into RAM, so
self-modification by DMA is real here. Four paths, all covered:

1. `Machine::code_gen` is a global generation counter. Bumping it makes every
   block *and the whole decoded-op arena* unreachable in O(1) — no table walk,
   no memset, so invalidation can be frequent without being expensive.
2. `code_pg[]` flags physical pages that back decoded code (17-bit fold; every
   backing region lands in a distinct range, so a data write never aliases a
   code page, and a fold collision could only over-invalidate). Every physical
   write probes it; a hit clears the flag *and* bumps the generation. Because
   the flag is only ever cleared together with a bump, **"a block exists ⇒ its
   page is flagged" holds at all times**, which is what makes a missed
   invalidation impossible.
3. **UDMA writes bypass `write*_phys` entirely** (`mem_w8` writes the region
   vector directly). The SoC now records the address range it wrote and
   `Machine` drains it after every SoC write. Missing this would have corrupted
   the boot in exactly the way the swapper makes likely.
4. A store *inside the block being executed* can rewrite a later instruction of
   that same block. The generation bump alone does not help — the runner is
   already walking the decoded ops — so it re-checks the generation after every
   bus-touching op and bails out mid-block.

`tests/cpu_smoke.rs` covers (1) and (4) plus a `run_slice`-vs-`step`
equivalence test; **both invalidation tests were confirmed to fail when their
guard is disabled**, so they discriminate rather than merely pass.

### Benchmarking: three methods, three different answers

The same change measured **2.09x** (alternating, min wall clock), **1.47-1.56x**
(alternating, min user CPU) and **1.32x** (paired concurrent, user CPU, very
tight at 1.29-1.35 over 5 reps). They are not reconcilable by picking a winner:

- **min wall** overstates, because the base's best window happened to be worse
  than the optimised build's;
- **paired concurrent** understates for two reasons: the faster variant finishes
  early and leaves the slower one running *uncontended* for the rest of the
  window, and the two variants have different memory footprints so sharing L3
  penalises the block cache (256 KB block table + op arena) more than the
  baseline;
- **alternating, min user CPU** avoids both and is what the 1.47x above uses.

Rule of thumb going forward: *paired concurrent is right for small deltas
between variants of similar footprint; alternating min-user-CPU is right when
one variant is much faster or has a different working set.* Always report the
method and the rep count.

### Remaining headroom, in size order

- **The interrupt-sampling cadence is now the single biggest cost.** Tier B's
  1.85x comes almost entirely from calling `mip_ext()` -> `Soc::irq_pending()`
  -> `settle()` 64x less often. An *exact* version of that win — memoizing the
  aggregate so a settle that changes no device does not force a recompute —
  would keep the golden. This belongs to whoever owns the interrupt-check
  cadence, not to the block engine. (Part of the 1.85x is also the guest simply
  doing different work on the shifted timeline; treat it as an upper bound.)
- Data-path `load`/`store` still run the full `translate` (TLB index, 12-byte
  entry copy, `perm_ok`) per access — a separate lane.
- Instruction fusion (lui+addi, auipc+jalr, cmp+branch) inside a block: with
  12.6 instructions per block entry the dispatch itself is no longer the
  bottleneck the per-instruction loop made it, but fusion still removes real
  work.
- Block linking (remembering the successor of a block that ends in a direct
  jump) saves the `fetch_page` + table probe, worth maybe 5%; the interrupt
  check would still have to run at the boundary for exactness.


## 2026-08-09 — WASM: the browser build measured for the first time (agent-WASM)

Every optimization in this repo had been validated on the native `boot_test`
binary. Nothing had ever measured `web/baomulator.wasm`, which is the product.
Two things came out of doing so: the shipped module was **stale by a whole
optimization pass**, and the wins do transfer to wasm — slightly better than
they do natively.

### There IS a wasm runtime on this box (earlier reports said otherwise)

No node, deno, bun, wasmtime, wasmer, wasm3, chrome or wabt. But **snap Firefox
152 runs headless and executes wasm fine**, and it is what the numbers below
come from. It looks broken because it fails in three different silent ways —
all now handled by `tools/wasmbench.py`, and worth knowing before anyone
concludes again that the box has no runtime:

1. `/usr/bin/firefox` is a shim that runs `xdg-settings get default-web-browser`
   before exec'ing the snap. That call can hang forever. Use `/snap/bin/firefox`.
2. Headless with no explicit size logs `RenderCompositorSWGL failed mapping
   default framebuffer` and then **never loads the page at all** — no error, no
   exit. Needs `MOZ_HEADLESS_WIDTH`/`HEIGHT`, `--window-size` and
   `gfx.webrender.software`.
3. The profile must not be a dot-directory under `$HOME` (snap confinement
   cannot read those) and must be **fresh**, with no Firefox left over from a
   previous run: a killed browser leaves the profile in a state where the next
   launch sits silently forever. `pgrep -f benchprofile` before blaming anything
   else.

`--screenshot` was never made to work; the page POSTs its result back to the
harness's own HTTP server instead, which is more useful anyway.

### `web/baomulator.wasm` was stale — the browser never got the block engine

The committed module is **md5 `df429125`, 109,298 bytes**, and a clean rebuild
of `5975e39` (the agent-LOOP merge) reproduces that md5 exactly. HEAD builds to
`e1a35a8e`, 121,679 bytes. Two independent confirmations that the blob predates
agent-BLOCK: it still contains `Cpu::exec32`/`Cpu::exec16`, which the decoded-op
work deleted, and it does not export `emu_set_fast`, `emu_stat_blocks`,
`emu_stat_builds` or `emu_code_inval`. The blob was refreshed in the *merge*
commit `58b468e` but from the pre-merge tree.

**So the last ~1.3x of browser throughput had been written, tested, merged and
then not shipped.** Rebuilt here. The wasm build is reproducible: the same
source built into two different `CARGO_TARGET_DIR`s gives byte-identical output.

### Measured, in Firefox 152 headless, real firmware from reset

`tools/wasmbench.py` drives `web/bench.html`, which runs `emu_run` in
1,000,000-instruction slices at 10 ns/instruction — the same shape as
`boot_test`. 50M instructions of untimed warm-up (module instantiation, the
engine tiering up, the loader), then 100M timed. Two interleaved passes; another
agent was building on the box during pass 2, so take best-of-pass, and treat
`steady state` (median 1M-insn slice over the last 60%) as the real number.

| module | overall MIPS (p1 / p2) | steady MIPS (p1 / p2) | wasm heap |
|---|---|---|---|
| `14fdcb3` initial commit | 3.92 / 3.47 | 3.77 / 3.57 | 26.9 MiB |
| `5975e39` = what was shipped | 10.37 / 7.83 | 10.42 / 8.13 | 26.9 MiB |
| `58b468e` HEAD | 11.35 / 11.37 | **13.51 / 14.29** | **39.6 MiB** |

- **The optimizations transfer.** initial → HEAD is **3.6-3.8x** in steady state.
  Native measured 2.21 × 1.05 × 1.47 ≈ 3.4x cumulative, so wasm gained slightly
  *more* than x86-64 did. The worry that the block engine might reverse under
  wasm was wrong.
- **Shipping the rebuild is worth ~1.3x** to every browser user (10.4 → 13.5
  steady). This is the single largest browser-side win available and it required
  no code change.
- HEAD is by far the most *stable* variant across runs (11.35 / 11.37, 8.81 s /
  8.80 s in `emu_run`); the older builds swing 25% with load.

### How far behind native is the browser? Closer than it first looked

`boot_test 150000000` on the same box, same window, three runs:
`wall=6.72/6.12/5.68 s`, `user=3.88/4.11/4.06 s` — so **38.7 MIPS of native CPU
work, 26.4 MIPS of native wall clock**. Against the browser's 11.4 MIPS typical
that is 2.3-3.4x; but the *best* browser window observed for the same module was
**33.7 MIPS**, which is faster than native wall clock on this contended box.

Two things follow. The wasm penalty here is roughly **2-3x, not the ~6x a single
early measurement suggested** — the first browser number was taken while the box
was loaded and the native one was not. And the native 38.7 MIPS is itself half
the 80.4 MIPS this log records for the same build in a quieter session, which is
the same host-drift warning as every previous perf entry, now confirmed to apply
to browser measurements too.

### Benchmarking caveat, again, and worse than natively

The browser adds two failure modes on top of the VM's usual noise. **Engine
tier-up**: the first measured slice can be half the steady rate, so a short run
measures the compiler, not the emulator — hence the untimed warm-up. **Run
order**: the codegen-variant sweep below produced steady-state medians of 12.5,
17.0, 17.2 and 33.3 MIPS for modules whose *total* `emu_run` time differed by
under 10%, purely by position in the sequence, while another agent's build came
and went on the same 4 cores. **Only alternating A/B runs mean anything here**,
and total time for a fixed instruction count is a far more robust statistic than
any percentile of the slice distribution. The three-build table above is trusted
because it is two interleaved passes and HEAD repeated to 0.2%.

### The wasm-specific cost of the block engine: +12.7 MiB of linear memory

26.9 → 39.6 MiB. That is `OPS_CAP = 1 << 20` decoded ops × 8 B = 8 MiB of arena,
the 16,384 × 16 B = 256 KiB block table, and the allocator headroom around them.
On the real boot the arena is barely used: 93,328 block builds in 150M
instructions at 9.6 instructions per entry is ~0.9M ops, so the cap is reached
about once per 150M instructions. `OPS_CAP` is a pure cache-size knob —
`invalidate_code()` only bumps a generation counter, so shrinking it cannot
change emulated behaviour or the golden — which makes it the obvious lever if
browser memory matters (a phone tab, several instances on a page).

### JS driver: the frame budget was being blown by a single slice

`web/main.js` ran `while (performance.now() - t0 < 12) emu_run(E, 250_000, 10)`.
`emu_run` is synchronous, so the frame overruns by however long the *last* slice
takes — and at the throughput actually measured, 250,000 instructions is **18-24
ms**, i.e. one slice already exceeded the whole 12 ms budget, guaranteeing
dropped frames and laggy input. On a phone at a few MIPS it is most of a second.
Now sized from observed throughput, targeting a quarter of the budget, so the
overrun is bounded by ~3 ms instead of a whole slice. The status line reports
the observed MIPS.

Also fixed: `consoleEl.textContent +=` grew without bound — the wasm side caps
its console buffer, but the DOM side kept every byte the guest ever printed in
one text node and recopied the lot every 250 ms. Now a bounded 200k-char tail.

Not a bottleneck, checked: `sync_host`'s 64 KiB framebuffer copy only runs when
the OLED is dirty, at most a handful of times per frame, and `putImageData` is
once per rAF.

### Module shape (`tools/wasmstat.py`, no wabt needed)

HEAD, 121,679 B: code 93,650 (77%), name section 15,089 (12.4%), data 11,190
(9.2%). 238 functions; the four biggest are `Cpu::exec_op` (7,652),
`Soc::write32` (7,627), `ComboHash::write` (5,926), `Soc::new` (5,870).
`Cpu::run_slice` is 1,439 B / 625 wasm instructions and looks sane — no spilled
mess, 32% `local.get`, one `call` per bus-touching op.

rustc already enables bulk-memory, sign-ext, multivalue, mutable-globals,
reference-types and nontrapping-fptoint for this target; the module actually
uses 75 bulk-memory ops and 6 sign-ext ops. `-C target-feature=-bulk-memory`
changes the module by 3 bytes, so there is nothing to win there.

### Dead ends and non-wins, so nobody re-runs them

- **`-C strip=symbols`**: 121,679 → 106,357 B (-12.6%). Pure download size; zero
  runtime effect. It deletes the name section, which is what makes a browser
  profile of this module readable at all. Not worth it for a debugging-oriented
  emulator unless someone is optimising first paint.
- **`-C codegen-units=1`**: -283 bytes. `lto = true` already merges everything.
- **`-C target-feature=+simd128`**: -1,139 bytes and 337 SIMD ops emitted, but
  all of them in cold code (`ComboHash::write`, `Soc::new`, `render_page_col`) —
  `Cpu::exec_op` is byte-identical in size. There is no vectorisable work in a
  scalar RV32 interpreter.

### `wasm-opt` (binaryen 131): 20% smaller, and measurably *slower*

Binaryen is not a crate, so the no-external-crates rule does not settle it; it
was fetched to `/var/tmp` purely to measure, and **nothing in the build was
changed**. On HEAD's 121,679-byte module:

| | bytes | vs rustc |
|---|---|---|
| rustc `opt-level=3, lto=true` | 121,679 | — |
| `-C strip=symbols` (no binaryen) | 106,357 | -12.6% |
| `wasm-opt -O2` | 98,590 | -19.0% |
| `wasm-opt -O3` | 97,134 | -20.2% |
| `wasm-opt -O4` | 97,214 | -20.1% |
| `wasm-opt -Oz` | 96,871 | -20.4% |

Most of that is the name section, which wasm-opt drops; against a *stripped*
rustc build the genuine code saving is 84,307 vs 93,650 bytes of code section,
about 10%. It also merges 238 functions into 168, the largest becoming 16 KB.

**And that merging costs throughput.** Paired alternating runs, same 60M
instructions after a 60M warm-up, comparing total time inside `emu_run`:

| pair | rustc `head.wasm` | `wasm-opt -O4` | |
|---|---|---|---|
| 1 | 5.68 s | 6.17 s | -8.6% |
| 2 | 5.39 s | 5.87 s | -8.9% |
| 3 | 6.81 s | 9.53 s | -39.9% |
| 4 | 1.78 s | 8.48 s | host drifted 4x mid-pair; unusable |

`-O4` lost every pair. The mechanism is visible in the first-slice number: 10.6
MIPS for the rustc module vs 7.4 and 2.4 for the binaryen one. Inlining the hot
interpreter into one enormous function makes Firefox's baseline tier worse and
its optimizing tier slower to arrive, and this workload never stops paying for
that. **Recommendation: do not adopt wasm-opt for throughput.** If first-paint
size ever matters, `-C strip=symbols` gets two thirds of the size win with no
codegen change at all — at the cost of a profileable module.

### Ranked list of wasm-specific work, by measured expected value

1. **Rebuild and commit `web/baomulator.wasm` whenever the core changes.**
   Measured 10.4 → 13.5-14.3 MIPS steady, ~1.3x, for zero code. It was stale by
   a whole optimization pass. `check_boot.sh` now compares the committed module
   against a fresh build and says `STALE` if they differ — this failure mode is
   invisible otherwise, because every other check runs the native binary.
   `web/selfcheck.html` covers the other browser-only blind spot: whether
   `index.html` + `main.js` + the committed wasm actually boot.
2. **Adaptive slice sizing in `main.js`** (done). Does not change throughput;
   removes a guaranteed 6-12 ms frame overrun on desktop and a catastrophic one
   on a slow device. This is what the user actually feels.
3. **`OPS_CAP` 1<<20 → 1<<18** (not applied, needs a paired throughput run).
   Browser heap 31.5 → 27.4 MiB at 100M instructions; the arena reaches its cap
   about once per 150M instructions, and shrinking it cost 3.4% more block
   builds (82,799 → 85,603) and 2 extra invalidations. It cannot change
   behaviour — `invalidate_code()` only bumps a generation counter — so the only
   question is whether the extra rebuild work is free. Worth doing if the badge
   is ever embedded more than once on a page or run on a phone.
4. **`-C strip=symbols`** — -12.6% download, no runtime effect, costs the name
   section that makes a browser profile readable. Ship-time decision, not a
   perf one.
5. **`wasm-opt`** — negative, see above.
6. **`-C target-feature=+simd128`** — nothing to win. It emits 337 SIMD ops but
   every one lands in cold code (`ComboHash::write`, `Soc::new`,
   `render_page_col`); `Cpu::exec_op` is byte-identical. A scalar RV32
   interpreter has no vectorisable inner loop. It also raises the browser
   floor for no benefit.
7. **`-C target-feature=-bulk-memory`** — 3 bytes. Nothing there either way.
8. **`opt-level = "z"`/`"s"`** — not measured. An interpreter's hot loop is
   exactly the code that `z` hurts; there is no reason to expect a win, and the
   size lever is `strip` anyway.

**Where the remaining browser headroom actually is:** not in the module. Every
knob in the list above is worth a few percent at best; the gap to native is
worth several times more, and closing it is a core-engine question (block
linking, instruction fusion, the interrupt-sampling cadence). The encouraging
result of this pass is that core-engine wins measured on x86-64 do carry over —
this one carried over slightly better than it measured natively — so the
existing native benchmarking loop is not misleading anyone about direction, only
about the browser's absolute speed.

**How loaded this box was:** `load average: 13.27` on 4 cores while these ran,
with at least one other agent building. The same module measured 8.81 MIPS and
33.73 MIPS in two runs twenty minutes apart. Absolute browser MIPS from this
session are worth nothing; only the paired and interleaved comparisons are.

### Verification of this pass

`./build.sh` works; `web/baomulator.wasm` is now `e1a35a8e`, 121,679 bytes, and
a second build into an independent `CARGO_TARGET_DIR` produced the identical
md5. `cargo test` and `cargo test --release`: **23 passed / 0 failed** each (23,
not 26 — this worktree is based on `58b468e`; the extra tests live on a later
branch, and no Rust source was touched here). Differential test: **8000 cases,
0 mismatches**. Golden: `boot_test 3000000000` →
**`1550bd17ceb9d6815fa4df7372c06ca8`**, unchanged. `web/selfcheck.html` in
headless Firefox reached "Xous Loader", "Setting up heap" and "Kernel signature
check by key @ 2/2(beta) pq beta OK" in 30 s with the new `main.js`.
## 2026-08-08 — EXACT INTERRUPT-SAMPLING MEMO (agent-IRQ)

**Landed 1.084x on the golden 3e9 workload** (paired-concurrent user CPU, 3
reps: 1.094 / 1.083 / 1.084), golden-identical — the benchmark itself printed
md5 `1550bd17ceb9d6815fa4df7372c06ca8` for *both* variants on every rep.

**More important than the number: the handover that produced this lane was
wrong, and the correction is measured.** The previous entry said "Tier B's
1.85x comes almost entirely from calling `mip_ext()` -> `Soc::irq_pending()` ->
`settle()` 64x less often". It does not. Making that call ~free recovers about
a twentieth of it. The rest is **the guest running different code on a shifted
timeline** — an artifact of the measurement, not headroom.

### The evidence, so nobody re-runs the wide-cadence experiment

Re-measured on today's tree (paired concurrent, user CPU, 1e9, 4 reps),
cadence 64 -> 4096 is **1.44-1.62x**, so the "headroom" looked real. Then, with
the exact memo in place, cadence 64 -> 4096 *still* measured **1.34-1.48x**.
Whatever that win is, it is not the cost of sampling.

`BAOSTATS=1` at 1e9 says what it actually is:

| | blocks | builds | code_inval | irq recomputes |
|---|---|---|---|---|
| cadence 64, master | 79.99 M | 694 k | 1608 | — |
| cadence 64, this work | 72.58 M | 197 k | 1600 | 684 k of 15.6 M samples |
| cadence 4096, this work | 49.32 M | 77 k | 890 | 15.9 k of 244 k samples |

With block *resumption* landed (below), a sampling window no longer truncates
blocks at all — cadence 4096 resumes only 154 k times in 1e9 instructions, so
the block-entry counts are now measuring the same thing. They still differ by
**23 M entries per 1e9 instructions** (13.8 vs 20.3 instructions per entry), and
`code_inval` still differs 1600 vs 890. Block length and code-invalidation rate
are properties of *the guest's own control flow*: at a 4096-instruction window
the guest takes its device interrupts much later, spends proportionally less
time in short-block handler/scheduler code, and demand-pages less. It is
executing cheaper instructions, not the same instructions faster.

**So `BAOFAST` / Tier B is not an upper bound on any exact optimisation.** Treat
a "speedup" from widening the window as a workload change until proven
otherwise; the honest ceiling for this lane was ~5-9%, and that is what landed.

### What landed

- **`Soc::irq_pending` is memoized, exactly.** `irq_cache` + `irq_dirty` +
  `irq_deadline`. A sample that hits the memo skips both the `settle` (five
  device ticks and the cross-device `sync`) and the 20-IRQARRAY scan, which is
  what made the cadence expensive: it touched a cache line in nearly every
  peripheral 47 M times over the boot. **96.9 % of samples hit** (1.44 M
  recomputes out of ~46.9 M at 3e9).

  Exactness rests on enumerating what can move the aggregate:
  * any access through the SoC's bus entry points, and host-side injection —
    `read8/16/32`, `write8/16/32`, `owc_read/write`, `load_bytes` all call
    `irq_invalidate`, and so do `emu_set_button` / `emu_set_pin`, which reach
    around the bus into the device models;
  * the passage of time — and of everything `settle` advances, only TICKTIMER
    (ms alarm) and TIMER0 (countdown) have an interrupt output at all, and both
    can only ever *set* their pending bit. SUSRES and D11CTIME move counters
    only, BIO has no interrupt output, MAILBOX's `tick` is empty, and the
    `sync` wires (DKPC edge -> AO_SYSCTRL -> IRQARRAY2 line 14, IOX -> OLED,
    SPIM chip-selects) are driven by MMIO and host input, never by time. So
    those two devices each report `irq_change_dt()` — the earliest further
    nanosecond at which their own line could move — and the memo is valid until
    the earlier of the two.

  Skipping the `settle` with the recompute is exact for the same reason
  batching `tick` is: nothing observes device state in between, and every
  observation point settles first.

- **`Cpu::run_slice` resumes inside a cut block** (`resume_pc/_i/_end/_gen`).
  A 64-instruction sampling window ends mid-block far more often than not, and
  the old code then looked the block up *by the physical address of its middle*,
  missed, and **built a second block covering the tail**. Suffix blocks were
  3.5x the block builds (694 k -> 197 k per 1e9) and 7.4 M extra block entries.
  Pure caching, no state change; guarded by `pc`, `code_gen`, and cleared in
  `flush_tlb` (the saved position is keyed on a *virtual* pc, so it only means
  anything while the mapping that produced it stands). Worth ~1.7 % on its own.

### Tests that discriminate (all confirmed to fail when their guard is broken)

`tests/irq_memo.rs` drives two identical `Machine`s through the same script,
one sampling through the memo and one calling `irq_invalidate()` first — which
defeats the memo and is therefore the un-memoized reference — and asserts they
never disagree, sample for sample.

* `ticktimer_alarm_not_missed`, `ticktimer_alarm_rearmed_mid_flight`,
  `timer0_countdown_not_missed`: fail with the deadline slipped by 100 us; the
  re-arming one catches a **1 ns** slip. (A slip smaller than one sampling
  window is genuinely unobservable, which is why the other two do not.)
* `keypress_wakes_through_memo`: the wake-on-keypress case. Idles 1000 samples
  so the memo settles into "nothing can change", then injects the press the way
  `emu_set_button` does. Fails outright if `irq_invalidate` is a no-op.
* `ev_pending_clear_visible_through_memo`: a memo refreshed only on the rising
  edge would keep reporting a dead interrupt.
* `tests/button_irq.rs` now drives IRQARRAY2/AO_SYSCTRL/DKPC **through the bus**
  instead of poking the device models, which is both more faithful to what the
  driver does and self-invalidating; the two remaining direct `key_event` calls
  carry an explicit `irq_invalidate()` with a comment, mirroring the API.
* `cpu_smoke::run_slice_resumes_mid_block_exactly` chops the same program at
  every window from 1 to 17 instructions and compares pc/instret/registers and
  the virtual clock against a plain `step` loop. Fails on a one-off resume
  index.

### Measurement

Two methods, because the box drifts >2x within a rep:

* **paired concurrent, user CPU** (the right method here — the two variants'
  working sets are within a few hundred bytes of each other):
  3e9, 3 reps: **1.094 / 1.083 / 1.084**. 1e9, 8 reps: median **1.047**
  (1.029-1.054, unusually tight).
* **alternating, user CPU**, 1e9, 6 reps: per-rep deltas +1.05/+0.07/+1.07/
  +1.01/+1.11 s on ~12 s, i.e. ~1.09x. Its *min-per-variant* statistic says
  0.88x, purely because rep 1's base run landed in a fast host window — a live
  demonstration of the pathology already recorded two entries above. Do not use
  min-of-alternating on this box.

The ratio is larger at 3e9 (1.084) than at 1e9 (1.047), which fits the
mechanism: later in the boot the working set is bigger, so *not* touching a
cache line in 25 peripherals every 64 instructions is worth more.

### Tried, or considered and costed out

- **Widening the sampling window exactly** (run past a 64-boundary whenever the
  memo proves `mip_ext` cannot have changed) is possible — the memo already
  gives the stability predicate, and the slice is 64-aligned so a clamp to
  `(n + 63) & !63` would keep the sampling instants identical. It was **not**
  built: after the memo, the residual per-sample overhead is the `emu_run`
  iteration, `mip_ext`'s two CSR loads, the `run_slice` call and one `'outer`
  iteration — order 10-20 ns of a ~35 ns saving already taken, so ~1-2 % — and
  buying it needs a stability test on every bus-touching op (24 % of
  instructions). It would very likely cost more than it returns.
- The `stat_blocks` counter no longer counts a resumption as a block entry, so
  "instructions per block entry" now means what it says. Comparisons with the
  12.6 figure in the previous entry are apples-to-oranges.

## 2026-08-09 — PORTING agent-DATA ONTO THE BLOCK ENGINE (agent-PORT)

agent-DATA won 1.10-1.18x with six optimizations, measured on the **old
per-instruction interpreter**. Its branch (`worktree-agent-a27968e2d030f74de`,
six commits on top of `313fc28`) does not merge — 31 conflicts across 4 files —
so the ideas were re-applied one at a time and **re-measured on today's tree**.

**Landed 1.058x at 3e9 / 1.071x at 1e9 from three of the six. The other three
measure at or below the noise floor and were dropped.** Golden md5
`1550bd17ceb9d6815fa4df7372c06ca8` unchanged throughout.

### The headline: the block engine already collected most of that win

Every dropped optimization targets work the decoded-block engine deleted —
per-instruction fetch, decode, dispatch, and the state those touched. Every
kept one is on the **data path** (`load`/`store` -> `translate`) or on **block
entry**, neither of which the block engine changed. That is the whole pattern,
and it is worth remembering before porting any other pre-block-engine perf work.

| # | agent-DATA's idea | its old win | measured now | verdict |
|---|---|---|---|---|
| 1 | contiguous memory arena (`Machine::mem`) | part of its 1.10-1.18x | **0.993x** @3e9, 0.994x @1e9 | dropped |
| 2 | hot CSRs out of the 16 KiB array + `Cpu` layout | " | **1.000x** @3e9, 1.008x @1e9 | dropped |
| 3 | narrow `Trap` to one u32 | " | **0.994x** @3e9, 0.997x @1e9 | dropped |
| 4 | bare-mode (translation-off) page cache | " | **1.015x** @3e9, 1.016x @1e9 | **kept** |
| 5 | inline `translate`'s hits, walk out of line | 1.01x | **1.030x** @3e9, 1.042x @1e9 | **kept** |
| 6 | one-word fetch tag (`fc_tag`) | 1.04x | **1.026x** @3e9, 1.027x @1e9 | **kept** |
| | combined (4+5+6) | | **1.058x** @3e9, 1.071x @1e9 | |

### Measurement method, and the control that makes the table readable

Paired concurrent, comparing **user CPU**, base and opt launched side by side —
the method PROGRESS_LOG already settles on, and the right one here because
every variant's working set is within a few hundred bytes of the base's.
5 reps at 1e9 and 4-5 reps at 3e9 for each row.

**The control matters more than any single row: the base binary measured
against a byte-identical copy of itself gives 1.005x at 1e9 (0.983-1.019, 5
pairs) and 1.000x at 3e9 (0.996-1.010, 4 pairs).** That is the noise floor, and
it is what turns "0.994x" from a puzzling result into a clear one. **Run the A/A
control before believing a sub-2% number on this box** — it costs one extra
benchmark and it is the difference between reporting a wash and reporting a
regression. The three dropped rows sit at or just below the floor; the three
kept rows sit clearly above it, every individual rep included.

The CSR-layout row also got the second method the brief asked for (alternating,
user CPU, 6 reps at 1e9): median per-rep ratio **0.976x**, agreeing with the
paired result. Its min-per-variant statistic says 0.766x purely because rep 1's
base run landed in a fast host window — the pathology recorded two entries
above, reproduced exactly.

### What landed

- **`2b32adb` -> bare-mode page cache.** 16-entry direct-mapped, keyed on the
  physical page number, consulted in `translate`'s `!use_vm` branch. Needs no
  invalidation condition — the physical map is fixed after `Machine::new` —
  and is cleared in `flush_tlb` only so a cached host page cannot outlive its
  `Machine`. agent-DATA's instrumentation of the full boot still stands: 15.9%
  of translations run bare (every M-mode trap handler, and the whole loader),
  99.2% hit rate at 16 entries against 81.4% at one. **This is not the L0
  micro-TLB, which two agents independently measured as dead.**
- **`81b9911` -> `#[inline(always)] translate` + `#[inline(never)]
  translate_walk`.** This ports *better* than it measured originally (1.01x ->
  1.030x) for the same reason the others port worse: on the old interpreter
  `translate`'s call overhead was diluted by a per-instruction fetch, decode and
  dispatch chain that no longer exists. It is now a much larger share of what is
  left.
- **`c1dfd94`'s fetch-tag half -> `fc_tag: u64` = satp:page:prv.** One load and
  compare instead of four, and one store to invalidate. **The handover
  predicted this one was obsolete** on the grounds that block execution bypasses
  the fetch path. It is not: `fetch_page` runs on every block entry, and one of
  the four compares it replaced was a load out of the 16 KiB `csr` array. Kept
  the tag, dropped the `HotCsr` reorder that shared the commit.

### What was dropped, and why the mechanism stopped paying

- **The arena (`cf4918f`).** Motivation was that a hot access chased
  `regions[i].data`'s own ptr and len — four dependent loads before a guest
  byte. Fully implemented (bus.rs + soc.rs `MemView` + cpu.rs, with the UDMA
  `dma_lo`/`dma_hi` tracking and the clock-in-`Soc` change both preserved) and
  measured at **0.993x**: the indirection it removes is permanently L1-resident,
  and the `slot & PAGE_OFF` mask it adds to every access costs about as much.
  By far the most invasive of the six and the only one touching three files.
- **Hot CSRs + `Cpu` layout (`8d119f4`).** `satp` and `mstatus` are the only
  CSRs the hot path reads, and only ~3 lines of the 16 KiB array are ever
  touched, so they never leave L1. Re-measured a second time **in combination
  with the three keepers** (in case the inlined `translate` and `fc_tag_for`
  changed the picture): **1.000x at 3e9**. Dropped twice.
- **Narrow `Trap` (`6bbe3b0`).** The ABI change is real — `exec_op` shrank from
  0x1a2a to 0x196e bytes, i.e. the `sret` store/reload pairs are gone — but at
  ~45 cycles per emulated instruction, one store-to-load-forwarded stack slot is
  not measurable. Also re-tested in combination with the keepers: **0.994x**.

### Also landed

`src/bin/prof.rs` (from `cf4918f`, unchanged): self-sampling profiler, SIGPROF +
ITIMER_PROF with RIP out of the ucontext. `perf` is refused here
(`perf_event_paranoid=4`) and gdb cannot attach (`ptrace_scope=1`), so this is
the only way to see where the interpreter's time goes. It was referenced as
"already in the tree" and was not.

### Verification of this pass

- `boot_test 3000000000` md5 `1550bd17ceb9d6815fa4df7372c06ca8` — verified after
  every one of the three landed commits, and by the benchmark harness itself on
  all 14 of its 3e9 runs.
- `cargo test` and `cargo test --release`: 32 passed, 0 failed.
- `python3 tools/rv32diff.py | difftest`: 8000 cases, 0 mismatches.
- `./check_boot.sh`: all 9 milestones PASS, no `panicked`, and
  `web/baomulator.wasm` matches a fresh build (rebuilt and committed).
- `cargo build --release --target wasm32-unknown-unknown`: clean.
## 2026-08-09 — agent-CAM: the camera retry phase measured, explained, and half-fixed

### 1. The retry phase costs 1.19e9 instructions / 13.7 s of emulated time

Measured with a new `src/bin/camprof.rs` (per-console-line insn + emulated-time
stamps, pc-ring histogram, per-ASID attribution), pressing Center at 3.5e9:

```
[  3500000000 insn /  132.31 s ] >>> PRESS Center
[  3872200000 insn /  136.32 s ] warmed up decoder with Ver1
[  3875800000 insn /  136.38 s ] Camera pid 0, mid 0            (main.rs:534)
[  3912600000 insn /  137.15 s ] 320x240 resolution setup ...   (main.rs:541)
[  4163400000 insn /  139.66 s ] WARN Retrying camera start-up sequence 1/3
[  4425200000 insn /  142.94 s ] WARN Retrying camera start-up sequence 2/3
[  4687200000 insn /  146.01 s ] WARN Retrying camera start-up sequence 3/3
[  4687400000 insn /  146.02 s ] ERR  Couldn't start camera, rebooting whole system
[  4690800000 insn /  146.03 s ] [emu] SYSCTRL reset requested (ignored)
```

- press -> give-up: **1,187,400,000 insns / 13.71 s emulated**.
- That is **~40% of a whole boot** (the settled UI is reached at ~3.0e9), and
  25% of the 4.69e9 run needed to observe it.
- Per attempt: ~259 M insns / 3.08 s, of which the *frame wait* alone is
  **250.8 M insns / 2.51 s** (the window from `320x240 resolution setup` to
  `Retrying ... N/3`). Camera register set-up (read_id + `init()` + slicing) is
  only 36.8 M insns / 0.77 s of that; the boot-time init at main.rs:355 is
  10.6 M / 0.48 s.

**NEW: the firmware wants to reboot.** After 3/3 it prints
`Couldn't start camera, rebooting whole system` (main.rs:591) and hits SYSCTRL
reset, which the emulator logs and ignores. So the "dead-end screen" is really
"the badge tried to reboot and we swallowed it".

### 2. WHY it is slow: bao_video busy-polls `Ticktimer::elapsed_ms()`

`src/bin/camsys.rs` samples the per-ASID last-user-pc and the last U-mode ecall
args (`emu_lastpc_enable` / `emu_lastcall_get`) across the wait window:

```
window 3915200000 -> 4166100000 insn (2.509 s)
  asid  11  pc 0x00089680   4697     <- bao_video (PID 11)
  asid   4  pc 0x00032fc0   4867     <- xous-ticktimer (PID 4)
  asid   4  pc 0x00031cc0   4415
  asid  11  a0=16 a1=5 a2=5 a3=0   5001   SendMessage(cid 5, BlockingScalar, op 0)
  asid   4  a0=41                  4985   ReplyAndReceiveNext
```

`a2=5` is `Message::BlockingScalar`, `a3=0` is ticktimer `Opcode::ElapsedMs`.
So the loop is **bao_video @ user pc ~0x0008_9680 (ASID 11) issuing a blocking
`elapsed_ms()` to the ticktimer server (ASID 4) as fast as the kernel can turn
the IPC round trip around**, for ~2.5 s, three times. CPU split over the window:
bao_video 51%, ticktimer 44%, swapper 4%, hal-service 1%; the hot pcs are all
kernel IPC/scheduling (0xffd13170/80, 0xffd043xx, 0xffd066xx). `emu_run`
reported **asleep=0 for all 4076 slices** — the system never idles, so this is a
hard busy-wait timeout, not a `sleep_ms` chain and not a UDMA spin.

It is a *firmware* timeout, not an emulator bug: the loop is waiting for a
camera frame that our unmodelled SoC can never deliver. Any fix has to come
from modelling the frame path, not from tuning the emulator.

### 3. FIXED: the identity registers now answer (`Camera pid 2155, mid 78`)

`src/bus/devices/udma_i2c.rs` + `Soc::i2c_exec` now walk the uDMA I2C command
stream instead of ignoring it. Command word opcodes (top nibble, from
bao1x-hal `I2cCmd::into()`): 0=START 1=WAIT_EVENT 2=STOP 4=RD_ACK 6=RD_NACK
7=WRITE_BYTE(imm) 8=WRITE(from TX) 9=EOT A=WAIT C=REPEAT E=CONFIG. The first
WRITE_BYTE after a START is `dev << 1 | read`; the next is the register pointer.
RD_ACK/RD_NACK deposit a byte in the armed RX buffer, WRITE consumes one from
the TX buffer.

Gotcha that made this non-obvious: the driver arms RX **before** the command
stream, and our `complete()` clears SADDR/SIZE on arm (drivers poll SADDR==0),
so by the time the command stream lands the RX descriptor is gone. `complete()`
now latches the descriptors aside for `i2c_exec`.

Only **device 0x3C** (`GC2145_DEV`, baosec is GC2145 not OV2640, on
`I2cChannel::Channel0` = 0x5010_9000) answers; every other address still leaves
RX untouched exactly as before, so the accelerometer/PMIC paths are unchanged.
The camera has a 256-byte register file seeded with PIDH/PIDL = 0x21/0x55 and
I2C_ID = 0x78, and it remembers writes (init() does a read-modify-write of
OUTPUT_FMT 0x84). KAT: `tests/camera_i2c.rs` (3 tests).

**Golden moved, legitimately.** `boot_test 3000000000` md5
`1550bd17ceb9d6815fa4df7372c06ca8` -> `20dea3a9d707e0f50b7e622a933a8fcb`. The
only console difference in 485 lines is line 352:

```
- INFO:bao_video: Camera pid 0, mid 0     (services/bao-video/src/main.rs:355)
+ INFO:bao_video: Camera pid 2155, mid 78 (services/bao-video/src/main.rs:355)
```

(plus the trailing register dump, which is just where the 3e9th instruction
lands). 0x2155/0x78 are exactly the values `read_id` documents.

### 4. NEXT BLOCKER: the uDMA camera port at 0x5010_f000 does not exist

With a camera that identifies, bao_video gets *no further*: still 3 retries,
still `Couldn't start camera`, byte-for-byte the same instruction counts. The
pid check is not the retry condition — the frame is.

What is missing, precisely:

- **0x5010_f000 `udma_camera` is not in the memory map at all** — not even a
  stub, so reads return 0 and writes are dropped. Needs RX_SADDR/RX_SIZE/RX_CFG
  plus CAM_CFG_GLOB (bit31 GLOB_EN, bit30 SOF_SYNC, bit7 FRAMESLICE_EN,
  bits10:8 FORMAT), CAM_CFG_LL/UR/SIZE/FILTER, CAM_VSYNC_POLARITY.
- **`capture_async()`** sets CFG_GLOB_EN then arms Rx with
  `rx_buf_phys::<u16>()[..rows*cols]`, `CFG_EN | CFG_SIZE_16`.
- **Frame buffer**: `CAM_IFRAM_ADDR` = IFRAM1 top minus 30 pages =
  **0x5002_2000**, 30 pages = 122,880 B = 256x240 x u16 — exactly the sliced
  frame. IFRAM1 is already a plain RAM region in our map, so DMA writes work.
- **Completion IRQ**: irqarray8 (0xe001_6000 = `soc.irqarray[18]`) line 8
  `EV_STATUS_CAM_RX`; bao_video enables it and its handler sends
  `GfxOpcode::CamIrq` to itself. `IrqArray::set_line` already exists.
- **Pixel order**: bao_video reads the fb as `&[u32]` and takes
  `(u32src >> 8) & 0xff` and `(u32src >> 24) & 0xff` as the two luma samples,
  i.e. bytes 1 and 3 of each little-endian word -> the byte order in IFRAM is
  **UYVY**: luma goes in the odd byte offsets.

Scoped estimate: the register block + DMA fill + IRQ wire is a small device
file (~150-250 lines, on the scale of `udma_adc.rs`/`spim.rs`) and would end
the retry loop and the reboot. Making `MiddleScan` actually *decode* needs a
real QR bitmap in the luma plane — cheapest is a pre-rendered version-1 QR
blitted at ~10 px/module, plus an `emu_set_camera_frame` ABI so web/main.js can
push a canvas/webcam frame. Frame pacing should be tick-driven (~33 ms/frame),
not instant, or the QR search loop will run unbounded. Deliberately NOT built
here — it is a new subsystem, not a bug fix.


## 2026-08-09 — agent-CAMWEB: host webcam -> emulated sensor (browser side)

The browser half of camera support. `web/camera.js` turns whatever the user
picks — the host webcam, a dropped/selected image, or the built-in QR target —
into UYVY frames at the sensor's 320x240 and pushes them over the ABI agreed
with agent-CAMDEV:

    emu_camera_frame(e, data: *const u8, w, h) -> bool    w*h*2 bytes, UYVY
    emu_camera_active(e) -> bool                          guest is capturing

Both are **feature-detected**. A build without them still loads the page; the
panel says "this emulator build has no emu_camera_frame export" and the frames
are converted and dropped.

Decisions worth keeping:

- **Luma is the whole job.** `Y = (77R + 150G + 29B) >> 8`, full 0..255 range
  (not the 16..235 studio swing) because the guest thresholds the image looking
  for QR modules. Chroma is written as a constant 0x80: bao_video reads only
  bytes 1 and 3 of each UYVY word, so real U/V would be arithmetic nothing can
  observe.
- **Convert in JS memory, then one `.set()` into linear memory.** Converting
  straight into the wasm heap is wrong twice: `emu_alloc` promises no alignment
  (the Uint32Array fast path may not be constructible there), and `emu_run` can
  grow memory, which *detaches* every view taken before the growth. The push
  path therefore takes a fresh `Uint8Array` view every frame. There is a
  regression test for exactly this (`memory.grow` between two frames).
- **One buffer, allocated once** (153,600 B) and reused; freed on stop.
- **Pacing is off the guest**, on its own ~30 fps timer: `emu_camera_active()`
  is polled and nothing is captured while it is false, so `emu_run` never waits
  on a frame and an idle badge costs no `getImageData`.
- **Webcam is opt-in** — `getUserMedia` is never called on page load. Denied /
  no-device / in-use are distinguished, and so is the one that actually bites:
  `getUserMedia` does not exist at all on an insecure origin. `http://localhost`
  and `127.0.0.1` are secure contexts, **a LAN IP is not**, so serving the page
  to another machine kills the webcam button. The panel says so on the page.
- **Still/file fallback + `web/qr-test.png`** (a real version-1 QR, 320x240,
  generated once with segno) so the path is demonstrable with no hardware.

`web/camtest.html` + `tools/wasmbench.py --fake-webcam --page camtest.html`
drives all of it in a real browser: conversion vectors, buffer reuse, the
`emu_camera_active` gate, the byte-exact copy into linear memory, a synthetic
webcam, and finally the real module (`?wasm=` selects it) — which currently
reports SKIP for the camera exports and asserts the page degrades instead. A
throwaway build with stubbed camera exports (built outside the repo) took it to
25/25 with the luma checksum verified on the wasm side, so the JS is known-good
against the real extern "C" ABI, not just a mock.
## 2026-08-09 — agent-CAMDEV: the camera frame path, end to end

### 1. The retry condition was the *frame*, not any register

`Retrying camera start-up sequence N/3` does not appear in any source checkout
we have (the shipped bao-video is ahead of all of them), so it had to be
inferred from behaviour. It is **not** a register read-back check and not the
`udma_busy()` spin: at `0x5010_f000` every read already returned 0, so
`SADDR != 0` was false immediately and `capture_await()` fell straight through.
What bao-video actually waits ~2.5 s for is the **CAM_RX interrupt** — its
handler posts `GfxOpcode::CamIrq` to itself, and the main loop only re-arms
`capture_async()` from there. No interrupt, no frame, no progress; three
timeouts and it asks SYSCTRL for a reboot.

So the fix is exactly one thing: something must DMA a frame into IFRAM and
raise IRQARRAY8 line 8. Everything else (identity registers, slicing geometry)
was already enough.

### 2. `src/bus/devices/udma_cam.rs` — the capture port

Register offsets straight out of `research/bao1x-utra.rs`
(`utra::udma_camera`, word index × 4): RX_SADDR 0x00, RX_SIZE 0x04,
RX_CFG 0x08, CAM_CFG_GLOB 0x20, CAM_CFG_LL 0x24, CAM_CFG_UR 0x28,
CAM_CFG_SIZE 0x2c, CAM_CFG_FILTER 0x30, CAM_VSYNC_POLARITY 0x34.

- **Arming.** `capture_async()` sets CFG_GLOB_EN (bit 31) then writes SADDR =
  `0x5002_2000`, SIZE = `rows*cols*2`, CFG = `CFG_EN | CFG_SIZE_16`. The write
  of RX_CFG with EN latches a frame deadline of `now + 33 ms` **off the virtual
  clock**. Both GLOB_EN and a non-zero SIZE are required, so merely configuring
  the port does nothing.
- **Completion.** `udma_busy()` is `SADDR != 0`, so delivery zeroes SADDR/SIZE
  and clears CFG_EN. `CFG_CLEAR` (bit 6 in the RTL, *not* bit 5 as the docs
  say) aborts an armed capture.
- **Geometry.** With FRAMESLICE_EN the width is `CFG_UR.x + 1 - CFG_LL.x` = 256;
  without it, `CFG_SIZE >> 16` + 1 = 320. Height is `RX_SIZE/2 / width`.
- **Pixels.** UYVY: chroma at even byte offsets, luma at odd — the order
  bao-video's `(w >> 8) & 0xff` / `(w >> 24) & 0xff` reads out of `&[u32]`.
- **IRQ.** `soc.irqarray[18]` (IRQARRAY8 @ 0xe001_6000) line 8, **pulsed**
  high-then-low. IRQARRAY resets to all-edge (EV_EDGE_TRIGGERED = 0xffff) and
  bao-video never reprograms it, so a held-high line would re-latch EV_PENDING
  immediately after the handler's write-1-clear and storm.

**Where the frame is delivered from.** `Soc::write32` owns the memory regions
but the guest polls with *reads*, so the transfer cannot hang off a write.
`Machine::irq_pending()` calls `cam_service()` instead: it is the one thing the
run loop already samples on a fixed cadence (every 64 instructions) *and* the
point where the resulting interrupt is noticed. When nothing is armed the
deadline is `u64::MAX`, so the cost is two loads and a compare and the timeline
of a boot that never touches the camera is bit-identical — which is why the
golden md5 is unchanged.

### 3. The built-in image is a real QR code, generated not pasted

`src/bus/devices/cam_pattern.rs` encodes a version-1, EC level L, byte-mode
symbol (`test://baomulator` — exactly the 17-byte capacity) and renders it at
8 px/module with a 4-module quiet zone. Deterministic, no webcam, no blob.

Two things about this were only discoverable by running the firmware:

- **bao-video needs *exactly three* finder candidates.** Its `qr::find_finders`
  scans rows then columns for a 1:1:3:1:1 run and intersects them; a data
  region that grows a fourth crossing gives `candidates.len() == 4` and the
  decoder is never called — completely silently, because everything in that
  path is `log::debug!` or drawn on the OLED. `tests/camera_frame.rs` now ports
  that search as an oracle so this is a millisecond test, not a 4e9-instruction
  boot.
- **Transposed format-info placement fails as `DataEcc`, not as a format
  error.** The 30 format cells are symmetric about the main diagonal, so
  writing `(8, i)` where the spec wants `(i, 8)` reserves the *same* cells,
  leaves the data layout identical, and still detects and still resolves a
  grid — the decoder just reads the wrong mask and then fails Reed-Solomon.
  bao-video reports that as a bare `INFO:bao_video: DataEcc`, which was the
  only clue. `format_cells()` is now the single source of truth for both the
  reservation and the write-back.

The RS parity was checked against the spec: the degree-7 generator comes out as
α^{87,229,146,149,238,102,21}, which is ISO/IEC 18004 Annex A verbatim.

### 4. The host ABI (agreed with agent-CAMWEB)

```rust
bool     emu_camera_frame(Emulator*, const u8 *data, u32 w, u32 h); // UYVY
bool     emu_camera_active(Emulator*);
u64      emu_camera_frames(Emulator*);   // instrumentation
void     emu_camera_clear(Emulator*);    // back to the built-in image
```

Pushes are asynchronous and decoupled from capture: the model latches the most
recent frame and nearest-neighbour rescales it to whatever the guest has
configured, so the host can push its webcam's native size at its own rate.
`emu_camera_active` stays true across the gap between a frame completing and
bao-video re-arming (500 ms grace) so it does not flap at 30 Hz.

### 5. Harness

`src/bin/camshot.rs`: boots, presses Center, optionally pushes a PGM through
`emu_camera_frame`, and reports frames DMA'd, the `emu_camera_active`
transitions, and the camera console milestones. Exits non-zero if no frame was
delivered or the retry/reboot path was entered, so it is usable as a gate.
`--out DIR` writes the luma plane the guest actually received as a PGM.

### 6. Result: the badge scans the QR and the vault consumes it

`camshot 3.5G 5.5G`, no webcam, built-in image only:

```
[  3500000000 insn / 132289590 us] >>> PRESS Center
[  3872200000 insn / 136302919 us] INFO:bao_video: warmed up decoder with Ver1
[  3875800000 insn / 136359000 us] INFO:bao_video: Camera pid 2155, mid 78
[  3912600000 insn / 137126964 us] INFO:bao_video: 320x240 resolution setup with 256x240 slicing
[  3913400000 insn / 137134964 us] emu_camera_active -> true
[  3982400000 insn / 137824964 us] emu_camera_active -> false
[  4262000000 insn / 140620964 us] INFO:bao_video: _|TT|_test://baomulator,_|TE|_
[  4297000000 insn / 140970964 us] INFO:dc34_vault::actions: QR code metadata:
                                     MetaData { version: Version(1), ecc_level: 1, mask: 3 }
[  4301200000 insn / 141012964 us] INFO:dc34_vault::actions: got qr data: test://baomulator,
                                     mode: FactoryTest
[  4362600000 insn / 141718813 us] INFO:dc34_vault: mode: FactoryTest, s: test://baomulator
```

`rqrr` reports back exactly what was encoded — version 1, ECC level L, mask 3 —
and **2 frames** were enough: it decoded on the second. No
`Retrying camera start-up sequence`, no `Couldn't start camera`, no SYSCTRL
reset. The 1.19e9-instruction / 13.7 s dead end is now a 349 M-instruction /
3.5 s scan (measured from `320x240 resolution setup` to the decode), and
`MiddleScan` — the terminal state of the walkthrough — is reachable.

### 7. Verification

- `boot_test 3000000000` md5 **`20dea3a9d707e0f50b7e622a933a8fcb`**, unchanged.
  Expected: `cam_due()` is `now >= u64::MAX` until the guest arms a capture, so
  a boot that never presses Center is bit-identical.
- `cargo test` / `cargo test --release`: 35 -> 51 passed, 0 failed (16 new in
  `tests/camera_frame.rs`).
- `python3 tools/rv32diff.py | difftest`: 8000 cases, 0 mismatches.
- `cargo build --release --target wasm32-unknown-unknown`: clean;
  `web/baomulator.wasm` rebuilt and committed.
- `camshot` exits 0.

### 8. Still open

- **Chroma is synthetic.** `emu_camera_frame` takes real UYVY and the model
  keeps both planes, but the built-in image writes a flat 0x80 chroma. Nothing
  in bao-video looks at it; a colour preview would need real U/V.
- **No frame drop / continuous mode.** `CFG_CONTINUOUS` and CFG_GLOB's
  FRAMEDROP fields are stored and ignored; the driver never uses them.
- **The 33 ms cadence is a constant**, not derived from the PWM MCLK the
  firmware starts for the sensor. If a future firmware paces itself off the
  real frame rate this will need to follow the clock.
- **`hal.set_preemption(false)`** around acquisition is still whatever the
  hal-service model does with it; it did not need to be modelled for this.

## 2026-08-09 — crash.txt: the QR crash is the FIRMWARE's, not ours

Reported as "using test_qr_code.png falls into a fatal runtime error". Diagnosed
from the user's `crash.txt`; no emulator defect involved.

```
INFO:dc34_vault: mode: GeneScan, s: 7F9 /E-XUZ 6G5CSFW-XP88A:VQ/86VXTZS3LPC6O3
thread 'main' (1) panicked at src/main.rs:637:98:
called `Option::unwrap()` on a `None` value
fatal runtime error: failed to initiate panic, error 5, aborting
PROGRAM HALT: CPU Exception on PID 13: Illegal instruction 0x00000000 at 0x00110ffe
```

**Chain, all of it guest-side:**
1. The payload is valid base45 and its decoded bytes carry `DC34_HEADER`, so
   dc34-vault `main.rs:624` takes the gene-exchange branch — this IS a DC34 gene
   QR, not a random one.
2. `main.rs:637` col 98 is `get_padded_gamete().unwrap()`. `config.rs:338`
   returns `None` when `gene_cache` is `None`, i.e. on a badge that has not
   generated its own gene. Unwrap on None -> panic.
3. `error 5` is the unwinder's `_URC_END_OF_STACK`: no handler found, so
   `abort()`.
4. `abort()` emits `unimp` = the all-zero word, which RISC-V defines as illegal.
   Our CPU trapped it correctly; the "Unrecognized exception" and "PROGRAM HALT"
   lines are the guest KERNEL's output, not the emulator's.

So every stage is faithful emulation of a firmware bug: dc34-vault unwraps a
config value that is unset until the user creates a gene.

**Why it never reproduced here:** my repros ran with the vault in
`VaultMode::FactoryTest` (all IOX inputs high -> `BadgeType::None` ->
`FactoryNew`), where `HandleQr` takes a different arm entirely. The user's badge
was in `GeneScan`. Two native runs and a full headless-browser run all decoded
the same image with zero panics — the mode, not the image, was the missing
ingredient. **Lesson: "same input" is not the same test if the guest is in a
different state; reproduce the STATE, not just the stimulus.**

Second latent panic one line up, not hit here: `main.rs:624` slices
`data[..DC34_HEADER.len()]` before checking `data.len()`, so a short base45
payload panics on the slice instead.

Nothing to fix on our side. Documented in USAGE.md with the workaround (create a
gene first). The three camera defects found while chasing this — the "cover"
crop that mangled QR codes, the `.min()` precedence bug and the `w*h*2` overflow
— were real and are fixed in d5995a1.

## 2026-08-09 — badge type straps: the way out of the factory-test walkthrough

The badge boots into `VaultMode::FactoryTest` — the self-test walkthrough, not
the normal UI — because dc34-vault's `read_badgetype_pins()` (config.rs:510)
samples `SAO_GPIO[..3] = [(PC,5), (PC,6), (PC,14)]` and builds `bits |= 1 << i`
for each pin reading HIGH. Our IOX models every external input as pulled high,
so an unstrapped badge reads `0b111 = 7 = None`, which gives
`AttachState::FactoryNew` and hence `FactoryTest`.

**Strapping any real type is the unlock.** Verified against the firmware with a
new `src/bin/badgetype.rs`, which drives pins pre-boot and prints what the vault
itself decides:

```
PC5 low  -> PC5=0 PC6=1 PC14=1 -> bits 6
  badge type measured: Goon,  stored type: None, attach_state: FirstMate
  initial mode: Idle
PC6 low  -> PC5=1 PC6=0 PC14=1 -> bits 5
  badge type measured: Human, stored type: None, attach_state: FirstMate
  initial mode: Idle
```

Both give **`attach_state: FirstMate` and `initial mode: Idle`** instead of
FactoryNew/FactoryTest. So this is what gets the badge past the walkthrough that
has blocked the UI since the camera work — no `MiddleScan`, no jog-press
sequence, straight to the vault's normal Idle screen.

### The mapping, since it is easy to get backwards

| BadgeType | code | PC5 | PC6 | PC14 |
|---|---|---|---|---|
| Uber | 0 | low | low | low |
| Other | 1 | HIGH | low | low |
| Community | 2 | low | HIGH | low |
| Village | 3 | HIGH | HIGH | low |
| CtfContest | 4 | low | low | HIGH |
| **Human** | **5** | **HIGH** | **low** | **HIGH** |
| **Goon** | **6** | **low** | **HIGH** | **HIGH** |
| None (default) | 7 | HIGH | HIGH | HIGH |

Bit *i* is `SAO_GPIO[i]`, and a pin reading **high sets** its bit — so a strap
is a pin pulled **low**. `emu_set_pin(E, 2, 5, false)` therefore selects **Goon**
(clearing bit 0 of 0b111 leaves 0b110 = 6), not Human; Human needs PC6 low.
This was requested as "the human pinout" with the PC5 command, and the firmware
disagreed with the name — recorded here because the off-by-one is not obvious
from the header.

### Where it is applied

`web/main.js`: `CONFIG.badgeType` (default `"Human"`), with
`CONFIG.badgeTypePins` / `badgeTypeCodes` alongside, applied by
`applyBadgeType()` immediately after the firmware is loaded and **before the
first instruction runs** — the vault samples these pins once and caches the
answer, so setting them later does nothing. `null` restores the floating pins
and the factory-test flow.

Deliberately NOT changed in `Iox::new()`: that would move the golden hash and
change every native harness at once. The straps are a host-side choice, the same
way VBUS and the camera frame are. `badgetype PORT,BIT,LEVEL ...` exercises any
combination natively.

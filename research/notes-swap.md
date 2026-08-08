# notes-swap.md — xous-swapper (PID 2) crash forensics

## 2026-08-08 — agent-SWAP: root cause = SPI-RAM 0x38 (quad write) was dropped

### Symptom (before)

```
PROGRAM HALT: CPU Exception on PID 2: Store page fault of 0xe7ff9ffc at 0x0002b8ae
[!] Terminating process with PID 2
PROGRAM HALT: CPU Exception on PID 13: Instruction page fault of 0xffd12dd0
[!] Terminating process with PID 13
```
→ `SERVER_NAME_VAULT2` never registers → dc34-console's power manager blocks
forever → no UI.

### Method

New harness `src/bin/swaptrace.rs`: single-steps from kernel handoff, and while
`satp.ASID == 2` records every `sp` change and every `ra` change. Detects
"handler entry" as `sp == SWAP_STACK_TOP_VADDR (0xE800_0000)` and stops the
moment `sp` leaves the two mapped stack pages (below `0xE7FF_E000`), then dumps
the mapped swap stack decoding any word that looks like a `&str` in the
swapper's rodata.

Address-space cheat sheet for the swapper (PID 2) image, needed to read
`tools/rvdis.py` output against `web/fw/xous.0.bin`:
* text  VA → PA: `PA = VA + 0x6009_0000` (text VA 0x1bca8..0x33a68)
* rodata VA → PA: `PA = VA + 0x6009_1000` (rodata VA 0x116a0..0x16bdc)
  (the 0x1000 delta is a VA-only alignment gap before .text)

### What the trace showed

* Exactly **one** handler entry, at post-handoff insn 1,412,701, which then ran
  **3.66 M instructions without ever returning** — not a nest of frames.
* The stack stayed shallow (≈0xe7fff5c0, 2.6 KB used) until the very last
  event, where **a single instruction dropped sp by 0x4f00 (20 KB)**:
  ```
  0x600b9cb6: c.addi16sp sp, -256       <- VA 0x29cb6, prologue
  0x600b9cc6: c.lui  a1, 0x5
  0x600b9cc8: addi   a1, a1, -256       <- a1 = 0x4f00, a CONSTANT
  0x600b9ccc: sub    sp, sp, a1         <- sp: 0xe7fff4c0 -> 0xe7ffa5c0
  0x600b9cd0/4: srli/slli               <- page-align down -> 0xe7ffa000
  ```
  A 20 KB frame can never fit the swapper's 8 KB private handler stack
  (loader/src/phase2.rs:282-290 maps exactly two pages below
  `SWAP_STACK_TOP_VADDR`), *even from a pristine `sp = 0xE800_0000`*. So this
  code path is simply never taken on real hardware — it is not a marginal
  overflow, it is an impossible one.
* Identifying the frame: the function calls `0x2b8ac`, which is
  `xous::connect("xous-log-server ")` (cached CID at 0x34b10, `ecall a0=17`
  Connect / result 7 = ConnectionID), then `TrySendMessage(cid, Scalar, id
  1000)`, then a 4096-byte `MutableBorrow` lookup against `"xous-name-server"`.
  That is the **Rust/Xous panic-reporting path**.
* The stack dump nailed it — the panic `&str` was live on the stack:
  ```
  0xe7fff664: 0x00012fe0  "Decryption error: swap image corrupted, the tag does not match the data;"
  ```
  = `services/xous-swapper/src/main.rs:560`, the `panic!()` after
  `TIMEOUT_RETRIES` (3) failures of `SwapHal::decrypt_swap_from`.
* Corroboration from the loop counts in the trace: the ~1370-insn AES block
  loop ran 1557 times ≈ 3 × 519 ≈ 3 × (256 CTR blocks + 256 POLYVAL blocks) —
  i.e. exactly three full 4 KiB AES-GCM-SIV decrypt attempts, all failing.
* No output appeared on the console because `DebugUart::putc` is a no-op unless
  the `debug-print-swapper` feature is on (services/xous-swapper/src/debug.rs).

So: **PID 2 was not blowing its stack because of stack pressure. It was
panicking on a swap decryption failure, and the panic reporter blew the stack.**

### Root cause in the emulator

`bao1x-hal::udma::spim::mem_ram_write()` (libs/bao1x-hal/src/udma/spim.rs:1353)
is the **only** write path anything ever uses for the swap backing store — both
the loader (`loader/src/platform/bao1x/swap.rs` `encrypt_swap_to`) and the
swapper (`services/xous-swapper/src/platform/bao1x/hw.rs` `encrypt_swap_to`).
It issues:

```
SpimCmd::SendCmd(mode, 8, 0x38)      // 0x38 = QPI quad write (APS6404-class PSRAM)
SpimCmd::TxData(... 3)               // 3 address bytes
SpimCmd::TxData(... chunk.len())     // data
```

`src/bus/devices/spi_flash.rs` `SpiRam::xfer()` decoded `0x38` as "enter QPI
mode" (the Xtx/Zetta encoding used by `mem_qpi_mode`) and **ignored the whole
transaction**. Every swap page and every 16-byte AES-GCM-SIV tag therefore read
back as zeros, so the first demand page-in from swap failed its tag check.

### Fix

`src/bus/devices/spi_flash.rs`, `SpiRam::xfer()`: decode `0x38` like `0x02`
(cmd + 3 address bytes + data). A bare `0x38` with no address (the
`mem_qpi_mode` use) is harmless: `cs_start()` resets the state machine before
any data can move.

```rust
0x38 => 1, // quad write (mem_ram_write) — cmd + 3 addr bytes + data
```

Regression pin: `tests/spiram_swap.rs` (3 tests) — 0x38-write/0xEB-read round
trip over a 4 KiB page + a MAC-area tag, dummy bytes must not advance the read
address counter, and plain 0x02/0x03 still work.

### Before / after evidence

Clean A/B: between the failing and passing `swaptrace` runs the only source
change in the tree was the `0x38` decode.

| | before | after |
|---|---|---|
| `swaptrace 8000000` | 1 handler entry, runs 3.66 M insns, `OVERFLOW at insn 5076984: sp=0xe7ffa5c0` | 15 handler entries, all return, `min_sp = 0xe7ffed00` (4.8 KB of 8 KB used), no overflow |
| `boot_test 2e9` | `PROGRAM HALT ... PID 2`, `Terminating PID 2`, `PROGRAM HALT ... PID 13`, `Terminating PID 13`; `fb: 0 lit pixels` | no halts, no terminations |
| PID 2 | dies before printing its banner | `INFO:xous_swapper: my PID is 2 (services/xous-swapper/src/main.rs:709)` |
| PID 13 | dies immediately | `dc34-vault PID is 13` → `logo` → `handlers` → `menus` → `pddb mount...` → `mounted!` → `Read config...` → `Fido2 service` → `_\|TT\|_FIDO.READY,_\|TE\|_` |
| framebuffer | `fb: 0 lit pixels` | `fb: 1157 lit pixels` (UI paints) |

`./check_boot.sh`: all 10 boot milestones PASS, `MISS: panicked` (i.e. no
panic), `cargo test` all green, differential test `8000 cases, 0 mismatches`.

### Notes / open items

* `SpiRam::data` is now genuinely populated after handoff (`src/bin/swapram.rs`
  reports ~1.16 MB of session-re-encrypted pages at offset 0 plus the MAC area
  at 0x7F8000), and it differs from the raw flash image as expected (the loader
  re-encrypts to a random session key).
* At 2e9 insns the CPU is in the swapper's software AES-GCM-SIV loop
  (pc=0x20d84, satp ASID 2). Swap traffic is now real, so a nontrivial slice of
  emulated time goes into page encrypt/decrypt. If wall-clock boot time becomes
  a problem, the Zkn AES scalar-crypto path is where to look.
* Harnesses added: `src/bin/swaptrace.rs` (swap-handler call-chain tracer,
  stops at swap-stack overflow and decodes rodata strings on the stack) and
  `src/bin/swapram.rs` (SPI-RAM occupancy check after handoff).
* Shared-file impact: the only non-test, non-harness change is
  `src/bus/devices/spi_flash.rs` (`SpiRam::xfer` command decode). `src/cpu.rs`
  and `src/bus/soc.rs` were **not** touched by this work.

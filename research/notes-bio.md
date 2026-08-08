# BIO / TRNG investigation notes (agent-BIO)

## 2026-08-08 — BIO SFR_CTRL strobe semantics fixed; "AvTrng stall" disproved

### 1. Fix applied: SFR_CTRL restart strobes are self-clearing

`src/bus/devices/bio.rs` treated the whole BIO host register block as
read-as-written, including SFR_CTRL. Per `research/bao1x-utra.rs`
(`bio_bdma`, register 0, mask `0xfff`):

| field                    | bits    | behaviour |
|--------------------------|---------|-----------|
| `SFR_CTRL_EN`            | [3:0]   | persistent core run-enable |
| `SFR_CTRL_RESTART`       | [7:4]   | one-shot strobe, reads back 0 |
| `SFR_CTRL_CLKDIV_RESTART`| [11:8]  | one-shot strobe, reads back 0 |

`bao1x-hal/src/bio_hw.rs` depends on that:

* `set_core_run_states` (~line 157) and `set_core_state` (~line 509) write
  `code | code<<4 | code<<8`, then spin `while (SFR_CTRL & 0xFF0) != 0` with a
  1000 / 100000-iteration timeout, then assert `SFR_CTRL == code`.
* `load_code` (~line 233) and `de_init_core` (~line 463) do a
  read-modify-write of SFR_CTRL — with sticky strobes they re-strobe every
  other core's restart on each write.

Fix: writes to offset 0 now latch only `val & 0xF`; bits [11:4] read back 0.
Comment block in `bio.rs` records the reasoning.

**Before/after (BIO access trace, `src/bin/biotrace.rs`):**

```
before:  W SFR_CTRL 0x111 ; R SFR_CTRL 0x111 x1000 (timeout) ; R SFR_CTRL 0x111 (check fails)
after :  W SFR_CTRL 0x111 ; R SFR_CTRL 0x1 x2               ; R SFR_CTRL 0x1   (check passes)
```

Effect on boot: `BioSharedState::init()` runs `set_core_run_states` 5x and
lightgenes runs `set_core_state` once, so the firmware previously burned
5 x 1000 + 100000 spin iterations. A/B boot runs off an identical source
snapshot (`boot_test 3000000000`) are byte-identical except virtual time
(72731 ms with the fix vs 72715 ms without — ~1.6M instructions of spin
removed) and one animation frame of the UI (2374 vs 2372 lit pixels).
**No milestone changes**: the fix is a faithfulness/perf fix, not an unblocker.

Note: the `Timeout on set_core_run_states` / `run-state check failed`
`crate::println!`s can never appear in the boot log — in the shipped `std`
build `bao1x_hal::debug::Uart::putc` is compiled to a no-op
(`#[cfg(not(feature = "debug-print"))]`, libs/bao1x-hal/src/debug.rs:101), so
those warnings were silently discarded. Do not use them as a signal.

### 2. The "hal-service AvTrng TRNG server stalls" diagnosis was wrong

The DC34 firmware **does not contain the avalanche-TRNG BIO driver at all**.

*String evidence* (`web/fw/xous.0.bin`, plain `grep -a`; control strings such
as `keyboard listener`, `couldn't connect to BIO server`, `lightgenes`,
`Timeout on set_core_run_states` are all present, so .rodata is readable):

| string | source | present |
|---|---|---|
| `Avalanche` / `valanche` | `AvTrng::resource_spec()` claimer | **no** |
| `Didn't get FIFO0 handle` | `AvTrng::new` | **no** |
| `Syndrome` | baosec branch of `servers/trng.rs` | **no** |
| `_TRNG manager_` | `SERVER_NAME_TRNG` | yes (x4) |
| `Can't connect to TRNG server` | `trng/baosec.rs` client | yes (x4) |
| `servers/trng.rs` | trng server panic location | yes |

So the TRNG *server* in this build never touches the BIO; only the *client*
library is the baosec one. There is therefore no TXF0 kick to wait for, and
the missing `0x50129010` write is expected, not a symptom.

*Trace evidence* — `src/bin/biotrace.rs` logs every BIO read and write with
pc/ASID over the whole 3e9-instruction boot. Total: 9884 accesses, two
clients only:

* `[0..8608]` ASID 8, `BioSharedState::init()` at hal-service start.
* `[8608..9883]` ASID 8 servicing dc34-console's **lightgenes** IPCs
  (`load_code` into IMEM0, `QDIV0 <- 0x690000`, `SFR_CTRL <- 0x111`,
  `IO_I/O/OE_INV`, `SYNC_BYPASS`, `CONFIG`, `ELEVEL <- 0x100`,
  `ETYPE <- 0x40400`), then ASID 12 writing `FIFO1.SFR_TXF1 <- 0xf, 0xa`.

No core is ever configured with `ClockMode::ExternalPin` (the AvTrng
signature), and `SFR_TXF0` is never written by anyone.

*Correction to PROGRESS_LOG UPDATE 11*: the "last bio write `0x50124034 <-
0x40400`" is **`SFR_ETYPE` (bio_bdma register 13)**, not a `setup_io_config`
register — it is lightgenes' `setup_fifo_event_triggers`, the normal end of
its bring-up. There was never a stall in the ConfigureBio/CoreState IPC
window.

### 3. What actually gated pddb / dc34-console

With the concurrent swapper/SPI-RAM fixes (`src/bus/devices/spi_flash.rs`,
another agent) the 3e9-instruction boot now reaches:

```
INFO:dc34_vault: pddb mount... (src/main.rs:178)
WARN:pddb: PDDB not formatted - formatting the PDDB!
INFO:pddb::backend::hw: Cryptographic 'erase': 2490368/2621440
INFO:pddb::backend::basis: Basis .System found and reconstructed
INFO:pddb: PDDB mount operation finished successfully
INFO:keystore::platform::baosec::store: FIDO2 ed25519 verification passed
INFO:ux_api::widgets::slider: 98%
fb: 2374 lit pixels
```

pddb's format+mount is TRNG-heavy (`TrngPool`, FastSpace, key generation), so
the TRNG server demonstrably answers. No process is TRNG-blocked; the earlier
symptom was entirely downstream of the swapper/vault deaths.

### 4. New debug tooling

* `src/bin/biotrace.rs` — full BIO access trace (read+write, register names,
  pc/ASID, run-length collapsed, instruction-count markers).
  Backed by `Bio::trace` / `Bio::alog` and `emu_bio_trace*` in `src/lib.rs`.
* `src/bin/biostuck.rs` — "where is every thread parked". Records, per
  (ASID, stack page), the last user-mode pc, sp, instruction index, **and the
  a0..a3 of the last U-mode `ecall`** (a0 = Xous `SysCallNumber`). A thread in
  `ReceiveMessage`/`ReplyAndReceiveNext` is an idle server; one in
  `SendMessage` is waiting on a peer. Backed by `Emulator::lastpc` /
  `lastcall` and `emu_lastpc_enable` / `emu_lastpc_get` / `emu_lastcall_get`.
  This is the fastest way to answer "who is blocked on whom" — it found the
  swapper's crash frame (`pc 0x2b8ae, sp 0xe7ff9fe0`) and the vault's
  (`pc 0xffd12dd0`) in one run.

Both hooks are off by default (`Option`/`bool`), so there is no cost to the
normal build.

### Files touched
* `src/bus/devices/bio.rs` — SFR_CTRL strobe self-clear; access-trace hook;
  removed a duplicate `log_write` call (soc.rs already logs with real pc/asid,
  the device was logging a second entry with pc=0/asid=0).
* `src/bus/soc.rs` — BIO read path now feeds the access trace (surgical: one
  match arm, behind `if self.bio.trace`).
* `src/lib.rs` — `emu_bio_trace*`, `emu_lastpc_*`, `emu_lastcall_get`,
  `emu_insn_ctr` exports plus the two recording hooks in `emu_run`.
* `src/bin/biotrace.rs`, `src/bin/biostuck.rs` — new harnesses.

### Verification
* `cargo test`: all suites ok (incl. `button_irq_chain`, aes32/combohash KATs).
* differential test: `8000 cases, 0 mismatches`.
* boot milestones: unchanged pass set, plus `PDDB mount operation finished
  successfully` and no `PROGRAM HALT` (both from concurrent fixes, verified
  present with and without the SFR_CTRL change).

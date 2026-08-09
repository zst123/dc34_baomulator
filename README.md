# Baomulator — DEF CON 34 badge emulator (Baochip-1x)

A functional emulator for the [DEF CON 34 badge](https://defcon.org/34b/),
running the **real firmware** (`loader.uf2`, `xous.uf2`, `swap.uf2` from
<https://defcon.org/34b/latest.zip>) in the browser via WebAssembly.

It boots the stock images end to end — loader → kernel → all 13 userspace
processes — passes the ed25519 kernel and swap signature checks legitimately,
mounts the PDDB, reaches `FIDO.READY`, paints the badge UI on the emulated
SH1107 OLED, and responds to button input.

![status](https://img.shields.io/badge/boot-0%20halts-brightgreen)

## Quick start

```sh
./build.sh      # Rust → wasm32, firmware UF2 → web/fw/*.bin
./serve.sh      # → http://localhost:8000
```

`web/` is prebuilt and committed, so `./serve.sh` alone works from a fresh
clone. See **[USAGE.md](USAGE.md)** for controls, headless harnesses and
troubleshooting.

## What's emulated

- **CPU**: RV32IMAC + Zicsr interpreter, M/S/U privilege, Sv32 MMU (A/D
  updates), VexRiscv ExternalInterruptArray custom CSRs (0x9C0/0xDC0 mask &
  pending), Zkn scalar AES instructions (aes32esi/esmi/dsi/dsmi),
  VexRiscv dcache-flush word (0x500f).
- **SoC**: SRAM/RRAM/IFRAM/AORAM regions, TICKTIMER, D11CTIME, 20×IRQARRAY,
  TIMER0, DUART, UDMA UART×4, UDMA SPIM×4 (flash+SPI RAM on CS0/CS1,
  OLED on SPIM2), SPI NOR flash model (Macronix 0x1820c2, QPI, program/erase),
  SH1107 128×128 OLED, DKPC keypad (2×3 button matrix), IOX GPIO,
  AO_SYSCTRL, SYSCTRL, TRNG, COREUSER, MAILBOX, SUSRES, SCE combohash
  (SHA-256/SHA-512), BIO, one-way counters (write-0-to-increment).
- **UI**: standalone page — canvas LCD (128×128, pixelated ×3.5), six badge
  buttons (rocker Up/Down/Select + Right/Left/Center) via pointer and
  keyboard, console (DUART) output, reset.

**Not emulated:** the camera (GC2145/OV2640) and its frame path. The badge's
QR-scan screen therefore opens but never acquires an image, which also blocks
the factory-test walkthrough at its final `MiddleScan` step.

## Performance

`boot_test 3000000000` — 3 billion emulated instructions of real boot:

| | wall clock | speedup |
|---|---|---|
| initial commit | 257.7 s | — |
| current | 116.6 s | **2.21×** |

Measured with `tools/bench.sh`, which builds two git refs into separate
worktrees and runs them **interleaved**, taking min-per-variant. Absolute
timings are not comparable across sessions — this VM host varied by ~3.7× on an
identical binary — so only contemporaneous ratios mean anything.

```sh
tools/bench.sh <BASE_REF> <OPT_REF> <REPS> <INSNS>
```

Where the speedup came from: deferring the per-instruction device tick fan-out
to observation points; O(1) physical region decode plus a region-resolving TLB
and instruction-fetch page cache; table-driven Zkn AES (8.8% of all executed
instructions, 92% of them `aes32esmi`); and gating the debug pc ring.

### The golden-output oracle

The 3e9-instruction console output is deterministic — md5
`158638674fb503b3519c9bf5b8dadb0a`. Every optimization above preserves it
byte-for-byte, which is what makes "semantically transparent" checkable rather
than arguable, especially for changes that reorder *when* device time advances.

**If a change requires updating the golden hash, that is a behaviour change
needing justification — not a new baseline.**

It has been re-baselined twice, both times for a deliberate fidelity fix:

1. `1550bd17…` → `20dea3a9d707e0f50b7e622a933a8fcb` — modelling the camera's I2C
   identity registers made `bao_video` report `Camera pid 2155, mid 78` instead
   of `pid 0, mid 0`. One console line changed.
2. `20dea3a9d707e0f50b7e622a933a8fcb` → `158638674fb503b3519c9bf5b8dadb0a` — a sleeping core now
   skips to the exact instant a timer can fire instead of stepping in invented
   20.48 µs quanta, so timers stop firing up to 20 µs late. Three lines changed:
   a measured duration (654→655 ms), two pixels of UI animation, and the
   trailing register dump.

## Verifying

```sh
cargo test                  # 23 tests (also works with --release)
./check_boot.sh             # unit tests + differential test + boot milestones
```

`check_boot.sh` runs the RV32IM differential test (8000 cases against a Python
model) and greps the boot log for milestone strings. Any CPU change should pass
both; device changes should come with a KAT (see `tests/`).

## Layout

- `src/cpu.rs` — RV32 core (fetch/decode/execute, Sv32, traps, AES)
- `src/bus.rs`, `src/bus/soc.rs` — memory map + device fabric + UDMA exec
- `src/bus/devices/*` — peripheral models, one file each
- `src/lib.rs` — WASM extern "C" interface (no wasm-bindgen)
- `web/` — standalone page (index.html + main.js + baomulator.wasm + fw/)
- `src/bin/` — native harnesses: `boot_test` (console log), `shot`
  (screenshots + button injection), plus tracers/watchpoints/steppers
- `tools/` — uf2conv.py, rvdis.py (disassembler), rv32diff.py, bench.sh
- `research/` — hardware notes from the DEF CON 34 docs and xous-core
- `PROGRESS_LOG.md` — dated engineering log (findings, dead ends, next steps)
- `AGENTS.md` — conventions and verification expectations

# Baomulator — DEF CON 34 badge emulator (Baochip-1x)

A functional emulator for the [DEF CON 34 badge](https://defcon.org/34b/),
running the **real firmware** (`loader.uf2`, `xous.uf2`, `swap.uf2` from
<https://defcon.org/34b/latest.zip>) in the browser via WebAssembly.

- **CPU**: RV32IMAC + Zicsr interpreter, M/S/U privilege, Sv32 MMU (A/D
  updates), VexRiscv ExternalInterruptArray custom CSRs (0x9C0/0xDC0 mask &
  pending), Zkn scalar AES instructions (aes32esi/esmi/dsi/dsmi),
  VexRiscv dcache-flush word (0x500f).
- **SoC**: SRAM/RRAM/IFRAM/AORAM regions, TICKTIMER, D11CTIME, 20×IRQARRAY,
  TIMER0, DUART, UDMA UART×4, UDMA SPIM×4 (flash+SPI RAM on CS0/CS1,
  OLED on SPIM2), SPI NOR flash model (Macronix 0x1820c2, QPI, program/erase),
  SH1107 128×128 OLED, DKPC keypad (2×3 button matrix), IOX GPIO,
  AO_SYSCTRL, SYSCTRL, TRNG, COREUSER, MAILBOX, SUSRES, SCE combohash
  (SHA-256/SHA-512), one-way counters (write-0-to-increment).
- **UI**: standalone page — canvas LCD (128×128, pixelated ×3.5), six badge
  buttons (rocker Up/Down/Select + Right/Left/Center) via pointer and
  keyboard, console (DUART) output, reset.

## Build & run

```sh
./build.sh      # Rust → wasm32, firmware UF2 → web/fw/*.bin
./serve.sh 8000 # → http://localhost:8000
```

Toolchain is vendored in `./toolchain` (rustup + wasm32 target, no system
changes). Native debug harnesses:

```sh
cargo build --release --bins
/tmp/baomulator-target/release/boot_test 2000000000   # console boot log
```

Other harnesses: `bp` (breakpoints), `watch` (write watchpoint), `traps`,
`step`, `trace`, `difftest` (RV32IM differential vs Python model).

## Layout

- `src/cpu.rs` — RV32 core (fetch/decode/execute, Sv32, traps, AES)
- `src/bus.rs`, `src/bus/soc.rs` — memory map + device fabric + UDMA exec
- `src/bus/devices/*` — peripheral models
- `src/lib.rs` — WASM extern "C" interface (no wasm-bindgen)
- `web/` — standalone page (index.html + main.js + baomulator.wasm + fw/)
- `tools/` — uf2conv.py, rvdis.py (disassembler), rv32diff.py (diff test)
- `research/` — hardware notes from the DEF CON 34 docs and xous-core
- `PROGRESS_LOG.md` — dated engineering log

## Status

The DC34 loader boots and passes its ed25519 kernel signature check
legitimately (key "beta"), completes swap init, and is being brought through
phase_1/phase_2 to kernel handoff; see PROGRESS_LOG.md.

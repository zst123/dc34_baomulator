# AGENTS.md — Baomulator (DC34 badge emulator)

## What this is
Functional emulator of the DEF CON 34 badge (Baochip-1x SoC, RV32IMAC+Sv32,
Xous OS) that runs the real firmware from https://defcon.org/34b/latest.zip
in the browser (Rust → wasm32-unknown-unknown, no wasm-bindgen).

## Environment
- Toolchain is vendored: `export RUSTUP_HOME=$PWD/toolchain/rustup
  CARGO_HOME=$PWD/toolchain/cargo PATH=$PWD/toolchain/cargo/bin:$PATH
  CARGO_TARGET_DIR=/tmp/baomulator-target`
- **Always set CARGO_TARGET_DIR=/tmp/baomulator-target** — the hgfs shared
  mount corrupts linker output in ./target.
- Build web: `./build.sh` (wasm + firmware conversion). Serve: `./serve.sh`.
- Tests: `cargo test` (cpu_smoke, aes32 KAT, combohash KAT).

## Code conventions
- Plain std Rust, no external crates, no floating point in the core.
- `src/cpu.rs` — interpreter; `src/bus.rs` + `src/bus/soc.rs` — memory map,
  device fabric, UDMA transfer execution, cross-device wires;
  `src/bus/devices/*` — one file per peripheral, register layouts from
  `research/bao1x-utra.rs` (utralib generated).
- WASM ABI in `src/lib.rs` is plain extern "C" + linear memory (JS in
  web/main.js talks to it directly).
- Keep `PROGRESS_LOG.md` updated with dated entries for any major discovery
  (user requirement).
- capstone is unreliable on this firmware; use `tools/rvdis.py` for
  disassembly.

## Verification expectations
- Any CPU change: run `cargo test` AND the differential test
  (`python3 tools/rv32diff.py > /tmp/cases.txt &&
    /tmp/baomulator-target/release/difftest < /tmp/cases.txt` → 0 mismatches).
- Boot check: `cargo build --release --bins &&
  /tmp/baomulator-target/release/boot_test 2000000000` — console should
  reach past "*** Kernel signature check by key @ 2/2(beta) pq beta OK ***".
- Device changes: prefer a KAT (e.g. combohash, aes32) over eyeballing.

## Firmware facts (hard-won — don't rediscover)
- Flash = Macronix 0x1820c2 (SPI_FLASH_IDS), 8 MiB, on UDMA SPIM1 CS0;
  SPI RAM on CS1; SH1107 OLED on SPIM2; JEDEC 0x9F/0xAF, quad read 0xEB,
  WREN sets WEL on the command byte, WEL survives CS cycles.
- uDMA channels must have SADDR/SIZE cleared on transfer completion
  (drivers poll SADDR==0).
- One-way counters @ 0x603da000: writing 0 increments (hardware).
  Slot 81 BoardType = 2 (Oem) is preloaded by the emulator.
- The kernel signature is valid — key slot 2 "beta" verifies (see
  research/sigcheck-truth.md). JAL imm mask was the sigcheck root cause
  (fixed: 0x7e0 → 0x7fe at the JAL decode site).

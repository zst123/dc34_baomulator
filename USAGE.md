# Running the Baomulator

Emulates the DEF CON 34 badge (Baochip-1x, Xous) in a browser, running the real
firmware. Boots to the badge's factory-test UI and responds to button input.

## Quick start

```sh
./build.sh      # Rust -> wasm32, firmware UF2 -> web/fw/*.bin
./serve.sh      # serves web/ on port 8000
```

Then open **<http://localhost:8000>**.

Pick a different port with `./serve.sh 9000`.

The toolchain is vendored in `./toolchain` — no rustup/cargo install needed, and
nothing is written outside the repo and `/tmp`. Only `python3` is required from
the system (for the HTTP server and the UF2 converter).

`web/` is already built and committed, so if you only want to look at it you can
skip `build.sh` and just run `./serve.sh`.

> **Open it over http://, not by double-clicking `web/index.html`.** The page
> `fetch()`es the `.wasm` and firmware blobs, which `file://` URLs block.

## Using the badge

The emulator starts running as soon as the page loads. Boot takes a few seconds
of wall clock: the loader logo appears first, then the badge lands on the
vault's factory-test screen.

| Badge button | Keyboard | Notes |
|---|---|---|
| Up / Down | `↑` / `↓` | rocker |
| Select (`∴`) | `s` | rocker press-in; this is the jog press the factory test waits for |
| Left / Right | `←` / `→` | |
| Center (`●`) | `Enter` | camera / QR mode on the real badge |

You can also click the on-screen buttons. **Power** reloads the page (full
reset); the **run** checkbox pauses/resumes the CPU.

Expect the screen to sit on one frame for long stretches — an idle UI redraws
continuously without changing. That is normal, not a hang.

The camera *identifies* (`Camera pid 2155, mid 78`) but its frame path is not
emulated, so Center leads to a QR-scan screen that never acquires a frame. The
firmware waits ~2.5 s per attempt, retries three times
(`Retrying camera start-up sequence N/3`), then asks for a reboot that the
emulator ignores. Expect that branch to burn ~1.2e9 instructions.

## Rebuilding after a code change

`./build.sh` is enough; it recompiles the wasm and refreshes `web/`. Hard-reload
the browser tab (Ctrl-Shift-R) so it doesn't serve a cached `.wasm`.

Firmware images come from <https://defcon.org/34b/latest.zip>; the `.uf2` files
live in `research/latest/` and `build.sh` converts them into `web/fw/`.

## Headless (no browser)

Native harnesses are handy for debugging and CI:

```sh
export RUSTUP_HOME=$PWD/toolchain/rustup CARGO_HOME=$PWD/toolchain/cargo \
       PATH=$PWD/toolchain/cargo/bin:$PATH CARGO_TARGET_DIR=/tmp/baomulator-target
cargo build --release --bins

# console boot log
/tmp/baomulator-target/release/boot_test 3000000000

# screenshots + button injection (ASCII art, PGM frames, controller state)
/tmp/baomulator-target/release/shot 3G --out /tmp/shots
/tmp/baomulator-target/release/shot 3G,3.5G --press 1@3.1G+40M --console 600
```

`shot --help` lists the options. Two gotchas: `--console N` counts **bytes**,
not lines (use 600+), and the ASCII dump is downsampled 2:1 — read the `.pgm`
if you need to see text.

Regression check: `./check_boot.sh` (unit tests + differential test + boot
milestones).

## Troubleshooting

- **Blank page / wasm errors** — you opened `file://`; use `./serve.sh`.
- **Stale behaviour after a rebuild** — hard-reload (Ctrl-Shift-R).
- **`build.sh` link errors** — the build must not target the hgfs share.
  `build.sh` sets `CARGO_TARGET_DIR=/tmp/baomulator-target` for this reason;
  don't override it to a path under the shared mount.
- **Commands failing with no output at all** — `/tmp` is a ~3.7 GB tmpfs and the
  build cache is ~1.2 GB. If it fills, everything fails silently. `df -h /tmp`.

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

### The camera

Center enters the badge's QR-scan mode, and the camera is emulated end to end:
the GC2145 answers its identity registers (`Camera pid 2155, mid 78`) and the
uDMA capture port at `0x5010_f000` DMAs a frame into IFRAM every ~33 ms of
emulated time, raising the CAM_RX interrupt that bao-video waits for.

With no webcam attached the emulator feeds a **built-in QR code** (a real
version-1 symbol reading `test://baomulator`), so the scan path works headless.
A host can push real frames instead:

```c
// UYVY, w*h*2 bytes — luma in the odd byte offsets. Latched; the device
// re-samples it at its own frame rate and rescales to the guest's resolution.
bool emu_camera_frame(Emulator *e, const uint8_t *data, uint32_t w, uint32_t h);
// true while the guest wants frames — start/stop the webcam on this
bool emu_camera_active(Emulator *e);
// instrumentation / teardown
uint64_t emu_camera_frames(Emulator *e);
void     emu_camera_clear(Emulator *e);   // back to the built-in image
```

In the browser, what the camera sees comes from the **camera panel** below the
badge — webcam, an image file, or the built-in test QR. See
[Feeding the camera](#feeding-the-camera).

## Feeding the camera

The panel under the badge picks what the emulated GC2145 sees. Three sources:

| Button | What it does |
|---|---|
| **◉ webcam** | asks for the host camera and streams it in |
| **▤ image…** | a still image from a file picker — you can also **drag and drop** an image anywhere on the page |
| **▦ test QR** | the built-in `web/qr-test.png` target: a QR code at the sensor's own 320x240, so the whole path is demonstrable with no hardware at all |

Nothing is captured until you press one of them — the page never calls
`getUserMedia` on load, so no permission prompt appears unless you ask for one.
**stop** releases the camera and frees the frame buffer.

How it works: frames are drawn into an offscreen 320x240 canvas (the sensor
resolution the badge configures; the firmware slices 256x240 out of it),
centre-cropped rather than squashed, converted to **UYVY** — byte order
`U Y0 V Y1`, luma in the odd bytes, the order the real GC2145 delivers — and
copied into one wasm buffer that is allocated once and reused. Luma is the
integer approximation `(77R + 150G + 29B) >> 8`; chroma is left at a neutral
`0x80` because `bao_video` only ever reads the two luma bytes of each word.

Capture is paced off the guest, not off the render loop: `camera.js` polls
`emu_camera_active()` on its own ~30 fps timer and does nothing at all while the
badge is not capturing, so `emu_run` is never made to wait for a frame. The
panel's second line tells you which side is holding things up — *"badge is not
capturing — press ● (Enter)"* versus *"feeding the badge · N frames pushed"*.

> **The webcam needs a secure origin.** Browsers only expose `getUserMedia` in a
> secure context. `http://localhost` and `http://127.0.0.1` count as secure, so
> `./serve.sh` on your own machine is fine — but **a LAN IP does not**. Open the
> page as `http://192.168.1.20:8000` from another machine and the webcam button
> will report that the API is unavailable, with no way to grant permission. Use
> an SSH tunnel (`ssh -L 8000:localhost:8000 host`), serve over https, or fall
> back to **image…** / **test QR**, which work on any origin.

Other things that bite: a denied permission is remembered per origin (clear it
from the padlock icon in the address bar), and *"camera is in use by another
application"* means exactly that — most Linux webcams are single-open.

### Testing the camera path without a camera

```sh
python3 tools/wasmbench.py --browser /snap/bin/firefox --headless \
    --fake-webcam --page camtest.html --no-record
```

`web/camtest.html` drives `camera.js` against a mock module that implements the
camera ABI, so the conversion, the buffer reuse, the `emu_camera_active` gating
and the copy into linear memory are all checked without the emulator — then it
loads the real `.wasm` and either exercises the ABI for real or reports that
this build has no camera exports and only checks that the page degrades instead
of breaking. `--fake-webcam` gives the browser a synthetic camera and
auto-grants the permission prompt, so the `getUserMedia` branch is covered too.
Open the page directly in a browser to see the same table.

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

# camera / QR path: press Center, feed frames, report how far bao-video got
/tmp/baomulator-target/release/camshot 3.5G 5.5G --out /tmp/shots
/tmp/baomulator-target/release/camshot --pgm my-qr.pgm   # push a host frame
```

`camshot` exits non-zero if no frame was DMA'd or the retry/reboot path was
entered, so it works as a regression gate. `--out DIR` writes `cam.pgm` (the
luma plane the guest actually received) next to the OLED screenshot.

`shot --help` lists the options. Two gotchas: `--console N` counts **bytes**,
not lines (use 600+), and the ASCII dump is downsampled 2:1 — read the `.pgm`
if you need to see text.

Regression check: `./check_boot.sh` (unit tests + differential test + boot
milestones).

## Benchmarking the browser build

`boot_test` measures the **native** binary. The browser is the product, and wasm
throughput is not the same number — measure it directly.

### One click, in your own browser

```sh
./serve.sh
```

then open **<http://localhost:8000/bench.html>** and press **Run benchmark**.

It boots the real firmware from reset, runs `emu_run` in 1,000,000-instruction
slices at 10 ns/instruction — exactly what `boot_test` does — and reports
instructions/second, a per-slice throughput graph, and the tail of the emulator
console so you can check the run actually booted rather than spinning in a trap.

Two knobs matter:

- **warm-up instructions** are run untimed. They cover module instantiation, the
  engine tiering the wasm up from its baseline compiler, and the loader/kernel
  handoff, so the measured window is steady-state emulation. 100M is a
  reasonable floor; at 5M you are still timing the loader.
- **measured instructions** is the timed window. 200M takes well under a minute.

Set warm-up to 0 if you want to time the cold boot instead.

### Scripted, with the number on stdout

```sh
# print a URL and wait for you to open it in whichever browser you want to measure
python3 tools/wasmbench.py

# or let it drive a browser itself
python3 tools/wasmbench.py --browser /snap/bin/firefox --headless \
    --wasm baomulator.wasm --warmup 100000000 --insns 200000000
```

The page POSTs its result back to the script's own server, so a browser run
produces a line on stdout instead of a number you have to read off a screen.
Results are appended to `bench-results.jsonl` (`--no-record` to skip). Drop a
second module into `web/` and pass `--wasm other.wasm` to A/B two builds through
the same engine.

**Headless Firefox needs three workarounds**, all of which `wasmbench.py`
applies for you — without them it starts and then does nothing at all, with no
error message:

- `MOZ_HEADLESS_WIDTH`/`HEIGHT` plus `gfx.webrender.software`; otherwise the
  software compositor logs `RenderCompositorSWGL failed mapping default
  framebuffer` and never loads the page;
- a profile that is **not** a dot-directory under `$HOME` — a snap-confined
  Firefox cannot read those, and hangs before it prints anything;
- a **fresh** profile, and no leftover Firefox from a previous run: a browser
  killed mid-run leaves both a profile lock and a profile state that wedge the
  next launch silently. `pgrep -f benchprofile` and kill before re-running.

Do not benchmark while a native build or `boot_test` is running — this is a
4-core VM and the numbers move by more than the effect you are looking for.

### Does the real page still boot?

```sh
python3 tools/wasmbench.py --browser /snap/bin/firefox --headless \
    --page selfcheck.html --no-record
```

Loads `index.html` itself — the committed wasm, `main.js`, the real firmware —
and reports which boot milestones its console reached, plus the status line and
console tail. Everything else in the repo checks the native binary, so this is
the only thing that catches a browser-only regression.

### Inspecting the module without running it

```sh
python3 tools/wasmstat.py web/baomulator.wasm --top 20
python3 tools/wasmstat.py web/baomulator.wasm --func run_slice
python3 tools/wasmstat.py old.wasm --diff web/baomulator.wasm
```

Section breakdown, function sizes resolved through the name section, which
post-MVP wasm features the codegen actually emitted, and an opcode histogram for
a named function. No wabt or binaryen needed.

## Known firmware crash: scanning a gene QR before you have a gene

Scanning another badge's **gene QR** while the vault is in `GeneScan` mode
crashes the badge if your own gene has not been created yet:

```
INFO:dc34_vault: mode: GeneScan, s: 7F9 /E-XUZ 6G5CSFW-XP88A:VQ/86VXTZS3LPC6O3
PANIC in PID 13:
thread 'main' (1) panicked at src/main.rs:637:98:
called `Option::unwrap()` on a `None` value
fatal runtime error: failed to initiate panic, error 5, aborting
PROGRAM HALT: CPU Exception on PID 13: Illegal instruction 0x00000000 at 0x00110ffe
```

**This is the badge firmware's bug, not the emulator's.** dc34-vault
`main.rs:637` does `global_config.lock().unwrap().get_padded_gamete().unwrap()`,
and `get_padded_gamete()` (config.rs:338) returns `None` whenever `gene_cache`
is `None` — which is the state of a badge that has not generated a gene. The
payload decodes as base45 and carries `DC34_HEADER`, so it reaches the exchange
path and unwraps a value that was never set.

Every line after the panic is also correct behaviour: `error 5` is the
unwinder's `_URC_END_OF_STACK` (no handler found, so `abort()`), and the
"illegal instruction 0x00000000" is `unimp` — the all-zero word RISC-V defines
as an illegal instruction and which Rust's `abort()` emits deliberately. The
PANIC and PROGRAM HALT text comes from the *guest's* Xous kernel, not from us.

**Workaround: create your own gene first**, then scan. Or scan something that is
not a DC34 gene QR.

Note the same code has a second latent panic one line up: `data[..DC34_HEADER
.len()]` slices before checking `data.len()`, so a short base45 payload panics
there instead.

## Troubleshooting

- **Blank page / wasm errors** — you opened `file://`; use `./serve.sh`.
- **Stale behaviour after a rebuild** — hard-reload (Ctrl-Shift-R).
- **`build.sh` link errors** — the build must not target the hgfs share.
  `build.sh` sets `CARGO_TARGET_DIR=/tmp/baomulator-target` for this reason;
  don't override it to a path under the shared mount.
- **Commands failing with no output at all** — `/tmp` is a ~3.7 GB tmpfs and the
  build cache is ~1.2 GB. If it fills, everything fails silently. `df -h /tmp`.

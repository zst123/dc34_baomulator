# Display notes — SH1107 OLED path (agent-DISPLAY)

Scope: `src/bus/devices/sh1107.rs`, `src/bus/devices/spim.rs`, the IOX pins that
feed them, and `src/bin/shot.rs` (screen-capture harness).

Reference sources (pinned): `/tmp/xous-core` @ 616bf65f
- driver: `libs/bao1x-hal/src/sh1107.rs`
- pins:   `libs/bao1x-hal/src/board/baosec.rs`
- users:  `loader/src/platform/bao1x/bao1x.rs`, `services/bao-video/src/`
- logo:   `libs/ux-api/src/bitmaps/baochip128x128.rs` (+ `pngtorust.py`)
- badge app: `/tmp/dc34-console` (`src/power.rs` drives screen off/on)

---

## 2026-08-08 — `shot`: headless screen-capture harness

`src/bin/shot.rs`. Boots the real firmware, runs to one or more instruction
checkpoints, and at each one dumps:

- **ASCII art** of the 128×128 panel (half-scale, 64×64 chars, so it fits a
  terminal; `#` = fully lit cell, `+`/`.` = partially lit, ` ` = dark),
- a **binary PGM (P5)** frame — `shot-<insns>.pgm`, readable by any image tool,
- **lit-pixel count**, nonzero-GDDRAM count, SPI byte counts (command vs data),
- the **full SH1107 controller state**: on/powered/reset, inverse, addressing
  mode, segment remap, COM scan direction, force-entire-display, contrast,
  start line, display offset, multiplex ratio, current page/column, C/D pin,
- DKPC push/pop/IRQ-edge counters and `0xDC0` pending at the end of the run.

### Usage

```
shot [CHECKPOINTS] [OPTIONS]
```

`CHECKPOINTS` is a comma-separated list of instruction counts; `k`/`M`/`G`
suffixes and one decimal point are accepted. Default `500M,1G,2G,3G`.

| option | meaning |
| --- | --- |
| `--press N@T[+D]` | press button `N` at instruction `T`, release `D` insns later (default `D`=20M). Repeatable. `0`=Down `1`=Select `2`=Up `3`=Right `4`=Left `5`=Center |
| `--out DIR` | PGM output directory (default `/tmp/baomulator-shots`) |
| `--prefix NAME` | PGM filename prefix (default `shot`) |
| `--no-ascii` / `--no-pgm` | suppress either dump |
| `--gddram` | also print the raw 16×128 GDDRAM occupancy map (pre-remap) |
| `--console N` | print the last N console bytes at each checkpoint |
| `--console-final N` | last N console bytes at the end (default 800) |
| `--fw DIR` | firmware directory (default `web/fw`) |
| `--quiet` | summary table only |

Examples:

```
shot 300M --no-pgm                       # the loader boot logo
shot 500M,1G,2G,3G                       # four frames + PGMs
shot 2.35G,2.45G,3G --press 5@2.4G       # press Center at 2.4G, capture around it
shot 3G --out /tmp/frames --console 400  # frames + console context
```

Presses/releases and checkpoints are merged into one ordered timeline, so a
single run can capture "before press", "just after press" and "settled".

Build: `cargo build --release --bin shot` (needs `CARGO_TARGET_DIR=/tmp/...`).

---

## 2026-08-08 — SH1107 audit vs the real driver

### Who actually talks to the panel

Both the loader and bao-video instantiate `bao1x_hal::sh1107::Oled128x128` and
only ever go through `init()`, `FrameBuffer::draw()`, `send_command()`,
`powerdown()`, `powerup()`. **bao-video emits no raw SH1107 opcodes of its
own** (grep for `Command::` in `services/bao-video/src/` — no hits). So the
loader's boot logo exercises the entire command set except the
power/reset GPIO path, which only `powerdown()`/`powerup()` touch.

Init sequence on the wire (C/D low; from `Command::encode`):

```
AE | AD 80 | DC 00 | D3 00 | 81 3F | 21 | A0 | C8 | A8 7F |
D5 60 | D9 22 | DB 35 | B0 | A4 | A7    ... draw() ...    AF
```

`draw()` per 16-byte chunk *n* (n = 0..127):
`B0` (page 0), `(n&0xF) (0x10|((n&0x70)>>4))` (column n), then 16 data bytes.
In column/vertical addressing mode (`0x21`) those 16 bytes fill pages 0..15 of
column *n* — one full-height stripe.

### Divergences found and fixed

1. **Two-byte command arguments were decoded as opcodes** *(latent bug)*.
   The old model had no argument state machine. `DC 00` (SetStartLine) and
   `D3 00` (SetDisplayOffset) both carry a `0x00` argument, which is a real
   "set column address low nibble" opcode — so every init silently zeroed the
   column low nibble. Benign today (init happens before any data), but a
   landmine: `D9 20`/`D9 21` (SetChargePeriods) would have flipped the
   addressing mode. Fixed with an explicit pending-argument state
   (`enum Arg`), covering `81 A8 AD D3 D5 D9 DB DC`.

2. **Panel orientation was rotated 90°** *(real, visible bug — see below)*.

3. **Unmodelled commands**, all now implemented: `A0`/`A1` segment remap,
   `A4`/`A5` force-entire-display, `A8` multiplex ratio, `D3` display offset,
   `DC` display start line, `E0`/`EE` read-modify-write, `E3` NOP, and the
   full `C0..C7`/`C8..CF` COM-scan ranges (previously only exact `C0`/`C8`).
   Contrast (`81 nn`), DC-DC (`AD`), clock divider (`D5`), charge periods
   (`D9`) and VCOMH (`DB`) are now recorded rather than discarded.

4. **OLED power rail and peripheral reset were not modelled at all.**
   `Oled128x128::powerdown()` drives IOX **PC4 low** (panel rail),
   **PC6 low** (peripheral reset) and PC2 low (C/D); `powerup()` restores
   PC4/PC6. This is *the* display path the loader never exercises, and it is
   exactly what the badge's wake logic uses — `dc34-console`'s power manager
   calls `gfx.set_power(false/true)` → `GfxOpcode::PowerDown/PowerUp` →
   `powerdown()/powerup()` + `init()` (`/tmp/dc34-console/src/power.rs:315`,
   `:538`, `:558`, `:567`, `:669`). Now wired in `Soc::sync()`:
   PC4 → `oled.set_power()`, PC6 → `oled.set_reset()` (active low). An
   unpowered panel renders black and ignores the bus; asserting reset returns
   the controller to POR defaults.

   Note on the initial level: `setup_oled_power_pin()`/`setup_periph_reset_pin()`
   only configure direction/function — they never write `GPIOOUT`, and every
   later access is read-modify-write (`bao1x-hal` `set_gpio_pin`/
   `set_gpio_bank`). The real levels are inherited from boot1, which the
   emulator does not run, so `Iox::new()` now starts port C with bits 4 and 6
   high and `Soc::sync()` reads the raw `GPIOOUT` latch
   (`Iox::port_out_raw`) rather than `out & oe`.

5. **Contrast is tracked but deliberately not applied to pixel brightness.**
   dc34-console's brightness-fade thread drips `SetContrastControl(0x3f)` at
   bao-video forever (the "only traffic after 600M" in PROGRESS_LOG — it is
   legitimate). Rendering it as a grey level would change every lit-pixel
   count the project quotes, so lit pixels stay `0xff` and the value is
   reported by `shot` instead.

### The orientation bug (the important one)

`Oled128x128::put_pixel` uses `bitnum = x + y*128`, i.e. a plain row-major
framebuffer. Tracing `draw()`:

- chunk *n* = framebuffer bytes `16n..16n+16` = bitnums `128n .. 128n+127`
  = **framebuffer row y = n**, all 128 x pixels;
- it is written to **column (SEG) address n**, pages 0..15, so byte `16n+p`
  bit *j* lands at RAM row `8p+j`.

Therefore `framebuffer x → SH1107 COM axis` and `framebuffer y → SH1107 SEG
axis`. The old model rendered `screen x = column(SEG)`, `screen y = RAM row`,
which **transposes the picture**. The loader logo still produced a plausible
1747-nonzero-byte / 3700-lit-pixel frame, which is why it was previously
recorded as "renders correctly".

Fix (`Sh1107::screen_xy`): `screen_x = 127 - com`, `screen_y = seg`. Physically
this says the ER-OLED1.12-1W module is mounted with SEG vertical and COM
horizontal, with the COM wiring reversed relative to the controller's
numbering — which is precisely why the driver issues
`SetCOMScanDirection(Inverted)` (`C8`) and `SetSegmentReMap(false)` (`A0`) to
get an upright picture.

**Verification (pixel-exact).** `shot 200M` output diffed against
`ux_api::bitmaps::baochip128x128::BITMAP` rendered independently in Python
(accounting for `pngtorust.py`'s FLIP_LEFT_RIGHT + MSB-first packing + reversed
word groups, which cancel to `x_fb == PNG x`, `y_fb == PNG y`; and for `0xA7`
reverse video, so a set bit is dark):

- **105 of 128 rows are bit-identical.** The logo reads upright: the "bao"
  glyph block, the ring pair, and the wordmark with ascenders up.
- The only differing band is **y = 100..122**, which is exactly
  `MARQUEE_BELOW = 100`..bottom — the region the firmware reserves for status.
  The emulator shows a **progress bar** there, and it *animates*: at 60M insns
  it is an empty rectangle `(8,110)-(120,118)`; by 200M it is filled to x≈64.
  The shipped loader issues 21 full-screen `draw()`s (43008 data bytes /
  2048), consistent with a bar being redrawn as boot proceeds.

  A horizontal bar that grows left→right is only possible with the corrected
  mapping; under the old render it was a vertical bar growing bottom→top.

### KAT

`tests/display_sh1107.rs` (6 tests) replays the driver's exact byte stream:

- `init_sequence_decode` — argument bytes must not be decoded as opcodes
  (poisons the column address first, then asserts it survives `DC 00`/`D3 00`),
  and every init field lands in the right register.
- `cleared_buffer_is_a_black_screen` — all-ones buffer under `0xA7` = 0 lit
  pixels; the complement = 16384 lit. Pins the "blank screen is correct"
  semantics so it is never re-diagnosed as a broken pipeline.
- `logo_orientation_kat` — draws an asymmetric "F" at framebuffer (40,10),
  replays `init()` + `draw()`, and requires all 16384 pixels to match, plus
  explicit anti-transpose / anti-mirror spot checks.
- `remap_commands_mirror_the_expected_axes` — `A1` mirrors screen Y, `C0`
  mirrors screen X, `A5`/`A4` force-all on/off, `AE`/`AF` blank/restore.
- `page_addressing_mode_advances_columns` — `0x20` advances the column, not
  the page (the POR default the driver overrides).
- `powerdown_blanks_and_reset_restores_defaults` — the `powerdown()`/
  `powerup()` + `init()` cycle.

### SPIM2 / UDMA path: no divergence found

`src/bus/devices/spim.rs` + the UDMA command-stream execution in `soc.rs` are
exercised hard by the logo draw: `txrx_data_async_from_parts` builds a
`StartXfer(cs) / FullDuplex(1 word, 8 bits, MsbFirst, len) / EndXfer` command
list per chunk, and the loader issues 21 full-screen redraws = **43008 data
bytes plus 8064 command bytes with zero corruption** (105 of 128 rows
bit-identical to the reference bitmap, and the 23 remaining rows are a
coherent animating progress bar, not noise). Byte ordering is confirmed too:
`SpimEndian::MsbFirst` is ordinary SPI bit order within a byte, and the
little-endian `u32` framebuffer reaches GDDRAM byte-for-byte — any word
swap would have scrambled the glyphs. No changes were needed here.

### Caveat: shipped firmware is slightly ahead of the pinned rev

`/tmp/dc34-console/Cargo.toml` pins xous-core to 616bf65f but then
`[patch."https://github.com/betrusted-io/xous-core"]` redirects `ux-api`,
`bao1x-hal`, `modals`, … to a local `../xous-core` working tree. `power.rs`
calls `gfx.flip_screen(bool)`, which **does not exist** anywhere in 616bf65f —
so the shipped bao-video has a screen-flip opcode the pinned tree lacks. That
almost certainly issues `A0`/`A1` + `C0`/`C8` at runtime to rotate 180° when
the badge is face-down. Those four opcodes are now modelled and their axes are
pinned by the KAT (`A1` + `C0` together = a true 180° rotation).

---

## 2026-08-08 — Wake path (button → DKPC → IRQARRAY2 → keyboard server)

### Emulator-side chain (verified)

`emu_set_button(idx, pressed)` drives **both** halves of the badge's key
hardware, which is correct — the badge has a DKPC key-scan block *and* a GPIO
matrix on port F:

- `dkpc.key_event(node, pressed, ms)` → DKPC FIFO push → `Soc::sync()` sets
  AO_SYSCTRL `SFR_AOFR` bit3 → `irqarray[12]` line 14.
  `irqarray[12]` is **IRQARRAY2 @ 0xe001_0000** — bao1x address order is not
  IRQ order, `irq_pending()` remaps address index 12 → IRQ 2.
- `iox.set_button_matrix(row, col, pressed)` → port F column pulled low while
  the matching row (PF6/PF7) is driven low.

`tests/button_irq.rs` covers the whole chain natively (it was stale — it still
enabled `irqarray[2]`, i.e. IRQARRAY10, after the address-order remap landed;
fixed to `irqarray[12]`, which is what `Soc::sync()` drives).

### Firmware-side state

`dc34-console`'s power manager registers its keyboard listener **early**
(`power.rs:175`) but then blocks at
`xns.request_connection_blocking(SERVER_NAME_VAULT2)` (`power.rs:252`)
**before** entering its message loop. So while dc34-vault is dead:

- keypresses still reach the keyboard server and are still dispatched to
  `POWER_MANAGER_SERVER`,
- but they queue up unprocessed — `PowerManagerOp::KeyPress` (`power.rs:515`)
  never runs, so `gfx.set_power(true)` is never called.

Equally, the idle path (`power.rs:310`) that would call `gfx.set_power(false)`
never runs either, so the screen never goes into the powered-down state in the
first place. Net: **there is nothing for a keypress to wake.** The screen is
dark because the console/vault UI never painted, not because the panel is off
(`shot` reports `powered=true reset=false on=true`, GDDRAM all-`0xff`, which
under `0xA7` is a legitimate black screen).

### Measurements

```
shot 2.35G,2.45G,2.65G,2.85G,3G --press 5@2.4G --press 2@2.6G --press 1@2.8G
```

| insns | lit_px | gddram nonzero | on | cd | spi_bytes |
| --- | --- | --- | --- | --- | --- |
| 2.35G (before any press) | 0 | 2048 | 1 | 0 | 123110 |
| 2.45G (after Center)     | 0 | 2048 | 1 | 0 | 124290 |
| 2.65G (after Up)         | 0 | 2048 | 1 | 0 | 126650 |
| 2.85G (after Select)     | 0 | 2048 | 1 | 0 | 129010 |
| 3.00G                    | 0 | 2048 | 1 | 0 | 130780 |

Final controller state: `on=true powered=true reset=false inverse=true
col_mode=true seg_remap=false com_remap=true force_all=false contrast=0x3f
start_line=0 offset=0 mux=128`.

`dkpc: pushes=6 pops=6 irq_edges=6`, `cpu_irq_pending=0x40000000`.

**Verdict: the emulator's button/IRQ side is complete.** Three press+release
pairs produced 6 DKPC FIFO pushes, 6 IRQARRAY2 edges, and **6 pops** — the
`bao1x-hal-service` keyboard server drained every single event, which it only
does from inside its AoInt handler after the kernel delivered IRQ2. Nothing is
left pending (`0xDC0` shows only bit30 = timer0, no stuck IRQARRAY2), so there
is no interrupt storm and no lost edge. When the upstream blockers clear,
"press a button and the UI appears" is gated purely on firmware state.

Display-side observation over the same window: `data_bytes` stays pinned at
**86016** across all 650M instructions while `cmd_bytes` grows by 7670 — i.e.
bao_video sends **commands only** (the `SetContrastControl(0x3f)` drip,
~1180 bytes / 100M insns) and **never writes a single pixel**. GDDRAM stays at
the loader's final all-`0xff` clear fill, which under `0xA7` is a correct
black screen. The panel is powered and on; nothing has painted.

### Current on-screen state (2026-08-08, with both upstream blockers present)

- `shot 60M .. 500M` → the **boot logo, upright**, 3700 lit pixels, plus an
  animating progress bar (105/128 rows bit-identical to the shipped bitmap).
- `shot 600M .. 3G` → **black**, 0 lit pixels, GDDRAM all-`0xff`, panel
  powered and display-on. This is the loader's blank frame; the console/vault
  UI never paints because dc34-vault is dead (swapper IRQ-stack overflow) and
  the shell/pddb are blocked on the hal-service TRNG.

Re-run `shot 3G` after either blocker lands; a non-zero `data_bytes` delta
past 600M is the first sign that bao_video has started drawing.

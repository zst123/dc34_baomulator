# DC34 Badge (Baochip-1x) — LCD & Buttons: Emulation Reference

Research date: 2026-08-06. All file paths below refer to repos as of these revisions:
- `xous-core` @ `616bf65f6e379165464f50b1e79ec42aff77a683` (the exact rev pinned by dc34-vault/dc34-console Cargo.toml)
- `bunnie/dc34-vault`, `bunnie/dc34-console`, `bunnie/dc34-api`, `bunnie/dc34-core-hw` @ main (Aug 2026)
- `baochip/baochip-1x` @ main (RTL + generated register docs)

Firmware builds for the badge use features `board-baosec` + `oem-baosec-lite` (+ `bao1x`). Where "lite" differs from
the full baosec dev board, the **lite** variant is the one that matters for the DC34 badge.

---

## 1. LCD

### 1.1 Part, resolution, format
- **Part**: EastRising/buydisplay **ER-OLED1.12-1W** — 1.12" **128×128 white monochrome OLED**, **SH1107** controller.
  Source: `dc34-core-hw/ux.kicad_sch` symbol `common:ER-OLED1.12-1W` (MPN `ER-OLED1.12-1`, `ki_keywords "White OLED 128x128 1.12\""`, text `SH1107 128x128`). https://github.com/bunnie/dc34-core-hw
- **Resolution**: 128×128, **1 bpp** (mono). `ux-api/src/platform/baosec.rs`: `LINES=128, WIDTH=128`.
- **Software framebuffer format**: `[u32; 512]` = 2048 bytes. Bit index `= x + y*128`; within each u32 the LSB is the
  lowest bitnum (little-endian bit order). **Bit = 1 → black pixel, 0 → white pixel**
  (`Mono::from(ColorNative(1)) == Black`; FB cleared to `0xFFFF_FFFF` = all-black at init).
  See `xous-core/libs/bao1x-hal/src/sh1107.rs` (`put_pixel`, `clear`, `init`).

### 1.2 Interface — there is NO memory-mapped framebuffer
The Baochip-1x SoC has **no display controller at all**. The screen is driven by **bit-banged/DMA'd SPI** into the
SH1107. The firmware path is:

```
app → (Xous IPC) → bao-video server → Oled128x128 driver → UDMA SPIM ch2 → SH1107 over 4-wire SPI
```

- **4-wire SPI**: SCK, MOSI (SD0), CS (hardware CSN0), plus a **C/D (command/data) GPIO bit-banged**.
- SoC pins (`xous-core/libs/bao1x-hal/src/board/baosec.rs` `setup_display_pins`):
  | Signal | Pin | Mux |
  |---|---|---|
  | SCK  | PC0 | AF2 (`SPIM_CLK_B[2]`) |
  | MOSI | PC1 | AF2 (`SPIM_SD0_B[2]`) |
  | CSN0 | PC3 | AF2 (`SPIM_CSN0_B[2]`) |
  | C/D  | PC2 | **GPIO** (output; high = data, low = command) |
  | OLED power (`OLED_PON`) | PC4 | GPIO (high = panel powered) |
  | Panel reset (periph reset) | **PA6** on oem-baosec-lite (PC6 on full baosec) | GPIO (lite: High = assert reset) |
- SPI clock: 2 MHz (requested `2_000_000` from `sys_clk = perclk/2 = 50 MHz` → `clk_div = 25`),
  CPOL=0, CPHA=0, **MSB first**. `PERCLK = 100 MHz` (`libs/bao1x-api/src/lib.rs:47`).
- Screen nets in the schematic: `OLED_SCK`, `OLED_MOSI`, `OLED_CSN`, `OLED_CD`, `OLED_PON` (+ `VOLED` boost via MT3608).

### 1.3 The update/flush sequence (what the emulator must reproduce)
`xous-core/libs/bao1x-hal/src/sh1107.rs`, `impl FrameBuffer for Oled128x128`:

1. App draws into the soft framebuffer (`buffer: [u32; 512]`) via minigfx primitives inside `bao-video`.
2. `draw()` (a.k.a. Flush): copies soft FB into the **hardware DMA buffer in IFRAM**
   (`hw_buf.copy_from_slice(&buffer)`), then sends it to the panel in **128 chunks of 16 bytes**:
   for each chunk `page` (0..128):
   - `SetPageAddress(0)` → bytes `[0xB0]` (C/D low)
   - `SetColumnAddress(page)` → bytes `[page & 0xF, 0x10 | ((page & 0x70) >> 4)]` (C/D low)
   - C/D high, then 16 data bytes = FB bytes `[page*16 .. page*16+16]` (full-duplex TX, dummy RX).
   Each transfer is awaited by **polling** the UDMA busy bits (no IRQ is used for the display;
   `event_channel = None`).
3. Pixel↔wire mapping (derived): FB byte `j` of chunk `c` holds pixels `x=8j..8j+7`, `y=c`; it is written as SH1107
   data byte to **column `c+j`, page 0**; memory bit `n` = SH1107 `D n` (MSB-first on the wire maps memory bit 7→D7).
   SH1107 GDRAM byte `Dn` → COM row `page*8+n`. Init sets `SetCOMScanDirection(Inverted)` (0xC8),
   `SetSegmentReMap(false)` (0xA0), `SetDisplayMode(WhiteOnBlack)` (0xA7 = inverse video: RAM 1 = pixel OFF/dark).
   Net effect: memory bit 1 → dark pixel, matching the `Mono` enum above.
   **Emulation recommendation: model the SH1107 as a device** (GDRAM 128 cols × 16 pages, column/page address
   counters, the command set below, C/D pin state) rather than reverse-engineering the transpose.
4. SH1107 command encoding actually used (`sh1107.rs` `Command::encode`, vendored from
   https://github.com/ithinuel/sh1107-rs): SetColumnAddress `[lo, 0x10|hi]`, AddressMode `0x20|m`,
   Contrast `0x81 v`, SegmentReMap `0xA0|r`, MultiplexRatio `0xA8 v`, ForceEntire `0xA4|s`,
   DisplayMode `0xA6|m`, DisplayOffset `0xD3 v`, DCDC `0xAD 0x80|v`, DisplayOnOff `0xAE|s`,
   PageAddress `0xB0|p`, COMScan `0xC0|d`, ClkDiv `0xD5 v`, ChargePeriods `0xD9 v`, VCOMH `0xDB v`,
   StartLine `0xDC v`, RMW start/end `0xE0/0xEE`, Nop `0xE3`.
5. Init sequence (sent at boot by `bao-video`): DisplayOff, DCDC=0, StartLine=0, Offset=0, Contrast=0x3F,
   AddressMode=**Column**, SegmentReMap=false, COMScan=Inverted, Multiplex=128, ClkDiv{div=1,osc=5},
   ChargePeriods{pre=2,dis=2}, VCOMH=0x35, Page=0, ForceEntire=false, WhiteOnBlack; clear FB to all-1s; draw;
   DisplayOn. Boot logo then blitted (`ux_api::bitmaps::baochip128x128`).
6. Power control: `powerdown()` = assert periph-reset, C/D low, OLED_PON low. `powerup()` = reverse, then `init()`.

### 1.4 Register-level details (UDMA SPIM + IFRAM)
- **IFRAM0**: base `0x5000_0000`, len 128 KiB. The display DMA region is carved out at
  `DISPLAY_IFRAM_ADDR = 0x5000_0000 + 0x2_0000 − 5*0x1000 = ` **`0x5001_B000`** (2 pages: `0x5001_B000–0x5001_CFFF`).
  Layout inside: TX buffer = 2048 B FB + 256 B "sideband" (SH1107 commands staged here by `send_command`),
  then RX dummy 2048 B, then a 16-byte UDMA command buffer at the tail.
  (`board/baosec.rs:38`, `sh1107.rs:223-241`). IFRAM1 (`0x5002_0000`, 128 KiB) is used by the camera, not the LCD.
- **UDMA SPIM channel 2** registers, base **`0x5010_7000`** (`utralib` `udma_spim_2`):
  | Offset | Reg | Notes |
  |---|---|---|
  | 0x00 | RX_SADDR | physical IFRAM address (written as full 32-bit addr) |
  | 0x04 | RX_SIZE | bytes |
  | 0x08 | RX_CFG | bit4 EN, bit6 CLR, bit7 BACKPRESSURE, bits[2:1] datasize |
  | 0x10 | TX_SADDR / 0x14 TX_SIZE / 0x18 TX_CFG | same layout |
  | 0x20 | CMD_SADDR / 0x24 CMD_SIZE / 0x28 CMD_CFG | the "reg-ception" command-list channel |
  | 0x30 | STATUS | |
  - Driver writes SADDR←physical IFRAM pointer, SIZE←bytes, CFG←`EN|BACKPRESSURE|size` (`udma_enqueue`,
    `libs/bao1x-hal/src/udma/mod.rs:263`). **Busy = CFG.EN still set; HW clears EN on completion** (`udma_busy`).
    Everything is polled — no display IRQ to emulate.
  - CMD channel consumes a list of 32-bit uDMA-SPIM opcodes (`libs/bao1x-hal/src/udma/spim.rs:116-198`):
    `Config=0<<28`, `StartXfer=1<<28|cs`, `SendCmd=2<<28`, `SendAddr=3<<28`, `Dummy=4<<28`,
    `Wait=5<<28|code`, `TxData=6<<28`, `RxData=7<<28`, `RepeatNext=8<<28`, `EndXfer=9<<28|evtgen`,
    `EndRepeat=10<<28`, `RxCheck=11<<28`, `FullDuplex=12<<28 | words<<21 | endian<<26 | (bpw-1)<<16 | (len-1)`.
    The display path only uses `Config`, `StartXfer(cs0)`, `FullDuplex`, `EndXfer` (+ `Wait` never, sot/eot=0).
  - **Emulation shortcut**: when CMD CFG.EN is set, parse the command list; when TX CFG.EN is set with an active
    FullDuplex/TxData, stream TX_SIZE bytes from IFRAM TX_SADDR to the virtual SH1107 (tagging each byte with the
    current C/D GPIO state = IOX GPIOOUT PC2), copy garbage/zeros into the RX region, then clear EN on all banks.
- **UDMA global clock**: `udma_ctrl` @ `0x5010_0000`: `REG_CG` (0x00, per-periph clock gate bit — driver sets it),
  `REG_CFG_EVT` (0x04), `REG_RST` (0x08). Can be treated as write-and-forget.
- Chip-level register docs: https://ci.betrusted.io/bao1x/ (generated docs live in repo at
  `baochip-1x/rtl/scripts/headergen/output/doc/_build/html/`, e.g. `udma_spim_2`).

### 1.5 OS-level display path (context, not hardware)
- `bao-video` server (`xous-core/services/bao-video/src/main.rs`) owns the panel; registers as
  `SERVER_NAME_GFX = "_Graphics_"` (`libs/ux-api/src/service/api.rs`). Apps draw via `ux-api` **minigfx** primitives
  which are marshalled into `GfxOpcode` IPC messages (`Flush`, `Clear`, `Line`, `Rectangle`, `DrawTextView`, …).
  The vault UI (`dc34-vault/src/ux.rs`) and `modals` (built with `no-gam` on bao1x) both go through this.
  There is **no GAM** on the badge (`modals` feature `no-gam`).
- A graphical **panic handler** re-owns the raw SPIM registers (`sh1107.rs to_raw_parts`, `bao-video/src/panic.rs`).
- Prior art for a host-side display model: `xous-core/services/bao1x-emu/src/display.rs` (minifb window,
  used by the `hosted-baosec` build where the apps run natively on a PC — useful reference, but it does **not**
  emulate registers; our WASM emulator must emulate §1.3/§1.4).

---

## 2. Buttons

### 2.1 Physical buttons (from schematic + help page)
Six UI keys total, on `dc34-core-hw/ux.kicad_sch`:
- **1× Haoyu TS-1513B** "1-D directional switch with center press" (SW2) → **Up / Down / Select** (select = pressing
  the rocker in; firmware comment: "press in on jog dial").
- **3× SW_Push** (SW3, SW4, SW5) wired to row R1 → **Left / Center / Right**. The help page
  (https://defcon.org/34b) calls them "left button", "right button", "middle button";
  **"middle button activates the camera"** (QR scanning).
- **Reset**: "Reset is the flat panel on the lower right hand edge" (defcon.org/34b). Schematic nets
  `PRST_N` / `AORSTN` / `JT.TRST_PRST` — a chip reset, not a GPIO key. "Hold any button while pressing reset"
  enters UF2 update mode; the bootloader detects that via GPIO matrix scan (see 2.3).

### 2.2 Matrix wiring & firmware key map
2 rows × 3 columns on port **PF** (`board/baosec.rs` `setup_kb_pins` / `setup_kpc_pins`):

| | PF2 = KB_C0 | PF3 = KB_C1 | PF4 = KB_C2 |
|---|---|---|---|
| **PF6 = KB_R0** | Down | Select | Up |
| **PF7 = KB_R1** (shared w/ JTAG TDI) | Right | Left | Center |

- **Active-low**: pressed key shorts column to the driven-low row. Columns have pull-ups enabled in GPIO mode;
  in KPC mode the DKPC drives/senses per its scan state machine.
- Key→char mapping in the OS keyboard service (`services/bao1x-hal-service/src/servers/keyboard.rs:128`):
  `↓ ↑ ← →`, Select → `'∴'`, Center → `'🔥'` (deliberately *not* `'\r'`). Vault: `'🔥'` → camera/QR mode
  (`dc34-vault/src/main.rs:410`), `'←'`/`'→'` → show nonce QR (per README conference-mode flow).

### 2.3 Read path A — GPIO polling (bootloader / update mode only)
`board/baosec.rs scan_keyboard()`: rows PF6/PF7 = GPIO outputs (idle high), cols PF2/3/4 = GPIO inputs with pull-up.
Drive one row low, read columns via **IOX SFR_GPIOIN**, low = pressed. Used by baremetal/loader code to detect
"any key held at reset". Same IOX registers as §3 below.

### 2.4 Read path B — DKPC hardware keypad controller (normal Xous runtime)
Setup in `services/bao1x-hal-service/src/servers/keyboard.rs` (`keyboard_service()`):

- `ao_sysctrl` @ **`0x4006_0000`**: write `SFR_IOX` (offset **0x60**) = 1 → connect PF pins directly to the KP unit;
  write `CR_WKUPMASK` (offset 0x08) = 0x3F.
- **DKPC @ `0x4006_4000`** (docs: `baochip-1x/rtl/scripts/headergen/output/doc/dkpc.rst`; RTL:
  `baochip-1x/rtl/modules/ao/rtl/dkpc.sv`):
  | Offset | Reg | Firmware value / meaning |
  |---|---|---|
  | 0x00 | SFR_CFG0 | KPOPO0=1,KPOPO1=0,KPOOE0=0,KPOOE1=1,DKPCEN=1 → written 0x19 (phase0 drive-high-tristate, phase1 drive-low) |
  | 0x04 | SFR_CFG1 | STEP=2, FILTER=2, CNT1MS=4 (scan timing/hw debounce) |
  | 0x08 | SFR_CFG2 | 0x4005_0301 → ~24 ms full-matrix scan rate |
  | 0x0C | SFR_CFG3 | 0xFFFF_0000 = fall-detect enable[15:0] all nodes, rise-detect off |
  | 0x10 | SFR_SR0 (RO) | **live debounced matrix state**: bits[15:0] = `kpnodereg`, bit index = `row*4 + col`, **0 = pressed**; bits[19:16] = raw KPI[3:0] |
  | 0x14 | SFR_SR1 (RO) | bit0 = event FIFO non-empty |
  | 0x20–0x3F | event FIFO (RO, `apb_buf2`) | each read **pops**: `{tikcnt[20:5]<<16, evidx[4:0]}`; `evidx = row*4+col` on rise, **`+ 0x10` on fall (key press)** |
- So a **key press** pops FIFO values (low byte): **0x10 Down, 0x11 Select, 0x12 Up, 0x14 Right, 0x15 Left,
  0x16 Center** (matches the comment table at `board/baosec.rs:438-446`; key release would be 0x00+pos but rise
  events are disabled). `kpc_sr1_to_key()` / `kpc_sr0_to_key()` do this decode.
- Matrix geometry is 4×4-capable (KPOC=KPIC=4); the badge uses only rows 0–1, cols 0–2 → bit/evidx positions
  {0,1,2,4,5,6}. (Position 9 = an accelerometer-wakeup "Accel" key behind the `accel-kbd` feature — not in DC34 builds.)
- **IRQ chain**: DKPC event → `ao_sysctrl.SFR_AOFR` (offset **0x40**) bit 3 `kpc_interrupt` (W1C-ish: firmware
  writes the value back to clear) → `IRQARRAY2` @ **`0xE001_0000`** bit **14** (`AoInt`):
  registers `EV_SOFT` 0x00, `EV_EDGE_TRIGGERED` 0x04, `EV_POLARITY` 0x08, `EV_STATUS` 0x0C, `EV_PENDING` 0x10
  (write-back-to-clear), `EV_ENABLE` 0x14. Keyboard service sets edge-triggered + polarity for bit 14, enables it,
  and claims **external interrupt #2** (`IRQARRAY2_IRQ = 2`).
- **Software debounce/repeat on top**: interrupt fires on any noise before the HW filter settles, so the service
  reads SR1 (pop key-down), then SR0 for currently-held keys; key-up inferred when the bit returns to 1
  (`KEYUP_DELAY_MS = 80`); auto-repeat 500 ms delay / 80 ms rate in software (`KeyTracker`).
- **Xous API that apps see**: `bao1x_api::keyboard::Keyboard` (`libs/bao1x-api/src/keyboard.rs`) → server
  `SERVER_NAME_KBD`. Apps `register_listener(server_name, opcode)` and receive scalar IPC messages whose args are
  Unicode `char`s (`'↑','↓','←','→','∴','🔥'`), up to 4 per message. `inject_key()` (opcode 6) injects chars —
  used by the debug UART/serial console with escape-sequence translation (`ESC[A`→'↑' etc., `ESC[1~`→'∴').
  This is also the easiest injection point if we ever shortcut emulation at the service level.
- There is no keyboard matrix beyond this 2×3; no keymap variants (`GetKeyMap` hard-returns Dvorak as a stub).

---

## 3. IOX (GPIO) block — needed for C/D pin, OLED power, matrix scan, misc
Base **`0x5012_F000`**, 6 ports × 16 pins (`IoxPort` PA=0 … PF=5). 32-bit registers, 1 bit/pin unless noted
(`utralib` `iox`, accessor code `libs/bao1x-hal/src/iox.rs`):

| Offset | Register(s) | Purpose |
|---|---|---|
| 0x00–0x2C | SFR_AFSEL CRAFSEL0–11 | 2 regs/port, **2 bits/pin**: 0=GPIO, 1=AF1, 2=AF2, 3=AF3 |
| 0x100–0x11C | SFR_INTCR CRINT0–7 | per-pin interrupt config |
| 0x120 | SFR_INTFR | interrupt flags |
| 0x130–0x144 | **SFR_GPIOOUT CRGO0–5** | output value, one reg per port, bit = pin |
| 0x148–0x15C | SFR_GPIOOE CRGOE0–5 | output enable |
| 0x160–0x174 | SFR_GPIOPU CRGPU0–5 | pull-up enable |
| 0x178–0x18C | **SFR_GPIOIN SRGI0–5** | input value, one reg per port (what `get_gpio_pin_value` reads) |
| 0x200 | SFR_PIOSEL | BIO co-processor pin mux (bits map PB0–15 → 15–0, PC0–15 → 16–31) |
| 0x230+ | SCHMITT/SLEW/DRVSEL (2 bits/pin) | pad config |

Minimum viable GPIO model for screen+buttons: GPIOOUT/GPIOOE/GPIOPU/GPIOIN per port + AFSEL storage; reflect
GPIOOUT→GPIOIN for output pins; external inputs (KB cols, VBUS PA4, etc.) driven by the emulator's input model.

---

## 4. Other human-visible hardware (brief, for later)
- **LEDs**: addressable **WS2812** string (net `WS2812_DRV`), driven by the **BIO** RISC-V co-processor, not plain
  GPIO. The whole "light pattern mixing" game lives here: `dc34-console/src/leds.rs`, `dc34-api/src/lib.rs`
  (Haploid/gamete color genes). Emulate later via BIO CPU + WS2812 shift-out, or stub.
- **Camera**: **GC2145** module (schematic `LML-GC2145-66DQR`), configured over I2C0 (0xFB/0x78), pixel data via the
  UDMA **CAM** peripheral (PB2–PB10), MCLK from PWM timer ch3 @ PA3 (lite), PWDN = PA5 (lite), 30 pages of IFRAM1 as
  frame buffer, completion IRQ via IRQARRAY8 (external IRQ #8, `CAM_RX` bit). Used for QR scanning in `bao-video`
  (`IMAGE_WIDTH=256 × IMAGE_HEIGHT=240`, 8-bit gray). Center button ('🔥') triggers it.
- **Backlight**: none — OLED is emissive. Brightness only via SH1107 contrast (0x81).
- **Vibration**: none on bao1x (`Keyboard::set_vibe` is an explicit no-op, `keyboard.rs:150`).
- **Accelerometer**: LIS2HH12 on I2C — used to detect face-down orientation and flip 🔼/🔽 injection
  (`dc34-console/src/power.rs`); optional.
- **Power/PMIC**: AXP2101 on I2C (full baosec only); badge-lite uses simpler power (PF0 = DCDC2/power-off,
  PA4 = VBUS sense). Reset button = chip reset (§2.1).

---

## 5. Emulator checklist (screen + buttons working end-to-end)
1. **IFRAM0** RAM at `0x5000_0000` (128 KiB). Display staging lands at `0x5001_B000`.
2. **UDMA SPIM ch2** @ `0x5010_7000`: RX/TX/CMD bank registers; on CFG.EN consume command list + stream TX bytes;
   clear EN when "done" (driver only polls, no IRQ needed). UDMA global CG @ `0x5010_0000` can be a dummy.
3. **Virtual SH1107**: bytes from SPIM2-TX tagged by C/D = IOX GPIOOUT PC2; command set per §1.3; GDRAM 128×16
   pages; render with inverse-video (0xA7: RAM 1 = dark) + inverted COM scan (0xC8); respect 0xAE on/off,
   0xA4 force-on, contrast ignored visually.
4. **IOX** @ `0x5012_F000`: GPIOOUT/OE/PU/IN + AFSEL (see §3). Inputs to drive: none needed for keys when DKPC is
   active (keys bypass IOX via SFR_IOX=1), but the loader's GPIO matrix scan needs KB rows/cols wired through IOX:
   GPIOIN PF bits 2,3,4 = column states; emulate pressed key = (column bit 0 when its row GPIOOUT bit is 0).
5. **DKPC** @ `0x4006_4000`: honor CFG0/CFG3 writes; maintain 16-node state from the emulator's 6-key input
   (node = row*4+col, 0 = pressed → SR0); on press (fall) push `{0x10+pos}` into the FIFO readable at 0x20,
   set SR1 bit0, and raise the interrupt.
6. **ao_sysctrl** @ `0x4006_0000`: SFR_IOX (0x60) store; SFR_AOFR (0x40) bit3 set on DKPC event, write-to-clear.
7. **IRQARRAY2** @ `0xE001_0000`: EV_PENDING/ENABLE/EDGE/POLARITY; when AOFR bit3 && ENABLE bit14 → assert
   **external interrupt 2** to the CPU; clear on write-back to EV_PENDING.
8. Then the OS keyboard service turns that into `'↑' '↓' '←' '→' '∴' '🔥'` chars for apps — no further emulation
   needed at the Xous services layer.

### Key source URLs
- https://github.com/bunnie/dc34-vault (UI app; conference-mode button flow in README; `'🔥'`→camera in `src/main.rs`)
- https://github.com/bunnie/dc34-console (power.rs keyboard listener; README)
- https://github.com/bunnie/dc34-api (LED/light-pattern API only)
- https://github.com/bunnie/dc34-core-hw (`ux.kicad_sch`: ER-OLED1.12-1W/SH1107, TS-1513B, SW3/4/5, KB_* nets)
- https://github.com/betrusted-io/xous-core @ 616bf65f — `libs/bao1x-hal/src/sh1107.rs`, `libs/bao1x-hal/src/board/baosec.rs`,
  `libs/bao1x-hal/src/udma/spim.rs`, `services/bao1x-hal-service/src/servers/keyboard.rs`,
  `services/bao-video/src/main.rs`, `libs/ux-api/src/{platform/baosec.rs,service/api.rs}`, `utralib/src/generated/bao1x.rs`
- https://github.com/baochip/baochip-1x — `rtl/modules/ao/rtl/dkpc.sv`, `rtl/scripts/headergen/output/doc/dkpc.rst`
- https://ci.betrusted.io/bao1x/ — SoC peripheral register autodocs
- https://defcon.org/34b — badge help page (button labels, reset location, update mode)
- https://github.com/ithinuel/sh1107-rs — origin of the SH1107 command vocabulary

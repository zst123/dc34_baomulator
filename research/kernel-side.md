# Kernel-side research: what the Xous kernel + dc34 services need from the emulator

Scope: everything AFTER the loader hands off to the kernel (S-mode, satp Sv32,
entry 0xffd006e8, args at 0xffc00000). Source base: `xous-core` rev
`616bf65f6e379165464f50b1e79ec42aff77a683` (exact rev pinned by both dc34 repos'
Cargo.lock), plus `baochip/dc34-vault` and `baochip/dc34-console` HEADs.
Build features for dc34: `board-baosec` + `oem-baosec-lite`
(dc34-vault/Cargo.toml:41,120-127). Process list in xous.uf2: xous-swapper,
keystore, xous-ticktimer, xous-log, xous-names, usb-bao1x, bao1x-hal-service,
modals, pddb, bao-video, dc34-console, dc34-vault.

NOTE: dc34 does NOT run `graphics-server`; `services/graphics-server/src/backend/bao1x.rs`
is the baosec *memory-LCD* (536-line) backend, a different target. The dc34 display
path is `bao-video` + `bao1x_hal::sh1107::Oled128x128`.

---

## 1. Kernel init: exact hardware the kernel touches at boot

Kernel `init()` (kernel/src/main.rs:45-70) → `arch::init()` + `platform::init()`.

- `arch::init()` (kernel/src/arch/riscv/mod.rs:37-60): **only** `sie.ssoft` +
  `sie.sext` (with `bao1x` feature the precursor WFI-block mapping is cfg'd out).
  The kernel **never programs IRQARRAYn or the ticktimer**. Userspace drivers own
  IRQARRAY registers; xous-ticktimer owns the ticktimer.
- `arch::idle()` (kernel/src/arch/riscv/mod.rs:64-95): `wfi`, then
  `sstatus.sie` set+clear to drain interrupts. Emulator must wake WFI on
  (0xDC0 & 0x9C0) != 0 while sie is set.
- `platform::init()` (kernel/src/platform/bao1x/mod.rs:51-72) → `rand::init()` +
  (debug builds) `uart::init()`:
  - `rand::init()` (kernel/src/platform/bao1x/rand.rs:57-103): maps TRNG
    (HW_TRNG_BASE) at VA 0xffce0000, then `Trng::setup_raw_generation(256)`
    (libs/bao1x-hal/src/sce/trng.rs:118-138) writes, in order:
    - `SFR_CRSRC  = 0x1f` (LOW_FREQ_EN|HIGH_FREQ_EN|LOW_FREQ_SRC_MASK)
    - `SFR_CRANA  = 0xffff` (all analog generators on + valid)
    - `SFR_PP     = 0x2` (PARITY_FILTER_EN)
    - `SFR_OPT    = 0x1_0000` (TrngB)
    - `SFR_CHAIN_RNGCHAINEN0..3 = 0xffffffff`
    Then seeds ChaCha8: 8× `get_u32()` + 64× `get_u32()` + 2× in main.rs:68-69.
    Each `get_raw()` (trng.rs:148-177) spins
    `while SFR_SR & bit30(BUFREADY) == 0 {}` then reads `SFR_BUF`, 16 times +
    2 guardband reads. **Hang risk if SFR_SR bit30 ever reads 0.**
    Emulator already: bit30 always set, SFR_BUF = PRNG. OK.
  - `uart::init()` (kernel/src/platform/bao1x/uart.rs:30-71): maps DUART at VA
    0xffcf0000; `putc` spins `while SFR_SR != 0 {}` then writes `SFR_TXD`.
    Emulator DUART SFR_SR reads 0. OK.
- Kernel virtual mappings it creates for itself (top 4 MiB, shared page):
  TRNG @0xffce0000, DUART @0xffcf0000 (kernel/src/platform/bao1x/{rand,uart}.rs).
  No other device touched by the kernel at boot.

---

## 2. Interrupt delivery: 0x9C0/0xDC0 semantics + who claims what

Kernel side (kernel/src/arch/riscv/irq.rs, kernel/src/irq.rs):

- `sim` = CSR **0x9C0** (S interrupt mask), `sip` = CSR **0xDC0** (S pending).
  Mask is **set-to-enable** ("inverse logic", irq.rs:101). Bit N = IRQARRAYn
  aggregate line (N=0..19), 20=ticktimer, 21=susres, 22=mailbox, 23=mb_client,
  30=timer0 (research/bao1x-utra.rs:489,1989,2034,2077,2108).
- `claim_interrupt(irq_n)` → kernel `interrupt_claim` (kernel/src/irq.rs:71-90)
  stores (pid, fnptr, arg) and `enable_irq(n)` → `0x9C0 |= 1<<n`. The kernel
  **never writes IRQARRAYn EV_ENABLE** — each userspace driver maps its
  IRQARRAYn page (0xe0004000 + n*0x1000) and programs EV_ENABLE /
  EV_EDGE_TRIGGERED / EV_POLARITY / EV_SOFT itself.
- Trap (irq.rs:284-306): on SupervisorExternalInterrupt,
  `pending = sip_read() & sim_read()`; if a handler exists →
  `disable_all_irqs()` (SIM_BACKING saved, 0x9C0←0), then
  `make_callback_to(pid, fn, CallbackType::Interrupt(irq_no, arg))` — the ISR
  runs in **S-mode inside the claiming process's address space**. ISR return is
  an instruction-fetch page fault at magic address `RETURN_FROM_ISR` →
  `finish_isr()` → `enable_all_irqs()` restores 0x9C0.
- **Unhandled pending IRQ is masked** (kernel/src/irq.rs:43-49,
  "[!] Masked an unhandled IRQ") to stop IRQ storms. An emulator that
  spuriously asserts a line only costs that IRQ (logged), not a hang.
- Userspace handler idiom (all drivers): read `IRQARRAYn::EV_PENDING`, write
  the value back (W1C), `try_send_message` to own server with the pending bits
  (e.g. keyboard.rs:22-52, usb hw.rs:205-216, bao-video main.rs:180-192,
  hal-service main.rs:51-66).
- **CSR 0xBC0 (mim) written from userspace**: `UartIrq::new()`
  (libs/bao1x-hal/src/udma/uart.rs:335-337, via imports/riscv-0.5.6
  vexriscv/mim.rs → CSR 0xBC0) does `mim |= 1<<IRQARRAY5_IRQ` from the xous-log
  process (S-mode ISR setup). VexRiscv does not privilege-check these custom
  CSRs. **The emulator must accept 0xBC0/0xFC0 accesses from S-mode without
  trapping**, else xous-log dies at boot and every service stalls in
  `log_server::init_wait()`.

IRQ claims at boot (process → irq → IRQARRAY → event bits):

| Process | IRQ | Block | Event line(s) | Source |
|---|---|---|---|---|
| usb-bao1x | 1 | IRQARRAY1 @0xe0005000 | bit0=corigine UDC, bit1=EV_SOFT | usb-bao1x/src/hw.rs:132-156 |
| bao1x-hal-service (kbd) | 2 | IRQARRAY2 @0xe0010000 | bit14=AoInt (AOFR bit3), edge/rising | servers/keyboard.rs:233-244, kpc_aoint.rs:29-44 |
| xous-log | 5 | IRQARRAY5 @0xe0013000 | UART2_RX | udma/uart.rs:320-395 |
| bao-video | 8 | IRQARRAY8 @0xe0016000 | CAM_RX | bao-video/main.rs:386-407 |
| bao1x-hal-service (iox) | 10 | IRQARRAY10 @0xe0006000 | IOXIRQ | hal-service/main.rs:248-276 |
| xous-ticktimer | 20 | TICKTIMER @0xe001b000 | alarm | ticktimer impl:154-170 |
| bao1x-hal-service (os timer) | 30 | TIMER0 @0xe001c000 | zero | hal-service/main.rs:217-246 |

---

## 3. Ticktimer + timer0

### xous-ticktimer (services/xous-ticktimer/src/platform/bao1x/implementation.rs)
- Maps TICKTIMER @0xe001b000; `init()` claims IRQ 20; `reset()` writes
  `CONTROL_RESET=1` then `CONTROL=0` (impl:172-175).
- **TICKS_PER_MS = 1** (impl:1): TIME0/TIME1 is a 64-bit **millisecond** counter.
- For `board-baosec`/`board-dabao` it writes
  `CLOCKS_PER_TICK = (DEFAULT_FCLK_FREQUENCY/2)/(1000) = 350_000`
  (impl:117-126; DEFAULT_FCLK=700 MHz, bao1x-api offsets/baosec.rs:42).
  Emulator must accept the write; keep TIME in ms regardless.
- `schedule_response` (impl:208-228): EV_ENABLE_ALARM=0 →
  MSLEEP_TARGET1/0 = target ms → EV_PENDING_ALARM=1 (clear) → EV_ENABLE_ALARM=1.
  Hardware: when TIME ≥ MSLEEP_TARGET → EV_PENDING alarm set → IRQARRAY20
  line0 → 0xDC0 bit20 → SEI.
- IRQ handler (impl:45-81): replies to the blocked sleeper, EV_ENABLE_ALARM=0,
  EV_PENDING_ALARM=1 (W1C), sends itself `RecalculateSleep`.
- SYSTEM_TICK_INTERVAL is **not** a ticktimer concept; it's timer0 (below).

### TIMER0 / OS preemption (bao1x-hal-service/src/main.rs:217-246,610-617)
- Programs `LOAD=RELOAD=(DEFAULT_FCLK/1000)*SYSTEM_TICK_INTERVAL_MS`
  = 700_000_000/1000 × **10 ms** = **7_000_000**
  (SYSTEM_TICK_INTERVAL_MS=10, libs/bao1x-api/src/lib.rs:41).
- `EN=1` immediately; **EV_ENABLE=0 at boot** ("timer is OFF at boot to help
  insure processes 2 & 3 get larger time slices", main.rs:243-246), later
  toggled by `HalOpcode::SetPreemptionState` (main.rs:610-617; bao-video
  disables preemption during QR capture).
- Handler `timer_tick` (main.rs:69-79): rsyscall `ReturnToParent(PID1)` (forces
  reschedule), then `EV_PENDING_ZERO=1` (W1C). Emulator: periodic → EV_PENDING
  bit0 → IRQARRAY30 line0 → 0xDC0 bit30 when EV_ENABLE=1.

---

## 4. Display: SH1107 via bao-video

Driver: libs/bao1x-hal/src/sh1107.rs (Oled128x128) used by
services/bao-video/src/main.rs:229-241.

### Pins (board/baosec.rs:64-126, 255-305, 506-519)
- SPIM **channel 2** (UDMA SPIM2 @0x50107000), CS0, 2 MHz from perclk/2=50 MHz
  (sh1107.rs:212-243), `SpimEndian::MsbFirst`.
- IOX port C: **CLK=PC0 AF2, SD0(MOSI)=PC1 AF2, CSN0=PC3 AF2** (hw-driven CS via
  UDMA), **C/D=PC2 plain GPIO output** (`setup_display_pins`, baosec.rs:79-126).
- OLED power = **PC4** GPIO output (`setup_oled_power_pin`, baosec.rs:506-519).
  Configured but **not driven at bao-video boot** (loader already powered the
  panel; only powerdown() drives it low).
- Peripheral reset = **PA6** on oem-baosec-lite (assert = drive **HIGH**,
  baosec.rs:269-304). Only used by powerdown/powerup, not at boot.
- IFRAM staging: `DISPLAY_IFRAM_ADDR = IFRAM0 + 128KiB - 5*4096 = 0x5001B000`
  (baosec.rs:38; IFRAM0 @0x50000000 len 0x20000). Layout: 2048 B framebuffer +
  2048 B dummy-RX + 256 B sideband cmds + 16 B UDMA cmd; 2 pages mapped.

### Init sequence (sh1107.rs:458-494)
Each command = C/D low (PC2=0), txrx_data_async_from_parts + txrx_await
(polls `udma_busy(Tx|Rx|Custom)` = UDMA ch SADDR/SIZE==0, spim.rs:496,657-700):
`AE` (off), `AD 80` (DCDC off), `DC 00` (start line), `D3 00` (offset),
`81 3F` (contrast), `20 01` (**column address mode**), `A0` (no seg remap),
`C8` (COM scan inverted), `A8 7F` (mux 128), `D5 60` (clk div),
`D9 22` (pre/discharge 2/2), `DB 35` (VCOMH), `B0` (page 0), `A4` (RAM
display), `A7` (white-on-black). Then fb=0xFF, full draw(), then `AF` (on).

### Frame write, `draw()` (sh1107.rs:519-551)
- 2048-byte fb copied to IFRAM, then **128 chunks × 16 bytes**; per chunk:
  cmd `B0` (SetPageAddress 0), cmd column addr `[lo, 0x10|hi]` =
  SetColumnAddress(chunk), then C/D high (PC2=1) and 16 data bytes.
  Each phase waits for UDMA completion.
- `GfxOpcode::Flush` → `display.redraw()` → `draw()` (bao-video main.rs:759-764).
- Boot output: `init(); clear(); draw();` then baochip 128×128 boot logo
  blit+redraw (bao-video main.rs:229-241).
- Emulator consequences: UDMA SPIM must drain TX, **dummy-RX**, and the
  Custom(cmd) bank to SADDR/SIZE=0 for every transaction (txrx_await spins on
  all three, spim.rs:693-700). Already true from the loader phase. C/D comes
  from IOX PC2 (GPIOOUT&OE). No SH1107 behavior beyond what the loader used.

### Camera at bao-video boot (dc34-relevant!)
The camera block (bao-video main.rs:274-377) is gated only on
`not(hosted-baosec)` — **it runs on dc34 hardware** (oem-lite only skips the
AXP2101 PMIC setup, main.rs:281, and uses cam_clk=PA3):
- PWM block @0x50120000: REG_CH_EN, REG_TIM0_* (MCLK 24 MHz-ish), raw write at
  base+2 (main.rs:309-324).
- IOX setup PF9/PA1/PA2 inputs, PA3 AF3 (cam clk), camera PWDN pin via
  `setup_camera_pins`.
- **GC2145 init over I2C at boot**: `cam.read_id(&mut i2c)` +
  `cam.init(&mut i2c, Res320x240)` (main.rs:348-356). Tolerates NAK/wrong IDs
  (gc2145.rs:289-295 just logs pid/mid; init pokes unconditionally).
- Claims IRQARRAY8_IRQ=8, EV_ENABLE_CAM_RX=1 (main.rs:386-407).
- Then powers camera back down. Frames only captured on `AcquireQr` opcode
  (button-driven), never at boot.

---

## 5. Keyboard: DKPC → AO_SYSCTRL → IRQARRAY2

Service thread: bao1x-hal-service/src/servers/keyboard.rs:178-294.

- Pins: PF6/PF7 (rows), PF2/3/4 (cols) as **AF1 inputs** (`setup_kpc_pins`,
  baosec.rs:360-390).
- AO_SYSCTRL @0x40060000:
  - `SFR_IOX` (reg 24 = **0x60**) = **1** — routes PF pads directly to the KPC
    unit (keyboard.rs:195).
  - `CR_WKUPMASK` (reg 2 = 0x08) = 0x3F (keyboard.rs:196).
- DKPC @0x40064000 register programming (keyboard.rs:202-217):
  - `SFR_CFG0 = 0x19` (KPOPO0=1, KPOOE0=0 tri-state high phase, KPOOE1=1,
    DKPCEN=1)
  - `SFR_CFG1 = 0x0004_0202` (CFG_STEP=2, CFG_FILTER=2, CFG_CNT1MS=4)
  - `SFR_CFG2 = 0x40_05_03_01` (~24 ms scan rate)
  - `SFR_CFG3 = 0xFFFF_0000` (fall[15:0]|rise[15:0] detect)
  - `SFR_CFG4 = 256` (deep-sleep debounce interval)
  - Drain: `while SFR_SR1 (0x14) != 0 { read base+8 (0x20) }` (keyboard.rs:219-224).
- IRQ chain: DKPC event → AO_SYSCTRL **SFR_AOFR (0x40) bit3** (kpc_interrupt,
  kpc_aoint.rs:8-26) → IRQARRAY2 line **14** (`IrqMapping::AoInt=14`,
  kpc_aoint.rs:29-44) → CPU IRQ 2. Setup: EV_EDGE_TRIGGERED=1<<14,
  EV_POLARITY=1<<14, EV_ENABLE=1<<14 (keyboard.rs:242-244); claim IRQ 2
  (kpc_aoint.rs:88-95).
- On IRQ: ISR clears IRQARRAY2 EV_PENDING (W1C), sends HandlerTrigger; service
  thread then (keyboard.rs:458-539):
  - `if SFR_SR1 (0x14) != 0`: read FIFO @ **0x20** (`base().add(8)`), map low
    byte: **0x10=Down, 0x11=Select, 0x12=Up, 0x14=Right, 0x15=Left,
    0x16=Center** (kpc_sr1_to_key, baosec.rs:486-499).
  - `SFR_SR0 (0x10)` = debounced live state, **bit clear = pressed**, mask
    0x7F; node bits 0,1,2 (row0), 4,5,6 (row1) (kpc_sr0_to_key,
    baosec.rs:454-478). Emulator dkpc: node=row*4+col matches.
  - Clear AOFR by writing raw value back (W1C) (keyboard.rs:488-489).
  - Key repeat: 500 ms delay / 80 ms rate (KEYUP_DELAY_MS=80, keyboard.rs:19).
- Char map (keyboard.rs:128-144): ↑ ↓ ← →, Select='∴', Center='🔥'
  (fire; '\r' reserved for shell). Injected chars go to registered listeners
  (bao-video as GfxOpcode::KeyPress forwarder, then dc34-vault/console).

---

## 6. USB (usb-bao1x): minimal UDC stub behavior

UDC (Corigine) registers: base 0x50200000 + `CORIGINE_DEV_OFFSET`=0x400
(libs/bao1x-hal/src/usb/utra.rs:198). Boot sequence
(services/usb-bao1x/src/main.rs:100-151, hw.rs:132-156,
libs/bao1x-hal/src/usb/driver.rs:1199-1506):

1. `reset()`: 18 "magic" writes at base+0x84..0x110 (driver.rs:1214-1257), then
   `USBCMD.SOFT_RESET(bit1)=1` and **spin `while USBCMD.SOFT_RESET != 0`**
   (driver.rs:1261-1265). USBCMD @0x50200420.
2. `init()`: zero 5 IFRAM pages (CRG_UDC_MEMBASE = 0x50013000,
   board/baosec.rs:44-48), SOFT_RESET again (same spin), DEVCONFIG=0x80|FS|HS
   (0x50200410), EVENTCONFIG (0x50200414), event-ring regs
   (ERSTSZ/ERSTBA/ERDP @0x50200508-0x5020051C), IMAN (0x50200500), DCBAP,
   then `init_ep0()` → `issue_command(InitEp0)`:
   **spin `while CMDCTRL.ACTIVE(bit0) != 0`, then write CMDPARA0/1 + CMDCTRL,
   spin again until ACTIVE==0, require STATUS==0** (driver.rs:1508-1537).
   CMDCTRL @0x50200478.
3. `start()`: USBCMD |= RUN_STOP|INT_ENABLE|SYS_ERR_ENABLE, IMAN_IE=1,
   `set_addr(0)` → another CMDCTRL command, `update_current_speed()` reads
   PORTSC @0x50200430 (speed Unknown is handled, driver.rs:1654-1674).
4. Claims IRQ 1 (irqarray1), EV_ENABLE = 0x3 (bit0 corigine, bit1 soft);
   software kicks via `EV_SOFT_TRIGGER` bit1 (hw.rs:158-161). Only other spin:
   EPRUNNING (0x50200464) during transfers — never happens while unplugged.

**Minimal "no USB plugged" stub** (sufficient to idle the service):
- USBCMD.SOFT_RESET: self-clears (write 1 → reads 0).
- CMDCTRL: on write with ACTIVE=1 → complete command: ACTIVE reads 0 on next
  read, STATUS (bits 19:16) reads 0 (success). Type values: 0=InitEp0,
  1=UpdateEp0, 2=SetAddr, others accept.
- EPRUNNING reads 0. PORTSC reads 0 (or CCS=0). IMAN/ERDP/ERST/DEVCONFIG/
  MAGIC area read-as-written. Never assert irqarray1 line 0.
- dc34-lite has no `unplug()` polling (cfg `not(oem-baosec-lite)`,
  hw.rs:165-166); VBUS sense is IOX PA4 GPIO + IOX IRQ in dc34-console, not
  the UDC. So the service genuinely idles with the stub above.

---

## 7. PDDB

- Region: SPI flash offset **PDDB_ORIGIN = 4 MiB** (0x40_0000), length 4 MiB
  (8 MiB flash − swap; bao1x-api offsets/baosec.rs:30-32; SPI_FLASH_LEN=8 MiB).
- Access model (gen2): PDDB maps the region as **virtual-only demand pages**
  at MMAP_VIRT_BASE+PDDB_LOC (pddb/src/backend/hw.rs:232-243); page-in is done
  by the **swapper** (flash_read over SPIM1 CS0 quad 0xEB); writes go through
  `swapper.write_page(vaddr, page)` IPC → SwapHal::flash_write
  (read-modify-write: 0x20 4K-sector erase + 0x02 page program,
  xous-swapper/src/platform/bao1x/hw.rs:193-278).
- Blank (0xFF) flash: mount fails **cleanly**; pddb's `pddb_mount` path offers
  a format via **modals radiobutton** ("PDDB did not mount; requesting format",
  pddb/src/main.rs:2610-2670). No hang — but the user must answer the modal
  (needs gfx+kbd working), and accepting formats ~4 MiB (or 256 KiB with
  key-testing) → large 0x20/0x02 traffic through the swapper. Refusing leaves
  PDDB unmounted; dc34-vault continues (`pddb.try_mount()`, then
  `pddb.get(DC34_DICT,...)` failures are handled).
- gen2 PDDB gets DNA/keys from **keystore** (not root-keys); keystore
  `ensure_system_init` (keystore/src/platform/baosec/store.rs:77-93) reads
  COREUSER STATUS (emulator reads 0 — fine) and, if OWC says uninitialized,
  writes ACRAM key slots via RRAM writes + TRNG (kernel SID randomness).

---

## 8. xous-swapper runtime behavior

- Registers via `SysCall::RegisterSwapper` (xous-swapper/src/main.rs:194);
  kernel swap machinery (kernel/src/swap.rs) forwards page-in/out and
  OOM/flash ops as **blocking userspace calls** (RETURN_FROM_SWAPPER magic,
  kernel irq.rs:380-430). **No IRQ claimed** — everything is polled SPIM.
- SwapHal (xous-swapper/src/platform/bao1x/hw.rs:30-82): SPIM **channel 1**,
  25 MHz / 50 MHz perclk, **quad mode** (loader left flash in QPI):
  - **SPI RAM (CS1)**: quad write cmd **0x38**, read via quad 0xEB-class
    command (`mem_ram_write`/`mem_read`, spim.rs:1355,1242,1253);
    IFRAM SPIM_RAM_IFRAM_ADDR = 0x5001E000 (baosec.rs:32).
  - **Flash (CS0)**: read 0xEB (quad), program **0x02** (page, 256 B),
    erase **0x20** (4 K sector), **0xD8** (64 K block, flash_erase_block),
    WREN 0x06, RDSR 0x05 (poll WEL bit1, WIP bit0 — bounded retry loops),
    RDID 0x9F, QPI-enter 0x35 (Macronix) (spim.rs:1084-1700).
    IFRAM SPIM_FLASH_IFRAM_ADDR = 0x5001C000 (baosec.rs:41).
- All SPIM waits are `udma_busy` spins (SADDR/SIZE==0) with **bounded**
  retries for mem_read (hw.rs:154-168, 3 retries) — no infinite hangs if UDMA
  channels complete.
- Crypto: AES-256-GCM-SIV in **software** (aes-gcm-siv crate) per page,
  nonce = swap_count‖pid‖ppage‖vpage (hw.rs:95-101). On this CPU the crate
  compiles to **aes32dsi/dsmi decrypt instructions** — the Zkn decrypt path
  MUST be KAT-verified (currently unverified per PROGRESS_LOG 2026-08-07).

---

## 9. dc34-console + dc34-vault startup

### dc34-console (dc34-console/src/main.rs)
1. `bao1x_hal::wdt::Wdt` enabled immediately, ~(50 MHz/2)×20 → 20 s
   (main.rs:18-22). NOTE: no `wdt` module exists in the pinned xous-core rev —
   deployed fw likely built from a nearby tree; WDT block is in the AOPERI
   region (@0x40061000). Emulator `wdg` read-as-written stub that never resets
   is acceptable.
2. `log_server::init_wait()` — needs xous-log (UDMA UART2 + IRQ5 + mim 0xBC0,
   §2).
3. sleep 500 ms, `shell::start_shell()` (REPL server), `leds::start_leds()`:
   **BIO** lightgenes (10 LEDs; dc34-console/src/bio/lightgenes). InitCore via
   bio service IPC (hal-service servers/bio.rs). Busy-waits are on
   **bio_bdma SFR_FLEVEL** (0x50124000): TX FIFO `LEVEL1 > 7` and RX drain
   `LEVEL2 != 0` — **reads must return 0/small, never ≥8 or 0xffffffff** or
   the LED thread hangs. `SFR_CTRL` write→readback expects the hw to ACK by
   clearing bits [11:4] and keeping [3:0] run-state (bio_hw.rs:160-180);
   bounded 1000-iter timeout + warning if stubbed wrong, so it won't hang.
4. USB serial input injection (usb-bao1x client).
5. `power::power_manager` thread (dc34-console/src/power.rs:133+):
   - IOX PA4 input (VBUS sense), **`adc.enable_channel(Adc3)` +
     `adc.read_raw(...)`** via IPC → hal-service peri server
     (servers/others.rs:25-53) → **UDMA ADC RX DMA**; `read_raw` spins
     `while udma_busy(Rx)` **with NO timeout** (udma/adc.rs:393-419).
     **Hang risk if the UDMA ADC channel (0x50114000) never completes RX.**
     This happens *before* POWER_MANAGER_SERVER registers → dc34-vault's
     `request_connection_blocking(POWER_MANAGER_SERVER)` would block forever.
   - I2C: `Lis2dh12::new` → WHO_AM_I mismatch → Err → accel=None, tolerated
     (lis2dh12.rs:916-927, "No accelerometer found!" warn). But each I2C
     transaction first spins in `i2c_read_async`/`i2c_write_async`:
     **`while REG_STATUS.R_BUSY == 0 || REG_CMD_SIZE != 0 {}` with NO timeout**
     (udma/i2c.rs:433-438,498-503). **Hang risk if UDMA I2C (0x50109000)
     doesn't set BUSY and drain CMD_SIZE.** The trailing `i2c_await` has a
     1M-iter timeout → Nack (safe).
   - IOX IRQ registration: PC15 (motion) + PA4 (VBUS) via hal-service
     IRQARRAY10/IOX INTCR slots (8 slots, mode Falling/Rising,
     hal-service main.rs:401-454). IOX INTFR read-back + W1C
     (main.rs:455-504); **SFR_INTFR bit order is reversed** (bitpos flip,
     main.rs:462-465).
   - RTC (bao1x_hal_service::Rtc), susres connection, WDT re-enable with real
     pclk, then poll loop (ticktimer sleeps).

### dc34-vault (dc34-vault/src/main.rs:97-270)
1. `log_server::init_wait()`, register `_vault2 server_`.
2. **First draw**: clear + DC logo bitmap + flush via gfx (bao-video)
   (main.rs:107-112). Requires bao-video's SH1107 path live.
3. `read_badgetype_pins()` (IOX reads); BadgeType::None → blocking msg to
   POWER_MANAGER_SERVER (dc34-console) (main.rs:164-175) — stalls if the
   console's power thread died on ADC/I2C (above).
4. sleep 1000 ms; `pddb.try_mount()` (§7 — modals format prompt on blank).
5. GlobalConfig from PDDB; fido2 handler thread; PDDB key read; menu warmup
   (`gfx.dry_run`); `keystore.ensure_swap_encryption` (swap crypto check,
   main.rs:251-270) → keystore/swapper; then FIDO.READY log bookend.
6. No camera interaction at vault startup (QR scan only on menu action).

---

## 10. Other emulator-sensitive details

- **TRNG SFR_SR bit30 (BUFREADY)** must always read 1 — kernel rand::init and
  all reseeds spin on it (§1). SFR_BUF/SFR_DRGEN/SFR_AR_GEN return PRNG.
- **d11ctime**: heartbeat used by *baremetal/no_std* delay loops (udma/adc.rs
  delay_us non-std, gc2145.rs:297-320 non-std). std services use ticktimer
  sleeps. Keep HEARTBEAT toggling; CONTROL_COUNT is written before use.
- **SUSRES**: susres service (hal-service servers/susres.rs:56-92) reads
  `susres::TIME0/TIME1` as a free-running µs mirror for suspend timeout math;
  keep it counting. SUSRES IRQ (21) only used on real suspend — not at boot.
- **Mailbox** (IRQ 22/23): not used by any dc34-image process (bao1x-mbox1/2
  are inter-chip services, absent). Inert stub fine.
- **COREUSER** (0xe0002000): keystore reads STATUS (keystore store.rs:88);
  loader already sealed mappings. Read-as-written/0 fine.
- **combohash/SCE**: kernel/services don't use the SCE SHA engine at runtime
  except keystore-adjacent ops; AES/PKE SCE not touched in the dc34 boot path
  (swap/PDDB crypto is all software AES via aes32 instructions).
- **I2C UDMA** (0x50109000): needed by hal-service (AXP2101 skipped on
  oem-lite, but camera GC2145 init + LIS2DH12 in console + any modals RTC
  paths use it). Must: set REG_STATUS.R_BUSY while a cmd sequence runs, drain
  REG_CMD_SIZE to 0, complete RX DMA (else §9 hang). NACK reporting via
  irqarray12 EV_STATUS_I2Cx_NACK read through `irq_status_bits`
  (udma/i2c.rs:277-310).
- **UDMA camera** (0x5010f000): register writes at boot (gc2145.rs:214-238),
  RX DMA only on AcquireQr. Read-as-written OK for boot.
- **PWM** (0x50120000): bao-video writes REG_CH_EN/REG_TIM0_* at boot for cam
  MCLK; read-as-written OK.
- **BIO BDMA** (0x50124000): FLEVEL registers must read 0 (see §9);
  SFR_CTRL readback quirk (bio_hw.rs:160-185) bounded-timeout tolerant.
- **IOX INTCR/INTFR**: 8 IRQ slots; INTFR is W1C with reversed bit order
  (hal-service main.rs:455-504). Level/edge per IntCr mode field.
- **WFI**: kernel idle uses `wfi` + sie flip-flop (§1); must not deadlock when
  interrupts arrive between sstatus.sie set/clear.

## Boot-order hang-risk summary (see executive summary for the ranked list)

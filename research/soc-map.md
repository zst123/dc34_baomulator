# Baochip-1x SoC Map for Functional Emulation (dc34 badge / Xous)

Compiled 2026-08-06 from primary sources. Target: cycle-inaccurate functional
emulator (Rust → WASM) that boots the real dc34 firmware UF2s (`loader.uf2`,
`xous.uf2`, `swap.uf2` in `research/latest/`).

Primary sources:
- CPU doc: https://ci.betrusted.io/bao1x-cpu/ (`cpu.html`, `interrupts.html`, `ticktimer.html`, `timer0.html`, `irqarray*.html`, `duart.html` under https://ci.betrusted.io/bao1x/)
- Chip RTL + mdbook docs: https://github.com/baochip/baochip-1x (`VexRiscv/GenCramSoC.scala`, `VexRiscv/VexRiscv_CramSoC.v`, `rtl/`, `docs/src/`)
- Xous OS: https://github.com/betrusted-io/xous-core (branch `dev`): `kernel/src/platform/bao1x/`, `kernel/src/arch/riscv/`, `loader/src/platform/bao1x/`, `loader/src/{main,asm,args,bootconfig,phase1,phase2,consts}.rs`, `utralib/bao1x/{core.svd,bao1x_peri.svd}`, `utralib/src/generated/bao1x.rs`, `libs/bao1x-api/src/offsets/`, `libs/bao1x-hal/src/`, `bao1x-boot/BOOTCHAIN.md`, `services/xous-ticktimer/src/platform/bao1x/implementation.rs`
- Badge hardware: https://github.com/bunnie/dc34-core-hw (KiCad; `ux.kicad_sch` shows SH1107 OLED), https://github.com/bunnie/dc34-vault (badge app; pins `xous-core` with `board-baosec` + `oem-baosec-lite` features)
- Xous memory layout: https://github.com/betrusted-io/xous-core/blob/main/docs/memory.md

---

## 1. CPU core

**VexRiscv "Vex-I" (NOT VexiiRiscv)**, config `GenCramSoC` in
[GenCramSoC.scala](https://github.com/baochip/baochip-1x/blob/main/VexRiscv/GenCramSoC.scala),
generated Verilog `VexRiscv/VexRiscv_CramSoC.v` (netlist name `VexRiscvAxi4`).
The `vexii-test` feature in xous-core is a *non-production* VexiiRiscv experiment
(kernel comments: "Vex-II ... This will need to be revisited" — production silicon is Vex-I).

Per https://ci.betrusted.io/bao1x-cpu/_sources/cpu.rst.txt and the Scala config:

- **ISA: RV32-IMAC + Zkn(e/d)**
  - I + M (`MulPlugin`, `DivPlugin` — hardware mul/div)
  - C (`IBusCachedPlugin(compressedGen = true)` — compressed instructions)
  - A (`DBusCachedPlugin(withLrSc = true, withAmo = true)` — full LR/SC and AMO atomics)
  - **Custom AES scalar instructions** via `AesZknPlugin` (Zkn-style AES for RV32,
    "compliant with revision 20230723 of the RISC-V ISA" per cpu.rst). This is a
    custom plugin present only in bunnie's VexRiscv fork; from the generated
    Verilog: operand byte-select = `INSTRUCTION[31:30]`, enc/dec/bank select from
    `INSTRUCTION[27:26]`, with an internal S-box ROM (`memory_AesZknPlugin_rom_storage_*`,
    see `memory_AesZknPlugin_rom_storage_Rom_1rs.v`). Upstream VexRiscv `AesPlugin`
    uses custom-0 opcode `0001011`. **The emulator MUST implement these opcodes or
    trap-and-emulate them**: the loader's swap stack uses `aes-gcm-siv` and the
    `aes` Rust crate has bao1x acceleration paths. Safest: implement
    `aes32esi/aes32esmi/aes32dsi/aes32dsmi` semantics and probe the binary's actual
    encodings against `VexRiscv_CramSoC.v`.
- **Privilege modes: M, S, U** (`CsrPluginConfig.linuxFull(...)`), standard RISC-V
  privileged CSRs, `ebreakGen = true`, `wfiOutput = true` (WFI signal exported as `wfi_active`).
- **MMU: Sv32** (`MmuPlugin`, `exportSatp = true`), with **8-entry TLBs** on both
  I and D ports. satp: MODE bit31 = 1 (Sv32), ASID bits 30..22 (Xous puts PID there),
  PPN bits 21..0. Hardware non-cacheable IO ranges are address top-nibble
  0x4, 0x5, 0xA–0xF (i.e. 0x60000000–0x7FFFFFFF — RRAM/SRAM/XIP — is the only
  cacheable region; irrelevant for a functional emulator but explains the map).
- **mtvec reset init: 0x60000000** (`linuxFull(mtVecInit = 0x60000000)`); firmware
  always reprograms it. `mideleg`/`medeleg` are set to all-ones by the loader so all
  traps land in S-mode.
- **Interrupts: NO PLIC/CLINT, no standard mtime/mtimecmp.** Uses VexRiscv
  `ExternalInterruptArrayPlugin` — custom CSR interrupt arrays:
  - CSR `0x9C0` = supervisor interrupt **mask** (note Xous comment in
    `kernel/src/arch/riscv/irq.rs`: "the vexriscv IRQ Mask register is inverse-logic —
    setting a bit in the mask register unmasks (enables) it"; read via `csrrs rd, 0x9C0, zero`)
  - CSR `0xDC0` = supervisor interrupt **pending**
  - CSR `0xBC0` = machine mask, CSR `0xFC0` = machine pending
  Pending-and-unmasked bits raise the **supervisor external interrupt**
  (scause = 0x8000_0009), delegated from M. Xous handles it in
  `kernel/src/arch/riscv/irq.rs::trap_handler`, reads `sip_read() & sim_read()`
  as a bitmask of IRQ numbers, dispatches to per-process handlers.
- **Caches**: 16 KiB 4-way I-cache and 16 KiB 4-way D-cache, 32-byte lines — ignore
  for functional emulation (no cmo.flush on Vex-I; cache maintenance is a no-op).
- **Debug**: JTAG DebugPlugin, 4 hardware breakpoints (ignore).

### Reset vector
Set by an IFR (one-time-programmable info region) fuse byte: RV32-IV IFR row 6,
byte 8 (byte offset 0xC8 in the 0x200-byte IFR). Formula (from
`loader/src/platform/bao1x/bao1x.rs` comment):
`reset_pc = 0x6000_0000 + (fuse_u8 << 14)`. Production value boots **boot0 at
0x6000_0000**. The actual reset PC is latched and readable via the `RESETVALUE`
peripheral (`PC` @ `0xe001a000`). The first word of each signed partition's
signature block is a RISC-V jump instruction to the real entry point.

---

## 2. Memory map (physical)

All constants from `utralib/src/generated/bao1x.rs` (`HW_*_MEM` / `HW_*_BASE`)
and the SVDs `utralib/bao1x/core.svd`, `utralib/bao1x/bao1x_peri.svd` — the exact
source of the `utra::` modules used by all firmware.

### Memory regions
| Base | Size | Region | Notes |
|---|---|---|---|
| `0x6000_0000` | 4 MiB | **RRAM** (on-chip resistive RAM, "flash") | Memory-mapped, XIP for kernel/loader. Writes go through RRC controller (`0x4000_0000`) with 32-byte erase blocks. |
| `0x6100_0000` | 2 MiB | **Main SRAM** | `HW_SRAM_MEM`; the loader link script: RAM ORIGIN 0x61000000 LEN 2M. |
| `0x7000_0000` | 64 MiB window | **XIP aperture for external SPI flash** | `HW_XIP_MEM`; on the badge this backs the encrypted swap image (`swap.uf2` payload lands at flash offset `addr - 0x7000_0000`). |
| `0x5000_0000` | 128 KiB | **IFRAM0** | Fast internal RAM used as UDMA peripheral buffer RAM. |
| `0x5002_0000` | 128 KiB | **IFRAM1** | Ditto. |
| `0x5004_0000` | 64 KiB | NULL page | `HW_NULL_MEM`. |
| `0x5020_0000` | 64 KiB | **UDC (USB device controller) FIFO/mem** | `HW_UDC_MEM`. |
| `0x5014_0000` | 64 KiB | SDDC data | |
| `0x4002_0000` | ~0xF00 | SEG key mailboxes (SCE) | LKEY/KEY/SKEY/SCRT/MSG/HOUT/SOB/PKB/PIB windows. |
| `0x6040_0000` | 0x400 | **IFR** (fuse region) | `IFR_BASE`; reset-vector fuse at +0xC8. CPU normally can't touch; stub. |

Inside RRAM (`bao1x-api/src/offsets.rs`, `offsets/common.rs`):
- `0x6000_0000` **BOOT0** partition (128 KiB, read-only, burned at factory)
- `0x6002_0000` **BOOT1** partition
- `0x6006_0000` **LOADER/BAREMETAL** partition ← `loader.uf2` (starts at 0x60060000,
  entry `.text` at `0x60060400`; sigblock 0x300 + `StaticsInRom` 0x100 precede it)
- `0x6009_FD00` **KERNEL_START** = `0x600A_0000 − SIGBLOCK_LEN(0x300)` ← `xous.uf2`
  (UF2 blocks span 0x6009f000–0x603a7000). Kernel ELF sits after the 0x300 sigblock;
  the **XArg tag list starts at 0x600A_0000**.
- `0x603D_A000` one-way counter (OWC) page: 256 counters × 32 bytes (only 0→1
  transitions on real HW). `BoardTypeCoding` @ OWC 81, `BootWaitCoding` @ 80,
  `AltBootCoding` @ 82, revocation/anti-rollback @ 116..127 etc.
- `0x603D_C000` ACRAM data-slot ACL array (2048 × u32 `DataSlotAccess`)
- `0x603E_0000` data slots: 64 KiB, 2048 slots × 32 bytes (UUID, pubkeys, swap key, …)
- `RRAM_STORAGE_LEN = 0x3D_A000` (security vectors live above that)

### UF2 image targets (measured from `research/latest/*.uf2`, family `0xa7d76373`)
- `loader.uf2`: 690 blocks → `0x6006_0000 – 0x6008_C000` (LOADER partition)
- `xous.uf2`: 12419 blocks → `0x6009_F000 – 0x603A_8000` (KERNEL partition: kernel
  ELF + XArg args + IniF/IniE program images)
- `swap.uf2`: 4577 blocks → `0x7000_0000 – 0x7011_F000` (external flash, swap image
  + `IniS` swap args page)

### Core CSR aperture `0xe000_0000` (32-bit internal bus, uncached; from `core.svd`)
| Base | Peripheral | IRQ |
|---|---|---|
| `0xe000_0000` | D11CTIME (heartbeat counter) | – |
| `0xe000_1000` | SUSRES (suspend/resume timer + soft_int) | 21 |
| `0xe000_2000` | COREUSER (ASID→trust LUT) | – |
| `0xe000_3000` | CSRTEST | – |
| `0xe000_4000`–`0xe000_f000` | IRQARRAY0–15 (16 banks of the next group; bases step 0x1000: IRQARRAYn @ 0xe0004000+n*0x1000 for n=0..9? see below) | n |
| `0xe001_0000`–`0xe001_7000` | IRQARRAY2..IRQARRAY9 etc. (see exact list) | |
| `0xe001_8000` | MAILBOX (WFI→SCE comms FIFO) | 22 |
| `0xe001_9000` | MB_CLIENT | 23 |
| `0xe001_a000` | RESETVALUE (latched reset PC, ro) | – |
| `0xe001_b000` | **TICKTIMER** | 20 |
| `0xe001_c000` | **TIMER0** (LiteX-style) | 30 |

Exact IRQARRAY bases (generated `bao1x.rs`): IRQARRAY0 `0xe0004000`, 1 `0xe0005000`,
10 `0xe0006000`, 11 `0xe0007000`, 12 `0xe0008000`, 13 `0xe0009000`, 14 `0xe000a000`,
15 `0xe000b000`, 16 `0xe000c000`, 17 `0xe000d000`, 18 `0xe000e000`, 19 `0xe000f000`,
2 `0xe0010000`, 3 `0xe0011000`, 4 `0xe0012000`, 5 `0xe0013000`, 6 `0xe0014000`,
7 `0xe0015000`, 8 `0xe0016000`, 9 `0xe0017000`. **IRQ line number == IRQARRAY index**
(CPU doc interrupts.rst: IRQ 0..19 → IRQARRAY0..19, 20 → TICKTIMER, 21 → SUSRES,
22 → MAILBOX, 23 → MB_CLIENT, 30 → TIMER0).

### SoC peripheral apertures (from `bao1x_peri.svd`)
| Base | Peripheral | Base | Peripheral |
|---|---|---|---|
| `0x4000_0000` | RRC (RRAM controller) | `0x4004_0000` | SYSCTRL (clocks/reset/PLL) |
| `0x4001_0000` | QFC (quad-flash ctrl) | `0x4004_1000` | WDG_INTF (watchdog) |
| `0x4001_1000` | PL230 DMA | `0x4004_2000` | **DUART** (debug UART) |
| `0x4001_2000` | MDMA | `0x4004_3000` | TIMER_INTF |
| `0x4001_3000` | MBOX_APB | `0x4004_4000` | EVC (event router) |
| `0x4001_4000` | CORESUB_SRAMTRM | `0x4004_5000` | RBIST_WRP |
| `0x4002_8000` | SCE_GLBSFR | `0x4005_2000` | MESH (tamper mesh) |
| `0x4002_9000` | SCEDMA | `0x4005_3000` | SENSORC (glitch sensors) |
| `0x4002_b000` | COMBOHASH | `0x4005_4000` | GLUECHAIN |
| `0x4002_c000` | PKE | `0x4006_0000` | AO_SYSCTRL (PMU/32k) |
| `0x4002_d000` | AES engine | `0x4006_4000` | **DKPC** (key-matrix scanner) |
| `0x4002_e000` | **TRNG** | `0x4006_5000` | AOBUREG (backup regs) |
| `0x4002_f000` | ALU (big-num) | | |
| `0x5010_0000` | UDMA_CTRL (clk gating, event map) | `0x5010_9000`–`0x5010_c000` | UDMA_I2C_0–3 |
| `0x5010_1000`–`0x5010_4000` | UDMA_UART_0–3 | `0x5010_d000` | UDMA_SDIO |
| `0x5010_5000`–`0x5010_8000` | UDMA_SPIM_0–3 | `0x5010_e000` | UDMA_I2S |
| `0x5010_f000` | UDMA_CAMERA | `0x5011_0000` | UDMA_FILTER |
| `0x5011_1000` | UDMA_SCIF | `0x5011_2000`/`0x5011_3000` | UDMA_SPIS_0/1 |
| `0x5011_4000` | UDMA_ADC | `0x5012_0000` | PWM |
| `0x5012_1000` | SDDC | `0x5012_2000` | APB_THRU (USB regs) |
| `0x5012_4000` | BIO_BDMA | `0x5012_5000`–`0x5012_8000` | BIO_IMEM0–3 |
| `0x5012_9000`–`0x5012_c000` | BIO_FIFO0–3 | `0x5012_f000` | **IOX** (GPIO/pinmux) |

Aggregate regions also defined: CSR `0xe0000000`/256K, SCE `0x40028000`/32K,
SYSCTRL `0x40040000`/64K, CORESUB `0x40010000`/64K, RRC `0x40000000`/64K,
SECSUB `0x40050000`/64K, AO `0x40060000`/64K, AOPERI `0x40061000`/20K,
UDMA `0x50100000`/128K, IFSUB `0x50120000`/12K, UDP `0x50122000`/4K,
BIO_BDMA `0x50124000`/4K, PL230 `0x40011000`, MDMA `0x40012000`,
MBOX_APB `0x40013000`, IOX `0x5012f000`.

---

## 3. Boot flow & kernel argument handoff

Sources: `bao1x-boot/BOOTCHAIN.md`, `loader/src/{asm.rs,main.rs,args.rs,bootconfig.rs,
phase1.rs,phase2.rs,consts.rs,platform/bao1x/*}`.

### Chain
1. **boot0** (0x60000000, immutable, in-chip): signature-checks boot1 (ed25519 keys
   burned at top of boot0), sets up clocks to 200 MHz safe values, SRAM trims.
   *Not in the UF2s — skip in emulator.*
2. **boot1** (0x60020000, signed, updatable): board-specific init — clocks/PLL to
   700 MHz fclk (100 MHz perclk), IOX pinmux, console UART (DUART + UDMA UART2 on
   PB13/14, **1,000,000 baud** = `bao1x_api::UART_BAUD`), USB, TRNG global SCE regs,
   then validates the loader and jumps to it. *Not in the UF2s — skip; but its
   assumed effects must be emulated (see §5).*
3. **loader** (`loader.uf2`, partition 0x60060000): `_start` at **0x60060400**
   (link.x FLASH ORIGIN). `asm.rs::_start` sets `sp = RAM_BASE+RAM_SIZE-4`
   (0x61200000-ish), delegates all traps to S-mode, then `rust_entry`.
   - `early_init` reads `StaticsInRom` at `LOADER_START + SIGBLOCK_LEN` =
     **0x60060300** (pre-loaded in the image; contains `version`, `data_origin`,
     `data_size_bytes`, `valid_pokes`, `poke_table[ ][(offset:u16,data:u32)]` —
     the loader zeroes its .data and applies the poke table; this is how .data is
     "initialized" without an LMA copy loop).
   - `early_init_hw` (baosec): reads OWC BoardTypeCoding — for `oem-baosec-lite`
     (the dc34 vault build) expected board = `Oem` (OWC raw % 3 == 2); mismatch →
     it *increments* the OWC and **resets via SYSCTRL SFR_RCURST0 = 0x55AA**.
   - Writes SCE_GLBSFR: `SFR_SUBEN=0xff`, `SFR_FFEN=0x30`, `SFR_FFCLR=0xff05`
     (enables TRNG clock fabric for the kernel).
   - Loader kernel-args pointer: `signed_buffer = a0 = FLASH_BASE + KERNEL_OFFSET`
     (bao1x recomputes it = **0x6009FD00**); arg tag list = `signed_buffer +
     SIGBLOCK_LEN` = **0x600A0000**. First tag must be `XArg` (size 20 words):
     fields = arg_size_u32, version, **ram_start (0x61000000)**, **ram_size
     (0x200000)**, ram_name.
   - phase1/phase2: parse `IniF` (RAM-resident programs), `IniE` (XIP-from-RRAM),
     `IniS` (swap-resident, merged from swap args page at flash offset 0) tags;
     allocate from the **top of SRAM downward**; build Sv32 page tables;
     copy the args to top-of-RAM; kernel structures (`krn_struct_start =
     sram_start + sram_size − init_size`).
   - Backup kernel args stored as 8×u32 at `BACKUP_ARGS_ADDR = RAM_BASE +
     RAM_SIZE − 0x2000` = **0x611FE000** (used on resume-from-suspend).
4. **Kernel entry** (`start_kernel` in `loader/src/asm.rs`): `mret` into
   **Supervisor mode, MMU on**:
   - `satp` = Sv32 mode | ASID(=1) | root-table PPN (written before mret, `sfence.vma`)
   - `mepc` = kernel entrypoint (virtual, in the `0xffd0_0000` megapage)
   - `sp` = kernel stack top (virtual `0xfff8_0000` region)
   - `mstatus` = MPP=S; SUM set if debug/resume flag
   - **Register arguments (all virtual addresses in megapage 0xffc00000):**
     - `a0` = KernelArguments (tag list) vaddr (`KERNEL_ARGUMENT_OFFSET = 0xffc0_0000` based)
     - `a1` = InitialProcess array vaddr
     - `a2` = runtime_page_tracker vaddr
     - `a3` = extra_page_tracker vaddr
     - `a7` = debug_resume flags (bit0 = resume, bit1 = debug→SUM)
   Kernel side: `kernel/src/main.rs` → `args::KernelArguments::init(arg_offset)`,
   `MemoryManager::init_from_memory(rpt, xpt, args)`, `SystemServices::init_from_memory`.

### Xous kernel virtual address conventions (docs/memory.md + consts.rs)
| Vaddr | Purpose |
|---|---|
| `0x8000_0000` | user stack top |
| `0xff40_0000` | per-process page tables |
| `0xff80_0000` | root page table / process data |
| `0xff80_1000` | context data |
| `0xffc0_0000` | kernel args + alloc tables (megapage 1023 shared by all procs) |
| `0xffce_0000` | kernel TRNG CSR page → phys `0x4002e000` |
| `0xffcf_0000` | kernel DUART page → phys `0x40042000` |
| `0xffcf_1000` | legacy-int shim (vexii-test only, unused) |
| `0xffd0_0000` | kernel binary image (`KERNEL_LOAD_OFFSET`) |
| `0xfff8_0000` | kernel stack top |
| `0xffff_0000` | exception stack top |

### KernelArguments tag format (`loader/src/args.rs`)
`Tag { tag: u32 (4 ASCII LE), crc16: u16 (CCITT of data), size: u16 (data len in
u32 words) }` then `size` words of data. First tag `XArg` (20 words total).
Program tags `IniF`/`IniE`/`IniS` carry Mini-ELF images; `Swap` tag carries
`SwapDescriptor`. Alignment 16 bytes.

---

## 4. Peripherals required to boot to the badge UI — register-level

### 4.1 TICKTIMER @ `0xe001b000`, IRQ 20 — **REQUIRED** (Xous system tick)
Registers (core.svd / ticktimer.html):
- `0x00 CONTROL` — bit0 `RESET` (write 1 to zero count), bit1 pause
- `0x04 TIME1` / `0x08 TIME0` — 64-bit elapsed time in systicks (RO)
- `0x0c MSLEEP_TARGET1` / `0x10 MSLEEP_TARGET0` — 64-bit alarm target (in ms ticks)
- `0x14 EV_STATUS`, `0x18 EV_PENDING` (W1C), `0x1c EV_ENABLE` — bit0 `ALARM`
- `0x20 CLOCKS_PER_TICK` — default 800000; Xous writes
  `(DEFAULT_FCLK_FREQUENCY/2)/1000` = **350000** (FCLK = 700 MHz, counter runs at
  FCLK/2 = 350 MHz → 1 tick = 1 ms; `services/xous-ticktimer/.../bao1x/implementation.rs`).
Semantics: when TIME ≥ MSLEEP_TARGET and EV_ENABLE.ALARM=1 → set EV_PENDING.ALARM
and raise IRQ 20. The ticktimer server claims IRQ 20 (`TICKTIMER_IRQ=20`) and all
`sleep_ms()` in the OS funnels through it. **Emulator: free-running 64-bit counter
in ms units; firing must set pending and inject supervisor IRQ bit 20.**
Reset semantics: `CONTROL_RESET=1` zeroes TIME; then `CONTROL=0` free-runs.

### 4.2 External interrupt array (CSRs) — **REQUIRED**
No memory-mapped PLIC. Implement CSRs `0x9C0` (S-mask, bit=1 means *enabled*),
`0xDC0` (S-pending, RO), `0xBC0`/`0xFC0` (M variants; M delegates everything).
An IRQ n = pending source n; when `(pending & mask) != 0` → supervisor external
interrupt (scause 0x80000009). Xous never uses vectored mtvec/stvec tricks — a
single S-mode trap entry (`stvec`).

### 4.3 IRQARRAY0–19 @ `0xe0004000`..`0xe0017000` — **REQUIRED** (event fan-in)
Each bank: 6 registers × 16 events (LiteX EventManager style):
- `0x00 EV_SOFT` — write 1s to force-trigger events
- `0x04 EV_EDGE_TRIGGERED`, `0x08 EV_POLARITY` — config (safe to store/ignore)
- `0x0c EV_STATUS` — raw level
- `0x10 EV_PENDING` — W1C
- `0x14 EV_ENABLE` — bit=1 enables event
When any enabled event pends → IRQ line = bank index into the CSR interrupt array.
Full event map (bit: name) extracted from generated utralib:
- bank0: 0 mdmairq_dupe, 4-7 pioirq0-3_dupe
- bank1: 0 **usbc_dupe** (USB)
- bank2: 0 qfcirq, 1 mdmairq, 2-5 mbox_irq_available/abort_init/done/error,
  15 **aowkupint** (AO wakeup — used by DKPC keyboard path)
- bank3: 0 trng_done, 1 aes_done, 2 pke_done, 3 hash_done, 4 alu_done,
  5-7 sdma_ich/sch/xchdone (bank4 = dupes)
- bank5: 0-3 uart0_rx/tx/rx_char/err, 4-7 uart1_*, 8-11 **uart2_*** (console),
  12-15 uart3_*
- bank6: 0-3 spim0_rx/tx/cmd/eot … 12-15 **spim3_*** (spim2 = display bank B)
- bank7: 0-3 i2c0_rx/tx/cmd/eot … 12-15 i2c3_*
- bank8: 0-3 sdio_rx/tx/eot/err, 4-5 i2s_rx/tx, 8 cam_rx, 9 adc_rx, 12-13 filter_eot/act
- bank9: 0-3 scif_*, 4-6 spis0_*, 8-10 spis1_*, 12-15 pwm0-3_ev
- bank10: 0 **ioxirq** (GPIO), 1 **usbc** (USB), 2 sddcirq, 3-6 pioirq0-3 (BIO)
- bank11: 0-1 i2s rx/tx dupe; bank12: 8-11 i2c0-3_nack, 12-15 i2c0-3_err
- bank13: 0 coresuberr, 1 sceerr, 2 ifsuberr, 3 secirq
- bank14: 0-3 uart2_*_dupe, 4-7 uart3_*_dupe, 8 trng_done_dupe
- bank15: 0 sec0; bank16-19: more dupes (cam, i2s, spim1/2, i2c0-2, pio, qfc,
  adc, iox, sddc, sdio, mbox)

### 4.4 DUART @ `0x40042000` — **REQUIRED** (kernel log/panic UART; TX only)
From `rtl/modules/core/rtl/duart.sv` + duart.rst:
- `0x00 SFR_TXD` — write byte to transmit (write-only data reg)
- `0x04 SFR_CR` — bit0 txen (reset value **1**)
- `0x08 SFR_SR` — bit0 = txbusy (RO). **Kernel `putc` spins `while SR != 0`**
  (`kernel/src/platform/bao1x/uart.rs`) → emulator must return **0** (never busy)
  or have a quick busy→idle transition. No RX, no interrupts.
- `0x0c SFR_ETUC` — baud divider (reset 32; boot1 sets 48 for 1 Mbaud @ 48 MHz;
  cosmetic for emulation)
Mapped by the kernel at vaddr `0xffcf0000`. This is where ALL kernel `println!`
(incl. panic messages) go — wire it to the emulator console.

### 4.5 TRNG @ `0x4002e000` — **REQUIRED, kernel blocks on it**
Registers (bao1x_peri.svd + `libs/bao1x-hal/src/sce/trng.rs`):
- `0x00 SFR_CRSRC` entropy source sel; `0x04 SFR_CRANA` analog enable/valid;
  `0x08 SFR_PP` post-proc; `0x0c SFR_OPT`; `0x14 SFR_AR_GEN` (0x5A=start, 0xA5=stop);
  `0x10 SFR_SR` status — **bit30 `BUFREADY`**, bits[15:0] gen count, bits[27:16]
  health err count, bit31 reseed req
- `0x30 SFR_BUF` — read random word
- `0x40..0x4c SFR_CHAIN_RNGCHAINEN0-3`
Kernel `rand::init()` calls `setup_raw_generation(256)` then **spins on
`SFR_SR & BUFREADY`** for 8×u32 seeds + 64 more rounds. **Emulator: always return
BUFREADY set and a PRNG value on SFR_BUF** (kernel folds everything through a
ChaCha8 CSPRNG, so determinism is fine). Can be trivially stubbed.

### 4.6 TIMER0 @ `0xe001c000`, IRQ 30 — LiteX-style countdown timer
- `0x00 LOAD`, `0x04 RELOAD`, `0x08 EN`, `0x0c UPDATE_VALUE` (write latches VALUE),
  `0x10 VALUE` (RO latched), `0x14 EV_STATUS`, `0x18 EV_PENDING` (W1C, bit0 ZERO),
  `0x1c EV_ENABLE`
Used by the loader's `delay_at_sysfreq` (ms delays around clock switching) and
available to userspace. Simple to implement: when EN, decrement at sysclk; on 0
set pending, reload if RELOAD≠0.

### 4.7 SUSRES @ `0xe0001000`, IRQ 21 — suspend/resume
`0x00 CONTROL` (pause), `0x04/0x08 RESUME_TIME1/0`, `0x0c/0x10 TIME1/0` (sys ticks,
paused across suspend), `0x14 STATUS`, `0x18 STATE` (loader→kernel resume handoff),
`0x1c INTERRUPT` (write → fires soft_int IRQ, used to initiate suspend),
`0x20/0x24/0x28 EV_STATUS/EV_PENDING/EV_ENABLE`. Can be stubbed (return written
values) if suspend isn't exercised; badge UI boots without it.

### 4.8 D11CTIME @ `0xe0000000` — heartbeat timer used for loader `delay()`
`0x00 CONTROL` (ACLK ticks per heartbeat), `0x04 HEARTBEAT` (toggles each
interval; loader busy-waits on the `BEAT` field flipping). Implement as a
toggling bit driven by the emulated tick, or loader delays hang.

### 4.9 IOX @ `0x5012f000` — GPIO + pinmux — **REQUIRED** (badge pins)
- `0x000–0x02c SFR_AFSEL0–11` — per-pad alt-function select
- `0x100–0x11c SFR_INTCR0–7` interrupt config, `0x120 SFR_INTFR` interrupt flags
- `0x130–0x144 SFR_GPIOOUT0–4` (ports A–E data out), `0x148–0x15c SFR_GPIOOE0–5`
  (output enable), `0x160–0x174 SFR_GPIOPU0–5` (pull-up), `0x178–0x18c SFR_GPIOIN0–5`
  (data in), `0x200 SFR_PIOSEL` (BIO ownership), `0x230+` schmitt/slew/drive cfg.
Badge (baosec) usage: display power/reset pins, keyboard matrix drive pins,
TRNG power pin, DCDC disable, USB SE0 switch. Reads of GPIOIN can return 0
(= no buttons pressed). Store-and-readback for the rest is sufficient;
`ioxirq` event = IRQARRAY10 bit0.

### 4.10 DKPC @ `0x40064000` (AO domain) — keypad matrix scanner — badge keyboard
`0x00–0x0c SFR_CFG0–3`, `0x10/0x14 SFR_SR0/1`, `0x30 SFR_CFG4`. HAL
(`libs/bao1x-hal/src/kpc_aoint.rs`) maps DKPC + IRQARRAY2 + AO_SYSCTRL, claims
**IRQ 2** and uses event bit15 `aowkupint`. Boot-chain doc: badge matrix on
PF2–PF5 (rows) / PF6–PF7 (cols). For a first boot-to-UI, return "no key pressed";
UI still renders. Then implement scan semantics per `system-control.md` chapter
in baochip-1x docs (KPC timing/matrix diagrams).

### 4.11 UDMA @ `0x5010_0000` — peripheral DMA fabric — **REQUIRED for display & console**
- `UDMA_CTRL 0x50100000`: `0x00 REG_CG` (per-peripheral clock gate), `0x04 REG_CFG_EVT`
  (event→channel mapping), `0x08 REG_RST`
- Each UDMA peripheral (UART/SPIM/I2C/…): `0x00 REG_RX_SADDR`, `0x04 REG_RX_SIZE`,
  `0x08 REG_RX_CFG`, `0x10 REG_TX_SADDR`, `0x14 REG_TX_SIZE`, `0x18 REG_TX_CFG`
  (+ SPIM: `0x20 REG_CMD_SADDR/0x24 REG_CMD_SIZE/0x28 REG_CMD_CFG`, `0x30 REG_STATUS`).
  All DMA pointers reference **IFRAM** (`0x5000_0000`–`0x5003_FFFF`), not main SRAM.
- **Console**: UDMA_UART_2 @ `0x50103000` (`REG_UART_SETUP 0x24`, `REG_ERROR 0x28`,
  `REG_IRQ_EN 0x2c`, `REG_VALID 0x30`, `REG_DATA 0x34`); RX/TX buffers hard-allocated
  at top page of IFRAM0 (`UART_IFRAM_ADDR`); events mapped via UDMA_CTRL.
- **Display**: SH1107 128×128 OLED on **UDMA_SPIM_2 @ `0x50107000`** ("bank B",
  `SpimChannel::Channel2`, cd/cs pins via IOX; framebuffer at
  `SPIM_RAM_IFRAM_ADDR = IFRAM0+128K−8K`). Driver: `libs/bao1x-hal/src/sh1107.rs`,
  uses SPIM command lists (`SpimCmd` — udma cmd channel encodes config/chip-select/
  dummy/tx ops; see `libs/bao1x-api/src/udma.rs` for the command encoding and
  `https://ci.betrusted.io/bao1x/udma_spim_2.html` for registers).
- External flash (swap) is read via **UDMA_SPIM_1** (`SPI_MEM_CHANNEL = Channel1`).
UDMA completion events feed IRQARRAYs 5–9 (§4.3). Emulator strategy: on TX_CFG/RX_CFG
"start" writes, perform the transfer against IFRAM immediately, set EOT event → IRQ.

### 4.12 SYSCTRL @ `0x40040000` — clocks/PLL/reset — **must read back writes**
Full register list in §2 table + sysctrl.rst. Critical behaviors:
- `hardening::check_pll()` (loader, before kernel load): **`SFR_CGUSEL0 (0x10) bit0
  must read 1** ("on PLL") or the loader deliberately dies. `init_clock_asic`
  (dabao path) writes `SFR_CGUSEL0=1` and re-reads it — so implement as
  store-and-readback register file.
- `SFR_RCURST0 (0x80)`: writing `0x0000_55AA` = **system reset** (loader writes it
  when board type mismatches). Emulator should treat as machine reset.
- `SFR_CGUFD_CFGFDCR_0_4_0..4` (0x14–0x24) clock dividers, `SFR_CGUSET (0x2c)`
  commit strobe, `SFR_CGUFSCR (0x54)` oscillator freq, PLL regs
  `SFR_IPC*` (0x90–0xac), gate regs `SFR_ACLKGR/HCLKGR/ICLKGR/PCLKGR` (0x60–0x6c),
  `SFR_SEED/SEEDAR/CGUSEC` clock-scramble. All can be dumb RW; nothing polls PLL
  lock status except debug prints (`SFR_CGUFSVLD` — return e.g. 0xffffffff).

### 4.13 AO_SYSCTRL @ `0x40060000` — always-on/PMU — stub-with-readback
Loader: reads/writes `SFR_AOFR (0x40)` (AO wakeup flags, W1C semantics), baosec sets
`CR_CR_CLK32KSELREG (0x00, field)` = 1 (external 32k xtal). PMU trim regs
`SFR_PMUTRM*` written by clock init. Nothing boot-critical polls it. If unimplemented,
`SFR_AOFR` read returning 0 is fine.

### 4.14 RRC @ `0x40000000` — RRAM controller — stub unless RRAM writes needed
RRAM is read as normal memory at 0x60000000. Writes/erases go through RRC
(`rrc.rst`, 32-byte erase granularity) — needed only if you want PDDB/swap-persist
or OWC emulation through the real path. ACRAM/OWC reads are plain memory reads of
the RRAM window (e.g. OneWayCounter @ `0x603DA000`); **pre-seed your RRAM image
with valid OWC/data-slot values** (BoardTypeCoding≡Baosec(1) or Oem(2) matching the
firmware build, BootWaitCoding=Disable(0), AltBoot=Primary(0)) or the loader will
try to "fix" them and reset-loop.

### 4.15 MAILBOX @ `0xe0018000` / MB_CLIENT @ `0xe0019000`, IRQ 22/23 — stub
WDATA 0x00 / RDATA 0x04 FIFO interface to the SCE (security core). Xous uses it for
attestation/key ops, not boot. Reads-as-0 OK.

### 4.16 USB device (UDC @ `0x50200000` FIFO + regs via APB_THRU `0x50122000`), IRQ
`usbc` (IRQARRAY10 bit1) — the badge is a FIDO2 key so full USB matters for the
endgame, but the UI boots without a host. Stub initially (no events).
xhci-style docs: baochip-1x `docs/src/ch05-00-usb.md`.

### 4.17 BIO coprocessor (BIO_BDMA `0x50124000`, BIO_IMEM0–3, BIO_FIFO0–3, pioirq in
IRQARRAY0/10) — RP2040-PIO-like block; not needed for boot/UI bring-up. Stub.
(baochip-1x `docs/src/ch02-00-bio-overview.md`; badge uses BIO for neopixel-ish
tasks in some demos.)

### 4.18 Crypto engines (AES `0x4002d000`, COMBOHASH `0x4002b000`, PKE `0x4002c000`,
ALU `0x4002f000`, SCEDMA `0x40029000`, SCE_GLBSFR `0x40028000`) — used by sigcheck
in boot0/boot1 (skipped) and by services later. Loader writes SCE_GLBSFR
SUBEN/FFEN/FFCLR (harmless RW stub). Userspace crypto services will need at least
functional SHA/AES or the corresponding server RPCs faked; not needed for shell/UI.

### 4.19 COREUSER @ `0xe0002000` — ASID trust LUT driven from satp; control regs at
0x00 CONTROL (enable/invert), 0x08/0x0c MAP_LO/HI, 0x10 USERVALUE, 0x14 PROTECT
(write-1 locks). Configured only in `verilator-only` loader builds; production
loader doesn't touch it. Stub.

---

## 5. Quirks & emulator traps (what firmware blocks on)

1. **DUART SFR_SR must read 0** (or quickly become 0) — kernel printk spins on it.
2. **TRNG SFR_SR bit30 (BUFREADY) must read 1** — kernel `rand::init()` spins;
   `SFR_BUF` must return data. Kernel folds into ChaCha8, so any PRNG works.
3. **SYSCTRL SFR_CGUSEL0 bit0 must read 1** after clock init — else
   `check_pll()`/`init_clock_asic` → deliberate death or self-reset (`SFR_RCURST0=0x55AA`).
   Make SYSCTRL a store/readback file; honor 0x55AA→RCURST0 as emulator reset.
4. **OWC/ACRAM contents matter.** Loader decodes `BoardTypeCoding` (OWC slot 81,
   value % 3: 0=Dabao, 1=Baosec, 2=Oem) and `BootWaitCoding` (slot 80, %2) and
   `AltBootCoding` (slot 82, %2). For the dc34 vault UF2s (`board-baosec` +
   `oem-baosec-lite`), loader expects **Oem** (81 → raw 2). Preload the OWC page
   (0x603DA000; encoding per `libs/bao1x-hal/src/acram.rs::get`: counter N is
   the raw u32 at `0x603DA000 + N*32` — 32-byte slots, one u32 each; on real HW
   only 0->1 bit transitions, increment = write old|new). Put raw `2` in slot 81
   (Oem), `0`/`1` in slot 80 (BootWait), `0` in slot 82 (AltBoot), or the loader
   increments counters and resets.
5. **`StaticsInRom` must be valid**: loader asserts `version == STATICS_IN_ROM_VERSION`
   at 0x60060300 — it is inside `loader.uf2`, so just load UF2 payloads verbatim at
   their target addresses and jump to 0x60060400. Do NOT start at 0x60060000
   (that's the sigblock; its first word is a jump — either also works).
6. **D11CTIME heartbeat must toggle** (`0xe0000004` bit0 flips every CONTROL
   interval) — used by loader `delay()` busy-waits around display/clock setup.
7. **Custom AES instructions** (AesZknPlugin) — must exist in the ISA
   implementation; sigcheck/swap code paths execute them (aes-gcm-siv over swap
   reads during loader swap setup). If you skip swap loading you may dodge them
   initially, but the kernel image itself may contain them anywhere.
8. **CSR interrupt registers**: mask semantics are *enable*-logic (bit=1 → IRQ
   enabled). Xous saves/restores SIM around critical sections (`csrrs`/`csrrw`
   on 0x9C0) — plain CSR semantics suffice.
9. **`sfence.vma`, `satp` ASID switching**: Xous flips satp ASID=PID per process
   switch; TLB can be emulated as a per-address-space page-table walk keyed by
   satp (no need to model the 8-entry TLB). `sfence.vma` = no-op.
10. **Cache maintenance**: Vex-I has no CMO instructions in this config; any
    fence.i = no-op in emulator.
11. **WFI**: exported as a signal; Xous idles with WFI — emulator can treat as
    "wait for next IRQ/timer event" (good for host CPU usage).
12. **Backup args page** at `0x611FE000` (top-of-RAM − 0x2000) — loader stores 8
    words incl. satp/entry/sp; only used on resume. Harmless.
13. **Reset value readback**: `RESETVALUE.PC @ 0xe001a000` should return
    0x60000000 if anything reads it (rare).
14. **UF2 family id 0xa7d76373** for all three images; block size 256 bytes,
    payload at block offset 32.

---

## 6. Existing emulation/simulation targets (prior art)

- **xous-core `emulation/`** — Renode configs (`betrusted.resc`, `soc/betrusted-soc.repl`,
  `peripherals/*.cs`) are **Precursor-only** (older betrusted SoC). No bao1x `.repl`
  exists. Still useful as reference for how Xous was emulated (ticktimer/trng/
  memlcd C# models).
- **baochip-1x `verilate/`** — Verilator C++/Python cocotb-style testbench for a
  *subsetted* RTL analog (`bao_soc.py`, `bao_core.py`, `bao_core_vexii.py`,
  `sim_support/`); xous-core has `verilator-only` feature flags that stub the TRNG
  (`rand_fake.rs`, `get_raw() = 4`) for that environment. No pure-Rust emulator.
- **`hosted` targets** — xous-core kernel has `arch/hosted` (runs Xous as a host
  process; `hosted-baosec` feature in dc34-vault) — not hardware-faithful, but
  shows the service-level seams.
- Conclusion: **no existing cycle/functional emulator for bao1x**; this project is
  greenfield, but the `verilator-only` cfgs document exactly which hardware the OS
  can live without.

---

## 7. Emulator bring-up checklist (recommended minimal set)

1. Memory: RRAM 4 MiB @0x60000000 (preload boot0 stub? not needed — start at loader),
   SRAM 2 MiB @0x61000000, IFRAM0/1 128 KiB each @0x50000000/0x50020000, XIP
   window @0x70000000 backed by swap.uf2 payload, peripheral apertures per §2.
2. Load `loader.uf2`→RRAM @0x60060000+, `xous.uf2`→@0x6009F000+, `swap.uf2`→ext-flash
   @0 (XIP 0x70000000). Preload OWC/data-slot RRAM pages with consistent values.
3. CPU: RV32IMAC + Zkn AES opcodes; M/S/U; Sv32 w/ ASID; CSRs 0x9C0/0xBC0/0xDC0/0xFC0.
4. Start: PC=0x60060400, M-mode, mtvec=0x60000000.
5. Peripherals phase 1: TICKTIMER(+IRQ20), CSR IRQ array, DUART, TRNG(stub),
   SYSCTRL(readback+reset), D11CTIME(toggle), AO_SYSCTRL(stub), IOX(dummy RW),
   SUSRES(stub), TIMER0.
6. Peripherals phase 2: UDMA_CTRL + UDMA_UART_2 (console RX/TX), UDMA_SPIM_2 +
   SH1107 model (badge display), DKPC (keyboard), IRQARRAYs 2/5/6/10.
7. Later: USB UDC, UDMA_SPIM_1 (flash reads for swap), I2C0+AXP2101 (power
   management), SCE engines, BIO.

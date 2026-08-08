# DEF CON 34 badge (Baochip-1x) UF2 firmware — boot analysis

Analysis of `research/latest/{loader,xous,swap}.uf2` against betrusted-io/xous-core @ 616bf65f.
Flat images produced: `/tmp/loader.bin` (base 0x60060000), `/tmp/xous.bin` (base 0x6009fd00),
`/tmp/swap.bin` (base 0x70000000). Parser: `/tmp/parse_uf2.py`.

## 1. UF2 file summary

All three files: 512-byte UF2 blocks, 256-byte payloads, contiguous (no gaps),
family ID **0xa7d76373** (`BAOCHIP_1X_UF2_FAMILY`, libs/bao1x-api/src/lib.rs:30).

| file | blocks | target range | size | meaning |
|---|---|---|---|---|
| loader.uf2 | 690 | 0x60060000–0x6008b200 | 172.5 KiB | Xous "loader" stage (LOADER_START, in RRAM) |
| xous.uf2 | 12419 | 0x6009fd00–0x603a8000 | 3.03 MiB | kernel + initial process images (KERNEL_START, in RRAM) |
| swap.uf2 | 4577 | 0x70000000–0x7011e100 | 1.12 MiB | swap partition image for external SPI flash (SWAP_START_UF2 → flash offset 0) |

Address constants (libs/bao1x-api/src/offsets/common.rs):
BOOT0_START=0x60000000, BOOT1_START=0x60020000, LOADER_START=0x60060000,
KERNEL_START=0x600A0000−768=**0x6009fd00**, RRAM_STORAGE_LEN=0x3DA000 (above: key/signature vectors at 0x603da000),
SWAP_START_UF2=0x70000000 (UF2 offset base for the external-flash swap partition).

## 2. Signed-image header (all RRAM images)

Every stage starts with a 768-byte (0x300) signature block (`SIGBLOCK_LEN`,
`SignatureInFlash`, libs/bao1x-api/src/signatures.rs):
- +0x000: one `jal x0, +0x300` instruction (0x3000006f) — CPU reset jumps over the header.
- +0x004: 64-byte ed25519 signature.
- +0x044: aad_len, signed_len, function code (loader=4/`Loader`, kernel=0x100/`Kernel`, swap=0x8000), anti-rollback/version fields.
- +0x084: magic `"yumyBao3"` (seen LE as `ymuy3oaB`), then 4×32-byte pubkeys with 4-char tags ("bao1","bao2","beta","dev ").
The images are **signed but not encrypted** — code after the header is plaintext RV32.

## 3. loader.uf2 (Xous loader stage)

- Entry: CPU (boot1) jumps to 0x60060000 → `jal` to 0x60060300.
- 0x60060300: `StaticsInRom` table (0x100 bytes; jump_instruction, version=1,
  data_origin=0x61000000, data_size=0x5000, poke table for statics); its first word is
  `jal +0x100` → real `_start` at **0x60060400** (loader/src/asm.rs `_start`).
- `_start` (verified by disassembly):
  - `sp = 0x61200000 - 4` (top of 2 MiB SRAM 0x61000000–0x61200000, minus DMA "gutter").
  - `csrw mideleg/medeleg, -1`; fills 0x611fe01c–0x61200000 with 0xACE0BACE stack canary.
  - `mtvec = 0x6006044c` (abort handler; prints scause as hex over DUART @ 0x40042000).
  - `a0 = FLASH_BASE + KERNEL_OFFSET = 0x6009fd00` (pointer to signed kernel image), `a1 = loader_sig`, then Rust main.
- Loader runs in **machine mode**, executes in place from RRAM (0x6006xxxx), stack/bss in SRAM.
- Boot work done by the loader (main.rs / platform/bao1x/*, built with `board-baosec` + `swap` features):
  - early_init: zero/poke .data from StaticsInRom; touches AO_SYSCTRL (0x40060000), SCE_GLBSFR (0x40028000), IOX (0x5012f000), one-way counters / ACRAM (0x40065000 region), sets up UDMA UART console (assumes clocks & UART2 already configured by boot1, perclk=100 MHz).
  - hardening: check_pll, mesh_check (MESH 0x40052000), ed25519 **sigcheck of the kernel image** (pubkeys read from RRAM security vectors ~0x603da000).
  - swap init (platform/bao1x/swap.rs `SwapHal::new`): UDMA SPIM to external flash (CS0) & SPI RAM (CS1), reads flash JEDEC ID and asserts against SPI_FLASH_IDS, reads 4 KiB SwapSourceHeader from flash offset 0, seeds ChaCha8 CSPRNG from TRNG (0x4002e000), trial-decrypts a swap page (AES-256-GCM-SIV); since the swap key in the image is all-zero it runs a full **ed25519 signature check of the swap image** and dies (`LOADER.SWAPSIGFAIL` / `LOADER.SWAPDECFAIL`) if invalid.
  - phase_1: builds page tables, allocates RAM, processes args tags; phase_2: maps IniF programs XIP from RRAM, copies kernel, maps kernel page 1023 (0xffc00000 megapage) into every process.
  - `start_kernel` (asm.rs): `csrw satp; sfence.vma; mret` → **enters the kernel in supervisor mode with Sv32 already enabled**. Kernel entry args: a0=args, a1=ss, a2=rpt, a3=xpt, a7=debug_resume; sp=kernel stack.
- Peripherals referenced by loader code (lui histogram, filtered): 0x40020000/0x40022000 (SEG security engine), 0x40028000 (SCE_GLBSFR), 0x4002b000/0x4002e000 (TRNG), 0x40030000, 0x40040000 (SYSCTRL), 0x40042000 (DUART), 0x40052000 (MESH), 0x40060000/0x40065000 (AO/ACRAM), 0x50000000 (IFRAM0), 0x50100000+ (UDMA, SPIM, UART), 0x5012f000 (IOX), 0x50200000 (USB UDC), 0x50300000, 0xe0000000 (d11ctime).

## 4. xous.uf2 (kernel image)

- Base 0x6009fd00; +0x300 sig block; **XArg kernel-arguments block at 0x600a0000** (file offset 0x300).
- XArg header: total args size 1400 bytes; version=1, ram_start=0x61000000, ram_size=0x200000, ram_name="SrIn".
- Tags (in order): `XArg`, `Swap`, `MREx` (56 words — extra memory-region mappings: peripherals e.g. 0x40000000+), `IniF`×11, `XKrn`, `PNam`.
- `Swap` tag = SwapDescriptor { ram_offset=0, ram_size=0x800000, name="Swap", key=[0;32], flash_offset=0x21200000 }.
- `XKrn` = ProgramDescription { load_offset=0x2eb000, text vaddr=0xffd00000, text_size=0x18af4,
  data vaddr=0xffd80000, data_size=0x2ad8, bss_size=0x1e4, entrypoint=**0xffd006e8** }.
  NOTE: in this build `load_offset`s are relative to the **image base 0x6009fd00** (verified: kernel text at file offset 0x2eb000 is real code referencing 0xffd16xxx; xous-core HEAD computes base_addr=args base 0x600a0000 — off by the 0x300 sigblock; the DC34 build was made from a different rev).
  Kernel text phys 0x6038ad00, entry phys 0x6038b3e8, entry virt **0xffd006e8**. Kernel virtual map: KERNEL_ARGUMENT_OFFSET=0xffc00000, KERNEL_LOAD_OFFSET=0xffd00000 (loader/src/consts.rs).
- `IniF`×11 = initial user processes mapped XIP from RRAM into per-process Sv32 address spaces (PID 2..).
- `PNam`: 1=kernel, 2=xous-swapper, 3=keystore, 4=xous-ticktimer, 5=xous-log, 6=xous-names, 7=usb-bao1x, 8=bao1x-hal-service, 9=modals, 10=pddb, 11=bao-video, 12=dc34-console, 13=dc34-vault.
- Kernel entry code (kernel/src/arch/riscv/asm.S `_start`): sets `stvec`, preserves a0–a7 (args), calls `init` → `kmain`. Trap handler uses sscratch + per-thread context page at 0xff801000; context switch via `sret`; `sc.w.rl` to clear reservations; `sfence.vma` for TLB shootdowns.
- Interrupts: VexRiscv-style custom CSRs **0x9C0 (supervisor IRQ mask, 1=enabled)** and **0xDC0 (pending)** — used 28×/1× in real kernel text (kernel/src/arch/riscv/irq.rs). Supervisor external interrupt (scause 0x80000009). Timer = memory-mapped TICKTIMER @ 0xe001b000 (+ d11ctime @ 0xe0000000), not CLINT/mtime.

## 5. swap.uf2

- UF2 target 0x70000000 = programming offset 0 of the external SPI flash swap partition
  (coincides with the SoC XIP aperture HW_XIP_MEM=0x70000000/64 MiB, but the loader/swapper access
  flash via UDMA SPIM, not XIP).
- Starts with SwapSourceHeader { version=0x01010000, partial_nonce, mac_offset=0x11b000, aad_len=4, aad="swap" },
  followed by an ed25519-signed, AES-256-GCM-SIV encrypted page store (8 MiB logical swap).
- **Required at boot**: the loader reads the header over SPIM and dies if the signature/decryption check fails.
  At runtime xous-swapper (PID 2) demand-pages user processes through it → **flash reads and writes**
  (dirty pages are encrypted and written back; MACs updated) must be modeled eventually for full operation.

## 6. ISA / CSR requirements checklist (from full-image disassembly + source)

Rust targets: `riscv32imac-unknown-none-elf` (loader/kernel), `riscv32imac-unknown-xous-elf` (userspace) — **no FPU**
(apparent flw/fld/fmadd in linear sweeps are misdecoded embedded data; proven by impossible repeated sequences identical in both images).

Must implement:
- RV32I full + **C** (all c.* forms), **M** (mul/mulh/mulhu/mulhsu/div/divu/rem/remu), **A**:
  lr.w/sc.w with reservation semantics (incl. .aq/.rl variants) and all AMOs
  (add/swap/and/or/xor/min/max; amoadd.w.rl, amoswap.w.aq, amoor.w.aq seen in real code).
- Privileged: **M, S, U modes**, **Sv32** paging (incl. A/D bit handling — vexii-test builds set FLG_A/FLG_D),
  `mret`, `sret`, `ecall` (syscall ABI, a0–a7), `ebreak`, `wfi`, `fence`, `fence.i`, `sfence.vma`.
- CSRs observed in real code:
  - M: mstatus, mtvec, mepc, mcause, mtval, mie, mip, mscratch, mideleg, medeleg, satp, mcycle/minstret(+h), mhartid (rdinstret/rdcycle used).
  - S: sstatus, stvec, sepc, scause, stval, sie, sip, sscratch, satp.
  - Custom (VexRiscv-style): **0x9C0** supervisor interrupt mask (write 1 bit = unmask), **0xDC0** interrupt pending.
- No PMP, no hypervisor, no F/D CSRs needed (pmpcfg/hpmcounter hits are data misdecodes).

## 7. Reset state the images assume

- boot0 (mask ROM) → boot1 (0x60020000) → loader (0x60060000): CPU enters in **machine mode**,
  at the `jal x0,+0x300` of the stage's sigblock; **sp/mtvec are set by the loader itself** (sp=0x611ffffc, mtvec=0x6006044c).
- The loader further assumes boot1 already did: clock tree + PLL at speed (perclk 100 MHz), SRAM timing,
  UART2 console live, IOX pinmux, BoardTypeCoding/BootWaitCoding one-way counters set.
- Kernel is entered in **S-mode, MMU on (satp written by loader), sp set, a0–a3/a7 = boot args**.

## 8. Emulation recommendation

Simplest *correct* entry point: **start at the loader entry 0x60060000 in M-mode**, with:
- RRAM (4 MiB @ 0x60000000) preloaded with loader.uf2 @ 0x60060000 + xous.uf2 @ 0x6009fd00,
- SRAM 2 MiB @ 0x61000000, IFRAM0/1 @ 0x50000000/0x50020000,
- external SPI flash model (behind UDMA SPIM) preloaded with swap.uf2 content at offset 0,
- stubs: DUART @ 0x40042000 (TX sink + "not busy" status), TRNG @ 0x4002e000 (return random),
  d11ctime/ticktimer, sysctrl/AO sysctrl (reads return plausible values; the boot1-set state must be faked),
  one-way counters/ACRAM returning Baosec board coding, flash JEDEC ID matching SPI_FLASH_IDS,
  ed25519 sigcheck: either implement (it's pure software — fine) or patch out; the pubkeys live in the RRAM image itself.
Skipping the loader (starting at kernel entry 0xffd006e8) is *not* simpler: you'd have to reproduce
phase1/phase2 (Sv32 page tables for 13 processes, IniF XIP mappings, swap page-table wiring, RPT/XPT trackers,
merged args at 0xffc00000) exactly. Skipping swap.uf2 is not viable either: the loader signature-checks it and halts on failure.
Later milestones need: IRQARRAY/0x9C0/0xDC0 interrupt delivery, ticktimer interrupts, USB UDC (usb-bao1x),
UDMA SPIM flash writes for the swapper, IOX, OLED/UDMA video (bao-video) for full badge behavior.

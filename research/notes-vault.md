# notes-vault.md — agent-VAULT findings

## 2026-08-08 — PID 13 (dc34-vault) death: DEFINITIVELY downstream of the swapper

### Answer to the central question
**PID 13's `Instruction page fault of 0xffd12dd0` is 100% a downstream
consequence of the swapper (PID 2) dying. It is NOT an independent emulator
bug.** Neither leading hypothesis (emulator sepc save/restore infidelity,
bad AES-GCM-SIV/SPI-RAM decrypt of vault text pages) is implicated.

Two independent lines of evidence:

**(1) Negative: with the swapper alive, PID 13 never faults.**
In the current tree (agent-SWAP's fix landed mid-session) `boot_test
2000000000` runs clean: no `PROGRAM HALT`, no `panicked`, PID 2 alive at the
end (`satp=0x808611b8` → ASID 2), and dc34-vault runs all the way through
`pddb mount → GlobalConfig::init → Fido2 service → FIDO.READY`.

A dedicated scan (`src/bin/vaultpc.rs`) breakpointed *every* arrival of
pc == 0xffd12dd0 over 3.0e9 instructions and classified each by
satp.ASID/privilege. Result:

```
bp hits: 4110 by asid {17: 2672, 49: 303, 65: 12, 81: 16, 97: 9, 113: 18,
                       129: 17, 145: 17, 161: 745, 177: 18, 193: 21, 209: 262}
bp 0xffd12dd0 never hit UNMAPPED after 3015394416 insns
```

The map key is `(satp.ASID << 4) | prv`, so 17 = ASID 1/prv 1, 49 = ASID 3,
65 = ASID 4, 81 = 5, 97 = 6, 113 = 7, 129 = 8, 145 = 9, 161 = 10, 177 = 11,
193 = 12, **209 = ASID 13**. Every low nibble is 1:
every single arrival is **Supervisor mode** — including all 262 in ASID 13.
0xffd12dd0 is ordinary kernel text: L1[0x3ff]=0x18459801, L2=0x184738cf
(pa 0x611ce000, flags V|R|W|X|A|D, **U=0**). So the historical fault was a
*user-mode* fetch of a kernel-only page, and in a healthy system it never
happens.

**(2) Positive: killing only the swapper reproduces the fault exactly.**
`src/bin/vaultkill.rs` waits until the console prints `dc34-vault PID is 13`,
then single-steps until satp.ASID == 2 in User mode and forces
`pc = 0xfff00000` (kernel VA window, unmapped in every process) — i.e. it
kills PID 2 and nothing else. Console (scratchpad `kill3.log`):

```
[vaultkill] KILL ASID 2 at pc 0x20e64 (~572000001 insns)
PROGRAM HALT: CPU Exception on PID 2: Instruction page fault of 0xfff00000 at 0xfff00000
[!] Terminating process with PID 2
PROGRAM HALT: CPU Exception on PID 13: Instruction page fault of 0xffd12dd0 at 0xffd12dd0
[!] Terminating process with PID 13
!!! Unrecognized exception: IllegalInstruction(1dd18, 0)
PROGRAM HALT: CPU Exception on PID 5: Illegal instruction 0x00000000 at 0x0001dd18
[!] Terminating process with PID 5
```

Byte-for-byte the reported blocker signature, produced from a healthy tree by
the single intervention "swapper is dead". (PID 5 dying afterwards is the
same cascade one step further out.)

### Mechanism (why the address is *kernel* text)
The kernel's PID 13 crash dump is the tell:

```
Current thread 2:
PC:ffd12dd0   SP:fffefd70   RA:ffd0a966
GP:00000000   TP:60000000
```

`SP=0xfffefd70` is the **kernel's** default trap stack (`_start_trap` does
`li sp, 0xfffefff0`, asm.S:137), and `RA=0xffd0a966` is kernel text. So PID
13's *saved user thread context* contains the kernel's own in-flight
S-mode register file.

Chain: dc34-vault is IniS, so its text is demand-paged out of encrypted swap.
A text page fault takes the kernel into `Swap::blocking_activate_swapper()`
(kernel/src/swap.rs:~780), which does `make_callback_to(swapper_pid, ...)`
followed by `arch::syscall::resume(...)`. With PID 2 terminated, that
sequence never returns through `exit_blocking_call()` the way it should; the
kernel's transient state ends up written into PID 13's thread register file
and `sepc`. The kernel then leaves through `_xous_resume_context`
(VA 0xffd0078c; verified: `c.mv sp,a0` → `sc.w.rl zero,x1,(sp)` → 30 loads →
**`sret` = 0x10200073 at 0xffd007d0**, whose header says "Note that the SEPC
and SSTATUS should be set already"). SPP=0, so it drops to User mode with
`sepc` pointing into kernel text → instruction page fault on a U=0 page.

So the mechanism *is* an sepc clobber — but the clobber is a legitimate Xous
consequence of a dead swapper, not an emulator sepc bug. Emulator sret/trap
fidelity was checked directly at the sret site and is correct (SPP→prv,
SPIE→SIE, pc←sepc, reservation cleared).

### Hypothesis 2 (bad swap decrypt of vault text) — exonerated
dc34-vault is IniS, so *every* one of its text pages arrives through
`ReadFromSwap` → SPI-RAM read → AES-GCM-SIV decrypt. It now executes that
text all the way through `logo → handlers → menus → pddb mount → GlobalConfig
::init → Fido2 service → animation → FIDO.READY` and then runs the modals
progress UI. Thousands of correctly-decrypted instruction bytes across many
distinct pages; a single wrong page would have produced a garbage-instruction
fault long before. No decrypt or SPI-RAM defect is involved.
Corroborating: the fault address was never a garbage value — it was always
exactly 0xffd12dd0, a *valid kernel text* address, which is a control-flow
signature, not a data-corruption signature.

### Emulator changes made
- **`src/bus/devices/susres.rs`** (only functional change; not a file any
  other agent owns). Three fixes, all straight from `research/bao1x-utra.rs`
  `mod susres` (CONTROL bit0=PAUSE, bit1=LOAD; STATUS bit0=PAUSED):
  1. `STATUS.PAUSED` now mirrors `CONTROL.PAUSE` (was hardwired 0).
  2. `CONTROL.LOAD` reloads the counter from `RESUME_TIME`.
  3. `tick()` freezes the counter while paused.

  **Why it matters:** `bao1x-hal/src/clocks.rs::wfi()` (line ~571) does
  `wfo(CONTROL_PAUSE, 1); while rf(STATUS_PAUSED) == 0 {}` *before* the
  `wfi` instruction. With PAUSED stuck at 0 the hal-service susres thread
  spins forever on the **first** `susres.initiate_suspend()` — i.e. the very
  first time dc34-console's power manager idles the screen. This is latent
  today (see checklist item 4: power management is currently disabled) but
  would hard-hang the wake-on-keypress demo the moment VBUS is driven low.

- New debug bins (no core impact): `src/bin/vaultpc.rs` (pc-ring / PT /
  code dump at a filtered breakpoint), `src/bin/vaultkill.rs`
  (ASID-targeted process kill for causal experiments).

- **No edits to `src/cpu.rs` or `src/bus/soc.rs`.**

Verification after the susres change: `cargo test` 20/20 pass (incl.
`button_irq_chain`), differential test `8000 cases, 0 mismatches`, and
`boot_test 2000000000` hits every milestone (Xous Loader … KERNEL HANDOFF …
`bao_video: my PID is 11` … `PDDB.MOUNTED` … `FIDO.READY`) with no
`panicked` / `PROGRAM HALT`, ending in an identical state to the pre-change
run (pc=0x00020d84, t=22572ms).

---

## UI-gating checklist — what must be true for the screen to light up

Status as of this session's tree. Ordered by position in the chain.

### A. Prerequisites that are now SATISFIED (do not re-investigate)
1. **PID 2 (xous-swapper) survives.** Everything below collapses if it dies —
   see the causal experiment above. This is the single most important
   invariant; any future regression here will resurface as "PID 13 dies at
   0xffd12dd0".
2. **`SERVER_NAME_VAULT2` registers.** dc34-vault registers it at
   `main.rs:103`, *before* any of its heavy init. Proven live: dc34-console's
   power manager gets past `xns.request_connection_blocking(SERVER_NAME_VAULT2)`
   (power.rs:252), and the vault reaches `FIDO.READY` (main.rs:237).
3. **PDDB mounts** (`PDDB.MOUNTED`) — required by `GlobalConfig::init()`,
   which the vault does before its UI loop.
4. **hal-service TRNG / BIO** answers (agent-BIO fix): pddb `TrngPool` and
   dc34-console `CmdEnv` no longer block.
5. **Keyboard listeners register**: `_Graphics_`(17), `_dc34_pwr_mgr_`(19),
   `_Modal Dialog Server_`(20), `_Bao console application_`(21). The
   DKPC→AO_SYSCTRL bit3→IRQARRAY2(idx 12) bit14→keyboard-server chain is
   proven end-to-end.
6. **The panel paints.** `boot_test 2000000000` ends with **1157 lit
   pixels** — this is the vault's `modals` "Encrypting apps…" progress bar,
   drawn through the real gfx/bao_video/SPIM2/SH1107 path.

### B. What still gates the *actual vault UI*
7. **`keystore.ensure_swap_encryption()` must reach 100% — SATISFIED, but it
   takes ~6-7e9 instructions.** dc34-vault main.rs:~258-296 blocks in a
   private `_use once server_` loop, showing a `modals` "Encrypting apps…"
   progress bar, until the keystore reports progress==100. The vault's real
   `loop { receive_message(sid) }` UI (main.rs:~300) does not start until
   then. Measured on a 12e9-instruction control run
   (`vaultkill 12000000000 0 0`):
   - 2.0e9 insns → bar at 22%, **1157 lit pixels** (the progress modal)
   - ~6.5e9 insns → `FIDO2 ed25519 verification passed` then
     `_|TT|_SWAP.ENCRYPTED,_|TE|_` (keystore server.rs:225)
   - 12e9 insns → console silent (the vault UI logs at debug/trace),
     **2368 lit pixels** — the vault's own UI is now on screen.

   So the browser build needs to run well past the ~2e9 mark that most
   debug harnesses default to before the real vault UI appears. Not a bug,
   just throughput. First boot only: this is the virgin-PDDB path (PDDB
   format + `Cryptographic 'erase': …/2621440` + swap encryption); a warm
   boot should be far shorter.
8. **`VaultOp::Redraw` must be delivered.** Painting is driven by
   `vault_ui.redraw()` under `VaultOp::Redraw`, whose sources are (a) the
   TOTP `pumper` thread (started at main.rs:~222, kick-started immediately)
   and (b) `VaultOp::KeyPress`. The pumper is self-sustaining, so once item 7
   clears, frames should flow without host input.
9. **Initial mode is `VaultMode::FactoryTest`.** `read_badgetype_pins()`
   (config.rs:510) reads `SAO_GPIO[..3]`; our IOX models all external inputs
   as pulled high (`inputs: [0xffff; 6]`, iox.rs:47) → bits = 0b111 → the
   `BadgeType::try_from` fallback `BadgeType::None`, and with an empty PDDB
   `attach_state = FactoryNew` → `initial_mode = VaultMode::FactoryTest`.
   Log confirms: `badge type measured: None, stored type: None,
   attach_state: FactoryNew` / `initial mode: FactoryTest`.
   Consequence: the first screen is the **factory-test UI**, not the normal
   Idle vault UI. To get the Idle UI you must model an attached SAO (drive
   the `SAO_GPIO[..3]` pins to a valid `BadgeType` code) — that also flips
   `AttachState` to `FirstMate`/`Matched`.

### C. What gates screen-OFF-then-wake-on-keypress (currently unreachable)
10. **VBUS (IOX port A, pin 4) must read LOW.** power.rs:297:
    `if !pwr_mgr_enabled || vbus_state == IoxValue::High { last_action_time_ms
    = now_ms; }` — with VBUS high the idle timer is reset every 2.5 s poll, so
    the 60 s (`WFI_IDLE_SEC_INIT`) timeout NEVER fires and the screen never
    turns off. Our IOX defaults PA4 high ⇒ the badge believes it is plugged
    in. **There is no host-side export to drive an arbitrary IOX pin**
    (`Iox::set_pin(port, bit, level)` exists in `src/bus/devices/iox.rs:99`
    but is only reachable via `emu_set_button`'s port-F matrix path). Adding
    an `emu_set_pin`/`emu_set_vbus` export to `src/lib.rs` is the missing
    piece. *(Left unimplemented on purpose — `src/lib.rs` is being actively
    edited by the display agent this session.)*
11. **`pwr_mgr_enabled` must be true.** Two independent gates:
    - `PowerManagerOp::Boot` — sent by dc34-vault at main.rs:~168 when
      `read_badgetype_pins() == BadgeType::None` (our case, so it *is* sent,
      early, before the pddb mount), or otherwise via
      `GlobalConfig::power_manager_boot_finished()` on the first
      `VaultOp::Redraw`.
    - `PowerManagerOp::Enable` — sent by
      `GlobalConfig::update_power_state()` (config.rs:245) on every vault
      mode change. **`VaultMode::FactoryTest => (false, 0)` explicitly
      DISABLES power management.** So while item 9 holds (FactoryTest), the
      screen will never idle off even with VBUS low.
12. **susres suspend must complete.** `susres.initiate_suspend()` →
    hal-service susres thread → `clk_mgr.wfi()`. Fixed this session (see
    "Emulator changes"): the `CONTROL_PAUSE` / `STATUS_PAUSED` handshake now
    works. Remaining unknowns on that path, not yet exercised:
    sysctrl `SFR_CGUSEL0/1`, `SFR_CGUSET`, `SFR_CGUFD_CFGFDCR_0_4_0`,
    `SFR_IPCEN/IPCCR/IPCARIPFLOW`, `SFR_CGULP`, and ao_sysctrl `CR_CR`,
    `CR_WKUPMASK`, `CR_RSTCRMASK`, `SFR_PMUDFTSR`, `SFR_OSCCR` — all
    write-only pokes with no read-back spin except the susres one, so they
    should be harmless as stubs. `restore_wfi()` calls `request_freq()`
    which may spin on a PLL-lock bit — check if suspend/resume is exercised.
13. **Wake:** the `wfi` in `clocks.rs` is a real WFI; our CPU wakes on any
    enabled pending interrupt, and DKPC→IRQARRAY2 delivery is proven. On
    wake, `PowerManagerOp::KeyPress` (power.rs:515) calls
    `gfx.set_power(true)` when `wfi_awaiting_keypress`, which reaches
    bao-video `GfxOpcode::PowerUp` → `display.powerup(); sleep 5ms;
    display.init(); display.pop()` (services/bao-video/src/main.rs:853).
    `PowerDown` is `display.stash(); display.powerdown()`.
    `Oled128x128::powerdown()` (bao1x-hal/src/sh1107.rs:496) asserts the
    peripheral reset, drives C/D low, and pulls the **panel power GPIO**
    (`power_port`/`power_pin`) low; `powerup()` (line 508) reverses it. The
    driver then gates *all* SPI traffic on its internal `powerdown` flag
    (`send_command` line 430, `draw` line 521), so the emulator sees simply
    "no more SPI bytes". **Implication for the display agent:** unless the
    SH1107 model watches that power GPIO and blanks `oled.fb`, a
    `gfx.set_power(false)` will look like a frozen image in the browser
    rather than a dark screen — and the subsequent `powerup(); init();
    pop()` re-runs the full init sequence, so the model must tolerate
    re-initialization (page/column addressing reset, inverse-video 0xA7
    re-applied) mid-session.

### D. Non-issues (confirmed, don't chase)
- `No accelerometer found!` (power.rs:165) is benign — the LIS2DH12 I2C probe
  NAKs, so `accel` is `None`. It only skips MotionIrq/orientation handling
  and the `kbd.inject_key('🔼')` nudge at Boot. Nothing in the paint path
  depends on it.
- `ADC pipe-clearing value 0` is fine.
- The periodic `SetContrastControl(0x3f)` traffic from bao_video is the
  dc34-console LED/brightness thread, not a stuck loop.
- The **watchdog cannot bite**: `wdg_intf` @ 0x4004_1000 is a read-as-written
  `StubRegs` (src/bus/soc.rs:142), so `wdt.enable()/feed()/disable()` are
  no-ops and no WDT reset can ever fire. `get_wdt_clk_ms()` (power.rs:705)
  *would* `panic!("Can't get pclk")` if the susres `GetPclk` call failed —
  it doesn't, so the pclk path is fine.

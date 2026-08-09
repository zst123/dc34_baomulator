//! Concrete SoC device fabric: owns every peripheral model, routes physical
//! accesses by address, executes UDMA transfers, and propagates cross-device
//! wires (keypad → AO flag → IRQARRAY → 0xDC0, IOX pins → OLED C/D,
//! SPIM chip-selects → flash/OLED/SPIRAM).

use super::devices::*;
use super::MemRegion;

pub struct Soc {
    pub ticktimer: TickTimer,
    pub timer0: Timer0,
    pub d11ctime: D11cTime,
    pub irqarray: [IrqArray; 20],
    pub duart: Duart,
    pub trng: Trng,
    pub dkpc: Dkpc,
    pub ao_sysctrl: AoSysctrl,
    pub iox: Iox,
    pub sysctrl: Sysctrl,
    pub udma_ctrl: UdmaCtrl,
    pub spim: [Spim; 4],
    pub uarts: [UdmaUart; 4],
    pub coreuser: Coreuser,
    pub mailbox: Mailbox,
    pub susres: Susres,
    pub combohash: ComboHash,
    pub udc: Udc,
    pub i2c: [UdmaI2c; 4],
    pub adc: UdmaAdc,
    pub cam: UdmaCam,
    pub bio: crate::bus::devices::bio::Bio,
    pub flash: SpiFlash,
    pub spiram: SpiRam,
    pub oled: Sh1107,
    /// console output bytes drained by the host
    pub console: Vec<u8>,
    /// debug: log SCE (crypto) aperture accesses to the console
    pub log_sce: bool,
    /// debug: tx_saddr of the last 64 OLED-routed drains
    pub addr_log: Vec<u32>,
    /// debug: satp of the last 64 OLED-routed xfers
    pub satp_log: Vec<u32>,
    pub satp: u32,
    /// debug: CS number of the last 64 OLED-routed xfers
    pub cs_log: Vec<u8>,
    /// debug: caller pcs of the last few OLED xfers (who drives SPIM2)
    pub oled_pc_log: std::collections::VecDeque<u32>,
    pub cur_pc: u32,
    /// one-way counters: shadow hardware counters for the RRAM page at
    /// ONEWAY_BASE; writing 0 to a slot increments it (acram.rs inc())
    pub owc: [u32; 256],
    /// catch-all register-file stubs for apertures we don't model yet
    stubs: Vec<StubRegs>,
    /// Deferred device time: nanoseconds handed to `tick` since the last
    /// `settle`, and the number of `tick` calls they arrived in. See `settle`.
    /// Virtual clock: `settled_ns` is what the peripherals have already
    /// absorbed, `pend_ns`/`pend_calls` the deferred remainder. They live
    /// together so the per-instruction `tick` touches one cache line.
    settled_ns: u64,
    pend_ns: u64,
    pend_calls: u64,
    /// Inclusive physical address range written by UDMA since the bus last
    /// looked (`dma_lo > dma_hi` = nothing). Peripherals write straight into
    /// the memory regions, bypassing `write*_phys`, so the CPU's decoded-block
    /// cache would miss those writes; `Machine` drains this after every SoC
    /// write and invalidates the pages it covers. This is the "self-modifying
    /// by DMA" case the swapper's page decryption creates.
    pub dma_lo: u32,
    pub dma_hi: u32,
    /// Memoized `irq_pending` aggregate, plus the two things that can make it
    /// stale. The run loop samples the interrupt lines every 64 instructions —
    /// ~47 M times over the 3e9-instruction boot — and each sample used to cost
    /// a `settle` (five device ticks plus the cross-device `sync`) and a scan of
    /// all 20 IRQARRAYs, touching a cache line in nearly every peripheral. The
    /// answer almost never changes.
    ///
    /// The cache is **exact**, not an approximation. Exactly two kinds of event
    /// can change the aggregate:
    ///
    /// 1. A device access through this SoC's bus entry points, or a host-side
    ///    injection (`Machine::irq_invalidate`, used by the button/pin APIs).
    ///    Every one of them sets `irq_dirty`. Note reads count too: they are
    ///    rare (~0.34 % of loads) and some of them mutate (DKPC FIFO pops).
    /// 2. The passage of virtual time. Of everything `settle` advances, only
    ///    TICKTIMER (ms alarm) and TIMER0 (countdown) can move an interrupt
    ///    line, and both can only ever *set* their pending bit. SUSRES and
    ///    D11CTIME just move counters, BIO has no interrupt output, and the
    ///    `sync` wires (DKPC edge → AO_SYSCTRL → IRQARRAY2 line 14, IOX → OLED,
    ///    SPIM chip-selects) are driven by MMIO and host input, never by time.
    ///    So those two devices each report the earliest deferred-nanosecond
    ///    count at which their own line could move (`irq_change_dt`), and
    ///    `irq_deadline` is the earlier of the two in absolute virtual time.
    ///
    /// Skipping the `settle` along with the recompute stays exact for the same
    /// reason batching `tick` is: nothing observes device state in between, and
    /// every observation point (MMIO, `Machine::settle`, this function when it
    /// does recompute) settles first, so the replay is unchanged.
    irq_cache: u32,
    irq_dirty: bool,
    /// Absolute virtual ns at which `irq_cache` expires; `u64::MAX` = only an
    /// access can invalidate it.
    irq_deadline: u64,
    /// Instrumentation: how many samples actually had to recompute.
    pub irq_recomputes: u64,
}

pub const ONEWAY_BASE: u32 = 0x603d_a000;
pub const ONEWAY_STRIDE: u32 = 32;

pub const TICKTIMER_BASE: u32 = 0xe001_b000;
pub const TIMER0_BASE: u32 = 0xe001_c000;
pub const D11CTIME_BASE: u32 = 0xe000_0000;
pub const IRQARRAY_BASE: u32 = 0xe000_4000;
pub const DUART_BASE: u32 = 0x4004_2000;
pub const TRNG_BASE: u32 = 0x4002_e000;
pub const DKPC_BASE: u32 = 0x4006_4000;
pub const AO_SYSCTRL_BASE: u32 = 0x4006_0000;
pub const IOX_BASE: u32 = 0x5012_f000;
pub const SYSCTRL_BASE: u32 = 0x4004_0000;
pub const UDMA_CTRL_BASE: u32 = 0x5010_0000;
pub const UDMA_UART_BASE: u32 = 0x5010_1000;
pub const SPIM_BASE: u32 = 0x5010_5000;
pub const UDMA_CAM_BASE: u32 = 0x5010_f000;
pub const COREUSER_BASE: u32 = 0xe000_2000;
pub const MAILBOX_BASE: u32 = 0xe001_8000;
pub const SUSRES_BASE: u32 = 0xe000_1000;
pub const XIP_BASE: u32 = 0x7000_0000;

/// Inert read-as-written register file used for unmodeled apertures.
pub struct StubRegs {
    pub base: u32,
    pub size: u32,
    pub name: &'static str,
    pub regs: Vec<u32>,
}

impl StubRegs {
    fn new(base: u32, size: u32, name: &'static str) -> StubRegs {
        StubRegs { base, size, name, regs: vec![0; (size / 4) as usize] }
    }
}

impl Soc {
    pub fn new() -> Soc {
        Soc {
            ticktimer: TickTimer::new(),
            timer0: Timer0::new(),
            d11ctime: D11cTime::new(),
            irqarray: core::array::from_fn(|_| IrqArray::new()),
            duart: Duart::new(),
            trng: Trng::new(),
            dkpc: Dkpc::new(),
            ao_sysctrl: AoSysctrl::new(),
            iox: Iox::new(),
            sysctrl: Sysctrl::new(),
            udma_ctrl: UdmaCtrl::new(),
            spim: core::array::from_fn(|i| Spim::new(i as u8)),
            uarts: core::array::from_fn(|i| UdmaUart::new(i as u8)),
            coreuser: Coreuser::new(),
            mailbox: Mailbox::new(),
            susres: Susres::new(),
            combohash: ComboHash::new(),
            udc: Udc::new(),
            i2c: core::array::from_fn(|i| UdmaI2c::new(i as u8)),
            adc: UdmaAdc::new(),
            cam: UdmaCam::new(),
            bio: crate::bus::devices::bio::Bio::new(),
            flash: SpiFlash::new(),
            spiram: SpiRam::new(),
            oled: Sh1107::new(),
            addr_log: Vec::new(),
            satp_log: Vec::new(),
            satp: 0,
            cs_log: Vec::new(),
            oled_pc_log: std::collections::VecDeque::new(),
            cur_pc: 0,
            owc: {
                let mut o = [0u32; 256];
                o[81] = 2; // BoardTypeCoding = Oem (dc34 build), soc-map.md §10
                o
            },
            console: Vec::new(),
            log_sce: false,
            stubs: vec![
                StubRegs::new(0x4000_0000, 0x1000, "rrc"),
                StubRegs::new(0x4001_0000, 0x1000, "qfc"),
                StubRegs::new(0x4001_1000, 0x1000, "pl230"),
                StubRegs::new(0x4001_2000, 0x1000, "mdma"),
                StubRegs::new(0x4001_3000, 0x1000, "mbox_apb"),
                StubRegs::new(0x4001_4000, 0x1000, "coresub_sramtrm"),
                StubRegs::new(0x4002_8000, 0x1000, "sce_glbsfr"),
                StubRegs::new(0x4002_9000, 0x1000, "scedma"),
                StubRegs::new(0x4002_c000, 0x1000, "pke"),
                StubRegs::new(0x4002_d000, 0x1000, "aes"),
                StubRegs::new(0x4002_f000, 0x1000, "alu"),
                StubRegs::new(0x4004_1000, 0x1000, "wdg_intf"),
                StubRegs::new(0x4004_3000, 0x1000, "timer_intf"),
                StubRegs::new(0x4004_4000, 0x1000, "evc"),
                StubRegs::new(0x4004_5000, 0x1000, "rbist_wrp"),
                StubRegs::new(0x4005_2000, 0x1000, "mesh"),
                StubRegs::new(0x4005_3000, 0x1000, "sensorc"),
                StubRegs::new(0x4005_4000, 0x1000, "gluechain"),
                StubRegs::new(0x4006_5000, 0x1000, "aobureg"),
                StubRegs::new(0x5012_0000, 0x1000, "pwm"),
                StubRegs::new(0x5012_1000, 0x1000, "sddc"),
                StubRegs::new(0x5012_2000, 0x1000, "apb_thru"),
                StubRegs::new(0xe000_3000, 0x1000, "csrtest"),
                StubRegs::new(0xe001_9000, 0x1000, "mb_client"),
                StubRegs::new(0xe001_a000, 0x1000, "resetvalue"),
            ],
            settled_ns: 0,
            pend_ns: 0,
            pend_calls: 0,
            dma_lo: u32::MAX,
            dma_hi: 0,
            irq_cache: 0,
            irq_dirty: true,
            irq_deadline: 0,
            irq_recomputes: 0,
        }
    }

    /// Record that UDMA wrote `addr` (see `dma_lo`/`dma_hi`).
    #[inline]
    fn dma_note(&mut self, addr: u32) {
        if addr < self.dma_lo {
            self.dma_lo = addr;
        }
        if addr > self.dma_hi {
            self.dma_hi = addr;
        }
    }

    /// OWC hardware semantics: write of 0 to a slot address increments the
    /// shadow counter (writes of other values are ignored).
    pub fn owc_write(&mut self, addr: u32, val: u32) {
        self.irq_invalidate();
        let slot = ((addr - ONEWAY_BASE) / ONEWAY_STRIDE) as usize;
        if slot < 256 && val == 0 {
            self.owc[slot] = self.owc[slot].saturating_add(1);
        }
    }

    pub fn owc_read(&mut self, addr: u32) -> u32 {
        let slot = ((addr - ONEWAY_BASE) / ONEWAY_STRIDE) as usize;
        if slot < 256 {
            self.owc[slot]
        } else {
            0
        }
    }

    /// Load bytes into SoC-owned storage (SPI flash XIP image at 0x7000_0000).
    pub fn load_bytes(&mut self, addr: u32, bytes: &[u8]) -> bool {
        self.irq_invalidate();
        if addr >= XIP_BASE {
            return self.flash.load_image(addr - XIP_BASE, bytes);
        }
        false
    }

    /// RRC (0x4000_0000) SFR_RRCCR bit1 = WRITE_CMD: while set, writes of the
    /// magic command words (0x5200 load-buffer / 0x9528 write-buffer) to the
    /// RRAM array are controller commands, not data (bao1x-hal rram.rs
    /// write_u32_aligned / rram_handler). Data words land via plain stores.
    pub fn rrc_write_cmd_active(&self) -> bool {
        self.stubs
            .iter()
            .find(|s| s.base == 0x4000_0000)
            .map(|s| s.regs[0] & 0x2 != 0)
            .unwrap_or(false)
    }

    /// Recompute cross-device wires. Call after every device access and tick.
    fn sync(&mut self) {
        // DKPC event → AO_SYSCTRL SFR_AOFR bit3
        if self.dkpc.take_irq() {
            self.ao_sysctrl.set_flag(3);
        }
        // AO_SYSCTRL SFR_AOFR bit3 → IRQARRAY2 bit14 (level).
        // IRQARRAY2 lives at 0xe001_0000 = address index 12 (address order ≠
        // IRQ order on bao1x; see irq_pending()).
        let dkpc_line = self.ao_sysctrl.flag(3);
        self.irqarray[12].set_line(14, dkpc_line);
        // IOX port C bit2 → OLED C/D
        let cd = self.iox.port_out(Iox::PORT_C) & (1 << 2) != 0;
        self.oled.set_cd(cd);
        // IOX port C bit4 → OLED power rail (`setup_oled_power_pin`, PC4 on all
        // baosec variants; low = power cut).
        //
        // Peripheral reset is **PA6, active HIGH** on this badge. dc34 builds
        // with `oem-baosec-lite` (research/kernel-side.md), and
        // bao1x-hal/src/board/baosec.rs gates the reset pin on that feature:
        //   #[cfg(not(oem-baosec-lite))] PC6, assert = Low
        //   #[cfg(oem-baosec-lite)]      PA6, assert = High   <-- dc34
        // Do NOT use PC6 here: on dc34 PC6 is `SAO_GPIO[1]` (dc34-api
        // SAO_GPIO = [(PC,5),(PC,6),(PC,14)]), an *input* that dc34-vault's
        // `read_badgetype_pins()` samples to derive `BadgeType`. Treating it as
        // the reset line both misses real resets and would let a badge-type
        // probe blank the panel.
        //
        // bao-video's GfxOpcode::PowerDown/PowerUp drive these via
        // Oled128x128::powerdown()/powerup(); they are the only display path
        // the loader's boot logo does NOT exercise. Read the raw GPIOOUT latch
        // (see Iox::port_out_raw) because these levels are inherited from
        // boot1, before the loader configures the pin direction.
        self.oled.set_power(self.iox.port_out_raw(Iox::PORT_C) & (1 << 4) != 0);
        self.oled.set_reset(self.iox.port_out_raw(Iox::PORT_A) & (1 << 6) != 0);
        // fixed SPIM device mapping: CS0 = SPI flash, CS1 = SPI RAM,
        // on both memory channels (baosec uses SPIM1; dabao uses SPIM0)
        self.spim[0].set_spi_device(FLASH_DEV);
        self.spim[1].set_spi_device(FLASH_DEV);
        self.spim[2].set_spi_device(OLED_DEV);
    }

    fn stub(&mut self, addr: u32) -> Option<&mut StubRegs> {
        self.stubs
            .iter_mut()
            .find(|s| addr >= s.base && addr < s.base + s.size)
    }

    fn route_read(&mut self, addr: u32) -> u32 {
        if self.log_sce && matches!(addr >> 12, 0x4002b | 0x40029 | 0x40028 | 0x4002e | 0x4002d | 0x4002f) {
            if self.console.len() < 32768 {
                let msg = format!("[sce] r {addr:#x}\n");
                self.console.extend_from_slice(msg.as_bytes());
            }
        }
        let v = match addr {
            a if a >= TICKTIMER_BASE && a < TICKTIMER_BASE + 0x1000 => {
                self.ticktimer.read(a - TICKTIMER_BASE)
            }
            a if a >= TIMER0_BASE && a < TIMER0_BASE + 0x1000 => self.timer0.read(a - TIMER0_BASE),
            a if a >= D11CTIME_BASE && a < D11CTIME_BASE + 0x1000 => {
                self.d11ctime.read(a - D11CTIME_BASE)
            }
            a if a >= IRQARRAY_BASE && a < IRQARRAY_BASE + 20 * 0x1000 => {
                self.irqarray[((a - IRQARRAY_BASE) / 0x1000) as usize].read((a - IRQARRAY_BASE) % 0x1000)
            }
            a if a >= 0x4002_0000 && a < 0x4002_0000 + 0x2600 => {
                self.combohash.seg_read(a - 0x4002_0000, 4)
            }
            a if a >= 0x4002_b000 && a < 0x4002_b000 + 0x1000 => {
                self.combohash.read(a - 0x4002_b000)
            }
            a if a >= DUART_BASE && a < DUART_BASE + 0x1000 => self.duart.read(a - DUART_BASE),
            a if a >= TRNG_BASE && a < TRNG_BASE + 0x1000 => self.trng.read(a - TRNG_BASE),
            a if a >= DKPC_BASE && a < DKPC_BASE + 0x1000 => self.dkpc.read(a - DKPC_BASE),
            a if a >= AO_SYSCTRL_BASE && a < AO_SYSCTRL_BASE + 0x1000 => {
                self.ao_sysctrl.read(a - AO_SYSCTRL_BASE)
            }
            a if a >= IOX_BASE && a < IOX_BASE + 0x1000 => self.iox.read(a - IOX_BASE),
            a if a >= SYSCTRL_BASE && a < SYSCTRL_BASE + 0x1000 => self.sysctrl.read(a - SYSCTRL_BASE),
            a if a >= UDMA_CTRL_BASE && a < UDMA_CTRL_BASE + 0x1000 => {
                self.udma_ctrl.read(a - UDMA_CTRL_BASE)
            }
            a if a >= UDMA_UART_BASE && a < UDMA_UART_BASE + 4 * 0x1000 => {
                self.uarts[((a - UDMA_UART_BASE) / 0x1000) as usize].read((a - UDMA_UART_BASE) % 0x1000)
            }
            a if a >= SPIM_BASE && a < SPIM_BASE + 4 * 0x1000 => {
                self.spim[((a - SPIM_BASE) / 0x1000) as usize].read((a - SPIM_BASE) % 0x1000)
            }
            a if a >= 0x5010_9000 && a < 0x5010_9000 + 4 * 0x1000 => {
                self.i2c[((a - 0x5010_9000) / 0x1000) as usize].read((a - 0x5010_9000) % 0x1000)
            }
            a if a >= UDMA_CAM_BASE && a < UDMA_CAM_BASE + 0x1000 => {
                self.cam.read(a - UDMA_CAM_BASE)
            }
            a if a >= 0x5011_4000 && a < 0x5011_4000 + 0x1000 => self.adc.read(a - 0x5011_4000),
            a if a >= 0x5012_4000 && a < 0x5012_4000 + 0xc000 => {
                let v = self.bio.read(a);
                if self.bio.trace {
                    let (pc, asid) = (self.cur_pc, (self.satp >> 22) & 0x1ff);
                    self.bio.log_access(a, v, false, pc, asid);
                }
                v
            }
            a if a >= 0x5020_0000 && a < 0x5020_0000 + 0x1000 => self.udc.read(a - 0x5020_0000),
            a if a == 0x5012_400c => 0, // BIO SFR_FLEVEL: FIFOs always empty
            a if a >= COREUSER_BASE && a < COREUSER_BASE + 0x1000 => {
                self.coreuser.read(a - COREUSER_BASE)
            }
            a if a >= MAILBOX_BASE && a < MAILBOX_BASE + 0x1000 => self.mailbox.read(a - MAILBOX_BASE),
            a if a >= SUSRES_BASE && a < SUSRES_BASE + 0x1000 => self.susres.read(a - SUSRES_BASE),
            a if a >= XIP_BASE => self.flash.read32(a - XIP_BASE),
            _ => {
                if let Some(s) = self.stub(addr) {
                    s.regs[((addr - s.base) / 4) as usize]
                } else {
                    0
                }
            }
        };
        v
    }

    fn route_write(&mut self, addr: u32, val: u32) {
        if self.log_sce && (addr >> 12 == 0x4002b || addr >> 12 == 0x40029 || addr >> 12 == 0x40028 || addr >> 12 == 0x4002e || addr >> 12 == 0x4002d || addr >> 12 == 0x4002f) {
            if self.console.len() < 32768 {
                let msg = format!("[sce] w {addr:#x} <- {val:#x}\n");
                self.console.extend_from_slice(msg.as_bytes());
            }
        }
        match addr {
            a if a >= TICKTIMER_BASE && a < TICKTIMER_BASE + 0x1000 => {
                self.ticktimer.write(a - TICKTIMER_BASE, val)
            }
            a if a >= TIMER0_BASE && a < TIMER0_BASE + 0x1000 => {
                self.timer0.write(a - TIMER0_BASE, val)
            }
            a if a >= D11CTIME_BASE && a < D11CTIME_BASE + 0x1000 => {
                self.d11ctime.write(a - D11CTIME_BASE, val)
            }
            a if a >= IRQARRAY_BASE && a < IRQARRAY_BASE + 20 * 0x1000 => {
                self.irqarray[((a - IRQARRAY_BASE) / 0x1000) as usize]
                    .write((a - IRQARRAY_BASE) % 0x1000, val)
            }
            a if a >= 0x4002_0000 && a < 0x4002_0000 + 0x2600 => {
                self.combohash.seg_write(a - 0x4002_0000, 4, val)
            }
            a if a >= 0x4002_b000 && a < 0x4002_b000 + 0x1000 => {
                self.combohash.write(a - 0x4002_b000, val);
                if false && self.log_sce && a - 0x4002_b000 == 0x04 && val == 0x5a {
                    let d = self.combohash.last_digest;
                    let msg = format!("[hash] kick {} opt1={:#x} ifstart={} digest={:02x?} msg={:02x?}
",
                        self.combohash.kicks, self.combohash.regs_get(0x10), self.combohash.regs_get(0x14) & 4 != 0, &d[..16], &self.combohash.seg[0x400..0x410]);
                    self.console.extend_from_slice(msg.as_bytes());
                }
            }
            a if a >= DUART_BASE && a < DUART_BASE + 0x1000 => {
                if let Some(b) = self.duart.write_tx(a - DUART_BASE, val) {
                    self.console.push(b);
                }
            }
            a if a >= TRNG_BASE && a < TRNG_BASE + 0x1000 => self.trng.write(a - TRNG_BASE, val),
            a if a >= DKPC_BASE && a < DKPC_BASE + 0x1000 => self.dkpc.write(a - DKPC_BASE, val),
            a if a >= AO_SYSCTRL_BASE && a < AO_SYSCTRL_BASE + 0x1000 => {
                self.ao_sysctrl.write(a - AO_SYSCTRL_BASE, val)
            }
            a if a >= IOX_BASE && a < IOX_BASE + 0x1000 => self.iox.write(a - IOX_BASE, val),
            a if a >= SYSCTRL_BASE && a < SYSCTRL_BASE + 0x1000 => {
                self.sysctrl.write(a - SYSCTRL_BASE, val)
            }
            a if a >= UDMA_CTRL_BASE && a < UDMA_CTRL_BASE + 0x1000 => {
                self.udma_ctrl.write(a - UDMA_CTRL_BASE, val)
            }
            a if a >= UDMA_UART_BASE && a < UDMA_UART_BASE + 4 * 0x1000 => {
                self.uarts[((a - UDMA_UART_BASE) / 0x1000) as usize]
                    .write((a - UDMA_UART_BASE) % 0x1000, val)
            }
            a if a >= SPIM_BASE && a < SPIM_BASE + 4 * 0x1000 => {
                if self.log_sce && a < 0x5010_7000 && self.console.len() < 2_000_000 {
                    let msg = format!("[spim] w {a:#x} <- {val:#x}\n");
                    self.console.extend_from_slice(msg.as_bytes());
                }
                self.spim[((a - SPIM_BASE) / 0x1000) as usize].write((a - SPIM_BASE) % 0x1000, val)
            }
            a if a >= 0x5010_9000 && a < 0x5010_9000 + 4 * 0x1000 => {
                let ch = ((a - 0x5010_9000) / 0x1000) as usize;
                self.i2c[ch].write((a - 0x5010_9000) % 0x1000, val);
                self.i2c[ch].complete();
            }
            a if a >= UDMA_CAM_BASE && a < UDMA_CAM_BASE + 0x1000 => {
                let now = self.settled_ns + self.pend_ns;
                self.cam.write(a - UDMA_CAM_BASE, val, now)
            }
            a if a >= 0x5011_4000 && a < 0x5011_4000 + 0x1000 => {
                self.adc.write(a - 0x5011_4000, val)
            }
            a if a >= 0x5012_4000 && a < 0x5012_4000 + 0xc000 => {
                self.bio.log_write(a, val, self.cur_pc, (self.satp >> 22) & 0x1ff);
                self.bio.write(a, val)
            }
            a if a >= 0x5020_0000 && a < 0x5020_0000 + 0x1000 => self.udc.write(a - 0x5020_0000, val),
            a if a >= COREUSER_BASE && a < COREUSER_BASE + 0x1000 => {
                self.coreuser.write(a - COREUSER_BASE, val)
            }
            a if a >= MAILBOX_BASE && a < MAILBOX_BASE + 0x1000 => {
                self.mailbox.write(a - MAILBOX_BASE, val)
            }
            a if a >= SUSRES_BASE && a < SUSRES_BASE + 0x1000 => {
                self.susres.write(a - SUSRES_BASE, val)
            }
            a if a >= XIP_BASE => self.flash.write32(a - XIP_BASE, val),
            _ => {
                if let Some(s) = self.stub(addr) {
                    s.regs[((addr - s.base) / 4) as usize] = val;
                }
            }
        }
    }

    // ---- external interface (called by Machine) ----

    pub fn read32(&mut self, addr: u32) -> u32 {
        self.irq_invalidate();
        self.settle();
        let v = self.route_read(addr);
        self.sync();
        v
    }

    pub fn write32(&mut self, addr: u32, val: u32, mem: &mut Vec<MemRegion>) {
        self.irq_invalidate();
        self.settle();
        self.route_write(addr, val);
        // execute any UDMA transfers triggered by the write
        for ch in 0..4 {
            self.spim_exec(ch, mem);
        }
        // ADC RX completes immediately with a plausible battery sample
        if self.adc.rx_cfg & 0x10 != 0 {
            self.adc.r_busy = true;
            let n = self.adc.rx_size as usize;
            for i in 0..n.min(4) {
                let sample: u16 = 0x0c80; // ~3.9V battery
                let a = self.adc.rx_saddr.wrapping_add(i as u32);
                self.dma_note(a);
                mem_w8(mem, a, (sample >> (8 * (i % 2))) as u8);
            }
            self.adc.rx_cfg &= !0x10;
            self.adc.rx_saddr = 0;
            self.adc.rx_size = 0;
        }
        if self.adc.cmd_cfg & 0x10 != 0 {
            self.adc.r_busy = true;
            self.adc.cmd_cfg &= !0x10;
            self.adc.cmd_saddr = 0;
            self.adc.cmd_size = 0;
        }
        for ch in 0..4 {
            self.i2c_exec(ch, mem);
        }
        for ch in 0..4 {
            self.uart_exec(ch, mem);
        }
        self.sync();
        if self.sysctrl.reset_request {
            self.console.extend_from_slice(b"[emu] SYSCTRL reset requested (ignored)\n");
            self.sysctrl.reset_request = false;
        }
    }

    pub fn read8(&mut self, addr: u32) -> u8 {
        self.irq_invalidate();
        self.settle();
        if addr >= XIP_BASE {
            return self.flash.data.get((addr - XIP_BASE) as usize).copied().unwrap_or(0xff);
        }
        if (0x4002_0000..0x4002_0000 + 0x2600).contains(&addr) {
            return self.combohash.seg_read(addr - 0x4002_0000, 1) as u8;
        }
        self.read32(addr & !3) as u8
    }
    pub fn read16(&mut self, addr: u32) -> u16 {
        self.irq_invalidate();
        self.settle();
        if (0x4002_0000..0x4002_0000 + 0x2600).contains(&addr) {
            return self.combohash.seg_read(addr - 0x4002_0000, 2) as u16;
        }
        self.read32(addr & !3) as u16
    }
    pub fn write8(&mut self, addr: u32, val: u8, mem: &mut Vec<MemRegion>) {
        self.irq_invalidate();
        self.settle();
        if (0x4002_0000..0x4002_0000 + 0x2600).contains(&addr) {
            self.combohash.seg_write(addr - 0x4002_0000, 1, val as u32);
            return;
        }
        self.write32(addr & !3, val as u32, mem)
    }
    pub fn write16(&mut self, addr: u32, val: u16, mem: &mut Vec<MemRegion>) {
        self.irq_invalidate();
        self.settle();
        if (0x4002_0000..0x4002_0000 + 0x2600).contains(&addr) {
            self.combohash.seg_write(addr - 0x4002_0000, 2, val as u32);
            return;
        }
        self.write32(addr & !3, val as u32, mem)
    }

    /// Advance device time by `ns`.
    ///
    /// This is called once per emulated instruction, so it only *records* the
    /// time; the peripherals are advanced lazily by `settle`. Batching is
    /// semantically transparent because every point at which device state can
    /// be observed — any MMIO access, any interrupt-pending evaluation, and
    /// every host-visible boundary in `lib.rs` — settles first, so a settle is
    /// always an exact replay of the deferred `tick` calls (see `settle`).
    #[inline]
    pub fn tick(&mut self, ns: u64) {
        self.pend_ns += ns;
        self.pend_calls += 1;
    }

    /// `tick` applied `calls` times, totalling `ns` nanoseconds. The deferred
    /// state is just this (sum, count) pair, so folding is exact — identical to
    /// `calls` separate `tick(ns/calls)` calls as long as nothing observes
    /// device state in between, which the CPU guarantees by flushing before
    /// every op that can reach the bus.
    #[inline]
    pub fn tick_n(&mut self, ns: u64, calls: u64) {
        self.pend_ns += ns;
        self.pend_calls += calls;
    }

    /// Flush deferred time into the peripherals and re-propagate the
    /// cross-device wires.
    ///
    /// Only five of the ~25 peripherals model time at all, and each of them is
    /// replay-exact under batching:
    /// * `ticktimer`, `d11ctime`, `susres` accumulate ns in a
    ///   divide-with-remainder accumulator, so the chunking of the ns is
    ///   invisible (the ticktimer's alarm is `time >= target`, monotonic, so
    ///   collapsing several ms crossings into one still latches EV_PENDING);
    /// * `timer0` stops accumulating the instant it fires and only restarts on
    ///   an MMIO write, which settles first;
    /// * `bio` models FIFO drain per *tick call* rather than per ns, so it gets
    ///   the call count explicitly (`tick_n`).
    /// Everything else has an empty `tick`.
    #[inline]
    pub fn settle(&mut self) {
        if self.pend_calls != 0 {
            self.settle_slow();
        }
    }

    /// Virtual time in nanoseconds since reset: absorbed plus still-deferred.
    /// Exact whether or not the peripherals have been settled.
    #[inline]
    pub fn time_ns(&self) -> u64 {
        self.settled_ns + self.pend_ns
    }

    fn settle_slow(&mut self) {
        let ns = core::mem::take(&mut self.pend_ns);
        self.settled_ns += ns;
        let calls = core::mem::take(&mut self.pend_calls);
        self.ticktimer.tick(ns);
        self.timer0.tick(ns);
        self.d11ctime.tick(ns);
        self.susres.tick(ns);
        self.bio.tick_n(calls);
        self.sync();
    }

    /// Note that something other than the passage of time may have moved an
    /// interrupt line, so the memoized aggregate must be rebuilt. Every bus
    /// entry point below calls this; host-side injections that reach into a
    /// device model directly (`emu_set_button`, `emu_set_pin`, and the tests
    /// that drive `soc.dkpc`/`soc.irqarray` by hand) must call it through
    /// `Machine::irq_invalidate`.
    #[inline]
    pub fn irq_invalidate(&mut self) {
        self.irq_dirty = true;
    }

    /// Pending bits for custom CSR 0xDC0: bit N = IRQARRAYn, 20=ticktimer,
    /// 21=susres, 22=mailbox, 30=timer0.
    ///
    /// Memoized; see `irq_cache` for why that is exact.
    /// Nanoseconds until a device could next change an interrupt line on its
    /// own, i.e. without the guest touching anything. `u64::MAX` = never.
    ///
    /// This is `irq_deadline` (see `irq_cache`) expressed as a delta, and it is
    /// exactly what a sleeping core should skip to: only TICKTIMER and TIMER0
    /// have time-driven outputs, so nothing else can wake the CPU while it
    /// sits in WFI.
    #[inline]
    pub fn next_irq_dt(&self) -> u64 {
        if self.irq_deadline == u64::MAX {
            return u64::MAX;
        }
        self.irq_deadline.saturating_sub(self.time_ns())
    }

    #[inline]
    pub fn irq_pending(&mut self) -> u32 {
        if !self.irq_dirty && self.time_ns() < self.irq_deadline {
            return self.irq_cache;
        }
        self.irq_recompute()
    }

    #[inline(never)]
    fn irq_recompute(&mut self) -> u32 {
        self.settle();
        let p = self.irq_aggregate();
        self.irq_cache = p;
        self.irq_dirty = false;
        self.irq_recomputes += 1;
        // `settle` left nothing deferred, so virtual time is `settled_ns`.
        let dt = self.ticktimer.irq_change_dt().min(self.timer0.irq_change_dt());
        self.irq_deadline = self.settled_ns.saturating_add(dt);
        p
    }

    fn irq_aggregate(&mut self) -> u32 {
        let mut p = 0u32;
        for (i, a) in self.irqarray.iter_mut().enumerate() {
            if a.irq_pending() != 0 {
                // Address order (0xe000_4000 + i*0x1000) is NOT IRQ order:
                // idx0→IRQ0, idx1→IRQ1, idx2..=11→IRQ10..=19,
                // idx12..=19→IRQ2..=9 (bao1x-utra HW_IRQARRAYn_BASE/IRQn).
                let irq = match i {
                    0 | 1 => i,
                    2..=11 => i + 8,
                    _ => i - 10,
                };
                p |= 1 << irq;
            }
        }
        p |= self.ticktimer.irq_pending() & (1 << 20);
        p |= self.susres.irq_pending() & (1 << 21);
        p |= self.mailbox.irq_pending() & (1 << 22);
        p | (self.timer0.irq_pending() & (1 << 30))
    }

    // ---- camera frame path ----

    /// The camera port has a capture armed whose frame time has arrived.
    ///
    /// Deliberately cheap and settle-free: it is polled on the same cadence as
    /// `irq_pending` (every 64 instructions), and when no capture is armed
    /// `due_ns` is `u64::MAX` so this is two loads and a compare. `time_ns` is
    /// exact whether or not the peripherals have been settled, so no settle is
    /// needed to decide.
    #[inline]
    pub fn cam_due(&self) -> bool {
        self.cam.due(self.time_ns())
    }

    /// DMA the armed frame into memory and pulse IRQARRAY8's CAM_RX line.
    ///
    /// The line is pulsed rather than held: IRQARRAY resets to all-edge
    /// (EV_EDGE_TRIGGERED = 0xffff) and bao-video never reprograms it, so the
    /// rising edge latches EV_PENDING and the falling edge re-arms the next
    /// one. Holding it high would re-latch immediately after the handler's
    /// write-1-clear and storm.
    pub fn cam_deliver(&mut self, mem: &mut Vec<MemRegion>) {
        self.settle();
        let now = self.settled_ns;
        if let Some((lo, hi)) = self.cam.deliver(mem, now) {
            self.dma_note(lo);
            self.dma_note(hi);
        }
        self.irqarray[udma_cam::CAM_IRQ_ARRAY].set_line(udma_cam::CAM_RX_IRQ_LINE, true);
        self.irqarray[udma_cam::CAM_IRQ_ARRAY].set_line(udma_cam::CAM_RX_IRQ_LINE, false);
        self.irq_invalidate();
    }

    // ---- UDMA execution ----

    fn spim_xfer(&mut self, ch: usize, byte: u8, tx: bool) -> u8 {
        let r = self.spim_xfer_inner(ch, byte, tx);
        if self.log_sce && ch != 2 && self.console.len() < 2_000_000 {
            let msg = format!("[spim{ch}] xfer {byte:#04x} tx={tx} -> {r:#04x}\n");
            self.console.extend_from_slice(msg.as_bytes());
        }
        r
    }

    /// `tx` = host is transmitting (command/address/dummy/program clocks);
    /// `!tx` = host is receiving (read-data clocks). SPI slaves must only emit
    /// read data on !tx clocks: dummy clocks between address and data must not
    /// advance the slave's address counter.
    fn spim_xfer_inner(&mut self, ch: usize, byte: u8, tx: bool) -> u8 {
        match self.spim[ch].dev {
            OLED_DEV => {
                if self.cs_log.len() < 64 {
                    self.cs_log.push(self.spim[ch].cs_num);
                    self.satp_log.push(self.satp);
                    self.addr_log.push(self.spim[ch].tx_saddr);
                } else {
                    self.cs_log.remove(0);
                    self.cs_log.push(self.spim[ch].cs_num);
                    self.satp_log.remove(0);
                    self.satp_log.push(self.satp);
                    self.addr_log.remove(0);
                    self.addr_log.push(self.spim[ch].tx_saddr);
                }
                if self.oled_pc_log.back() != Some(&self.cur_pc) {
                    self.oled_pc_log.push_back(self.cur_pc);
                    if self.oled_pc_log.len() > 16 {
                        self.oled_pc_log.pop_front();
                    }
                }
                self.oled.xfer(byte);
                0xff
            }
            SPIRAM_DEV => self.spiram.xfer(byte, tx),
            _ => {
                // flash channel: CS1 = SPI RAM, CS0/default = flash
                if self.spim[ch].cs_asserted && self.spim[ch].cs_num == 1 {
                    self.spiram.xfer(byte, tx)
                } else {
                    self.flash.xfer(byte, tx)
                }
            }
        }
    }

    fn spim_drain_tx(&mut self, ch: usize, mem: &mut Vec<MemRegion>) {
        let addr = self.spim[ch].tx_saddr;
        let size = self.spim[ch].tx_size as usize;
        let rx_armed = self.spim[ch].rx_cfg & 0x10 != 0 && self.spim[ch].rx_size > 0;
        let rx_addr = self.spim[ch].rx_saddr;
        for i in 0..size {
            let b = mem_r8(mem, addr.wrapping_add(i as u32));
            // duplex transfers capture RX data on the same clocks
            let r = self.spim_xfer(ch, b, !rx_armed);
            if rx_armed && i < self.spim[ch].rx_size as usize {
                let a = rx_addr.wrapping_add(i as u32);
                self.dma_note(a);
                mem_w8(mem, a, r);
            }
        }
        self.spim[ch].tx_cfg &= !0x10;
        // uDMA clears channel registers on completion (drivers poll SADDR==0)
        self.spim[ch].tx_saddr = 0;
        self.spim[ch].tx_size = 0;
        if rx_armed {
            self.spim[ch].rx_cfg &= !0x10;
            self.spim[ch].rx_saddr = 0;
            self.spim[ch].rx_size = 0;
        }
    }

    fn spim_fill_rx(&mut self, ch: usize, mem: &mut Vec<MemRegion>) {
        let addr = self.spim[ch].rx_saddr;
        let size = self.spim[ch].rx_size as usize;
        for i in 0..size {
            let r = self.spim_xfer(ch, 0xff, false);
            let a = addr.wrapping_add(i as u32);
            self.dma_note(a);
            mem_w8(mem, a, r);
        }
        self.spim[ch].rx_cfg &= !0x10;
        self.spim[ch].rx_saddr = 0;
        self.spim[ch].rx_size = 0;
    }

    fn spim_exec(&mut self, ch: usize, mem: &mut Vec<MemRegion>) {
        if self.spim[ch].cmd_cfg & 0x10 != 0 {
            // CMD opcode stream (uDMA SPI command words)
            let base = self.spim[ch].cmd_saddr;
            let size = self.spim[ch].cmd_size as usize;
            let mut i = self.spim[ch].cmd_pos;
            let mut rpt_count = self.spim[ch].rpt_count;
            let mut rpt_start = self.spim[ch].rpt_start;
            let mut suspended = false;
            while i + 4 <= size {
                let word = mem_r32(mem, base.wrapping_add(i as u32));
                i += 4;
                if self.log_sce && ch != 2 && self.console.len() < 2_000_000 {
                    let msg = format!("[spim{ch}] cmd word {word:#x} op {:#x}\n", word >> 28);
                    self.console.extend_from_slice(msg.as_bytes());
                }
                // uDMA SPI command words (encoding per bao1x-hal SpimCmd::into()):
                // 0=CFG 1=SOT 2=SEND_CMD 3=SEND_ADDR 4=DUMMY 5=WAIT 6=TX_DATA
                // 7=RX_DATA 8=RPT 9=EOT 10=RPT_END 11=RX_CHECK 12=FULL_DUPL
                match word >> 28 {
                    0 => {}                            // SPI_CMD_CFG: clock config
                    1 => {
                        // SPI_CMD_SOT: assert chip select
                        self.spim[ch].cs_num = (word & 3) as u8;
                        self.spim[ch].cs_asserted = true;
                        self.flash.cs_start();
                        self.spiram.cs_start();
                    }
                    2 => {
                        // SPI_CMD_SEND_CMD: immediate value, bits[20:16]=bit count - 1
                        let bits = (((word >> 16) & 0x1f) + 1) as usize;
                        let nbytes = bits.div_ceil(8).max(1);
                        let val = word & 0xffff;
                        for k in 0..nbytes {
                            let b = (val >> (8 * (nbytes - 1 - k))) as u8;
                            self.spim_xfer(ch, b, true);
                        }
                    }
                    3 => {}                            // SPI_CMD_SEND_ADDR (unused by our drivers)
                    4 => {}                            // SPI_CMD_DUMMY (drivers fold dummy into TX_DATA)
                    5 => {}                            // SPI_CMD_WAIT
                    6 => {
                        // SPI_CMD_TX_DATA: SUSPEND until the TX channel is armed
                        // (real engine stalls the clock waiting for FIFO data)
                        if self.spim[ch].tx_cfg & 0x10 != 0 && self.spim[ch].tx_size > 0 {
                            self.spim_drain_tx(ch, mem);
                        } else {
                            suspended = true;
                            i -= 4;
                            break;
                        }
                    }
                    7 => {
                        // SPI_CMD_RX_DATA: SUSPEND until the RX channel is armed
                        if self.spim[ch].rx_cfg & 0x10 != 0 && self.spim[ch].rx_size > 0 {
                            self.spim_fill_rx(ch, mem);
                        } else {
                            suspended = true;
                            i -= 4;
                            break;
                        }
                    }
                    8 => {
                        // SPI_CMD_RPT: repeat until RPT_END (op 10)
                        rpt_count = word & 0xffff;
                        rpt_start = i;
                    }
                    9 => {
                        // SPI_CMD_EOT: end of transfer, deassert CS
                        self.spim[ch].cs_asserted = false;
                    }
                    10 => {
                        // SPI_CMD_RPT_END
                        if rpt_count > 1 {
                            rpt_count -= 1;
                            i = rpt_start;
                        }
                    }
                    11 => {}                            // SPI_CMD_RX_CHECK (unused so far)
                    12 => {
                        // SPI_CMD_FULL_DUPL: SUSPEND until TX and RX are armed
                        if self.spim[ch].tx_cfg & 0x10 != 0
                            && self.spim[ch].tx_size > 0
                            && self.spim[ch].rx_cfg & 0x10 != 0
                            && self.spim[ch].rx_size > 0
                        {
                            self.spim_drain_tx(ch, mem);
                        } else {
                            suspended = true;
                            i -= 4;
                            break;
                        }
                    }
                    op => {
                        if self.console.len() < 8192 {
                            let msg = format!("[emu] spim{ch}: unknown cmd op {op:#x} word {word:#x}\n");
                            self.console.extend_from_slice(msg.as_bytes());
                        }
                        break;
                    }
                }
            }
            if suspended {
                // stream stalls mid-flight, channel regs stay busy; resumed by
                // the next spim_exec (i.e. after the arming write)
                self.spim[ch].cmd_pos = i;
                self.spim[ch].rpt_count = rpt_count;
                self.spim[ch].rpt_start = rpt_start;
            } else {
                self.spim[ch].cmd_cfg &= !0x10;
                self.spim[ch].cmd_saddr = 0;
                self.spim[ch].cmd_size = 0;
                self.spim[ch].cmd_pos = 0;
                self.spim[ch].rpt_count = 0;
                self.spim[ch].rpt_start = 0;
            }
            // NB: TX/RX channels are only drained/filled by TX_DATA/RX_DATA/
            // FULL_DUPL words in the command stream, matching real uDMA
            // sequencing; arming a channel alone does not move data.
        }
    }

    /// Walk a pending uDMA I2C command stream and drive the bus.
    ///
    /// Command word encoding (bao1x-hal `I2cCmd::into()`): the top nibble is
    /// the opcode — 0=START, 1=WAIT_EVENT, 2=STOP, 4=RD_ACK, 6=RD_NACK,
    /// 7=WRITE_BYTE(imm), 8=WRITE(from TX channel), 9=EOT, A=WAIT, C=REPEAT,
    /// E=CONFIG(divider). The first WRITE_BYTE after a START is the address
    /// byte (`dev << 1 | read`); the next one, on a write transaction, is the
    /// register pointer.
    fn i2c_exec(&mut self, ch: usize, mem: &mut Vec<MemRegion>) {
        let Some((cbase, csize, rbase, rsize, tbase, tsize)) = self.i2c[ch].take_pending() else {
            return;
        };
        let (mut dev, mut reg) = (0u8, 0u8);
        // false = the next WRITE_BYTE is the address byte (`dev << 1 | read`),
        // true = it is the register pointer. A (repeated) START resets it.
        let mut addressed = false;
        let (mut rx_pos, mut tx_pos) = (0u32, 0u32);
        // bao1x-hal's cmd buffer is MAX_I2C_CMDLEN = 512 words; bound the walk
        // so a bogus SIZE can never spin the model
        let csize = csize.min(512 * 4);
        let mut i = 0u32;
        while i + 4 <= csize {
            let word = mem_r32(mem, cbase.wrapping_add(i));
            i += 4;
            match word >> 28 {
                0x0 => addressed = false, // START (also repeated start)
                0x7 => {
                    let b = (word & 0xff) as u8;
                    if !addressed {
                        dev = b >> 1;
                        addressed = true;
                    } else {
                        reg = b;
                    }
                }
                0x8 => {
                    // WRITE: one byte pulled from the TX channel
                    if tx_pos < tsize {
                        let v = mem_r8(mem, tbase.wrapping_add(tx_pos));
                        tx_pos += 1;
                        self.i2c[ch].dev_write(dev, reg, v);
                        reg = reg.wrapping_add(1);
                    }
                }
                0x4 | 0x6 => {
                    // RD_ACK / RD_NACK: one byte pushed into the RX channel
                    if rx_pos < rsize {
                        if let Some(v) = self.i2c[ch].dev_read(dev, reg) {
                            let a = rbase.wrapping_add(rx_pos);
                            self.dma_note(a);
                            mem_w8(mem, a, v);
                        }
                        rx_pos += 1;
                        reg = reg.wrapping_add(1);
                    }
                }
                _ => {} // STOP / CONFIG / WAIT / REPEAT / EOT: no bus data
            }
        }
    }

    fn uart_exec(&mut self, ch: usize, mem: &mut Vec<MemRegion>) {
        if self.uarts[ch].tx_cfg & 0x10 != 0 {
            let addr = self.uarts[ch].tx_saddr;
            let size = self.uarts[ch].tx_size as usize;
            let mut out = Vec::with_capacity(size);
            for i in 0..size {
                out.push(mem_r8(mem, addr.wrapping_add(i as u32)));
            }
            self.console.extend_from_slice(&out);
            self.uarts[ch].tx_cfg &= !0x10;
            self.uarts[ch].tx_saddr = 0;
            self.uarts[ch].tx_size = 0;
        }
        // RX: if armed and we have queued host input, deliver it
        if self.uarts[ch].rx_cfg & 0x10 != 0 && !self.uarts[ch].rx_queue.is_empty() {
            let addr = self.uarts[ch].rx_saddr;
            let size = self.uarts[ch].rx_size as usize;
            let n = size.min(self.uarts[ch].rx_queue.len());
            for i in 0..n {
                let b = self.uarts[ch].rx_queue.remove(0);
                let a = addr.wrapping_add(i as u32);
                self.dma_note(a);
                mem_w8(mem, a, b);
            }
            self.uarts[ch].rx_cfg &= !0x10;
            self.uarts[ch].rx_saddr = 0;
            self.uarts[ch].rx_size = 0;
        }
    }
}

// ---- memory-region DMA helpers ----

fn mem_r8(regs: &[MemRegion], addr: u32) -> u8 {
    for r in regs {
        if addr >= r.base && (addr - r.base) < r.data.len() as u32 {
            return r.data[(addr - r.base) as usize];
        }
    }
    0
}

fn mem_r32(regs: &[MemRegion], addr: u32) -> u32 {
    let mut v = 0u32;
    for i in 0..4 {
        v |= (mem_r8(regs, addr.wrapping_add(i)) as u32) << (8 * i);
    }
    v
}

fn mem_w8(regs: &mut [MemRegion], addr: u32, val: u8) {
    for r in regs {
        if addr >= r.base && (addr - r.base) < r.data.len() as u32 {
            if r.writable {
                r.data[(addr - r.base) as usize] = val;
            }
            return;
        }
    }
}

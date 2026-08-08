//! Button → DKPC → AO_SYSCTRL → IRQARRAY2 → 0xDC0 chain test (native).

use baomulator::bus::soc::{AO_SYSCTRL_BASE, DKPC_BASE, IOX_BASE, IRQARRAY_BASE};
use baomulator::bus::Machine;

#[test]
fn button_irq_chain() {
    let mut m = Machine::new();
    let mut cpu = baomulator::cpu::Cpu::new(0x1000_0000);
    // press "Center" (node 6, row1 col2) via the soc-facing APIs. `key_event`
    // reaches around the bus, so the memoized interrupt aggregate has to be
    // invalidated exactly as `emu_set_button` does it.
    m.soc.dkpc.key_event(6, true, 1);
    m.irq_invalidate();
    m.tick(1_000);
    // DKPC FIFO non-empty
    let sr1 = m.read32_phys(DKPC_BASE + 0x14);
    assert_eq!(sr1 & 1, 1, "DKPC SR1 should show FIFO non-empty");
    // event propagated to AO_SYSCTRL flag bit3 → IRQARRAY2 line14; the
    // keyboard driver enables IRQARRAY2 bit14 (EV_ENABLE) to see it.
    // NOTE: IRQARRAY2 lives at 0xe001_0000, which is *address index 12* in
    // `soc.irqarray[]` — bao1x address order ≠ IRQ order (idx12 → IRQ2).
    // Driven through the bus, the way the driver does it, so the memoized
    // aggregate is invalidated by the access itself.
    const IRQARRAY2: u32 = IRQARRAY_BASE + 12 * 0x1000;
    m.write32_phys(IRQARRAY2 + 0x14, 1 << 14);
    let pend = m.irq_pending();
    assert_ne!(pend & (1 << 2), 0, "0xDC0 bit2 should be pending, got {pend:#x}");
    // pop the event: press code = 0x10 + node
    let ev = m.read32_phys(DKPC_BASE + 0x20);
    assert_eq!(ev & 0xffff, 0x16, "Center press should pop code 0x16, got {ev:#x}");
    // irq line is edge-triggered at reset: pending latches until the
    // driver's EV_PENDING write-1-clear (AOFR clear alone doesn't drop it)
    m.write32_phys(AO_SYSCTRL_BASE + 0x40, 1 << 3);
    m.write32_phys(IRQARRAY2 + 0x10, 1 << 14);
    let pend2 = m.irq_pending();
    assert_eq!(pend2 & (1 << 2), 0, "bit2 should clear, got {pend2:#x}");

    // IOX matrix path: row PF6 driven low, center = row1 col2 -> PF4 col2
    m.soc.iox.set_button_matrix(1, 2, true);
    // firmware drives row1 (PF7) low: GPIOOUT port F bit7 = 0, OE bit7 = 1
    m.write32_phys(IOX_BASE + 0x148 + 4 * 5, 1 << 7); // OE
    m.write32_phys(IOX_BASE + 0x130 + 4 * 5, 0); // OUT low
    let gin = m.read32_phys(IOX_BASE + 0x178 + 4 * 5);
    assert_eq!(gin & (1 << 4), 0, "PF4 should read low while pressed, {gin:#x}");

    // CPU can take the interrupt via SEIP when masked
    cpu.csr[baomulator::cpu::CSR_SIM] = 1 << 2;
    cpu.csr[baomulator::cpu::CSR_MIDELEG] = 1 << 9;
    cpu.csr[baomulator::cpu::CSR_MIE] = 1 << 9;
    cpu.csr[baomulator::cpu::CSR_MSTATUS] = 1 << 1; // SIE
    cpu.prv = baomulator::cpu::PRV_S;
    m.soc.dkpc.key_event(6, false, 2); // release -> new event
    m.irq_invalidate();
    m.tick(1_000); // propagate DKPC -> AOFR -> IRQARRAY2
    let pend3 = m.irq_pending();
    assert_ne!(pend3 & (1 << 2), 0);
    let seip = if pend3 & cpu.csr[baomulator::cpu::CSR_SIM] != 0 { 1 << 9 } else { 0 };
    assert_ne!(seip, 0);
    let _ = (DKPC_BASE, IRQARRAY_BASE, AO_SYSCTRL_BASE);
}

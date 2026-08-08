//! The aggregate interrupt state reported by `Machine::irq_pending` (custom
//! CSR 0xDC0) is memoized so the run loop's 64-instruction sampling cadence
//! does not pay for a `settle` + 20-IRQARRAY scan every time. A memo that goes
//! stale is a *silent* bug — the emulator keeps running, it just never takes
//! the interrupt — so these tests compare the memoized path against a forced
//! recompute, sample for sample.
//!
//! `irq_invalidate()` immediately before a sample defeats the memo, which
//! makes it the un-memoized reference implementation.

use baomulator::bus::soc::{DKPC_BASE, IRQARRAY_BASE, TICKTIMER_BASE, TIMER0_BASE};
use baomulator::bus::Machine;

const IRQARRAY2: u32 = IRQARRAY_BASE + 12 * 0x1000;

/// One emulated instruction of virtual time, and the cadence `emu_run` samples
/// interrupts at.
const NS_PER_INSN: u64 = 10;
const SAMPLE_INSNS: u64 = 64;

/// Drive two identical machines through the same script — one sampling through
/// the memo, one forcing a recompute every time — and assert they never
/// disagree. `setup` runs once on each; `at` is called before sample `i`.
fn compare<S, A>(samples: u64, setup: S, at: A)
where
    S: Fn(&mut Machine),
    A: Fn(&mut Machine, u64),
{
    let mut memo = Machine::new();
    let mut refm = Machine::new();
    setup(&mut memo);
    setup(&mut refm);
    let mut changes = 0;
    let mut prev = None;
    for i in 0..samples {
        at(&mut memo, i);
        at(&mut refm, i);
        memo.tick(NS_PER_INSN * SAMPLE_INSNS);
        refm.tick(NS_PER_INSN * SAMPLE_INSNS);
        let a = memo.irq_pending();
        refm.irq_invalidate(); // defeat the memo: recompute from device state
        let b = refm.irq_pending();
        assert_eq!(a, b, "memoized irq_pending diverged at sample {i}: {a:#x} vs {b:#x}");
        if prev != Some(a) {
            changes += 1;
            prev = Some(a);
        }
    }
    // A test in which the aggregate never moves would pass trivially.
    assert!(changes >= 2, "script never changed irq_pending — not discriminating");
}

/// TICKTIMER's millisecond alarm fires purely from the passage of time, so it
/// is the memo's deadline arithmetic (`TickTimer::irq_change_dt`) under test:
/// too generous a deadline and the alarm is reported late.
#[test]
fn ticktimer_alarm_not_missed() {
    compare(
        20_000, // 12.8 ms of virtual time, well past the 5 ms alarm
        |m| {
            m.write32_phys(TICKTIMER_BASE + 0x10, 5); // MSLEEP_TARGET0 = 5 ms
            m.write32_phys(TICKTIMER_BASE + 0x1c, 1); // EV_ENABLE
        },
        |_, _| {},
    );
}

/// The alarm re-arms while the deadline is in flight: the driver acknowledges
/// EV_PENDING and pushes the target out, which has to reset the memo.
#[test]
fn ticktimer_alarm_rearmed_mid_flight() {
    compare(
        20_000,
        |m| {
            m.write32_phys(TICKTIMER_BASE + 0x10, 2); // 2 ms
            m.write32_phys(TICKTIMER_BASE + 0x1c, 1);
        },
        |m, i| {
            // every ~3.2 ms: ack the alarm and move the target 2 ms further out
            if i != 0 && i % 5_000 == 0 {
                let t = m.read32_phys(TICKTIMER_BASE + 0x08); // TIME0 (ms)
                m.write32_phys(TICKTIMER_BASE + 0x10, t + 2);
                m.write32_phys(TICKTIMER_BASE + 0x18, 1); // EV_PENDING write-1-clear
            }
        },
    );
}

/// TIMER0 is the other time-driven interrupt source, on a different clock
/// (fclk, 0.7 counts/ns) with its own sub-count accumulator.
#[test]
fn timer0_countdown_not_missed() {
    compare(
        20_000,
        |m| {
            m.write32_phys(TIMER0_BASE + 0x00, 700_000); // LOAD = 1 ms of fclk
            m.write32_phys(TIMER0_BASE + 0x04, 700_000); // RELOAD
            m.write32_phys(TIMER0_BASE + 0x0c, 1); // UPDATE_VALUE: value = load
            m.write32_phys(TIMER0_BASE + 0x1c, 1); // EV_ENABLE
            m.write32_phys(TIMER0_BASE + 0x08, 1); // EN
        },
        |m, i| {
            if i != 0 && i % 4_000 == 0 {
                m.write32_phys(TIMER0_BASE + 0x18, 1); // ack, so it can fire again
                m.write32_phys(TIMER0_BASE + 0x0c, 1);
            }
        },
    );
}

/// The wake-on-keypress path. A button press reaches into the DKPC model from
/// the host side, around the bus, so nothing invalidates the memo on its own —
/// this is precisely the case a stale aggregate turns into a badge that never
/// wakes up. Removing the `irq_invalidate` in `emu_set_button` (mirrored here)
/// makes this test fail.
#[test]
fn keypress_wakes_through_memo() {
    let mut m = Machine::new();
    m.write32_phys(IRQARRAY2 + 0x14, 1 << 14); // driver enables the DKPC line

    // Let the memo settle into its "nothing can change" state, exactly as the
    // run loop does while the guest is idle.
    for _ in 0..1000 {
        m.tick(NS_PER_INSN * SAMPLE_INSNS);
        assert_eq!(m.irq_pending() & (1 << 2), 0, "no interrupt expected yet");
    }

    // ... and now press Center, the way `emu_set_button` does.
    m.settle();
    m.soc.dkpc.key_event(6, true, 1);
    m.irq_invalidate();

    m.tick(NS_PER_INSN * SAMPLE_INSNS);
    let pend = m.irq_pending();
    assert_ne!(pend & (1 << 2), 0, "keypress must be visible on the next sample, got {pend:#x}");
    assert_eq!(m.read32_phys(DKPC_BASE + 0x20) & 0xffff, 0x16, "Center press event");
}

/// A device write can *clear* an interrupt as well as raise one; a memo that
/// only refreshed on the raising edge would keep reporting a dead interrupt.
#[test]
fn ev_pending_clear_visible_through_memo() {
    let mut m = Machine::new();
    m.write32_phys(IRQARRAY2 + 0x14, 1 << 14);
    m.write32_phys(IRQARRAY2 + 0x00, 1 << 14); // EV_SOFT: raise it
    for _ in 0..100 {
        m.tick(NS_PER_INSN * SAMPLE_INSNS);
        assert_ne!(m.irq_pending() & (1 << 2), 0);
    }
    m.write32_phys(IRQARRAY2 + 0x10, 1 << 14); // EV_PENDING write-1-clear
    for _ in 0..100 {
        m.tick(NS_PER_INSN * SAMPLE_INSNS);
        assert_eq!(m.irq_pending() & (1 << 2), 0, "cleared interrupt must stay cleared");
    }
}

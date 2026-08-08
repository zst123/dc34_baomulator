fn main() {
    let e = baomulator::emu_new();
    baomulator::emu_set_button(e, 5, true);
    baomulator::emu_run(e, 1000, 10);
    let sr1 = baomulator::emu_dbg_read32(e, 0x4006_4014);
    let fifo = baomulator::emu_dbg_read32(e, 0x4006_4020);
    let base2 = 0xe001_0000u32;
    let pend = baomulator::emu_dbg_read32(e, base2 + 0x10);
    let irq = baomulator::emu_dbg_irq_pending(e);
    println!("sr1={sr1:#x} fifo={fifo:#x} irq2_pend={pend:#x} cpu_irq={irq:#x}");
}

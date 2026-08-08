//! Smoke-test emu_set_pin/emu_get_pin: VBUS = IOX port A bit 4 reads high at
//! reset (pull-up); driving it low must show through GPIOIN while the firmware
//! has not enabled that pin's output driver.
fn main() {
    let e = baomulator::emu_new();
    let before = baomulator::emu_get_pin(e, 0, 4);
    baomulator::emu_set_pin(e, 0, 4, false);
    let after = baomulator::emu_get_pin(e, 0, 4);
    baomulator::emu_set_pin(e, 0, 4, true);
    let restored = baomulator::emu_get_pin(e, 0, 4);
    println!("VBUS PA4: reset={before} driven_low={after} restored={restored}");
    println!("out-of-range port 9 -> {}", baomulator::emu_get_pin(e, 9, 0));
    assert!(before, "PA4 should read high at reset (pull-up)");
    assert!(!after, "PA4 should read low once driven low");
    assert!(restored, "PA4 should read high again");
    println!("PASS");
}

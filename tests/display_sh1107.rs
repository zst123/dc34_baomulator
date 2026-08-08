//! SH1107 model KAT: replays the exact byte stream that
//! `bao1x-hal::sh1107::Oled128x128` puts on SPIM2 and checks the resulting
//! panel image, the command decode, and the power/reset behaviour.
//!
//! Ground truth for the geometry: both the loader
//! (`loader/src/platform/bao1x/bao1x.rs`) and bao-video draw through the same
//! `Oled128x128::init()` + `FrameBuffer::draw()`, and the framebuffer they
//! hand it is plain row-major (`bitnum = x + y * 128`, see
//! `Oled128x128::put_pixel`). So a shape drawn at framebuffer (x, y) must
//! appear on the panel at (x, y) — that is what `logo_orientation_kat`
//! pins down.

use baomulator::bus::devices::sh1107::{Sh1107, HEIGHT, WIDTH};
use baomulator::bus::soc::IOX_BASE;
use baomulator::bus::Machine;

/// IOX GPIOOUT latch for port C (0x130 + 4 * port).
const GPIOOUT_PC: u32 = IOX_BASE + 0x130 + 4 * 2;
const PC_CD: u32 = 1 << 2; // OLED command/data
const PC_POWER: u32 = 1 << 4; // OLED panel rail (setup_oled_power_pin, PC4)
/// Peripheral reset on this badge is **PA6, active HIGH**: dc34 builds with
/// `oem-baosec-lite`, and bao1x-hal/board/baosec.rs gates the pin on it —
/// `#[cfg(not(oem-baosec-lite))]` = PC6/assert-Low, `#[cfg(oem-baosec-lite)]`
/// = PA6/assert-High. PC6 is NOT the reset here; it is `SAO_GPIO[1]`, an input
/// sampled by dc34-vault's `read_badgetype_pins()`.
const GPIOOUT_PA: u32 = IOX_BASE + 0x130;
const PA_RESET: u32 = 1 << 6;

/// Framebuffer words, exactly as `Oled128x128::buffer` is laid out.
type Fb = [u32; WIDTH * HEIGHT / 32];

fn put_pixel(fb: &mut Fb, x: usize, y: usize, on: bool) {
    let bitnum = x + y * WIDTH;
    if on {
        fb[bitnum / 32] |= 1 << (bitnum % 32);
    } else {
        fb[bitnum / 32] &= !(1 << (bitnum % 32));
    }
}

/// `Oled128x128::send_command`: C/D low for the whole command.
fn send_command(d: &mut Sh1107, bytes: &[u8]) {
    d.set_cd(false);
    for &b in bytes {
        d.xfer(b);
    }
}

/// `Oled128x128::init()`, byte for byte (see `Command::encode`).
fn init(d: &mut Sh1107) {
    send_command(d, &[0xae]); // DisplayOnOff(Off)
    send_command(d, &[0xad, 0x80]); // SetDCDCSettings(0)
    send_command(d, &[0xdc, 0x00]); // SetStartLine(0)
    send_command(d, &[0xd3, 0x00]); // SetDisplayOffset(0)
    send_command(d, &[0x81, 0x3f]); // SetContrastControl(0x3f)
    send_command(d, &[0x21]); // SetAddressMode(Column)
    send_command(d, &[0xa0]); // SetSegmentReMap(false)
    send_command(d, &[0xc8]); // SetCOMScanDirection(Inverted)
    send_command(d, &[0xa8, 0x7f]); // SetMultiplexRatio(128)
    send_command(d, &[0xd5, 0x60]); // SetClkDividerOscFrequency{1, 5}
    send_command(d, &[0xd9, 0x22]); // SetChargePeriods{Some(2), 2}
    send_command(d, &[0xdb, 0x35]); // SetVCOMHDeselectLevel(0x35)
    send_command(d, &[0xb0]); // SetPageAddress(0)
    send_command(d, &[0xa4]); // ForceEntireDisplay(false)
    send_command(d, &[0xa7]); // SetDisplayMode(WhiteOnBlack)
}

/// `<Oled128x128 as FrameBuffer>::draw()`: 128 chunks of 16 bytes, each
/// preceded by SetPageAddress(0) + SetColumnAddress(chunk).
fn draw(d: &mut Sh1107, fb: &Fb) {
    let bytes: Vec<u8> = fb.iter().flat_map(|w| w.to_le_bytes()).collect();
    const CHUNK: usize = 16;
    for chunk in 0..bytes.len() / CHUNK {
        send_command(d, &[0xb0]); // SetPageAddress(0)
        let a = chunk as u8;
        send_command(d, &[a & 0x0f, 0x10 | ((a & 0x70) >> 4)]); // SetColumnAddress
        d.set_cd(true);
        for &b in &bytes[chunk * CHUNK..(chunk + 1) * CHUNK] {
            d.xfer(b);
        }
    }
}

fn display_on(d: &mut Sh1107) {
    send_command(d, &[0xaf]);
}

fn lit(d: &Sh1107, x: usize, y: usize) -> bool {
    d.fb[(y * WIDTH + x) * 4] != 0
}

/// The init sequence must leave the controller in the state the driver asked
/// for, and — critically — the argument bytes of two-byte commands must NOT
/// be decoded as opcodes. `DC 00` and `D3 00` both carry a 0x00 argument,
/// which is a real "set column address low nibble" opcode.
#[test]
fn init_sequence_decode() {
    let mut d = Sh1107::new();
    // poison the column address so a stray 0x00 opcode would be visible
    send_command(&mut d, &[0x0b, 0x15]); // column = 0x5b
    assert_eq!(d.col, 0x5b);
    init(&mut d);
    assert_eq!(d.col, 0x5b, "SetStartLine/SetDisplayOffset arguments were decoded as opcodes");
    assert_eq!(d.start_line, 0);
    assert_eq!(d.display_offset, 0);
    assert_eq!(d.contrast, 0x3f);
    assert_eq!(d.mux_ratio, 128);
    assert_eq!(d.dcdc, 0x80);
    assert_eq!(d.clk_div, 0x60);
    assert_eq!(d.charge_periods, 0x22);
    assert_eq!(d.vcomh, 0x35);
    assert!(d.col_mode, "SetAddressMode(Column) = 0x21");
    assert!(!d.seg_remap, "SetSegmentReMap(false) = 0xA0");
    assert!(d.com_remap, "SetCOMScanDirection(Inverted) = 0xC8");
    assert!(!d.force_entire, "ForceEntireDisplay(false) = 0xA4");
    assert!(d.inverse, "SetDisplayMode(WhiteOnBlack) = 0xA7");
    assert!(!d.on, "display is still off until the trailing 0xAF");
    assert_eq!(d.page, 0);

    // a non-zero argument must land in the right register and still not
    // disturb the column address
    send_command(&mut d, &[0xdc, 0x0c]);
    assert_eq!(d.start_line, 0x0c);
    assert_eq!(d.col, 0x5b);
}

/// A cleared buffer is all-ones, and 0xA7 (reverse video) makes a 1-bit dark:
/// `init()` therefore ends on a legitimately BLACK screen. This is the state
/// the badge sits in whenever no UI has painted, and it must not be mistaken
/// for a broken pipeline.
#[test]
fn cleared_buffer_is_a_black_screen() {
    let mut d = Sh1107::new();
    init(&mut d);
    let fb: Fb = [0xffff_ffff; WIDTH * HEIGHT / 32];
    draw(&mut d, &fb);
    display_on(&mut d);
    assert!(d.gddram.iter().all(|&b| b == 0xff), "GDDRAM should be fully written");
    assert_eq!(d.lit_pixels(), 0, "all-ones buffer under 0xA7 is a black screen");

    // and the complement lights the whole panel
    let fb: Fb = [0; WIDTH * HEIGHT / 32];
    draw(&mut d, &fb);
    assert_eq!(d.lit_pixels(), (WIDTH * HEIGHT) as u32);
}

/// Orientation KAT. Draws an asymmetric glyph (an "F", which has no
/// rotational or mirror symmetry) into the driver's framebuffer, replays the
/// real `draw()` byte stream, and requires the panel to show it in exactly
/// the same place and orientation.
///
/// This is the check that caught the model rendering the boot logo rotated
/// 90°: the driver maps framebuffer x to the SH1107 COM axis and framebuffer
/// y to the SEG axis, so a naive "column = x, page = y/8" render transposes
/// the picture.
#[test]
fn logo_orientation_kat() {
    // 1 = dark under reverse video, so start all-dark and clear bits to light
    // pixels up — exactly what the driver's Mono::White does.
    let mut fb: Fb = [0xffff_ffff; WIDTH * HEIGHT / 32];
    // "F": vertical stem at x=40, y=10..40; top bar y=10, x=40..60;
    // middle bar y=22, x=40..52. Placed off both diagonals so that a
    // transposed or mirrored render lands entirely outside the glyph.
    for y in 10..40 {
        put_pixel(&mut fb, 40, y, false);
    }
    for x in 40..60 {
        put_pixel(&mut fb, x, 10, false);
    }
    for x in 40..52 {
        put_pixel(&mut fb, x, 22, false);
    }

    let mut d = Sh1107::new();
    init(&mut d);
    draw(&mut d, &fb);
    display_on(&mut d);

    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let bitnum = x + y * WIDTH;
            let expect = fb[bitnum / 32] & (1 << (bitnum % 32)) == 0;
            assert_eq!(lit(&d, x, y), expect, "pixel ({x},{y}) mismatched");
        }
    }
    // spot-check the asymmetry explicitly so a transposing or mirroring
    // regression can't pass by accident
    assert!(lit(&d, 59, 10), "top bar should extend to x=59");
    assert!(!lit(&d, 10, 59), "(10,59) is the transpose of the top bar's end");
    assert!(lit(&d, 40, 39), "stem should extend to y=39");
    assert!(!lit(&d, 39, 40), "(39,40) is the transpose of the stem's end");
    assert!(!lit(&d, 40, HEIGHT - 1 - 10), "vertical mirror of the top-left corner");
    assert!(!lit(&d, WIDTH - 1 - 40, 10), "horizontal mirror of the top-left corner");
}

/// Segment remap (0xA1) mirrors horizontally on the panel's SEG axis, which
/// the badge geometry maps to screen Y. Normal COM scan (0xC0) mirrors the
/// other way. Neither is used by the bao1x driver, but a wrong sign here
/// would silently flip a future UI.
#[test]
fn remap_commands_mirror_the_expected_axes() {
    let mut fb: Fb = [0xffff_ffff; WIDTH * HEIGHT / 32];
    put_pixel(&mut fb, 3, 5, false); // one lit pixel near a corner

    let mut d = Sh1107::new();
    init(&mut d);
    draw(&mut d, &fb);
    display_on(&mut d);
    assert!(lit(&d, 3, 5));

    // 0xA1: SEG axis reversed -> screen Y mirrored
    send_command(&mut d, &[0xa1]);
    assert!(lit(&d, 3, HEIGHT - 1 - 5), "segment remap should mirror screen Y");
    assert!(!lit(&d, 3, 5));
    send_command(&mut d, &[0xa0]);
    assert!(lit(&d, 3, 5));

    // 0xC0: COM scan back to normal -> screen X mirrored
    send_command(&mut d, &[0xc0]);
    assert!(lit(&d, WIDTH - 1 - 3, 5), "COM scan direction should mirror screen X");
    send_command(&mut d, &[0xc8]);
    assert!(lit(&d, 3, 5));

    // 0xA5 lights every pixel regardless of GDDRAM; 0xA4 restores
    send_command(&mut d, &[0xa5]);
    assert_eq!(d.lit_pixels(), (WIDTH * HEIGHT) as u32);
    send_command(&mut d, &[0xa4]);
    assert_eq!(d.lit_pixels(), 1);

    // 0xAE blanks the panel without touching GDDRAM
    send_command(&mut d, &[0xae]);
    assert_eq!(d.lit_pixels(), 0);
    send_command(&mut d, &[0xaf]);
    assert_eq!(d.lit_pixels(), 1);
}

/// Page addressing mode (0x20) advances the column, not the page. The bao1x
/// driver uses column mode, but 0x20 is the controller's power-on default.
#[test]
fn page_addressing_mode_advances_columns() {
    let mut d = Sh1107::new();
    send_command(&mut d, &[0x20, 0xb3, 0x04, 0x10]); // page mode, page 3, col 4
    d.set_cd(true);
    for b in [0x11u8, 0x22, 0x33] {
        d.xfer(b);
    }
    assert_eq!(d.gddram[3 * WIDTH + 4], 0x11);
    assert_eq!(d.gddram[3 * WIDTH + 5], 0x22);
    assert_eq!(d.gddram[3 * WIDTH + 6], 0x33);
    assert_eq!(d.page, 3, "page must not advance in page addressing mode");
    assert_eq!(d.col, 7);
}

/// `Oled128x128::powerdown()` cuts the panel rail (IOX PC4) and asserts the
/// peripheral reset (PC6). bao-video does this on GfxOpcode::PowerDown — the
/// one display path the loader's boot logo never exercises.
#[test]
fn powerdown_blanks_and_reset_restores_defaults() {
    let mut d = Sh1107::new();
    init(&mut d);
    let fb: Fb = [0; WIDTH * HEIGHT / 32];
    draw(&mut d, &fb);
    display_on(&mut d);
    assert_eq!(d.lit_pixels(), (WIDTH * HEIGHT) as u32);

    d.set_power(false);
    assert_eq!(d.lit_pixels(), 0, "an unpowered panel is black");
    let before = d.xfer_count;
    d.set_cd(true);
    d.xfer(0xaa);
    assert_eq!(d.xfer_count, before + 1, "the byte is still logged");
    assert!(d.gddram.iter().all(|&b| b == 0), "an unpowered panel ignores the bus");

    // reset returns the controller to its power-on defaults
    d.set_power(true);
    d.set_reset(true);
    d.set_reset(false);
    assert!(!d.on);
    assert!(!d.inverse, "POR display mode is 0xA6 (normal)");
    assert!(!d.col_mode, "POR addressing mode is 0x20 (page)");
    assert!(!d.com_remap);
    assert_eq!(d.contrast, 0x80, "POR contrast");
    assert_eq!(d.mux_ratio, 128);
    assert_eq!(d.lit_pixels(), 0);

    // and a fresh init/draw brings the picture back
    init(&mut d);
    draw(&mut d, &fb);
    display_on(&mut d);
    assert_eq!(d.lit_pixels(), (WIDTH * HEIGHT) as u32);
}

/// The IOX → SH1107 wiring in `Soc::sync()`: PC2 = C/D, PC4 = panel power,
/// PC6 = peripheral reset (active low). `Oled128x128::powerdown()` clears
/// PC4/PC6/PC2 in one read-modify-write sequence; `powerup()` restores them.
///
/// Port C bits 4 and 6 come up high because boot1 (not emulated) leaves them
/// driven — the loader only configures the pin direction, never GPIOOUT.
#[test]
fn iox_port_c_drives_power_and_reset() {
    let mut m = Machine::new();
    m.tick(1_000);
    assert!(m.soc.oled.powered, "panel rail should start powered (boot1 legacy)");
    assert!(!m.soc.oled.in_reset, "peripheral reset should start de-asserted");

    // C/D follows PC2
    m.write32_phys(GPIOOUT_PC, PC_POWER | PC_CD);
    m.write32_phys(IOX_BASE + 0x148 + 4 * 2, PC_CD); // OE for PC2
    m.tick(1_000);
    assert!(m.soc.oled.cd, "PC2 high = data");
    m.write32_phys(GPIOOUT_PC, PC_POWER);
    m.tick(1_000);
    assert!(!m.soc.oled.cd, "PC2 low = command");

    // powerdown(): assert_periph_reset(true) drives PA6 HIGH, rail (PC4) off
    m.write32_phys(GPIOOUT_PA, PA_RESET);
    m.write32_phys(GPIOOUT_PC, 0);
    m.tick(1_000);
    assert!(!m.soc.oled.powered);
    assert!(m.soc.oled.in_reset);
    assert_eq!(m.soc.oled.lit_pixels(), 0);

    // powerup(): rail on, then assert_periph_reset(false) drives PA6 LOW
    m.write32_phys(GPIOOUT_PC, PC_POWER);
    m.write32_phys(GPIOOUT_PA, 0);
    m.tick(1_000);
    assert!(m.soc.oled.powered);
    assert!(!m.soc.oled.in_reset);
    assert!(!m.soc.oled.on, "reset left the controller with the display off");

    // PC6 must NOT touch the panel: it is SAO_GPIO[1], a badge-type input.
    // Driving it (either way) has to leave the display fully alive.
    m.write32_phys(GPIOOUT_PC, PC_POWER | (1 << 6));
    m.tick(1_000);
    assert!(m.soc.oled.powered && !m.soc.oled.in_reset, "PC6 high must not reset the panel");
    m.write32_phys(GPIOOUT_PC, PC_POWER);
    m.tick(1_000);
    assert!(m.soc.oled.powered && !m.soc.oled.in_reset, "PC6 low must not reset the panel");
}

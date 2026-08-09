//! UDMA camera port (0x5010_f000) — register decode, frame DMA, completion
//! IRQ and frame pacing.
//!
//! The transactions replayed here are exactly what `Gc2145::init()`,
//! `set_slicing()` and `capture_async()` emit (bao1x-hal gc2145/gc2145.rs), so
//! a regression in the register layout shows up as a failure here rather than
//! as a silent "Retrying camera start-up sequence" 4e9 instructions into a
//! boot.
//!
//! Each test is written so that removing the thing it guards makes it fail:
//! `discriminates_*` at the bottom re-run the same setup with one guard
//! disabled and assert the *opposite* outcome.

use baomulator::bus::Machine;
use baomulator::bus::devices::udma_cam::{
    CAM_IRQ_ARRAY, CAM_RX_IRQ_LINE, CFG_CLEAR, CFG_EN, FRAME_INTERVAL_NS, GLOB_EN,
    GLOB_FRAMESLICE_EN, GLOB_SOF_SYNC, REG_CAM_CFG_GLOB, REG_CAM_CFG_LL, REG_CAM_CFG_SIZE,
    REG_CAM_CFG_UR, REG_CAM_VSYNC_POLARITY, REG_RX_CFG, REG_RX_SADDR, REG_RX_SIZE,
};

const CAM: u32 = 0x5010_f000;
/// `board::CAM_IFRAM_ADDR` — IFRAM1 top minus 30 pages.
const FB: u32 = 0x5002_2000;
/// bao-video's IMAGE_WIDTH / IMAGE_HEIGHT after 320x240 -> 256x240 slicing.
const W: u32 = 256;
const H: u32 = 240;
const CFG_SIZE_16: u32 = 0b10;

/// IRQARRAY8 @ 0xe001_6000; EV_PENDING at +0x10, EV_ENABLE at +0x14.
const IRQ8: u32 = 0xe001_6000;

/// Everything `Gc2145::init(Res320x240)` + `set_slicing((32,0),(288,240))`
/// writes to the capture port.
fn configure(m: &mut Machine) {
    m.write32_phys(CAM + REG_CAM_VSYNC_POLARITY, 0);
    m.write32_phys(CAM + 0x30, 0x01_01_01); // CFG_FILTER: multiply by 1
    m.write32_phys(CAM + REG_CAM_CFG_SIZE, (320 - 1) << 16);
    // FRAMEDROP off, FORMAT = BypassLe (0), FRAMESLICE off yet, SOF_SYNC on
    m.write32_phys(CAM + REG_CAM_CFG_GLOB, GLOB_SOF_SYNC);
    // set_slicing((border, 0), (cols - border, IMAGE_HEIGHT)) with border = 32
    m.write32_phys(CAM + REG_CAM_CFG_LL, 32);
    m.write32_phys(CAM + REG_CAM_CFG_UR, (288 - 1) | ((240 - 1) << 16));
    let glob = m.read32_phys(CAM + REG_CAM_CFG_GLOB);
    m.write32_phys(CAM + REG_CAM_CFG_GLOB, glob | GLOB_FRAMESLICE_EN);
}

/// `capture_async()`: set CFG_GLOB_EN, then arm RX with rows*cols u16s.
fn capture_async(m: &mut Machine) {
    let glob = m.read32_phys(CAM + REG_CAM_CFG_GLOB);
    m.write32_phys(CAM + REG_CAM_CFG_GLOB, glob | GLOB_EN);
    m.write32_phys(CAM + REG_RX_SADDR, FB);
    m.write32_phys(CAM + REG_RX_SIZE, W * H * 2);
    m.write32_phys(CAM + REG_RX_CFG, CFG_EN | CFG_SIZE_16);
}

/// Advance the virtual clock without running any instructions, polling the
/// camera on the same cadence the run loop does.
fn advance(m: &mut Machine, ns: u64) {
    let step = 100_000;
    let mut left = ns;
    while left > 0 {
        let d = step.min(left);
        m.tick(d);
        m.irq_pending();
        left -= d;
    }
}

/// `udma_busy(Rx)` is `SADDR != 0` (bao1x-hal udma/mod.rs).
fn busy(m: &mut Machine) -> bool {
    m.read32_phys(CAM + REG_RX_SADDR) != 0
}

#[test]
fn registers_decode_and_read_back() {
    let mut m = Machine::new();
    // Before any of this the aperture was not in the map at all: every read
    // returned 0 and every write vanished.
    configure(&mut m);
    assert_eq!(m.read32_phys(CAM + REG_CAM_CFG_SIZE), (320 - 1) << 16, "CFG_SIZE");
    assert_eq!(m.read32_phys(CAM + REG_CAM_CFG_LL), 32, "CFG_LL");
    assert_eq!(m.read32_phys(CAM + REG_CAM_CFG_UR), 287 | (239 << 16), "CFG_UR");
    assert_eq!(m.read32_phys(CAM + 0x30), 0x01_01_01, "CFG_FILTER");
    let glob = m.read32_phys(CAM + REG_CAM_CFG_GLOB);
    assert_eq!(glob & GLOB_SOF_SYNC, GLOB_SOF_SYNC, "SOF_SYNC survives the slicing rmw");
    assert_eq!(glob & GLOB_FRAMESLICE_EN, GLOB_FRAMESLICE_EN, "FRAMESLICE_EN");
    // the geometry the port derives from those registers is the sliced window
    assert_eq!(m.soc.cam.geometry(), (0, 0), "no armed transfer yet");
    capture_async(&mut m);
    assert_eq!(m.soc.cam.geometry(), (W, H), "256x240 from CFG_LL/CFG_UR + RX_SIZE");
}

#[test]
fn capture_completes_by_clearing_saddr() {
    let mut m = Machine::new();
    configure(&mut m);
    capture_async(&mut m);
    assert!(busy(&mut m), "armed capture must read back as busy");
    advance(&mut m, FRAME_INTERVAL_NS + 1_000_000);
    assert!(!busy(&mut m), "completion must zero RX_SADDR — that is udma_busy()");
    assert_eq!(m.read32_phys(CAM + REG_RX_SIZE), 0, "RX_SIZE cleared too");
    assert_eq!(m.read32_phys(CAM + REG_RX_CFG) & CFG_EN, 0, "RX_CFG EN cleared");
    assert_eq!(m.soc.cam.frames, 1);
}

#[test]
fn frame_lands_at_cam_ifram_addr_as_uyvy() {
    let mut m = Machine::new();
    configure(&mut m);
    capture_async(&mut m);
    advance(&mut m, FRAME_INTERVAL_NS + 1_000_000);

    // bao-video reads the buffer as &[u32] and pulls luma out of bits 8..16
    // and 24..32 of each word, i.e. the ODD byte offsets. The even ones are
    // chroma and must be neutral grey, not luma.
    let mut dark = 0;
    let mut light = 0;
    for y in 0..H {
        for x in 0..W {
            let off = (y * W + x) * 2;
            let chroma = m.read8_phys(FB + off);
            let luma = m.read8_phys(FB + off + 1);
            assert_eq!(chroma, 0x80, "chroma at ({x},{y}) must be neutral");
            match luma {
                0x00 => dark += 1,
                0xff => light += 1,
                v => panic!("built-in pattern is bilevel, got {v:#x} at ({x},{y})"),
            }
        }
    }
    // A real QR: a substantial dark fraction, but nothing like half the frame
    // (the symbol only covers the centre square plus its quiet zone).
    assert!(dark > 5_000, "too few dark pixels ({dark}) — is the pattern blank?");
    assert!(dark < light / 2, "too many dark pixels ({dark} vs {light})");

    // one byte past the end of the transfer must be untouched
    assert_eq!(m.read8_phys(FB + W * H * 2), 0, "DMA overran RX_SIZE");
}

#[test]
fn completion_raises_irqarray8_cam_rx() {
    let mut m = Machine::new();
    // bao-video clears then enables EV_ENABLE_CAM_RX (line 8) before capturing
    m.write32_phys(IRQ8 + 0x10, 0xffff);
    m.write32_phys(IRQ8 + 0x14, 1 << CAM_RX_IRQ_LINE);
    configure(&mut m);
    capture_async(&mut m);
    assert_eq!(m.irq_pending() & (1 << 8), 0, "no IRQ before the frame time");

    advance(&mut m, FRAME_INTERVAL_NS + 1_000_000);
    assert_eq!(
        m.read32_phys(IRQ8 + 0x10) & (1 << CAM_RX_IRQ_LINE),
        1 << CAM_RX_IRQ_LINE,
        "EV_PENDING CAM_RX must latch on frame completion"
    );
    // IRQARRAY8 is soc.irqarray[18] and maps to IRQ 8 in the 0xDC0 aggregate
    assert_eq!(m.irq_pending() & (1 << 8), 1 << 8, "aggregate pending bit 8");
    assert_eq!(CAM_IRQ_ARRAY, 18);

    // the handler's write-1-clear must actually clear it: the line is pulsed,
    // not held, so a held-high line storming the handler would show up here
    m.write32_phys(IRQ8 + 0x10, 0xffff);
    assert_eq!(m.irq_pending() & (1 << 8), 0, "pending must stay clear after w1c");
}

#[test]
fn pacing_is_tick_driven_not_instant() {
    let mut m = Machine::new();
    configure(&mut m);
    capture_async(&mut m);
    // Poll hard without letting the clock move: an "instant" frame would turn
    // bao-video's QR search into an unbounded spin.
    for _ in 0..10_000 {
        m.irq_pending();
    }
    assert!(busy(&mut m), "frame delivered with no virtual time elapsed");
    assert_eq!(m.soc.cam.frames, 0);

    advance(&mut m, FRAME_INTERVAL_NS - 1_000_000);
    assert!(busy(&mut m), "frame delivered early");

    advance(&mut m, 2_000_000);
    assert!(!busy(&mut m), "frame never arrived");

    // ...and the next capture is paced from its own arm time, not backdated
    capture_async(&mut m);
    advance(&mut m, FRAME_INTERVAL_NS - 1_000_000);
    assert!(busy(&mut m), "second frame delivered early");
    advance(&mut m, 2_000_000);
    assert_eq!(m.soc.cam.frames, 2);
}

#[test]
fn cfg_clear_aborts_an_armed_capture() {
    let mut m = Machine::new();
    configure(&mut m);
    capture_async(&mut m);
    m.write32_phys(CAM + REG_RX_CFG, CFG_CLEAR); // udma_reset(Bank::Rx)
    assert!(!busy(&mut m), "CFG_CLEAR must drop SADDR");
    advance(&mut m, 10 * FRAME_INTERVAL_NS);
    assert_eq!(m.soc.cam.frames, 0, "a cleared capture must not complete later");
}

#[test]
fn no_capture_means_no_activity_at_all() {
    // The golden boot never presses Center, so the camera must be inert: no
    // frames, no interrupts, no DMA, whatever the clock does.
    let mut m = Machine::new();
    m.write32_phys(IRQ8 + 0x14, 1 << CAM_RX_IRQ_LINE);
    advance(&mut m, 5_000_000_000);
    assert_eq!(m.soc.cam.frames, 0);
    assert_eq!(m.irq_pending() & (1 << 8), 0);
    assert!(!baomulator::bus::devices::udma_cam::UdmaCam::new().active(0));
}

#[test]
fn host_frames_override_the_builtin_and_rescale() {
    let mut m = Machine::new();
    configure(&mut m);
    // a 4x3 UYVY frame: luma = a horizontal ramp, chroma = a fixed marker
    let (hw, hh) = (4u32, 3u32);
    let mut buf = vec![0u8; (hw * hh * 2) as usize];
    for y in 0..hh {
        for x in 0..hw {
            let i = ((y * hw + x) * 2) as usize;
            buf[i] = 0x40 + y as u8; // chroma
            buf[i + 1] = (x * 60) as u8; // luma
        }
    }
    assert!(m.soc.cam.push_host_frame(&buf, hw, hh));
    assert!(!m.soc.cam.push_host_frame(&buf, hw, hh + 1), "short buffer must be rejected");
    assert!(!m.soc.cam.push_host_frame(&buf, 0, hh), "zero width must be rejected");

    capture_async(&mut m);
    advance(&mut m, FRAME_INTERVAL_NS + 1_000_000);

    // nearest-neighbour: output column x samples host column x * hw / W
    for &(x, y) in &[(0u32, 0u32), (W - 1, 0), (0, H - 1), (W / 2, H / 2)] {
        let off = (y * W + x) * 2;
        let sx = x * hw / W;
        let sy = y * hh / H;
        assert_eq!(m.read8_phys(FB + off + 1), (sx * 60) as u8, "luma at ({x},{y})");
        assert_eq!(m.read8_phys(FB + off), 0x40 + sy as u8, "chroma at ({x},{y})");
    }

    // clearing hands the built-in pattern back
    m.soc.cam.clear_host_frame();
    assert!(!m.soc.cam.has_host_frame());
}

#[test]
fn active_tracks_the_guest_not_the_host() {
    let mut m = Machine::new();
    assert!(!m.soc.cam.active(m.time_ns()), "inert at reset");
    configure(&mut m);
    assert!(!m.soc.cam.active(m.time_ns()), "configured but not enabled");
    capture_async(&mut m);
    assert!(m.soc.cam.active(m.time_ns()), "armed capture is active");
    advance(&mut m, FRAME_INTERVAL_NS + 1_000_000);
    // between frames the guest has nothing armed, but it is about to re-arm
    assert!(m.soc.cam.active(m.time_ns()), "must not flap between frames");
    advance(&mut m, 1_000_000_000);
    assert!(!m.soc.cam.active(m.time_ns()), "goes idle once frames stop");
}

// ---- discrimination checks: each guard above must be load-bearing ----

#[test]
fn discriminates_missing_aperture() {
    // The failure mode this whole device exists to fix: an unmapped aperture
    // reads back 0, so `udma_busy()` is false immediately and no frame ever
    // lands. Prove the assertions above would catch that by aiming the same
    // sequence at a neighbouring unmapped page.
    let mut m = Machine::new();
    let dead = 0x5010_e000;
    m.write32_phys(dead + REG_CAM_CFG_SIZE, (320 - 1) << 16);
    assert_eq!(m.read32_phys(dead + REG_CAM_CFG_SIZE), 0, "unmapped page must read 0");
    m.write32_phys(dead + REG_RX_SADDR, FB);
    assert_eq!(m.read32_phys(dead + REG_RX_SADDR), 0);
}

#[test]
fn discriminates_glob_en_gate() {
    // Arming RX without CFG_GLOB_EN must not produce a frame: it is what
    // distinguishes "the driver configured the port" from "the driver started
    // a capture", and the golden boot depends on the difference.
    let mut m = Machine::new();
    configure(&mut m);
    m.write32_phys(CAM + REG_RX_SADDR, FB);
    m.write32_phys(CAM + REG_RX_SIZE, W * H * 2);
    m.write32_phys(CAM + REG_RX_CFG, CFG_EN | CFG_SIZE_16);
    advance(&mut m, 10 * FRAME_INTERVAL_NS);
    assert_eq!(m.soc.cam.frames, 0, "GLOB_EN gate is not enforced");
}

#[test]
fn discriminates_slicing_geometry() {
    // With FRAMESLICE_EN off the width comes from CFG_SIZE (320), so the same
    // 256x240 transfer would be laid out 320 wide — the image bao-video builds
    // would be sheared. Check the two really do differ.
    let mut m = Machine::new();
    configure(&mut m);
    capture_async(&mut m);
    assert_eq!(m.soc.cam.geometry(), (W, H));
    let glob = m.read32_phys(CAM + REG_CAM_CFG_GLOB);
    m.write32_phys(CAM + REG_CAM_CFG_GLOB, glob & !GLOB_FRAMESLICE_EN);
    assert_eq!(m.soc.cam.geometry(), (320, 192), "unsliced width comes from CFG_SIZE");
}

#[test]
fn builtin_pattern_is_a_wellformed_qr_symbol() {
    use baomulator::bus::devices::cam_pattern::Pattern;
    let p = Pattern::new();
    let n = Pattern::size();
    assert_eq!(n, 21, "version 1");
    // three finder patterns: dark 7x7 ring with a 3x3 dark core
    for &(r0, c0) in &[(0usize, 0usize), (0, n - 7), (n - 7, 0)] {
        for i in 0..7 {
            assert!(p.module(r0, c0 + i), "finder top row");
            assert!(p.module(r0 + 6, c0 + i), "finder bottom row");
            assert!(p.module(r0 + i, c0), "finder left col");
            assert!(p.module(r0 + i, c0 + 6), "finder right col");
        }
        assert!(!p.module(r0 + 1, c0 + 1), "finder inner ring is light");
        assert!(p.module(r0 + 3, c0 + 3), "finder core is dark");
    }
    // timing patterns alternate, starting dark
    for i in 8..n - 8 {
        assert_eq!(p.module(6, i), i % 2 == 0, "horizontal timing at {i}");
        assert_eq!(p.module(i, 6), i % 2 == 0, "vertical timing at {i}");
    }
    // the always-dark module
    assert!(p.module(n - 8, 8), "dark module");
    // and the symbol is not degenerate: a mix of both colours in the data area
    let dark = (0..n * n).filter(|i| p.module(i / n, i % n)).count();
    assert!(dark > n * n / 5 && dark < n * n * 4 / 5, "implausible dark count {dark}");
}

// ---- the firmware's own finder search, as an oracle ----
//
// bao-video only calls `rqrr::detect_grids` when its own `qr::find_finders`
// returns exactly three candidates, and everything it does in between is
// drawn on the OLED rather than logged — so a frame that is "a QR code" by
// eye but not by `find_finders` fails completely silently, 4e9 instructions
// into a boot. This is a faithful port of `services/bao-video/src/qr.rs`
// (SeqBuffer::search + find_finders) run against the built-in pattern, so
// that failure mode is caught here in milliseconds instead.

const SEQ_LEN: usize = 5;
const FP: usize = 4;
const LOWER_1: usize = (1 << FP) / 2;
const UPPER_1: usize = 2 << FP;
const LOWER_3: usize = 2 << FP;
const UPPER_3: usize = 4 << FP;

#[derive(Copy, Clone, Default)]
struct Seq {
    run: usize,
    pos: usize,
    black: bool,
}

/// Circular buffer of the last five runs; `search` reports the centre of the
/// middle run when the last five are a 1:1:3:1:1 black-white-black-white-black
/// sequence.
struct SeqBuf {
    buf: [Seq; SEQ_LEN],
    start: usize,
    end: usize,
    count: usize,
}

impl SeqBuf {
    fn new() -> SeqBuf {
        SeqBuf { buf: [Seq::default(); SEQ_LEN], start: 0, end: 0, count: 0 }
    }
    fn clear(&mut self) {
        *self = SeqBuf::new();
    }
    fn push(&mut self, s: Seq) {
        self.buf[self.end] = s;
        self.end = (self.end + 1) % SEQ_LEN;
        if self.count < SEQ_LEN {
            self.count += 1;
        } else {
            self.start = (self.start + 1) % SEQ_LEN;
        }
    }
    fn search(&self) -> Option<(usize, usize)> {
        if self.count != SEQ_LEN {
            return None;
        }
        let mut seq = [Seq::default(); SEQ_LEN];
        for i in 0..SEQ_LEN {
            seq[i] = self.buf[(self.start + i) % SEQ_LEN];
        }
        if !seq[0].black {
            return None;
        }
        let denom = seq[0].run;
        let mut r = [0usize; SEQ_LEN];
        for i in 1..SEQ_LEN {
            r[i] = (seq[i].run << FP) / denom;
        }
        let ok = r[1] >= LOWER_1
            && r[1] <= UPPER_1
            && r[2] >= LOWER_3
            && r[2] <= UPPER_3
            && r[3] >= LOWER_1
            && r[3] <= UPPER_1
            && r[4] >= LOWER_1
            && r[4] <= UPPER_1;
        if ok {
            Some((seq[2].pos - seq[2].run / 2 - 1, seq.iter().map(|s| s.run).sum()))
        } else {
            None
        }
    }
}

fn find_finders(image: &[u8], thresh: u8, stride: usize) -> Vec<(usize, usize)> {
    let black = |p: u8| p <= thresh;
    let mut rows: Vec<(usize, usize)> = Vec::new();
    let mut sb = SeqBuf::new();
    for (y, line) in image.chunks(stride).enumerate() {
        sb.clear();
        let mut last = black(line[0]);
        let mut run = 1usize;
        for (xm1, &p) in line[1..].iter().enumerate() {
            let c = black(p);
            if c == last {
                run += 1;
            } else {
                sb.push(Seq { run, pos: xm1 + 1, black: last });
                last = c;
                run = 1;
                if let Some((pos, _)) = sb.search() {
                    rows.push((pos, y));
                }
            }
        }
    }
    let mut out = Vec::new();
    for x in 0..stride {
        sb.clear();
        let mut last = black(image[x]);
        let mut run = 1usize;
        for (ym1, row) in image[x + stride..].chunks(stride).enumerate() {
            let c = black(row[0]);
            if c == last {
                run += 1;
            } else {
                sb.push(Seq { run, pos: ym1 + 1, black: last });
                last = c;
                run = 1;
                if let Some((pos, _)) = sb.search() {
                    for &rc in rows.iter().filter(|&&p| p == (x, pos)) {
                        out.push(rc);
                    }
                }
            }
        }
    }
    out
}

/// The luma plane exactly as bao-video reconstructs it from IFRAM.
fn captured_luma(m: &mut Machine) -> Vec<u8> {
    let mut luma = vec![0u8; (W * H) as usize];
    for p in 0..(W * H) as usize {
        luma[p] = m.read8_phys(FB + (p as u32) * 2 + 1);
    }
    luma
}

#[test]
fn builtin_pattern_yields_exactly_three_finders() {
    let mut m = Machine::new();
    configure(&mut m);
    capture_async(&mut m);
    advance(&mut m, FRAME_INTERVAL_NS + 1_000_000);
    let luma = captured_luma(&mut m);
    // bw_thresh starts at 128 in bao-video and only moves after the first blit
    let c = find_finders(&luma, 128, W as usize);
    assert_eq!(c.len(), 3, "find_finders must see exactly 3 finders, got {c:?}");
    // the three centres must form a right isosceles corner set: two pairs at
    // the same x / same y, i.e. the top-left, top-right and bottom-left of the
    // symbol. Anything else and rqrr will not resolve the grid.
    let mut xs: Vec<usize> = c.iter().map(|p| p.0).collect();
    let mut ys: Vec<usize> = c.iter().map(|p| p.1).collect();
    xs.sort();
    ys.sort();
    assert_eq!(xs[0], xs[1], "two finders must share an x");
    assert_eq!(ys[0], ys[1], "two finders must share a y");
}

#[test]
fn discriminates_a_frame_with_no_qr() {
    // Same oracle, on the flat grey frame the port would produce if the
    // built-in pattern were dropped: it must find nothing, which is what makes
    // the test above meaningful.
    let flat = vec![0x80u8; (W * H) as usize];
    assert_eq!(find_finders(&flat, 128, W as usize).len(), 0);
    // and on the pattern with its finders painted out
    let mut m = Machine::new();
    configure(&mut m);
    capture_async(&mut m);
    advance(&mut m, FRAME_INTERVAL_NS + 1_000_000);
    let mut luma = captured_luma(&mut m);
    for y in 0..(H as usize) {
        for x in 0..(W as usize) {
            if x < 120 || y < 120 {
                luma[y * W as usize + x] = 0xff;
            }
        }
    }
    assert!(find_finders(&luma, 128, W as usize).len() < 3, "erased finders still found");
}

/// Render a pattern straight to a `W x H` luma plane, bypassing the device.
fn render(p: &baomulator::bus::devices::cam_pattern::Pattern) -> Vec<u8> {
    let mut v = vec![0u8; (W * H) as usize];
    for y in 0..H {
        for x in 0..W {
            v[(y * W + x) as usize] = p.luma(x, y, W, H);
        }
    }
    v
}

#[test]
fn every_mask_yields_exactly_three_finders() {
    // Stronger than checking the pinned mask alone: a symbol whose data region
    // grows a fourth 1:1:3:1:1 crossing is undecodable to bao-video, and which
    // masks do that depends on the payload *and* on every earlier encoding
    // step. While the format bits were being written transposed, mask 0 scored
    // 4 here — so this is exactly the check that caught it.
    use baomulator::bus::devices::cam_pattern::{DEFAULT_MASK, DEFAULT_PAYLOAD, Pattern};
    let mut counts = [0usize; 8];
    for m in 0..8u32 {
        let p = Pattern::with_payload(DEFAULT_PAYLOAD, m);
        counts[m as usize] = find_finders(&render(&p), 128, W as usize).len();
    }
    assert_eq!(counts, [3; 8], "finder counts per mask");
    assert_eq!(counts[DEFAULT_MASK as usize], 3);
}

/// Odd host-frame geometries must not panic. The rescale in `sample` had
/// `if w == host_w { x } else { ... }.min(host_w - 1)`, where `.min` binds to
/// the else arm ONLY — so the clamp was skipped exactly when the host frame and
/// the guest geometry agreed on a dimension, and the indexing stayed in bounds
/// only by coincidence. These are shapes a real host actually pushes: a 260x239
/// PNG, a 1x1 probe, a phone camera, plus the equal-dimension case that used to
/// bypass the clamp entirely.
#[test]
fn host_frames_of_any_geometry_are_safe() {
    for &(w, h) in &[
        (260u32, 239u32), // a user-supplied QR: neither dimension matches
        (320, 240),       // both match the sensor — the clamp-bypass case
        (320, 100),       // width matches, height does not
        (100, 240),       // height matches, width does not
        (1, 1),           // degenerate
        (2, 3),           // smaller than the frame on both axes
        (1280, 720),      // larger than the frame on both axes
    ] {
        let mut m = Machine::new();
        configure(&mut m);
        let frame = vec![0x80u8; (w as usize) * (h as usize) * 2];
        assert!(m.soc.cam.push_host_frame(&frame, w, h), "push {w}x{h}");
        capture_async(&mut m);
        // Any out-of-range sample would panic here rather than return.
        advance(&mut m, FRAME_INTERVAL_NS * 2);
        assert!(!busy(&mut m), "capture should complete for host {w}x{h}");
    }
}

/// A geometry whose byte count overflows u32 must be refused, not wrapped.
/// `len = w * h * 2` used to wrap, sizing the destination slice from the
/// wrapped value while the fill loops wrote the true pixel count.
#[test]
fn absurd_geometry_is_refused_not_wrapped() {
    let mut m = Machine::new();
    configure(&mut m);
    // Slice window of 0xffff x 0xffff: 0xffff * 0xffff * 2 overflows u32.
    m.write32_phys(CAM + REG_CAM_CFG_LL, 0);
    m.write32_phys(CAM + REG_CAM_CFG_UR, 0xfffe | (0xfffe << 16));
    capture_async(&mut m);
    advance(&mut m, FRAME_INTERVAL_NS * 2);
    // The point is that it did not panic; the capture is disarmed either way.
    assert!(!busy(&mut m), "absurd geometry must not wedge the port");
}

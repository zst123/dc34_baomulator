//! UDMA camera port @ 0x5010_f000 (`udma_camera` in research/bao1x-utra.rs).
//!
//! This is the CSI-ish parallel capture front end the GC2145 feeds. The
//! register file is tiny; the interesting part is the *frame path*:
//!
//! 1. `Gc2145::init()` programs CFG_SIZE / CFG_FILTER / VSYNC_POLARITY and
//!    CFG_GLOB (SOF_SYNC on, FORMAT = BypassLe), then `set_slicing()` writes
//!    CFG_LL / CFG_UR and sets FRAMESLICE_EN. On the badge that is a 320x240
//!    sensor frame sliced to the 256x240 window bao-video actually wants.
//! 2. `capture_async()` sets CFG_GLOB_EN and arms the RX bank with
//!    `rx_buf_phys::<u16>()[..rows*cols]`, i.e. SADDR = CAM_IFRAM_ADDR
//!    (0x5002_2000), SIZE = rows*cols*2 bytes, CFG = EN | SIZE_16.
//! 3. One frame time later the port has DMA'd a full frame into IFRAM and
//!    raises IRQARRAY8 line 8 (`EV_STATUS_CAM_RX`). The driver's completion
//!    test is `udma_busy()` == `SADDR != 0`, so completion must zero SADDR.
//!
//! The **byte order in IFRAM is UYVY**: bao-video reads the buffer as `&[u32]`
//! and takes `(w >> 8) & 0xff` / `(w >> 24) & 0xff` as its two luma samples, so
//! luma lives in the odd byte offsets and chroma in the even ones.
//!
//! Frame pacing is driven off the virtual clock (`FRAME_INTERVAL_NS`), never
//! off an instruction count: an "instant" frame turns bao-video's QR search
//! into an unbounded spin. `Soc`/`Machine` poll `due()` on the same cadence
//! they sample interrupt lines.

use super::super::MemRegion;

// Register offsets. utralib gives these as word indices, so offset = idx * 4.
pub const REG_RX_SADDR: u32 = 0x00; // idx 0
pub const REG_RX_SIZE: u32 = 0x04; // idx 1
pub const REG_RX_CFG: u32 = 0x08; // idx 2
pub const REG_CAM_CFG_GLOB: u32 = 0x20; // idx 8
pub const REG_CAM_CFG_LL: u32 = 0x24; // idx 9
pub const REG_CAM_CFG_UR: u32 = 0x28; // idx 10
pub const REG_CAM_CFG_SIZE: u32 = 0x2c; // idx 11
pub const REG_CAM_CFG_FILTER: u32 = 0x30; // idx 12
pub const REG_CAM_VSYNC_POLARITY: u32 = 0x34; // idx 13

// RX_CFG bits (bao1x-hal udma/mod.rs; note CFG_CLEAR is bit 6 in the RTL, not
// bit 5 as the docs claim).
pub const CFG_CONTINUOUS: u32 = 1 << 0;
pub const CFG_EN: u32 = 1 << 4;
pub const CFG_PENDING: u32 = 1 << 5;
pub const CFG_CLEAR: u32 = 1 << 6;

// CAM_CFG_GLOB fields (bao1x-hal gc2145.rs).
pub const GLOB_FRAMEDROP_EN: u32 = 1 << 0;
pub const GLOB_FRAMESLICE_EN: u32 = 1 << 7;
pub const GLOB_FORMAT_SHIFT: u32 = 8;
pub const GLOB_SOF_SYNC: u32 = 1 << 30;
pub const GLOB_EN: u32 = 1 << 31;

/// IRQARRAY8 line for `EV_STATUS_CAM_RX`.
pub const CAM_RX_IRQ_LINE: u8 = 8;
/// `soc.irqarray` index of IRQARRAY8 (0xe001_6000; address order != IRQ order).
pub const CAM_IRQ_ARRAY: usize = 18;

/// Emulated sensor cadence: ~30 fps. The GC2145 at 320x240 runs a bit faster
/// than this, but bao-video does a full QR grid search per frame, so a slower
/// cadence is both closer to what the badge feels like and much cheaper.
pub const FRAME_INTERVAL_NS: u64 = 33_000_000;

/// How long after the last completed frame the port still counts as "capturing"
/// for `emu_camera_active`. The guest re-arms from its CamIrq handler, so there
/// is always a short gap where nothing is armed; without this the host would
/// see the webcam flapping on and off at 30 Hz.
const ACTIVE_GRACE_NS: u64 = 500_000_000;

/// Neutral chroma for synthesized frames (U = V = 0x80 is grey).
const CHROMA_NEUTRAL: u8 = 0x80;

pub struct UdmaCam {
    pub rx_saddr: u32,
    pub rx_size: u32,
    pub rx_cfg: u32,
    pub cfg_glob: u32,
    pub cfg_ll: u32,
    pub cfg_ur: u32,
    pub cfg_size: u32,
    pub cfg_filter: u32,
    pub vsync_polarity: u32,
    /// Absolute virtual ns at which the armed frame lands; `u64::MAX` = idle.
    due_ns: u64,
    /// Virtual ns at which the last frame completed (for `active`).
    last_frame_ns: u64,
    /// Most recent host-pushed frame, UYVY, `host_w * host_h * 2` bytes.
    /// Empty until `emu_camera_frame` supplies one; the built-in pattern is
    /// used in the meantime so the native harnesses and KATs need no webcam.
    host: Vec<u8>,
    host_w: u32,
    host_h: u32,
    /// Instrumentation: frames DMA'd since reset, and host frames accepted.
    pub frames: u64,
    pub host_frames: u64,
    /// Built-in test image, used whenever no host frame has been pushed.
    pub pattern: super::cam_pattern::Pattern,
}

impl UdmaCam {
    pub fn new() -> UdmaCam {
        UdmaCam {
            rx_saddr: 0,
            rx_size: 0,
            rx_cfg: 0,
            cfg_glob: 0,
            cfg_ll: 0,
            cfg_ur: 0,
            cfg_size: 0,
            cfg_filter: 0,
            vsync_polarity: 0,
            due_ns: u64::MAX,
            last_frame_ns: 0,
            host: Vec::new(),
            host_w: 0,
            host_h: 0,
            frames: 0,
            host_frames: 0,
            pattern: super::cam_pattern::Pattern::new(),
        }
    }

    pub fn read(&mut self, off: u32) -> u32 {
        match off {
            REG_RX_SADDR => self.rx_saddr,
            REG_RX_SIZE => self.rx_size,
            REG_RX_CFG => self.rx_cfg,
            REG_CAM_CFG_GLOB => self.cfg_glob,
            REG_CAM_CFG_LL => self.cfg_ll,
            REG_CAM_CFG_UR => self.cfg_ur,
            REG_CAM_CFG_SIZE => self.cfg_size,
            REG_CAM_CFG_FILTER => self.cfg_filter,
            REG_CAM_VSYNC_POLARITY => self.vsync_polarity,
            _ => 0,
        }
    }

    /// `now` is the virtual clock in ns; arming latches the frame deadline off
    /// it. Writes that do not arm never touch the clock.
    pub fn write(&mut self, off: u32, val: u32, now: u64) {
        match off {
            REG_RX_SADDR => self.rx_saddr = val,
            REG_RX_SIZE => self.rx_size = val,
            REG_RX_CFG => {
                if val & CFG_CLEAR != 0 {
                    // stop and drop everything pending
                    self.rx_cfg = 0;
                    self.rx_saddr = 0;
                    self.rx_size = 0;
                    self.due_ns = u64::MAX;
                    return;
                }
                self.rx_cfg = val;
                if val & CFG_EN != 0 && self.cfg_glob & GLOB_EN != 0 && self.rx_size != 0 {
                    self.due_ns = now.saturating_add(FRAME_INTERVAL_NS);
                } else {
                    self.due_ns = u64::MAX;
                }
            }
            REG_CAM_CFG_GLOB => {
                self.cfg_glob = val;
                // GLOB_EN dropping mid-capture aborts it (the driver does this
                // via `disable_slicing`-style rmw only, but be faithful).
                if val & GLOB_EN == 0 {
                    self.due_ns = u64::MAX;
                }
            }
            REG_CAM_CFG_LL => self.cfg_ll = val,
            REG_CAM_CFG_UR => self.cfg_ur = val,
            REG_CAM_CFG_SIZE => self.cfg_size = val,
            REG_CAM_CFG_FILTER => self.cfg_filter = val,
            REG_CAM_VSYNC_POLARITY => self.vsync_polarity = val,
            _ => {}
        }
    }

    /// A capture is armed and its frame time has arrived.
    #[inline]
    pub fn due(&self, now: u64) -> bool {
        now >= self.due_ns
    }

    /// The guest has the port enabled and is taking frames.
    pub fn active(&self, now: u64) -> bool {
        if self.cfg_glob & GLOB_EN == 0 {
            return false;
        }
        self.due_ns != u64::MAX || now.saturating_sub(self.last_frame_ns) < ACTIVE_GRACE_NS
    }

    /// Configured capture geometry: the slicing window when FRAMESLICE_EN is
    /// set, otherwise the full sensor line length from CFG_SIZE. Height always
    /// comes from the armed transfer length, which is what the driver sizes
    /// from `resolution()`.
    pub fn geometry(&self) -> (u32, u32) {
        let pixels = self.rx_size / 2;
        let w = if self.cfg_glob & GLOB_FRAMESLICE_EN != 0 {
            let llx = self.cfg_ll & 0xffff;
            let urx = self.cfg_ur & 0xffff;
            urx.wrapping_add(1).wrapping_sub(llx)
        } else {
            (self.cfg_size >> 16) + 1
        };
        if w == 0 || w > pixels {
            return (0, 0);
        }
        (w, pixels / w)
    }

    /// Replace the latched host frame. `data` is UYVY, `w * h * 2` bytes.
    /// Returns false if the geometry is unusable or the slice is short.
    pub fn push_host_frame(&mut self, data: &[u8], w: u32, h: u32) -> bool {
        if w == 0 || h == 0 {
            return false;
        }
        let need = (w as usize).saturating_mul(h as usize).saturating_mul(2);
        if need == 0 || data.len() < need {
            return false;
        }
        self.host.clear();
        self.host.extend_from_slice(&data[..need]);
        self.host_w = w;
        self.host_h = h;
        self.host_frames += 1;
        true
    }

    /// Drop the latched host frame; the built-in pattern takes over again.
    pub fn clear_host_frame(&mut self) {
        self.host.clear();
        self.host_w = 0;
        self.host_h = 0;
    }

    pub fn has_host_frame(&self) -> bool {
        !self.host.is_empty()
    }

    /// Deliver the armed frame: DMA it into `mem`, disarm, and report the
    /// inclusive physical byte range written (for code-cache invalidation).
    /// `None` means nothing was written.
    pub fn deliver(&mut self, mem: &mut [MemRegion], now: u64) -> Option<(u32, u32)> {
        let base = self.rx_saddr;
        let (w, h) = self.geometry();
        // Completion is observable through SADDR == 0 whether or not the
        // geometry made sense, so always disarm.
        self.rx_saddr = 0;
        self.rx_size = 0;
        self.rx_cfg &= !CFG_EN;
        self.due_ns = u64::MAX;
        self.last_frame_ns = now;
        self.frames += 1;
        if w == 0 || h == 0 || base == 0 {
            return None;
        }
        // Checked: `w`/`h` come from guest-programmed registers, so a nonsense
        // geometry must not wrap. Wrapping would size `out` from the wrapped
        // value while the loops below write `w * h` pixels, running off the end
        // of the region.
        let len = match w.checked_mul(h).and_then(|p| p.checked_mul(2)) {
            Some(v) => v,
            None => return None,
        };
        // A frame is 122,880 bytes; resolving the destination region once and
        // filling a contiguous slice avoids ~123k linear region scans per
        // frame, 30 times a second, in a wasm build.
        let dst = mem.iter_mut().find(|r| {
            r.writable
                && base >= r.base
                && (base - r.base).saturating_add(len) <= r.data.len() as u32
        })?;
        let off = (base - dst.base) as usize;
        let out = &mut dst.data[off..off + len as usize];
        for y in 0..h {
            let row = (y * w * 2) as usize;
            for x in 0..w {
                let (c, l) = sample(&self.host, self.host_w, self.host_h, &self.pattern, x, y, w, h);
                let i = row + (x * 2) as usize;
                out[i] = c;
                out[i + 1] = l;
            }
        }
        Some((base, base.wrapping_add(len - 1)))
    }

    pub fn tick(&mut self, _ns: u64) {}
}

/// (chroma, luma) for output pixel (x, y) of a `w * h` frame: the latched host
/// frame rescaled nearest-neighbour, or the built-in pattern over neutral
/// chroma. A free function rather than a method so `deliver` can hold a mutable
/// borrow of the destination region while reading the source.
#[inline]
fn sample(
    host: &[u8],
    host_w: u32,
    host_h: u32,
    pattern: &super::cam_pattern::Pattern,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
) -> (u8, u8) {
    if host.is_empty() {
        return (CHROMA_NEUTRAL, pattern.luma(x, y, w, h));
    }
    // `if a { b } else { c }.min(k)` binds `.min` to the ELSE ARM ONLY — this
    // was written as one expression and silently skipped the clamp whenever
    // `w == host_w`, which is the ordinary case (the browser pushes 320x240 and
    // the guest configures 320 wide). It only stayed in bounds because `x < w`
    // happened to equal `x < host_w`. Parenthesised, and clamped on every path.
    let sx = (if w == host_w { x } else { x * host_w / w }).min(host_w - 1);
    let sy = (if h == host_h { y } else { y * host_h / h }).min(host_h - 1);
    let i = ((sy * host_w + sx) * 2) as usize;
    // Belt and braces: the clamps above bound `i` to `host.len() - 2` for any
    // well-formed latch, but `host_w`/`host_h` come from the host over the ABI
    // and a mismatch must not be a panic in a browser tab.
    match (host.get(i), host.get(i + 1)) {
        (Some(&c), Some(&l)) => (c, l),
        _ => (CHROMA_NEUTRAL, pattern.luma(x, y, w, h)),
    }
}

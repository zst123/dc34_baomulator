//! SH1107 128×128 1bpp monochrome OLED (EastRising ER-OLED1.12-1W on the DC34
//! badge), driven over 4-wire SPI by UDMA SPIM2 with a GPIO C/D pin.
//! Receives the exact command/data byte stream the firmware sends and renders
//! into an RGBA8888 framebuffer for the web canvas.
//!
//! Command coverage is audited against the real driver
//! (`bao1x-hal/src/sh1107.rs`, `enum Command` + `Command::encode`), which is
//! the ONLY producer of SH1107 traffic on this badge: both the loader
//! (`loader/src/platform/bao1x/bao1x.rs`) and bao-video instantiate
//! `Oled128x128` and go through `init()` / `draw()` / `send_command()`.
//! bao-video never emits raw opcodes of its own.
//!
//! Driver init sequence, exactly as it appears on the wire (C/D low):
//!   AE | AD 80 | DC 00 | D3 00 | 81 3F | 21 | A0 | C8 | A8 7F |
//!   D5 60 | D9 22 | DB 35 | B0 | A4 | A7   ... then draw() ... then AF
//! `draw()` emits, per 16-byte chunk n (n = 0..127):
//!   B0 (page 0) | (n&0xF) (1 | ((n&0x70)>>4)) | 16 data bytes
//! In column/vertical addressing mode (0x21) those 16 bytes fill pages 0..15
//! of column n, i.e. one full 128px-tall stripe.
//!
//! NOTE the two-byte commands: their ARGUMENT bytes must not be decoded as
//! opcodes. `DC 00` and `D3 00` in particular would otherwise be read as
//! "set column address low nibble = 0" (0x00..=0x0F is a real opcode range).

pub const WIDTH: usize = 128;
pub const HEIGHT: usize = 128;

/// Pending second byte of a two-byte command.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Arg {
    None,
    Contrast,     // 0x81
    MultiplexRatio, // 0xA8
    DcDc,         // 0xAD
    DisplayOffset, // 0xD3
    ClkDiv,       // 0xD5
    ChargePeriods, // 0xD9
    VcomhDeselect, // 0xDB
    StartLine,    // 0xDC
}

/// GDDRAM: SH1107 has 16 pages × 128 columns (a page is 8 COM lines); a data
/// byte is 8 vertically-stacked pixels, LSB = topmost.
pub struct Sh1107 {
    pub cd: bool,      // GPIO C/D pin: false=command, true=data
    pub page: u8,      // current page address (set via 0xB0|n)
    pub col: u8,       // current column address (low/high nibble cmds)
    /// segment current / brightness, 0x81 nn (POR 0x80). dc34-console runs a
    /// brightness-fade thread that drips SetContrastControl(0x3f) at bao_video.
    /// Tracked but deliberately NOT applied to rendered pixel intensity: lit
    /// pixels always render 0xff so lit-pixel counts stay comparable across
    /// the whole project's regression numbers.
    pub contrast: u8,
    pub on: bool,
    /// memory addressing mode: false = page mode (0x20), true = column mode
    /// (0x21). The bao1x driver uses column mode: each data byte fills a
    /// 1x8 stripe at (col, page*8), then the page pointer advances, wrapping
    /// to the next column.
    pub col_mode: bool,
    /// 0xA6 normal / 0xA7 reverse. The driver's "WhiteOnBlack" is 0xA7, so a
    /// GDDRAM 1-bit renders DARK and an all-0xff (cleared) buffer is a black
    /// screen. That is correct, not a bug.
    pub inverse: bool,
    /// 0xC0 normal / 0xC8 reversed COM scan direction (driver uses 0xC8).
    pub com_remap: bool,
    /// 0xA0 normal / 0xA1 reversed segment (column) mapping (driver uses 0xA0).
    pub seg_remap: bool,
    /// 0xA4 normal / 0xA5 force entire display ON (ignores GDDRAM).
    pub force_entire: bool,
    /// 0xDC nn — display start line (RAM row shown at the first COM line).
    pub start_line: u8,
    /// 0xD3 nn — display offset (COM shift).
    pub display_offset: u8,
    /// 0xA8 nn — multiplex ratio, stored as the true count (nn + 1).
    pub mux_ratio: u16,
    /// 0xAD 8n — DC-DC / charge-pump setting.
    pub dcdc: u8,
    /// 0xD5 nn — clock divider / osc frequency ratio.
    pub clk_div: u8,
    /// 0xD9 nn — pre-charge / discharge periods.
    pub charge_periods: u8,
    /// 0xDB nn — VCOMH deselect level.
    pub vcomh: u8,
    /// 0xE0/0xEE read-modify-write bracket: the column address is restored to
    /// its 0xE0 value on 0xEE. Unused by the bao1x driver; modelled for
    /// completeness.
    pub rmw: bool,
    rmw_col: u8,
    /// OLED panel power rail (IOX PC4). `Oled128x128::powerdown()` cuts it;
    /// an unpowered panel is black regardless of GDDRAM.
    pub powered: bool,
    /// Peripheral reset line (IOX PC6), asserted low by `powerdown()`.
    pub in_reset: bool,
    /// pending argument byte of a two-byte command
    arg: Arg,
    /// pixel memory: page-major, byte = 8 vertical pixels, LSB = top
    pub gddram: [u8; WIDTH * HEIGHT / 8],
    /// RGBA8888 render of the panel
    pub fb: Vec<u8>,
    pub dirty: bool,
    /// debug: total bytes received over SPI
    pub xfer_count: u64,
    /// debug: count of bytes that arrived with C/D low (commands)
    pub cmd_count: u64,
    /// debug: ring of the last 64 (cd, byte) transfers
    pub log: Vec<(bool, u8)>,
}

impl Sh1107 {
    pub fn new() -> Sh1107 {
        let mut s = Sh1107 {
            cd: false,
            page: 0,
            col: 0,
            contrast: 0x80,
            on: false,
            inverse: false,
            com_remap: false,
            seg_remap: false,
            force_entire: false,
            col_mode: false,
            start_line: 0,
            display_offset: 0,
            mux_ratio: 128,
            dcdc: 0,
            clk_div: 0x50,
            charge_periods: 0x22,
            vcomh: 0x35,
            rmw: false,
            rmw_col: 0,
            powered: true,
            in_reset: false,
            arg: Arg::None,
            gddram: [0; WIDTH * HEIGHT / 8],
            fb: vec![0; WIDTH * HEIGHT * 4],
            dirty: true,
            xfer_count: 0,
            cmd_count: 0,
            log: Vec::new(),
        };
        s.render_all();
        s
    }

    /// Power-on reset state (SH1107 datasheet defaults). GDDRAM contents are
    /// undefined after reset; we zero them, which with the POR normal-display
    /// mode (0xA6) is a blank (dark) panel.
    pub fn reset(&mut self) {
        let powered = self.powered;
        let in_reset = self.in_reset;
        let xfer_count = self.xfer_count;
        let cmd_count = self.cmd_count;
        let log = core::mem::take(&mut self.log);
        let cd = self.cd;
        *self = Sh1107::new();
        self.powered = powered;
        self.in_reset = in_reset;
        self.xfer_count = xfer_count;
        self.cmd_count = cmd_count;
        self.log = log;
        self.cd = cd;
        self.render_all();
    }

    pub fn set_cd(&mut self, high: bool) {
        self.cd = high;
    }

    /// OLED power rail (IOX PC4). Losing power blanks the panel and clears
    /// GDDRAM; `Oled128x128::powerup()` + `init()` repaints from scratch.
    pub fn set_power(&mut self, on: bool) {
        if self.powered == on {
            return;
        }
        self.powered = on;
        if !on {
            self.gddram.fill(0);
            self.on = false;
        }
        self.render_all();
    }

    /// Peripheral reset line (IOX PC6, active low). Asserting it returns the
    /// controller to its power-on defaults.
    pub fn set_reset(&mut self, asserted: bool) {
        if self.in_reset == asserted {
            return;
        }
        self.in_reset = asserted;
        if asserted {
            self.reset();
        }
        self.render_all();
    }

    pub fn tick(&mut self, _ns: u64) {}

    /// One byte from the SPI bus while CS is low.
    pub fn xfer(&mut self, byte: u8) {
        self.xfer_count += 1;
        if self.log.len() >= 64 {
            self.log.remove(0);
        }
        self.log.push((self.cd, byte));
        // A panel held in reset (or unpowered) ignores the bus.
        if self.in_reset || !self.powered {
            return;
        }
        if !self.cd {
            self.cmd_count += 1;
            self.command(byte);
        } else {
            self.data(byte);
        }
    }

    fn command(&mut self, cmd: u8) {
        // Second byte of a two-byte command: consume it as data, never as an
        // opcode (0xDC 0x00 / 0xD3 0x00 would otherwise alias to the
        // "column address low nibble" opcode range).
        match core::mem::replace(&mut self.arg, Arg::None) {
            Arg::None => {}
            Arg::Contrast => {
                self.contrast = cmd;
                return;
            }
            Arg::MultiplexRatio => {
                self.mux_ratio = cmd as u16 + 1;
                self.render_all();
                return;
            }
            Arg::DcDc => {
                self.dcdc = cmd;
                return;
            }
            Arg::DisplayOffset => {
                self.display_offset = cmd & 0x7f;
                self.render_all();
                return;
            }
            Arg::ClkDiv => {
                self.clk_div = cmd;
                return;
            }
            Arg::ChargePeriods => {
                self.charge_periods = cmd;
                return;
            }
            Arg::VcomhDeselect => {
                self.vcomh = cmd;
                return;
            }
            Arg::StartLine => {
                self.start_line = cmd & 0x7f;
                self.render_all();
                return;
            }
        }
        match cmd {
            0x00..=0x0f => self.col = (self.col & 0xf0) | (cmd & 0x0f), // col low nibble
            0x10..=0x1f => self.col = (cmd & 0x0f) << 4 | (self.col & 0x0f), // col high nibble
            0x20 => self.col_mode = false, // page addressing mode
            0x21 => self.col_mode = true,  // column (vertical) addressing mode
            0x81 => self.arg = Arg::Contrast,
            0xa0 => {
                self.seg_remap = false;
                self.render_all();
            }
            0xa1 => {
                self.seg_remap = true;
                self.render_all();
            }
            0xa4 => {
                self.force_entire = false;
                self.render_all();
            }
            0xa5 => {
                self.force_entire = true;
                self.render_all();
            }
            0xa6 => {
                self.inverse = false; // normal
                self.render_all();
            }
            0xa7 => {
                self.inverse = true; // reverse video
                self.render_all();
            }
            0xa8 => self.arg = Arg::MultiplexRatio,
            0xad => self.arg = Arg::DcDc,
            0xae => {
                self.on = false; // display off
                self.render_all();
            }
            0xaf => {
                self.on = true; // display on: panel shows gddram as-is
                self.render_all();
            }
            0xb0..=0xbf => self.page = cmd & 0x0f, // set page address
            0xc0..=0xc7 => {
                self.com_remap = false; // COM scan normal
                self.render_all();
            }
            0xc8..=0xcf => {
                self.com_remap = true; // COM scan reversed
                self.render_all();
            }
            0xd3 => self.arg = Arg::DisplayOffset,
            0xd5 => self.arg = Arg::ClkDiv,
            0xd9 => self.arg = Arg::ChargePeriods,
            0xdb => self.arg = Arg::VcomhDeselect,
            0xdc => self.arg = Arg::StartLine,
            0xe0 => {
                self.rmw = true;
                self.rmw_col = self.col;
            }
            0xe3 => {} // NOP
            0xee => {
                if self.rmw {
                    self.rmw = false;
                    self.col = self.rmw_col;
                }
            }
            _ => {} // reserved / unimplemented opcodes
        }
    }

    fn data(&mut self, byte: u8) {
        if (self.page as usize) < HEIGHT / 8 && (self.col as usize) < WIDTH {
            let idx = self.page as usize * WIDTH + self.col as usize;
            if self.gddram[idx] != byte {
                self.gddram[idx] = byte;
                self.render_page_col(self.page as usize, self.col as usize);
                self.dirty = true;
            }
        }
        if self.col_mode {
            // column mode: page pointer advances per byte, wraps to next column
            self.page = self.page.wrapping_add(1);
            if self.page as usize >= HEIGHT / 8 {
                self.page = 0;
                self.col = self.col.wrapping_add(1);
                if self.col as usize >= WIDTH {
                    self.col = 0;
                }
            }
        } else {
            // page mode: column pointer advances (wraps at the panel edge)
            self.col = self.col.wrapping_add(1);
            if self.col as usize >= WIDTH {
                self.col = 0;
            }
        }
    }

    /// Map a GDDRAM row (page*8 + bit, 0..127) to a controller COM output
    /// number, honouring display start line, COM scan direction, multiplex
    /// ratio and display offset. Returns None if the row falls outside the
    /// active multiplex window.
    ///
    /// The bao1x driver uses start_line = 0, offset = 0, mux = 128,
    /// com_remap = true (0xC8), so this reduces to `127 - ram_row`.
    fn map_com(&self, ram_row: usize) -> Option<usize> {
        let mux = self.mux_ratio.clamp(1, HEIGHT as u16) as usize;
        let line = (ram_row + HEIGHT - self.start_line as usize) % HEIGHT;
        if line >= mux {
            return None;
        }
        let line = if self.com_remap { mux - 1 - line } else { line };
        Some((line + self.display_offset as usize) % HEIGHT)
    }

    /// Column address → SEG output number (0xA1 mirrors, 0xA0 is direct).
    fn map_seg(&self, col: usize) -> usize {
        if self.seg_remap { WIDTH - 1 - col } else { col }
    }

    /// Controller (SEG, COM) output pair → physical screen pixel.
    ///
    /// PANEL GEOMETRY (this is a property of the glass, not of the SH1107):
    /// the ER-OLED1.12-1W module on the DC34 badge is mounted with its SEG
    /// axis running vertically and its COM axis running horizontally, and the
    /// COM wiring is reversed relative to the controller's numbering — which
    /// is exactly why the driver issues SetCOMScanDirection(Inverted) (0xC8)
    /// and SetSegmentReMap(false) (0xA0) to get an upright picture.
    ///
    /// Derivation of the required mapping (bao1x-hal sh1107.rs):
    ///   `draw()` sends 16-byte chunk n to SetPageAddress(0) +
    ///   SetColumnAddress(n) in column/vertical addressing mode, so byte
    ///   16n+p lands at (column n, page p), and its bit j is RAM row 8p+j.
    ///   The framebuffer is `bitnum = x + y*WIDTH`, and byte 16n+p holds
    ///   bitnums 128n + 8p .. +7, hence
    ///       framebuffer x = RAM row (8p + j),  framebuffer y = column n.
    ///   Feeding `ux_api::bitmaps::baochip128x128::BITMAP` through that gives
    ///   an upright logo only if screen x follows the COM axis and screen y
    ///   follows the SEG axis, with the COM axis mirrored. See
    ///   tests/display_sh1107.rs (`logo_orientation_kat`).
    fn screen_xy(&self, seg: usize, com: usize) -> (usize, usize) {
        (WIDTH - 1 - com, seg)
    }

    fn render_page_col(&mut self, page: usize, col: usize) {
        let b = self.gddram[page * WIDTH + col];
        let seg = self.map_seg(col);
        for bit in 0..8 {
            let ram_row = page * 8 + bit;
            if ram_row >= HEIGHT {
                break;
            }
            let Some(com) = self.map_com(ram_row) else { continue };
            let (x, y) = self.screen_xy(seg, com);
            // bit 1 = lit pixel; reverse-video (0xA7) flips it
            let lit = (b >> bit & 1 != 0) ^ self.inverse;
            let lit = lit || self.force_entire;
            let v = if lit && self.on && self.powered && !self.in_reset { 0xff } else { 0x00 };
            let o = (y * WIDTH + x) * 4;
            self.fb[o] = v;
            self.fb[o + 1] = v;
            self.fb[o + 2] = v;
            self.fb[o + 3] = 0xff;
        }
    }

    /// Re-render everything (e.g. after display-on, inverse toggle, remap or
    /// a power/reset transition).
    pub fn render_all(&mut self) {
        // rows outside the multiplex window are never written by
        // render_page_col, so start from a blank panel
        for p in self.fb.chunks_mut(4) {
            p[0] = 0;
            p[1] = 0;
            p[2] = 0;
            p[3] = 0xff;
        }
        for page in 0..HEIGHT / 8 {
            for col in 0..WIDTH {
                self.render_page_col(page, col);
            }
        }
        self.dirty = true;
    }

    /// Count of lit (non-black) pixels in the rendered panel.
    pub fn lit_pixels(&self) -> u32 {
        self.fb.chunks(4).filter(|p| p[0] != 0).count() as u32
    }
}

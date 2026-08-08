//! SPI pseudo-RAM (swap backing store) command KAT.
//!
//! The swap store lives on SPIM1/CS1 and is driven exclusively by
//! `bao1x-hal::udma::spim`:
//!   * `mem_ram_write()` issues **0x38** (QPI quad write) + 3 address bytes +
//!     data  — there is no other write path, so mis-decoding 0x38 silently
//!     zeroes all of swap.
//!   * `mem_read()` issues **0xEB** (quad read) + 3 address bytes +
//!     `dummy_cycles / 2` host-driven dummy bytes, then clocks data in.
//!     Dummy bytes arrive as `tx == true` clocks and must NOT advance the
//!     device's address counter.
//!
//! Regression pin for the 2026-08-08 swapper crash: with 0x38 dropped, every
//! swap page and every AES-GCM-SIV tag read back as zero, `decrypt_swap_from`
//! failed, and the swapper panicked inside its 8 KiB blocking-handler stack.

use baomulator::bus::devices::spi_flash::SpiRam;

/// Drive one `mem_ram_write()`-shaped transaction.
fn ram_write(ram: &mut SpiRam, addr: u32, data: &[u8]) {
    ram.cs_start();
    ram.xfer(0x38, true);
    for b in &addr.to_be_bytes()[1..] {
        ram.xfer(*b, true);
    }
    for b in data {
        ram.xfer(*b, true);
    }
}

/// Drive one `mem_read()`-shaped transaction (0xEB + addr + `dummy` tx bytes).
fn ram_read(ram: &mut SpiRam, addr: u32, len: usize, dummy: usize) -> Vec<u8> {
    ram.cs_start();
    ram.xfer(0xeb, true);
    for b in &addr.to_be_bytes()[1..] {
        ram.xfer(*b, true);
    }
    for _ in 0..dummy {
        ram.xfer(0xff, true);
    }
    (0..len).map(|_| ram.xfer(0xff, false)).collect()
}

#[test]
fn quad_write_read_roundtrip() {
    let mut ram = SpiRam::new();
    let page: Vec<u8> = (0..4096u32).map(|i| (i as u8) ^ 0x5a).collect();
    // a page of swap data plus its 16-byte AES-GCM-SIV tag in the MAC area
    ram_write(&mut ram, 0x0002_1000, &page);
    let tag: [u8; 16] = [
        0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff,
        0x00,
    ];
    ram_write(&mut ram, 0x007f_8210, &tag);

    // `mem_read` chunks by rx_buf_len_bytes (1024 for the swapper's ram_spim)
    // and re-sends the address for every chunk, with 6 dummy cycles -> 3 bytes.
    let mut got = Vec::new();
    for c in 0..4 {
        got.extend_from_slice(&ram_read(&mut ram, 0x0002_1000 + c * 1024, 1024, 3));
    }
    assert_eq!(got, page, "swap page did not survive the 0x38 -> 0xEB round trip");
    assert_eq!(ram_read(&mut ram, 0x007f_8210, 16, 3), tag, "MAC area round trip failed");
}

#[test]
fn dummy_bytes_do_not_advance_read_address() {
    let mut ram = SpiRam::new();
    ram_write(&mut ram, 0x100, &[0xde, 0xad, 0xbe, 0xef]);
    // 0 dummy, 3 dummy and 4 dummy cycles must all return the same first byte
    for dummy in [0usize, 3, 4] {
        assert_eq!(
            ram_read(&mut ram, 0x100, 4, dummy),
            vec![0xde, 0xad, 0xbe, 0xef],
            "dummy window ({dummy} bytes) advanced the address counter"
        );
    }
}

#[test]
fn plain_spi_write_still_works() {
    // 0x02 is the SPI-mode write; the loader uses it before QPI is entered.
    let mut ram = SpiRam::new();
    ram.cs_start();
    ram.xfer(0x02, true);
    for b in &0x1234u32.to_be_bytes()[1..] {
        ram.xfer(*b, true);
    }
    for b in [1u8, 2, 3, 4] {
        ram.xfer(b, true);
    }
    ram.cs_start();
    ram.xfer(0x03, true);
    for b in &0x1234u32.to_be_bytes()[1..] {
        ram.xfer(*b, true);
    }
    let got: Vec<u8> = (0..4).map(|_| ram.xfer(0xff, false)).collect();
    assert_eq!(got, vec![1, 2, 3, 4]);
}

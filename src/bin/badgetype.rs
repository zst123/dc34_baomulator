//! `badgetype` — boot with SAO/badge-type pins driven and report what the
//! firmware decides.
//!
//! dc34-vault's `read_badgetype_pins()` (config.rs:510) samples
//! `SAO_GPIO[..3] = [(PC,5), (PC,6), (PC,14)]` and builds
//! `bits |= 1 << i` for each pin reading HIGH, then
//! `BadgeType::try_from(bits)`:
//!
//!   0 Uber   1 Other   2 Community   3 Village   4 CtfContest   5 Human
//!   6 Goon   7 None
//!
//! Our IOX models every external input as pulled high, so the default is
//! 0b111 = 7 = None -> AttachState::FactoryNew -> VaultMode::FactoryTest.
//!
//! Usage: badgetype [PIN_SPEC ...] [--max N]
//!   PIN_SPEC is `port,bit,level`, e.g. `2,5,0` for PC5 low. Repeatable.
//!
//! Prints every console line mentioning the badge type or the initial mode, so
//! the mapping from pins to `BadgeType` is checked against the firmware rather
//! than inferred from the header.

fn main() {
    let mut pins: Vec<(u32, u32, bool)> = Vec::new();
    let mut max: u64 = 3_000_000_000;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--max" {
            max = args.next().and_then(|s| s.parse().ok()).unwrap_or(max);
            continue;
        }
        let f: Vec<&str> = a.split(',').collect();
        if f.len() != 3 {
            eprintln!("bad pin spec {a:?}; want port,bit,level");
            std::process::exit(2);
        }
        pins.push((
            f[0].parse().unwrap_or(0),
            f[1].parse().unwrap_or(0),
            f[2] != "0" && !f[2].eq_ignore_ascii_case("low"),
        ));
    }

    let e = baomulator::emu_new();
    for (addr, path) in [
        (0x6006_0000u32, "web/fw/loader.0.bin"),
        (0x6009_fd00, "web/fw/xous.0.bin"),
        (0x7000_0000, "web/fw/swap.0.bin"),
    ] {
        let data = std::fs::read(path).expect(path);
        let ptr = baomulator::emu_alloc(data.len());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
        assert!(baomulator::emu_load(e, addr, ptr, data.len()));
        baomulator::emu_free(ptr, data.len());
    }

    // Drive the pins BEFORE the first instruction: the vault samples them once,
    // early, and caches the answer.
    for &(p, b, v) in &pins {
        baomulator::emu_set_pin(e, p, b, v);
        println!("[pin] port {p} bit {b} = {}", if v { "high" } else { "low" });
    }
    if pins.is_empty() {
        println!("[pin] none set — every input floats high (the default)");
    }
    let bits = |p: u32, b: u32| u32::from(baomulator::emu_get_pin(e, p, b));
    let code = bits(2, 5) | bits(2, 6) << 1 | bits(2, 14) << 2;
    const NAMES: [&str; 8] =
        ["Uber", "Other", "Community", "Village", "CtfContest", "Human", "Goon", "None"];
    println!("[pin] PC5={} PC6={} PC14={} -> bits {code} = {}", bits(2, 5), bits(2, 6), bits(2, 14), NAMES[code as usize]);

    let mut seen = 0usize;
    let mut total = 0u64;
    while total < max {
        let slice = 1_000_000u64.min(max - total) as u32;
        baomulator::emu_run(e, slice, 10);
        total += slice as u64;
        let len = baomulator::emu_console_len(e);
        if len > seen {
            let bytes =
                unsafe { std::slice::from_raw_parts(baomulator::emu_console_ptr(e), len) };
            let text = String::from_utf8_lossy(&bytes[seen..]).to_string();
            for line in text.lines() {
                let l = line.to_ascii_lowercase();
                if l.contains("badge type") || l.contains("attach_state") || l.contains("initial mode")
                    || l.contains("mode:")
                {
                    println!("[{total:>13}] {}", line.trim());
                }
            }
            seen = len;
        }
    }
}

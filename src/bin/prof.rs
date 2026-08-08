//! Self-sampling profiler for the boot workload (native x86_64 only).
//!
//! `perf` is unusable on this box (perf_event_paranoid=4) and gdb cannot attach
//! (ptrace_scope=1), so the emulator profiles itself: a SIGPROF handler driven
//! by ITIMER_PROF records the interrupted RIP into a static ring, and the PCs
//! are printed at exit for `addr2line -ife` to resolve (build with
//! `RUSTFLAGS=-Cdebuginfo=1` to get inlined frames).
//!
//! Usage: prof [max_insns] > /var/tmp/prof-pcs.txt

use std::path::Path;

const MAX_SAMPLES: usize = 1 << 20;
static mut SAMPLES: [u64; MAX_SAMPLES] = [0; MAX_SAMPLES];
static mut NSAMP: usize = 0;

// x86_64 System V: ucontext_t = { uc_flags u64, uc_link ptr, uc_stack(24),
// uc_mcontext { gregs: [i64; 23], ... } ... } so gregs starts at byte 40 and
// REG_RIP is gregs[16].
const UC_GREGS_OFF: usize = 40;
const REG_RIP: usize = 16;

extern "C" fn on_sigprof(_sig: i32, _info: *mut u8, uc: *mut u8) {
    unsafe {
        if uc.is_null() {
            return;
        }
        let rip = *(uc.add(UC_GREGS_OFF + REG_RIP * 8) as *const u64);
        let n = NSAMP;
        if n < MAX_SAMPLES {
            SAMPLES[n] = rip;
            NSAMP = n + 1;
        }
    }
}

#[repr(C)]
struct Timeval {
    sec: i64,
    usec: i64,
}
#[repr(C)]
struct Itimerval {
    interval: Timeval,
    value: Timeval,
}

// sigaction is layout-sensitive; use the kernel's rt_sigaction via glibc's
// `sigaction` with a hand-rolled struct (x86_64 glibc layout).
#[repr(C)]
struct SigAction {
    handler: usize,
    mask: [u64; 16],
    flags: i32,
    restorer: usize,
}

extern "C" {
    fn sigaction(sig: i32, act: *const SigAction, old: *mut SigAction) -> i32;
    fn setitimer(which: i32, new: *const Itimerval, old: *mut Itimerval) -> i32;
}

const SIGPROF: i32 = 27;
const SA_SIGINFO: i32 = 4;
const SA_RESTART: i32 = 0x1000_0000;
const ITIMER_PROF: i32 = 2;

fn start_sampling(interval_us: i64) {
    let act = SigAction {
        handler: on_sigprof as usize,
        mask: [0; 16],
        flags: SA_SIGINFO | SA_RESTART,
        restorer: 0,
    };
    unsafe {
        assert_eq!(sigaction(SIGPROF, &act, core::ptr::null_mut()), 0, "sigaction");
        let it = Itimerval {
            interval: Timeval { sec: 0, usec: interval_us },
            value: Timeval { sec: 0, usec: interval_us },
        };
        assert_eq!(setitimer(ITIMER_PROF, &it, core::ptr::null_mut()), 0, "setitimer");
    }
}

fn stop_sampling() {
    unsafe {
        let it = Itimerval {
            interval: Timeval { sec: 0, usec: 0 },
            value: Timeval { sec: 0, usec: 0 },
        };
        setitimer(ITIMER_PROF, &it, core::ptr::null_mut());
    }
}

fn main() {
    let max: u32 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(200_000_000);
    let e = baomulator::emu_new();
    for (addr, path) in [
        (0x6006_0000u32, "web/fw/loader.0.bin"),
        (0x6009_fd00, "web/fw/xous.0.bin"),
        (0x7000_0000, "web/fw/swap.0.bin"),
    ] {
        let data = std::fs::read(Path::new(path)).expect(path);
        let ptr = baomulator::emu_alloc(data.len());
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len()) };
        assert!(baomulator::emu_load(e, addr, ptr, data.len()), "load {path}");
        baomulator::emu_free(ptr, data.len());
    }
    start_sampling(1000);
    let mut total = 0u64;
    while total < max as u64 {
        let slice = 1_000_000u32.min(max - total as u32);
        baomulator::emu_run(e, slice, 10);
        total += slice as u64;
    }
    stop_sampling();
    let n = unsafe { NSAMP };
    eprintln!("prof: {n} samples over {total} insns");
    // the binary is PIE: report the load base so the samples can be turned back
    // into file offsets for addr2line
    let exe = std::fs::read_link("/proc/self/exe").unwrap();
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    let base = maps
        .lines()
        .filter(|l| l.ends_with(exe.to_str().unwrap()))
        .filter_map(|l| u64::from_str_radix(l.split('-').next().unwrap(), 16).ok())
        .min()
        .unwrap_or(0);
    println!("# base {base:#x}");
    let mut out = String::new();
    for i in 0..n {
        out.push_str(&format!("{:#x}\n", unsafe { SAMPLES[i] }));
    }
    print!("{out}");
}

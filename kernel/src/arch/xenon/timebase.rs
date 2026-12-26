//! Timing helpers for Xbox 360 Xenon.
//!
//! Uses a deterministic CPU-cycle countdown loop (cannot be optimized out) and
//! measures whether `mftb` advances so callers can prefer hardware timebase when
//! present without ever hanging on a frozen counter in emulators.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

pub const DEFAULT_TIMEBASE_HZ: u64 = 49_875_000;
const CPU_CYCLES_PER_MS: u64 = 1_000_000;

static RUNNING: AtomicBool = AtomicBool::new(false);

/// Burns approximately `cycles` PowerPC cycles using a volatile countdown loop.
pub fn spin_cycles(cycles: u64) {
    unsafe {
        asm!(
            "mtctr {0}",
            "1:",
            "bdnz 1b",
            in(reg) cycles,
            options(nostack, nomem)
        );
    }
}

pub fn delay_ms(ms: u64) {
    let cycles = ms.saturating_mul(CPU_CYCLES_PER_MS).min(2_000_000_000);
    if cycles > 0 {
        spin_cycles(cycles);
    }
}

/// Probes whether `mftb` advances on this host (true on real hardware, XeLL, and QEMU).
pub fn init_timebase(xenon_hw: bool) {
    if !xenon_hw {
        RUNNING.store(true, Ordering::Relaxed);
        return;
    }
    let t0 = read_tb();
    spin_cycles(30_000_000);
    let t1 = read_tb();
    RUNNING.store(t1 != t0, Ordering::Relaxed);
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

#[inline]
fn read_tb() -> u64 {
    let tb: u64;
    unsafe {
        asm!("mfspr {0}, 268", out(reg) tb, options(nomem, nostack));
    }
    tb
}

#[inline]
pub fn now() -> u64 {
    read_tb()
}

#[inline]
pub fn elapsed_ms(since: u64, freq_hz: u64) -> u64 {
    let hz = freq_hz.max(1);
    now().wrapping_sub(since).saturating_mul(1000) / hz
}

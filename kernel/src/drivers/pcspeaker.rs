use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use crate::arch::port::{inb, outb};

static ENABLED: AtomicBool = AtomicBool::new(true);
static PLAYING: AtomicBool = AtomicBool::new(false);
static CURRENT_HZ: AtomicU32 = AtomicU32::new(0);
static STOP_AT_TICK: AtomicU64 = AtomicU64::new(0);

pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
    if !on {
        stop();
    }
}

pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

pub fn current_hz() -> u32 {
    if PLAYING.load(Ordering::Relaxed) {
        CURRENT_HZ.load(Ordering::Relaxed)
    } else {
        0
    }
}

/// Drives real x86 PIT Channel 2 + Port 0x61 PC Speaker hardware!
pub fn play_tone(hz: u32, duration_ms: u32) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let freq = hz.clamp(37, 12_000);
    let div = (1_193_182 / freq).clamp(1, 65535) as u16;
    unsafe {
        // PIT channel 2, lobyte/hibyte, mode 3 square wave
        outb(0x43, 0xB6);
        outb(0x42, (div & 0xFF) as u8);
        outb(0x42, ((div >> 8) & 0xFF) as u8);
        // Enable speaker + PIT gate on port 0x61
        let tmp = inb(0x61);
        if (tmp & 3) != 3 {
            outb(0x61, tmp | 3);
        }
    }
    let pit_hz = crate::arch::pic_pit::timer_hz().max(1) as u64;
    let delta_ticks = ((duration_ms as u64) * pit_hz / 1000).max(1);
    STOP_AT_TICK.store(crate::arch::pic_pit::ticks() + delta_ticks, Ordering::Relaxed);
    CURRENT_HZ.store(freq, Ordering::Relaxed);
    PLAYING.store(true, Ordering::Relaxed);
}

pub fn stop() {
    unsafe {
        let tmp = inb(0x61) & 0xFC;
        outb(0x61, tmp);
    }
    PLAYING.store(false, Ordering::Relaxed);
    CURRENT_HZ.store(0, Ordering::Relaxed);
}

pub fn tick_check(now_tick: u64) {
    if PLAYING.load(Ordering::Relaxed) && now_tick >= STOP_AT_TICK.load(Ordering::Relaxed) {
        stop();
    }
}

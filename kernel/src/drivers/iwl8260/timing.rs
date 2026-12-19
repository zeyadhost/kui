// SPDX-License-Identifier: MIT
use super::firmware::Result;

// CPUID.15H is preferred. CPUID.16H describes base core MHz, so measure
// the counter itself if firmware omits the crystal or ratio.
pub fn tsc_hz(
    crystal: u32,
    numerator: u32,
    denominator: u32,
    sample: impl FnOnce() -> Option<(u32, u32)>,
) -> Result<u64> {
    let valid = |v: &u64| (100_000_000..=10_000_000_000).contains(v);
    (u64::from(crystal) * u64::from(numerator))
        .checked_div(u64::from(denominator))
        .filter(valid)
        .or_else(|| {
            // rtc::measure_periodic covers 16 periods at 1024 Hz. Even at
            // 10 GHz the elapsed count fits in 32 bits across a wrap.
            let (start, end) = sample()?;
            Some(u64::from(end.wrapping_sub(start)) * 64)
        })
        .filter(valid)
        .ok_or("no TSC frequency")
}

// FLR requires a minimum delay. An interrupt between the old ready check
// and its separate timeout check could report a stall after time advanced.
pub fn delay(us: u64, ticks_per_us: u64, mut now: impl FnMut() -> u64) -> Result<()> {
    let start = now();
    for _ in 0..(us + 1000) * 256 {
        if now().wrapping_sub(start) >= us * ticks_per_us {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    Err("TSC stalled")
}

// Use one TSC origin and calibration for DNS, TCP, TLS and the radio wait.
// The station may have been initialized with a different RTC sample.
#[derive(Clone, Copy)]
pub struct HttpsDeadline {
    pub start: u64,
    pub ticks_per_us: u64,
    pub limit_us: u64,
}

impl HttpsDeadline {
    pub fn elapsed_us(self, now: u64) -> Result<u64> {
        let elapsed = now.wrapping_sub(self.start) / self.ticks_per_us;
        if elapsed >= self.limit_us {
            return Err("HTTPS boot deadline");
        }
        Ok(elapsed)
    }

    pub fn tx_wait(self, now: u64) -> Result<(u64, &'static str)> {
        let remaining = self.limit_us - self.elapsed_us(now)?;
        Ok(if remaining <= 400_000 {
            (remaining, "HTTPS boot deadline")
        } else {
            (400_000, "CCMP TX timeout")
        })
    }
}

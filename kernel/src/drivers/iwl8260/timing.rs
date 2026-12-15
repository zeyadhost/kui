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

// Use one TSC origin and calibration for DNS, TCP, TLS and the radio wait.
// The station may have been initialized with a different RTC sample.
#[derive(Clone, Copy)]
pub struct HttpsDeadline {
    pub start: u64,
    pub ticks_per_us: u64,
}

impl HttpsDeadline {
    const LIMIT_US: u64 = 15_000_000;

    pub fn elapsed_us(self, now: u64) -> Result<u64> {
        let elapsed = now.wrapping_sub(self.start) / self.ticks_per_us;
        if elapsed >= Self::LIMIT_US {
            return Err("HTTPS boot deadline");
        }
        Ok(elapsed)
    }

    pub fn tx_wait(self, now: u64) -> Result<(u64, &'static str)> {
        let remaining = Self::LIMIT_US - self.elapsed_us(now)?;
        Ok(if remaining <= 400_000 {
            (remaining, "HTTPS boot deadline")
        } else {
            (400_000, "CCMP TX timeout")
        })
    }
}

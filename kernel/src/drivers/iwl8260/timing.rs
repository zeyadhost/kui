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

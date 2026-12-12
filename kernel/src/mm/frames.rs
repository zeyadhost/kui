//! Separate bitmaps for usable RAM extents. No allocation on the page fault/IRQ path.
use alloc::{vec, vec::Vec};

pub const PAGE_SIZE: usize = 4096;
const PAGE: u64 = PAGE_SIZE as u64;

#[derive(Default)]
pub struct Frames {
    regions: Vec<Region>,
}

struct Region {
    base: u64,
    count: usize,
    used: usize,
    first_free: usize,
    bits: Vec<u64>,
    // Additional PTE owners beyond the original. Up to 256 processes;
    // preallocate so neither fork nor the fault handler needs the heap.
    extra: Vec<u8>,
}

impl Frames {
    pub const fn new() -> Self {
        Self {
            regions: Vec::new(),
        }
    }

    // Limine supplies disjoint usable ranges. Exclude the heap even if it splits a range.
    pub fn add(&mut self, start: u64, end: u64, heap: core::ops::Range<u64>) {
        for (lo, hi) in [(start, end.min(heap.start)), (start.max(heap.end), end)] {
            let Some(base) = lo.max(PAGE).checked_next_multiple_of(PAGE) else {
                continue;
            };
            let count = (hi.saturating_sub(base) / PAGE) as usize;
            if count > 0 {
                self.regions.push(Region {
                    base,
                    count,
                    used: 0,
                    first_free: 0,
                    extra: vec![0; count],
                    bits: vec![0; count.div_ceil(64)],
                });
            }
        }
    }

    pub fn stats(&self) -> (usize, usize) {
        self.regions
            .iter()
            .fold((0, 0), |(used, total), r| (used + r.used, total + r.count))
    }

    pub fn take(&mut self, n: usize, limit: u64) -> Option<u64> {
        if n == 0 {
            return None;
        }
        for r in &mut self.regions {
            let end = r.count.min((limit.saturating_sub(r.base) / PAGE) as usize);
            if n > r.count - r.used || n > end.saturating_sub(r.first_free) {
                continue;
            }
            let mut run = 0;
            for i in r.first_free..end {
                if r.taken(i) {
                    run = 0;
                    continue;
                }
                run += 1;
                if run == n {
                    let start = i + 1 - n;
                    for page in start..=i {
                        r.bits[page / 64] |= 1 << (page % 64);
                    }
                    r.used += n;
                    while r.first_free < r.count && r.taken(r.first_free) {
                        r.first_free += 1;
                    }
                    return Some(r.base + start as u64 * PAGE);
                }
            }
        }
        None
    }

    fn owner_count(&mut self, base: u64) -> Option<&mut u8> {
        if base % PAGE != 0 {
            return None;
        }
        for r in &mut self.regions {
            if let Some(offset) = base.checked_sub(r.base) {
                let i = (offset / PAGE) as usize;
                if i < r.count && r.taken(i) {
                    return Some(&mut r.extra[i]);
                }
            }
        }
        None
    }

    pub fn retain(&mut self, base: u64) -> Option<()> {
        let count = self.owner_count(base)?;
        *count = count.checked_add(1)?;
        Some(())
    }

    pub fn exclusive(&mut self, base: u64) -> bool {
        self.owner_count(base).is_some_and(|n| *n == 0)
    }

    pub fn release(&mut self, base: u64, n: usize) -> bool {
        if n == 0 || base % PAGE != 0 {
            return false;
        }
        for r in &mut self.regions {
            let Some(offset) = base.checked_sub(r.base) else {
                continue;
            };
            let start = (offset / PAGE) as usize;
            if n > r.count.saturating_sub(start) {
                continue;
            }
            if !(start..start + n).all(|i| r.taken(i)) {
                return false;
            }
            if n == 1 && r.extra[start] != 0 {
                r.extra[start] -= 1;
                return true;
            }
            if r.extra[start..start + n].iter().any(|&n| n != 0) {
                return false;
            }
            for i in start..start + n {
                r.bits[i / 64] &= !(1 << (i % 64));
            }
            r.first_free = r.first_free.min(start);
            r.used -= n;
            return true;
        }
        false
    }
}
impl Region {
    fn taken(&self, i: usize) -> bool {
        self.bits[i / 64] & (1 << (i % 64)) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skips_partial_pages_and_heap_without_joining_holes() {
        let mut f = Frames::new();
        f.add(1, PAGE * 10 - 1, 3 * PAGE..5 * PAGE);
        assert_eq!(f.stats(), (0, 6));
        assert_eq!(f.take(5, u64::MAX), None);
        assert_eq!(f.take(4, u64::MAX), Some(5 * PAGE));
        assert_eq!(f.take(2, u64::MAX), Some(PAGE));
        assert_eq!(f.take(1, u64::MAX), None);
        assert!(!f.release(PAGE + 1, 1));
        assert!(!f.release(PAGE, usize::MAX));
        assert!(f.release(PAGE, 1));
        assert!(!f.release(PAGE, 2));
        assert_eq!(f.stats(), (5, 6));
        assert_eq!(f.take(1, u64::MAX), Some(PAGE));
    }
    #[test]
    fn shared_pages_survive_releases_and_refcount_pressure() {
        let mut f = Frames::new();
        f.add(PAGE, 3 * PAGE, 0..0);
        assert_eq!(f.take(2, u64::MAX), Some(PAGE));
        assert!(f.exclusive(PAGE));
        assert!(f.retain(PAGE + 1).is_none());
        for _ in 0..255 {
            f.retain(PAGE).unwrap();
        }
        assert_eq!(f.retain(PAGE), None);
        assert!(!f.release(PAGE, 2));
        for _ in 0..255 {
            assert!(!f.exclusive(PAGE));
            assert!(f.release(PAGE, 1));
            assert_eq!(f.stats(), (2, 2));
            assert!(f.take(1, u64::MAX).is_none());
        }
        assert!(f.exclusive(PAGE));
        assert!(f.release(PAGE, 2));
        assert_eq!(f.retain(PAGE), None);
        assert_eq!(f.stats(), (0, 2));
    }

    #[test]
    fn dma_limit_and_large_region_reuse() {
        let mut f = Frames::new();
        let high = 1 << 32;
        f.add(high, high + PAGE * 66000, 0..0);
        f.add(PAGE, PAGE * 4, 0..0);
        assert_eq!(f.take(4, high), None);
        assert_eq!(f.take(3, high), Some(PAGE));
        assert_eq!(f.take(66000, u64::MAX), Some(high));
        assert!(f.release(high + 63 * PAGE, 65));
        assert_eq!(f.take(65, u64::MAX), Some(high + 63 * PAGE));
        assert_eq!(f.stats(), (66003, 66003));
    }
}

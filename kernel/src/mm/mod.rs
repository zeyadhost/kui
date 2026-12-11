mod frames;
pub mod allocator;
pub mod paging;
pub mod pmm;

use core::sync::atomic::{AtomicU64, Ordering};

static HHDM_OFFSET: AtomicU64 = AtomicU64::new(0);

pub fn set_hhdm_offset(offset: u64) {
    HHDM_OFFSET.store(offset, Ordering::Relaxed);
}

#[inline(always)]
pub fn hhdm_offset() -> u64 {
    HHDM_OFFSET.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn phys_to_virt(phys: u64) -> *mut u8 {
    (phys.wrapping_add(hhdm_offset())) as *mut u8
}

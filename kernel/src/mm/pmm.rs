//! Physical page frames for DMA buffers, page tables and userspace.
use super::frames::Frames;
pub use super::frames::PAGE_SIZE;
use crate::arch::gdt_idt::without_interrupts;
use limine::{memory_map::EntryType, response::MemoryMapResponse};
use spin::Mutex;

static POOL: Mutex<Frames> = Mutex::new(Frames::new());

pub fn init(memmap: &MemoryMapResponse, heap_start: u64, heap_end: u64) {
    let mut pool = Frames::new();
    for entry in memmap.entries() {
        if entry.entry_type == EntryType::USABLE {
            pool.add(
                entry.base,
                entry.base.saturating_add(entry.length),
                heap_start..heap_end,
            );
        }
    }
    *POOL.lock() = pool;
}

fn allocate(pages: usize, limit: u64, reserve: usize) -> Option<u64> {
    let phys = without_interrupts(|| {
        let mut pool = POOL.lock();
        if reserve != 0 {
            let (used, total) = pool.stats();
            if (total - used).saturating_sub(reserve) < pages {
                return None;
            }
        }
        pool.take(pages, limit)
    })?;
    // These pages are exclusively reserved, so zeroing need not hold the pool lock.
    unsafe {
        core::ptr::write_bytes(super::phys_to_virt(phys), 0, pages * PAGE_SIZE);
    }
    Some(phys)
}
pub fn alloc_frame() -> Option<u64> {
    alloc_contiguous(1)
}
pub fn alloc_contiguous(pages: usize) -> Option<u64> {
    allocate(pages, u64::MAX, 0)
}
pub fn alloc_dma32(pages: usize) -> Option<u64> {
    allocate(pages, 1 << 32, 0)
}
pub fn free_contiguous(phys: u64, pages: usize) {
    let released = without_interrupts(|| POOL.lock().release(phys, pages));
    debug_assert!(released);
}
pub fn stats() -> (usize, usize) {
    without_interrupts(|| POOL.lock().stats())
}

pub(super) fn retain(phys: u64) -> Option<()> {
    without_interrupts(|| POOL.lock().retain(phys))
}

pub(super) fn exclusive(phys: u64) -> bool {
    without_interrupts(|| POOL.lock().exclusive(phys))
}

// User data, page tables, and per-thread kernel stacks all leave a reserve.
const RESERVE: usize = 32;

#[cfg(feature = "selftest")]
static TEST_RESERVE: core::sync::atomic::AtomicUsize =
    core::sync::atomic::AtomicUsize::new(RESERVE);

pub(crate) fn alloc_user_frame() -> Option<u64> {
    alloc_user_contiguous(1)
}

pub(crate) fn alloc_user_contiguous(pages: usize) -> Option<u64> {
    #[cfg(feature = "selftest")]
    let reserve = TEST_RESERVE.load(core::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "selftest"))]
    let reserve = RESERVE;
    allocate(pages, u64::MAX, reserve)
}

// Exercise the real reserve path without zeroing all RAM on large machines.
#[cfg(feature = "selftest")]
pub(super) fn with_user_budget(pages: usize, test: impl FnOnce()) {
    use core::sync::atomic::Ordering;
    without_interrupts(|| {
        let (used, total) = stats();
        TEST_RESERVE.store(total - used - pages, Ordering::Relaxed);
        test();
        TEST_RESERVE.store(RESERVE, Ordering::Relaxed);
    });
}

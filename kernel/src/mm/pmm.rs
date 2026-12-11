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

fn allocate(pages: usize, limit: u64) -> Option<u64> {
    let phys = without_interrupts(|| POOL.lock().take(pages, limit))?;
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
    allocate(pages, u64::MAX)
}
pub fn alloc_dma32(pages: usize) -> Option<u64> {
    allocate(pages, 1 << 32)
}
pub fn free_contiguous(phys: u64, pages: usize) {
    let released = without_interrupts(|| POOL.lock().release(phys, pages));
    debug_assert!(released);
}
pub fn stats() -> (usize, usize) {
    without_interrupts(|| POOL.lock().stats())
}

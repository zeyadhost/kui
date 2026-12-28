use core::sync::atomic::{AtomicUsize, Ordering};
use limine::memory_map::EntryType;
use limine::response::{HhdmResponse, MemoryMapResponse};

use crate::heap;

static TOTAL_USABLE_KB: AtomicUsize = AtomicUsize::new(0);

pub fn init(memmap: &MemoryMapResponse, hhdm: &HhdmResponse) -> (usize, usize) {
    let hhdm_offset = hhdm.offset();
    super::set_hhdm_offset(hhdm_offset);

    let mut total_usable: u64 = 0;
    let mut best_base: u64 = 0;
    let mut best_len: u64 = 0;

    for entry in memmap.entries() {
        if entry.entry_type == EntryType::USABLE {
            total_usable = total_usable.saturating_add(entry.length);
            if entry.length > best_len {
                best_base = entry.base;
                best_len = entry.length;
            }
        }
    }

    // Keep at least half the largest extent for frames on small machines.
    let target = (total_usable / 8).clamp(32 << 20, 512 << 20);
    let heap_size = heap::align_down(target.min(best_len / 2) as usize);
    assert!(heap_size >= heap::ALIGNMENT, "No usable heap extent");
    let heap_virt = (best_base + hhdm_offset) as *mut u8;

    // SAFETY: this is the first heap setup. The HHDM maps this usable
    // extent and pmm::init below excludes it from subsequent frame allocations.
    unsafe { heap::init(heap_virt, heap_size) };

    // Initialize physical frame allocator from remaining usable physical memory
    super::pmm::init(memmap, best_base, best_base + heap_size as u64);
    super::paging::init();

    TOTAL_USABLE_KB.store((total_usable / 1024) as usize, Ordering::Relaxed);

    ((total_usable / 1024) as usize, heap_size / 1024)
}

pub fn total_ram_kb() -> usize {
    TOTAL_USABLE_KB.load(Ordering::Relaxed)
}

pub fn heap_stats_kb() -> (usize, usize) {
    let (used, capacity) = heap::stats_bytes();
    (used / 1024, capacity / 1024)
}

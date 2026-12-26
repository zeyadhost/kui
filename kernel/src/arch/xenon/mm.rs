//! Heap allocator for the Xenon PowerPC64 kernel.
//!
//! Uses `linked_list_allocator::LockedHeap` positioned right above `__heap_start`
//! (after `.bss` and the 256 KiB boot stack) and strictly below both the FDT and
//! the Xenos framebuffer at `0x1E000000`.

use linked_list_allocator::LockedHeap;

#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap::empty();

const MAX_HEAP_BYTES: usize = 32 * 1024 * 1024;
const MIN_HEAP_BYTES: usize = 4 * 1024 * 1024;
const XENOS_FB_FLOOR: usize = 0x1E00_0000;
const QEMU_DEFAULT_RAM_END: usize = 0x03E0_0000;

extern "C" {
    static __heap_start: u8;
}

/// Initializes the global heap and returns `(base_addr, size_bytes)`.
pub unsafe fn init(dtb: usize, ram_size: u64) -> (usize, usize) {
    let start = (&__heap_start as *const u8 as usize + 0xFFF) & !0xFFF;
    let ram_end = if ram_size >= 64 * 1024 * 1024 {
        (ram_size as usize).min(XENOS_FB_FLOOR)
    } else {
        QEMU_DEFAULT_RAM_END
    };

    let mut end = ram_end;
    // Never overlap XeLL's flattened device tree (commonly at 0x05FE0000).
    if dtb > start && dtb < end {
        end = dtb & !0xFFF;
    }
    let avail = end.saturating_sub(start);
    let size = avail.min(MAX_HEAP_BYTES);
    assert!(size >= MIN_HEAP_BYTES, "kui-xenon heap region too small");
    ALLOCATOR.lock().init(start as *mut u8, size);
    (start, size)
}

/// Returns `(used_bytes, capacity_bytes)` for the active heap.
pub fn heap_stats_bytes() -> (usize, usize) {
    let guard = ALLOCATOR.lock();
    (guard.used(), guard.size())
}

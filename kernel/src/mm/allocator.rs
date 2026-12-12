use core::sync::atomic::{AtomicUsize, Ordering};
use limine::memory_map::EntryType;
use limine::response::{HhdmResponse, MemoryMapResponse};
use linked_list_allocator::LockedHeap;

use crate::arch::gdt_idt::without_interrupts;
use core::alloc::{GlobalAlloc, Layout};

// A preempted lock holder must never be interrupted by an allocating syscall.
struct IrqHeap(LockedHeap);
unsafe impl GlobalAlloc for IrqHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        without_interrupts(|| self.0.alloc(layout))
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        without_interrupts(|| self.0.dealloc(ptr, layout))
    }
}

#[global_allocator]
static ALLOCATOR: IrqHeap = IrqHeap(LockedHeap::empty());

static TOTAL_USABLE_KB: AtomicUsize = AtomicUsize::new(0);
static HEAP_TOTAL_BYTES: AtomicUsize = AtomicUsize::new(0);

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
    let heap_size = target.min(best_len / 2) as usize & !4095;
    assert!(heap_size >= 4096, "No usable heap extent");
    let heap_virt = (best_base + hhdm_offset) as *mut u8;

    unsafe {
        without_interrupts(|| ALLOCATOR.0.lock().init(heap_virt, heap_size));
    }

    // Initialize physical frame allocator from remaining usable physical memory
    super::pmm::init(memmap, best_base, best_base + heap_size as u64);
    super::paging::init();

    TOTAL_USABLE_KB.store((total_usable / 1024) as usize, Ordering::Relaxed);
    HEAP_TOTAL_BYTES.store(heap_size, Ordering::Relaxed);

    ((total_usable / 1024) as usize, heap_size / 1024)
}

pub fn total_ram_kb() -> usize {
    TOTAL_USABLE_KB.load(Ordering::Relaxed)
}

pub fn heap_stats_kb() -> (usize, usize) {
    let used = without_interrupts(|| ALLOCATOR.0.lock().used() / 1024);
    let total = HEAP_TOTAL_BYTES.load(Ordering::Relaxed) / 1024;
    (used, total)
}

#[cfg(feature = "selftest")]
pub(super) fn stress() {
    let used = || without_interrupts(|| ALLOCATOR.0.lock().used());
    let before = used();
    let oversized =
        Layout::from_size_align(HEAP_TOTAL_BYTES.load(Ordering::Relaxed), 4096).unwrap();
    assert!(unsafe { ALLOCATOR.alloc(oversized) }.is_null());
    for wave in 0..32 {
        let mut blocks = [core::ptr::null_mut(); 96];
        let layout = |i: usize| {
            Layout::from_size_align(1 + (i * 4093 + wave * 127) % 8192, 1 << (i % 13)).unwrap()
        };
        for (i, block) in blocks.iter_mut().enumerate() {
            *block = unsafe { ALLOCATOR.alloc(layout(i)) };
            assert!(!block.is_null());
            assert_eq!(*block as usize % layout(i).align(), 0);
            unsafe { block.write_bytes(i as u8, layout(i).size()) };
        }
        for i in (0..96).map(|n| (n * 37) % 96) {
            unsafe {
                let bytes = core::slice::from_raw_parts(blocks[i], layout(i).size());
                assert!(bytes.iter().all(|&b| b == i as u8));
                ALLOCATOR.dealloc(blocks[i], layout(i));
            }
        }
        assert_eq!(before, used());
    }
}

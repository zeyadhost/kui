//! Shared kernel heap. Platform code chooses and reserves the boot
//! extent. Every access to the shared lock obeys the platform IRQ discipline.

use core::alloc::{GlobalAlloc, Layout};
use linked_list_allocator::LockedHeap;

use crate::arch::without_interrupts;

pub const ALIGNMENT: usize = 4096;

pub const fn align_down(value: usize) -> usize {
    value & !(ALIGNMENT - 1)
}

struct KernelHeap(LockedHeap);

// SAFETY: LockedHeap synchronizes across cores. Local interrupt exclusion
// prevents an allocating syscall from preempting the lock holder.
unsafe impl GlobalAlloc for KernelHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        without_interrupts(|| unsafe { self.0.alloc(layout) })
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        without_interrupts(|| unsafe { self.0.dealloc(ptr, layout) })
    }
}

#[global_allocator]
static ALLOCATOR: KernelHeap = KernelHeap(LockedHeap::empty());

/// # Safety
/// Call once before allocation. The entire range must stay writable and
/// exclusively reserved for the heap for the remaining kernel lifetime.
pub unsafe fn init(base: *mut u8, size: usize) {
    without_interrupts(|| unsafe { ALLOCATOR.0.lock().init(base, size) });
}

/// Current usage and usable capacity in bytes, sampled under the same lock.
pub fn stats_bytes() -> (usize, usize) {
    without_interrupts(|| {
        let guard = ALLOCATOR.0.lock();
        (guard.used(), guard.size())
    })
}

#[cfg(feature = "selftest")]
pub fn stress() {
    let before = stats_bytes();
    let oversized = Layout::from_size_align(before.1, ALIGNMENT).unwrap();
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
        assert_eq!(before, stats_bytes());
    }
}

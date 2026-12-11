//! 4 KiB physical page-frame allocator for DMA buffers, page tables, and Ring-3 user pages.

use limine::memory_map::EntryType;
use limine::response::MemoryMapResponse;
use spin::Mutex;

pub const PAGE_SIZE: usize = 4096;
const MAX_FRAMES: usize = 32768; // Up to 128 MiB of tracked physical DMA / user frames

struct FramePool {
    base_phys: u64,
    total_frames: usize,
    used_frames: usize,
    bitmap: [u64; MAX_FRAMES / 64],
}

impl FramePool {
    const fn new() -> Self {
        Self {
            base_phys: 0,
            total_frames: 0,
            used_frames: 0,
            bitmap: [0; MAX_FRAMES / 64],
        }
    }

    fn is_used(&self, idx: usize) -> bool {
        (self.bitmap[idx / 64] & (1u64 << (idx % 64))) != 0
    }

    fn set_used(&mut self, idx: usize) {
        self.bitmap[idx / 64] |= 1u64 << (idx % 64);
    }

    fn clear_used(&mut self, idx: usize) {
        self.bitmap[idx / 64] &= !(1u64 << (idx % 64));
    }

    fn alloc_contiguous(&mut self, count: usize) -> Option<u64> {
        if count == 0 || count > self.total_frames {
            return None;
        }
        let mut run = 0usize;
        let mut start = 0usize;
        for i in 0..self.total_frames {
            if !self.is_used(i) {
                if run == 0 {
                    start = i;
                }
                run += 1;
                if run == count {
                    for j in start..start + count {
                        self.set_used(j);
                    }
                    self.used_frames += count;
                    let phys = self.base_phys + (start as u64) * (PAGE_SIZE as u64);
                    // Zero newly allocated frames via HHDM
                    unsafe {
                        core::ptr::write_bytes(
                            super::phys_to_virt(phys),
                            0,
                            count * PAGE_SIZE,
                        );
                    }
                    return Some(phys);
                }
            } else {
                run = 0;
            }
        }
        None
    }

    fn free_contiguous(&mut self, phys: u64, count: usize) {
        if phys < self.base_phys || count == 0 {
            return;
        }
        let start = ((phys - self.base_phys) / PAGE_SIZE as u64) as usize;
        if start + count > self.total_frames {
            return;
        }
        for i in start..start + count {
            if self.is_used(i) {
                self.clear_used(i);
                self.used_frames = self.used_frames.saturating_sub(1);
            }
        }
    }
}

static POOL: Mutex<FramePool> = Mutex::new(FramePool::new());

pub fn init(memmap: &MemoryMapResponse, heap_start: u64, heap_end: u64) {
    let mut best_base: u64 = 0;
    let mut best_len: u64 = 0;

    for entry in memmap.entries() {
        if entry.entry_type != EntryType::USABLE {
            continue;
        }
        let e_start = entry.base;
        let e_end = entry.base.saturating_add(entry.length);

        // If this entry overlaps the heap, take the tail after heap_end
        let (cand_start, cand_end) = if e_start <= heap_start && e_end >= heap_end {
            (heap_end, e_end)
        } else if e_end <= heap_start || e_start >= heap_end {
            (e_start, e_end)
        } else {
            continue;
        };

        let aligned_start = (cand_start + 4095) & !4095;
        if cand_end > aligned_start {
            let len = cand_end - aligned_start;
            if len > best_len {
                best_base = aligned_start;
                best_len = len;
            }
        }
    }

    let frames = ((best_len as usize) / PAGE_SIZE).min(MAX_FRAMES);
    let mut pool = POOL.lock();
    pool.base_phys = best_base;
    pool.total_frames = frames;
    pool.used_frames = 0;
}

pub fn alloc_frame() -> Option<u64> {
    crate::arch::gdt_idt::without_interrupts(|| POOL.lock().alloc_contiguous(1))
}

pub fn alloc_contiguous(pages: usize) -> Option<u64> {
    crate::arch::gdt_idt::without_interrupts(|| POOL.lock().alloc_contiguous(pages))
}

#[allow(dead_code)]
pub fn free_contiguous(phys: u64, pages: usize) {
    crate::arch::gdt_idt::without_interrupts(|| POOL.lock().free_contiguous(phys, pages));
}

#[allow(dead_code)]
pub fn stats() -> (usize, usize) {
    crate::arch::gdt_idt::without_interrupts(|| {
        let p = POOL.lock();
        (p.used_frames, p.total_frames)
    })
}

//! Linux private and shared anonymous memory. Bounded arena above the ELF and stack.
//! No heap allocation or unbounded address search in the syscall handler.
use super::user::{UserImage, PAGE_SIZE};
use crate::home;
use crate::mm::paging;
use core::sync::atomic::Ordering;

const BASE: u64 = 1 << 32;
const PAGES: u64 = 65536;
const END: u64 = BASE + PAGES * PAGE_SIZE;
const EINVAL: u64 = (-22i64) as u64;
const ENOMEM: u64 = (-12i64) as u64;

impl UserImage {
    fn free_mmap(&self, count: u64) -> Option<u64> {
        let hint = self.mmap_hint().load(Ordering::Relaxed).min(PAGES - 1);
        for (lo, hi) in [(hint, PAGES), (0, hint)] {
            let mut free = 0;
            for i in lo..hi {
                if paging::occupied(self.cr3(), BASE + i * PAGE_SIZE) {
                    free = 0;
                    continue;
                }
                free += 1;
                if free == count {
                    let first = i + 1 - count;
                    self.mmap_hint().store((first + count) % PAGES, Ordering::Relaxed);
                    return Some(BASE + first * PAGE_SIZE);
                }
            }
        }
        None
    }

    fn mmap_address(&self, addr: u64, count: u64, fixed: bool) -> Option<u64> {
        if fixed {
            if addr % PAGE_SIZE != 0 || !(BASE..END).contains(&addr) || count > (END - addr) / PAGE_SIZE {
                return None;
            }
            Some(addr)
        } else {
            self.free_mmap(count)
        }
    }

    pub(super) fn mmap(&self, addr: u64, length: u64, prot: u64, flags: u64, offset: u64) -> u64 {
        let fixed = flags & 0x10 != 0;
        let kind = flags & 3;
        if length == 0 || flags & 0x20 == 0 || !matches!(kind, 1 | 2) || flags & !0x33 != 0 || prot > 7 || offset != 0 {
            return EINVAL;
        }
        let count = length.div_ceil(PAGE_SIZE);
        if count > PAGES {
            return ENOMEM;
        }
        let Some(start) = self.mmap_address(addr, count, fixed) else {
            return EINVAL;
        };
        if fixed {
            self.release_pages(start, count);
        }
        for n in 0..count {
            if paging::map_anonymous(self.cr3(), start + n * PAGE_SIZE, prot, kind == 1).is_none() {
                self.release_pages(start, n);
                return ENOMEM;
            }
        }
        start
    }

    // File-backed mappings are materialized eagerly. MAP_PRIVATE writes are
    // already copy-on-write across fork; no guest filesystem writeback exists.
    pub(super) fn mmap_file(&self, addr: u64, length: u64, prot: u64, flags: u64, handle: &home::Handle, offset: u64) -> u64 {
        let fixed = flags & 0x10 != 0;
        let kind = flags & 3;
        if length == 0 || flags & 0x20 != 0 || !matches!(kind, 1 | 2) || flags & !0x33 != 0 || prot > 7 || offset % PAGE_SIZE != 0 {
            return EINVAL;
        }
        let count = length.div_ceil(PAGE_SIZE);
        if count > PAGES {
            return ENOMEM;
        }
        let Some(start) = self.mmap_address(addr, count, fixed) else {
            return EINVAL;
        };
        if fixed {
            self.release_pages(start, count);
        }
        for n in 0..count {
            if self.space.map_eager(start + n * PAGE_SIZE, true, prot & 4 != 0).is_none() {
                self.release_pages(start, n);
                return ENOMEM;
            }
        }
        let saved = handle.offset.swap(offset, core::sync::atomic::Ordering::Relaxed);
        let mut done = 0u64;
        let mut failed = None;
        while done < length {
            let amount = ((length - done) as usize).min(16384);
            let mut data = alloc::vec![0; amount];
            let read = home::with(|fs| {
                fs.read(handle, amount, |bytes| {
                    let n = bytes.len();
                    data[..n].copy_from_slice(bytes);
                    self.copy_to_user(start + done, &data[..n]).is_some()
                })
            });
            match read {
                Ok(n) if n > 0 => done += n as u64,
                Ok(_) => break,
                Err(e) => { failed = Some(e); break; }
            }
        }
        handle.offset.store(saved, core::sync::atomic::Ordering::Relaxed);
        if let Some(e) = failed {
            self.release_pages(start, count);
            return e as u64;
        }
        if prot & 2 == 0 {
            for n in 0..count {
                paging::protect_anonymous(self.cr3(), start + n * PAGE_SIZE, prot);
            }
        }
        start
    }

    fn mapped_range(&self, addr: u64, len: u64) -> Result<core::ops::Range<u64>, u64> {
        if !(BASE..END).contains(&addr) || addr % PAGE_SIZE != 0 || len > END - addr {
            return Err(EINVAL);
        }
        let range = addr..addr + len.next_multiple_of(PAGE_SIZE);
        if range
            .clone()
            .step_by(PAGE_SIZE as usize)
            .all(|va| paging::occupied(self.cr3(), va))
        {
            Ok(range)
        } else {
            Err(ENOMEM)
        }
    }

    pub(super) fn mprotect(&self, addr: u64, len: u64, prot: u64) -> u64 {
        if prot > 3 {
            return EINVAL;
        }
        let range = match self.mapped_range(addr, len) {
            Ok(range) => range,
            Err(errno) => return errno,
        };
        for va in range.step_by(PAGE_SIZE as usize) {
            paging::protect_anonymous(self.cr3(), va, prot);
        }
        0
    }

    pub(super) fn madvise(&self, addr: u64, len: u64, advice: u64) -> u64 {
        const MADV_DONTNEED: u64 = 4;
        if advice != MADV_DONTNEED {
            return EINVAL;
        }
        let range = match self.mapped_range(addr, len) {
            Ok(range) => range,
            Err(errno) => return errno,
        };
        let pages = range.step_by(PAGE_SIZE as usize);
        if pages.clone().any(|va| paging::is_shared(self.cr3(), va)) {
            return EINVAL;
        }
        for va in pages {
            paging::discard_private(self.cr3(), va);
        }
        0
    }

    pub(super) fn munmap(&self, addr: u64, len: u64) -> u64 {
        if !(BASE..END).contains(&addr) || addr % PAGE_SIZE != 0 || len == 0 || len > END - addr {
            return EINVAL;
        }
        self.release_pages(addr, len.div_ceil(PAGE_SIZE));
        let index = (addr - BASE) / PAGE_SIZE;
        if index < self.mmap_hint().load(Ordering::Relaxed) {
            self.mmap_hint().store(index, Ordering::Relaxed);
        }
        0
    }

    fn release_pages(&self, start: u64, count: u64) {
        for n in 0..count {
            paging::remove_user_leaf(self.cr3(), start + n * PAGE_SIZE);
        }
    }
}

//! Linux private and shared anonymous memory. One PT per process above the ELF and stack.
//! No heap allocation or unbounded address search in the syscall handler.
use super::user::{UserImage, PAGE_SIZE};
use crate::mm::paging;

const BASE: u64 = 1 << 32;
const PAGES: u64 = 512;
const END: u64 = BASE + PAGES * PAGE_SIZE;
const EINVAL: u64 = (-22i64) as u64;
const ENOMEM: u64 = (-12i64) as u64;

impl UserImage {
    pub(super) fn mmap(&self, length: u64, prot: u64, flags: u64, offset: u64) -> u64 {
        // MAP_PRIVATE or MAP_SHARED, plus MAP_ANONYMOUS. Never executable.
        if length == 0 || !matches!(flags, 0x21 | 0x22) || prot > 3 || offset != 0 {
            return EINVAL;
        }
        let count = length.div_ceil(PAGE_SIZE);
        if count > PAGES {
            return ENOMEM;
        }
        let mut free = 0;
        for i in 0..PAGES {
            if paging::occupied(self.cr3(), BASE + i * PAGE_SIZE) {
                free = 0;
                continue;
            }
            free += 1;
            if free == count {
                let start = BASE + (i + 1 - count) * PAGE_SIZE;
                for n in 0..count {
                    if paging::map_anonymous(self.cr3(), start + n * PAGE_SIZE, prot, flags == 0x21)
                        .is_none()
                    {
                        self.release_pages(start, n);
                        return ENOMEM;
                    }
                }
                return start;
            }
        }
        ENOMEM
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
        0
    }

    fn release_pages(&self, start: u64, count: u64) {
        for n in 0..count {
            paging::remove_user_leaf(self.cr3(), start + n * PAGE_SIZE);
        }
    }
}

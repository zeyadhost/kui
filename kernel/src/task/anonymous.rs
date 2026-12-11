//! Linux private anonymous memory. One PT per process above the ELF and stack.
//! No heap allocation or unbounded address search in the syscall handler.
use super::user::{UserImage, PAGE_SIZE};
use crate::mm::{paging, pmm};

const BASE: u64 = 1 << 32;
const PAGES: u64 = 512;
const END: u64 = BASE + PAGES * PAGE_SIZE;
const EINVAL: u64 = (-22i64) as u64;
const ENOMEM: u64 = (-12i64) as u64;

impl UserImage {
    pub(super) fn mmap(&self, length: u64, prot: u64, flags: u64, offset: u64) -> u64 {
        // MAP_PRIVATE | MAP_ANONYMOUS, PROT_READ with optional PROT_WRITE.
        if length == 0 || flags != 0x22 || !matches!(prot, 1 | 3) || offset != 0 {
            return EINVAL;
        }
        let count = length.div_ceil(PAGE_SIZE);
        if count > PAGES {
            return ENOMEM;
        }
        let mut free = 0;
        for i in 0..PAGES {
            if self.space.translate_user(BASE + i * PAGE_SIZE).is_some() {
                free = 0;
                continue;
            }
            free += 1;
            if free == count {
                let start = BASE + (i + 1 - count) * PAGE_SIZE;
                for n in 0..count {
                    if self
                        .space
                        .map_fresh(start + n * PAGE_SIZE, prot == 3, false)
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

    pub(super) fn munmap(&self, addr: u64, len: u64) -> u64 {
        if !(BASE..END).contains(&addr) || addr % PAGE_SIZE != 0 || len == 0 || len > END - addr {
            return EINVAL;
        }
        self.release_pages(addr, len.div_ceil(PAGE_SIZE));
        0
    }

    fn release_pages(&self, start: u64, count: u64) {
        for n in 0..count {
            if let Some(phys) = paging::remove_user_leaf(self.cr3(), start + n * PAGE_SIZE) {
                pmm::free_contiguous(phys, 1);
            }
        }
    }
}

//! Static PPC64 ELFv2 images. Only the mapped pages are accessible to a process.
use alloc::vec::Vec;

pub const BASE: usize = 0x1000_0000;
pub const PAGE: usize = 4096;
const PAGES: usize = 256;
const STACK_PAGES: usize = 16;
const STACK: usize = PAGES - STACK_PAGES;
pub const STACK_START: usize = BASE + STACK * PAGE;
pub const SP: usize = STACK_START + STACK_PAGES * PAGE - 64;
pub const WRITE: u8 = 2;
pub const EXEC: u8 = 1;

#[repr(C, align(4096))]
struct Page([u8; PAGE]);

pub struct Image {
    pub entry: usize,
    pub flags: [u8; PAGES],
    pages: Vec<Page>,
}

#[derive(Debug, PartialEq)]
pub enum Error {
    Invalid,
    NoMemory,
}

impl Image {
    pub fn load(elf: &[u8]) -> Result<Self, Error> {
        use Error::Invalid;
        let number = |at: usize, n: usize| -> Result<usize, Error> {
            let bytes = elf.get(at..at + n).ok_or(Invalid)?;
            Ok(bytes.iter().fold(0, |v, &byte| v << 8 | byte as usize))
        };
        if !elf.starts_with(b"\x7fELF\x02\x02\x01")
            || number(16, 2)? != 2
            || number(18, 2)? != 21
            || number(20, 4)? != 1
            || number(48, 4)? != 2
            || number(52, 2)? != 64
            || number(54, 2)? != 56
        {
            return Err(Invalid);
        }
        let entry = number(24, 8)?;
        let ph = number(32, 8)?;
        let count = number(56, 2)?;
        if !(1..=16).contains(&count)
            || ph < 64
            || ph.checked_add(count * 56).ok_or(Invalid)? > elf.len()
            || entry % 4 != 0
        {
            return Err(Invalid);
        }
        let mut flags = [0; PAGES];
        flags[STACK..].fill(6);
        let mut executable = false;
        let mut copies = Vec::new();
        for i in 0..count {
            let at = ph + i * 56;
            match number(at, 4)? {
                0 | 4 | 6 => continue, // NULL, NOTE, PHDR
                1 => (),
                _ => return Err(Invalid),
            }
            let mode = number(at + 4, 4)?;
            let offset = number(at + 8, 8)?;
            let addr = number(at + 16, 8)?;
            let file = number(at + 32, 8)?;
            let size = number(at + 40, 8)?;
            let align = number(at + 48, 8)?;
            let start = addr.checked_sub(BASE).ok_or(Invalid)?;
            let end = start.checked_add(size).ok_or(Invalid)?;
            if !matches!(mode, 4..=6)
                || size == 0
                || file > size
                || end > (STACK - 1) * PAGE
                || (align > 1 && (!align.is_power_of_two() || addr % align != offset % align))
            {
                return Err(Invalid);
            }
            let bytes = elf
                .get(offset..offset.checked_add(file).ok_or(Invalid)?)
                .ok_or(Invalid)?;
            let region = &mut flags[start / PAGE..end.div_ceil(PAGE)];
            if region.iter().any(|&f| f != 0) {
                return Err(Invalid);
            }
            region.fill(mode as u8);
            executable |=
                mode == 5 && entry >= addr && entry <= addr + file && addr + file - entry >= 4;
            copies.push((start, bytes));
        }
        if !executable {
            return Err(Invalid);
        }
        let mut pages = Vec::<Page>::new();
        pages
            .try_reserve_exact(PAGES)
            .map_err(|_| Error::NoMemory)?;
        // Page contains only bytes. Zero the allocation, including BSS and
        // slack in partially loaded pages, before exposing any of it.
        unsafe {
            pages.as_mut_ptr().write_bytes(0, PAGES);
            pages.set_len(PAGES);
        }
        let mut image = Self {
            entry,
            flags,
            pages,
        };
        for (start, bytes) in copies {
            image.memory()[start..start + bytes.len()].copy_from_slice(bytes);
        }
        Ok(image)
    }

    pub fn memory(&mut self) -> &mut [u8] {
        // Page has no padding, and the slice borrows the entire allocation.
        unsafe { core::slice::from_raw_parts_mut(self.pages.as_mut_ptr().cast(), PAGES * PAGE) }
    }

    // Stop at the first NUL even if the following page is unmapped.
    pub fn c_string(&mut self, addr: usize, max: usize) -> Result<&str, i64> {
        let mut offset = 0;
        while offset <= max {
            let p = addr.checked_add(offset).ok_or(-14)?;
            let n = (PAGE - p % PAGE).min(max + 1 - offset);
            if let Some(end) = self.buffer(p, n, false)?.iter().position(|b| *b == 0) {
                return core::str::from_utf8(self.buffer(addr, offset + end, false)?)
                    .map_err(|_| -22);
            }
            offset += n;
        }
        Err(-36)
    }

    pub fn buffer(&mut self, addr: usize, n: usize, write: bool) -> Result<&mut [u8], i64> {
        let start = addr.checked_sub(BASE).ok_or(-14)?;
        let end = start.checked_add(n).ok_or(-14)?;
        if end > PAGE * PAGES
            || self.flags[start / PAGE..end.div_ceil(PAGE)]
                .iter()
                .any(|&mode| mode == 0 || write && mode & WRITE == 0)
        {
            return Err(-14);
        }
        Ok(&mut self.memory()[start..end])
    }
}

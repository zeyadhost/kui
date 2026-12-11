//! Loader for the static ELF64 executable subset used by the Linux ABI.

use super::user::{AddressSpace, PAGE_SIZE, STACK};
use crate::mm::phys_to_virt;

const MAX_HEADERS: usize = 32;
const MAX_PAGES: u64 = 256;

fn u16_at(input: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        input.get(offset..)?.get(..2)?.try_into().ok()?,
    ))
}

fn u32_at(input: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        input.get(offset..)?.get(..4)?.try_into().ok()?,
    ))
}

fn u64_at(input: &[u8], offset: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        input.get(offset..)?.get(..8)?.try_into().ok()?,
    ))
}

pub(super) fn load_elf(space: &AddressSpace, input: &[u8]) -> Option<(u64, u64)> {
    if !input.starts_with(b"\x7fELF\x02\x01\x01")
        || u16_at(input, 16)? != 2
        || u16_at(input, 18)? != 62
        || u32_at(input, 20)? != 1
        || u16_at(input, 52)? != 64
        || u16_at(input, 54)? != 56
    {
        return None;
    }
    let entry = u64_at(input, 24)?;
    let headers = usize::try_from(u64_at(input, 32)?).ok()?;
    let count = usize::from(u16_at(input, 56)?);
    if !(1..=MAX_HEADERS).contains(&count) {
        return None;
    }
    let headers = input.get(headers..)?.get(..count * 56)?;
    let mut valid_entry = false;
    let mut pages = 0;
    for header in headers.chunks_exact(56) {
        match u32_at(header, 0)? {
            2 | 3 => return None, // PT_DYNAMIC or PT_INTERP.
            1 => {}
            _ => continue,
        }
        let flags = u32_at(header, 4)?;
        let executable = flags & 1 != 0;
        let writable = flags & 2 != 0;
        let offset = usize::try_from(u64_at(header, 8)?).ok()?;
        let address = u64_at(header, 16)?;
        let file_len = usize::try_from(u64_at(header, 32)?).ok()?;
        let mem_len = u64_at(header, 40)?;
        let end = address.checked_add(mem_len)?;
        if writable && executable || file_len as u64 > mem_len || address < 0x10000 || end > STACK {
            return None;
        }
        let file = input.get(offset..)?.get(..file_len)?;
        if mem_len == 0 {
            continue;
        }
        let start_page = address & !(PAGE_SIZE - 1);
        let end_page = end.next_multiple_of(PAGE_SIZE);
        pages += (end_page - start_page) / PAGE_SIZE;
        if pages > MAX_PAGES {
            return None;
        }
        valid_entry |= executable && (address..address + file_len as u64).contains(&entry);
        for va in (start_page..end_page).step_by(PAGE_SIZE as usize) {
            // Split-page segments are outside this subset. Never replace a mapped page.
            if space.translate_user(va).is_some() {
                return None;
            }
            let phys = space.map_fresh(va, writable, executable)?;
            let start = address.max(va);
            let end = (address + file_len as u64).min(va + PAGE_SIZE);
            if start < end {
                let from = (start - address) as usize;
                let len = (end - start) as usize;
                unsafe {
                    phys_to_virt(phys + start - va)
                        .copy_from_nonoverlapping(file[from..].as_ptr(), len)
                };
            }
        }
    }
    if !valid_entry {
        return None;
    }
    let stack = space.map_fresh(STACK, true, false)?;
    // argc, argv[0], argv terminator, envp terminator, AT_PAGESZ, AT_NULL.
    let name = b"linux-demo\0";
    let name_offset = PAGE_SIZE - 32;
    let frame_offset = name_offset - 8 * 8;
    let initial = [1, STACK + name_offset, 0, 0, 6, PAGE_SIZE, 0, 0];
    unsafe {
        phys_to_virt(stack + name_offset).copy_from_nonoverlapping(name.as_ptr(), name.len());
        phys_to_virt(stack + frame_offset)
            .cast::<u64>()
            .copy_from_nonoverlapping(initial.as_ptr(), initial.len());
    }
    Some((entry, STACK + frame_offset))
}

//! ELF64 loader. Only the Ring-3 interpreter processes symbol and relocation tables.

use super::user::{AddressSpace, PAGE_SIZE, STACK};
use crate::mm::{paging, phys_to_virt};

pub(super) const MAX_ARGS: usize = 32;
const MAX_HEADERS: usize = 32;
const MAX_PAGES: u64 = 32768;
const LINUX_STACK_PAGES: u64 = 2048;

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

const MAX_OBJECTS: usize = 8;
const AT_KUI_OBJECTS: u64 = 0x6b01;

pub(super) fn load_elf(
    space: &AddressSpace,
    input: &[u8],
    argv: &[&str],
    env: &[&str],
    local_uid: Option<u32>,
) -> Option<(u64, u64)> {
    // Boot modules take precedence. Only local exec may load additional
    // dependencies, and only from the caller-readable home library tree.
    let mut names = alloc::vec![alloc::vec::Vec::<u8>::new()];
    let mut objects = [[0u64; 2]; MAX_OBJECTS + 1];
    let mut count = 1;
    let mut pages = 0;
    let mut entry = 0;
    let mut phdr = None;
    let mut i = 0;
    while i < count {
        let local;
        let file = if i == 0 {
            input
        } else if let Some(asset) = crate::boot_asset(&names[i]) {
            asset
        } else {
            let uid = local_uid?;
            let name = core::str::from_utf8(&names[i]).ok()?;
            local = crate::home::with(|fs| {
                let path = fs.walk("/home/lib", name, uid, true)?;
                if !path.starts_with("/home/lib/") {
                    return Err(-13);
                }
                fs.bytes(&path, uid, false)
            })
            .ok()?;
            &local
        };
        let bias = match (i, u16_at(file, 16)?) {
            (0, 2) => 0,
            (0, 3) => 0x1000_0000,
            (_, 3) => 0x2000_0000 + i as u64 * 0x0100_0000,
            _ => return None,
        };
        let obj = map_image(space, file, bias, i != 0, &mut pages)?;
        if i == 0 {
            entry = obj.entry;
            // AT_PHDR must refer to the mapped executable, never the kernel
            // buffer used to parse it. Static musl locates PT_TLS through it.
            let off = u64_at(file, 32)?;
            for h in obj.headers.chunks_exact(56) {
                if u32_at(h, 0)? != 1 {
                    continue;
                }
                let Some(delta) = off.checked_sub(u64_at(h, 8)?) else {
                    continue;
                };
                if delta.checked_add(obj.headers.len() as u64)? <= u64_at(h, 32)? {
                    phdr = Some((
                        u64_at(h, 16)?.checked_add(bias)?.checked_add(delta)?,
                        obj.headers.len() as u64 / 56,
                    ));
                    break;
                }
            }
            if !obj.interp && obj.dynamic.is_none() {
                return Some((entry, linux_stack(space, argv, env, entry, phdr, &[])?));
            }
        }
        if obj.interp != (i == 0) {
            return None;
        }
        let (address, table) = obj.dynamic?;
        objects[i] = [bias, address.checked_add(bias)?];
        let mut strings = None;
        let mut length = None;
        let mut end = None;
        if table.len() > 512 * 16 {
            return None;
        }
        for (n, d) in table.chunks_exact(16).enumerate() {
            match u64_at(d, 0)? {
                0 => {
                    end = Some(n * 16);
                    break;
                }
                5 => strings = Some(u64_at(d, 8)?),
                10 => length = Some(u64_at(d, 8)?),
                _ => {}
            }
        }
        let strings = obj.file_range(file, strings?, length?)?;
        for d in table[..end?].chunks_exact(16) {
            if u64_at(d, 0)? != 1 {
                continue;
            }
            let strtab = strings.get(u64_at(d, 8)? as usize..)?;
            let len = strtab.iter().take(128).position(|&b| b == 0)?;
            let name = &strtab[..len];
            let soname = core::str::from_utf8(name).ok()?;
            let (stem, suffix) = soname.rsplit_once(".so")?;
            if stem.is_empty()
                || (!suffix.is_empty()
                    && !suffix
                        .strip_prefix('.')?
                        .split('.')
                        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())))
                || !name
                    .iter()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
            {
                return None;
            }
            if !names.iter().any(|s| s == name) {
                if count >= MAX_OBJECTS {
                    return None;
                }
                names.push(name.to_vec());
                count += 1;
            }
        }
        i += 1;
    }
    let interpreter = crate::boot_asset(b"ld-kui.so")?;
    if u16_at(interpreter, 16)? != 2 {
        return None;
    }
    let ld = map_image(space, interpreter, 0, false, &mut pages)?;
    if ld.interp || ld.dynamic.is_some() {
        return None;
    }
    Some((
        ld.entry,
        linux_stack(space, argv, env, entry, phdr, &objects[..=count])?,
    ))
}

struct Image<'a> {
    entry: u64,
    interp: bool,
    dynamic: Option<(u64, &'a [u8])>,
    headers: &'a [u8],
}

impl Image<'_> {
    fn file_range<'a>(&self, file: &'a [u8], address: u64, length: u64) -> Option<&'a [u8]> {
        for h in self.headers.chunks_exact(56) {
            if u32_at(h, 0)? != 1 {
                continue;
            }
            let Some(delta) = address.checked_sub(u64_at(h, 16)?) else {
                continue;
            };
            if delta.checked_add(length)? <= u64_at(h, 32)? {
                let off = u64_at(h, 8)?.checked_add(delta)?;
                return file.get(off as usize..)?.get(..length as usize);
            }
        }
        None
    }
}

fn map_image<'a>(
    space: &AddressSpace,
    input: &'a [u8],
    bias: u64,
    library: bool,
    pages: &mut u64,
) -> Option<Image<'a>> {
    if !input.starts_with(b"\x7fELF\x02\x01\x01")
        || u16_at(input, 18)? != 62
        || u32_at(input, 20)? != 1
        || u16_at(input, 52)? != 64
        || u16_at(input, 54)? != 56
    {
        return None;
    }
    let entry = u64_at(input, 24)?.checked_add(bias)?;
    let headers = usize::try_from(u64_at(input, 32)?).ok()?;
    let count = usize::from(u16_at(input, 56)?);
    if !(1..=MAX_HEADERS).contains(&count) {
        return None;
    }
    let headers = input.get(headers..)?.get(..count * 56)?;
    let mut valid_entry = library;
    let mut obj = Image {
        entry,
        interp: false,
        dynamic: None,
        headers,
    };
    for header in headers.chunks_exact(56) {
        match u32_at(header, 0)? {
            2 => {
                if obj.dynamic.is_some() {
                    return None;
                }
                let addr = u64_at(header, 16)?;
                let table = obj.file_range(input, addr, u64_at(header, 32)?)?;
                obj.dynamic = Some((addr, table));
                continue;
            }
            3 => {
                let path = input
                    .get(u64_at(header, 8)? as usize..)?
                    .get(..u64_at(header, 32)? as usize)?;
                if obj.interp || path != b"/lib/ld-kui.so\0" {
                    return None;
                }
                obj.interp = true;
                continue;
            }
            1 => {}
            _ => continue,
        }
        let flags = u32_at(header, 4)?;
        let executable = flags & 1 != 0;
        let writable = flags & 2 != 0;
        let offset = usize::try_from(u64_at(header, 8)?).ok()?;
        let address = u64_at(header, 16)?.checked_add(bias)?;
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
        *pages += (end_page - start_page) / PAGE_SIZE;
        if *pages > MAX_PAGES {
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
    Some(obj)
}

fn linux_stack(
    space: &AddressSpace,
    argv: &[&str],
    env: &[&str],
    entry: u64,
    phdr: Option<(u64, u64)>,
    objects: &[[u64; 2]],
) -> Option<u64> {
    if !(1..=MAX_ARGS).contains(&argv.len()) || env.len() > MAX_ARGS {
        return None;
    }
    // Reserve an 8 MiB lazily materialized main stack. Only the top page is
    // eager because it carries argv/env and the initial auxiliary vector.
    for page in 1..LINUX_STACK_PAGES {
        paging::map_anonymous(space.cr3(), STACK - page * PAGE_SIZE, 3, false)?;
    }
    let stack = space.map_fresh(STACK, true, false)?;
    let mut frame = [0; 1 + MAX_ARGS * 2 + 20];
    let mut offset = PAGE_SIZE;
    frame[0] = argv.len() as u64;
    for (start, strings) in [(argv.len() + 2, env), (1, argv)] {
        for (index, arg) in strings.iter().enumerate().rev() {
            if arg.len() > 255 || arg.as_bytes().contains(&0) {
                return None;
            }
            offset = offset.checked_sub(arg.len() as u64 + 1)?;
            // Fresh frames are zeroed, so each string already has its terminator.
            unsafe {
                phys_to_virt(stack + offset).copy_from_nonoverlapping(arg.as_ptr(), arg.len())
            };
            frame[start + index] = STACK + offset;
        }
    }
    let end = argv.len() + env.len() + 3;
    // Both string vectors have a zero terminator. Append auxv and AT_NULL.
    frame[end..end + 4].copy_from_slice(&[6, PAGE_SIZE, 9, entry]);
    let name = frame[1];
    frame[end + 4..end + 6].copy_from_slice(&[31, name]);
    let mut len = end + 8;
    if let Some((headers, count)) = phdr {
        frame[len - 2..len + 4].copy_from_slice(&[3, headers, 4, 56, 5, count]);
        len += 6;
    }
    if !objects.is_empty() {
        offset = offset.checked_sub(core::mem::size_of_val(objects) as u64)? & !7;
        unsafe {
            phys_to_virt(stack + offset)
                .cast::<[u64; 2]>()
                .copy_from_nonoverlapping(objects.as_ptr(), objects.len())
        };
        frame[len - 2..len].copy_from_slice(&[AT_KUI_OBJECTS, STACK + offset]);
        len += 2;
    }
    let mut random = [0; 16];
    if super::sched::fill_random(&mut random).is_ok() {
        offset = offset.checked_sub(random.len() as u64)? & !7;
        unsafe {
            phys_to_virt(stack + offset).copy_from_nonoverlapping(random.as_ptr(), random.len())
        };
        frame[len - 2..len].copy_from_slice(&[25, STACK + offset]);
        len += 2;
    }
    let frame = &frame[..len];
    let frame_offset = offset.checked_sub(core::mem::size_of_val(frame) as u64)? & !15;
    unsafe {
        phys_to_virt(stack + frame_offset)
            .cast::<u64>()
            .copy_from_nonoverlapping(frame.as_ptr(), frame.len());
    }
    Some(STACK + frame_offset)
}

#[cfg(feature = "selftest")]
pub(crate) fn check_dynamic() {
    use crate::{arch::pic_pit, mm::pmm, task};
    let probe = crate::boot_asset(b"dynamic-probe.elf").unwrap();
    let baseline = pmm::stats();
    for bad in [b"/lib/ld-kui.so", b"libkui-demo.so"] {
        let mut invalid = probe.to_vec();
        let start = probe.windows(bad.len()).position(|w| w == bad).unwrap();
        invalid[start] = b'x';
        assert!(task::run_linux(&invalid, &["bad-dep"], &[]).is_none());
        assert_eq!(pmm::stats(), baseline);
    }
    let names = ["linked-a", "linked-b"];
    for name in names {
        task::run_linux(probe, &[name, "--exec-selftest"], &[]).unwrap();
    }
    let start = pic_pit::uptime_ms();
    loop {
        let mut done = true;
        for name in names {
            let snapshot = task::linux_snapshot(name).unwrap();
            if snapshot.state == "exited" {
                assert_eq!(snapshot.exit, Some(0));
                assert_eq!(snapshot.output, "execve ok\n");
            } else {
                done = false;
            }
        }
        if done && pmm::stats() == baseline {
            break;
        }
        assert!(pic_pit::uptime_ms() - start < 8000, "linker timeout");
        unsafe { core::arch::asm!("hlt", options(nomem, nostack)) };
    }
    crate::serial_println!("KUI_TEST dynamic=ok execve=ok");
}

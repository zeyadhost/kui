//! 4-level x86_64 page table management for MMIO BAR mapping and isolated Ring-3 address spaces.

use core::arch::asm;
use core::sync::atomic::{AtomicU64, Ordering};

use super::{hhdm_offset, phys_to_virt, pmm};

pub const PTE_PRESENT: u64 = 1 << 0;
pub const PTE_WRITABLE: u64 = 1 << 1;
pub const PTE_USER: u64 = 1 << 2;
pub const PTE_PWT: u64 = 1 << 3;
pub const PTE_PCD: u64 = 1 << 4;
pub const PTE_HUGE: u64 = 1 << 7;
pub const PTE_NX: u64 = 1 << 63;
const ADDR_MASK: u64 = 0x000F_FFFF_FFFF_F000;

// Software PTE bits. LAZY reserves a nonpresent anonymous page. COW
// marks a present, read-only leaf that was originally writable.
const LAZY: u64 = 1 << 9;
const COW: u64 = 1 << 10;
const SHARED: u64 = 1 << 11;
static ZERO: AtomicU64 = AtomicU64::new(0);

static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);

pub fn init() {
    ZERO.store(pmm::alloc_frame().expect("zero page"), Ordering::Relaxed);
    KERNEL_CR3.store(current_cr3() & ADDR_MASK, Ordering::Relaxed);
}

#[inline(always)]
pub fn kernel_cr3() -> u64 {
    KERNEL_CR3.load(Ordering::Relaxed)
}

#[inline(always)]
pub fn current_cr3() -> u64 {
    let val: u64;
    unsafe {
        asm!("mov {}, cr3", out(reg) val, options(nomem, nostack));
    }
    val
}

#[inline(always)]
pub unsafe fn switch_cr3(pml4_phys: u64) {
    let target = pml4_phys & ADDR_MASK;
    if (current_cr3() & ADDR_MASK) != target {
        asm!("mov cr3, {}", in(reg) target, options(nostack));
    }
}

#[inline(always)]
unsafe fn invlpg(virt: u64) {
    asm!("invlpg [{}]", in(reg) virt, options(nostack, preserves_flags));
}

unsafe fn table_at(phys: u64) -> &'static mut [u64; 512] {
    &mut *(phys_to_virt(phys & ADDR_MASK) as *mut [u64; 512])
}

fn ensure_next_table(entry: &mut u64, user: bool) -> Option<u64> {
    if (*entry & PTE_PRESENT) != 0 {
        if (*entry & PTE_HUGE) != 0 {
            return None;
        }
        if user && (*entry & PTE_USER) == 0 {
            *entry |= PTE_USER | PTE_WRITABLE;
        }
        return Some(*entry & ADDR_MASK);
    }
    let frame = if user {
        pmm::alloc_user_frame()?
    } else {
        pmm::alloc_frame()?
    };
    let flags = PTE_PRESENT | PTE_WRITABLE | if user { PTE_USER } else { 0 };
    *entry = (frame & ADDR_MASK) | flags;
    Some(frame)
}

/// Maps a single 4 KiB page inside `pml4_phys`. Returns true if mapped (or already mapped by a huge page).
pub fn map_page(pml4_phys: u64, virt: u64, phys: u64, flags: u64) -> bool {
    let user = (flags & PTE_USER) != 0;
    let p4_i = ((virt >> 39) & 0x1FF) as usize;
    let p3_i = ((virt >> 30) & 0x1FF) as usize;
    let p2_i = ((virt >> 21) & 0x1FF) as usize;
    let p1_i = ((virt >> 12) & 0x1FF) as usize;

    unsafe {
        let p4 = table_at(pml4_phys);
        let Some(p3_phys) = ensure_next_table(&mut p4[p4_i], user) else {
            return false;
        };
        let p3 = table_at(p3_phys);
        if (p3[p3_i] & PTE_PRESENT) != 0 && (p3[p3_i] & PTE_HUGE) != 0 {
            // Already covered by a 1 GiB huge page (common in Limine HHDM)
            return true;
        }
        let Some(p2_phys) = ensure_next_table(&mut p3[p3_i], user) else {
            return false;
        };
        let p2 = table_at(p2_phys);
        if (p2[p2_i] & PTE_PRESENT) != 0 && (p2[p2_i] & PTE_HUGE) != 0 {
            // Already covered by a 2 MiB huge page (common in Limine HHDM)
            return true;
        }
        let Some(p1_phys) = ensure_next_table(&mut p2[p2_i], user) else {
            return false;
        };
        let p1 = table_at(p1_phys);
        p1[p1_i] = (phys & ADDR_MASK) | (flags | PTE_PRESENT);
        if (current_cr3() & ADDR_MASK) == (pml4_phys & ADDR_MASK) {
            invlpg(virt);
        }
        true
    }
}

/// Maps a physical MMIO region (e.g., e1000, xHCI, LAPIC BAR) into the kernel HHDM window
/// with uncacheable flags (PWT | PCD) and returns its virtual base address.
pub fn map_mmio(phys_base: u64, size: usize) -> u64 {
    map_mmio_pages(phys_base, size).0
}

pub fn try_map_mmio(phys_base: u64, size: usize) -> Option<u64> {
    let (base, mapped) = map_mmio_pages(phys_base, size);
    mapped.then_some(base)
}

// Track failures for fallible probes while retaining best-effort mappings
// for the original callers.
fn map_mmio_pages(phys_base: u64, size: usize) -> (u64, bool) {
    let mut mapped = true;
    let aligned_phys = phys_base & !0xFFF;
    let offset = phys_base & 0xFFF;
    let total = size + offset as usize;
    let pages = (total + 4095) / 4096;
    let hhdm = hhdm_offset();
    let kcr3 = kernel_cr3();
    let flags = PTE_PRESENT | PTE_WRITABLE | PTE_PWT | PTE_PCD;

    for i in 0..pages {
        let p = aligned_phys + (i as u64) * 4096;
        let v = hhdm.wrapping_add(p);
        mapped &= map_page(kcr3, v, p, flags);
    }
    (hhdm.wrapping_add(phys_base), mapped)
}

/// Creates a brand-new 4-level PML4 for a Ring-3 process, cloning kernel higher-half mappings
/// (entries 256..512) while keeping lower-half user memory (entries 0..256) completely isolated.
pub fn create_user_address_space() -> Option<u64> {
    let new_pml4 = pmm::alloc_user_frame()?;
    let kcr3 = kernel_cr3();
    unsafe {
        let dst = table_at(new_pml4);
        let src = table_at(kcr3);
        for i in 256..512 {
            dst[i] = src[i];
        }
    }
    Some(new_pml4)
}

/// Maps a 4 KiB Ring-3 user page into `pml4_phys`.
pub fn map_user_page(
    pml4_phys: u64,
    virt: u64,
    phys: u64,
    writable: bool,
    executable: bool,
) -> bool {
    let mut flags = PTE_PRESENT | PTE_USER;
    if writable {
        flags |= PTE_WRITABLE;
    }
    if !executable {
        flags |= PTE_NX;
    }
    map_page(pml4_phys, virt, phys, flags)
}

// User mappings are mutated while the scheduler serializes the address
// space. Only the active CPU can have live translations for that space.
fn user_leaf(root: u64, va: u64, create: bool) -> Option<*mut u64> {
    if va >= 1 << 47 || root == kernel_cr3() {
        return None;
    }
    let mut table = root;
    for shift in [39, 30, 21] {
        let entry = unsafe { &mut table_at(table)[((va >> shift) & 511) as usize] };
        if create && *entry == 0 {
            ensure_next_table(entry, true)?;
        }
        let required = PTE_PRESENT | PTE_USER | PTE_WRITABLE;
        if *entry & (required | PTE_HUGE) != required {
            return None;
        }
        table = *entry & ADDR_MASK;
    }
    Some(unsafe {
        phys_to_virt(table)
            .cast::<u64>()
            .add(((va >> 12) & 511) as usize)
    })
}

fn install(root: u64, va: u64, leaf: *mut u64, value: u64) {
    unsafe {
        leaf.write_volatile(value);
        if current_cr3() & ADDR_MASK == root {
            invlpg(va);
        }
    }
}

pub(crate) fn occupied(root: u64, va: u64) -> bool {
    user_leaf(root, va, false).is_some_and(|p| unsafe { p.read_volatile() != 0 })
}

pub(crate) fn map_anonymous(root: u64, va: u64, prot: u64, shared: bool) -> Option<()> {
    let leaf = user_leaf(root, va, true)?;
    if unsafe { leaf.read_volatile() } != 0 {
        return None;
    }
    let flags = PTE_NX
        | if prot == 0 { 0 } else { PTE_USER }
        | if prot & 2 != 0 { PTE_WRITABLE } else { 0 };
    // Shared mappings need a backing object before the first fork, including
    // when neither side has touched the mapping yet.
    let value = if shared {
        pmm::alloc_user_frame()? | PTE_PRESENT | SHARED
    } else {
        LAZY
    };
    install(root, va, leaf, flags | value);
    Some(())
}

pub(crate) fn is_shared(root: u64, va: u64) -> bool {
    user_leaf(root, va, false).is_some_and(|p| unsafe { p.read_volatile() & SHARED != 0 })
}

// Only for mapped anonymous addresses, after validating the whole range.
// PROT_NONE keeps the backing object but clears the leaf U/S bit. Both
// hardware and kernel user copies then deny access.
pub(crate) fn protect_anonymous(root: u64, va: u64, prot: u64) {
    let leaf = user_leaf(root, va, false).unwrap();
    let mut value = unsafe { leaf.read_volatile() } & !(PTE_USER | PTE_WRITABLE | COW);
    if prot != 0 {
        value |= PTE_USER;
    }
    if prot & 2 != 0 {
        // A read-only private page may have been inherited across fork.
        // Re-enable writes via COW even if its original mapping was read-only.
        value |= if value & (SHARED | LAZY) != 0 {
            PTE_WRITABLE
        } else {
            COW
        };
    }
    install(root, va, leaf, value);
}

pub(crate) fn discard_private(root: u64, va: u64) {
    let leaf = user_leaf(root, va, false).unwrap();
    let old = unsafe { leaf.read_volatile() };
    let write = if old & (PTE_WRITABLE | COW) != 0 {
        PTE_WRITABLE
    } else {
        0
    };
    install(root, va, leaf, LAZY | PTE_NX | (old & PTE_USER) | write);
    release_leaf(old);
}

fn release_leaf(value: u64) {
    let page = value & ADDR_MASK;
    if value & PTE_PRESENT != 0 && page != ZERO.load(Ordering::Relaxed) {
        pmm::free_contiguous(page, 1);
    }
}

pub(crate) fn remove_user_leaf(root: u64, va: u64) {
    if let Some(leaf) = user_leaf(root, va, false) {
        let value = unsafe { leaf.read_volatile() };
        install(root, va, leaf, 0);
        release_leaf(value);
    }
}

// All kernel copies through the direct map must break COW before writing,
// exactly as a user-mode write fault would.
fn materialize(root: u64, va: u64, leaf: *mut u64, value: u64, write: bool) -> Option<u64> {
    let zero = ZERO.load(Ordering::Relaxed);
    let new = if value & LAZY != 0 {
        if write {
            if value & PTE_WRITABLE == 0 {
                return None;
            }
            (value & !LAZY) | PTE_PRESENT | pmm::alloc_user_frame()?
        } else {
            let cow = if value & PTE_WRITABLE != 0 { COW } else { 0 };
            (value & !(LAZY | PTE_WRITABLE)) | PTE_PRESENT | zero | cow
        }
    } else if write && value & (PTE_PRESENT | COW) == (PTE_PRESENT | COW) {
        let old = value & ADDR_MASK;
        let page = if old != zero && pmm::exclusive(old) {
            old
        } else {
            let fresh = pmm::alloc_user_frame()?;
            if old != zero {
                unsafe { phys_to_virt(fresh).copy_from_nonoverlapping(phys_to_virt(old), 4096) };
            }
            fresh
        };
        (value & !(ADDR_MASK | COW)) | page | PTE_WRITABLE
    } else {
        return None;
    };
    install(root, va, leaf, new);
    if new & ADDR_MASK != value & ADDR_MASK {
        release_leaf(value);
    }
    Some(new)
}

pub(crate) fn translate_user(root: u64, va: u64, write: bool) -> Option<u64> {
    let leaf = user_leaf(root, va, false)?;
    let mut value = unsafe { leaf.read_volatile() };
    if value & PTE_USER == 0 {
        return None;
    }
    if value & PTE_PRESENT == 0 || write && value & PTE_WRITABLE == 0 {
        value = materialize(root, va, leaf, value, write)?;
    }
    Some((value & ADDR_MASK) | (va & 4095))
}

pub(crate) fn handle_user_fault(va: u64, error: u64) -> bool {
    // Only ordinary Ring-3 data accesses, never instruction fetches,
    // reserved-bit violations, protection keys, or supervisor accesses.
    if error & !3 != 4 {
        return false;
    }
    let root = current_cr3() & ADDR_MASK;
    let Some(leaf) = user_leaf(root, va, false) else {
        return false;
    };
    let value = unsafe { leaf.read_volatile() };
    if value & PTE_USER == 0 || value & PTE_PRESENT != error & 1 {
        return false;
    }
    materialize(root, va, leaf, value, error & 2 != 0).is_some()
}

fn fork_table(src: u64, dst: u64, level: u8) -> Option<()> {
    let source = unsafe { table_at(src) };
    let target = unsafe { table_at(dst) };
    for i in 0..if level == 4 { 256 } else { 512 } {
        let mut value = source[i];
        if value == 0 {
            continue;
        }
        if level > 1 {
            let child = pmm::alloc_user_frame()?;
            target[i] = child | PTE_PRESENT | PTE_WRITABLE | PTE_USER;
            fork_table(value & ADDR_MASK, child, level - 1)?;
        } else {
            let phys = value & ADDR_MASK;
            if value & PTE_PRESENT != 0 && phys != ZERO.load(Ordering::Relaxed) {
                pmm::retain(phys)?;
                if value & (PTE_WRITABLE | SHARED) == PTE_WRITABLE {
                    value = (value & !PTE_WRITABLE) | COW;
                    source[i] = value;
                }
            }
            target[i] = value;
        }
    }
    Some(())
}

pub(crate) fn fork_user_space(src: u64) -> Option<u64> {
    let dst = create_user_address_space()?;
    let result = fork_table(src, dst, 4);
    // Partial failure can still leave valid read-only COW leaves in the
    // parent. Reload CR3 in either case so no stale writable TLB entries remain.
    if current_cr3() & ADDR_MASK == src {
        unsafe { asm!("mov cr3, {}", in(reg) src, options(nostack)) };
    }
    if result.is_none() {
        unsafe { free_user_space(dst) };
        return None;
    }
    Some(dst)
}

/// Caller owns the last reference to an inactive address space.
pub(crate) unsafe fn free_user_space(root: u64) {
    unsafe fn free_table(table: u64, level: u8) {
        let entries = table_at(table);
        for &entry in &entries[..if level == 4 { 256 } else { 512 }] {
            if entry & PTE_PRESENT != 0 {
                if level == 1 {
                    release_leaf(entry);
                } else {
                    free_table(entry & ADDR_MASK, level - 1);
                }
            }
        }
        pmm::free_contiguous(table, 1);
    }
    free_table(root, 4);
}

#[cfg(feature = "selftest")]
pub(crate) fn selftest() -> bool {
    super::allocator::stress();
    let baseline = pmm::stats();
    let root = create_user_address_space().unwrap();
    let va = 1u64 << 32;
    for i in 0..512 {
        map_anonymous(root, va + i * 4096, 3, false).unwrap();
    }
    let zero = ZERO.load(Ordering::Relaxed);
    for i in 0..511 {
        assert_eq!(translate_user(root, va + i * 4096, false), Some(zero));
    }
    // Only the four levels of page tables are resident.
    assert_eq!(pmm::stats().0, baseline.0 + 4);
    let page = translate_user(root, va, true).unwrap();
    unsafe { phys_to_virt(page).write(41) };
    // Force a failure after cloning the first PT and retaining its data.
    let other = va + (1 << 21);
    map_anonymous(root, other, 3, true).unwrap();
    let shared = translate_user(root, other, true).unwrap();
    let before = pmm::stats();
    pmm::with_user_budget(4, || assert!(fork_user_space(root).is_none()));
    assert_eq!(pmm::stats(), before);
    assert!(pmm::exclusive(page));
    let child = fork_user_space(root).unwrap();
    assert_eq!(translate_user(child, other, true), Some(shared));
    assert_eq!(translate_user(child, va, false), Some(page));
    pmm::with_user_budget(0, || {
        assert_eq!(translate_user(child, va, true), None);
        assert_eq!(translate_user(child, va, false), Some(page));
        assert_eq!(translate_user(child, va + 4096, true), None);
        let emergency = pmm::alloc_frame().unwrap();
        pmm::free_contiguous(emergency, 1);
    });
    let private = translate_user(child, va, true).unwrap();
    assert_ne!(page, private);
    unsafe {
        assert_eq!(phys_to_virt(private).read(), 41);
        phys_to_virt(private).write(42);
        assert_eq!(phys_to_virt(page).read(), 41);
        assert_eq!(phys_to_virt(zero).read(), 0);
    }
    assert_eq!(translate_user(root, va, true), Some(page));
    protect_anonymous(child, va, 0);
    assert_eq!(translate_user(child, va, false), None);
    protect_anonymous(child, va, 1);
    assert_eq!(translate_user(child, va, false), Some(private));
    assert_eq!(translate_user(child, va, true), None);
    protect_anonymous(child, va, 3);
    discard_private(child, va);
    assert_eq!(translate_user(child, va, false), Some(zero));
    assert_ne!(translate_user(child, va, true).unwrap(), zero);
    assert_eq!(unsafe { phys_to_virt(page).read() }, 41);
    let lazy = va + 511 * 4096;
    assert!(translate_user(child, lazy, true).is_some());
    assert_eq!(translate_user(root, lazy, false), Some(zero));
    unsafe {
        free_user_space(child);
        free_user_space(root);
    }
    crate::serial_println!("KUI_TEST lazy=512 cow=ok heap=3072 pressure=ok");
    pmm::stats() == baseline
}

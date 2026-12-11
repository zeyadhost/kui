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

static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);

pub fn init() {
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
    let frame = pmm::alloc_frame()?;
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
        let _ = map_page(kcr3, v, p, flags);
    }
    hhdm.wrapping_add(phys_base)
}

/// Creates a brand-new 4-level PML4 for a Ring-3 process, cloning kernel higher-half mappings
/// (entries 256..512) while keeping lower-half user memory (entries 0..256) completely isolated.
pub fn create_user_address_space() -> Option<u64> {
    let new_pml4 = pmm::alloc_frame()?;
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

/// Remove a private 4 KiB leaf in the current process. Empty intermediate
/// tables stay with the address space until exit, ready for another mapping.
pub(crate) fn remove_user_leaf(root: u64, virt: u64) -> Option<u64> {
    if virt >= 1 << 47 || virt % 4096 != 0 || root != current_cr3() & ADDR_MASK {
        return None;
    }
    let mut table = root;
    unsafe {
        for shift in [39, 30, 21, 12] {
            let entry = &mut table_at(table)[((virt >> shift) & 511) as usize];
            if *entry & (PTE_PRESENT | PTE_USER) != (PTE_PRESENT | PTE_USER)
                || (shift != 12 && *entry & PTE_HUGE != 0)
            {
                return None;
            }
            table = *entry & ADDR_MASK;
            if shift == 12 {
                *entry = 0;
                invlpg(virt);
            }
        }
    }
    Some(table)
}

//! CPU-side staging only. Pages remain pinned so a later GPU owner can never
//! observe freed storage. No bus mastering or GGTT modification occurs here.
use super::{
    firmware::GuC,
    ggtt::{encode_pte, FirmwareMapping, UNCACHED_PAT},
};
use crate::mm::{phys_to_virt, pmm};
use core::ptr;

pub struct StagedBuffers {
    pub firmware_physical: u64,
    pub firmware_pages: usize,
    pub rsa_physical: u64,
    pub scratch_physical: u64,
}

impl StagedBuffers {
    pub fn new(mapping: &FirmwareMapping, guc: &GuC<'_>) -> Option<Self> {
        let pages = mapping.image.pages();
        let firmware_physical = pmm::alloc_contiguous(pages)?;
        let rsa_physical = match pmm::alloc_frame() {
            Some(address) => address,
            None => {
                pmm::free_contiguous(firmware_physical, pages);
                return None;
            }
        };
        let scratch_physical = match pmm::alloc_frame() {
            Some(address) => address,
            None => {
                pmm::free_contiguous(rsa_physical, 1);
                pmm::free_contiguous(firmware_physical, pages);
                return None;
            }
        };
        let encodable = (0..pages)
            .all(|index| mapping.encode_page(firmware_physical, index).is_some())
            && encode_pte(rsa_physical, UNCACHED_PAT).is_some()
            && encode_pte(scratch_physical, UNCACHED_PAT).is_some();
        if !encodable {
            pmm::free_contiguous(scratch_physical, 1);
            pmm::free_contiguous(rsa_physical, 1);
            pmm::free_contiguous(firmware_physical, pages);
            return None;
        }
        unsafe {
            ptr::copy_nonoverlapping(
                guc.upload().as_ptr(),
                phys_to_virt(firmware_physical),
                guc.upload().len(),
            );
            ptr::copy_nonoverlapping(
                guc.rsa().as_ptr(),
                phys_to_virt(rsa_physical),
                guc.rsa().len(),
            );
        }
        Some(Self {
            firmware_physical,
            firmware_pages: pages,
            rsa_physical,
            scratch_physical,
        })
    }
}

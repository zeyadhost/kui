//! Pure Gen8+/Meteor Lake GGTT layout, PTE and bootstrap-address planning.
//! No PCI or MMIO access belongs in this module.

use super::firmware::{Info, RsaLocation};

pub const PAGE_BYTES: u64 = 4096;
pub const TABLE_OFFSET: u64 = 8 << 20;
pub const GUC_TOP: u64 = 0xfee0_0000;
pub const FIRMWARE_RESERVE_BYTES: u64 = (1u64 << 32) - GUC_TOP;
// Only the root GuC slice of the reserved window, never HuC or the media GT.
const GUC_SLOT_BYTES: usize = 2 << 20;
pub const UNCACHED_PAT: u8 = 2;
const ADDRESS_MASK: u64 = ((1u64 << 46) - 1) & !0xfff;
const MAX_PAT: u8 = 3;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Layout {
    pub table_bytes: u32,
    pub address_bytes: u64,
}

impl Layout {
    /// Read-only mirror of SNB_GMCH_CTRL at PCI offset 0x50 on the display function.
    pub fn from_gmch(control: u32) -> Option<Self> {
        let ggms = (control >> 6) & 3;
        if ggms == 0 {
            return None;
        }
        let table_bytes = (1u32 << ggms) << 20;
        let address_bytes = u64::from(table_bytes) / 8 * PAGE_BYTES;
        if address_bytes > (1u64 << 32) || TABLE_OFFSET + u64::from(table_bytes) > (16 << 20) {
            return None;
        }
        Some(Self {
            table_bytes,
            address_bytes,
        })
    }

    pub fn entries(&self) -> u32 {
        (self.address_bytes / PAGE_BYTES) as u32
    }

    fn firmware_region(&self, upload_bytes: usize) -> Option<Region> {
        let bytes = page_align(upload_bytes)?;
        if bytes > GUC_SLOT_BYTES || self.address_bytes <= FIRMWARE_RESERVE_BYTES {
            return None;
        }
        Region::new(self.address_bytes - FIRMWARE_RESERVE_BYTES, bytes)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Region {
    pub start: u64,
    pub bytes: usize,
}

impl Region {
    fn new(start: u64, bytes: usize) -> Option<Self> {
        if start & (PAGE_BYTES - 1) != 0 || bytes == 0 || bytes as u64 & (PAGE_BYTES - 1) != 0 {
            return None;
        }
        start.checked_add(bytes as u64)?;
        Some(Self { start, bytes })
    }

    pub fn pages(&self) -> usize {
        self.bytes / PAGE_BYTES as usize
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DmaPlan {
    pub source_ggtt: u32,
    pub destination_wopcm: u32,
    pub destination_high: u32,
    pub copy_bytes: u32,
    pub control: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FirmwareMapping {
    pub image: Region,
    pub dma: DmaPlan,
    /// Present + uncached PAT bits; OR with each aligned system-page address.
    pub pte_flags: u64,
}

impl FirmwareMapping {
    pub fn encode_page(&self, physical: u64, index: usize) -> Option<u64> {
        if index >= self.image.pages() {
            return None;
        }
        let offset = index.checked_mul(PAGE_BYTES as usize)? as u64;
        encode_pte(physical.checked_add(offset)?, UNCACHED_PAT)
    }

    pub fn new(layout: Layout, info: &Info) -> Option<Self> {
        let image = layout.firmware_region(info.upload_bytes)?;
        let source_ggtt = u32::try_from(image.start).ok()?;
        let copy_bytes = u32::try_from(info.upload_bytes).ok()?;
        // REG_MASKED_FIELD_ENABLE(UOS_MOVE | START_DMA). The upper half is
        // the write mask; the lower half starts the transfer and moves uCode.
        const FLAGS: u32 = (1 << 4) | 1;
        let pte_flags = encode_pte(0, UNCACHED_PAT)?;
        Some(Self {
            image,
            pte_flags,
            dma: DmaPlan {
                source_ggtt,
                destination_wopcm: 0x2000,
                destination_high: 7 << 16,
                copy_bytes,
                control: (FLAGS << 16) | FLAGS,
            },
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NormalAllocator {
    next: u64,
    end: u64,
}

impl NormalAllocator {
    /// `pin_bias` must be the locked GuC WOPCM size read from the hardware.
    pub fn new(layout: Layout, pin_bias: u32) -> Option<Self> {
        let next = u64::from(pin_bias);
        if next < PAGE_BYTES || next & (PAGE_BYTES - 1) != 0 {
            return None;
        }
        let firmware_start = layout.address_bytes.checked_sub(FIRMWARE_RESERVE_BYTES)?;
        let end = firmware_start.min(GUC_TOP);
        if next >= end {
            return None;
        }
        Some(Self { next, end })
    }

    pub fn allocate(&mut self, bytes: usize) -> Option<Region> {
        let bytes = page_align(bytes)?;
        let region = Region::new(self.next, bytes)?;
        let next = region.start.checked_add(region.bytes as u64)?;
        if next > self.end {
            return None;
        }
        self.next = next;
        Some(region)
    }

    pub fn next_free(&self) -> u64 {
        self.next
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BootstrapPlan {
    pub scratch: Region,
    pub rsa: Region,
    pub firmware: FirmwareMapping,
    pub next_free: u64,
}

impl BootstrapPlan {
    pub fn new(layout: Layout, pin_bias: u32, info: &Info) -> Option<Self> {
        if info.rsa_location != RsaLocation::Ggtt || info.rsa_bytes > PAGE_BYTES as usize {
            return None;
        }
        let mut allocator = NormalAllocator::new(layout, pin_bias)?;
        let scratch = allocator.allocate(PAGE_BYTES as usize)?;
        let rsa = allocator.allocate(info.rsa_bytes)?;
        let firmware = FirmwareMapping::new(layout, info)?;
        Some(Self {
            scratch,
            rsa,
            firmware,
            next_free: allocator.next_free(),
        })
    }
}

/// System-memory GGTT PTE for IP 12.70+, never local memory (bit 1 stays clear).
pub fn encode_pte(physical: u64, pat: u8) -> Option<u64> {
    if physical & !ADDRESS_MASK != 0 || pat > MAX_PAT {
        return None;
    }
    let mut pte = physical | 1;
    if pat & 1 != 0 {
        pte |= 1u64 << 52;
    }
    if pat & 2 != 0 {
        pte |= 1u64 << 53;
    }
    Some(pte)
}

pub trait EntryTable {
    fn read(&mut self, index: u32) -> Option<u64>;
    fn write(&mut self, index: u32, value: u64) -> bool;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProbeError {
    OutOfBounds,
    Unreadable,
    Changed,
    Occupied {
        present: u32,
        longest_free: u32,
        uniform: bool,
    },
    WriteFailed,
    ReadbackMismatch,
    RestoreFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProbeResult {
    pub page_offset: u32,
    pub pte: u64,
}

/// Look only inside the root GuC slot. Require room for the entire upload,
/// even though this diagnostic will only touch the first page. Firmware can
/// prefill the GGTT with a repeated scratch PTE. Never assume we own it.
fn find_run<T: EntryTable>(
    table: &mut T,
    layout: Layout,
    mapping: &FirmwareMapping,
) -> Result<(u32, u32), ProbeError> {
    let image = mapping.image;
    if layout.firmware_region(image.bytes) != Some(image)
        || layout.address_bytes != u64::from(layout.table_bytes / 8) * PAGE_BYTES
        || layout.address_bytes > 1 << 32
    {
        return Err(ProbeError::OutOfBounds);
    }
    let first = (image.start / PAGE_BYTES) as u32;
    let pages = (GUC_SLOT_BYTES as u64 / PAGE_BYTES) as u32;
    let needed = image.pages() as u32;
    let mut run = 0;
    let mut longest_free = 0;
    let mut present = 0;
    let mut first_value = 0;
    let mut uniform = true;
    for offset in 0..pages {
        let value = table.read(first + offset).ok_or(ProbeError::OutOfBounds)?;
        if value == u64::MAX {
            return Err(ProbeError::Unreadable);
        }
        if offset == 0 {
            first_value = value;
        }
        uniform &= value == first_value;
        present += (value & 1) as u32;
        if value == 0 {
            run += 1;
            if run == needed {
                return Ok((first, offset + 1 - needed));
            }
            longest_free = longest_free.max(run);
        } else {
            run = 0;
        }
    }
    Err(ProbeError::Occupied {
        present,
        longest_free,
        uniform,
    })
}

/// No operational mapping or TLB invalidation. The DMA plan remains disabled.
pub fn probe_firmware_entry<T: EntryTable>(
    table: &mut T,
    layout: Layout,
    mapping: &FirmwareMapping,
    physical: u64,
) -> Result<ProbeResult, ProbeError> {
    let (first, page_offset) = find_run(table, layout, mapping)?;
    let index = first + page_offset;
    let original = table.read(index).ok_or(ProbeError::OutOfBounds)?;
    if original != 0 {
        return Err(ProbeError::Changed);
    }
    let expected = mapping
        .encode_page(physical, 0)
        .ok_or(ProbeError::OutOfBounds)?;
    let restore =
        |table: &mut T| table.write(index, original) && table.read(index) == Some(original);
    if !table.write(index, expected) {
        return if restore(table) {
            Err(ProbeError::WriteFailed)
        } else {
            Err(ProbeError::RestoreFailed)
        };
    }
    if table.read(index) != Some(expected) {
        return if restore(table) {
            Err(ProbeError::ReadbackMismatch)
        } else {
            Err(ProbeError::RestoreFailed)
        };
    }
    if !restore(table) {
        return Err(ProbeError::RestoreFailed);
    }
    Ok(ProbeResult {
        page_offset,
        pte: expected,
    })
}

fn page_align(bytes: usize) -> Option<usize> {
    if bytes == 0 {
        return None;
    }
    bytes
        .checked_add(PAGE_BYTES as usize - 1)
        .map(|n| n & !(PAGE_BYTES as usize - 1))
}

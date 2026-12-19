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
/// Xe-LPG write-back one-way-coherent PAT index: what xe uses for every
/// system-memory object, including firmware, ADS, CT buffers and rings.
pub const WB_PAT: u8 = 3;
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

    /// Fixed layout for graphics IP 12.50+: xe ignores the GMCH GGMS field
    /// on these platforms because the hardware always has the full 8 MiB
    /// table (1 Mi entries, 4 GiB aperture) no matter what the register
    /// says. The GMCH value is still worth logging as evidence, never for
    /// sizing.
    pub fn meteor_lake() -> Self {
        Self {
            table_bytes: 8 << 20,
            address_bytes: 1 << 32,
        }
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanStats {
    pub scanned: u32,
    /// All-zero entries: never written by anyone.
    pub zero: u32,
    /// Non-zero entries with the present bit clear. Nothing can translate
    /// through an invalid entry, so this residue is inert and reusable no
    /// matter what garbage the firmware left behind.
    pub invalid: u32,
    /// Entries holding the dominant present-bit value. Thousands of entries
    /// mapping one identical page cannot be real translations - display
    /// scanout and object mappings all use distinct physical pages - so a
    /// strict-majority repeated value is scratch-style fill and reusable.
    pub scratch: u32,
    pub scratch_value: u64,
    /// Present entries outside the scratch class: potentially live firmware
    /// or display mappings. Never overwritten under any circumstances.
    pub live: u32,
    /// Non-zero entries whose decoded physical page lands inside the scanout
    /// framebuffer byte range. Evidence for whether the boot display reads
    /// through the GGTT at all.
    pub scanout_overlap: u32,
    /// zero + invalid + scratch: what the allocator may hand out.
    pub allocatable: u32,
    /// Longest contiguous allocatable run, in entries.
    pub longest_free: u32,
    /// True when the conservative classes could not host the required
    /// object and the scan widened: present entries outside the scanout
    /// range then count as residue too. Stale boot garbage sets the present
    /// bit at random, so an entry being present proves nothing on its own;
    /// the only mappings that must survive are the display's own, and those
    /// decode inside the scanout byte range. Widening never touches an
    /// entry overlapping the framebuffer.
    pub widened: bool,
}

/// First-fit hole allocator over a scan bitmap. Only entries proven
/// inert - all-zero, present-clear residue, or strict-majority uniform
/// scratch fill - count as free. Present entries outside the scratch
/// class are treated as live and never overwritten. Bits outside the
/// scanned window read as occupied.
pub struct HoleAllocator<'a> {
    bits: &'a mut [u8],
    base_entry: u32,
    entry_count: u32,
}

impl<'a> HoleAllocator<'a> {
    /// Scan GGTT entries `[start_entry, end_entry)` into `bits`, one bit per
    /// entry (set = allocatable). Two passes: the first finds the dominant
    /// present-bit value by Boyer-Moore majority vote, the second classifies
    /// every entry. `scanout_phys` is the framebuffer byte range `[start,
    /// end)`, used only for overlap evidence. Returns the allocator plus the
    /// full occupancy breakdown.
    pub fn scan<T: EntryTable>(
        table: &mut T,
        start_entry: u32,
        end_entry: u32,
        bits: &'a mut [u8],
        scanout_phys: Option<(u64, u64)>,
        need_pages: u32,
    ) -> Option<(Self, ScanStats)> {
        let count = end_entry.checked_sub(start_entry)?;
        if count == 0 || (bits.len() * 8) < count as usize {
            return None;
        }
        for byte in bits.iter_mut() {
            *byte = 0;
        }
        // One MMIO pass, buffered: GGTT reads are uncached and slow, while
        // the heap copy is cheap even at a megabyte-scale table size. The
        // buffer is large enough to deserve a fallible reserve.
        let mut values = alloc::vec::Vec::new();
        if values.try_reserve_exact(count as usize).is_err() {
            return None;
        }
        for i in 0..count {
            values.push(table.read(start_entry + i)?);
        }
        // Boyer-Moore majority vote over present-bit nonzero entries: the
        // scratch-fill value, if one dominates.
        let mut candidate = 0u64;
        let mut vote = 0i32;
        let mut present_total = 0u32;
        for &value in &values {
            if value != 0 && value & 1 != 0 {
                present_total += 1;
                if vote == 0 {
                    candidate = value;
                    vote = 1;
                } else if value == candidate {
                    vote += 1;
                } else {
                    vote -= 1;
                }
            }
        }
        let candidate_hits = if candidate != 0 {
            values.iter().filter(|&&v| v == candidate).count() as u32
        } else {
            0
        };
        let scratch_confirmed = candidate != 0 && candidate_hits * 2 > present_total;
        let overlaps = |value: u64| -> bool {
            if value == 0 {
                return false;
            }
            if let Some((fb_start, fb_end)) = scanout_phys {
                let phys = value & ADDRESS_MASK;
                phys >= fb_start && phys < fb_end
            } else {
                false
            }
        };
        let classify = |widened: bool, bits: &mut [u8]| -> ScanStats {
            let mut stats = ScanStats {
                scanned: 0,
                zero: 0,
                invalid: 0,
                scratch: 0,
                scratch_value: if scratch_confirmed { candidate } else { 0 },
                live: 0,
                scanout_overlap: 0,
                allocatable: 0,
                longest_free: 0,
                widened,
            };
            let mut run = 0u32;
            for (i, &value) in values.iter().enumerate() {
                let i = i as u32;
                stats.scanned += 1;
                if overlaps(value) {
                    stats.scanout_overlap += 1;
                }
                let free = if value == 0 {
                    stats.zero += 1;
                    true
                } else if value & 1 == 0 {
                    stats.invalid += 1;
                    true
                } else if scratch_confirmed && value == candidate {
                    stats.scratch += 1;
                    true
                } else if widened && !overlaps(value) {
                    // Boot residue sets the present bit at random; outside
                    // the scanout range nothing present can be live display.
                    true
                } else {
                    stats.live += 1;
                    false
                };
                if free {
                    bits[(i / 8) as usize] |= 1 << (i % 8);
                    stats.allocatable += 1;
                    run += 1;
                    stats.longest_free = stats.longest_free.max(run);
                } else {
                    run = 0;
                }
            }
            stats
        };
        let mut stats = classify(false, bits);
        if stats.longest_free < need_pages {
            // The conservative classes fragment below the largest object.
            // Widen rather than fail: every entry overlapping the scanout
            // still reads as live in the widened pass.
            for byte in bits.iter_mut() {
                *byte = 0;
            }
            stats = classify(true, bits);
        }
        Some((
            Self {
                bits,
                base_entry: start_entry,
                entry_count: count,
            },
            stats,
        ))
    }

    fn bit_free(&self, bit: u32) -> bool {
        if bit >= self.entry_count {
            return false;
        }
        self.bits[(bit / 8) as usize] & (1 << (bit % 8)) != 0
    }

    /// Allocate `pages` contiguous free entries. Consumed bits are cleared so
    /// the same hole is never handed out twice. There is no free(): bring-up
    /// allocations live for the whole boot.
    pub fn allocate(&mut self, pages: usize) -> Option<Region> {
        if pages == 0 || pages as u32 > self.entry_count {
            return None;
        }
        let need = pages as u32;
        let mut run = 0u32;
        let mut start = 0u32;
        for bit in 0..self.entry_count {
            if self.bit_free(bit) {
                if run == 0 {
                    start = bit;
                }
                run += 1;
                if run == need {
                    for clear in start..start + need {
                        self.bits[(clear / 8) as usize] &= !(1 << (clear % 8));
                    }
                    let byte_start = u64::from(self.base_entry + start) * PAGE_BYTES;
                    return Region::new(byte_start, pages * PAGE_BYTES as usize);
                }
            } else {
                run = 0;
            }
        }
        None
    }
}

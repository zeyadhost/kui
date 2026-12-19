//! Private four-level BCS address space. Unlike MI stores with the GGTT
//! selector, XY commands resolve both surfaces through the context's PDP0.
//! Only the two buffers are mapped, with an unmapped gap between them.
use super::ggtt::{ADDRESS_MASK, PAGE_BYTES, UNCACHED_PAT, WB_PAT};

const ENTRIES: usize = 512;
const PAGE: usize = PAGE_BYTES as usize;
const TABLE_SPAN: usize = PAGE * ENTRIES;
const FIRST: usize = 1; // leave the low 2 MiB unmapped

#[derive(Debug, Clone, Copy)]
pub struct Layout {
    pub src: u32,
    pub dst: u32,
    pub pages: usize,
    src_pages: usize,
    dst_pages: usize,
    src_phys: u64,
    dst_phys: u64,
    pub aperture_offset: Option<u64>,
}

fn entry(phys: u64, pat: u8, writable: bool) -> Option<u64> {
    if phys == 0 || phys & !ADDRESS_MASK != 0 || pat > 3 {
        return None;
    }
    Some(phys | 1 | (u64::from(writable) << 1) | (u64::from(pat) << 3))
}

impl Layout {
    pub fn new(
        src: u64,
        bytes: usize,
        dst: u64,
        width: u32,
        height: u32,
        pitch: u32,
        aperture: u64,
        aperture_bytes: u64,
    ) -> Option<Self> {
        if width < 64
            || height < 64
            || pitch > 65536
            || width.checked_mul(4)? > pitch
            || (src | dst | pitch as u64) & 3 != 0
            || aperture == 0
            || bytes
                != (width as usize)
                    .checked_mul(height as usize)?
                    .checked_mul(4)?
        {
            return None;
        }
        let len = pitch.checked_mul(height)? as usize;
        let end = dst.checked_add(len as u64)?;
        let limit = aperture.checked_add(aperture_bytes)?;
        let aperture_offset = if dst < limit && end > aperture {
            if end > limit {
                return None;
            }
            Some(dst.checked_sub(aperture)?)
        } else {
            None
        };
        let src_off = src as usize % PAGE;
        let dst_off = dst as usize % PAGE;
        let src_pages = bytes.checked_add(src_off)?.div_ceil(PAGE);
        let dst_pages = len.checked_add(dst_off)?.div_ceil(PAGE);
        let src_tables = src_pages.div_ceil(ENTRIES);
        let dst_tables = dst_pages.div_ceil(ENTRIES);
        let dst_index = FIRST + src_tables + 1;
        if dst_index + dst_tables > ENTRIES {
            return None;
        }
        Some(Self {
            src: (FIRST * TABLE_SPAN + src_off) as u32,
            dst: (dst_index * TABLE_SPAN + dst_off) as u32,
            pages: 3 + src_tables + dst_tables,
            src_pages,
            dst_pages,
            src_phys: src - src_off as u64,
            dst_phys: dst - dst_off as u64,
            aperture_offset,
        })
    }

    /// Build in zeroed, physically contiguous, pinned RAM. A CPU framebuffer
    /// in BAR2 is a view through existing GGTT PTEs, never RAM at BAR2 itself.
    pub fn build(
        &self,
        phys: u64,
        mem: &mut [u64],
        mut read: impl FnMut(u32) -> u64,
    ) -> Option<u64> {
        if mem.len() != self.pages * ENTRIES {
            return None;
        }
        mem.fill(0);
        let table = |n: usize| entry(phys.checked_add((n * PAGE) as u64)?, WB_PAT, true);
        mem[0] = table(1)?;
        mem[ENTRIES] = table(2)?;
        let mut pt = 3;
        for (va, count, base, write) in [
            (self.src, self.src_pages, self.src_phys, false),
            (self.dst, self.dst_pages, self.dst_phys, true),
        ] {
            for i in 0..count {
                if i % ENTRIES == 0 {
                    mem[2 * ENTRIES + va as usize / TABLE_SPAN + i / ENTRIES] = table(pt)?;
                    pt += 1;
                }
                let page = match (write, self.aperture_offset) {
                    (true, Some(offset)) => {
                        let pte = read((offset / PAGE_BYTES) as u32 + i as u32);
                        if pte & 3 != 1 || pte & !(ADDRESS_MASK | (3 << 52) | 1) != 0 {
                            return None;
                        }
                        pte & ADDRESS_MASK
                    }
                    _ => base.checked_add(i as u64 * PAGE_BYTES)?,
                };
                let pat = if write { UNCACHED_PAT } else { WB_PAT };
                mem[(pt - 1) * ENTRIES + i % ENTRIES] = entry(page, pat, write)?;
            }
        }
        table(0)
    }
}

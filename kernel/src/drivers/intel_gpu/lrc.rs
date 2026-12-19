//! Pure Logical Ring Context construction for Xe-LPG (MTL) engines.
//! The context image is a command stream the hardware replays on restore;
//! every byte written here is host-testable before it reaches a GPU.

use super::{mi, regs};

pub const RING_BYTES: usize = 16 * 1024;
pub const PPHWSP_BYTES: usize = 4096;
pub const WA_BB_BYTES: usize = 4096;

// Indices into the context image in dwords, from xe_lrc_layout.h. Each entry
// is the value slot of a register/value pair in the restore stream.
pub const CTX_CONTEXT_CONTROL: usize = 0x02 + 1;
pub const CTX_RING_HEAD: usize = 0x04 + 1;
pub const CTX_RING_TAIL: usize = 0x06 + 1;
pub const CTX_RING_START: usize = 0x08 + 1;
pub const CTX_RING_CTL: usize = 0x0a + 1;
pub const CTX_BB_PER_CTX_PTR: usize = 0x12 + 1;
pub const CTX_PDP0_UDW: usize = 0x30 + 1;
pub const CTX_PDP0_LDW: usize = 0x32 + 1;
pub const CTX_TIMESTAMP: usize = 0x22 + 1;
pub const CTX_TIMESTAMP_UDW: usize = 0x24 + 1;
// Saved MI_MODE is a separate field beyond the initial restore commands
// on graphics IP >= 12.50 (xe_lrc.c, lrc_ring_mi_mode).
const CTX_MI_MODE: usize = 0x70 + 1;

pub const RING_VALID: u32 = 1;
/// RING_CTL size field encoding: byte length minus one page.
pub fn ring_ctl_size(bytes: usize) -> u32 {
    (bytes - 4096) as u32
}

// CONTEXT_CONTROL masked-write bits: inhibit synchronous context switch and
// engine context restore inhibition, matching every xe context.
pub const CTX_CTRL_INHIBIT_SYN_CTX_SWITCH: u32 = 1 << 3;
pub const CTX_CTRL_ENGINE_CTX_RESTORE_INHIBIT: u32 = 1 << 0;
// Masked-register write: upper half is the write mask.
pub fn masked_enable(bits: u32) -> u32 {
    (bits << 16) | bits
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EngineClass {
    Render,
    Copy,
    Other,
}

impl EngineClass {
    /// GuC engine class numbers used in ADS tables and registration.
    pub fn guc_class(self) -> u32 {
        match self {
            EngineClass::Render => 0,
            EngineClass::Copy => 3,
            EngineClass::Other => 5,
        }
    }

    /// Xe-LPG engine context image size in bytes (xe_gt_lrc_hang_replay_size
    /// for graphics versions below 20) plus the PPHWSP page.
    pub fn image_bytes(self) -> usize {
        let state = match self {
            EngineClass::Render => 13 * 4096,
            _ => 4096,
        };
        state + PPHWSP_BYTES
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Layout {
    pub ring_bytes: usize,
    pub image_bytes: usize,
    pub total_bytes: usize,
}

impl Layout {
    pub fn new(class: EngineClass) -> Self {
        let image_bytes = class.image_bytes();
        Self {
            ring_bytes: RING_BYTES,
            image_bytes,
            total_bytes: RING_BYTES + image_bytes + WA_BB_BYTES,
        }
    }

    pub fn pphwsp_offset(&self) -> usize {
        self.ring_bytes
    }

    pub fn regs_offset(&self) -> usize {
        self.ring_bytes + PPHWSP_BYTES
    }

    pub fn wa_bb_offset(&self) -> usize {
        self.ring_bytes + self.image_bytes
    }

    pub fn pages(&self) -> usize {
        self.total_bytes / 4096
    }
}

// Byte encodings, expanded by hand from xe's REG/REG16/LRI/NOP macros:
// - NOP(n)        -> 0x80 | n          (skip n dwords in command position)
// - LRI(count, POSTED) -> count | 0x40 (posted) ; flags live in bits 7:6
// - REG(x)  x < 0x200   -> x >> 2      (single byte, bit 7 clear)
// - REG16(x) x < 0x10000 -> two bytes: ((x >> 9) | 0x80), ((x >> 2) & 0x7f)
//
// Decode reverses this: register offsets accumulate 7 bits per byte while
// bit 7 signals continuation.

// gen12_xcs_offsets: copy-class restore stream for graphics versions below
// 20, which is what Xe-LPG uses for BCS.
#[rustfmt::skip]
const XCS_OFFSETS: &[u8] = &[
    0x81, // NOP(1)
    13 | 0x40, // LRI(13, POSTED)
    0x81, 0x11, // REG16(0x244) CTXT_SR_CTL
    0x0d, // REG(0x034) RING_HEAD
    0x0c, // REG(0x030) RING_TAIL
    0x0e, // REG(0x038) RING_START
    0x0f, // REG(0x03c) RING_CTL
    0x5a, // REG(0x168) BB_ADDR_UDW
    0x50, // REG(0x140) BB_ADDR
    0x44, // REG(0x110) BB_STATE
    0x70, // REG(0x1c0) BB_PER_CTX_PTR
    0x71, // REG(0x1c4) RCS_INDIRECT_CTX
    0x72, // REG(0x1c8) RCS_INDIRECT_CTX_OFFSET
    0x60, // REG(0x180) CCID
    0x81, 0x2d, // REG16(0x2b4) SEMAPHORE_TOKEN
    0x85, // NOP(5)
    9 | 0x40, // LRI(9, POSTED)
    0x81, 0x6a, // REG16(0x3a8) CTX_TIMESTAMP
    0x81, 0x23, // REG16(0x28c)
    0x81, 0x22, // REG16(0x288)
    0x81, 0x21, // REG16(0x284)
    0x81, 0x20, // REG16(0x280)
    0x81, 0x1f, // REG16(0x27c)
    0x81, 0x1e, // REG16(0x278)
    0x81, 0x1d, // REG16(0x274)
    0x81, 0x1c, // REG16(0x270)
    0,
];

// mtl_rcs_offsets: render-class restore stream for Xe-LPG.
#[rustfmt::skip]
const MTL_RCS_OFFSETS: &[u8] = &[
    0x81, // NOP(1)
    15 | 0x40, // LRI(15, POSTED)
    0x81, 0x11, // REG16(0x244)
    0x0d, 0x0c, 0x0e, 0x0f, 0x5a, 0x50, 0x44, 0x70, 0x71, 0x72, 0x60,
    0x81, 0x2d, // REG16(0x2b4)
    0x48, // REG(0x120) PRT_BB_STATE
    0x49, // REG(0x124) PRT_BB_STATE_UDW
    0x81, // NOP(1)
    9 | 0x40, // LRI(9, POSTED)
    0x81, 0x6a, 0x81, 0x23, 0x81, 0x22, 0x81, 0x21, 0x81, 0x20,
    0x81, 0x1f, 0x81, 0x1e, 0x81, 0x1d, 0x81, 0x1c,
    0x82, // NOP(2)
    2 | 0x40, // LRI(2, POSTED)
    0x82, 0x6a, // REG16(0x5a8) CONTEXT_SCHEDULING_ATTRIBUTES
    0x82, 0x6b, // REG16(0x5ac) PREEMPTION_STATUS
    0x86, // NOP(6)
    1, // LRI(1)
    0x32, // REG(0x0c8) R_PWR_CLK_STATE
    0,
];

/// Encode the u8 tables into the context image's opening command stream.
/// Returns the dword count written. `base` is the engine MMIO base.
pub fn set_offsets(image: &mut [u32], data: &[u8], base: u32) -> usize {
    let mut idx = 0usize;
    let mut pos = 0usize;
    while pos < data.len() && data[pos] != 0 {
        let byte = data[pos];
        if byte & (1 << 7) != 0 {
            // In command position bit 7 always marks a NOP skip; extended
            // register encodings only appear where a register is expected.
            let count = (byte & !(1 << 7)) as usize;
            idx += count;
            pos += 1;
            continue;
        }
        let count = (byte & 0x3f) as u32;
        let posted = byte & (1 << 6) != 0;
        pos += 1;
        let mut cmd = mi::MI_LOAD_REGISTER_IMM | mi::mi_lri_num_regs(count) | mi::MI_LRI_LRM_CS_MMIO;
        if posted {
            cmd |= mi::MI_LRI_FORCE_POSTED;
        }
        image[idx] = cmd;
        idx += 1;
        for _ in 0..count {
            // Decode a possibly-extended register offset.
            let mut offset: u32 = 0;
            loop {
                let v = data[pos];
                pos += 1;
                offset <<= 7;
                offset |= u32::from(v & !(1 << 7));
                if v & (1 << 7) == 0 {
                    break;
                }
            }
            image[idx] = base + (offset << 2);
            idx += 2;
        }
    }
    image[idx] = mi::MI_BATCH_BUFFER_END | 1;
    idx + 1
}

pub fn offsets_table(class: EngineClass) -> &'static [u8] {
    match class {
        EngineClass::Render => MTL_RCS_OFFSETS,
        _ => XCS_OFFSETS,
    }
}

/// Initialize a full LRC memory image. `mem` is the CPU-visible backing of
/// the whole context BO, `bo_ggtt` the GGTT base the pages are mapped at.
/// Returns the initial ring tail (byte offset) the first submission extends.
pub fn init_image(mem: &mut [u8], layout: &Layout, class: EngineClass, bo_ggtt: u32, mmio_base: u32) -> u32 {
    for byte in mem.iter_mut() {
        *byte = 0;
    }
    let regs_off = layout.regs_offset();
    let image = unsafe {
        core::slice::from_raw_parts_mut(
            mem.as_mut_ptr().add(regs_off) as *mut u32,
            (layout.image_bytes - PPHWSP_BYTES) / 4,
        )
    };
    set_offsets(image, offsets_table(class), mmio_base);
    image[CTX_CONTEXT_CONTROL] = masked_enable(
        CTX_CTRL_INHIBIT_SYN_CTX_SWITCH | CTX_CTRL_ENGINE_CTX_RESTORE_INHIBIT,
    );
    image[CTX_MI_MODE] = regs::STOP_RING << 16;
    let ring_ggtt = bo_ggtt; // ring starts at BO offset zero
    image[CTX_RING_START] = ring_ggtt;
    image[CTX_RING_HEAD] = 0;
    image[CTX_RING_TAIL] = 0;
    image[CTX_RING_CTL] = ring_ctl_size(layout.ring_bytes) | RING_VALID;
    image[CTX_TIMESTAMP] = 0;
    image[CTX_TIMESTAMP_UDW] = 0;
    let wa_bb_ggtt = bo_ggtt + layout.wa_bb_offset() as u32;
    image[CTX_BB_PER_CTX_PTR] = wa_bb_ggtt + 1;
    // The per-context workaround batch for a BCS/RCS on MTL without memory
    // IRQs degenerates to an immediate end-of-batch, exactly what xe emits.
    let wa = layout.wa_bb_offset();
    mem[wa..wa + 4].copy_from_slice(&mi::MI_BATCH_BUFFER_END.to_le_bytes());
    // Ring slot zero holds the initial arbitration-enable pair.
    mem[0..4].copy_from_slice(&(mi::MI_ARB_ON_OFF | mi::MI_ARB_ENABLE).to_le_bytes());
    mem[4..8].copy_from_slice(&mi::MI_NOOP.to_le_bytes());
    8
}

/// Append command dwords to the ring image. `tail` is the current byte
/// offset; returns the new tail after qword-alignment padding. Mirrors
/// xe_lrc_write_ring: wrap-around copy plus MI_NOOP pad.
pub fn write_ring(mem: &mut [u8], ring_bytes: usize, tail: u32, data: &[u32]) -> u32 {
    let size = ring_bytes as u32;
    let mut tail = tail;
    let mut written = 0usize;
    while written < data.len() {
        let byte_off = (tail as usize) % ring_bytes;
        let dwords_till_wrap = (ring_bytes - byte_off) / 4;
        let chunk = dwords_till_wrap.min(data.len() - written);
        for i in 0..chunk {
            let at = byte_off + i * 4;
            mem[at..at + 4].copy_from_slice(&data[written + i].to_le_bytes());
        }
        written += chunk;
        tail = (tail + (chunk * 4) as u32) % size;
    }
    let byte_len = (data.len() * 4) as u32;
    let aligned = (byte_len + 7) & !7;
    if aligned > byte_len {
        let at = (tail as usize) % ring_bytes;
        mem[at..at + 4].copy_from_slice(&mi::MI_NOOP.to_le_bytes());
        tail = (tail + 4) % size;
    }
    tail
}

/// The hardware descriptor for registration: valid bit, legacy 64-bit
/// context mode, and the PPHWSP GGTT address the engines restore from.
/// Bit 8 selects a private VM when the image has a PDP0 root.
pub fn descriptor(bo_ggtt: u32, has_vm: bool) -> u64 {
    const LRC_VALID: u64 = 1;
    const LEGACY_64B: u64 = 3 << 3;
    let ppgtt = u64::from(has_vm) << 8;
    LRC_VALID | LEGACY_64B | ppgtt | (u64::from(bo_ggtt) + RING_BYTES as u64)
}

/// PDP0 holds the top-level table descriptor in legacy 64-bit mode.
pub fn set_pdp0(image: &mut [u8], layout: &Layout, root: u64) {
    for (slot, word) in [(CTX_PDP0_UDW, (root >> 32) as u32), (CTX_PDP0_LDW, root as u32)] {
        let at = layout.regs_offset() + slot * 4;
        image[at..at + 4].copy_from_slice(&word.to_le_bytes());
    }
}

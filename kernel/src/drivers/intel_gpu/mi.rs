//! Pure MI (memory interface) command encoders for engine ring buffers.
//! Every command is emitted as dwords; batch construction is host-testable.

const fn instr(opcode: u32) -> u32 {
    opcode << 23
}

pub const MI_NOOP: u32 = instr(0x0);
pub const MI_USER_INTERRUPT: u32 = instr(0x2);
pub const MI_ARB_CHECK: u32 = instr(0x5);
pub const MI_ARB_ON_OFF: u32 = instr(0x8);
pub const MI_ARB_ENABLE: u32 = 1;
pub const MI_ARB_DISABLE: u32 = 0;
pub const MI_BATCH_BUFFER_END: u32 = instr(0xA);
pub const MI_BATCH_BUFFER_START: u32 = instr(0x31);

pub const MI_STORE_DATA_IMM: u32 = instr(0x20);
pub const MI_SDI_GGTT: u32 = 1 << 22;
/// Length encoding: dword count of (address dwords + data dwords) minus 2.
pub fn mi_sdi_num_dw(n: u32) -> u32 {
    (n + 3 - 2) & 0x3ff
}
pub const MI_SDI_USE_QW: u32 = 1 << 21;

pub const MI_FLUSH_DW: u32 = instr(0x26);
pub const MI_FLUSH_DW_STORE_INDEX: u32 = 1 << 21;
pub const MI_INVALIDATE_TLB: u32 = 1 << 18;
pub const MI_FLUSH_DW_CCS: u32 = 1 << 16;
pub const MI_FLUSH_DW_OP_STOREDW: u32 = 1 << 14;
/// Flush immediate data length selector for one dword.
pub const MI_FLUSH_IMM_DW: u32 = 4 - 2;
// Bit 2 selects GGTT, so the destination must be qword aligned.
pub const PROOF_SLOT: u32 = 0x100;
pub const COPY_SLOT: u32 = 0x108;
pub const SCANOUT_SLOT: u32 = 0x110;
pub const MI_FLUSH_DW_USE_GTT: u32 = 1 << 2;

pub const MI_LOAD_REGISTER_IMM: u32 = instr(0x22);
pub const MI_LRI_LRM_CS_MMIO: u32 = 1 << 19;
pub const MI_LRI_FORCE_POSTED: u32 = 1 << 12;
pub fn mi_lri_num_regs(n: u32) -> u32 {
    2 * n + 1 - 2 // XE_INSTR_NUM_DW counts total length minus 2 in low bits
}

/// Emit the xe-style user interrupt tail: user interrupt bounded by
/// arbitration enable/check so preemption cannot drop it. Returns count.
pub fn emit_user_interrupt(out: &mut [u32]) -> usize {
    out[0] = MI_USER_INTERRUPT;
    out[1] = MI_ARB_ON_OFF | MI_ARB_ENABLE;
    out[2] = MI_ARB_CHECK;
    3
}

/// Emit MI_STORE_DATA_IMM writing one dword to a GGTT-mapped address.
/// Returns dword count (4).
pub fn emit_store_imm_ggtt(out: &mut [u32], ggtt_addr: u32, value: u32) -> usize {
    out[0] = MI_STORE_DATA_IMM | MI_SDI_GGTT | mi_sdi_num_dw(1);
    out[1] = ggtt_addr;
    out[2] = 0;
    out[3] = value;
    4
}

/// Emit the xe gen12 flush/immediate store used for seqno/fence writes:
/// MI_FLUSH_DW with storedw + immediate dword into a GGTT address.
/// `flags` carries extra invalidate bits (0 when none). Returns count (4).
pub fn emit_flush_imm_ggtt(out: &mut [u32], ggtt_addr: u32, value: u32, flags: u32) -> usize {
    debug_assert_eq!(ggtt_addr & 7, 0);
    out[0] = MI_FLUSH_DW | MI_FLUSH_DW_OP_STOREDW | MI_FLUSH_IMM_DW | flags;
    out[1] = ggtt_addr | MI_FLUSH_DW_USE_GTT;
    out[2] = 0;
    out[3] = value;
    4
}

/// Emit the render-engine completion xe uses on gen12: PIPE_CONTROL with
/// CS stall, global-GTT QWORD post-sync immediate write and flush enable.
/// MI_FLUSH_DW post-sync is the copy-engine form; render pipes expect this.
/// Returns count (6).
pub const PIPE_CONTROL_CMD: u32 = (0x3 << 29) | (0x3 << 27) | (0x2 << 24);
pub const PIPE_CONTROL_GLOBAL_GTT: u32 = 1 << 24;
pub const PIPE_CONTROL_CS_STALL: u32 = 1 << 20;
pub const PIPE_CONTROL_QW_WRITE: u32 = 1 << 14;
pub const PIPE_CONTROL_FLUSH_ENABLE: u32 = 1 << 7;

pub fn emit_pipe_control_imm_ggtt(out: &mut [u32], ggtt_addr: u32, value: u32) -> usize {
    out[0] = PIPE_CONTROL_CMD | (6 - 2);
    out[1] = PIPE_CONTROL_GLOBAL_GTT
        | PIPE_CONTROL_QW_WRITE
        | PIPE_CONTROL_CS_STALL
        | PIPE_CONTROL_FLUSH_ENABLE;
    out[2] = ggtt_addr;
    out[3] = 0;
    out[4] = value;
    out[5] = 0;
    6
}

/// Batch outcome for the first hardware proof: fill `dwords` of a target
/// buffer with a caller-supplied pattern, then publish a completion fence.
/// Everything is GGTT-addressed so no PPGTT is needed.
pub struct ProofBatch {
    pub dwords: usize,
}

impl ProofBatch {
    /// Build the command stream: N independent store-immediate commands
    /// covering `len` consecutive dwords at `target_ggtt`, then a flush-store
    /// of `fence_value` to `fence_ggtt`, then a user interrupt. Returns the
    /// total dword count written to `out`.
    pub fn emit(
        out: &mut [u32],
        target_ggtt: u32,
        pattern: &[u32],
        fence_ggtt: u32,
        fence_value: u32,
    ) -> Option<usize> {
        Self::emit_styled(out, target_ggtt, pattern, fence_ggtt, fence_value, false)
    }

    /// `pipe_fence` selects the render-engine PIPE_CONTROL completion; the
    /// copy-engine form is MI_FLUSH_DW.
    pub fn emit_styled(
        out: &mut [u32],
        target_ggtt: u32,
        pattern: &[u32],
        fence_ggtt: u32,
        fence_value: u32,
        pipe_fence: bool,
    ) -> Option<usize> {
        if pattern.is_empty() || pattern.len() > 32 {
            return None;
        }
        let mut n = 0usize;
        // Arbitration is disabled around the data+fence writes so the fence
        // cannot land without the full payload (xe uses the same bracketing).
        out[n] = MI_ARB_ON_OFF | MI_ARB_DISABLE;
        n += 1;
        for (i, &value) in pattern.iter().enumerate() {
            let addr = target_ggtt.checked_add((i * 4) as u32)?;
            n += emit_store_imm_ggtt(&mut out[n..], addr, value);
        }
        if pipe_fence {
            n += emit_pipe_control_imm_ggtt(&mut out[n..], fence_ggtt, fence_value);
        } else {
            n += emit_flush_imm_ggtt(&mut out[n..], fence_ggtt, fence_value, 0);
        }
        out[n] = MI_ARB_ON_OFF | MI_ARB_ENABLE;
        n += 1;
        n += emit_user_interrupt(&mut out[n..]);
        Some(n)
    }
}

// ---------------------------------------------------------------------------
// XY_FAST_COLOR_BLT: rectangle fill, emitted exactly the way xe_migrate.c and
// i915 intel_migrate.c do on Xe-LP silicon. Length is 16 dwords on
// graphics x100 >= 1250. The fill color lives in dword 7 (i915 writes it
// there for migrate-clear; xe only ever zero-fills). dword 6 bit 31 marks
// system memory (as opposed to local VRAM, which MTL lacks).

pub const XY_FAST_COLOR_BLT_CMD: u32 = (2 << 29) | (0x44 << 22);
pub const XY_FAST_COLOR_BLT_DEPTH_32: u32 = 2 << 19;
pub const XY_FAST_COLOR_BLT_DW: usize = 16;
pub const XY_FAST_COLOR_BLT_MEM_TYPE_SYSTEM: u32 = 1 << 31;
// MOCS field bits 27:21 carry the table index (xe_migrate passes uc_index
// unshifted; i915's legacy <<1 belongs to the pre-Xe encoding).
pub const XY_FAST_COLOR_BLT_MOCS_SHIFT: u32 = 21;

/// Emit a linear-system-memory rectangle fill. `pitch` is the surface pitch
/// in bytes; x2/y2 are the exclusive bottom-right coordinates in pixels.
pub fn xy_fast_color_blt(
    out: &mut [u32],
    dst_va: u32,
    pitch_bytes: u32,
    width_px: u32,
    height_px: u32,
    color: u32,
    mocs_index: u32,
) -> usize {
    debug_assert!(out.len() >= XY_FAST_COLOR_BLT_DW);
    out[0] = XY_FAST_COLOR_BLT_CMD | XY_FAST_COLOR_BLT_DEPTH_32 | (XY_FAST_COLOR_BLT_DW as u32 - 2);
    out[1] = (mocs_index << XY_FAST_COLOR_BLT_MOCS_SHIFT) | pitch_bytes.wrapping_sub(1);
    out[2] = 0;
    out[3] = (height_px << 16) | width_px;
    out[4] = dst_va;
    out[5] = 0; // Both surfaces live in the first GiB
    out[6] = XY_FAST_COLOR_BLT_MEM_TYPE_SYSTEM;
    out[7] = color;
    for slot in &mut out[8..XY_FAST_COLOR_BLT_DW] {
        *slot = 0;
    }
    XY_FAST_COLOR_BLT_DW
}

// ---------------------------------------------------------------------------
// XY_FAST_COPY_BLT: emitted exactly as xe_migrate.c emit_xy_fast_copy does on
// graphics x100 >= 1250 (len 10, TILE4 bits set, MOCS zero pre-Xe2). Only
// dense linear runs are used: width in bytes == pitch, so tiling interpretation
// never affects the result. The pitch field is only 16 bits.

pub const XY_FAST_COPY_BLT_CMD: u32 = (2 << 29) | (0x42 << 22);
pub const XY_FAST_COPY_BLT_DEPTH_32: u32 = 3 << 24;
pub const XY_FAST_COPY_BLT_DW: usize = 10;
pub const XY_FAST_COPY_BLT_SRC_TILE4: u32 = 1 << 31;
pub const XY_FAST_COPY_BLT_DST_TILE4: u32 = 1 << 30;

/// Dense linear copy of `bytes` (must be a multiple of 4) from src to dst,
/// both context virtual addresses. xe keeps pitch/4 and rows inside signed 16
/// bits, so large copies decompose: page-pitched multi-row commands for the
/// bulk (exactly how xe_migrate emits them) plus a final one-row command
/// for the tail, where pitch == remaining length is a pure linear copy.
/// May emit several commands; returns the total dword count written.
pub fn xy_fast_copy_blt(out: &mut [u32], src_va: u32, dst_va: u32, bytes: u32) -> usize {
    debug_assert!(bytes & 3 == 0 && bytes > 0);
    let tile4 = XY_FAST_COPY_BLT_SRC_TILE4 | XY_FAST_COPY_BLT_DST_TILE4;
    let mut n = 0usize;
    let mut remaining = bytes;
    let mut src = src_va;
    let mut dst = dst_va;
    while remaining > 0 {
        if remaining <= u16::MAX as u32 {
            // One row of pitch == length: degenerates to a pure linear copy.
            n += emit_copy_chunk(&mut out[n..], src, dst, remaining, 1, tile4);
            break;
        }
        let rows = (remaining / 4096).min(32767);
        if rows == 0 {
            // Unreachable given the branch above, but never loop forever.
            break;
        }
        let chunk = rows * 4096;
        n += emit_copy_chunk(&mut out[n..], src, dst, 4096, rows, tile4);
        src = src.wrapping_add(chunk);
        dst = dst.wrapping_add(chunk);
        remaining -= chunk;
    }
    n
}

fn emit_copy_chunk(
    out: &mut [u32],
    src_ggtt: u32,
    dst_ggtt: u32,
    pitch: u32,
    rows: u32,
    tile4: u32,
) -> usize {
    debug_assert!(out.len() >= XY_FAST_COPY_BLT_DW);
    out[0] = XY_FAST_COPY_BLT_CMD | (XY_FAST_COPY_BLT_DW as u32 - 2);
    out[1] = XY_FAST_COPY_BLT_DEPTH_32 | pitch | tile4;
    out[2] = 0;
    out[3] = (rows << 16) | (pitch / 4);
    out[4] = dst_ggtt;
    out[5] = 0;
    out[6] = 0;
    out[7] = pitch;
    out[8] = src_ggtt;
    out[9] = 0;
    XY_FAST_COPY_BLT_DW
}

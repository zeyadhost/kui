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
    out[0] = MI_FLUSH_DW | MI_FLUSH_DW_OP_STOREDW | MI_FLUSH_IMM_DW | flags;
    out[1] = ggtt_addr | MI_FLUSH_DW_USE_GTT;
    out[2] = 0;
    out[3] = value;
    4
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
        n += emit_flush_imm_ggtt(&mut out[n..], fence_ggtt, fence_value, 0);
        out[n] = MI_ARB_ON_OFF | MI_ARB_ENABLE;
        n += 1;
        n += emit_user_interrupt(&mut out[n..]);
        Some(n)
    }
}

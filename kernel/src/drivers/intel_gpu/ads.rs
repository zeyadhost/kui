//! Pure GuC Additional Data Struct blob construction for the Xe-LPG bring-up.
//! The blob layout mirrors what the firmware expects: a fixed header of
//! pointers followed by the sections those pointers reference. Everything is
//! computed from the GGTT base the blob will be mapped at, so the entire
//! image can be built and verified on the host.

pub const MAX_ENGINE_CLASSES: usize = 16;
pub const MAX_INSTANCES: usize = 32;
pub const CAPTURE_INDEX_MAX: usize = 2;
pub const CAPTURE_CLASS_MAX: usize = 6;

// guc_ads header section sizes in bytes, derived from the firmware ABI.
pub const ADS_HEADER_BYTES: usize = 4572;
pub const POLICIES_BYTES: usize = 96;
pub const SYSTEM_INFO_BYTES: usize = 640;
pub const ENGINE_USAGE_BYTES: usize = 16384;
pub const UM_INIT_PARAMS_BYTES: usize = 128;
pub const STATIC_BYTES: usize = ADS_HEADER_BYTES
    + POLICIES_BYTES
    + SYSTEM_INFO_BYTES
    + ENGINE_USAGE_BYTES
    + UM_INIT_PARAMS_BYTES;

const PAGE: usize = 4096;

fn align_page(x: usize) -> usize {
    (x + PAGE - 1) & !(PAGE - 1)
}

/// One engine's save/restore register list entry as written into the regset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RegsetEntry {
    pub offset: u32,
    pub flags: u32,
}

/// Per-engine data the ADS needs: guc class, instance, golden context sizes
/// and the save/restore registers xe always adds.
#[derive(Clone, Copy, Debug)]
pub struct EngineInfo {
    pub guc_class: usize,
    pub instance: usize,
    /// xe_gt_lrc_size: hang-replay bytes plus one PPHWSP page.
    pub lrc_bytes: usize,
    /// xe_lrc_engine_state_size: hang-replay minus the 96-dword register area.
    pub engine_state_bytes: u32,
    pub regset: [RegsetEntry; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AdsLayout {
    pub total_bytes: usize,
    pub regset_offset: usize,
    pub golden_lrc_offset: usize,
    pub capture_offset: usize,
    pub private_data_offset: usize,
    pub golden_bytes: usize,
}

impl AdsLayout {
    /// Compute the blob layout for a fixed engine set and firmware-private
    /// size. Capture collapses to a single zeroed null-list page because no
    /// error-capture register lists are provided; workaround KLVs are empty.
    pub fn new(engines: &[EngineInfo], private_bytes: usize) -> Option<Self> {
        let mut regset_entries = 0usize;
        let mut golden_bytes = 0usize;
        for engine in engines {
            if engine.guc_class >= MAX_ENGINE_CLASSES || engine.instance >= MAX_INSTANCES {
                return None;
            }
            regset_entries += engine.regset.len();
            golden_bytes += align_page(engine.lrc_bytes);
        }
        let regset_offset = STATIC_BYTES;
        let regset_end = regset_offset + regset_entries * 16;
        let golden_lrc_offset = align_page(regset_end);
        let capture_offset = align_page(golden_lrc_offset + golden_bytes);
        let capture_end = capture_offset + PAGE;
        let private_data_offset = align_page(capture_end);
        let total_bytes = private_data_offset + align_page(private_bytes);
        Some(Self {
            total_bytes,
            regset_offset,
            golden_lrc_offset,
            capture_offset,
            private_data_offset,
            golden_bytes,
        })
    }
}

fn write_u32(blob: &mut [u8], byte_offset: usize, value: u32) {
    blob[byte_offset..byte_offset + 4].copy_from_slice(&value.to_le_bytes());
}

// Field dword offsets within the guc_ads header, in bytes.
const REG_STATE_LIST: usize = 0;
const SCHEDULER_POLICIES: usize = MAX_ENGINE_CLASSES * MAX_INSTANCES * 8 + 4;
const GT_SYSTEM_INFO: usize = SCHEDULER_POLICIES + 4;
const CONTROL_DATA: usize = GT_SYSTEM_INFO + 4 + 4;
const GOLDEN_CONTEXT_LRCA: usize = CONTROL_DATA + 4;
const ENG_STATE_SIZE: usize = GOLDEN_CONTEXT_LRCA + MAX_ENGINE_CLASSES * 4;
const PRIVATE_DATA: usize = ENG_STATE_SIZE + MAX_ENGINE_CLASSES * 4;
const UM_INIT_DATA: usize = PRIVATE_DATA + 4;
const CAPTURE_INSTANCE: usize = UM_INIT_DATA + 4;
const CAPTURE_CLASS: usize = CAPTURE_INSTANCE + CAPTURE_INDEX_MAX * MAX_ENGINE_CLASSES * 4;
const CAPTURE_GLOBAL: usize = CAPTURE_CLASS + CAPTURE_INDEX_MAX * MAX_ENGINE_CLASSES * 4;
const WA_KLV_ADDR_LO: usize = CAPTURE_GLOBAL + CAPTURE_INDEX_MAX * 4;

// Policies section (starts at ADS_HEADER_BYTES).
const POLICIES_BASE: usize = ADS_HEADER_BYTES;
const POLICIES_DPC_PROMOTE: usize = POLICIES_BASE + MAX_ENGINE_CLASSES * 4;
const POLICIES_IS_VALID: usize = POLICIES_DPC_PROMOTE + 4;
const POLICIES_MAX_NUM_WI: usize = POLICIES_IS_VALID + 4;
const POLICIES_GLOBAL_FLAGS: usize = POLICIES_MAX_NUM_WI + 4;

// System info section.
const SYSINFO_BASE: usize = ADS_HEADER_BYTES + POLICIES_BYTES;
const SYSINFO_MAPPING_TABLE: usize = SYSINFO_BASE;
const SYSINFO_ENABLE_MASKS: usize = SYSINFO_BASE + MAX_ENGINE_CLASSES * MAX_INSTANCES;
const SYSINFO_GENERIC: usize = SYSINFO_ENABLE_MASKS + MAX_ENGINE_CLASSES * 4;

const GLOBAL_POLICY_DPC_PROMOTE_US: u32 = 500_000;
const GLOBAL_POLICY_MAX_NUM_WI: u32 = 15;
const DOORBELL_SYSINFO_INDEX: usize = 2;

/// Build the complete ADS image in `blob` for mapping at `ggtt_base`.
/// `doorbells_per_sqidi` comes from DIST_DBS_POPULATED plus one; pass 0 to
/// leave the sysinfo entry zeroed.
pub fn build(
    blob: &mut [u8],
    layout: &AdsLayout,
    engines: &[EngineInfo],
    ggtt_base: u32,
    doorbells_per_sqidi: u32,
) -> Option<()> {
    // Content is confined to the static header plus regset; golden
    // contexts, the null capture page and private data are zeros the caller
    // never needs to materialize in this slice.
    let mut regset_end = layout.regset_offset;
    for engine in engines {
        regset_end += engine.regset.len() * 16;
    }
    if blob.len() < regset_end || blob.len() < layout.golden_lrc_offset {
        return None;
    }
    for byte in blob[..layout.golden_lrc_offset].iter_mut() {
        *byte = 0;
    }

    // Policies: only the documented valid fields.
    write_u32(blob, POLICIES_DPC_PROMOTE, GLOBAL_POLICY_DPC_PROMOTE_US);
    write_u32(blob, POLICIES_IS_VALID, 1);
    write_u32(blob, POLICIES_MAX_NUM_WI, GLOBAL_POLICY_MAX_NUM_WI);
    write_u32(blob, POLICIES_GLOBAL_FLAGS, 0);

    // System info: enable masks + identity mapping for present engines,
    // invalid (MAX_INSTANCES) elsewhere. The table starts zeroed, so first
    // mark every entry invalid.
    for i in 0..MAX_ENGINE_CLASSES * MAX_INSTANCES {
        blob[SYSINFO_MAPPING_TABLE + i] = MAX_INSTANCES as u8;
    }
    for engine in engines {
        let mask = 1u32 << engine.instance;
        write_u32(blob, SYSINFO_ENABLE_MASKS + engine.guc_class * 4, mask);
        blob[SYSINFO_MAPPING_TABLE + engine.guc_class * MAX_INSTANCES + engine.instance] =
            engine.instance as u8;
    }
    if doorbells_per_sqidi != 0 {
        write_u32(
            blob,
            SYSINFO_GENERIC + DOORBELL_SYSINFO_INDEX * 4,
            doorbells_per_sqidi,
        );
    }

    // Per-engine regset: entries written contiguously, header slots pointed
    // at them. Register save/restore is how the GuC preserves engine state
    // across context switches.
    let null_capture = ggtt_base + layout.capture_offset as u32;
    let mut regset_cursor = layout.regset_offset;
    let mut golden_cursor = layout.golden_lrc_offset;
    for engine in engines {
        let list_ggtt = ggtt_base + regset_cursor as u32;
        for (i, entry) in engine.regset.iter().enumerate() {
            let at = regset_cursor + i * 16;
            write_u32(blob, at, entry.offset);
            write_u32(blob, at + 8, entry.flags);
        }
        let slot = REG_STATE_LIST + (engine.guc_class * MAX_INSTANCES + engine.instance) * 8;
        write_u32(blob, slot, list_ggtt);
        // count is a u16 at slot + 4
        blob[slot + 4..slot + 6].copy_from_slice(&(engine.regset.len() as u16).to_le_bytes());
        regset_cursor += engine.regset.len() * 16;

        let golden_ggtt = ggtt_base + golden_cursor as u32;
        write_u32(
            blob,
            GOLDEN_CONTEXT_LRCA + engine.guc_class * 4,
            golden_ggtt,
        );
        write_u32(
            blob,
            ENG_STATE_SIZE + engine.guc_class * 4,
            engine.engine_state_bytes,
        );
        golden_cursor += align_page(engine.lrc_bytes);
    }

    // Every capture slot points at the zeroed null-list page.
    for i in 0..CAPTURE_INDEX_MAX * MAX_ENGINE_CLASSES {
        write_u32(blob, CAPTURE_INSTANCE + i * 4, null_capture);
        write_u32(blob, CAPTURE_CLASS + i * 4, null_capture);
    }
    for i in 0..CAPTURE_INDEX_MAX {
        write_u32(blob, CAPTURE_GLOBAL + i * 4, null_capture);
    }

    // Header pointers at fixed offsets.
    write_u32(blob, SCHEDULER_POLICIES, ggtt_base + POLICIES_BASE as u32);
    write_u32(blob, GT_SYSTEM_INFO, ggtt_base + SYSINFO_BASE as u32);
    write_u32(blob, PRIVATE_DATA, ggtt_base + layout.private_data_offset as u32);
    write_u32(blob, UM_INIT_DATA, 0);
    write_u32(blob, WA_KLV_ADDR_LO, 0);
    write_u32(blob, WA_KLV_ADDR_LO + 4, 0);
    write_u32(blob, WA_KLV_ADDR_LO + 8, 0);
    Some(())
}

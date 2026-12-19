//! Pure GuC boot-sequence values: SOFT_SCRATCH parameter block, shim flags,
//! DMA plan validation and GUC_STATUS terminal-state decoding. No MMIO.

// SOFT_SCRATCH parameter indices.
pub const CTL_LOG_PARAMS: usize = 0;
pub const CTL_WA: usize = 1;
pub const CTL_FEATURE: usize = 2;
pub const CTL_DEBUG: usize = 3;
pub const CTL_ADS: usize = 4;
pub const CTL_DEVID: usize = 5;
pub const CTL_MAX_DWORDS: usize = 14;

// Log params bit fields.
// Firmware buffer state occupies one page before the three advertised sections.
const CRASH_PAGES: u32 = 1;
const EVENT_PAGES: u32 = 16;
const CAPTURE_PAGES: u32 = 1;
pub const EVENT_START_PAGE: usize = 1 + CRASH_PAGES as usize;
pub const LOG_PAGES: usize = EVENT_START_PAGE + (EVENT_PAGES + CAPTURE_PAGES) as usize;
pub const LOG_VALID: u32 = 1;
pub const LOG_NOTIFY_ON_HALF_FULL: u32 = 1 << 1;
pub const LOG_CRASH_DUMP: u32 = 0x3 << 4;
pub const LOG_EVENT_DATA: u32 = 0xf << 6;
pub const LOG_STATE_CAPTURE: u32 = 0x3 << 10;
pub const LOG_BUF_ADDR: u32 = 0xfffff << 12;

// Feature bits.
pub const ENABLE_SLPC: u32 = 1 << 2;
pub const ENABLE_LITE_RESTORE: u32 = 1 << 4;

// Debug bits.
pub const LOG_VERBOSITY: u32 = 0x3;
pub const LOG_DISABLED: u32 = 1 << 6;

// ADS bits: ggtt page index lives in bits 21:1.
pub const ADS_ADDR: u32 = 0x1fffff << 1;

// GUC_STATUS fields.
pub const UKERNEL_SHIFT: u32 = 8;
pub const BOOTROM_SHIFT: u32 = 1;
pub const LOAD_STATUS_READY: u32 = 0xf0;

/// Terminal ukernel failure states. Any of these in bits 15:8 means the load
/// can never succeed without another reset.
pub const UKERNEL_FAILURES: &[u32] = &[
    0x02, // ERROR_DEVID_BUILD_MISMATCH
    0x03, // GUC_PREPROD_BUILD_MISMATCH
    0x04, // ERROR_DEVID_INVALID_GUCTYPE
    0x07, // HWCONFIG_ERROR
    0x08, // BOOTROM_VERSION_MISMATCH
    0x60, // DPC_ERROR
    0x70, // EXCEPTION
    0x71, // INIT_DATA_INVALID
    0x73, // MPU_DATA_INVALID
    0x74, // INIT_MMIO_SAVE_RESTORE_INVALID
    0x75, // KLV_WORKAROUND_INIT_ERROR
    0x76, // INVALID_FTR_FLAG
];

/// Terminal bootrom failure states in bits 7:1.
pub const BOOTROM_FAILURES: &[u32] = &[
    0x13, // NO_KEY_FOUND
    0x2b, // PROD_KEY_CHECK_FAILURE
    0x50, // RSA_FAILED
    0x73, // PAVPC_FAILED
    0x74, // WOPCM_FAILED
    0x75, // LOADLOC_FAILED
    0x77, // JUMP_FAILED
    0x79, // RC6CTXCONFIG_FAILED
    0x7a, // MPUMAP_INCORRECT
    0x7e, // EXCEPTION
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LoadState {
    /// GUC_STATUS shows the ukernel ready: the firmware booted.
    Ready,
    /// A terminal failure state; carries the raw status for diagnostics.
    Failed(u32),
    /// Intermediate state; keep polling.
    Progress,
}

/// Decode one GUC_STATUS read. Mirrors xe guc_load_done.
pub fn load_done(status: u32) -> LoadState {
    let ukernel = (status >> UKERNEL_SHIFT) & 0xff;
    let bootrom = (status >> BOOTROM_SHIFT) & 0x7f;
    if ukernel == LOAD_STATUS_READY {
        return LoadState::Ready;
    }
    if UKERNEL_FAILURES.contains(&ukernel) || BOOTROM_FAILURES.contains(&bootrom) {
        return LoadState::Failed(status);
    }
    LoadState::Progress
}

/// Xe-LPG shim flags: the pre-12.50 SRAM/MIA bits do not apply and the
/// post-Xe2 MOCS index does not exist on 12.70.
pub fn shim_flags() -> u32 {
    super::regs::GUC_ENABLE_READ_CACHE_LOGIC
        | super::regs::GUC_ENABLE_READ_CACHE_FOR_SRAM_DATA
        | super::regs::GUC_ENABLE_READ_CACHE_FOR_WOPCM_DATA
        | super::regs::GUC_ENABLE_MIA_CLOCK_GATING
}

/// Log params for a GGTT-resident log buffer. Sizes are in 4 KiB units and
/// the encoded value is units-1; zero means one unit.
pub fn log_params(log_ggtt: u32, crash_units: u32, event_units: u32, capture_units: u32) -> u32 {
    let page = log_ggtt >> 12;
    LOG_VALID
        | (((crash_units - 1) << 4) & LOG_CRASH_DUMP)
        | (((event_units - 1) << 6) & LOG_EVENT_DATA)
        | (((capture_units - 1) << 10) & LOG_STATE_CAPTURE)
        | ((page << 12) & LOG_BUF_ADDR)
}

/// Feature flags for the first proof: lite restore only. SLPC is the xe
/// default on MTL, but platforms that skip GuC power management boot without
/// it, making "no SLPC" a proven-legitimate configuration with far fewer
/// moving parts (no shared-data page, no pc_start handshake).
pub fn feature_flags() -> u32 {
    ENABLE_LITE_RESTORE
}

/// Debug flags: maximum verbosity so the firmware narrates its own boot into
/// the log buffer — essential evidence when hardware bring-up misbehaves.
pub fn debug_flags_verbose() -> u32 {
    3 & LOG_VERBOSITY
}

pub fn ads_flags(ads_ggtt: u32) -> u32 {
    ((ads_ggtt >> 12) << 1) & ADS_ADDR
}

pub fn devid(devid: u16, revid: u8) -> u32 {
    (u32::from(devid) << 16) | u32::from(revid)
}

/// Build the full parameter block: index 0 is written to SOFT_SCRATCH(0) as
/// zero by the hardware path; params[i] land in SOFT_SCRATCH(1+i).
pub fn params(log_ggtt: u32, ads_ggtt: u32, pci_devid: u16, pci_revid: u8) -> [u32; CTL_MAX_DWORDS] {
    let mut out = [0u32; CTL_MAX_DWORDS];
    out[CTL_LOG_PARAMS] = log_params(log_ggtt, CRASH_PAGES, EVENT_PAGES, CAPTURE_PAGES);
    out[CTL_FEATURE] = feature_flags();
    out[CTL_DEBUG] = debug_flags_verbose();
    out[CTL_ADS] = ads_flags(ads_ggtt);
    out[CTL_DEVID] = devid(pci_devid, pci_revid);
    out
}

// ---------------------------------------------------------------------------
// MOCS: xe_mocs.c mtl_mocs_desc. Programmed before GuC boot because firmware
// memory traffic already honors them. On MTL the registers are MCR; plain
// writes are multicast by hardware design.

pub const GLOBAL_MOCS_BASE: u64 = 0x4000;
pub const LNCFCMOCS_BASE: u64 = 0xb020;
pub const MTL_NUM_MOCS: usize = 16;
/// Uncached GO:mem index used for migration/clear traffic on MTL.
pub const MTL_UC_INDEX: u32 = 9;

const IG_PAT: u32 = 1 << 8;
const L4_3_UC: u32 = 3 << 2;
const L4_1_WT: u32 = 1 << 2;
const L3_LKUP: u16 = 1 << 7;
const L3_GLBGO: u16 = 1 << 6;
const L3_3_WB: u16 = 3 << 4;
const L3_1_UC: u16 = 1 << 4;

/// (control, l3cc) pairs; indices 10-13 mirror the unused index 1.
pub const MTL_MOCS: [(u32, u16); MTL_NUM_MOCS] = [
    (0, L3_LKUP | L3_3_WB),                  // 0 error/reserved
    (IG_PAT, L3_LKUP | L3_3_WB),             // 1 cached L3+L4 (unused fill)
    (IG_PAT, L3_LKUP | L3_1_UC),             // 2
    (IG_PAT | L4_3_UC, L3_LKUP | L3_1_UC),   // 3
    (IG_PAT, L3_LKUP | L3_GLBGO | L3_1_UC),  // 4
    (IG_PAT | L4_3_UC, L3_LKUP | L3_GLBGO | L3_1_UC), // 5
    (IG_PAT, L3_1_UC),                       // 6
    (IG_PAT | L4_3_UC, L3_1_UC),             // 7
    (IG_PAT, L3_GLBGO | L3_1_UC),            // 8
    (IG_PAT | L4_3_UC, L3_GLBGO | L3_1_UC),  // 9 uncached GO:mem
    (IG_PAT, L3_LKUP | L3_3_WB),             // 10 unused := idx1
    (IG_PAT, L3_LKUP | L3_3_WB),             // 11
    (IG_PAT, L3_LKUP | L3_3_WB),             // 12
    (IG_PAT, L3_LKUP | L3_3_WB),             // 13
    (IG_PAT | L4_1_WT, L3_LKUP | L3_3_WB),   // 14 display WT
    (IG_PAT, L3_GLBGO | L3_1_UC),            // 15 CCS non-displayable
];

/// Register index/value pairs for the global (per-entry) table.
pub fn mocs_global(index: usize) -> (u64, u32) {
    (
        GLOBAL_MOCS_BASE + index as u64 * 4,
        MTL_MOCS[index].0,
    )
}

/// LNCFCMOCS packs two l3cc values per register, low entry first.
pub fn mocs_lncf(pair: usize) -> (u64, u32) {
    let low = MTL_MOCS[pair * 2].1 as u32;
    let high = MTL_MOCS[pair * 2 + 1].1 as u32;
    (LNCFCMOCS_BASE + pair as u64 * 4, low | (high << 16))
}

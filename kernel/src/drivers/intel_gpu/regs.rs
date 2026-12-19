//! Meteor Lake GT register offsets and bit fields, distilled from the public
//! Intel xe driver behavior. Values are architectural constants, not code.

// PCI command register bits used while enabling the device.
pub const PCI_CMD_MEMORY: u16 = 1 << 1;
pub const PCI_CMD_BUS_MASTER: u16 = 1 << 2;

// Always-on identity and power management.
pub const GMD_ID: u64 = 0xd8c;
pub const FORCEWAKE_GT: u64 = 0xa188;
pub const FORCEWAKE_ACK_GT_MTL: u64 = 0xdfc;
pub const FORCEWAKE_RENDER: u64 = 0xa278;
pub const FORCEWAKE_ACK_RENDER_MTL: u64 = 0xd84;
pub const FORCEWAKE_KERNEL_BIT: u32 = 1;

// PAT indices 0..4 live at 0x4800 + index * 4 on Xe-LPG graphics GTs.
pub const PAT_INDEX_BASE: u64 = 0x4800;
pub const XELPG_PAT_WB_NONCOH: u32 = 0x0;
pub const XELPG_PAT_WT: u32 = 1 << 2;
pub const XELPG_PAT_UC: u32 = 3 << 2;
pub const XELPG_PAT_WB_1WCOH: u32 = 0x2;
pub const XELPG_PAT_WB_2WCOH: u32 = 0x3;

// GuC boot machinery.
pub const GUC_STATUS: u64 = 0xc000;
pub const GS_MIA_IN_RESET: u32 = 1;
pub const GS_BOOTROM_MASK: u32 = 0x7f << 1;
pub const GS_UKERNEL_MASK: u32 = 0xff << 8;
pub const GS_MIA_MASK: u32 = 0x7 << 16;
pub const GS_AUTH_STATUS_MASK: u32 = 0x3 << 30;

pub const GUC_WOPCM_SIZE: u64 = 0xc050;
pub const DMA_GUC_WOPCM_OFFSET: u64 = 0xc340;
pub const GUC_SHIM_CONTROL: u64 = 0xc064;
pub const GUC_SHIM_CONTROL2: u64 = 0xc068;
pub const GUC_ENABLE_MIA_CLOCK_GATING: u32 = 1 << 15;
pub const GUC_ENABLE_READ_CACHE_FOR_WOPCM_DATA: u32 = 1 << 10;
pub const GUC_ENABLE_READ_CACHE_FOR_SRAM_DATA: u32 = 1 << 9;
pub const GUC_ENABLE_READ_CACHE_LOGIC: u32 = 1 << 1;

pub const GT_PM_CONFIG: u64 = 0x13816c;
pub const GT_DOORBELL_ENABLE: u32 = 1;
pub const PMINTRMSK: u64 = 0xa168;
pub const ARAT_EXPIRED_INTRMSK: u32 = 1 << 9;

pub const SOFT_SCRATCH_BASE: u64 = 0xc180;
pub const SOFT_SCRATCH_COUNT: u32 = 16;
pub const UOS_RSA_SCRATCH_BASE: u64 = 0xc200;

pub const DMA_ADDR_0_LOW: u64 = 0xc300;
pub const DMA_ADDR_0_HIGH: u64 = 0xc304;
pub const DMA_ADDR_1_LOW: u64 = 0xc308;
pub const DMA_ADDR_1_HIGH: u64 = 0xc30c;
pub const DMA_ADDRESS_SPACE_WOPCM: u32 = 7 << 16;
pub const DMA_ADDRESS_SPACE_GGTT: u32 = 8 << 16;
pub const DMA_COPY_SIZE: u64 = 0xc310;
pub const DMA_CTRL: u64 = 0xc314;
pub const UOS_MOVE: u32 = 1 << 4;
pub const START_DMA: u32 = 1;

pub const GDRST: u64 = 0x941c;
pub const GRDOM_GUC: u32 = 1 << 3;

pub const GUC_TLB_INV_CR: u64 = 0xcee8;
pub const GUC_TLB_INV_CR_INVALIDATE: u32 = 1;

pub const DIST_DBS_POPULATED: u64 = 0xd08;

// MMIO transport: 4 scratch dwords carry an HXG message each way.
pub const VF_SW_FLAG_BASE: u64 = 0x190240;
pub const VF_SW_FLAG_COUNT: u32 = 4;
pub const GUC_HOST_INTERRUPT: u64 = 0x1901f0;

// Engine MMIO bases.
pub const RENDER_RING_BASE: u32 = 0x02000;
pub const BLT_RING_BASE: u32 = 0x22000;

/// Xe-LPG GGTT allocation starts at the static MTL WOPCM ceiling, not the
/// locked size: the boot ROM cannot DMA from lower GGTT addresses.
pub const ALLOC_START: u64 = 4 << 20;

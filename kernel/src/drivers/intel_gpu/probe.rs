//! Gated MTL MMIO operations. Callers must enable PCI memory space and retain
//! the Forcewake guard for every WOPCM register read.
use super::{
    ggtt::{self, EntryTable, FirmwareMapping, Layout, ProbeError},
    read_register,
    wopcm::{Error as WopcmError, Wopcm},
    write_register, WopcmFailure,
};
use crate::{arch::pic_pit, mm::paging};
use core::sync::atomic::{fence, Ordering};

const FORCEWAKE_GT: u64 = 0xa188;
const FORCEWAKE_ACK_GT_MTL: u64 = 0xdfc;
const GUC_WOPCM_SIZE: u64 = 0xc050;
const DMA_GUC_WOPCM_OFFSET: u64 = 0xc340;
const GUC_SHIM_CONTROL2: u64 = 0xc068;
const ACK_TIMEOUT_MS: u64 = 50;

pub struct Forcewake {
    base: u64,
}

impl Forcewake {
    pub fn acquire(base: u64) -> Result<Self, WopcmFailure> {
        let ack = read_register(base, FORCEWAKE_ACK_GT_MTL);
        // Never steal or release another owner's request. The simple probe
        // also declines the kernel-fallback sequence used by Linux.
        if ack == u32::MAX {
            return Err(WopcmFailure::UnreadableAck);
        }
        if ack & 1 != 0 {
            return Err(WopcmFailure::ForcewakeBusy);
        }
        // REG_MASKED_FIELD_ENABLE(FORCEWAKE_KERNEL), bit zero.
        write_register(base, FORCEWAKE_GT, 0x0001_0001);
        fence(Ordering::SeqCst);
        let start = pic_pit::uptime_ms();
        loop {
            let ack = read_register(base, FORCEWAKE_ACK_GT_MTL);
            if ack != u32::MAX && ack & 1 != 0 {
                return Ok(Self { base });
            }
            if ack == u32::MAX || pic_pit::uptime_ms().saturating_sub(start) > ACK_TIMEOUT_MS {
                write_register(base, FORCEWAKE_GT, 0x0001_0000);
                return Err(if ack == u32::MAX {
                    WopcmFailure::UnreadableAck
                } else {
                    WopcmFailure::ForcewakeTimeout
                });
            }
            core::hint::spin_loop();
        }
    }
}

impl Drop for Forcewake {
    fn drop(&mut self) {
        // REG_MASKED_FIELD_DISABLE(FORCEWAKE_KERNEL). Linux does not wait
        // for acknowledgement on release; the hardware can enter RC6.
        write_register(self.base, FORCEWAKE_GT, 0x0001_0000);
        fence(Ordering::SeqCst);
    }
}

pub fn read_wopcm(base: u64, _awake: &Forcewake) -> Result<Wopcm, WopcmError> {
    Wopcm::parse(
        read_register(base, GUC_WOPCM_SIZE),
        read_register(base, DMA_GUC_WOPCM_OFFSET),
        read_register(base, GUC_SHIM_CONTROL2),
    )
}

struct MmioEntries {
    base: u64,
    count: u32,
}

impl MmioEntries {
    fn new(mmio_base: u64, layout: Layout) -> Option<Self> {
        if layout.table_bytes == 0
            || layout.table_bytes & 0xfff != 0
            || ggtt::TABLE_OFFSET + u64::from(layout.table_bytes) > (16 << 20)
            || u64::from(layout.table_bytes) / 8 != u64::from(layout.entries())
        {
            return None;
        }
        let physical = mmio_base.checked_add(ggtt::TABLE_OFFSET)?;
        physical.checked_add(u64::from(layout.table_bytes))?;
        let base = paging::map_mmio(physical, layout.table_bytes as usize);
        Some(Self {
            base,
            count: layout.entries(),
        })
    }

    fn address(&self, index: u32) -> Option<u64> {
        if index >= self.count {
            return None;
        }
        self.base.checked_add(u64::from(index) * 8)
    }
}

impl EntryTable for MmioEntries {
    fn read(&mut self, index: u32) -> Option<u64> {
        let address = self.address(index)?;
        Some(unsafe { core::ptr::read_volatile(address as *const u64) })
    }

    fn write(&mut self, index: u32, value: u64) -> bool {
        let Some(address) = self.address(index) else {
            return false;
        };
        unsafe { core::ptr::write_volatile(address as *mut u64, value) };
        true
    }
}

pub fn probe_ggtt(
    mmio_base: u64,
    layout: Layout,
    mapping: &FirmwareMapping,
    physical: u64,
) -> Result<ggtt::ProbeResult, ProbeError> {
    let mut entries = MmioEntries::new(mmio_base, layout).ok_or(ProbeError::OutOfBounds)?;
    ggtt::probe_firmware_entry(&mut entries, layout, mapping, physical)
}

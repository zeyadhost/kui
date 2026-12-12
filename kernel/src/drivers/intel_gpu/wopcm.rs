//! Pure parser for MTL's firmware-locked WOPCM registers.
use super::{
    firmware::Info,
    ggtt::{BootstrapPlan, Layout},
};

const OFFSET_VALID: u32 = 1;
const OFFSET_MASK: u32 = 0x3ffff << 14;
const SIZE_LOCKED: u32 = 1;
const SIZE_MASK: u32 = 0xfffff << 12;
const SHIM_PRIVILEGED: u32 = 1 << 29;
const MAX_WOPCM_BYTES: u32 = 8 << 20;
const GUC_RESERVED_BYTES: u32 = 24 << 10; // 16 KiB + 8 KiB stack.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    NotLocked,
    InvalidLayout,
    FirmwareDoesNotFit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Wopcm {
    pub guc_base: u32,
    pub guc_bytes: u32,
    /// Diagnostic only. Firmware can lock a valid layout before deprivileging GuC.
    pub guc_privileged: bool,
}

impl Wopcm {
    pub fn parse(size: u32, offset: u32, shim_control2: u32) -> Result<Self, Error> {
        if size & SIZE_LOCKED == 0 || offset & OFFSET_VALID == 0 {
            return Err(Error::NotLocked);
        }
        let guc_base = offset & OFFSET_MASK;
        let guc_bytes = size & SIZE_MASK;
        let end = guc_base.checked_add(guc_bytes);
        if guc_base == 0
            || guc_base & 0x3fff != 0
            || guc_bytes < 32 << 10
            || guc_bytes & 0xfff != 0
            || end.is_none_or(|end| end > MAX_WOPCM_BYTES)
        {
            return Err(Error::InvalidLayout);
        }
        Ok(Self {
            guc_base,
            guc_bytes,
            guc_privileged: shim_control2 & SHIM_PRIVILEGED != 0,
        })
    }

    /// GuC address-space allocations start at GuC WOPCM size, not its base.
    pub fn pin_bias(&self) -> u32 {
        self.guc_bytes.max(4096)
    }

    pub fn bootstrap(&self, layout: Layout, info: &Info) -> Result<BootstrapPlan, Error> {
        let required = u32::try_from(info.upload_bytes)
            .ok()
            .and_then(|bytes| bytes.checked_add(GUC_RESERVED_BYTES))
            .ok_or(Error::FirmwareDoesNotFit)?;
        if required > self.guc_bytes {
            return Err(Error::FirmwareDoesNotFit);
        }
        BootstrapPlan::new(layout, self.pin_bias(), info).ok_or(Error::InvalidLayout)
    }
}

// SPDX-License-Identifier: MIT
//! Keep the INIT-to-REGULAR transition and final teardown on one stop policy.
use super::firmware::Result;
use alloc::format;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Readback {
    pub id: u32,
    pub command_status: u32,
}

impl Readback {
    pub(super) fn contained(self) -> bool {
        // PCI Command bit 2 is Bus Master Enable. A missing function or a
        // failed config read cannot certify that this radio stopped.
        self.id == 0x24f38086 && self.command_status & 4 == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DmaFault {
    pub reset: u32,
    pub attempts: [Readback; 2],
}

impl DmaFault {
    pub fn report(self, mut log: impl FnMut(&str)) {
        log("wifi: HALT - cannot verify DMA off. Ring and firmware pages reserved.");
        log(&format!(
            "wifi: CSR_RESET (BAR0+0x20)={:08x}  STOP_MASTER bit 9, MASTER_DISABLED bit 8",
            self.reset
        ));
        for (i, r) in self.attempts.iter().enumerate() {
            log(&format!(
                "wifi: #{} PCI ID[0x00]={:08x} COMMAND/STATUS[0x04]={:08x} BME(bit 2)={}",
                i + 1,
                r.id,
                r.command_status,
                (r.command_status >> 2) & 1
            ));
        }
        log("wifi: Power off, then reboot into plain kui. This resets the radio and skips the probe.");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopError {
    Contained(&'static str),
    Unconfirmed(DmaFault),
}

impl From<&'static str> for StopError {
    fn from(reason: &'static str) -> Self {
        Self::Contained(reason)
    }
}

impl StopError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Contained(why) => why,
            Self::Unconfirmed(_) => "PCI bus master disable unconfirmed",
        }
    }
}

#[derive(Default)]
pub struct Shutdown {
    // An unsuccessful INIT stop is terminal. The outer cleanup must see
    // the original result without repeating shutdown or recycling pages.
    failure: Option<StopError>,
}

impl Shutdown {
    pub fn failed(&self) -> bool {
        self.failure.is_some()
    }

    pub fn stop(
        &mut self,
        idle: impl FnOnce() -> (Result<()>, u32),
        mut disable: impl FnMut() -> Readback,
        reset_radio: impl FnOnce() -> core::result::Result<(), StopError>,
    ) -> core::result::Result<(), StopError> {
        if let Some(error) = self.failure {
            return Err(error);
        }
        let (idle, reset) = idle();
        // Even a STOP_MASTER timeout must reach the PCI command readback.
        let first = disable();
        let last = if first.contained() { first } else { disable() };
        let result = if !last.contained() {
            Err(StopError::Unconfirmed(DmaFault {
                reset,
                attempts: [first, last],
            }))
        } else if last.command_status & 2 == 0 {
            Err(StopError::Contained("PCI memory decoding off"))
        } else {
            idle.map_err(StopError::Contained)
                .and_then(|()| reset_radio())
        };
        self.failure = result.err();
        result
    }
}

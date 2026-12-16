// SPDX-License-Identifier: MIT
//! Boot hands one associated station to the existing Ethernet stack. The
//! holder owns the DMA arena until stop verifies PCI bus mastering is off.
use super::{firmware::Result, ipv4::DhcpMessage, shutdown::StopError};
use crate::arch::gdt_idt::without_interrupts;
use alloc::{boxed::Box, string::String};
use core::fmt::Write;
use spin::Mutex;

pub(super) trait Device: Send {
    fn send(&mut self, frame: &[u8]) -> Result<()>;
    fn recv(&mut self, frame: &mut [u8]) -> Result<usize>;
    fn stop(&mut self) -> core::result::Result<(), StopError>;
}

struct Active {
    mac: [u8; 6],
    lease: DhcpMessage,
    device: Box<dyn Device>,
}
static ACTIVE: Mutex<Option<Active>> = Mutex::new(None);

pub(super) fn attach(mac: [u8; 6], lease: DhcpMessage, device: Box<dyn Device>) {
    // Only the single boot CPU may bind the device, before tasks start.
    let mut slot = ACTIVE.lock();
    if slot.is_some() {
        crate::fatal(format_args!("wifi: duplicate DMA owner"));
    }
    *slot = Some(Active { mac, lease, device });
}

pub(crate) fn configuration() -> Option<([u8; 6], DhcpMessage)> {
    without_interrupts(|| ACTIVE.lock().as_ref().map(|a| (a.mac, a.lease)))
}

pub(crate) fn link_up() -> bool {
    without_interrupts(|| ACTIVE.lock().is_some())
}

fn retire(mut active: Active) {
    match active.device.stop() {
        Ok(()) => crate::serial_println!("wifi: desktop disconnected, DMA off"),
        Err(StopError::Contained(why)) => {
            crate::serial_println!("wifi: {why}, PCI master off, DMA arena retained")
        }
        Err(StopError::Unconfirmed(fault)) => {
            let mut report = String::new();
            fault.report(|line| {
                let _ = writeln!(report, "{line}");
            });
            crate::fatal(format_args!("{report}"))
        }
    }
}

pub(crate) fn shutdown() {
    without_interrupts(|| {
        if let Some(active) = ACTIVE.lock().take() {
            retire(active);
        }
    });
}

// The socket paths and the boot CPU's polling loop share one ring. Neither
// calls back into net while holding this lock. TX waits are bounded by TSC.
fn with_device<T>(op: impl FnOnce(&mut dyn Device) -> Result<T>) -> Option<T> {
    without_interrupts(|| {
        let mut slot = ACTIVE.lock();
        match op(slot.as_mut()?.device.as_mut()) {
            Ok(value) => Some(value),
            Err(why) => {
                crate::serial_println!("wifi: Intel 8260 offline: {why}");
                if let Some(active) = slot.take() {
                    retire(active);
                }
                None
            }
        }
    })
}

pub(crate) fn send(frame: &[u8]) -> bool {
    with_device(|d| d.send(frame)).is_some()
}
pub(crate) fn recv(frame: &mut [u8]) -> Option<usize> {
    with_device(|d| d.recv(frame)).filter(|n| *n != 0)
}

// SPDX-License-Identifier: MIT
//! Boot or the native panel hands one associated station to the IPv4 stack. The
//! holder owns the DMA arena until stop verifies PCI bus mastering is off.
pub(crate) use super::survey::{Row, Security};
use super::{firmware::Result, ipv4::DhcpMessage, shutdown::StopError};
use super::{Operation, Outcome};
use crate::arch::gdt_idt::without_interrupts;
use crate::drivers::pci::PciDevice;
use alloc::{boxed::Box, string::String, vec::Vec};
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, Ordering};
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

// After desktop handoff there is no synchronous panel log callback.
// Retain one sanitized notice for the next desktop frame, even if minimized.
static LINK_ERROR: Mutex<Option<&'static str>> = Mutex::new(None);
pub(crate) fn take_link_error() -> Option<&'static str> {
    without_interrupts(|| LINK_ERROR.lock().take())
}

static CHUB_LINE: Mutex<Option<String>> = Mutex::new(None);
pub(super) fn record_chub(line: &str) {
    crate::serial_println!("{line}");
    *CHUB_LINE.lock() = Some(line.into());
}
pub(crate) fn take_chub() -> Option<String> {
    without_interrupts(|| CHUB_LINE.lock().take())
}

pub(super) fn attach(mac: [u8; 6], lease: DhcpMessage, device: Box<dyn Device>) {
    // Only the boot CPU binds a device, during startup or a panel join.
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
    // ACTIVE has already been taken. A successful stop zeros and frees
    // the rings, then dropping Active erases the station keys. Only a
    // quarantined arena forbids another manual association this boot.
    match active.device.stop() {
        Ok(()) => crate::serial_println!("wifi: desktop disconnected, DMA off"),
        Err(StopError::Contained(why)) => {
            quarantine();
            crate::serial_println!("wifi: {why}, PCI master off, DMA arena retained")
        }
        Err(StopError::Unconfirmed(fault)) => halt(fault),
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
                *LINK_ERROR.lock() = Some(why);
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

static QUARANTINED: AtomicBool = AtomicBool::new(false);
static SCAN: Mutex<Vec<Row>> = Mutex::new(Vec::new());
static ASSOCIATED: Mutex<Option<Row>> = Mutex::new(None);

pub(super) fn quarantine() {
    QUARANTINED.store(true, Ordering::Release);
}

pub(crate) fn quarantined() -> bool {
    QUARANTINED.load(Ordering::Acquire)
}

pub(super) fn scanned(rows: Vec<Row>) {
    *SCAN.lock() = rows;
}

pub(super) fn connected(row: Row) {
    *ASSOCIATED.lock() = Some(row);
}

pub(crate) fn take_scan() -> (Vec<Row>, Option<Row>) {
    (core::mem::take(&mut *SCAN.lock()), ASSOCIATED.lock().take())
}

pub(crate) fn panel_boot() -> bool {
    crate::wifi_desktop()
        && crate::boot_argument(b"wifi-wpa2=panel")
        && !crate::boot_argument(b"wifi-wpa2=prompt")
}

pub(crate) fn available() -> bool {
    crate::wifi_desktop()
        && (panel_boot() || crate::boot_argument(b"wifi-wpa2=prompt"))
        && ![
            b"wifi-log=online".as_slice(),
            b"wifi-log=usb",
            b"wifi-monid=prompt",
            b"wifi-gateway=pair",
            b"wifi-https=check",
        ]
        .iter()
        .any(|flag| crate::boot_argument(flag))
}

// A scan is a complete disposable firmware session. Start fresh for a join:
// the device's timing data and the scan GP2 are stale after human input.
pub(crate) fn request(
    devices: &[PciDevice],
    join: Option<(&Row, &mut [u8])>,
    log: &mut super::Log,
) -> Result<()> {
    if !available() || quarantined() || link_up() {
        return Err("Restart to begin a new Wi-Fi session");
    }
    if crate::home::with(|fs| Ok(fs.status() == "persistent")) != Ok(true) {
        return Err("A mounted tagged /home is required");
    }
    let operation = match join {
        None => Operation::Scan,
        Some((row, password)) => {
            if row.security != Security::Wpa2 {
                return Err("Only WPA2-PSK with CCMP is supported");
            }
            Operation::Join(
                super::prompt::credentials(row.name.clone(), password)?,
                row.identity,
            )
        }
    };
    let result = execute(devices, operation, log);
    if let Err(why) = result {
        log(&alloc::format!("wifi: panel stopped: {why}"));
    }
    result
}

fn execute(devices: &[PciDevice], operation: Operation, log: &mut super::Log) -> Result<()> {
    let dev = devices
        .iter()
        .find(|p| (p.vendor_id, p.device_id, p.class_code, p.subclass) == (0x8086, 0x24f3, 2, 0x80))
        .ok_or("Intel 8260 not detected")?;
    // Never forward the display-only network name or user input to serial.
    match super::attempt(dev, super::Timer::new()?, operation, &mut |line, _| {
        if !line.is_empty() {
            log(line);
        }
    }) {
        Ok(Outcome::Complete) => Ok(()),
        Ok(Outcome::HandshakeFailed(why) | Outcome::NetworkFailed(why))
        | Err(StopError::Contained(why)) => Err(why),
        Err(StopError::Unconfirmed(fault)) => halt(fault),
    }
}

fn halt(fault: super::shutdown::DmaFault) -> ! {
    let mut report = String::new();
    fault.report(|line| {
        let _ = writeln!(report, "{line}");
    });
    crate::fatal(format_args!("{report}"))
}

//! Read-only native Intel Meteor Lake discovery and GuC image validation.
//!
//! This stage deliberately does not reset the GT, enable bus mastering, write
//! GGTT entries, load firmware or submit commands. Those operations stay
//! disabled until their hardware prerequisites have physical verification.
mod firmware;
mod model;

pub use firmware::Info as GuCInfo;
pub use model::IpVersion;

use super::pci::PciDevice;
use crate::mm::paging;
use core::{
    ptr::read_volatile,
    sync::atomic::{fence, Ordering},
};
use spin::Once;

const BAR0_MMIO_BYTES: u64 = 16 << 20;
const BAR2_MIN_APERTURE_BYTES: u64 = 256 << 20;
const GMD_ID_GRAPHICS: u64 = 0xd8c;
const GMD_ID_MEDIA: u64 = 0x380000 + 0xd8c;

#[derive(Clone, Copy, Debug)]
pub enum FirmwareStatus {
    Missing,
    Invalid,
    Ready(GuCInfo),
}

#[derive(Clone, Copy, Debug)]
pub struct Inventory {
    pub device_id: u16,
    pub revision: u8,
    pub mmio_base: u64,
    pub aperture_base: u64,
    pub graphics: Option<IpVersion>,
    pub media: Option<IpVersion>,
    pub firmware: FirmwareStatus,
}

static INVENTORY: Once<Inventory> = Once::new();

pub fn init(devices: &[PciDevice], guc_bytes: Option<&'static [u8]>) -> Option<Inventory> {
    let dev = devices.iter().find(|dev| {
        model::is_meteor_lake(dev.vendor_id, dev.device_id, dev.class_code, dev.subclass)
    })?;
    let firmware = match guc_bytes {
        None => FirmwareStatus::Missing,
        Some(bytes) => match firmware::GuC::parse_meteor_lake(bytes) {
            Ok(guc) => FirmwareStatus::Ready(guc.info()),
            Err(_) => FirmwareStatus::Invalid,
        },
    };
    let mmio = dev.read_bar(0);
    let aperture = dev.read_bar(2);
    let mut status = Inventory {
        device_id: dev.device_id,
        revision: dev.read32(0x08) as u8,
        mmio_base: mmio.base,
        aperture_base: aperture.base,
        graphics: None,
        media: None,
        firmware,
    };
    // Linux validates these Gen8+ BAR layouts before using the GGTT. Do not
    // touch even read-only registers through an unexpected PCI aperture.
    if !mmio.is_io
        && !aperture.is_io
        && mmio.base & (BAR0_MMIO_BYTES - 1) == 0
        && aperture.base & (BAR2_MIN_APERTURE_BYTES - 1) == 0
    {
        let command = dev.read32(0x04) as u16;
        if command & 2 == 0 {
            dev.write32(0x04, u32::from(command) | 2);
        }
        fence(Ordering::SeqCst);
        if dev.read32(0x04) & 2 != 0 {
            let graphics = read_register(mmio.base, GMD_ID_GRAPHICS);
            let media = read_register(mmio.base, GMD_ID_MEDIA);
            // Wa_22012778468: early MTL can report zero for graphics GMD_ID.
            status.graphics = IpVersion::from_gmd(graphics).or_else(|| {
                (graphics == 0).then_some(IpVersion {
                    architecture: 12,
                    release: 70,
                    step: 0,
                })
            });
            status.media = IpVersion::from_gmd(media);
        }
        fence(Ordering::SeqCst);
        if command & 2 == 0 {
            dev.write32(0x04, u32::from(command));
        }
    }
    let status = *INVENTORY.call_once(|| status);
    crate::serial_println!(
        "[intel-gpu] Meteor Lake {:04x} rev {:02x}, MMIO {:#x}, aperture {:#x}",
        status.device_id,
        status.revision,
        status.mmio_base,
        status.aperture_base
    );
    match (status.graphics, status.media) {
        (Some(graphics), media) => crate::serial_println!(
            "[intel-gpu] graphics IP {}.{} step {}, media IP {}",
            graphics.architecture,
            graphics.release,
            graphics.step,
            media.map_or_else(|| "unavailable".into(), |ip| {
                alloc::format!("{}.{} step {}", ip.architecture, ip.release, ip.step)
            })
        ),
        (None, _) => crate::serial_println!("[intel-gpu] always-on GMD_ID probe failed"),
    }
    match status.firmware {
        FirmwareStatus::Ready(info) => crate::serial_println!(
            "[intel-gpu] GuC {}.{}.{} submission {}.{}.{}, upload {} bytes, RSA {} bytes in {}",
            info.version.major,
            info.version.minor,
            info.version.patch,
            info.submission.major,
            info.submission.minor,
            info.submission.patch,
            info.upload_bytes,
            info.rsa_bytes,
            if info.rsa_location == firmware::RsaLocation::Ggtt {
                "GGTT"
            } else {
                "registers"
            }
        ),
        FirmwareStatus::Missing => crate::serial_println!("[intel-gpu] GuC firmware missing"),
        FirmwareStatus::Invalid => crate::serial_println!("[intel-gpu] GuC firmware rejected"),
    }
    crate::serial_println!("[intel-gpu] native execution disabled; CPU rendering active");
    Some(status)
}

pub fn inventory() -> Option<Inventory> {
    INVENTORY.get().copied()
}

fn read_register(base: u64, offset: u64) -> u32 {
    let Some(physical) = base.checked_add(offset) else {
        return u32::MAX;
    };
    let address = paging::map_mmio(physical, 4);
    unsafe { read_volatile(address as *const u32) }
}

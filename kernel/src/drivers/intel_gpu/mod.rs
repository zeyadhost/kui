//! Native Intel Meteor Lake discovery with explicitly gated hardware probes.
//!
//! The default boot does not reset the GT, enable bus mastering, acquire
//! forcewake, write GGTT entries, load firmware or submit commands. Even the
//! opt-in GGTT probe restores its single entry and never enables DMA.
mod ads;
mod bootseq;
mod blt_vm;
mod exec;
pub use exec::{BackBuffer, Scanout};

pub use exec::{acceleration_ready, blit_frame, late_display_write};
mod firmware;
mod ggtt;
mod hxg;
mod lrc;
mod mi;
mod model;
mod probe;
mod regs;
mod spans;
mod staging;
mod wopcm;

pub use firmware::Info as GuCInfo;
pub use ggtt::{BootstrapPlan, FirmwareMapping, Layout as GgttLayout, ProbeError};
pub use model::IpVersion;
pub use wopcm::{Error as WopcmError, Wopcm};

use super::pci::PciDevice;
use crate::mm::paging;
use core::{
    ptr::{read_volatile, write_volatile},
    sync::atomic::{fence, Ordering},
};
use spin::Once;
use staging::StagedBuffers;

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

#[derive(Clone, Copy, Debug, Default)]
pub struct ProbeOptions {
    pub wopcm: bool,
    pub ggtt: bool,
    /// Load the GuC firmware and bring up CT. Implies WOPCM access, PCI
    /// memory space and bus mastering staying enabled, forcewake held.
    pub guc_boot: bool,
    /// Everything in guc_boot plus one copy-engine batch whose writes are
    /// verified byte-exact by the CPU. The non-negotiable hardware proof.
    pub guc_exec: bool,
    /// Linear scanout memory for the visible fill stage, when the boot
    /// framebuffer is available. Foreign memory: never allocated or freed.
    pub scanout: Option<exec::Scanout>,
    /// The compositor back buffer for copy acceleration. Its pages are
    /// inserted pre-boot; the allocation must never move afterwards.
    pub back: Option<exec::BackBuffer>,
}

#[derive(Clone, Copy, Debug)]
pub enum WopcmFailure {
    UnreadableAck,
    ForcewakeBusy,
    ForcewakeTimeout,
    Invalid(WopcmError),
}

#[derive(Clone, Debug)]
pub struct Inventory {
    pub device_id: u16,
    pub revision: u8,
    pub mmio_base: u64,
    pub gmch: u32,
    pub aperture_base: u64,
    pub graphics: Option<IpVersion>,
    pub media: Option<IpVersion>,
    pub firmware: FirmwareStatus,
    pub ggtt: Option<GgttLayout>,
    pub firmware_mapping: Option<FirmwareMapping>,
    pub bootstrap_capacity: bool,
    pub staged: bool,
    pub wopcm_requested: bool,
    pub wopcm: Option<Wopcm>,
    pub wopcm_failure: Option<WopcmFailure>,
    pub bootstrap: Option<BootstrapPlan>,
    pub ggtt_requested: bool,
    pub ggtt_probe: Option<Result<ggtt::ProbeResult, ProbeError>>,
    pub guc_exec_attempted: bool,
    pub guc_proof: Option<alloc::string::String>,
}

static INVENTORY: Once<Inventory> = Once::new();
static STAGED: Once<StagedBuffers> = Once::new();
static EVIDENCE: spin::Mutex<alloc::vec::Vec<alloc::string::String>> =
    spin::Mutex::new(alloc::vec::Vec::new());

/// Append one evidence line from the exec path; mirrored to serial by callers.
pub(crate) fn evidence_push(line: alloc::string::String) {
    let mut lines = EVIDENCE.lock();
    if lines.len() < 240 {
        lines.push(line);
    }
}

/// Exec-path evidence for on-screen capture on hardware without a serial port.
pub fn evidence() -> alloc::vec::Vec<alloc::string::String> {
    EVIDENCE.lock().clone()
}

/// Persist evidence to the writable home volume so a hardware run can be
/// documented after the desktop comes up. Best effort: never fails boot.
pub fn flush_evidence() {
    let lines = EVIDENCE.lock().clone();
    if lines.is_empty() {
        return;
    }
    let mut text = alloc::string::String::new();
    for line in &lines {
        text.push_str(line);
        text.push('\n');
    }
    let _ = crate::home::with(|fs| {
        let handle = fs.open("/home/intel-gpu-proof.txt", 1 | 64 | 512, 0o644, 1000)?;
        fs.write(&handle, text.as_bytes())?;
        Ok(())
    });
}

impl Inventory {
    /// Keep the short boot and Hardware readouts consistent on machines without serial.
    pub fn probe_summary(&self) -> alloc::string::String {
        let wopcm = match self.wopcm_failure {
            Some(WopcmFailure::UnreadableAck) => "no-ack",
            Some(WopcmFailure::ForcewakeBusy) => "wake-busy",
            Some(WopcmFailure::ForcewakeTimeout) => "wake-timeout",
            Some(WopcmFailure::Invalid(WopcmError::NotLocked)) => "unlocked",
            Some(WopcmFailure::Invalid(WopcmError::InvalidLayout)) => "bad-layout",
            Some(WopcmFailure::Invalid(WopcmError::FirmwareDoesNotFit)) => "too-small",
            None if self.wopcm.is_some() => "ok",
            None if self.wopcm_requested => "not-run",
            None => "off",
        };
        let ggtt = match self.ggtt_probe {
            Some(Ok(result)) => &alloc::format!("restored +{}", result.page_offset),
            Some(Err(ProbeError::RestoreFailed)) => "RESTORE-FAIL",
            Some(Err(ProbeError::Occupied {
                present,
                longest_free,
                uniform,
            })) => {
                if uniform {
                    if present == 0 {
                        "uniform-invalid"
                    } else {
                        "uniform-present"
                    }
                } else {
                    &alloc::format!("busy {present}P/{longest_free}Z")
                }
            }
            Some(Err(ProbeError::Unreadable)) => "unreadable",
            Some(Err(ProbeError::Changed)) => "changed",
            Some(Err(ProbeError::OutOfBounds)) => "bad-range",
            Some(Err(ProbeError::WriteFailed)) => "write-fail",
            Some(Err(ProbeError::ReadbackMismatch)) => "mismatch",
            None if self.ggtt_requested => "not-run",
            None => "off",
        };
        match (self.wopcm, self.wopcm_failure) {
            (Some(locked), None) => {
                alloc::format!("WOPCM {wopcm} {} KiB   GGTT {ggtt}", locked.guc_bytes >> 10)
            }
            _ => alloc::format!("WOPCM {wopcm}   GGTT {ggtt}"),
        }
    }
}

pub fn init(
    devices: &[PciDevice],
    guc_bytes: Option<&'static [u8]>,
    options: ProbeOptions,
) -> Option<Inventory> {
    let dev = devices.iter().find(|dev| {
        model::is_meteor_lake(dev.vendor_id, dev.device_id, dev.class_code, dev.subclass)
    })?;
    let parsed = guc_bytes.and_then(|bytes| firmware::GuC::parse_meteor_lake(bytes).ok());
    let firmware = match (guc_bytes, parsed) {
        (None, _) => FirmwareStatus::Missing,
        (Some(_), None) => FirmwareStatus::Invalid,
        (Some(_), Some(guc)) => FirmwareStatus::Ready(guc.info()),
    };
    let mmio = dev.read_bar(0);
    let aperture = dev.read_bar(2);
    // Every supported device is graphics IP 12.70, where xe sizes the GGTT
    // as a fixed 8 MiB table / 4 GiB aperture regardless of what GMCH
    // reports; the register value is evidence, not a sizing input.
    let gmch = dev.read32(0x50);
    let ggtt = Some(GgttLayout::meteor_lake());
    let firmware_mapping = match (ggtt, firmware) {
        (Some(layout), FirmwareStatus::Ready(info)) => FirmwareMapping::new(layout, &info),
        _ => None,
    };
    // Linux accepts pre-locked WOPCM layouts up to 8 MiB. If a plan fits at
    // that maximum bias, the actual smaller locked bias has enough room too.
    let bootstrap_capacity = match (ggtt, firmware) {
        (Some(layout), FirmwareStatus::Ready(info)) => {
            BootstrapPlan::new(layout, 8 << 20, &info).is_some()
        }
        _ => false,
    };
    let mut status = Inventory {
        device_id: dev.device_id,
        gmch,
        revision: dev.read32(0x08) as u8,
        mmio_base: mmio.base,
        aperture_base: aperture.base,
        graphics: None,
        media: None,
        firmware,
        ggtt,
        firmware_mapping,
        bootstrap_capacity,
        staged: false,
        wopcm_requested: options.wopcm || options.ggtt,
        wopcm: None,
        wopcm_failure: None,
        bootstrap: None,
        ggtt_requested: options.ggtt,
        ggtt_probe: None,
        guc_exec_attempted: false,
        guc_proof: None,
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
            if status.wopcm_requested {
                let result = probe::Forcewake::acquire(mmio.base).and_then(|awake| {
                    probe::read_wopcm(mmio.base, &awake).map_err(WopcmFailure::Invalid)
                });
                match result {
                    Ok(locked) => {
                        status.wopcm = Some(locked);
                        if let (Some(layout), FirmwareStatus::Ready(info)) = (ggtt, firmware) {
                            match locked.bootstrap(layout, &info) {
                                Ok(plan) => status.bootstrap = Some(plan),
                                Err(error) => {
                                    status.wopcm_failure = Some(WopcmFailure::Invalid(error));
                                }
                            }
                        }
                    }
                    Err(error) => status.wopcm_failure = Some(error),
                }
            }
        }
        fence(Ordering::SeqCst);
        if command & 2 == 0 {
            dev.write32(0x04, u32::from(command));
        }
    }
    // Only pin and populate RAM here. Before a future DMA submission, the
    // driver must clean CPU caches, read the locked WOPCM bias, and verify
    // every GGTT write by readback while the device is still quiescent.
    if STAGED.get().is_none() && status.bootstrap_capacity && status.graphics.is_some() {
        if let (Some(mapping), Some(guc)) = (status.firmware_mapping, parsed) {
            if let Some(buffers) = StagedBuffers::new(&mapping, &guc) {
                STAGED.call_once(|| buffers);
            }
        }
    }
    status.staged = STAGED.get().is_some();
    if options.ggtt && status.staged && status.bootstrap.is_some() {
        if let (Some(layout), Some(mapping), Some(buffers)) =
            (status.ggtt, status.firmware_mapping, STAGED.get())
        {
            // The GGTT is an uncached MMIO table, not a GT register domain.
            // Probe one invalid entry and restore it without enabling DMA.
            let command = dev.read32(0x04) as u16;
            if command & 2 == 0 {
                dev.write32(0x04, u32::from(command) | 2);
            }
            fence(Ordering::SeqCst);
            if dev.read32(0x04) & 2 != 0 {
                status.ggtt_probe = Some(probe::probe_ggtt(
                    mmio.base,
                    layout,
                    &mapping,
                    buffers.firmware_physical,
                ));
            }
            fence(Ordering::SeqCst);
            if command & 2 == 0 {
                dev.write32(0x04, u32::from(command));
            }
        }
    }
    if options.guc_boot || options.guc_exec {
        status.guc_exec_attempted = true;
        let outcome = attempt_guc_exec(dev, &status, parsed, options);
        status.guc_proof = Some(outcome);
    }
    let status = INVENTORY.call_once(|| status).clone();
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
            media.map_or_else(
                || "unavailable".into(),
                |ip| { alloc::format!("{}.{} step {}", ip.architecture, ip.release, ip.step) }
            )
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
    match status.ggtt {
        Some(layout) => crate::serial_println!(
            "[intel-gpu] GGTT {} MiB, {} entries, {} KiB table at BAR0 + 8 MiB",
            layout.address_bytes >> 20,
            layout.entries(),
            layout.table_bytes >> 10
        ),
        None => crate::serial_println!("[intel-gpu] GGTT size unavailable"),
    }
    if let Some(mapping) = status.firmware_mapping {
        crate::serial_println!(
            "[intel-gpu] GuC DMA plan source {:#x}, {} pages, {} bytes; DMA disabled",
            mapping.dma.source_ggtt,
            mapping.image.pages(),
            mapping.dma.copy_bytes
        );
    }
    if let Some(buffers) = STAGED.get() {
        crate::serial_println!(
            "[intel-gpu] staged GuC at {:#x} ({} pages), RSA at {:#x}, scratch at {:#x}",
            buffers.firmware_physical,
            buffers.firmware_pages,
            buffers.rsa_physical,
            buffers.scratch_physical
        );
    } else if status.firmware_mapping.is_some() {
        crate::serial_println!("[intel-gpu] firmware RAM staging unavailable");
    }
    if status.wopcm_requested {
        if let Some(locked) = status.wopcm {
            crate::serial_println!(
                "[intel-gpu] WOPCM base {:#x}, GuC {} KiB, pin bias {:#x}, GuC privileged {}",
                locked.guc_base,
                locked.guc_bytes >> 10,
                locked.pin_bias(),
                locked.guc_privileged
            );
        }
        if let Some(error) = status.wopcm_failure {
            crate::serial_println!("[intel-gpu] WOPCM probe failed: {:?}", error);
        }
        match status.bootstrap {
            Some(plan) => crate::serial_println!(
                "[intel-gpu] bootstrap scratch {:#x}, RSA {:#x}, next free {:#x}",
                plan.scratch.start,
                plan.rsa.start,
                plan.next_free
            ),
            None => crate::serial_println!("[intel-gpu] locked bootstrap plan unavailable"),
        }
    } else {
        crate::serial_println!(
            "[intel-gpu] bootstrap capacity {}, WOPCM read disabled",
            if status.bootstrap_capacity {
                "validated"
            } else {
                "unavailable"
            }
        );
    }
    match status.ggtt_probe {
        Some(Ok(result)) => crate::serial_println!(
            "[intel-gpu] GGTT probe at GuC page +{} passed ({:#x}); original entry restored",
            result.page_offset,
            result.pte
        ),
        Some(Err(error)) => {
            crate::serial_println!("[intel-gpu] GGTT entry probe failed: {:?}", error)
        }
        None if status.ggtt_requested => {
            crate::serial_println!("[intel-gpu] GGTT probe prerequisites unavailable")
        }
        None => crate::serial_println!("[intel-gpu] GGTT hardware writes disabled"),
    }
    match (status.guc_exec_attempted, status.guc_proof.as_deref()) {
        (true, Some(line)) => crate::serial_println!("[intel-gpu] exec outcome: {}", line),
        (true, None) => crate::serial_println!("[intel-gpu] exec attempted without outcome"),
        _ => crate::serial_println!("[intel-gpu] native execution disabled; CPU rendering active"),
    }
    Some(status)
}

/// Opt-in GuC boot/exec attempt. Preconditions mirror the conservative probe
/// gates; every failure is evidence, not a hang. PCI memory space and bus
/// mastering stay enabled on success paths that need the GPU alive.
fn attempt_guc_exec(
    dev: &PciDevice,
    status: &Inventory,
    parsed: Option<firmware::GuC>,
    options: ProbeOptions,
) -> alloc::string::String {
    let missing = |what: &str| alloc::format!("exec skipped: {what}");
    let Some(guc) = parsed else {
        return missing("firmware unavailable");
    };
    let Some(layout) = status.ggtt else {
        return missing("GGTT layout unavailable");
    };
    if status.graphics.is_none() {
        return missing("graphics IP undetected");
    }
    if status.mmio_base == 0 || status.mmio_base & (BAR0_MMIO_BYTES - 1) != 0 {
        return missing("BAR0 unexpected");
    }
    // Bus mastering is required for GPU DMA. Unlike the probe path it stays
    // enabled: the loaded firmware owns the GT after this point.
    let command = dev.read32(0x04) as u16;
    dev.write32(0x04, u32::from(command) | 0x6);
    fence(Ordering::SeqCst);
    if dev.read32(0x04) & 0x6 != 0x6 {
        return missing("PCI memory/bmaster refused");
    }
    match exec::run(
        status.mmio_base,
        status.aperture_base,
        status.device_id,
        status.revision,
        &guc,
        layout,
        options.scanout,
        if options.guc_exec { options.back } else { None },
        options.guc_exec,
        status.gmch,
    ) {
        Ok(outcome) if outcome.passed && options.guc_exec => {
            alloc::format!("PROOF PASS {}", outcome.detail)
        }
        Ok(outcome) => alloc::format!("boot ok ({})", outcome.detail),
        Err(fail) => alloc::format!("exec failed: {:?}", fail),
    }
}

pub fn inventory() -> Option<Inventory> {
    INVENTORY.get().cloned()
}

fn read_register(base: u64, offset: u64) -> u32 {
    let Some(physical) = base.checked_add(offset) else {
        return u32::MAX;
    };
    let address = paging::map_mmio(physical, 4);
    unsafe { read_volatile(address as *const u32) }
}

fn write_register(base: u64, offset: u64, value: u32) {
    let Some(physical) = base.checked_add(offset) else {
        return;
    };
    let address = paging::map_mmio(physical, 4);
    unsafe { write_volatile(address as *mut u32, value) }
}

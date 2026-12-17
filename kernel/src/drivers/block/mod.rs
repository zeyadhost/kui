//! Serialized 512-byte sectors for the explicitly tagged home volume.
//! Sector zero is the persistent opt-in marker and cannot be overwritten.
//! DMA is confined to driver-owned frames. A timeout takes a device offline
//! rather than reusing a buffer while the controller may still own it.
mod ahci;
#[cfg(feature = "lab-https")]
mod desktop_usb;
mod fat;
mod partition;
pub use fat::imports;
mod ata;
mod nvme;
mod virtio;

use super::pci::{self, PciDevice};
use crate::{
    arch::gdt_idt::without_interrupts,
    mm::{paging, phys_to_virt, pmm},
};
use core::{
    ptr,
    sync::atomic::{fence, Ordering},
};
use spin::Mutex;

const MARKER: &[u8] = b"kui-home-volume-v1\n";
const MIN_SECTORS: u64 = 4096;
const SECTOR: usize = 512;
const PAGE: usize = 4096;
static HOME: Mutex<Option<Disk>> = Mutex::new(None);

enum Transport {
    Virtio(virtio::Controller),
    Ahci(ahci::Port),
    Nvme(nvme::Volume),
    Ata(ata::Ide),
    Usb(super::xhci::Volume),
    #[cfg(feature = "lab-https")]
    DesktopUsb(super::xhci::Volume),
}

struct Disk {
    sectors: u64,
    transport: Transport,
    failed: bool,
}

pub(super) enum Request<'a> {
    Read(&'a mut [u8]),
    Write(&'a [u8]),
    Flush,
}
impl Request<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Read(b) => b.len(),
            Self::Write(b) => b.len(),
            Self::Flush => 0,
        }
    }
    fn prepare(&self, dma: Dma) {
        if let Self::Write(bytes) = self {
            dma.copy_in(bytes)
        }
        fence(Ordering::Release);
    }
    fn complete(self, dma: Dma) {
        fence(Ordering::Acquire);
        if let Self::Read(bytes) = self {
            dma.copy_out(bytes)
        }
    }
}

impl Disk {
    fn new(sectors: u64, transport: Transport) -> Self {
        Self {
            sectors,
            transport,
            failed: false,
        }
    }
    fn name(&self) -> &'static str {
        match &self.transport {
            Transport::Virtio(c) => c.name(),
            Transport::Ahci(_) => "ahci",
            Transport::Nvme(n) if n.partitioned() => "nvme-partition",
            Transport::Nvme(_) => "nvme",
            Transport::Ata(_) => "ata",
            Transport::Usb(_) => "usb",
            #[cfg(feature = "lab-https")]
            Transport::DesktopUsb(_) => "usb-partition",
        }
    }
    fn accepts(&mut self) -> bool {
        if let Transport::Nvme(n) = &mut self.transport {
            return n.valid();
        }
        #[cfg(feature = "lab-https")]
        if let Transport::DesktopUsb(volume) = &self.transport {
            if !desktop_usb::layout(volume) {
                return false;
            }
        }
        let mut first = [0u8; SECTOR];
        self.sectors >= MIN_SECTORS
            && self.io(0, Request::Read(&mut first))
            && first.starts_with(MARKER)
    }
    fn io(&mut self, lba: u64, request: Request<'_>) -> bool {
        if self.failed {
            return false;
        }
        let ok = match &mut self.transport {
            Transport::Virtio(v) => v.io(lba, request),
            Transport::Ahci(a) => a.io(lba, request),
            Transport::Nvme(n) => n.io(lba, request),
            Transport::Ata(a) => a.io(lba, request),
            Transport::Usb(u) => u.io(lba, request),
            #[cfg(feature = "lab-https")]
            Transport::DesktopUsb(u) => {
                // SYNCHRONIZE CACHE uses the same device-wide CDB as raw USB.
                let physical = if matches!(request, Request::Flush) {
                    0
                } else {
                    desktop_usb::START + lba
                };
                u.io(physical, request)
            }
        };
        if !ok {
            self.failed = true;
        }
        ok
    }
}

// Bounded even with interrupts masked (e.g. inside a filesystem syscall).
fn poll(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..2_000_000 {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn mmio(dev: &PciDevice, bar: u8, size: usize) -> Option<u64> {
    let region = dev.read_bar(bar);
    if region.is_io || region.base == 0 || region.base == 0xffff_fff0 {
        return None;
    }
    Some(paging::map_mmio(region.base, size))
}
fn read32(addr: u64) -> u32 {
    unsafe { ptr::read_volatile(addr as *const u32) }
}
fn write32(addr: u64, val: u32) {
    unsafe { ptr::write_volatile(addr as *mut u32, val) }
}
fn split(addr: u64, value: u64) {
    write32(addr, value as u32);
    write32(addr + 4, (value >> 32) as u32);
}

#[derive(Clone, Copy)]
struct Dma(u64);
impl Dma {
    fn allocate(pages: usize) -> Option<Self> {
        pmm::alloc_dma32(pages).map(Self)
    }
    fn offset(self, n: usize) -> Self {
        Self(self.0 + n as u64)
    }
    fn addr(self) -> u64 {
        phys_to_virt(self.0) as u64
    }
    fn copy_in(self, data: &[u8]) {
        unsafe { ptr::copy_nonoverlapping(data.as_ptr(), phys_to_virt(self.0), data.len()) }
    }
    fn copy_out(self, data: &mut [u8]) {
        unsafe { ptr::copy_nonoverlapping(phys_to_virt(self.0), data.as_mut_ptr(), data.len()) }
    }
    // Only after a successful hardware reset or stopped command engine.
    unsafe fn release(self, pages: usize) {
        pmm::free_contiguous(self.0, pages)
    }
}

// Lab discovery is deliberately passed a USB handle. Never enumerate
// general disk controllers or bind HOME, even if the boot disk is NVMe.
#[cfg(feature = "wifi-probe")]
pub(super) fn log_spans(
    usb: super::xhci::Volume,
    report: &mut dyn FnMut(&str),
) -> alloc::vec::Vec<(u64, u64)> {
    let mut disk = Disk::new(usb.sectors, Transport::Usb(usb));
    partition::lab_spans(&mut disk, report).unwrap_or_default()
}

// Read-only diagnostics include non-candidates such as an exFAT data partition.
// Never feed this broader list into the writer.
#[cfg(feature = "wifi-probe")]
pub(super) fn usb_inventory(usb: super::xhci::Volume) -> Option<alloc::vec::Vec<(u64, u64)>> {
    let mut disk = Disk::new(usb.sectors, Transport::Usb(usb));
    partition::spans(&mut disk, partition::Purpose::Inventory)
}

pub fn init() {
    // Revoking PCI mastering after the probe cannot undo earlier DMA.
    // Do not bind the persistent home or import files during a lab boot.
    #[cfg(feature = "wifi-probe")]
    if crate::wifi_lab() {
        return;
    }
    #[cfg(feature = "lab-https")]
    if desktop_usb::requested() {
        desktop_usb::bind();
        return;
    }
    let devices = pci::scan_all();
    let mut paravirtual = None;
    for dev in &devices {
        if let Some(disk) = virtio::probe(dev, paravirtual.is_none()) {
            paravirtual = Some(disk);
        }
    }
    // Only one home volume. Prefer a paravirtualized device over a physical
    // controller, and leave all lower-priority controllers untouched.
    let disk = paravirtual
        .or_else(|| {
            super::xhci::volumes().into_iter().find_map(|volume| {
                let mut disk = Disk::new(volume.sectors, Transport::Usb(volume));
                disk.accepts().then_some(disk)
            })
        })
        .or_else(|| match nvme::probe(&devices) {
            Ok(disk) => disk
                .or_else(|| devices.iter().find_map(ahci::probe))
                .or_else(|| ata::probe(&devices)),
            Err(why) => {
                crate::serial_println!("[block] {why}, refusing persistent home");
                None
            }
        });
    if let Some(disk) = disk {
        crate::serial_println!("[block] home={} sectors={}", disk.name(), disk.sectors);
        *HOME.lock() = Some(disk);
        #[cfg(feature = "selftest")]
        check();
    } else {
        crate::serial_println!("[block] no tagged home volume");
    }
}

// Only bind a new USB identity on an explicit mount. A stale or
// disconnected handle is never silently redirected to replacement media.
pub fn mount_capacity() -> Option<u64> {
    #[cfg(feature = "wifi-probe")]
    if crate::wifi_lab() {
        return None;
    }
    without_interrupts(|| {
        let mut home = HOME.lock();
        // The self-contained image never switches to another disk on remount.
        #[cfg(feature = "lab-https")]
        if desktop_usb::requested() {
            return home.as_ref().filter(|d| !d.failed).map(|d| d.sectors);
        }
        if home.is_none() {
            for volume in super::xhci::volumes() {
                let mut disk = Disk::new(volume.sectors, Transport::Usb(volume));
                if disk.accepts() {
                    *home = Some(disk);
                    break;
                }
            }
        }
        home.as_ref().filter(|disk| !disk.failed).map(|disk| disk.sectors)
    })
}

pub fn release_usb() {
    without_interrupts(|| {
        let mut home = HOME.lock();
        if home.as_ref().is_some_and(|disk| match disk.transport {
            Transport::Usb(_) => true,
            #[cfg(feature = "lab-https")]
            Transport::DesktopUsb(_) => true,
            _ => false,
        }) {
            *home = None;
        }
    })
}

pub fn capacity() -> Option<u64> {
    without_interrupts(|| {
        HOME.lock()
            .as_ref()
            .filter(|d| !d.failed)
            .map(|d| d.sectors)
    })
}
fn with_disk(lba: u64, len: usize, op: impl FnOnce(&mut Disk) -> bool) -> bool {
    without_interrupts(|| {
        let mut home = HOME.lock();
        let Some(disk) = home.as_mut() else {
            return false;
        };
        if disk.failed
            || len % SECTOR != 0
            || lba > disk.sectors
            || (len / SECTOR) as u64 > disk.sectors - lba
        {
            return false;
        }
        op(disk)
    })
}
pub fn read_many(lba: u64, bytes: &mut [u8]) -> bool {
    with_disk(lba, bytes.len(), |disk| {
        bytes
            .chunks_mut(PAGE)
            .enumerate()
            .all(|(i, b)| disk.io(lba + (i * PAGE / SECTOR) as u64, Request::Read(b)))
    })
}
pub fn write_many(lba: u64, bytes: &[u8]) -> bool {
    lba != 0
        && with_disk(lba, bytes.len(), |disk| {
            // Media can change without replacing the controller. Recheck the
            // opt-in marker before every write batch and fail closed on loss.
            if !disk.accepts() {
                disk.failed = true;
                return false;
            }
            bytes
                .chunks(PAGE)
                .enumerate()
                .all(|(i, b)| disk.io(lba + (i * PAGE / SECTOR) as u64, Request::Write(b)))
        })
}
pub fn read(lba: u64, sector: &mut [u8; SECTOR]) -> bool {
    read_many(lba, sector)
}
pub fn write(lba: u64, sector: &[u8; SECTOR]) -> bool {
    write_many(lba, sector)
}
pub fn flush() -> bool {
    with_disk(0, 0, |disk| disk.io(0, Request::Flush))
}

#[cfg(feature = "selftest")]
fn check() {
    // Only the disposable test images carry this additional marker.
    let mut tag = [0; SECTOR];
    if !read(0, &mut tag) || !tag[32..].starts_with(b"kui-block-test-only\n") {
        return;
    }
    let sectors = capacity().unwrap();
    let mut payload = alloc::vec![0u8; 129 * SECTOR];
    assert!(!write(0, &tag));
    assert!(!read(sectors, &mut tag));
    assert!(!write_many(sectors - 1, &payload));
    assert!(!write_many(7, &payload[..17]));
    for (i, b) in payload.iter_mut().enumerate() {
        *b = (i * 31 + i / 257 + 19) as u8;
    }
    assert!(write_many(17, &payload));
    assert!(write(sectors - 1, &payload[..SECTOR].try_into().unwrap()));
    assert!(flush());
    let mut result = alloc::vec![0u8;payload.len()];
    assert!(read_many(17, &mut result));
    assert!(payload == result);
    assert!(read(sectors - 1, &mut tag));
    assert_eq!(&tag[..], &payload[..SECTOR]);
    crate::serial_println!("KUI_TEST block=ok bytes={}", payload.len());
    unsafe { crate::arch::port::outb(0xf4, 0x10) };
}

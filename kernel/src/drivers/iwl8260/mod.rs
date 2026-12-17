// SPDX-License-Identifier: MIT
//! The probe is disposable. Desktop mode explicitly transfers the live
//! radio, keys and DMA arena to one polled network device.
mod association;
mod ccmp;
#[cfg(feature = "lab-https")]
pub(crate) mod desktop;
#[cfg(feature = "lab-https")]
mod gateway;
#[cfg(feature = "lab-https")]
mod https;
#[cfg(feature = "lab-https")]
mod monid;
use crate::net::ipv4;
mod firmware;
mod log_record;
mod prompt;
#[cfg(feature = "lab-https")]
mod reply;
mod retry;
mod shutdown;
mod survey;
mod timing;
mod transport;
#[cfg_attr(not(feature = "lab-https"), allow(dead_code))]
mod vault;
mod wire;
mod wpa;

use crate::{
    drivers::pci::PciDevice,
    mm::{paging, pmm},
};
use alloc::format;
use core::arch::x86_64::{__cpuid, _rdtsc};
use firmware::Result;
use retry::Outcome;
use shutdown::{DmaFault, StopError};

type Log<'a> = dyn FnMut(&str) + 'a;
// Optional second argument is display-only, never serial or boot log content.
type Output<'a> = dyn FnMut(&str, Option<&str>) + 'a;

#[derive(Clone, Copy)]
struct Timer(u64);
impl Timer {
    fn new() -> Result<Self> {
        let (crystal, num, den) = if __cpuid(0).eax >= 0x15 {
            let c = __cpuid(0x15);
            (c.ecx, c.ebx, c.eax)
        } else {
            (0, 0, 0)
        };
        let hz = timing::tsc_hz(crystal, num, den, || {
            crate::arch::gdt_idt::without_interrupts(|| {
                crate::drivers::rtc::measure_periodic(|| unsafe { _rdtsc() as u32 })
            })
        })?;
        Ok(Self(hz.div_ceil(1_000_000)))
    }
    fn now(self) -> u64 {
        unsafe { _rdtsc() }
    }
    fn poll(
        self,
        us: u64,
        why: &'static str,
        mut ready: impl FnMut() -> Result<bool>,
    ) -> Result<()> {
        let start = self.now();
        for _ in 0..us * 256 {
            if ready()? {
                return Ok(());
            }
            if self.now().wrapping_sub(start) >= us * self.0 {
                break;
            }
            core::hint::spin_loop();
        }
        Err(why)
    }
    fn delay(self, us: u64) -> Result<()> {
        let start = self.now();
        self.poll(us + 1000, "TSC stalled", || {
            Ok(self.now().wrapping_sub(start) >= us * self.0)
        })
    }
}

// PCI Express capability ID 10h, Device Capabilities FLR, Device Status
// Transactions Pending and Device Control Initiate FLR. Never reset a bus.
fn reset(dev: &PciDevice, t: Timer, log: &mut Log) -> Result<bool> {
    if dev.read32(4) & (1 << 20) == 0 {
        return Err("no PCI capabilities");
    }
    let mut cap = dev.read32(0x34) as u8 & !3;
    for _ in 0..48 {
        if !(0x40..=0xec).contains(&cap) {
            break;
        }
        let hdr = dev.read32(cap);
        if hdr as u8 != 0x10 {
            cap = (hdr >> 8) as u8 & !3;
            continue;
        }
        let caps = dev.read32(cap + 4);
        log(&format!(
            "wifi: PCIe cap={cap:#x} DEVCAP={caps:08x} FLR={}",
            caps & (1 << 28) != 0
        ));
        if caps & (1 << 28) == 0 || caps == u32::MAX {
            return Err("FLR unavailable");
        }
        let bars = [dev.read32(0x10), dev.read32(0x14)];
        let link = dev.read32(cap + 16);
        dev.write32(4, (dev.read32(4) & 0xfff8) | 0x400);
        t.poll(100_000, "transactions pending", || {
            Ok(dev.read32(cap + 8) & (1 << 21) == 0)
        })
        .inspect_err(|_| log(&format!("wifi: DEVCTL/STA={:08x}", dev.read32(cap + 8))))?;
        dev.write32(cap + 8, (dev.read32(cap + 8) & 0xffff) | 0x8000);
        t.delay(100_000)?;
        t.poll(500_000, "FLR timeout", || Ok(dev.read32(0) == 0x24f38086))
            .inspect_err(|_| log(&format!("wifi: PCI ID={:08x}", dev.read32(0))))?;
        dev.write32(4, 0x400);
        dev.write32(0x10, bars[0]);
        dev.write32(0x14, bars[1]);
        if dev.read32(0x10) != bars[0] || dev.read32(0x14) != bars[1] {
            return Err("BAR restore failed");
        }
        dev.write32(4, 0x402);
        return Ok(link & 2 != 0);
    }
    Err("missing PCIe capability")
}

pub(super) enum Operation<'a> {
    Boot(Option<&'a mut retry::Session>),
    #[cfg(feature = "lab-https")]
    Scan,
    #[cfg(feature = "lab-https")]
    Join(wpa::Credentials, u16),
}

fn run(dev: &PciDevice, t: Timer, output: &mut Output) -> core::result::Result<(), StopError> {
    run_attempts(|input| attempt(dev, t, Operation::Boot(input), output))
}

fn run_attempts(
    mut attempt: impl FnMut(Option<&mut retry::Session>) -> core::result::Result<Outcome, StopError>,
) -> core::result::Result<(), StopError> {
    // A human retry outlasts the association time event. Start fresh with
    // a new radio, DMA arena, firmware session and nonce after teardown.
    retry::run(crate::boot_argument(b"wifi-wpa2=prompt"), |input| {
        let mark = crate::drivers::lab_log::online_checkpoint();
        let result = attempt(input);
        // A later ACK must not publish this failed attempt or its teardown.
        if matches!(result, Ok(Outcome::HandshakeFailed(_))) {
            crate::drivers::lab_log::rewind_online(mark);
        }
        result
    })
}

fn attempt(
    dev: &PciDevice,
    t: Timer,
    operation: Operation,
    output: &mut Output,
) -> core::result::Result<Outcome, StopError> {
    let log = &mut |s: &str| output(s, None);
    let bar = dev.read_bar(0);
    log(&format!(
        "wifi: 8086:24f3 {:02x}:{:02x}.{} rev={:02x} BAR0={:#x}",
        dev.bus,
        dev.slot,
        dev.func,
        dev.read32(8) & 255,
        bar.base
    ));
    if bar.is_io
        || bar.base == 0
        || bar.base & 8191 != 0
        || dev.read32(0x10) & 15 != 4
        || bar.base.checked_add(8192).is_none()
    {
        return Err("invalid BAR0".into());
    }
    let mmio = paging::try_map_mmio(bar.base, 8192).ok_or("BAR0 mapping")?;
    let l1 = reset(dev, t, log)?;
    let rev = unsafe { core::ptr::read_volatile((mmio + 0x28) as *const u32) };
    log(&format!("wifi: FLR done HW_REV={rev:08x} L1={l1}"));
    if rev == 0 || rev == u32::MAX {
        return Err("no hardware revision".into());
    }
    let fw = firmware::verified()?;
    log(&format!(
        "wifi: image API {}.{:08x}.{} SHA256 ok PHY={:08x}",
        fw.version[0], fw.version[1], fw.version[2], fw.phy
    ));
    let dma = pmm::alloc_dma32(transport::PAGES).ok_or("DMA32 allocation")?;
    let mut radio = transport::Radio::new(dev, t, mmio, dma as u32);
    let result = radio.run(&fw, rev, l1, operation, output);
    let log = &mut |s: &str| output(s, None);
    if let Err(why) | Ok(Outcome::HandshakeFailed(why) | Outcome::NetworkFailed(why)) = &result {
        radio.report(why, log);
    }
    #[cfg(feature = "lab-https")]
    if matches!(result, Ok(Outcome::Complete)) && crate::wifi_desktop() {
        if let Some(link) = radio.handoff.take() {
            desktop::connected(link.network());
            desktop::attach(
                link.mac,
                link.lease,
                alloc::boxed::Box::new(transport::Connected { radio, link }),
            );
            return Ok(Outcome::Complete);
        }
    }
    // Do not recycle any DMA memory unless the device confirmed stop.
    match radio.stop() {
        Ok(()) => pmm::free_contiguous(dma, transport::PAGES),
        Err(StopError::Contained(why)) => {
            radio.report(why, log);
            #[cfg(feature = "lab-https")]
            desktop::retire_session();
            return Err("PCI master off, DMA arena retained".into());
        }
        Err(fault) => return Err(fault),
    }
    if matches!(result, Ok(Outcome::HandshakeFailed(_))) {
        log("wifi: handshake stopped, DMA off");
    }
    if let Ok(Outcome::NetworkFailed(why)) = &result {
        log(&format!("gateway: stopped, DMA off. {why}"));
    }
    result.map_err(StopError::from)
}

pub fn probe(devices: &[PciDevice], output: &mut Output) -> core::result::Result<(), DmaFault> {
    let online = crate::boot_argument(b"wifi-log=online");
    #[cfg(feature = "lab-https")]
    if crate::wifi_desktop()
        && (!crate::boot_argument(b"wifi-wpa2=prompt")
            || online
            || crate::boot_argument(b"wifi-monid=prompt")
            || crate::boot_argument(b"wifi-log=usb")
            || crate::boot_argument(b"wifi-https=check")
            || crate::boot_argument(b"wifi-gateway=pair"))
    {
        output(
            "wifi: desktop requires wifi-wpa2=prompt without one-shot lab options",
            None,
        );
        return Ok(());
    }
    if crate::boot_argument(b"wifi-monid=prompt")
        && (online
            || !cfg!(feature = "lab-https")
            || crate::boot_argument(b"wifi-https=check")
            || !crate::boot_argument(b"wifi-wpa2=prompt"))
    {
        output(
            "Monid: use WPA2 and HTTPS support without HEAD or online upload",
            None,
        );
        return Ok(());
    }
    if crate::boot_argument(b"wifi-gateway=pair")
        && (!cfg!(feature = "lab-https")
            || !crate::boot_argument(b"wifi-wpa2=prompt")
            || online
            || crate::boot_argument(b"wifi-monid=prompt")
            || crate::boot_argument(b"wifi-log=usb")
            || crate::boot_argument(b"wifi-https=check"))
    {
        output(
            "gateway: requires WPA2 and HTTPS, without Monid, log export or HEAD mode",
            None,
        );
        return Ok(());
    }
    if online
        && (!cfg!(feature = "lab-https")
            || !crate::boot_argument(b"wifi-wpa2=prompt")
            || crate::boot_argument(b"wifi-log=usb")
            || crate::boot_argument(b"wifi-https=check"))
    {
        output(
            "lab-log: ERROR use wifi-log=online with WPA2 and HTTPS support, without USB or HEAD",
            None,
        );
        return Ok(());
    }
    let Some(dev) = devices.iter().find(|p| {
        (p.vendor_id, p.device_id, p.class_code, p.subclass) == (0x8086, 0x24f3, 2, 0x80)
    }) else {
        if online {
            output("lab-log: ERROR upload unavailable, 8260 absent", None);
        }
        output("wifi: 8086:24f3 absent, skipped", None);
        return Ok(());
    };
    let timer = Timer::new();
    match timer
        .map_err(StopError::from)
        .and_then(|t| run(dev, t, output))
    {
        #[cfg(feature = "lab-https")]
        Ok(()) if desktop::link_up() => {
            output(
                "wifi: Intel 8260 associated, DHCP lease handed to desktop. DMA active.",
                None,
            );
            return Ok(());
        }
        Ok(()) => output("wifi: probe stopped, DMA off", None),
        Err(StopError::Contained(why)) => {
            output(&format!("wifi: stopped: {why}"), None);
            if online {
                output(
                    "lab-log: ERROR probe stopped, check F1 for upload state",
                    None,
                );
            }
        }
        Err(StopError::Unconfirmed(fault)) => return Err(fault),
    }
    // Give the operator time to photograph the transient boot log.
    if let Ok(t) = timer {
        let _ = t.delay(6_000_000);
    }
    Ok(())
}

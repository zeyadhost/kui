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
mod pci_reset;
mod prompt;
mod regulatory;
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
        timing::delay(us, self.0, || self.now())
    }
}

pub(super) enum Operation<'a> {
    Boot(Option<&'a mut retry::Session>),
    #[cfg(feature = "lab-https")]
    Scan,
    #[cfg(feature = "lab-https")]
    Join(wpa::Credentials, survey::Identity),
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
    let (base, l1) = pci_reset::configure(dev, t, log)?;
    let mmio = paging::try_map_mmio(base, 8192).ok_or("BAR0 mapping")?;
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
    radio.log_chub(log);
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
    match radio.stop(log) {
        Ok(()) => pmm::free_contiguous(dma, transport::PAGES),
        Err(StopError::Contained(why)) => {
            log(&format!("wifi: stop failed: {why}"));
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
        let name = if crate::boot_argument(b"wifi-gateway=pair") {
            "gateway"
        } else {
            "wifi"
        };
        log(&format!("{name}: stopped, DMA off. {why}"));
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

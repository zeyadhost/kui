//! XeLL sets up both EHCI PCI functions before handing over the console.
//! Use the initialized BARs only. The CPU's SoC window is not a DMA address.
use super::{
    ehci::{self, Bus, DMA_BYTES},
    ohci::pci_mmio,
    timebase, wifi, wifi_net,
};
use alloc::{boxed::Box, format, rc::Rc, string::String, vec::Vec};
use core::{arch::asm, cell::{RefCell, UnsafeCell}, ptr};

#[repr(align(4096))]
struct Page([u8; DMA_BYTES]);

// Kept for the lifetime of the kernel, including a failed schedule halt.
static mut PAGES: [Page; 2] = [Page([0; DMA_BYTES]), Page([0; DMA_BYTES])];

struct Xenon {
    regs: usize,
    page: *mut u8,
}

fn read32(reg: usize) -> u32 {
    unsafe {
        let value = ptr::read_volatile(reg as *const u32);
        asm!("eieio", options(nostack));
        u32::from_le(value)
    }
}

impl Xenon {
    fn flush(&self) {
        unsafe {
            asm!("sync", options(nostack));
            for off in (0..DMA_BYTES).step_by(128) {
                asm!("dcbf 0, {0}", in(reg) self.page.add(off), options(nostack));
            }
            asm!("sync", options(nostack));
        }
    }
}

impl Bus for Xenon {
    fn read(&mut self, off: usize) -> u32 {
        read32(self.regs + off)
    }

    fn write(&mut self, off: usize, v: u32) {
        unsafe {
            ptr::write_volatile((self.regs + off) as *mut u32, v.to_le());
            asm!("sync", options(nostack));
        }
    }

    fn delay(ms: u64) {
        if !timebase::is_running() {
            timebase::delay_ms(ms);
            return;
        }
        let then = timebase::now();
        let ticks = (timebase::DEFAULT_TIMEBASE_HZ / 1000) * ms;
        // Keep a finite fallback even if the timebase stops mid-probe.
        for _ in 0..ms * 100_000 {
            if timebase::now().wrapping_sub(then) >= ticks {
                break;
            }
            core::hint::spin_loop();
        }
    }

    fn dma(&self) -> u32 {
        self.page as usize as u32
    }

    fn publish(&mut self, bytes: &[u8; DMA_BYTES]) {
        unsafe {
            ptr::copy_nonoverlapping(bytes.as_ptr(), self.page, DMA_BYTES);
        }
        self.flush();
    }

    fn collect(&mut self, bytes: &mut [u8; DMA_BYTES]) {
        self.flush();
        unsafe {
            ptr::copy_nonoverlapping(self.page, bytes.as_mut_ptr(), DMA_BYTES);
        }
    }
}

/// Called once on the primary hardware thread, before OHCI starts.
/// Each function keeps its own queue page even if it fails to stop.
pub fn inventory() -> (Vec<String>, Option<Box<dyn super::fat32::Media>>) {
    let mut storage: Option<Box<dyn super::fat32::Media>> = None;
    let mut lines = Vec::new();
    for (i, (cfg, expected_id, expected_bar)) in [
        (0xd012_1000, 0x5805_1414, 0xea00_3000),
        (0xd012_9000, 0x5807_1414, 0xea00_5000),
    ]
    .into_iter()
    .enumerate()
    {
        let cfg = pci_mmio(cfg);
        let id = read32(cfg);
        let bar = read32(cfg + 0x10) & !15;
        let command = read32(cfg + 4) & 0xffff;
        if id != expected_id || bar != expected_bar || command & 6 != 6 {
            lines.push(format!(
                "ehci{i}: PCI {id:08x} BAR={bar:08x} cmd={command:04x}, skipped"
            ));
            continue;
        }
        let page = unsafe { ptr::addr_of_mut!(PAGES[i].0).cast::<u8>() };
        let mut bus = Xenon {
            regs: pci_mmio(bar as usize),
            page,
        };
        let devices = ehci::probe(&mut bus, i, &mut lines);
        let radio = devices.radio.filter(|_| unsafe { (*LIVE_WIFI.0.get()).is_none() });
        let disk = devices.disk.filter(|_| storage.is_none());
        if radio.is_none() && disk.is_none() {
            continue;
        }
        let toggles = radio.as_ref().map_or([false; 32], |info| info.toggles);
        let Some(host) = ehci::open_live_boxed(bus, toggles) else {
            lines.push(format!("ehci{i}: controller unavailable for live I/O"));
            continue;
        };
        let host = Rc::new(RefCell::new(host));
        if let Some(disk) = disk {
            storage = Some(Box::new(ehci::Storage { host: host.clone(), disk }));
            lines.push(String::from("USB boot volume read only. Type help in Terminal."));
        }
        if let Some(info) = radio {
            install_live_wifi(host, info);
        }
    }
    (lines, storage)
}

// Live Wi-Fi radio session driven from the single-threaded desktop loop.
struct LiveWifi {
    host: ehci::LiveHost<Xenon>,
    mgr: wifi_net::WifiNetManager,
    addr: u8,
}

struct LiveSlot(UnsafeCell<Option<LiveWifi>>);
// Safety: only accessed sequentially from thread 0 in the desktop boot/loop path.
unsafe impl Sync for LiveSlot {}

static LIVE_WIFI: LiveSlot = LiveSlot(UnsafeCell::new(None));

fn install_live_wifi(host: ehci::LiveHost<Xenon>, info: ehci::BootRadioInfo) {
    let mgr = wifi_net::WifiNetManager::new(
        info.mac,
        info.cmd_out,
        info.cmd_in,
        info.data_out,
        info.data_in,
        info.key_api_major,
        info.aps,
        0,
    );
    unsafe {
        *LIVE_WIFI.0.get() = Some(LiveWifi {
            host,
            mgr,
            addr: info.device_addr,
        });
    }
    crate::xenon_println!("[kui-xenon] wifi: live Wi-Fi network manager installed (rescan/connect via Wi-Fi app)");
}

struct EhLiveBus<'a> {
    host: &'a mut ehci::Host<'static, Xenon>,
    addr: u8,
}

impl wifi::RadioBus for EhLiveBus<'_> {
    fn bulk(&mut self, ep: u8, data: &mut [u8], timeout_ms: usize) -> Option<usize> {
        self.host.bulk_xfer(self.addr, ep, 512, timeout_ms.clamp(1, 60), data)
    }

    fn delay_ms(&mut self, ms: u64) {
        timebase::delay_ms(ms.min(20));
    }

    fn last_token(&self) -> u32 {
        self.host.last_bulk_token
    }

    fn last_sts(&self) -> u32 {
        self.host.last_bulk_sts
    }
}

/// Called once per desktop tick from thread 0. Non-blocking with hard timeouts.
pub fn poll_live_wifi(now_ms: u64) {
    unsafe {
        if let Some(live) = (*LIVE_WIFI.0.get()).as_mut() {
            let LiveWifi { host, mgr, addr } = live;
            let mut bus = EhLiveBus { host: &mut host.borrow_mut(), addr: *addr };
            mgr.poll(&mut bus, now_ms);
        }
    }
}

pub fn with_wifi_manager<R, F: for<'a> FnOnce(Option<&'a mut wifi_net::WifiNetManager>) -> R>(f: F) -> R {
    unsafe {
        match (*LIVE_WIFI.0.get()).as_mut() {
            Some(live) => f(Some(&mut live.mgr)),
            None => f(None),
        }
    }
}

pub fn live_disconnect(now_ms: u64) {
    unsafe {
        if let Some(live) = (*LIVE_WIFI.0.get()).as_mut() {
            let LiveWifi { host, mgr, addr } = live;
            let mut bus = EhLiveBus { host: &mut host.borrow_mut(), addr: *addr };
            mgr.disconnect(&mut bus, now_ms);
        }
    }
}

pub fn live_ping_gateway(now_ms: u64) -> Result<(), &'static str> {
    unsafe {
        if let Some(live) = (*LIVE_WIFI.0.get()).as_mut() {
            let LiveWifi { host, mgr, addr } = live;
            let mut bus = EhLiveBus { host: &mut host.borrow_mut(), addr: *addr };
            mgr.ping_gateway(now_ms, &mut bus)
        } else {
            Err("Wi-Fi radio not running")
        }
    }
}

pub fn live_start_fetch(url: &str, now_ms: u64) -> Result<(), &'static str> {
    unsafe {
        if let Some(live) = (*LIVE_WIFI.0.get()).as_mut() {
            let LiveWifi { host, mgr, addr } = live;
            let mut bus = EhLiveBus { host: &mut host.borrow_mut(), addr: *addr };
            mgr.start_fetch(url, now_ms, &mut bus)
        } else {
            Err("Wi-Fi radio not running")
        }
    }
}

pub fn drain_live_wifi_logs() -> alloc::vec::Vec<alloc::string::String> {
    unsafe {
        if let Some(live) = (*LIVE_WIFI.0.get()).as_mut() {
            live.mgr.log_lines.drain(..).collect()
        } else {
            alloc::vec::Vec::new()
        }
    }
}

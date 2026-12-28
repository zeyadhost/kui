#![no_std]
#![no_main]

extern crate alloc;

#[cfg(all(target_arch = "x86_64", feature = "gpu-profile"))]
mod gpu_profile;

// Arguments and probes compile out of normal kernels.
#[cfg(target_arch = "x86_64")]
macro_rules! gpu_trace {
    ($event:literal) => { gpu_trace!($event, 0) };
    ($event:literal, $value:expr) => {
        #[cfg(feature = "gpu-profile")]
        crate::gpu_profile::record($event, ($value) as u64);
    };
}

mod arch;
#[cfg_attr(target_arch = "powerpc64", allow(dead_code))]
mod gfx;

#[cfg(target_arch = "x86_64")]
mod bin_volume;
#[cfg(target_arch = "x86_64")]
mod drivers;
#[cfg(target_arch = "x86_64")]
mod home;
#[cfg(target_arch = "x86_64")]
mod mm;
#[cfg(all(target_arch = "x86_64", feature = "lab-https"))]
mod monid;
#[cfg(target_arch = "x86_64")]
mod net;
#[cfg(target_arch = "x86_64")]
mod os;
#[cfg(all(target_arch = "x86_64", feature = "selftest"))]
mod selftest;
#[cfg(target_arch = "x86_64")]
mod task;
// Shared OpenUI widget renderer exposes x86 desktop-only hit targets unused on Xenon.
#[cfg_attr(target_arch = "powerpc64", allow(dead_code))]
mod ui;

#[cfg(target_arch = "powerpc64")]
mod drivers {
    pub mod ps2 {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum KeyEvent {
            Char(char),
            Control(u8),
            Backspace,
            Enter,
            Escape,
            Tab,
            Up,
            Down,
            Left,
            Right,
            Home,
            End,
            Delete,
            SelectLeft,
            SelectRight,
            SelectHome,
            SelectEnd,
            SelectAll,
            PageUp,
            PageDown,
            F1,
            F2,
            F3,
            F5,
            Super,
        }

        #[derive(Debug, Clone, Copy)]
        pub struct MouseState {
            pub x: i32,
            pub y: i32,
            pub left: bool,
            pub right: bool,
            pub middle: bool,
        }
    }

    pub mod pcspeaker {
        pub fn play_tone(hz: u32, ms: u32) {
            crate::arch::xenon::sound::play_tone(hz, ms, 0, crate::arch::xenon::logical_now_ms());
        }

        pub fn play_wave(hz: u32, ms: u32, wave: u32) {
            crate::arch::xenon::sound::play_tone(hz, ms, wave, crate::arch::xenon::logical_now_ms());
        }

        pub fn stop_all() {
            crate::arch::xenon::sound::stop_all();
        }

        pub fn set_enabled(enabled: bool) {
            crate::arch::xenon::sound::set_enabled(enabled);
        }

        pub fn is_enabled() -> bool {
            crate::arch::xenon::sound::is_enabled()
        }

        pub fn current_hz() -> u32 {
            crate::arch::xenon::sound::current_hz()
        }
    }
}
#[cfg(target_arch = "x86_64")]
mod vfs;
#[cfg(all(target_arch = "x86_64", feature = "wifi-probe"))]
#[path = "drivers/iwl8260/mod.rs"]
mod iwl8260;

#[cfg(target_arch = "x86_64")]
pub(crate) use x86_boot::{boot_argument, boot_asset, checked_boot_asset, fatal};
#[cfg(all(target_arch = "x86_64", feature = "wifi-probe"))]
pub(crate) use x86_boot::wifi_lab;
#[cfg(all(target_arch = "x86_64", feature = "lab-https"))]
pub(crate) use x86_boot::wifi_desktop;

#[cfg(target_arch = "x86_64")]
mod x86_boot {
use super::*;
use crate::arch::{gdt_idt, pic_pit, smp};
use crate::drivers::{ac97, acpi, battery, pci, power, ps2, serial, touchpad, xhci};
use crate::gfx::win95::ChromeStyle;
use crate::gfx::boot_console::BootConsole;
use crate::gfx::Framebuffer;
use crate::mm::allocator;
use crate::os::KuiOs;

use alloc::format;
use core::arch::asm;
use core::fmt::{self, Write};
use core::panic::PanicInfo;

use limine::request::{
    ExecutableFileRequest, FramebufferRequest, HhdmRequest, MemoryMapRequest, ModuleRequest, MpRequest, RequestsEndMarker,
    RequestsStartMarker, RsdpRequest,
};
use limine::BaseRevision;

#[used]
#[link_section = ".requests_start_marker"]
static _START_MARKER: RequestsStartMarker = RequestsStartMarker::new();

#[used]
#[link_section = ".requests"]
static BASE_REVISION: BaseRevision = BaseRevision::new();

#[used]
#[link_section = ".requests"]
static FRAMEBUFFER_REQUEST: FramebufferRequest = FramebufferRequest::new();

#[used]
#[link_section = ".requests"]
static MEMORY_MAP_REQUEST: MemoryMapRequest = MemoryMapRequest::new();

#[used]
#[link_section = ".requests"]
static HHDM_REQUEST: HhdmRequest = HhdmRequest::new();

#[used]
#[link_section = ".requests"]
static MP_REQUEST: MpRequest = MpRequest::new();

#[used]
#[link_section = ".requests"]
static MODULE_REQUEST: ModuleRequest = ModuleRequest::new();

#[used]
#[link_section = ".requests"]
static EXECUTABLE_FILE_REQUEST: ExecutableFileRequest = ExecutableFileRequest::new();

pub(crate) fn boot_argument(wanted: &[u8]) -> bool {
    EXECUTABLE_FILE_REQUEST.get_response().is_some_and(|response| {
        response
            .file()
            .string()
            .to_bytes()
            .split(|byte| byte.is_ascii_whitespace())
            .any(|argument| argument == wanted)
    })
}

fn chrome_style() -> ChromeStyle {
    if boot_argument(b"chrome=classic") {
        ChromeStyle::Classic
    } else {
        ChromeStyle::Compact
    }
}

#[used]
#[link_section = ".requests"]
static RSDP_REQUEST: RsdpRequest = RsdpRequest::new();

pub(crate) fn boot_asset(name: &[u8]) -> Option<&'static [u8]> {
    checked_boot_asset(name).ok().flatten()
}

// An optional credential module may be absent, but must never be silently
// ignored if the loader supplied a named module with unusable metadata.
pub(crate) fn checked_boot_asset(name: &[u8]) -> Result<Option<&'static [u8]>, ()> {
    let Some(file) = MODULE_REQUEST.get_response().and_then(|response| {
        response.modules().iter().find(|file| {
            file.path().to_bytes().rsplit(|byte| *byte == b'/').next() == Some(name)
        })
    }) else {
        return Ok(None);
    };
    let len = usize::try_from(file.size()).map_err(|_| ())?;
    let max_mib = match name {
        b"emacs.bin" => 128,
        b"sdk.bin" => 12, // Includes read-only application data and sources.
        b"bin.tar" => 12,
        b"python311.zip" => 8,
        _ => 2,
    };
    if !(1..=max_mib * 1024 * 1024).contains(&len) || file.addr().is_null() {
        return Err(());
    }
    // The bootloader's module region is outside kui's frame pool.
    Ok(Some(unsafe { core::slice::from_raw_parts(file.addr(), len) }))
}

#[used]
#[link_section = ".requests_end_marker"]
static _END_MARKER: RequestsEndMarker = RequestsEndMarker::new();

fn boot_log(fb: &mut Framebuffer, console: &mut BootConsole, msg: &str) {
    #[cfg(feature = "wifi-probe")]
    let redaction = drivers::lab_log::line(msg);
    #[cfg(not(feature = "wifi-probe"))]
    let redaction = None;
    serial_println!("{}", msg);
    console.push(fb, msg, redaction);
    fb.present();
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let serial_present = serial::init();

    if !BASE_REVISION.is_supported() {
        serial_println!("[kui] ERROR: Limine BaseRevision not supported!");
        halt_forever();
    }

    let fb_resp = FRAMEBUFFER_REQUEST
        .get_response()
        .expect("no limine framebuffer");
    let fb_info = fb_resp
        .framebuffers()
        .next()
        .expect("empty framebuffer list");

    let memmap = MEMORY_MAP_REQUEST
        .get_response()
        .expect("no limine memory map");
    let hhdm = HHDM_REQUEST.get_response().expect("no limine hhdm");

    let (ram_kb, heap_kb) = allocator::init(memmap, hhdm);
    let acpi = RSDP_REQUEST
        .get_response()
        .and_then(|rsdp| acpi::discover(rsdp.address() as u64, memmap));
    if let Some(tables) = &acpi {
        battery::init(tables, memmap);
        power::init(tables);
    }

    let width = fb_info.width() as usize;
    let height = fb_info.height() as usize;
    let pitch = fb_info.pitch() as usize;
    let fb_addr = fb_info.addr();

    let mut fb = unsafe { Framebuffer::new(fb_addr, width, height, pitch) };
    fb.clear(0);
    let mut console = BootConsole::new(&fb);
    if let Some(response) = EXECUTABLE_FILE_REQUEST.get_response() {
        let file = response.file();
        if let Some(clock) = drivers::rtc::Clock::parse(file.string().to_bytes()) {
            drivers::rtc::configure(clock);
        } else {
            boot_log(&mut fb, &mut console, "Invalid rtc or utc-offset. Using UTC.");
        }
    }
    let (clock, raw) = drivers::rtc::snapshot();
    serial_println!("clock: raw={raw} utc={} local={} {clock} rtc={}",
        clock.utc(raw), clock.local(raw), if clock.local_rtc { "local" } else { "utc" });
    boot_log(
        &mut fb,
        &mut console,
        &format!("fb: {width}x{height}x{} pitch={pitch}", fb_info.bpp()),
    );
    boot_log(
        &mut fb,
        &mut console,
        &format!(
            "mm: {} MiB usable, {} MiB heap, {} page frames",
            ram_kb / 1024,
            heap_kb / 1024,
            mm::pmm::stats().1
        ),
    );

    gdt_idt::init();
    pic_pit::init_controllers(acpi.as_ref().and_then(|tables| tables.madt));
    pic_pit::set_timer_rate(100);
    let ps2_ports = ps2::init(width as i32, height as i32);
    gdt_idt::enable_interrupts();
    let Some(timer) = pic_pit::start_timer() else {
        boot_log(
            &mut fb,
            &mut console,
            "timer: no interrupts from PIT or local APIC",
        );
        halt_forever();
    };
    boot_log(
        &mut fb,
        &mut console,
        &format!("timer: {timer} at {} Hz", pic_pit::timer_hz()),
    );

    let smp = smp::init(MP_REQUEST.get_response());
    boot_log(
        &mut fb,
        &mut console,
        &format!(
            "smp: {}/{} CPUs online, kernel workers + BSP APIC ID {}",
            smp.online_cpus, smp.total_cpus, smp.bsp_lapic_id
        ),
    );

    let pci_devs = pci::scan_all();
    fb.enable_page_flips(&pci_devs);
    crate::drivers::gpu::init(&pci_devs);
    let intel_ggtt_probe = boot_argument(b"intel-ggtt=probe");
    let intel_options = crate::drivers::intel_gpu::ProbeOptions {
        wopcm: intel_ggtt_probe || boot_argument(b"intel-wopcm=read"),
        ggtt: intel_ggtt_probe,
    };
    if let Some(intel) = crate::drivers::intel_gpu::init(
        &pci_devs,
        boot_asset(b"mtl_guc_70.bin"),
        intel_options,
    ) {
        if intel.wopcm_requested {
            let message = format!("intel-gpu: {}", intel.probe_summary());
            boot_log(&mut fb, &mut console, &message);
        } else {
            boot_log(
                &mut fb,
                &mut console,
                "intel-gpu: Meteor Lake detected; CPU rendering active",
            );
        }
    }
    #[cfg(feature = "wifi-probe")]
    let greeting = wifi_probe(&pci_devs, &mut fb, &mut console);
    let usb = xhci::init(&pci_devs);
    crate::drivers::block::init();
    crate::home::init();
    boot_log(
        &mut fb,
        &mut console,
        &format!(
            "i8042: keyboard={}, mouse={}",
            ps2_ports.keyboard, ps2_ports.mouse
        ),
    );

    if let Some(status) = acpi
        .as_ref()
        .and_then(|tables| touchpad::init(tables, memmap, &pci_devs))
    {
        boot_log(&mut fb, &mut console, status);
    }
    boot_log(
        &mut fb,
        &mut console,
        &format!(
            "xhci: {} ports, {} connected at probe",
            usb.max_ports, usb.connected_ports
        ),
    );
    crate::drivers::hda::init(&pci_devs);
    let audio = ac97::init(&pci_devs);
    boot_log(
        &mut fb,
        &mut console,
        if crate::drivers::hda::present() {
            "hda: 48 kHz stereo initialized"
        } else if audio.present {
            "ac97: initialized"
        } else {
            "ac97: no controller"
        },
    );
    boot_log(
        &mut fb,
        &mut console,
        if serial_present {
            "com1: initialized"
        } else {
            "com1: unavailable"
        },
    );
    // Bring the desktop adapter up last, just before net starts polling.
    // The disposable lab stays before disk discovery and never mounts home.
    #[cfg(feature = "lab-https")]
    if wifi_desktop() {
        // A tagged but unmountable volume is not a persistent vault.
        // Leave the selected NIC offline instead of pairing into a RAM home.
        if home::with(|fs| Ok(fs.status() == "persistent")) != Ok(true) {
            boot_log(&mut fb, &mut console,
                "wifi: desktop mode requires a mounted tagged /home. Intel 8260 disabled.");
        } else if iwl8260::desktop::panel_boot() {
            boot_log(&mut fb, &mut console, "wifi: desktop mode. Tagged /home mounted. Choose Wi-Fi in Start.");
        } else {
            boot_log(&mut fb, &mut console,
                "wifi: desktop mode. Tagged /home mounted. Gateway keys persist across reboots.");
            if let Err(fault) = iwl8260::probe(&pci_devs, &mut |s, _| {
                if !s.is_empty() { boot_log(&mut fb, &mut console, s); }
            }) {
                fault.report(|s| boot_log(&mut fb, &mut console, s));
                halt_forever();
            }
        }
    }
    net::init(&pci_devs, &mut |msg| boot_log(&mut fb, &mut console, msg));
    home::set_resolver(net::stats().dns);
    boot_log(&mut fb, &mut console, "desktop: initializing");
    #[cfg(feature = "wifi-probe")]
    drivers::lab_log::finish(|msg| boot_log(&mut fb, &mut console, msg));
    if let Some(icons) = boot_asset(b"kui-icons.rgba") {
        gfx::icons::load_pack(icons);
    }
    if let Some(icons) = boot_asset(b"se98.rgba") {
        gfx::icons::load_compact_pack(icons);
    }
    let mut desktop = KuiOs::new(
        pci_devs,
        fb.width,
        fb.height,
        boot_asset(b"linux-demo.elf"),
        boot_asset(b"linux-text.elf"),
        ps2_ports,
        serial_present,
        chrome_style(),
        console,
    );
    if let Ok(volume) = desktop.data {
        if home::with(|fs|fs.attach_data(volume)).is_err(){
            serial_println!("[data] cannot publish the entire directory tree");
        }
    }
    #[cfg(feature = "wifi-probe")]
    if let Some(text) = greeting.as_deref() {
        desktop.gateway_greeting(text);
    }
    desktop.render_and_interact(&mut fb);
    fb.present();
    #[cfg(feature = "wifi-probe")]
    if greeting.is_some() {
        desktop.gateway_rendered();
    }
    #[cfg(feature = "gpu-profile")]
    gpu_profile::init();
    task::init();
    // The allocator stress test in selftest builds assumes a quiescent kernel;
    // a concurrently booting display server would show up as a false leak.
    #[cfg(not(feature = "selftest"))]
    task::sched::xserver_job();
    #[cfg(feature = "selftest")]
    selftest::run(desktop.data.unwrap());
    let mut last_frame_tick = pic_pit::ticks();
    let mut last_left = false;
    let mut blank=None;
    loop {
        ps2::poll();
        xhci::poll();
        touchpad::poll();
        let mouse = ps2::mouse_state();
        net::poll();
        task::sched::poll_inet();
        task::sched::tty::surface::poll_gpu();
        battery::poll();
        ac97::poll();
        let position=(mouse.x,mouse.y,mouse.left,mouse.right);
        if power::take_blank() {
            blank=Some(position);
            fb.clear(0);
            fb.present();
            serial_println!("[power] display asleep");
        }
        if let Some(idle)=blank{
            if ps2::pop_key().is_none() && position==idle{
                unsafe {asm!("hlt",options(nomem,nostack));}
                continue;
            }
            blank=None;
            last_frame_tick=0;
            serial_println!("[power] display awake");
        }
        fb.move_cursor(mouse.x,mouse.y);
        desktop.tick();
        let now = pic_pit::ticks();
        if now.saturating_sub(last_frame_tick) >= 2 || mouse.left != last_left {
            last_frame_tick = now;
            last_left = mouse.left;
            gpu_trace!("desktop");
            desktop.render_and_interact(&mut fb);
            gpu_trace!("present");
            fb.present();
            gpu_trace!("visible");
            fb.move_cursor(mouse.x, mouse.y);
        }
        gpu_trace!("halt");
        unsafe {
            asm!("hlt", options(nomem, nostack));
        }
        gpu_trace!("wake");
    }
}

fn halt_forever() -> ! {
    loop {
        unsafe {
            asm!("cli; hlt", options(nomem, nostack));
        }
    }
}

// Write directly to the boot framebuffer. The allocator or compositor may have faulted.
pub(crate) fn fatal(message: fmt::Arguments<'_>) -> ! {
    gdt_idt::disable_interrupts();
    serial_println!("{}", message);
    if crate::drivers::bochs::active() { crate::drivers::bochs::select(0); }
    if let Some(fb) = FRAMEBUFFER_REQUEST
        .get_response()
        .and_then(|r| r.framebuffers().next())
    {
        if fb.bpp() == 32 {
            let mut line = FaultLine { fb, x: 8, y: 8 };
            let _ = line.write_fmt(message);
        }
    }
    halt_forever();
}

struct FaultLine {
    fb: limine::framebuffer::Framebuffer<'static>,
    x: usize,
    y: usize,
}

impl Write for FaultLine {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let width = self.fb.width() as usize;
        let height = self.fb.height() as usize;
        let pitch = self.fb.pitch() as usize / 4;
        let addr = self.fb.addr().cast::<u32>();
        for ch in s.chars() {
            if ch == '\n' || self.x + 8 > width {
                self.x = 8;
                self.y += 16;
                if ch == '\n' {
                    continue;
                }
            }
            if self.x + 8 > width || self.y + 16 > height {
                return Ok(());
            }
            for (y, bits) in crate::gfx::font::glyph_16(ch).iter().enumerate() {
                for x in 0..8 {
                    let color = if bits & (0x80 >> x) != 0 {
                        0xffffff
                    } else {
                        0x600000
                    };
                    unsafe {
                        addr.add((self.y + y) * pitch + self.x + x)
                            .write_volatile(color)
                    };
                }
            }
            self.x += 8;
        }
        Ok(())
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    fatal(format_args!("panic: {info}"));
}

#[cfg(feature = "wifi-probe")]
pub(crate) fn wifi_lab() -> bool {
    // Decide once before any radio DMA, including for later USB mount requests.
    static LAB: spin::Once<bool> = spin::Once::new();
    *LAB.call_once(|| boot_argument(b"intel-wifi=probe"))
}

// Never upgrade an existing lab command line to a disk-enabled boot.
#[cfg(feature = "lab-https")]
pub(crate) fn wifi_desktop() -> bool {
    static DESKTOP: spin::Once<bool> = spin::Once::new();
    *DESKTOP.call_once(|| !wifi_lab() && boot_argument(b"intel-wifi=desktop"))
}

#[cfg(feature = "wifi-probe")]
fn wifi_probe(devices: &[pci::PciDevice], fb: &mut Framebuffer, console: &mut BootConsole) -> Option<alloc::string::String> {
    let mut greeting = None;
    if wifi_lab() {
        boot_log(fb, console, "wifi: probe mode. Radio stops before the desktop.");
        boot_log(fb, console, "wifi: lab boot uses RAM home only. Saved files and vault stay offline.");
        if boot_argument(b"intel-wifi=desktop") {
            boot_log(fb, console, "wifi: conflicting modes. Storage stays offline. Radio disabled.");
            return None;
        }
        let show_names = boot_argument(b"wifi-ssid=show");
        if show_names {
            boot_log(fb, console, "wifi: names and name hints on screen and F1 only. Serial and KUIBOOT.LOG omit them.");
        }
        if let Err(fault) = iwl8260::probe(devices, &mut |line, local_name| {
            // Transient local overlay only. Never enter serial, history or export.
            if line == "gateway-code" {
                fb.fill_rect(0, 0, fb.width, 96, 0);
                if let Some(code) = local_name.filter(|s| s.len() == 8 && s.is_ascii()) {
                    fb.draw_text_scaled(12, 8, &format!("{}-{}", &code[..4], &code[4..]), 0xffffff, 4);
                }
                fb.present();
            } else if line == "gateway-text" {
                greeting = local_name.map(alloc::string::String::from);
            } else if let Some(name) = local_name.filter(|_| show_names) {
                // Only the public prefix can reach the two external sinks.
                if !line.is_empty() {
                    let _ = drivers::lab_log::line(line);
                    serial_println!("{}", line);
                }
                console.local_name(fb, line, name);
                fb.present();
            } else if !line.is_empty() {
                boot_log(fb, console, line);
                #[cfg(feature = "lab-https")]
                if line == monid::PENDING { monid::pending(fb); }
            }
        }) {
            fault.report(|line| boot_log(fb, console, line));
            halt_forever();
        }
    }
    greeting
}
}

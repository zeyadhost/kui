#![no_std]
#![no_main]

extern crate alloc;

mod arch;
mod drivers;
mod gfx;
mod mm;
mod net;
mod os;
mod task;
mod ui;

use crate::arch::{gdt_idt, pic_pit, smp};
use crate::drivers::{ac97, battery, pci, pcspeaker, ps2, rtc, serial, xhci};
use crate::gfx::Framebuffer;
use crate::mm::allocator;
use crate::os::KuiOs;

use alloc::format;
use core::arch::asm;
use core::panic::PanicInfo;

use limine::request::{
    FramebufferRequest, HhdmRequest, MemoryMapRequest, ModuleRequest, MpRequest, RequestsEndMarker,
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
static RSDP_REQUEST: RsdpRequest = RsdpRequest::new();

fn linux_executable() -> Option<&'static [u8]> {
    let file = MODULE_REQUEST.get_response()?.modules().iter()
        .find(|file| file.path().to_bytes().ends_with(b"/linux-demo.elf"))?;
    let len = usize::try_from(file.size()).ok()?;
    if !(64..=2 * 1024 * 1024).contains(&len) || file.addr().is_null() {
        return None;
    }
    // The bootloader's module region is outside kui's frame pool.
    Some(unsafe { core::slice::from_raw_parts(file.addr(), len) })
}

#[used]
#[link_section = ".requests_end_marker"]
static _END_MARKER: RequestsEndMarker = RequestsEndMarker::new();

fn boot_log_line(fb: &mut Framebuffer, row: &mut i32, tag: &str, msg: &str, col: u32) {
    fb.draw_text(36, *row, tag, col, true);
    fb.draw_text(108, *row, msg, 0xC0C0C0, false);
    *row += 16;
    fb.present();
}

#[no_mangle]
pub extern "C" fn _start() -> ! {
    let serial_present = serial::init();
    serial_println!("[kui] kui // x86_64 openui kernel");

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
    if let Some(rsdp) = RSDP_REQUEST.get_response() {
        battery::init(rsdp.address() as u64, memmap);
    }

    let width = fb_info.width() as usize;
    let height = fb_info.height() as usize;
    let pitch = fb_info.pitch() as usize;
    let fb_addr = fb_info.addr();

    let mut fb = unsafe { Framebuffer::new(fb_addr, width, height, pitch) };
    fb.clear(0x000000);
    fb.draw_text_scaled(36, 22, "kui", 0xFFFFFF, 3);
    fb.draw_text(36, 72, "kui // x86_64 openui kernel", 0xC0C0C0, false);
    fb.fill_rect(36, 90, 560, 2, 0x808080);
    fb.present();

    let mut row = 112;
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        &format!(
            "Framebuffer {}x{}x32 @ {:#x} | RAM {} MB (Heap {} MB)",
            width,
            height,
            fb_addr as usize,
            ram_kb / 1024,
            heap_kb / 1024
        ),
        0x22C55E,
    );

    gdt_idt::init();
    pic_pit::init_pic();
    pic_pit::init_pit(100);
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        "GDT + TSS + Ring-3 segments, IDT (int 0x80), 8259 PIC, PIT 100Hz",
        0x22C55E,
    );

    let smp_info = smp::init(MP_REQUEST.get_response());
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        &format!(
            "SMP multi-core: {}/{} CPU cores online (BSP LAPIC {})",
            smp_info.online_cpus, smp_info.total_cpus, smp_info.bsp_lapic_id
        ),
        0x22C55E,
    );

    let ps2_present = ps2::init(width as i32, height as i32);
    let pci_devs = pci::scan_bus0();
    let input_status = if ps2_present { "PS/2 ready" } else { "PS/2 unavailable" };
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        &format!(
            "{input_status} | PCI bus 0 ({} devices)",
            pci_devs.len()
        ),
        0x22C55E,
    );

    let usb_info = xhci::init(&pci_devs);
    boot_log_line(
        &mut fb,
        &mut row,
        if usb_info.present { "[ OK ]" } else { "[ -- ]" },
        &if usb_info.present {
            format!(
                "USB xHCI v{:#x}: {} ports ({} connected)",
                usb_info.hci_version, usb_info.max_ports, usb_info.connected_ports
            )
        } else {
            format!("USB xHCI: controller not attached")
        },
        if usb_info.present { 0x22C55E } else { 0x94A3B8 },
    );

    let audio_info = ac97::init(&pci_devs);
    boot_log_line(
        &mut fb,
        &mut row,
        if audio_info.present { "[ OK ]" } else { "[ -- ]" },
        &if audio_info.present {
            format!(
                "Intel AC97 audio @ {:#x}/{:#x} ({} Hz 16-bit stereo PCM)",
                audio_info.nam_base, audio_info.nabm_base, audio_info.sample_rate
            )
        } else {
            format!("Audio: PC speaker fallback (no AC97 PCI device)")
        },
        if audio_info.present { 0x22C55E } else { 0x94A3B8 },
    );

    let t = rtc::read_time();
    let serial_status = if serial_present { "COM1 /dev/ai0 ready" } else { "COM1 unavailable" };
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        &format!(
            "CMOS RTC {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC | {serial_status}",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        ),
        0x22C55E,
    );

    // Enable interrupts before DHCP / audio chime / preemptive multitasking
    gdt_idt::enable_interrupts();

    let net_ok = net::init(&pci_devs);
    let nst = net::stats();
    boot_log_line(
        &mut fb,
        &mut row,
        if net_ok { "[ OK ]" } else { "[ -- ]" },
        &if net_ok {
            format!(
                "Intel e1000 {} | IP {} (gw {})",
                net::format_mac(nst.mac),
                net::format_ipv4(nst.ip),
                net::format_ipv4(nst.gateway)
            )
        } else {
            format!("Network: no e1000 NIC detected")
        },
        if net_ok { 0x38BDF8 } else { 0x94A3B8 },
    );

    // Boot Ring-3 userspace & preemptive IRQ0 scheduler
    task::init();
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        "Preemptive scheduler + Ring-3 userspace (isolated CR3, int 0x80)",
        0xFF5A1F,
    );

    // Warm AC97 chord chime (falls back to PC speaker)
    if !ac97::play_tone(523, 180, 3) {
        pcspeaker::play_tone(523, 80);
        pic_pit::sleep_ms(110);
        pcspeaker::play_tone(784, 100);
    }
    pic_pit::sleep_ms(350);

    let mut desktop = KuiOs::new(pci_devs, fb.width, fb.height, linux_executable());
    let mut last_frame_tick = 0u64;

    loop {
        net::poll();
        xhci::poll();
        battery::poll();
        ac97::poll();
        desktop.tick();
        let now = pic_pit::ticks();
        if now.saturating_sub(last_frame_tick) >= 2 {
            last_frame_tick = now;
            desktop.render_and_interact(&mut fb);
            fb.present();
        } else {
            unsafe {
                asm!("hlt", options(nomem, nostack));
            }
        }
    }
}

fn halt_forever() -> ! {
    loop {
        unsafe {
            asm!("cli; hlt", options(nomem, nostack));
        }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    serial_println!("[kui KERNEL PANIC] {}", info);
    halt_forever();
}

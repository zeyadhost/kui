#![no_std]
#![no_main]

extern crate alloc;

mod arch;
mod drivers;
mod gfx;
mod mm;
mod os;
mod ui;

use crate::arch::{gdt_idt, pic_pit};
use crate::drivers::{pci, pcspeaker, ps2, rtc, serial};
use crate::gfx::Framebuffer;
use crate::mm::allocator;
use crate::os::KuiOs;

use alloc::format;
use core::arch::asm;
use core::panic::PanicInfo;

use limine::request::{
    FramebufferRequest, HhdmRequest, MemoryMapRequest, RequestsEndMarker, RequestsStartMarker,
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
    serial::init();
    serial_println!("[kui] kui // x86_64 ring-0 openui kernel");

    if !BASE_REVISION.is_supported() {
        serial_println!("[kui] ERROR: Limine BaseRevision not supported!");
        halt_forever();
    }
    serial_println!("[kui] stage 1: limine revision ok");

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
    serial_println!(
        "[kui] stage 2: heap ok ({}MB ram, {}MB heap)",
        ram_kb / 1024,
        heap_kb / 1024
    );

    let width = fb_info.width() as usize;
    let height = fb_info.height() as usize;
    let pitch = fb_info.pitch() as usize;
    let fb_addr = fb_info.addr();

    let mut fb = unsafe { Framebuffer::new(fb_addr, width, height, pitch) };
    serial_println!(
        "[kui] stage 2b: fb alloc ok {}x{} pitch={}",
        width,
        height,
        pitch
    );
    fb.clear(0x000000);
    fb.draw_text_scaled(36, 22, "kui", 0xFFFFFF, 3);
    fb.draw_text(
        36,
        72,
        "kui // x86_64 ring-0 openui kernel",
        0xC0C0C0,
        false,
    );
    fb.fill_rect(36, 90, 560, 2, 0x808080);
    fb.present();
    serial_println!("[kui] stage 2c: first present ok");

    let mut row = 112;
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        &format!(
            "Linear Framebuffer {}x{}x32 @ {:#x}",
            width, height, fb_addr as usize
        ),
        0x22C55E,
    );
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        &format!(
            "Physical Memory: {} MB usable | Ring-0 Heap: {} MB",
            ram_kb / 1024,
            heap_kb / 1024
        ),
        0x22C55E,
    );

    gdt_idt::init();
    pic_pit::init_pic();
    pic_pit::init_pit(100);
    serial_println!("[kui] stage 3: gdt/idt/pic/pit ok");
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        "64-bit GDT, IDT (256 vectors), 8259 PIC, 8254 PIT @ 100Hz",
        0x22C55E,
    );

    ps2::init(width as i32, height as i32);
    serial_println!("[kui] stage 4: ps2 ok");
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        "PS/2 Keyboard & Mouse controllers enabled (IRQ1 + IRQ12)",
        0x22C55E,
    );

    let pci_devs = pci::scan_bus0();
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        &format!(
            "PCI Bus 0 enumerated: {} hardware devices found",
            pci_devs.len()
        ),
        0x22C55E,
    );

    let t = rtc::read_time();
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        &format!(
            "CMOS RTC Wall Clock: {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
            t.year, t.month, t.day, t.hour, t.minute, t.second
        ),
        0x22C55E,
    );

    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        "COM1 UART (/dev/ai0) @ 115200 baud -> OpenUI Gateway Link",
        0x38BDF8,
    );
    boot_log_line(
        &mut fb,
        &mut row,
        "[ OK ]",
        "Ring-0 OpenUI Lang 1.0 Streaming Runtime + KuiVm online",
        0xFF5A1F,
    );

    gdt_idt::enable_interrupts();
    serial_println!("[kui] stage 5: sti ok");
    // Friendly dual-tone boot chime via real PC speaker hardware!
    pcspeaker::play_tone(523, 80);
    pic_pit::sleep_ms(110);
    pcspeaker::play_tone(784, 100);
    pic_pit::sleep_ms(500);
    serial_println!("[kui] stage 6: boot chime ok, starting KuiOs");

    let mut desktop = KuiOs::new(pci_devs, fb.width, fb.height);
    let mut last_frame_tick = 0u64;

    loop {
        desktop.tick();
        let now = pic_pit::ticks();
        // ~33-50 FPS smooth bare-metal redraw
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

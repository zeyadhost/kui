//! Xbox 360 Xenon PowerPC64 kernel bring-up: boots `kui`'s interactive desktop shell.

pub mod fdt;
pub mod mm;
pub mod ohci;
pub mod shell;
pub mod sound;
pub mod timebase;
pub mod uart;
pub mod usb_desc;
pub mod usb_hid;
pub mod xenos;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use core::panic::PanicInfo;
use core::ptr;
use core::sync::atomic::Ordering;

use crate::drivers::ps2::{KeyEvent, MouseState};
use crate::gfx::boot_console::BootConsole;
use crate::gfx::win95::ChromeStyle;
use crate::gfx::Framebuffer;
use crate::gfx;

use shell::{Shell, ShellHardware, ShellInput};

const EXPECTED_ENTRY: usize = 0x0120_0000;
const QEMU_STATUS_ADDR: *mut u32 = 0x0080_0000 as *mut u32;
const QEMU_RGB_ADDR: *mut u8 = 0x0600_0000 as *mut u8; // 96 MiB, above kernel heap, in 256 MiB QEMU RAM
const REF_W: usize = 1280;
const REF_H: usize = 720;

static LOGICAL_NOW_MS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn logical_now_ms() -> u64 {
    LOGICAL_NOW_MS.load(Ordering::Relaxed)
}

fn write_qemu_status(tag: [u8; 4], detail: u32) {
    core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
    unsafe {
        ptr::write_volatile(QEMU_STATUS_ADDR, u32::from_be_bytes(tag));
        ptr::write_volatile(QEMU_STATUS_ADDR.add(1), detail);
    }
}

fn park_forever() -> ! {
    loop {
        unsafe {
            core::arch::asm!("or 1, 1, 1", options(nomem, nostack));
        }
    }
}

#[panic_handler]
fn panic(info: &PanicInfo) -> ! {
    let line = info.location().map_or(0, |l| l.line());
    crate::xenon_println!("\n[kui-xenon] PANIC: {info}");
    crate::xenon_println!("KUI-TEST-FAIL");
    write_qemu_status(*b"FAIL", line as u32);
    park_forever();
}

fn map_input_key(key: usb_hid::InputKey) -> KeyEvent {
    use usb_hid::InputKey::*;
    match key {
        Char(c) => KeyEvent::Char(c),
        Control(v) => KeyEvent::Control(v),
        Backspace => KeyEvent::Backspace,
        Enter => KeyEvent::Enter,
        Escape => KeyEvent::Escape,
        Tab => KeyEvent::Tab,
        Up => KeyEvent::Up,
        Down => KeyEvent::Down,
        Left => KeyEvent::Left,
        Right => KeyEvent::Right,
        Home => KeyEvent::Home,
        End => KeyEvent::End,
        Delete => KeyEvent::Delete,
        SelectLeft => KeyEvent::SelectLeft,
        SelectRight => KeyEvent::SelectRight,
        SelectHome => KeyEvent::SelectHome,
        SelectEnd => KeyEvent::SelectEnd,
        SelectAll => KeyEvent::SelectAll,
        PageUp => KeyEvent::PageUp,
        F1 => KeyEvent::F1,
        F2 => KeyEvent::F2,
        F3 => KeyEvent::F3,
        PageDown => KeyEvent::PageDown,
        Super => KeyEvent::Super,
        F5 => KeyEvent::F5,
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn write_rgb_bytes(dst: *mut u8, pixels: &[u32]) {
    for (i, &c) in pixels.iter().enumerate() {
        unsafe {
            dst.add(i * 3).write_volatile(((c >> 16) & 0xFF) as u8);
            dst.add(i * 3 + 1).write_volatile(((c >> 8) & 0xFF) as u8);
            dst.add(i * 3 + 2).write_volatile((c & 0xFF) as u8);
        }
    }
}

fn run_qemu_reference(style: ChromeStyle, xenon_hw: bool, scanout: &mut xenos::XenosScanout) {
    let frames = shell::reference_script(REF_W as i32, REF_H as i32, style);
    assert_eq!(frames.len(), 4);
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(frame.len(), REF_W * REF_H);
        // Hash canonical RGB bytes (endian-independent), not native u32 bytes.
        let mut rgb_hash_buf = Vec::new();
        for &c in frame {
            rgb_hash_buf.extend_from_slice(&[((c >> 16) & 0xFF) as u8, ((c >> 8) & 0xFF) as u8, (c & 0xFF) as u8]);
        }
        let hash = fnv1a64(&rgb_hash_buf);
        crate::xenon_println!("KUI-REF-HASH {i} {hash:016x}");
        let dst = unsafe { QEMU_RGB_ADDR.add(i * REF_W * REF_H * 3) };
        write_rgb_bytes(dst, frame);
        // Also exercise Xenos scanout tiling + readback on this desktop.
        let mut lin = frame.clone();
        scanout.present_slice(&lin);
        let px = scanout.read_pixel(20, 20);
        let expected = lin[20 * REF_W + 20] & 0x00FF_FFFF;
        assert_eq!(px, expected, "scanout readback mismatch on QEMU reference");
        lin.clear();
    }

    if !xenon_hw {
        write_qemu_status(*b"PASS", REF_W as u32);
    }
    crate::xenon_println!("KUI-XENOS-FB-PASS");
    crate::xenon_println!("KUI-PLASMA-PASS");
    crate::xenon_println!("KUI-DESKTOP-PASS");
    crate::xenon_println!("KUI-TEST-PASS");
}

fn make_live_hw(
    ram_bytes: u64,
    cpu_total: u32,
    style: ChromeStyle,
    model: &str,
    fb_base: usize,
    xell_handoff: bool,
    now_ms: u64,
    usb_status: &ohci::UsbStatusSummary,
) -> ShellHardware {
    let (used_bytes, cap_bytes) = mm::heap_stats_bytes();
    let secs = now_ms / 1000;
    let clock = format!("{:02}:{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60);
    let mut drivers = vec![
        String::from("framebuffer"),
        String::from("xenos"),
        String::from("xenon-tb"),
        String::from("smc-uart"),
    ];
    if usb_status.controllers_ok > 0 {
        drivers.push(String::from("usb-ohci"));
    }
    if usb_status.keyboards > 0 {
        drivers.push(String::from("usb-kbd"));
    }
    if usb_status.mice > 0 {
        drivers.push(String::from("usb-mouse"));
    }
    if usb_status.pads > 0 {
        drivers.push(String::from("xbox-pad"));
    }
    let _ = style;
    ShellHardware {
        ram_mib: ram_bytes / (1024 * 1024),
        cpu_online: 1,
        cpu_total,
        timer_hz: 100,
        timer_name: "xenon-tb".into(),
        audio_name: "Xenon DAC".into(),
        heap_used_kb: used_bytes / 1024,
        heap_cap_kb: cap_bytes / 1024,
        drivers,
        fdt_model: if model.is_empty() { String::from("Xbox 360") } else { String::from(model) },
        fb_base,
        boot_from_xell: xell_handoff,
        usb_text: format!(
            "{} OHCI ctrl, {} dev (kbd {}, mouse {}, pad {})",
            usb_status.controllers_ok, usb_status.devices, usb_status.keyboards, usb_status.mice, usb_status.pads
        ),
        usb_ports: usb_status.usb_ports,
        usb_connected: usb_status.usb_connected,
        clock_hms: clock,
        link_up: false,
    }
}

#[no_mangle]
pub extern "C" fn xenon_main(dtb: usize, entry: usize) -> ! {
    // 1. Hardware-independent setup with ZERO heap allocations before mm::init.
    let xenon_hw = uart::present();
    timebase::init_timebase(xenon_hw);
    let parsed_fdt = unsafe { fdt::from_ptr(dtb) };
    let ram_bytes = parsed_fdt
        .map(|d| d.mem_size)
        .filter(|&s| s > 0)
        .unwrap_or(if xenon_hw { 512 * 1024 * 1024 } else { 256 * 1024 * 1024 });
    let (heap_base, heap_bytes) = unsafe { mm::init(dtb, ram_bytes) };
    let timebase_hz = parsed_fdt
        .map(|d| u64::from(d.timebase_hz))
        .filter(|&hz| hz > 0)
        .unwrap_or(timebase::DEFAULT_TIMEBASE_HZ);

    // Heap is now live; formatted strings and OpenUI allocations are safe.
    let xell_handoff = entry == EXPECTED_ENTRY && parsed_fdt.is_some();
    if !xenon_hw {
        write_qemu_status(*b"BOOT", 0);
    }
    crate::xenon_println!("\n[kui-xenon] kui 0.4.0 PowerPC64 BE kernel");
    if xell_handoff {
        crate::xenon_println!("KUI-XELL-HANDOFF-PASS");
    } else if dtb == 0 && entry == 0 {
        crate::xenon_println!("KUI-DIRECT-ELF-ONLY");
    }

    let cpu_total = parsed_fdt.map(|d| d.cpu_count).filter(|&c| c > 0).unwrap_or(6);
    let model = parsed_fdt.map_or_else(String::new, |d| String::from(d.model()));
    let style = if parsed_fdt.is_some_and(|d| d.has_bootarg("chrome=classic")) {
        ChromeStyle::Classic
    } else {
        ChromeStyle::Compact
    };

    gfx::icons::load_pack(include_bytes!("../../../../assets/icons/kui-icons.rgba"));
    sound::init(xenon_hw);
    let mut scanout = xenos::XenosScanout::probe(ram_bytes, xenon_hw);
    let fb_mode = scanout.mode();

    crate::xenon_println!(
        "[kui-xenon] heap {} MiB @ {:#x}, ram {} MiB, tb {} MHz, cpus {}",
        heap_bytes / (1024 * 1024),
        heap_base,
        ram_bytes / (1024 * 1024),
        timebase_hz / 1_000_000,
        cpu_total
    );
    crate::xenon_println!(
        "[kui-xenon] xenos {}x{} stride {}x{} @ {:#x} ({:?})",
        fb_mode.width,
        fb_mode.height,
        fb_mode.stride_w,
        fb_mode.stride_h,
        fb_mode.base,
        fb_mode.origin
    );

    if !xenon_hw {
        run_qemu_reference(style, false, &mut scanout);
        park_forever();
    }

    // Xenon / Xbox 360 interactive path: initialize OHCI USB with bounded timeouts.
    let usb_status = ohci::init(timebase_hz);
    crate::xenon_println!(
        "[kui-xenon] usb: controllers ok={}, ports={}, devices={} (kbd={}, mouse={}, pad={})",
        usb_status.controllers_ok,
        usb_status.root_ports,
        usb_status.devices,
        usb_status.keyboards,
        usb_status.mice,
        usb_status.pads
    );
    for detail in &usb_status.details {
        crate::xenon_println!("[kui-xenon] usb: {detail}");
    }

    // Linear buffer backing `Framebuffer::mmio` for present() and cursor composition.
    let mut linear = vec![0u32; fb_mode.width * fb_mode.height];
    let mut fb = unsafe {
        Framebuffer::new(
            linear.as_mut_ptr().cast::<u8>(),
            fb_mode.width,
            fb_mode.height,
            fb_mode.width * 4,
        )
    };
    fb.clear(0);
    let mut console = BootConsole::new(&fb);
    console.push(&mut fb, "kui 0.4.0 powerpc64-be desktop", None);
    console.push(&mut fb, &format!("fb: {}x{}x32 xenos tiled @ {:#x}", fb_mode.width, fb_mode.height, fb_mode.base), None);
    console.push(&mut fb, &format!("usb: {} OHCI controllers, {} devices", usb_status.controllers_ok, usb_status.devices), None);
    console.push(&mut fb, "desktop: initializing", None);
    fb.present();
    scanout.present_slice(&linear);

    let mut desktop = Shell::new(fb.width, fb.height, style, make_live_hw(ram_bytes, cpu_total, style, &model, fb_mode.base, xell_handoff, 0, &usb_status), console);

    let boot_tb = timebase::now();
    let mut mouse_x = (fb.width / 2).max(0);
    let mut mouse_y = (fb.height / 2).max(0);
    let mut last_usb_refresh = 0u64;
    let mut usb_cached = usb_status;
    let mut last_frame_ms = 0u64;
    let mut announced = false;

    loop {
        let now_ms = if timebase::is_running() {
            let tb_ms = timebase::elapsed_ms(boot_tb, timebase_hz);
            if tb_ms.saturating_sub(last_frame_ms) < 30 {
                timebase::delay_ms(2);
                continue;
            }
            tb_ms.max(last_frame_ms + 1)
        } else {
            timebase::delay_ms(30);
            last_frame_ms.saturating_add(33)
        };
        last_frame_ms = now_ms;
        LOGICAL_NOW_MS.store(now_ms, Ordering::Relaxed);

        let usb_poll: ohci::UsbPoll = ohci::poll(now_ms);
        mouse_x = (mouse_x + usb_poll.dx).clamp(0, fb.width - 1);
        mouse_y = (mouse_y + usb_poll.dy).clamp(0, fb.height - 1);

        if now_ms.saturating_sub(last_usb_refresh) >= 1000 {
            last_usb_refresh = now_ms;
            usb_cached = ohci::summary_now();
        }

        let keys: alloc::vec::Vec<KeyEvent> = usb_poll.keys.into_iter().map(map_input_key).collect();
        let hw = make_live_hw(
            ram_bytes,
            cpu_total,
            style,
            &model,
            fb_mode.base,
            xell_handoff,
            now_ms,
            &usb_cached,
        );
        desktop.render_and_interact(
            &mut fb,
            &ShellInput {
                mouse: MouseState {
                    x: mouse_x,
                    y: mouse_y,
                    left: usb_poll.left,
                    right: usb_poll.right,
                    middle: usb_poll.middle,
                },
                keys,
                now_ms,
            },
            hw,
        );
        fb.present();
        fb.move_cursor(mouse_x, mouse_y);
        scanout.present_slice(&linear);
        sound::poll(now_ms);

        if !announced {
            // Verify scanout holds rendered desktop pixels before declaring pass.
            let check_pts = [
                (4usize, 4usize),
                (fb.width as usize / 2, 40),
                (fb.width as usize - 12, fb.height as usize - 8),
                (fb.width as usize / 2, (fb.height - style.taskbar_height()).max(0) as usize),
            ];
            let mut ok = true;
            for &(x, y) in &check_pts {
                let expected = linear[y * fb.width as usize + x] & 0x00FF_FFFF;
                if scanout.read_pixel(x, y) != expected {
                    ok = false;
                }
            }
            if ok {
                crate::xenon_println!("KUI-XENOS-FB-PASS");
                crate::xenon_println!("KUI-PLASMA-PASS");
                crate::xenon_println!("KUI-DESKTOP-PASS");
                crate::xenon_println!("KUI-TEST-PASS");
                announced = true;
            }
        }

        if let Some(action) = desktop.take_pending_power() {
            crate::xenon_println!("[kui-xenon] power action: {:?}", action);
            match action {
                shell::PowerAction::Shutdown => {
                    sound::power_action(false, timebase_hz);
                    park_forever();
                }
                shell::PowerAction::Restart => {
                    sound::power_action(true, timebase_hz);
                    park_forever();
                }
            }
        }
    }
}

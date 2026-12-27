//! Xbox 360 Xenon PowerPC64 kernel bring-up: boots `kui`'s interactive desktop shell.

mod crypto;
mod ehci;
mod ehci_hw;
mod fat32;
mod http;
mod net;
pub mod fdt;
pub mod mm;
pub mod ohci;
pub mod shell;
pub mod sound;
pub mod timebase;
pub mod uart;
pub mod usb_desc;
mod usb_browser;
mod usb_disk;
pub mod usb_hid;
mod wifi;
mod wifi_net;
mod wpa2;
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
    assert_eq!(frames.len(), 6);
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
        scanout.present(Some(frame), None);
        let px = scanout.read_pixel(20, 20);
        let expected = frame[20 * REF_W + 20] & 0x00FF_FFFF;
        assert_eq!(px, expected, "scanout readback mismatch on QEMU reference");
        // Exercise the same cursor-only path as the console, including a
        // tile boundary, overlapping arrows and the last visible pixel.
        let mode = scanout.mode();
        let edge = (mode.width - 1, mode.height - 1);
        let prior = scanout.read_pixel(edge.0, edge.1);
        scanout.present(None, Some((31, 31)));
        assert_eq!(scanout.read_pixel(32, 33), 0xffffff);
        scanout.present(None, Some((32, 33)));
        assert_eq!(scanout.read_pixel(32, 33), 0);
        scanout.present(None, Some(edge));
        assert_eq!(scanout.read_pixel(32, 33), frame[33 * mode.width + 32] & 0xffffff);
        scanout.present(None, None);
        assert_eq!(scanout.read_pixel(edge.0, edge.1), prior);
    }

    if !xenon_hw {
        write_qemu_status(*b"PASS", REF_W as u32);
    }
    crate::xenon_println!("KUI-XENOS-FB-PASS");
    crate::xenon_println!("KUI-PLASMA-PASS");
    crate::xenon_println!("KUI-DESKTOP-PASS");
    crate::xenon_println!("KUI-TEST-PASS");
}

// Bridge between shell Wi-Fi window and the live non-blocking Marvell Wi-Fi manager.
struct XenonWifiBridge;

impl shell::WifiBridge for XenonWifiBridge {
    fn status(&self) -> shell::WifiStatusView {
        ehci_hw::with_wifi_manager(|m| {
            if let Some(m) = m {
                let s = m.status();
                shell::WifiStatusView {
                    phase: s.phase,
                    detail: s.detail,
                    connected: s.ip_bound,
                    l2_connected: s.l2_connected,
                    authorized: s.authorized,
                    ip_text: s.ip_text,
                    gateway_text: s.gateway_text,
                    dns_text: s.dns_text,
                    ping_note: s.ping_note,
                    fetch_note: s.fetch_note,
                    busy: s.busy,
                }
            } else {
                shell::WifiStatusView {
                    phase: "Not running".into(),
                    detail: "Internal Wi-Fi radio firmware did not come up on this boot".into(),
                    connected: false,
                    l2_connected: false,
                    authorized: false,
                    ip_text: "—".into(),
                    gateway_text: "—".into(),
                    dns_text: "—".into(),
                    ping_note: alloc::string::String::new(),
                    fetch_note: alloc::string::String::new(),
                    busy: false,
                }
            }
        })
    }

    fn networks(&self) -> alloc::vec::Vec<shell::WifiApView> {
        ehci_hw::with_wifi_manager(|m| {
            let Some(m) = m else { return alloc::vec::Vec::new() };
            m.networks()
                .iter()
                .map(|ap| {
                    let mode = wifi::security_mode(ap);
                    let (sec, is_open) = match mode {
                        wifi::WifiSecurityMode::Open => (String::from("Open"), true),
                        wifi::WifiSecurityMode::Wpa2Psk => (String::from("WPA2"), false),
                        wifi::WifiSecurityMode::Unsupported => (String::from("Other"), false),
                    };
                    shell::WifiApView {
                        ssid: if ap.ssid.is_empty() { String::from("<hidden>") } else { ap.ssid.clone() },
                        channel: ap.channel,
                        rssi_dbm: ap.rssi_dbm,
                        security_label: sec,
                        is_open,
                    }
                })
                .collect()
        })
    }

    fn rescan(&mut self) {
        let now = LOGICAL_NOW_MS.load(Ordering::Relaxed);
        ehci_hw::with_wifi_manager(|m| {
            if let Some(m) = m {
                let _ = m.start_scan(now);
            }
        });
    }

    fn connect(&mut self, index: usize, ssid: &str, passphrase: &str) -> Result<(), alloc::string::String> {
        let now = LOGICAL_NOW_MS.load(Ordering::Relaxed);
        ehci_hw::with_wifi_manager(|m| {
            let Some(m) = m else {
                return Err(alloc::string::String::from("Wi-Fi manager is not running"));
            };
            m.connect(index, ssid, passphrase, now, now.rotate_left(13) ^ 0x9e37_79b9)
                .map_err(alloc::string::String::from)
        })
    }

    fn disconnect(&mut self) {
        let now = LOGICAL_NOW_MS.load(Ordering::Relaxed);
        ehci_hw::live_disconnect(now);
    }

    fn ping_gateway(&mut self) -> Result<(), alloc::string::String> {
        let now = LOGICAL_NOW_MS.load(Ordering::Relaxed);
        ehci_hw::live_ping_gateway(now).map_err(alloc::string::String::from)
    }

    fn fetch_url(&mut self, url: &str) -> Result<(), alloc::string::String> {
        let now = LOGICAL_NOW_MS.load(Ordering::Relaxed);
        ehci_hw::live_start_fetch(url, now).map_err(alloc::string::String::from)
    }

    fn take_fetched_oui(&mut self) -> Option<(alloc::string::String, alloc::string::String)> {
        ehci_hw::with_wifi_manager(|m| m.and_then(|m| m.take_fetched_oui()))
    }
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
    wifi_text: &str,
    wifi_ready: bool,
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
    if wifi_ready {
        drivers.push(String::from("marvell-wifi"));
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
            "hosts {}   receivers {}   pads {}   kbd {}   mice {}",
            usb_status.controllers_ok, usb_status.receivers, usb_status.pads, usb_status.keyboards, usb_status.mice
        ),
        usb_ports: usb_status.usb_ports,
        usb_connected: usb_status.usb_connected,
        clock_hms: clock,
        link_up: false,
        wifi_text: wifi_text.into(),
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
    if xenon_hw && xell_handoff {
        use gfx::icons::COMPACT_PACK_BYTES;
        if let Some(base) = parsed_fdt.and_then(|d| d.icon_module(COMPACT_PACK_BYTES)) {
            // SAFETY: XeLL reserves this range above our heap. Copy it before
            // scanout starts. QEMU uses the same address for its test frames.
            let module = unsafe { core::slice::from_raw_parts(base as *const u8, COMPACT_PACK_BYTES) };
            let bytes = alloc::boxed::Box::leak(module.to_vec().into_boxed_slice());
            gfx::icons::load_compact_pack(bytes);
            if gfx::icons::compact_loaded() {
                crate::xenon_println!("KUI-SE98-MODULE-PASS");
            }
        }
    }
    sound::init(xenon_hw);
    let mut scanout = xenos::XenosScanout::probe(xenon_hw, xell_handoff);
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

    // Claim high-speed ports first. Low/full-speed devices and empty ports
    // go to the companion before OHCI starts polling the receiver and HID.
    let (high_speed, storage) = ehci_hw::inventory();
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
    for detail in high_speed.iter().chain(&usb_status.details) {
        crate::xenon_println!("[kui-xenon] usb: {detail}");
    }

    // The Xenos driver composites the cursor directly on the tiled surface.
    let mut fb = Framebuffer::offscreen(fb_mode.width, fb_mode.height);
    fb.clear(0);
    let mut console = BootConsole::new(&fb);
    console.push(&mut fb, "kui 0.4.0 powerpc64-be desktop", None);
    if let Some(regs) = scanout.registers {
        let line = format!(
            "plane: base={:#x} end={}x{} pitch={} viewport={:#x}",
            regs.base, regs.width, regs.height, regs.pitch, regs.viewport
        );
        crate::xenon_println!("[kui-xenon] {line}");
        console.push(&mut fb, &line, None);
    }
    let display = format!(
        "fb: {}x{} pitch {} @ {:#x} ({:?})",
        fb_mode.width, fb_mode.height, fb_mode.stride_w, fb_mode.base, fb_mode.origin
    );
    console.push(&mut fb, &display, None);
    console.push(&mut fb, &format!("usb: {} OHCI controllers, {} devices", usb_status.controllers_ok, usb_status.devices), None);
    for detail in high_speed.iter().chain(&usb_status.details) {
        console.push(&mut fb, detail, None);
    }
    console.push(&mut fb, "desktop: initializing", None);
    scanout.present(Some(&fb.back), None);

    // Firmware can boot even if reopening the EHCI controller failed.
    let wifi_ready = ehci_hw::with_wifi_manager(|manager| manager.is_some());
    let wifi_text = if wifi_ready {
        let count = high_speed
            .iter()
            .find_map(|l| l.strip_prefix("wifi: scan found "))
            .unwrap_or("");
        format!("Radio running; scan {count}")
    } else if !high_speed.iter().any(|l| l.contains("Wi-Fi internal") || l.starts_with("wifi: ")) {
        String::from("Not detected")
    } else {
        String::from(
            high_speed
                .iter()
                .find_map(|l| l.strip_prefix("wifi: "))
                .unwrap_or("Firmware bring-up pending"),
        )
    };
    let mut desktop = Shell::new(fb.width, fb.height, style, make_live_hw(ram_bytes, cpu_total, style, &model, fb_mode.base, xell_handoff, 0, &usb_status, &wifi_text, wifi_ready), console);
    desktop.set_storage(storage);
    desktop.set_wifi_bridge(alloc::boxed::Box::new(XenonWifiBridge));

    let boot_tb = timebase::now();
    let mut mouse_x = (fb.width / 2).max(0);
    let mut mouse_y = (fb.height / 2).max(0);
    let mut last_usb_refresh = 0u64;
    let mut usb_cached = usb_status;
    let mut last_poll_ms = 0u64;
    let mut frames = xenos::DesktopClock::default();
    let mut announced = false;

    loop {
        let now_ms = if timebase::is_running() {
            let tb_ms = timebase::elapsed_ms(boot_tb, timebase_hz);
            if tb_ms.saturating_sub(last_poll_ms) < xenos::POLL_MS {
                timebase::spin_cycles(10_000);
                continue;
            }
            tb_ms
        } else {
            timebase::delay_ms(xenos::POLL_MS);
            last_poll_ms.saturating_add(xenos::POLL_MS)
        };
        last_poll_ms = now_ms;
        LOGICAL_NOW_MS.store(now_ms, Ordering::Relaxed);

        let usb_poll: ohci::UsbPoll = ohci::poll(now_ms);
        mouse_x = (mouse_x + usb_poll.dx).clamp(0, fb.width - 1);
        mouse_y = (mouse_y + usb_poll.dy).clamp(0, fb.height - 1);
        let cursor = Some((mouse_x as usize, mouse_y as usize));
        // Publish motion before potentially expensive window layout or VM work.
        if announced {
            scanout.present(None, cursor);
        }
        sound::poll(now_ms);
        if !frames.due(
            now_ms,
            (usb_poll.left, usb_poll.right, usb_poll.middle),
            !usb_poll.keys.is_empty(),
            usb_poll.wheel,
        ) {
            continue;
        }

        if now_ms.saturating_sub(last_usb_refresh) >= 1000 {
            last_usb_refresh = now_ms;
            usb_cached = ohci::summary_now();
        }

        let keys: alloc::vec::Vec<KeyEvent> = usb_poll.keys.into_iter().map(map_input_key).collect();
        ehci_hw::poll_live_wifi(now_ms);
        for line in ehci_hw::drain_live_wifi_logs() {
            desktop.push_external_log(&mut fb, &line);
        }
        let (wifi_now_text, wifi_now_ready) = ehci_hw::with_wifi_manager(|m| match m {
            Some(m) => {
                let s = m.status();
                let t = if s.ip_bound {
                    alloc::format!("Connected ({})", s.ip_text)
                } else {
                    alloc::format!("{} — {}", s.phase, s.detail)
                };
                (t, true)
            }
            None => (wifi_text.clone(), wifi_ready),
        });
        let hw = make_live_hw(
            ram_bytes,
            cpu_total,
            style,
            &model,
            fb_mode.base,
            xell_handoff,
            now_ms,
            &usb_cached,
            &wifi_now_text,
            wifi_now_ready,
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
                wheel: usb_poll.wheel,
                keys,
                now_ms,
            },
            hw,
        );
        scanout.present(Some(&fb.back), cursor);
        let finished = if timebase::is_running() {
            timebase::elapsed_ms(boot_tb, timebase_hz)
        } else {
            now_ms
        };
        frames.painted(now_ms, finished, desktop.animating());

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
                let expected = fb.back[y * fb.width as usize + x] & 0x00FF_FFFF;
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

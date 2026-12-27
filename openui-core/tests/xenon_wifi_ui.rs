//! Host UI tests for the native Wi-Fi window in `shell.rs` using a mock bridge.
#![allow(dead_code, unexpected_cfgs)]
extern crate alloc;
#[path = "../../kernel/src/arch/xenon/fat32.rs"]
mod fat32;
#[path = "../../kernel/src/arch/xenon/usb_browser.rs"]
mod usb_browser;

use std::cell::RefCell;
use std::rc::Rc;

mod drivers {
    pub mod pcspeaker {
        pub fn play_tone(_: u32, _: u32) {}
        pub fn play_wave(_: u32, _: u32, _: u32) {}
        pub fn stop_all() {}
        pub fn set_enabled(_: bool) {}
        pub fn is_enabled() -> bool { true }
        pub fn current_hz() -> u32 { 440 }
    }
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
}

#[path = "../../kernel/src/gfx/mod.rs"]
mod gfx;
#[path = "../../kernel/src/ui/mod.rs"]
mod ui;
#[path = "../../kernel/src/arch/xenon/shell.rs"]
mod shell;

use drivers::ps2::{KeyEvent, MouseState};
use shell::{Shell, ShellInput, WifiApView, WifiBridge, WifiStatusView};

#[derive(Default)]
struct MockShared {
    connects: Vec<(usize, String, String)>,
    rescans: usize,
    allow_connect: bool,
    aps_present: bool,
    fetch_queue: std::collections::VecDeque<(String, String)>,
}

struct MockBridge(Rc<RefCell<MockShared>>);

impl WifiBridge for MockBridge {
    fn status(&self) -> WifiStatusView {
        WifiStatusView {
            phase: "Idle".into(),
            detail: "Ready".into(),
            connected: false,
            l2_connected: false,
            authorized: false,
            ip_text: "—".into(),
            gateway_text: "—".into(),
            dns_text: "—".into(),
            ping_note: String::new(),
            fetch_note: String::new(),
            busy: false,
        }
    }

    fn networks(&self) -> Vec<WifiApView> {
        if !self.0.borrow().aps_present {
            return Vec::new();
        }
        vec![
            WifiApView {
                ssid: "LabOpen".into(),
                channel: 6,
                rssi_dbm: -40,
                security_label: "Open".into(),
                is_open: true,
            },
            WifiApView {
                ssid: "LabSecure".into(),
                channel: 11,
                rssi_dbm: -45,
                security_label: "WPA2".into(),
                is_open: false,
            },
        ]
    }

    fn rescan(&mut self) {
        self.0.borrow_mut().rescans += 1;
    }

    fn connect(&mut self, index: usize, ssid: &str, passphrase: &str) -> Result<(), String> {
        if self.0.borrow().allow_connect && passphrase.len() < 8 {
            return Err("WPA2 password must be 8..63 characters".into());
        }
        self.0
            .borrow_mut()
            .connects
            .push((index, ssid.to_string(), passphrase.to_string()));
        Ok(())
    }

    fn disconnect(&mut self) {}

    fn ping_gateway(&mut self) -> Result<(), String> {
        Ok(())
    }

    fn fetch_url(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }

    fn take_fetched_oui(&mut self) -> Option<(String, String)> {
        self.0.borrow_mut().fetch_queue.pop_front()
    }
}

fn step(shell: &mut Shell, fb: &mut gfx::Framebuffer, keys: Vec<KeyEvent>) {
    let hw = shell::reference_hardware();
    let mouse = MouseState { x: 1200, y: 690, left: false, right: false, middle: false };
    shell.render_and_interact(fb, &ShellInput { mouse, wheel: 0, keys, now_ms: 5000 }, hw);
}

fn open_via_run(shell: &mut Shell, _fb: &mut gfx::Framebuffer) {
    shell.open_wifi_window();
}

#[test]
fn wifi_window_password_flow_and_fetched_openui() {
    gfx::icons::load_pack(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../assets/icons/kui-icons.rgba"
    )));
    let style = gfx::win95::ChromeStyle::Compact;
    let mut fb = gfx::Framebuffer::offscreen(1280, 720);
    let console = gfx::boot_console::BootConsole::new(&fb);
    let mut shell = Shell::new(1280, 720, style, shell::reference_hardware(), console);
    let shared = Rc::new(RefCell::new(MockShared {
        aps_present: true,
        allow_connect: true,
        ..Default::default()
    }));
    shell.set_wifi_bridge(Box::new(MockBridge(Rc::clone(&shared))));

    open_via_run(&mut shell, &mut fb);
    assert!(shell.window_kind_labels().contains(&"Wi-Fi"));
    assert_eq!(shared.borrow().rescans, 0, "networks already known so no forced auto rescan");

    // External Wi-Fi log lines go to F1 console and Event Recorder without panicking.
    shell.push_external_log(&mut fb, "Wi-Fi connect OK: IP 192.168.1.77");
    step(&mut shell, &mut fb, vec![KeyEvent::F1]);
    step(&mut shell, &mut fb, vec![KeyEvent::Escape]);

    // Focus Wi-Fi singleton window again after closing F1 console.
    shell.open_wifi_window();

    // Move selection to AP 1 (WPA2) and Enter to focus password field.
    step(&mut shell, &mut fb, vec![KeyEvent::Down]);
    step(&mut shell, &mut fb, vec![KeyEvent::Enter]);

    // Too-short password returns validation error without calling bridge.
    let mut short: Vec<KeyEvent> = "abc".chars().map(KeyEvent::Char).collect();
    short.push(KeyEvent::Enter);
    step(&mut shell, &mut fb, short);
    assert_eq!(shared.borrow().connects.len(), 0, "invalid length must not call bridge");

    // Clear retained 'abc' with 3 Backspaces (password focus retained), then type full password and Enter.
    step(&mut shell, &mut fb, vec![KeyEvent::Backspace, KeyEvent::Backspace, KeyEvent::Backspace]);
    let mut full: Vec<KeyEvent> = "correct-horse".chars().map(KeyEvent::Char).collect();
    full.push(KeyEvent::Enter);
    step(&mut shell, &mut fb, full);
    {
        let s = shared.borrow();
        assert_eq!(s.connects.len(), 1, "valid password connect reached bridge");
        assert_eq!(s.connects[0].0, 1);
        assert_eq!(s.connects[0].2, "correct-horse");
    }

    // Fetched OpenUI from bridge opens a native OpenUI window.
    shared.borrow_mut().fetch_queue.push_back((
        "Wi-Fi OpenUI".into(),
        "root = Window(\"From Wi-Fi Server\", 480, 320, [msg])\nmsg = Text(\"Loaded over Xbox Wi-Fi\")\n".into(),
    ));
    step(&mut shell, &mut fb, Vec::new());
    assert!(shell.animating(), "fetched OpenUI window must open");

    // Empty-network bridge triggers automatic rescan on open; Classic chrome also clean.
    let mut fb_c = gfx::Framebuffer::offscreen(1280, 720);
    let c2 = gfx::boot_console::BootConsole::new(&fb_c);
    let mut shell_c = Shell::new(1280, 720, gfx::win95::ChromeStyle::Classic, shell::reference_hardware(), c2);
    let shared2 = Rc::new(RefCell::new(MockShared { aps_present: false, ..Default::default() }));
    shell_c.set_wifi_bridge(Box::new(MockBridge(Rc::clone(&shared2))));
    open_via_run(&mut shell_c, &mut fb_c);
    assert!(shell_c.window_kind_labels().contains(&"Wi-Fi"));
    assert_eq!(shared2.borrow().rescans, 1);
}

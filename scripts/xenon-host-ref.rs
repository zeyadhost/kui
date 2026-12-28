//! Host-side reference renderer for `kernel/src/arch/xenon/shell.rs`.
//!
//! `scripts/check-xenon.py` instantiates this template into `build/xenon/host-ref`
//! (replacing `__KUI_ROOT__` with the repository root) and links the real
//! `kernel/src/gfx`, `kernel/src/ui`, and OpenUI runtime against native `std`.
//! The resulting RGB frames are compared byte-for-byte against PowerPC QEMU.

extern crate alloc;
#[path = "__KUI_ROOT__/kernel/src/arch/xenon/fat32.rs"]
mod fat32;
#[path = "__KUI_ROOT__/kernel/src/arch/xenon/usb_browser.rs"]
mod usb_browser;

use std::path::Path;

mod drivers {
    pub mod pcspeaker {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

        static ON: AtomicBool = AtomicBool::new(true);
        static HZ: AtomicU32 = AtomicU32::new(0);

        pub fn play_tone(hz: u32, _ms: u32) {
            if ON.load(Ordering::Relaxed) {
                HZ.store(hz, Ordering::Relaxed);
            }
        }

        pub fn play_wave(hz: u32, ms: u32, wave: u32) {
            play_tone(hz.wrapping_add(wave % 2), ms);
        }

        pub fn stop_all() {
            HZ.store(0, Ordering::Relaxed);
        }

        pub fn set_enabled(enabled: bool) {
            ON.store(enabled, Ordering::Relaxed);
        }

        pub fn is_enabled() -> bool {
            ON.load(Ordering::Relaxed)
        }

        pub fn current_hz() -> u32 {
            HZ.load(Ordering::Relaxed)
        }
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

#[path = "__KUI_ROOT__/kernel/src/gfx/mod.rs"]
mod gfx;

#[path = "__KUI_ROOT__/kernel/src/ui/mod.rs"]
mod ui;

#[path = "__KUI_ROOT__/kernel/src/arch/xenon/shell.rs"]
mod shell;

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn write_rgb(path: &Path, pixels: &[u32]) {
    let mut rgb = Vec::with_capacity(pixels.len() * 3);
    for &c in pixels {
        rgb.push(((c >> 16) & 0xFF) as u8);
        rgb.push(((c >> 8) & 0xFF) as u8);
        rgb.push((c & 0xFF) as u8);
    }
    std::fs::write(path, &rgb).expect("write reference rgb");
}

fn main() {
    let out = std::env::args().nth(1).expect("output directory argument");
    let dir = Path::new(&out);
    std::fs::create_dir_all(dir).expect("create output directory");

    gfx::icons::load_pack(include_bytes!(concat!(
        env!("KUI_ROOT"),
        "/assets/icons/kui-icons.rgba"
    )));

    for (label, style) in [
        ("compact", gfx::win95::ChromeStyle::Compact),
        ("classic", gfx::win95::ChromeStyle::Classic),
    ] {
        let frames = shell::reference_script(1280, 720, style);
        for (i, frame) in frames.iter().enumerate() {
            let path = dir.join(format!("host-{label}-{i}.rgb"));
            write_rgb(&path, frame);
            let data = std::fs::read(&path).unwrap();
            println!("HOST-REF {label} {i} {:016x}", fnv1a64(&data));
        }
    }
}

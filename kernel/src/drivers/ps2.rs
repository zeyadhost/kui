use spin::Mutex;

use crate::arch::gdt_idt::without_interrupts;
use crate::arch::port::{inb, outb};

pub const RAW_EVENT: i32 = 1 << 28;
pub const RAW_RELEASE: i32 = 1 << 30;
pub const RAW_EXTENDED: i32 = 1 << 29;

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
    Interrupt,
    Eof,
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

struct InputState {
    keys: [Option<(KeyEvent, u8)>; 128],
    k_head: usize,
    k_tail: usize,
    raw_keys: [u32; 128],
    raw_head: usize,
    raw_tail: usize,
    raw_down: [bool; 512],
    // Some only during the lab prompt. Preserve the physical key state
    // across fields even when queued characters are scrubbed.
    #[cfg(feature = "wifi-probe")]
    boot_keys_down: Option<[bool; 2]>,
    shift: u8,
    ctrl: u8,
    alt: u8,
    usb_modifiers: u8,
    extended: bool,
    super_held: u8,
    super_tap: bool,

    mouse: MouseState,
    mouse_cycle: u8,
    mouse_pkt: [u8; 4],
    mouse_len: u8,
    wheel: i8,
    usb_buttons: u8,
    touchpad_buttons: u8,
    mouse_fraction: (i32, i32),
    max_x: i32,
    max_y: i32,
}

impl InputState {
    const fn new() -> Self {
        Self {
            keys: [None; 128],
            k_head: 0,
            k_tail: 0,
            raw_keys: [0; 128],
            raw_head: 0,
            raw_tail: 0,
            raw_down: [false; 512],
            #[cfg(feature = "wifi-probe")]
            boot_keys_down: None,
            shift: 0,
            ctrl: 0,
            alt: 0,
            usb_modifiers: 0,
            extended: false,
            super_held: 0,
            super_tap: false,
            mouse: MouseState {
                x: 640,
                y: 360,
                left: false,
                right: false,
                middle: false,
            },
            mouse_cycle: 0,
            mouse_pkt: [0; 4],
            mouse_len: 3,
            wheel: 0,
            usb_buttons: 0,
            touchpad_buttons: 0,
            mouse_fraction: (0, 0),
            max_x: 1279,
            max_y: 719,
        }
    }

    fn modifiers(&self) -> u8 {
        (self.shift != 0) as u8
            | ((self.ctrl != 0) as u8) << 1
            | ((self.alt != 0) as u8) << 2
            | self.usb_modifiers
    }

    fn push_key(&mut self, ev: KeyEvent) {
        let next = (self.k_head + 1) % self.keys.len();
        if next != self.k_tail {
            // A modifier can be released before the next desktop frame.
            self.keys[self.k_head] = Some((ev, self.modifiers()));
            self.k_head = next;
        }
    }

    fn move_pointer(&mut self, dx: i32, dy: i32) {
        self.mouse.x = (self.mouse.x + dx).clamp(0, self.max_x);
        self.mouse.y = (self.mouse.y + dy).clamp(0, self.max_y);
    }

    fn pop_key(&mut self) -> Option<(KeyEvent, u8)> {
        if self.k_head == self.k_tail {
            None
        } else {
            let ev = self.keys[self.k_tail].take();
            self.k_tail = (self.k_tail + 1) % self.keys.len();
            ev
        }
    }

    // Surface clients receive PC set-1 scan codes: bit 8 marks an E0-prefixed
    // key and bit 9 marks a press rather than a release. Typematic repeats are
    // already represented by the held state and would only fill this queue.
    fn push_raw_key(&mut self, code: u16, pressed: bool) {
        let index = usize::from(code);
        if code == 0 || self.raw_down[index] == pressed {
            return;
        }
        self.raw_down[index] = pressed;
        let next = (self.raw_head + 1) % self.raw_keys.len();
        if next == self.raw_tail {
            // Resynchronize a stalled consumer with a release-all marker.
            self.raw_tail = self.raw_head;
            self.raw_keys[self.raw_head] = 0;
        } else {
            self.raw_keys[self.raw_head] = u32::from(code) | u32::from(pressed) << 9;
        }
        self.raw_head = next;
    }

    fn pop_raw_key(&mut self) -> Option<u32> {
        if self.raw_head == self.raw_tail {
            None
        } else {
            let ev = self.raw_keys[self.raw_tail];
            self.raw_tail = (self.raw_tail + 1) % self.raw_keys.len();
            Some(ev)
        }
    }
}

static INPUT: Mutex<InputState> = Mutex::new(InputState::new());

fn wait_status(mask: u8, expected: u8) -> Option<u8> {
    for _ in 0..100_000 {
        let status = unsafe { inb(0x64) };
        if status == 0xFF {
            return None;
        }
        if status & mask == expected {
            return Some(status);
        }
    }
    None
}

fn write_controller(port: u16, byte: u8) -> Option<()> {
    wait_status(0x02, 0)?;
    unsafe { outb(port, byte) };
    Some(())
}

fn read_controller() -> Option<u8> {
    wait_status(0x01, 0x01)?;
    Some(unsafe { inb(0x60) })
}

fn drain_controller() -> Option<()> {
    for _ in 0..64 {
        let status = unsafe { inb(0x64) };
        if status == 0xFF {
            return None;
        }
        if status & 0x01 == 0 {
            return Some(());
        }
        unsafe { inb(0x60) };
    }
    None
}

fn device_command(auxiliary: bool, byte: u8) -> Option<()> {
    for _ in 0..2 {
        if auxiliary {
            write_controller(0x64, 0xd4)?;
        }
        write_controller(0x60, byte)?;
        for _ in 0..16 {
            let status = wait_status(0x01, 0x01)?;
            let reply = unsafe { inb(0x60) };
            if status & 0xc0 != 0 {
                continue;
            }
            let from_mouse = status & 0x20 != 0;
            if from_mouse == auxiliary {
                match reply {
                    0xfa => return Some(()),
                    0xfe => break,
                    _ => {}
                }
            }
            if from_mouse {
                mouse_byte(reply);
            } else {
                keyboard_byte(reply);
            }
        }
    }
    None
}

#[derive(Clone, Copy, Default)]
pub struct Ports {
    pub keyboard: bool,
    pub mouse: bool,
}

fn configure_controller() -> Option<Ports> {
    drain_controller()?;
    write_controller(0x64, 0xad)?;
    write_controller(0x64, 0xa7)?;
    drain_controller()?;
    write_controller(0x64, 0x20)?;
    let config = (read_controller()? | 0x40) & !0x03;
    write_controller(0x64, 0x60)?;
    write_controller(0x60, config)?;

    write_controller(0x64, 0xae)?;
    let keyboard = device_command(false, 0xf4).is_some();

    write_controller(0x64, 0xa8)?;
    let mouse = device_command(true, 0xf6).is_some() && device_command(true, 0xf4).is_some();
    if mouse {
        // Microsoft IntelliMouse probing: three sample-rate writes followed
        // by an ID read select four-byte packets when the controller mouse
        // supports a wheel. QEMU implements that protocol for its PS/2 mouse.
        let rates = device_command(true, 0xf3).is_some()
            && device_command(true, 200).is_some()
            && device_command(true, 0xf3).is_some()
            && device_command(true, 100).is_some()
            && device_command(true, 0xf3).is_some()
            && device_command(true, 80).is_some();
        if rates && device_command(true, 0xf2).is_some() && wait_status(0x01, 0x01).is_some() {
            let id = unsafe { inb(0x60) };
            INPUT.lock().mouse_len = if id == 3 { 4 } else { 3 };
        }
    }

    // Keep the ports active for polling if the firmware does not route their IRQs.
    let config =
        (config & !0x30) | if keyboard { 0x01 } else { 0x10 } | if mouse { 0x02 } else { 0x20 };
    write_controller(0x64, 0x60)?;
    write_controller(0x60, config)?;
    Some(Ports { keyboard, mouse })
}

pub fn init(width: i32, height: i32) -> Ports {
    without_interrupts(|| {
        let mut st = INPUT.lock();
        st.max_x = (width - 1).max(1);
        st.max_y = (height - 1).max(1);
        st.mouse.x = width / 2;
        st.mouse.y = height / 2;
        drop(st);
        configure_controller().unwrap_or_default()
    })
}

// Both interrupt vectors and the fallback poll share the 8042 output buffer.
pub fn poll() {
    without_interrupts(|| {
        for _ in 0..32 {
            let status = unsafe { inb(0x64) };
            if status == 0xff || status & 1 == 0 {
                break;
            }
            let byte = unsafe { inb(0x60) };
            if status & 0xc0 != 0 {
                continue;
            }
            if status & 0x20 != 0 {
                mouse_byte(byte);
            } else {
                keyboard_byte(byte);
            }
        }
    });
}

fn keyboard_byte(scancode: u8) {
    let mut st = INPUT.lock();
    if scancode == 0xE0 {
        st.extended = true;
        return;
    }

    let extended = core::mem::take(&mut st.extended);
    st.push_raw_key(
        (scancode & 0x7f) as u16 | if extended { 0x100 } else { 0 },
        scancode & 0x80 == 0,
    );

    if extended {
        if matches!(scancode & 0x7f, 0x5b | 0x5c) {
            let bit = 1 << ((scancode & 0x7f) - 0x5b);
            if scancode & 0x80 == 0 {
                if st.super_held == 0 {
                    st.super_tap = true;
                }
                st.super_held |= bit;
            } else {
                let was_held = st.super_held & bit != 0;
                st.super_held &= !bit;
                if was_held && st.super_held == 0 && st.super_tap {
                    st.push_key(KeyEvent::Super);
                }
            }
            return;
        }
        if scancode & 0x7f == 0x38 {
            if scancode & 0x80 == 0 { st.alt |= 2; } else { st.alt &= !2; }
            return;
        }
        if st.super_held != 0 {
            st.super_tap = false;
            return;
        }
        let key = match scancode {
            0x1D => { st.ctrl |= 2; None }
            0x9D => { st.ctrl &= !2; None }
            0x47 => Some(if st.shift != 0 { KeyEvent::SelectHome } else { KeyEvent::Home }),
            0x49 => Some(KeyEvent::PageUp),
            0x51 => Some(KeyEvent::PageDown),
            0x48 => Some(KeyEvent::Up),
            0x4B => Some(if st.shift != 0 { KeyEvent::SelectLeft } else { KeyEvent::Left }),
            0x4D => Some(if st.shift != 0 { KeyEvent::SelectRight } else { KeyEvent::Right }),
            0x4F => Some(if st.shift != 0 { KeyEvent::SelectEnd } else { KeyEvent::End }),
            0x50 => Some(KeyEvent::Down),
            0x53 => Some(KeyEvent::Delete),
            _ => None,
        };
        if let Some(key) = key {
            st.push_key(key);
        }
        return;
    }

    if st.super_held != 0 && scancode & 0x80 == 0 {
        st.super_tap = false;
    }

    match scancode & 0x7f {
        0x2A | 0x36 => {
            let bit = if scancode & 0x7f == 0x2A { 1 } else { 2 };
            if scancode & 0x80 == 0 { st.shift |= bit; } else { st.shift &= !bit; }
            return;
        }
        0x1D => {
            if scancode & 0x80 == 0 { st.ctrl |= 1; } else { st.ctrl &= !1; }
            return;
        }
        0x38 => {
            if scancode & 0x80 == 0 { st.alt |= 1; } else { st.alt &= !1; }
            return;
        }
        _ => {}
    }

    #[cfg(feature = "wifi-probe")]
    if let Some(held) = &mut st.boot_keys_down {
        // Suppress typematic makes before queueing, including repeats after
        // F2 opens the SSID field or Enter advances to the passphrase.
        let key = match scancode & 0x7f {
            0x1c => Some(&mut held[0]), // Enter
            0x3c => Some(&mut held[1]), // F2
            _ => None,
        };
        if let Some(down) = key {
            if core::mem::replace(down, scancode & 0x80 == 0) {
                return;
            }
        }
    }

    // Ignore key release
    if (scancode & 0x80) != 0 || st.super_held != 0 {
        return;
    }

    let ev = match scancode {
        0x20 if st.ctrl != 0 => Some(KeyEvent::Eof),
        0x2E if st.ctrl != 0 => Some(KeyEvent::Interrupt),
        0x1E if st.ctrl != 0 => Some(KeyEvent::SelectAll),
        0x39 if st.ctrl != 0 => Some(KeyEvent::Control(0)),
        0x01 => Some(KeyEvent::Escape),
        0x0E => Some(KeyEvent::Backspace),
        0x0F => Some(KeyEvent::Tab),
        0x1C => Some(KeyEvent::Enter),
        0x3B => Some(KeyEvent::F1),
        0x3C => Some(KeyEvent::F2),
        0x3D => Some(KeyEvent::F3),
        0x3F => Some(KeyEvent::F5),
        sc if st.ctrl != 0 => match scancode_to_char(sc, false) {
            Some(c) if c.is_ascii_lowercase() => Some(KeyEvent::Control(c as u8 & 0x1f)),
            _ => None,
        },
        _ => scancode_to_char(scancode, st.shift != 0).map(KeyEvent::Char),
    };
    if let Some(e) = ev {
        st.push_key(e);
    }
}

fn mouse_byte(byte: u8) {
    let mut st = INPUT.lock();
    match st.mouse_cycle {
        0 => {
            // Bit 3 must be set on packet byte 0 for sync
            if (byte & 0x08) != 0 {
                st.mouse_pkt[0] = byte;
                st.mouse_cycle = 1;
            }
        }
        1 => {
            st.mouse_pkt[1] = byte;
            st.mouse_cycle = 2;
        }
        2 => {
            st.mouse_pkt[2] = byte;
            if st.mouse_len == 4 {
                st.mouse_cycle = 3;
                return;
            }
            st.mouse_cycle = 0;
        }
        _ => {
            st.mouse_pkt[3] = byte;
            st.mouse_cycle = 0;
        }
    }
    if st.mouse_cycle != 0 {
        return;
    }

    let flags = st.mouse_pkt[0];
    if (flags & 0xC0) == 0 {
        let dx = i32::from(st.mouse_pkt[1]) - (i32::from(flags & 0x10) << 4);
        let dy = i32::from(st.mouse_pkt[2]) - (i32::from(flags & 0x20) << 3);
        st.move_pointer(dx, -dy);
        st.mouse.left = (flags & 0x01) != 0;
        st.mouse.right = (flags & 0x02) != 0;
        st.mouse.middle = (flags & 0x04) != 0;
        if st.mouse_len == 4 {
            // IntelliMouse Z-axis is 4-bit two's complement (-8..+7) where
            // negative is wheel-up and positive is wheel-down; negate so both
            // PS/2 and USB HID report +up / -down.
            let raw = ((st.mouse_pkt[3] as i8) << 4) >> 4;
            if raw != 0 {
                st.wheel = st.wheel.saturating_add(-raw);
            }
        }
    }
}

#[cfg(feature = "wifi-probe")]
pub fn with_boot_keys<T>(read: impl FnOnce() -> T) -> T {
    without_interrupts(|| INPUT.lock().boot_keys_down = Some([false; 2]));
    clear_boot_keys();
    let result = read();
    clear_boot_keys();
    without_interrupts(|| INPUT.lock().boot_keys_down = None);
    result
}

// Clear consumed character storage as well as unread input at the lab prompt.
pub fn clear_boot_keys() {
    without_interrupts(|| {
        let mut input = INPUT.lock();
        for slot in &mut input.keys {
            unsafe {
                core::ptr::write_volatile(slot, Some((KeyEvent::Char('\0'), 0)));
                core::ptr::write_volatile(slot, None);
            }
        }
        for slot in &mut input.raw_keys {
            unsafe { core::ptr::write_volatile(slot, 0) };
        }
        input.k_tail = input.k_head;
        input.raw_tail = input.raw_head;
    });
}

pub fn pop_key() -> Option<KeyEvent> {
    pop_key_with_modifiers().map(|(key, _)| key)
}

pub fn pop_key_with_modifiers() -> Option<(KeyEvent, u8)> {
    without_interrupts(|| INPUT.lock().pop_key())
}

pub fn pop_raw_key() -> Option<u32> {
    without_interrupts(|| INPUT.lock().pop_raw_key())
}

pub fn modifiers() -> u8 {
    without_interrupts(|| INPUT.lock().modifiers())
}

pub fn mouse_state() -> MouseState {
    without_interrupts(|| {
        let input = INPUT.lock();
        let mut mouse = input.mouse;
        let buttons = input.usb_buttons | input.touchpad_buttons;
        mouse.left |= buttons & 1 != 0;
        mouse.right |= buttons & 2 != 0;
        mouse.middle |= buttons & 4 != 0;
        mouse
    })
}


pub fn take_wheel() -> i8 {
    without_interrupts(|| core::mem::replace(&mut INPUT.lock().wheel, 0))
}

pub(super) fn usb_absolute(x: u16, y: u16, wheel: i8) {
    without_interrupts(|| {
        let mut input = INPUT.lock();
        input.mouse.x = (i32::from(x.min(32767)) * input.max_x + 16383) / 32767;
        input.mouse.y = (i32::from(y.min(32767)) * input.max_y + 16383) / 32767;
        input.mouse_fraction = (0, 0);
        input.wheel = input.wheel.saturating_add(wheel);
    });
}

pub(super) fn usb_mouse_motion(dx: i8, dy: i8, wheel: i8) {
    without_interrupts(|| {
        let mut input = INPUT.lock();
        let (dx, dy) = (i32::from(dx), i32::from(dy));
        let distance = dx.abs().max(dy.abs());
        // Keep fine motion at 1:1. Apply gain to the current report only.
        let gain = 256 + ((distance - 3).max(0) * 10).min(384);
        let x = dx * gain + input.mouse_fraction.0;
        let y = dy * gain + input.mouse_fraction.1;
        input.move_pointer(x / 256, y / 256);
        input.mouse_fraction = (x % 256, y % 256);
        input.wheel = input.wheel.saturating_add(wheel);
    });
}

pub(super) fn usb_mouse_buttons(buttons: u8) {
    without_interrupts(|| INPUT.lock().usb_buttons = buttons);
}

pub(super) fn touchpad_motion(dx: i32, dy: i32, buttons: u8) {
    without_interrupts(|| {
        let mut input = INPUT.lock();
        input.move_pointer(dx, dy);
        input.touchpad_buttons = buttons;
    });
}

pub(super) fn super_tap() {
    without_interrupts(|| INPUT.lock().push_key(KeyEvent::Super));
}

pub(super) fn usb_raw_modifier(bit: u8, pressed: bool) {
    let code = match bit {
        0 => 0x1d,       // left control
        1 => 0x2a,       // left shift
        2 => 0x38,       // left alt
        3 => 0x15b,      // left super
        4 => 0x11d,      // right control
        5 => 0x36,       // right shift
        6 => 0x138,      // right alt
        7 => 0x15c,      // right super
        _ => return,
    };
    without_interrupts(|| INPUT.lock().push_raw_key(code, pressed));
}

pub(super) fn usb_raw_key(usage: u8, pressed: bool) {
    let code = match usage {
        0x04..=0x1d => [
            0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32,
            0x31, 0x18, 0x19, 0x10, 0x13, 0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c,
        ][usize::from(usage - 0x04)],
        0x1e..=0x27 => u16::from(usage - 0x1c),
        0x28 => 0x1c,
        0x29 => 0x01,
        0x2a => 0x0e,
        0x2b => 0x0f,
        0x2c => 0x39,
        0x2d => 0x0c,
        0x2e => 0x0d,
        0x2f => 0x1a,
        0x30 => 0x1b,
        0x31 => 0x2b,
        0x33 => 0x27,
        0x34 => 0x28,
        0x35 => 0x29,
        0x36 => 0x33,
        0x37 => 0x34,
        0x38 => 0x35,
        0x39 => 0x3a,
        0x3a..=0x43 => u16::from(usage - 0x3a + 0x3b),
        0x44 => 0x57,
        0x45 => 0x58,
        0x49 => 0x152,
        0x4a => 0x147,
        0x4b => 0x149,
        0x4c => 0x153,
        0x4d => 0x14f,
        0x4e => 0x151,
        0x4f => 0x14d,
        0x50 => 0x14b,
        0x51 => 0x150,
        0x52 => 0x148,
        0x58 => 0x11c,
        _ => return,
    };
    without_interrupts(|| INPUT.lock().push_raw_key(code, pressed));
}

pub(super) fn usb_modifiers(modifiers: u8) {
    without_interrupts(|| {
        INPUT.lock().usb_modifiers = ((modifiers & 0x22 != 0) as u8)
            | (((modifiers & 0x11 != 0) as u8) << 1)
            | (((modifiers & 0x44 != 0) as u8) << 2);
    });
}

pub(super) fn usb_key(usage: u8, modifiers: u8) {
    usb_modifiers(modifiers);
    use KeyEvent::*;
    let shift = modifiers & 0x22 != 0;
    let key = match usage {
        0x4B => PageUp,
        0x4E => PageDown,
        0x07 if modifiers & 0x11 != 0 => Eof,
        0x06 if modifiers & 0x11 != 0 => Interrupt,
        0x04 if modifiers & 0x11 != 0 => SelectAll,
        0x2C if modifiers & 0x11 != 0 => Control(0),
        0x04..=0x1D if modifiers & 0x11 != 0 => Control((b'a' + usage - 4) & 0x1f),
        0x04..=0x1D => Char(char::from(if shift { b'A' } else { b'a' } + usage - 4)),
        0x1E..=0x27 => Char(scancode_to_char(usage - 0x1C, shift).unwrap()),
        0x28 | 0x58 => Enter,
        0x29 => Escape,
        0x2A => Backspace,
        0x2B => Tab,
        0x2C => Char(' '),
        0x2D..=0x31 => Char(
            scancode_to_char(
                [0x0C, 0x0D, 0x1A, 0x1B, 0x2B][(usage - 0x2D) as usize],
                shift,
            )
            .unwrap(),
        ),
        0x33..=0x38 => Char(
            scancode_to_char(
                [0x27, 0x28, 0x29, 0x33, 0x34, 0x35][(usage - 0x33) as usize],
                shift,
            )
            .unwrap(),
        ),
        0x3A => F1,
        0x3B => F2,
        0x3C => F3,
        0x3E => F5,
        0x4A => if shift { SelectHome } else { Home },
        0x4C => Delete,
        0x4D => if shift { SelectEnd } else { End },
        0x4F => if shift { SelectRight } else { Right },
        0x50 => if shift { SelectLeft } else { Left },
        0x51 => Down,
        0x52 => Up,
        _ => return,
    };
    without_interrupts(|| INPUT.lock().push_key(key));
}

fn scancode_to_char(sc: u8, shift: bool) -> Option<char> {
    let ch = if !shift {
        match sc {
            0x02 => '1',
            0x03 => '2',
            0x04 => '3',
            0x05 => '4',
            0x06 => '5',
            0x07 => '6',
            0x08 => '7',
            0x09 => '8',
            0x0A => '9',
            0x0B => '0',
            0x0C => '-',
            0x0D => '=',
            0x10 => 'q',
            0x11 => 'w',
            0x12 => 'e',
            0x13 => 'r',
            0x14 => 't',
            0x15 => 'y',
            0x16 => 'u',
            0x17 => 'i',
            0x18 => 'o',
            0x19 => 'p',
            0x1A => '[',
            0x1B => ']',
            0x1E => 'a',
            0x1F => 's',
            0x20 => 'd',
            0x21 => 'f',
            0x22 => 'g',
            0x23 => 'h',
            0x24 => 'j',
            0x25 => 'k',
            0x26 => 'l',
            0x27 => ';',
            0x28 => '\'',
            0x29 => '`',
            0x2B => '\\',
            0x2C => 'z',
            0x2D => 'x',
            0x2E => 'c',
            0x2F => 'v',
            0x30 => 'b',
            0x31 => 'n',
            0x32 => 'm',
            0x33 => ',',
            0x34 => '.',
            0x35 => '/',
            0x39 => ' ',
            _ => return None,
        }
    } else {
        match sc {
            0x02 => '!',
            0x03 => '@',
            0x04 => '#',
            0x05 => '$',
            0x06 => '%',
            0x07 => '^',
            0x08 => '&',
            0x09 => '*',
            0x0A => '(',
            0x0B => ')',
            0x0C => '_',
            0x0D => '+',
            0x10 => 'Q',
            0x11 => 'W',
            0x12 => 'E',
            0x13 => 'R',
            0x14 => 'T',
            0x15 => 'Y',
            0x16 => 'U',
            0x17 => 'I',
            0x18 => 'O',
            0x19 => 'P',
            0x1A => '{',
            0x1B => '}',
            0x1E => 'A',
            0x1F => 'S',
            0x20 => 'D',
            0x21 => 'F',
            0x22 => 'G',
            0x23 => 'H',
            0x24 => 'J',
            0x25 => 'K',
            0x26 => 'L',
            0x27 => ':',
            0x28 => '"',
            0x29 => '~',
            0x2B => '|',
            0x2C => 'Z',
            0x2D => 'X',
            0x2E => 'C',
            0x2F => 'V',
            0x30 => 'B',
            0x31 => 'N',
            0x32 => 'M',
            0x33 => '<',
            0x34 => '>',
            0x35 => '?',
            0x39 => ' ',
            _ => return None,
        }
    };
    Some(ch)
}

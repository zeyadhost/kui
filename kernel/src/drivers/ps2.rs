use spin::Mutex;

use crate::arch::gdt_idt::without_interrupts;
use crate::arch::port::{inb, outb};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEvent {
    Char(char),
    Backspace,
    Enter,
    Escape,
    Tab,
    Up,
    Down,
    Left,
    Right,
    F1,
    F2,
    F3,
    F5,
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
    keys: [Option<KeyEvent>; 128],
    k_head: usize,
    k_tail: usize,
    shift: bool,
    ctrl: bool,
    extended: bool,

    mouse: MouseState,
    mouse_cycle: u8,
    mouse_pkt: [u8; 3],
    usb_buttons: u8,
    max_x: i32,
    max_y: i32,
}

impl InputState {
    const fn new() -> Self {
        Self {
            keys: [None; 128],
            k_head: 0,
            k_tail: 0,
            shift: false,
            ctrl: false,
            extended: false,
            mouse: MouseState {
                x: 640,
                y: 360,
                left: false,
                right: false,
                middle: false,
            },
            mouse_cycle: 0,
            mouse_pkt: [0; 3],
            usb_buttons: 0,
            max_x: 1279,
            max_y: 719,
        }
    }

    fn push_key(&mut self, ev: KeyEvent) {
        let next = (self.k_head + 1) % self.keys.len();
        if next != self.k_tail {
            self.keys[self.k_head] = Some(ev);
            self.k_head = next;
        }
    }

    fn pop_key(&mut self) -> Option<KeyEvent> {
        if self.k_head == self.k_tail {
            None
        } else {
            let ev = self.keys[self.k_tail].take();
            self.k_tail = (self.k_tail + 1) % self.keys.len();
            ev
        }
    }
}

static INPUT: Mutex<InputState> = Mutex::new(InputState::new());

fn wait_status(mask: u8, expected: u8) -> Option<()> {
    for _ in 0..100_000 {
        let status = unsafe { inb(0x64) };
        if status == 0xFF {
            return None;
        }
        if status & mask == expected {
            return Some(());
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

fn mouse_command(byte: u8) -> Option<()> {
    write_controller(0x64, 0xD4)?;
    write_controller(0x60, byte)?;
    (read_controller()? == 0xFA).then_some(())
}

fn configure_controller() -> Option<()> {
    drain_controller()?;
    write_controller(0x64, 0xA8)?; // Enable the auxiliary port.
    write_controller(0x64, 0x20)?; // Read the controller configuration.
    let config = (read_controller()? | 0x03) & !0x20;
    write_controller(0x64, 0x60)?;
    write_controller(0x60, config)?;

    // A missing mouse should not prevent use of the keyboard.
    let _ = mouse_command(0xF6);
    let _ = mouse_command(0xF4);
    let _ = drain_controller();
    Some(())
}

pub fn init(width: i32, height: i32) -> bool {
    without_interrupts(|| {
        let mut st = INPUT.lock();
        st.max_x = (width - 1).max(1);
        st.max_y = (height - 1).max(1);
        st.mouse.x = width / 2;
        st.mouse.y = height / 2;
    });

    configure_controller().is_some()
}

pub fn on_keyboard_irq() {
    let scancode = unsafe { inb(0x60) };
    let mut st = INPUT.lock();

    if scancode == 0xE0 {
        st.extended = true;
        return;
    }

    if st.extended {
        st.extended = false;
        match scancode {
            0x48 => st.push_key(KeyEvent::Up),
            0x50 => st.push_key(KeyEvent::Down),
            0x4B => st.push_key(KeyEvent::Left),
            0x4D => st.push_key(KeyEvent::Right),
            _ => {}
        }
        return;
    }

    match scancode {
        0x2A | 0x36 => {
            st.shift = true;
            return;
        }
        0xAA | 0xB6 => {
            st.shift = false;
            return;
        }
        0x1D => {
            st.ctrl = true;
            return;
        }
        0x9D => {
            st.ctrl = false;
            return;
        }
        _ => {}
    }

    // Ignore key release
    if (scancode & 0x80) != 0 {
        return;
    }

    let ev = match scancode {
        0x01 => Some(KeyEvent::Escape),
        0x0E => Some(KeyEvent::Backspace),
        0x0F => Some(KeyEvent::Tab),
        0x1C => Some(KeyEvent::Enter),
        0x3B => Some(KeyEvent::F1),
        0x3C => Some(KeyEvent::F2),
        0x3D => Some(KeyEvent::F3),
        0x3F => Some(KeyEvent::F5),
        _ => scancode_to_char(scancode, st.shift).map(KeyEvent::Char),
    };
    if let Some(e) = ev {
        st.push_key(e);
    }
}

pub fn on_mouse_irq() {
    let byte = unsafe { inb(0x60) };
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
        _ => {
            st.mouse_pkt[2] = byte;
            st.mouse_cycle = 0;

            let flags = st.mouse_pkt[0];
            if (flags & 0xC0) == 0 {
                let dx = st.mouse_pkt[1] as i8 as i32;
                let dy = st.mouse_pkt[2] as i8 as i32;
                st.mouse.x = (st.mouse.x + dx).clamp(0, st.max_x);
                st.mouse.y = (st.mouse.y - dy).clamp(0, st.max_y);
                st.mouse.left = (flags & 0x01) != 0;
                st.mouse.right = (flags & 0x02) != 0;
                st.mouse.middle = (flags & 0x04) != 0;
            }
        }
    }
}

pub fn pop_key() -> Option<KeyEvent> {
    without_interrupts(|| INPUT.lock().pop_key())
}

pub fn mouse_state() -> MouseState {
    without_interrupts(|| {
        let input = INPUT.lock();
        let mut mouse = input.mouse;
        mouse.left |= input.usb_buttons & 1 != 0;
        mouse.right |= input.usb_buttons & 2 != 0;
        mouse.middle |= input.usb_buttons & 4 != 0;
        mouse
    })
}

pub(super) fn usb_mouse_motion(dx: i8, dy: i8) {
    without_interrupts(|| {
        let mut input = INPUT.lock();
        input.mouse.x = (input.mouse.x + i32::from(dx)).clamp(0, input.max_x);
        input.mouse.y = (input.mouse.y + i32::from(dy)).clamp(0, input.max_y);
    });
}

pub(super) fn usb_mouse_buttons(buttons: u8) {
    without_interrupts(|| INPUT.lock().usb_buttons = buttons);
}

pub(super) fn usb_key(usage: u8, modifiers: u8) {
    use KeyEvent::*;
    let shift = modifiers & 0x22 != 0;
    let key = match usage {
        0x04..=0x1D => Char(char::from(if shift { b'A' } else { b'a' } + usage - 4)),
        0x1E..=0x27 => Char(scancode_to_char(usage - 0x1C, shift).unwrap()),
        0x28 | 0x58 => Enter,
        0x29 => Escape,
        0x2A => Backspace,
        0x2B => Tab,
        0x2C => Char(' '),
        0x2D..=0x31 => Char(scancode_to_char([0x0C, 0x0D, 0x1A, 0x1B, 0x2B][(usage - 0x2D) as usize], shift).unwrap()),
        0x33..=0x38 => Char(scancode_to_char([0x27, 0x28, 0x29, 0x33, 0x34, 0x35][(usage - 0x33) as usize], shift).unwrap()),
        0x3A => F1,
        0x3B => F2,
        0x3C => F3,
        0x3E => F5,
        0x4F => Right,
        0x50 => Left,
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

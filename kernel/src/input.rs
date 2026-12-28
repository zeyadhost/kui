//! Logical desktop input shared by kernel drivers and host frontends.
//! Physical scancodes, device report formats and raw key queues stay in the drivers.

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

/// US keyboard usages shared by USB hosts. The TTY handles Alt separately
/// and distinguishes interrupt and EOF from control bytes. The shell
/// passes through control bytes and keeps Caps Lock per keyboard.
#[derive(Clone, Copy)]
#[allow(dead_code)] // A kernel image uses just one of the two policies.
pub enum HidKeymap {
    Tty,
    Shell { caps_lock: bool },
}

impl HidKeymap {
    pub fn key(self, code: u8, modifiers: u8) -> Option<KeyEvent> {
        use KeyEvent::*;
        let tty = matches!(self, Self::Tty);
        let ctrl = modifiers & 0x11 != 0;
        let shift = modifiers & 0x22 != 0;
        let nav = |plain, select| if shift { select } else { plain };
        Some(match code {
            0x04 if ctrl => SelectAll,
            0x06 if ctrl && tty => Interrupt,
            0x07 if ctrl && tty => Eof,
            0x04..=0x1d if ctrl => Control(code - 3),
            0x04..=0x1d => {
                if !tty && modifiers & 0x44 != 0 {
                    return None;
                }
                let caps = matches!(self, Self::Shell { caps_lock: true });
                let first = if shift ^ caps { b'A' } else { b'a' };
                Char(char::from(first + code - 4))
            }
            0x28 => Enter,
            0x29 => Escape,
            0x2a => Backspace,
            0x2b => Tab,
            0x2c if ctrl && tty => Control(0),
            0x3a => F1,
            0x3b => F2,
            0x3c => F3,
            0x3e => F5,
            0x4a => nav(Home, SelectHome),
            0x4b => PageUp,
            0x4c => Delete,
            0x4d => nav(End, SelectEnd),
            0x4e => PageDown,
            0x4f => nav(Right, SelectRight),
            0x50 => nav(Left, SelectLeft),
            0x51 => Down,
            0x52 => Up,
            0x58 if tty => Enter,
            0xe3 | 0xe7 if !tty => Super,
            _ => {
                let (lo, hi) = match code {
                    0x1E => ('1', '!'),
                    0x1F => ('2', '@'),
                    0x20 => ('3', '#'),
                    0x21 => ('4', '$'),
                    0x22 => ('5', '%'),
                    0x23 => ('6', '^'),
                    0x24 => ('7', '&'),
                    0x25 => ('8', '*'),
                    0x26 => ('9', '('),
                    0x27 => ('0', ')'),
                    0x2C => (' ', ' '),
                    0x2D => ('-', '_'),
                    0x2E => ('=', '+'),
                    0x2F => ('[', '{'),
                    0x30 => (']', '}'),
                    0x31 => ('\\', '|'),
                    0x32 if !tty => ('#', '~'),
                    0x33 => (';', ':'),
                    0x34 => ('\'', '"'),
                    0x35 => ('`', '~'),
                    0x36 => (',', '<'),
                    0x37 => ('.', '>'),
                    0x38 => ('/', '?'),
                    _ => return None,
                };
                if ctrl && !tty {
                    Control(lo as u8)
                } else {
                    Char(if shift { hi } else { lo })
                }
            }
        })
    }
}

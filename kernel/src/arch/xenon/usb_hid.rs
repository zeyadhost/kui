//! Pure HID boot-protocol and Xbox 360 controller report decoders.

use alloc::vec::Vec;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKey {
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
    Super,
    F1,
    F2,
    F3,
    F5,
}

#[derive(Default, Debug, Clone)]
pub struct KeyboardDecoder {
    prev: [u8; 8],
    prev_gui: bool,
    caps_lock: bool,
}

impl KeyboardDecoder {
    pub const fn new() -> Self {
        Self {
            prev: [0; 8],
            prev_gui: false,
            caps_lock: false,
        }
    }

    pub fn feed(&mut self, report: &[u8]) -> Vec<InputKey> {
        let mut out = Vec::new();
        if report.len() < 8 {
            return out;
        }
        let mut next = [0u8; 8];
        next.copy_from_slice(&report[..8]);
        let mods = next[0];
        let shift = mods & 0x22 != 0;
        let ctrl = mods & 0x11 != 0;
        let alt = mods & 0x44 != 0;
        let gui = mods & 0x88 != 0;

        // Pressing and releasing the Windows / GUI key opens Start when pressed alone.
        let any_key_held = next[2..8].iter().any(|&k| k != 0);
        if !gui && self.prev_gui && !any_key_held {
            out.push(InputKey::Super);
        }
        self.prev_gui = gui && !any_key_held;

        for &code in &next[2..8] {
            if code == 0 || (0x01..=0x03).contains(&code) {
                continue; // phantom / rollover keys
            }
            if self.prev[2..8].contains(&code) {
                continue; // already held
            }
            if code == 0x39 {
                self.caps_lock = !self.caps_lock;
                continue;
            }
            if let Some(key) = map_key(code, shift, ctrl, alt, self.caps_lock) {
                out.push(key);
            }
        }
        self.prev = next;
        out
    }
}

fn map_key(code: u8, shift: bool, ctrl: bool, alt: bool, caps_lock: bool) -> Option<InputKey> {
    use InputKey::*;
    match code {
        0x28 => return Some(Enter),
        0x29 => return Some(Escape),
        0x2A => return Some(Backspace),
        0x2B => return Some(Tab),
        0x4F => return Some(if shift { SelectRight } else { Right }),
        0x50 => return Some(if shift { SelectLeft } else { Left }),
        0x51 => return Some(Down),
        0x52 => return Some(Up),
        0x4A => return Some(if shift { SelectHome } else { Home }),
        0x4D => return Some(if shift { SelectEnd } else { End }),
        0x4C => return Some(Delete),
        0x4B => return Some(PageUp),
        0x4E => return Some(PageDown),
        0x3A => return Some(F1),
        0x3B => return Some(F2),
        0x3C => return Some(F3),
        0x3E => return Some(F5),
        0xE3 | 0xE7 => return Some(Super),
        _ => {}
    }
    if (0x04..=0x1D).contains(&code) {
        if ctrl {
            if code == 0x04 {
                return Some(SelectAll);
            }
            return Some(Control(code - 3));
        }
        if alt {
            return None;
        }
        let base = b'a' + (code - 0x04);
        let ch = if shift ^ caps_lock {
            base.to_ascii_uppercase() as char
        } else {
            base as char
        };
        return Some(Char(ch));
    }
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
        0x32 => ('#', '~'),
        0x33 => (';', ':'),
        0x34 => ('\'', '"'),
        0x35 => ('`', '~'),
        0x36 => (',', '<'),
        0x37 => ('.', '>'),
        0x38 => ('/', '?'),
        _ => return None,
    };
    if ctrl {
        return Some(Control(lo as u8));
    }
    Some(Char(if shift { hi } else { lo }))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MouseReport {
    pub dx: i32,
    pub dy: i32,
    pub wheel: i32,
    pub left: bool,
    pub right: bool,
    pub middle: bool,
}

/// Boot protocol only guarantees buttons and X/Y. Use report protocol only
/// when the descriptor puts relative X, Y and Wheel in bytes 1, 2 and 3.
/// Mice with report IDs, packed axes or other layouts must stay in boot mode.
pub fn has_wheel_layout(mut desc: &[u8]) -> bool {
    if !desc.starts_with(&[0x05, 1, 0x09, 2, 0xa1, 1]) {
        return false;
    }
    let (mut page, mut size, mut count) = (0, 0, 0);
    let mut bits = 0usize;
    let mut usages = Vec::new();
    while let Some((&tag, rest)) = desc.split_first() {
        let len = [0, 1, 2, 4][usize::from(tag & 3)];
        if tag == 0xfe || rest.len() < len {
            return false;
        }
        let (data, next) = rest.split_at(len);
        desc = next;
        match (tag, data) {
            (0x05, [p]) => page = *p,
            (0x75, [n]) => size = usize::from(*n),
            (0x95, [n]) => count = usize::from(*n),
            (0x09, [u]) => usages.push((page, *u)),
            (0x81, [flags]) if bits < 32 => {
                if count == 0 || size == 0 {
                    return false;
                }
                if bits == 0 {
                    if page != 9 || size != 1 || !(3..=8).contains(&count) || flags & 7 != 2 {
                        return false;
                    }
                } else if bits < 8 {
                    if flags & 1 == 0 || bits + size * count != 8 {
                        return false;
                    }
                } else {
                    let axes = [(1, 0x30), (1, 0x31), (1, 0x38)];
                    let start = bits / 8 - 1;
                    if size != 8 || flags & 7 != 6 || axes.get(start..start + count) != Some(&usages[..]) {
                        return false;
                    }
                }
                bits += size * count;
            }
            // Reject unsupported encodings of layout items, IDs and global push/pop.
            _ if matches!(tag & 0xfc, 0x04 | 0x08 | 0x74 | 0x84 | 0x94 | 0xa4 | 0xb4)
                || (tag & 0xfc == 0x80 && bits < 32) => return false,
            _ => {}
        }
        if tag & 0x0c == 0 {
            usages.clear(); // Local usages apply only to the next main item.
        }
    }
    bits == 32
}

pub fn parse_mouse_report(report: &[u8]) -> Option<MouseReport> {
    if report.len() < 3 {
        return None;
    }
    Some(MouseReport {
        dx: i32::from(report[1] as i8),
        dy: i32::from(report[2] as i8),
        wheel: if report.len() >= 4 {
            i32::from(report[3] as i8)
        } else {
            0
        },
        left: report[0] & 0x01 != 0,
        right: report[0] & 0x02 != 0,
        middle: report[0] & 0x04 != 0,
    })
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PadState {
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
    pub lt: u8,
    pub rt: u8,
    pub dpad_up: bool,
    pub dpad_down: bool,
    pub dpad_left: bool,
    pub dpad_right: bool,
    pub start: bool,
    pub back: bool,
    pub lb: bool,
    pub rb: bool,
    pub guide: bool,
    pub a: bool,
    pub b: bool,
    pub x: bool,
    pub y: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadPacket {
    State(PadState),
    Disconnected,
}

/// Gamepad reports are absolute. A quiet frame keeps the last stick/button
/// values, while keyboard shortcuts fire on edges only.
#[derive(Debug, Clone, Copy, Default)]
pub struct PadInput {
    pub state: Option<PadState>,
    last_ms: Option<u64>,
    // Thousandths of a pixel. A light tilt can move less than a pixel per poll.
    carry: [i32; 2],
}

impl PadInput {
    pub fn feed(&mut self, report: &[u8], wireless: bool, keys: &mut Vec<InputKey>) {
        match decode_pad_report(report, wireless) {
            Some(PadPacket::State(pad)) => {
                keys.extend(map_pad_to_keys(&self.state.unwrap_or_default(), &pad));
                self.state = Some(pad);
            }
            Some(PadPacket::Disconnected) => *self = Self::default(),
            None => {}
        }
    }

    pub fn motion(&mut self, now_ms: u64) -> (i32, i32) {
        let Some(pad) = self.state else { return (0, 0) };
        let last = self.last_ms.replace(now_ms).unwrap_or(now_ms);
        // A long stall must not turn the next sample into a screen-wide jump.
        let dt = now_ms.saturating_sub(last).min(64) as i32;
        let mut axis = |value: i16, index: usize| {
            let speed = stick_speed(value);
            let rem = &mut self.carry[index];
            if rem.signum() != speed.signum() {
                *rem = 0;
            }
            *rem += speed * dt;
            let px = *rem / 1000;
            *rem %= 1000;
            px
        };
        (axis(pad.lx, 0), -axis(pad.ly, 1))
    }
}

pub fn decode_pad_report(report: &[u8], wireless: bool) -> Option<PadPacket> {
    let b = if wireless {
        if report.len() >= 2 && report[0] & 0x08 != 0 && report[1] & 0x80 == 0 {
            return Some(PadPacket::Disconnected);
        }
        if report.len() < 18 || report[5] != 0x13 {
            return None;
        }
        &report[4..]
    } else {
        if report.len() < 14 {
            return None;
        }
        report
    };
    let b2 = b[2];
    let b3 = b[3];
    Some(PadPacket::State(PadState {
        lx: i16::from_le_bytes([b[6], b[7]]),
        ly: i16::from_le_bytes([b[8], b[9]]),
        rx: i16::from_le_bytes([b[10], b[11]]),
        ry: i16::from_le_bytes([b[12], b[13]]),
        lt: b[4],
        rt: b[5],
        dpad_up: b2 & 0x01 != 0,
        dpad_down: b2 & 0x02 != 0,
        dpad_left: b2 & 0x04 != 0,
        dpad_right: b2 & 0x08 != 0,
        start: b2 & 0x10 != 0,
        back: b2 & 0x20 != 0,
        lb: b3 & 0x01 != 0,
        rb: b3 & 0x02 != 0,
        guide: b3 & 0x04 != 0,
        a: b3 & 0x10 != 0,
        b: b3 & 0x20 != 0,
        x: b3 & 0x40 != 0,
        y: b3 & 0x80 != 0,
    }))
}

pub const PAD_DEADZONE: i32 = 7800;

/// Pixels per second. Keep a shallow slope near center for precise clicks,
/// then accelerate toward the rim. Both ends of the signed axis reach 1600.
pub fn stick_speed(value: i16) -> i32 {
    let v = i32::from(value);
    let mag = v.abs().min(32767);
    if mag <= PAD_DEADZONE {
        return 0;
    }
    let x = (mag - PAD_DEADZONE) * 1000 / (32767 - PAD_DEADZONE);
    v.signum() * ((320 + 1280 * x / 1000) * x / 1000).max(1)
}

pub fn map_pad_to_keys(prev: &PadState, now: &PadState) -> Vec<InputKey> {
    use InputKey::*;
    let mut keys = Vec::new();
    if now.back && !prev.back {
        keys.push(Escape);
    }
    if now.b && !prev.b {
        keys.push(Escape);
    }
    if now.start && !prev.start {
        keys.push(Super);
    }
    if now.y && !prev.y {
        // Y opens Run (handled as a dedicated shortcut via Super-less Tab alias in shell).
        keys.push(Tab);
    }
    if now.dpad_up && !prev.dpad_up {
        keys.push(Up);
    }
    if now.dpad_down && !prev.dpad_down {
        keys.push(Down);
    }
    if now.dpad_left && !prev.dpad_left {
        keys.push(Left);
    }
    if now.dpad_right && !prev.dpad_right {
        keys.push(Right);
    }
    keys
}

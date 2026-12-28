//! Bounded VT-style presentation state. Escape sequences only update the
//! picture. They never issue command requests, reach the clipboard or open files.
extern crate alloc;
use alloc::{boxed::Box, vec, vec::Vec};
pub const DEFAULT_FG: u32 = 0xe1e7ea;
pub const DEFAULT_BG: u32 = 0x13171c;
const COLORS: [u32; 16] = [
    0x13171c, 0xf48789, 0x83c7ab, 0xe8c888, 0x80acdf, 0xcaa3d7, 0x79cfd1, 0xd9dfe5, 0x667684,
    0xffab98, 0xa6dabe, 0xffda91, 0x99c3f6, 0xe3b8ed, 0x9de1e2, 0xffffff,
];
fn palette(i: u16) -> u32 {
    match i {
        0..=15 => COLORS[i as usize],
        16..=231 => {
            let val = |n: u16| {
                if n % 6 == 0 {
                    0
                } else {
                    55 + 40 * u32::from(n % 6)
                }
            };
            let i = i - 16;
            val(i / 36) << 16 | val(i / 6) << 8 | val(i)
        }
        _ => u32::from(8 + (i.min(255) - 232) * 10) * 0x010101,
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub byte: u8,
    pub ink: u32,
    pub paper: u32,
    pub bold: bool,
}
const BLANK: Cell = Cell {
    byte: b' ',
    ink: DEFAULT_FG,
    paper: DEFAULT_BG,
    bold: false,
};
// Keep the parser separate from its callback target. Control strings have
// fixed storage in no_std vte. No OSC/DCS handlers are installed.
pub struct Screen {
    parser: vte::Parser<128>,
    grid: Grid,
}

impl Screen {
    pub fn new(width: usize, height: usize) -> Self {
        Self {
            parser: vte::Parser::new_with_size(),
            grid: Grid::new(width, height),
        }
    }
    pub fn feed(&mut self, b: u8) {
        self.parser.advance(&mut self.grid, &[b]);
    }
}

impl core::ops::Deref for Screen {
    type Target = Grid;
    fn deref(&self) -> &Grid {
        &self.grid
    }
}
impl core::ops::DerefMut for Screen {
    fn deref_mut(&mut self) -> &mut Grid {
        &mut self.grid
    }
}

pub struct Grid {
    primary: Option<Box<Grid>>,
    pub cells: Vec<Cell>,
    pub width: usize,
    pub height: usize,
    pub x: usize,
    pub y: usize,
    pub visible: bool,
    pub active: bool,
    pub alternate: bool,
    saved: (usize, usize),
    style: Cell,
    inverse: bool,
    wrap: bool,
    top: usize,
    bottom: usize,
    origin: bool,
}
impl Grid {
    fn new(width: usize, height: usize) -> Self {
        let mut s = Self {
            cells: Vec::new(),
            width: 0,
            height: 0,
            x: 0,
            y: 0,
            visible: true,
            active: true,
            alternate: false,
            saved: (0, 0),
            style: BLANK,
            inverse: false,
            primary: None,
            wrap: true,
            top: 0,
            bottom: 0,
            origin: false,
        };
        s.resize(width, height);
        s
    }
    pub fn resize(&mut self, width: usize, height: usize) {
        let (width, height) = (width.clamp(1, 300), height.clamp(1, 120));
        if (width, height) == (self.width, self.height) {
            return;
        }
        let mut cells = vec![BLANK; width * height];
        let n = width.min(self.width);
        for y in 0..self.height.min(height) {
            cells[y * width..y * width + n]
                .copy_from_slice(&self.cells[y * self.width..y * self.width + n]);
        }
        self.cells = cells;
        self.width = width;
        self.height = height;
        self.reset_region();
        self.move_to(self.x, self.y);
    }
    fn move_to(&mut self, x: usize, y: usize) {
        self.x = x.min(self.width - 1);
        self.y = if self.origin {
            y.clamp(self.top, self.bottom - 1)
        } else {
            y.min(self.height - 1)
        };
    }
    fn blank(&self) -> Cell {
        let mut c = self.style;
        if self.inverse {
            core::mem::swap(&mut c.ink, &mut c.paper)
        }
        c
    }
    fn reset_region(&mut self) {
        self.top = 0;
        self.bottom = self.height;
        self.origin = false;
    }
    fn scroll(&mut self, start: usize, count: usize, down: bool) {
        let n = count.min(self.bottom - start) * self.width;
        let range = start * self.width..self.bottom * self.width;
        self.shift(range, n, down);
    }
    fn shift(&mut self, range: core::ops::Range<usize>, n: usize, right: bool) {
        let blank = self.blank();
        let cells = &mut self.cells[range];
        let rest = cells.len() - n;
        if right {
            cells.copy_within(..rest, n);
            cells[..n].fill(blank);
        } else {
            cells.copy_within(n.., 0);
            cells[rest..].fill(blank);
        }
    }
    fn linefeed(&mut self) {
        if self.y + 1 == self.bottom {
            self.scroll(self.top, 1, false);
        } else if self.y + 1 < self.height {
            self.y += 1;
        }
    }
    fn write(&mut self, b: u8) {
        if self.x >= self.width {
            self.x = 0;
            self.linefeed();
        }
        self.cells[self.y * self.width + self.x] = Cell {
            byte: b,
            ..self.blank()
        };
        if self.wrap || self.x + 1 < self.width {
            self.x += 1;
        }
    }
    fn erase(&mut self, screen: bool, n: u16) {
        let start = if screen { 0 } else { self.y * self.width };
        let end = if screen {
            self.cells.len()
        } else {
            (self.y + 1) * self.width
        };
        let at = self.y * self.width + self.x.min(self.width - 1);
        let blank = self.blank();
        match n {
            0 => self.cells[at..end].fill(blank),
            1 => self.cells[start..=at].fill(blank),
            2 | 3 => self.cells[start..end].fill(blank),
            _ => {}
        }
    }
    fn sgr(&mut self, args: &[u16]) {
        let mut i = 0;
        while i < args.len() {
            let n = args[i];
            i += 1;
            match n {
                0 => {
                    self.style = BLANK;
                    self.inverse = false
                }
                1 => self.style.bold = true,
                22 => self.style.bold = false,
                7 => self.inverse = true,
                27 => self.inverse = false,
                30..=37 => self.style.ink = palette(n - 30),
                40..=47 => self.style.paper = palette(n - 40),
                90..=97 => self.style.ink = palette(n - 82),
                100..=107 => self.style.paper = palette(n - 92),
                39 => self.style.ink = DEFAULT_FG,
                49 => self.style.paper = DEFAULT_BG,
                38 | 48 if i < args.len() => {
                    let color = match args[i] {
                        5 if i + 1 < args.len() => {
                            i += 2;
                            palette(args[i - 1])
                        }
                        2 if i + 3 < args.len() => {
                            i += 4;
                            args[i - 3..i]
                                .iter()
                                .fold(0, |c, &v| c << 8 | u32::from(v.min(255)))
                        }
                        _ => break,
                    };
                    if n == 38 {
                        self.style.ink = color
                    } else {
                        self.style.paper = color
                    }
                }
                _ => {}
            }
        }
    }
    fn csi(&mut self, b: u8, args: &[u16], private: bool) {
        let n = args[0];
        if private {
            if matches!(b, b'h' | b'l') {
                let set = b == b'h';
                for &mode in args {
                    match mode {
                        6 => {
                            self.origin = set;
                            self.move_to(0, 0);
                        }
                        25 => self.visible = set,
                        7 => self.wrap = set,
                        47 | 1047 | 1049 if set && !self.alternate => {
                            let mut alternate = Self::new(self.width, self.height);
                            alternate.alternate = true;
                            let primary = core::mem::replace(self, alternate);
                            self.primary = Some(Box::new(primary));
                        }
                        47 | 1047 | 1049 if !set => {
                            if let Some(primary) = self.primary.take() {
                                let size = (self.width, self.height);
                                *self = *primary;
                                self.resize(size.0, size.1);
                            }
                            self.active = false;
                        }
                        _ => {}
                    }
                }
            }
            return;
        }
        let second = args.get(1).copied().unwrap_or(0);
        let num = usize::from(n.max(1));
        let origin = if self.origin { self.top } else { 0 };
        match b {
            b'r' => {
                let end = if second == 0 {
                    self.height
                } else {
                    second as usize
                };
                if num < end && end <= self.height {
                    self.top = num - 1;
                    self.bottom = end;
                    self.move_to(0, 0);
                }
            }
            b'L' | b'M' if (self.top..self.bottom).contains(&self.y) => {
                self.scroll(self.y, num, b == b'L');
                self.x = 0;
            }
            b'S' | b'T' => self.scroll(self.top, num, b == b'T'),
            b'@' | b'P' | b'X' => {
                self.x = self.x.min(self.width - 1);
                let start = self.y * self.width + self.x;
                let n = num.min(self.width - self.x);
                if b == b'X' {
                    let blank = self.blank();
                    self.cells[start..start + n].fill(blank);
                } else {
                    self.shift(start..(self.y + 1) * self.width, n, b == b'@');
                }
            }
            b'm' => self.sgr(args),
            b'H' | b'f' => self.move_to(second.saturating_sub(1) as usize, origin + num - 1),
            b'G' => self.move_to(num - 1, self.y),
            b'd' => self.move_to(self.x, origin + num - 1),
            b'A' => self.move_to(self.x, self.y.saturating_sub(num)),
            b'B' => self.move_to(self.x, self.y + num),
            b'C' => self.move_to(self.x + num, self.y),
            b'D' => self.move_to(self.x.saturating_sub(num), self.y),
            b'E' => self.move_to(0, self.y + num),
            b'F' => self.move_to(0, self.y.saturating_sub(num)),
            b'K' | b'J' => self.erase(b == b'J', n),
            b's' => self.saved = (self.x, self.y),
            b'u' => self.move_to(self.saved.0, self.saved.1),
            _ => {}
        }
    }
}

impl vte::Perform for Grid {
    fn print(&mut self, ch: char) {
        // One fallback cell per decoded scalar, never per UTF-8 byte.
        self.write(if ch.is_ascii() { ch as u8 } else { b'?' });
    }

    fn execute(&mut self, b: u8) {
        match b {
            b'\r' => self.x = 0,
            b'\n' | 11 | 12 => {
                self.x = 0;
                self.linefeed();
            }
            8 => self.x = self.x.saturating_sub(1),
            b'\t' => self.move_to((self.x / 8 + 1) * 8, self.y),
            _ => {}
        }
    }

    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if ignore || !matches!(intermediates, [] | [b'?']) {
            return;
        }
        let mut args = [0; 32];
        let mut count = 0;
        for param in params {
            let [value] = param else { return };
            if count == args.len() {
                return;
            }
            args[count] = *value;
            count += 1;
        }
        self.csi(
            action as u8,
            &args[..count.max(1)],
            !intermediates.is_empty(),
        );
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], ignore: bool, b: u8) {
        if ignore || !intermediates.is_empty() {
            return;
        }
        match b {
            b'M' if self.y == self.top => self.scroll(self.top, 1, true),
            b'M' => self.y = self.y.saturating_sub(1),
            b'D' => self.linefeed(),
            b'E' => {
                self.x = 0;
                self.linefeed();
            }
            b'7' => self.saved = (self.x, self.y),
            b'8' => self.move_to(self.saved.0, self.saved.1),
            b'c' => *self = Self::new(self.width, self.height),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feed(s: &mut Screen, bytes: &[u8]) {
        for &b in bytes {
            s.feed(b)
        }
    }
    #[test]
    fn bounded_scroll_and_edit() {
        let mut s = Screen::new(4, 4);
        let bytes = |s: &Screen| s.cells.iter().map(|c| c.byte).collect::<Vec<_>>();
        feed(&mut s, b"HEAD11112222TAIL\x1b[2;3r\x1b[?6h\x1b[2;1H\n");
        assert_eq!(bytes(&s), b"HEAD2222    TAIL");
        feed(&mut s, b"\x1b[H\x1bMabc\x1b[2G\x1b[@");
        assert_eq!(bytes(&s), b"HEADa bc2222TAIL");
        feed(&mut s, b"\x1b[P\x1b[X\x1b[999B\x1b[999M");
        assert_eq!(bytes(&s), b"HEADa c     TAIL");
        s.resize(2, 1);
        feed(&mut s, b"\x1b[99L\x1b[9999P\x1bM");
        assert_eq!(bytes(&s), b"  ");
    }
    #[test]
    fn sgr_and_cursor_across_chunks() {
        let mut s = Screen::new(8, 3);
        feed(&mut s, b"\x1b[?1049h\x1b[2;4H\x1b[38;2;1;");
        feed(&mut s, b"2;3;48;5;196mA\x1b[0mB");
        assert_eq!(
            s.cells[11],
            Cell {
                byte: b'A',
                ink: 0x010203,
                paper: 0xff0000,
                bold: false
            }
        );
        assert_eq!(
            s.cells[12],
            Cell {
                byte: b'B',
                ..BLANK
            }
        );
        feed(&mut s, b"\x1b[?25l\x1b[2K");
        assert!(!s.visible && s.cells.iter().all(|c| *c == BLANK));
        feed(&mut s, b"\x1b[?1049l");
        assert!(!s.active);
    }
    #[test]
    fn scroll_resize_and_ignored_control_strings() {
        let mut s = Screen::new(4, 2);
        feed(&mut s, b"abcd12345\x1b]52;clipboard\x07\x1bPignore\x1b\\");
        assert_eq!(s.cells[0].byte, b'1');
        assert_eq!(s.cells[4].byte, b'5');
        feed(&mut s, b"\x1b[9999999;9999999H\x1b[s");
        s.resize(2, 1);
        feed(&mut s, b"\x1b[uZ\x1b[1J");
        assert_eq!(s.cells, vec![BLANK; 2]);
    }

    #[test]
    fn nested_alternate_entry_preserves_primary_across_resize() {
        let mut s = Screen::new(12, 3);
        feed(&mut s, b"shell\x1b[?1049;25hfull\x1b[?1049h");
        assert!(s.alternate);
        s.resize(7, 2);
        feed(&mut s, b"\x1b[?1049l");
        assert_eq!((s.width, s.height, s.x, s.y), (7, 2, 5, 0));
        assert_eq!(
            s.cells[..5].iter().map(|c| c.byte).collect::<Vec<_>>(),
            b"shell"
        );
        assert!(!s.alternate);
    }

    #[test]
    fn fragmented_utf8_oversized_osc_and_private_modes() {
        let mut s = Screen::new(8, 2);
        feed(&mut s, b"A\xc3\xa9\x1b]52;");
        for _ in 0..4096 {
            s.feed(b'x');
        }
        feed(&mut s, b"\x1b\\B\x1b[?7;25l");
        assert_eq!(
            s.cells[..3].iter().map(|c| c.byte).collect::<Vec<_>>(),
            b"A?B"
        );
        assert!(!s.visible && !s.wrap);
    }
}

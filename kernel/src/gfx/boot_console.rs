//! The live console owns the framebuffer until the desktop takes over.
//! F1 replays local text only. The lab caller gates private scan rows.
use super::{
    font::{CHAR_H, CHAR_W},
    typography::TextFace,
    Framebuffer,
};
use alloc::{collections::VecDeque, format, string::String};

const MARGIN: i32 = 8;
const LIMIT: usize = 512;

pub struct BootConsole {
    history: VecDeque<String>,
    rows: usize,
    cols: usize,
    top: Option<usize>,
}

pub enum Navigation {
    Open,
    Older,
    Newer,
    First,
    Last,
    Close,
}

impl BootConsole {
    pub fn new(fb: &Framebuffer) -> Self {
        Self {
            history: VecDeque::new(),
            rows: ((fb.height - 2 * MARGIN) / CHAR_H).clamp(1, LIMIT as i32) as usize,
            cols: ((fb.width - 2 * MARGIN) / CHAR_W).max(1) as usize,
            top: None,
        }
    }

    fn paint(fb: &mut Framebuffer, y: i32, text: &str) {
        let error = text.starts_with("lab-log: ERROR");
        if error {
            fb.fill_rect(0, y, fb.width, CHAR_H, 0x9c1515);
        }
        fb.draw_text(
            MARGIN,
            y,
            text,
            if error { 0xffffff } else { 0xc0c0c0 },
            error,
        );
    }

    pub fn push(&mut self, fb: &mut Framebuffer, text: &str, redaction: Option<&str>) {
        for line in text.split('\n') {
            let mut chars = line.chars().peekable();
            loop {
                let part: String = chars.by_ref().take(self.cols).collect();
                let row = self.history.len().min(self.rows - 1);
                let y = MARGIN + row as i32 * CHAR_H;
                if self.history.len() >= self.rows {
                    // Scroll the tightly packed back buffer, never the pitched device.
                    let width = fb.width as usize;
                    let first = MARGIN as usize * width;
                    if row > 0 {
                        fb.back.copy_within(
                            first + CHAR_H as usize * width..(y + CHAR_H) as usize * width,
                            first,
                        );
                    }
                    fb.fill_rect(0, y, fb.width, CHAR_H, 0);
                }
                Self::paint(fb, y, &part);
                self.record(redaction.map_or(part, String::from));
                if chars.peek().is_none() {
                    break;
                }
            }
        }
    }

    pub(crate) fn record(&mut self, line: String) {
        if self.history.len() == LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(line);
    }

    // Private suffixes belong to the local framebuffer and F1 only. The
    // regular push path wraps long escaped names on narrow displays.
    pub fn local_name(&mut self, fb: &mut Framebuffer, public: &str, name: &str) {
        let prefix = if public.is_empty() {
            "wifi: requested name"
        } else {
            public
        };
        self.push(fb, &format!("{prefix} {name}"), None);
    }

    fn page(&self) -> usize {
        self.rows.saturating_sub(1).max(1)
    }

    pub fn visible(&self) -> bool {
        self.top.is_some()
    }

    pub fn scroll_lines(&mut self, lines: i32) {
        let last = self.history.len().saturating_sub(self.page());
        if let Some(top) = &mut self.top {
            *top = top.saturating_add_signed(lines as isize).min(last);
        }
    }

    pub fn navigate(&mut self, action: Navigation) {
        use Navigation::*;
        let last = self.history.len().saturating_sub(self.page());
        let current = self.top.unwrap_or(last);
        self.top = match action {
            Open | Last => Some(last),
            Older => Some(current.saturating_sub(self.page())),
            Newer => Some((current + self.page()).min(last)),
            First => Some(0),
            Close => None,
        };
    }

    pub fn render(&self, fb: &mut Framebuffer) {
        let Some(top) = self.top else { return };
        let face = fb.text_face();
        fb.set_text_face(TextFace::Bitmap);
        fb.clear(0);
        let count = self.history.len();
        let end = (top + self.page()).min(count);
        let title = format!(
            "Boot log  {}-{end} of {count}     Up / Down   Home / End   Esc to return",
            (top + 1).min(count)
        );
        fb.draw_text(MARGIN, MARGIN, &title, 0x90ece0, true);
        for (i, line) in self.history.range(top..end).enumerate() {
            Self::paint(fb, MARGIN + (i as i32 + 1) * CHAR_H, line);
        }
        fb.set_text_face(face);
    }
}

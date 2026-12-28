//! Terminal presentation shared by the native console and TTY host.
//! Keep literal command output separate from the VT control stream.
pub mod vt;

use super::text_edit::TextEdit;
use crate::gfx::controls::{ButtonRole, ControlInput, ControlState};
use crate::gfx::{controls::ControlStyle, typography::TextFace, Framebuffer, Rect};
use crate::input::KeyEvent;
use alloc::{collections::VecDeque, format, string::String, vec::Vec};
use vt::{Cell, Screen, DEFAULT_BG};

pub const NORMAL: u32 = vt::DEFAULT_FG;
pub const PROMPT: u32 = 0x83c7ab;
pub const ERROR: u32 = 0xffab98;
pub const DIM: u32 = 0x9eb8ca;
const HISTORY: usize = 64;
const MAX_LINES: usize = 2048;
pub const LINE_LIMIT: usize = 8192;
const BAR: i32 = 16;

#[derive(Default)]
pub struct Scrollbar {
    pressed: bool,
    grab: Option<i32>,
}

impl Scrollbar {
    fn paint(
        &mut self,
        fb: &mut Framebuffer,
        body: Rect,
        style: ControlStyle,
        input: ControlInput<'_>,
        offset: &mut usize,
        total: usize,
        page: usize,
    ) {
        let x = body.x + body.w - BAR - 2;
        let top = body.y + 2;
        // Reserve the lower right corner for the window's resize grip.
        let bottom = body.y + body.h - 2 * BAR - 2;
        let track = Rect::new(x, top + BAR, BAR, bottom - top - BAR);
        if track.h <= BAR || body.w < 2 * BAR {
            return;
        }
        let max = total.saturating_sub(page);
        *offset = (*offset).min(max);
        let height = if max == 0 {
            track.h
        } else {
            (track.h as usize * page / total).clamp(BAR as usize, track.h as usize - 1) as i32
        };
        let travel = track.h - height;
        let thumb = |scroll: usize| {
            Rect::new(
                x,
                track.y + ((max - scroll) * travel as usize / max.max(1)) as i32,
                BAR,
                height,
            )
        };
        let up = Rect::new(x, top, BAR, BAR);
        let down = Rect::new(x, bottom, BAR, BAR);
        if !input.down || max == 0 {
            *self = Self::default();
        } else if let Some((px, py)) = input.press {
            if !self.pressed {
                self.pressed = true;
                let grip = thumb(*offset);
                if grip.contains(px, py) {
                    self.grab = Some(py - grip.y);
                } else if up.contains(px, py) || down.contains(px, py) || track.contains(px, py) {
                    let step = if track.contains(px, py) { page } else { 1 };
                    *offset = if py < grip.y {
                        (*offset + step).min(max)
                    } else {
                        offset.saturating_sub(step)
                    };
                }
            }
            if let (Some(grab), Some((_, py))) = (self.grab, input.pointer) {
                if py != grab + thumb(*offset).y {
                    let pos = (py - grab - track.y).clamp(0, travel) as usize;
                    *offset = max - (pos * max + travel as usize / 2) / travel as usize;
                }
            }
        }
        fb.fill_rect(x, track.y, BAR, track.h, style.palette.shadow);
        if max != 0 {
            style.button(
                fb,
                thumb(*offset),
                "",
                ButtonRole::Normal,
                ControlState {
                    hovered: self.grab.is_some(),
                    ..Default::default()
                },
            );
        }
        for (rect, dir, disabled) in [(up, 1, *offset == max), (down, -1, *offset == 0)] {
            let state = input.state(fb, rect, "", disabled);
            style.button(fb, rect, "", ButtonRole::Normal, state);
            let shift = i32::from(state.pressed);
            for i in 0..4 {
                fb.fill_rect(
                    x + 7 - i + shift,
                    rect.y + 7 + (i - 1) * dir + shift,
                    1 + 2 * i,
                    1,
                    style.ink(disabled),
                );
            }
        }
    }
}

#[derive(Default)]
pub struct Editor {
    pub text: String,
    edit: TextEdit,
    pub history: VecDeque<String>,
    recall: Option<usize>,
    draft: String,
}

impl Editor {
    pub fn replace(&mut self, s: String) {
        self.text = s;
        self.edit.reset(self.text.len());
    }
    pub fn take(&mut self) -> String {
        self.recall = None;
        self.draft.clear();
        self.edit.reset(0);
        core::mem::take(&mut self.text)
    }
    pub fn remember(&mut self, line: &str) {
        if !line.trim().is_empty() && self.history.back().map(String::as_str) != Some(line) {
            if self.history.len() == HISTORY {
                self.history.pop_front();
            }
            self.history.push_back(line.into());
        }
    }
    pub fn key(&mut self, key: KeyEvent, limit: usize) {
        match key {
            KeyEvent::Up if !self.history.is_empty() => {
                if self.recall.is_none() {
                    self.draft = self.text.clone();
                }
                let i = self.recall.unwrap_or(self.history.len()).saturating_sub(1);
                self.recall = Some(i);
                self.replace(self.history[i].clone());
            }
            KeyEvent::Down => {
                if let Some(i) = self.recall {
                    self.recall = (i + 1 < self.history.len()).then_some(i + 1);
                    self.replace(
                        self.recall
                            .map_or_else(|| self.draft.clone(), |n| self.history[n].clone()),
                    );
                }
            }
            KeyEvent::Escape => {
                self.take();
            }
            _ => {
                self.edit.key(&mut self.text, key, limit);
            }
        }
    }
}

enum Line {
    Text {
        ink: u32,
        text: String,
        prompt: usize,
    },
    Styled(Vec<Cell>),
}
impl Line {
    fn len(&self) -> usize {
        match self {
            Self::Text { text, .. } => text.len(),
            Self::Styled(cells) => cells.len(),
        }
    }
    fn rows(&self, cols: usize) -> usize {
        self.len().max(1).div_ceil(cols)
    }
}
#[derive(Default)]
pub struct Transcript(VecDeque<Line>);

fn literal(c: char) -> u8 {
    if c.is_ascii_graphic() {
        c as u8
    } else if c.is_ascii() {
        b' '
    } else {
        b'?'
    }
}
impl Transcript {
    pub fn welcome() -> Self {
        let mut lines = Self::default();
        lines.line(
            NORMAL,
            &format!("kui Terminal {}", env!("CARGO_PKG_VERSION")),
        );
        lines.line(DIM, "Type 'help' for commands.");
        lines
    }
    fn append(&mut self, line: Line) {
        if self.0.len() == MAX_LINES {
            self.0.pop_front();
        }
        self.0.push_back(line);
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn contains(&self, needle: &str) -> bool {
        self.0
            .iter()
            .any(|l| matches!(l,Line::Text{text,..} if text.contains(needle)))
    }
    pub fn print(&mut self, ink: u32, text: &str) {
        for line in text.lines() {
            self.line(ink, line);
        }
    }
    pub fn line(&mut self, ink: u32, line: &str) {
        let clean: String = line.chars().map(|c| literal(c) as char).collect();
        let prefix = if ink == PROMPT {
            clean.find("$ ").map_or(clean.len(), |n| n + 2)
        } else {
            0
        };
        for start in (0..clean.len().max(1)).step_by(LINE_LIMIT) {
            let end = (start + LINE_LIMIT).min(clean.len());
            self.append(Line::Text {
                ink,
                text: clean[start..end].into(),
                prompt: prefix.min(end).saturating_sub(start),
            });
        }
    }
    pub fn finish(&mut self, s: &Screen) {
        if s.alternate {
            return;
        }
        let rows = s.cells.chunks(s.width);
        let Some(last) = rows
            .clone()
            .rposition(|row| row.iter().any(|c| c.byte != b' '))
        else {
            return;
        };
        for row in rows.take(last + 1) {
            let len = row
                .iter()
                .rposition(|c| c.byte != b' ' || c.paper != DEFAULT_BG)
                .map_or(0, |i| i + 1);
            self.append(Line::Styled(row[..len].into()));
        }
    }
}

pub struct Prompt<'a> {
    pub prefix: &'a str,
    pub shell: bool,
    /// None while the reader is waiting or echo is disabled.
    pub editor: Option<&'a Editor>,
}

struct View {
    x: i32,
    y: i32,
    pitch: i32,
    cols: usize,
    rows: usize,
    bg: u32,
    style: ControlStyle,
}
impl View {
    fn new(r: Rect, style: ControlStyle, raw: bool) -> Self {
        let pitch = if style.is_compact() && !raw { 17 } else { 18 };
        Self {
            x: r.x + 10,
            y: r.y + 8,
            pitch,
            cols: ((r.w - 20 - BAR) / 8).clamp(1, 300) as usize,
            rows: ((r.h - 16) / pitch).clamp(1, 120) as usize,
            bg: if style.is_compact() { style.plot() } else { 0 },
            style,
        }
    }
    fn cell(&self, fb: &mut Framebuffer, index: usize, c: Cell, selected: bool, cursor: bool) {
        if index >= self.cols * self.rows {
            return;
        }
        let x = self.x + (index % self.cols) as i32 * 8;
        let y = self.y + (index / self.cols) as i32 * self.pitch;
        let mut ink = c.ink;
        let mut paper = if c.paper == DEFAULT_BG {
            self.bg
        } else {
            c.paper
        };
        if selected {
            let (fill, text, _) = self.style.edit_colors();
            paper = fill;
            ink = text;
        }
        if cursor {
            paper = if self.style.is_compact() {
                self.style.bright()
            } else {
                NORMAL
            };
            ink = self.bg;
        }
        if paper != self.bg {
            if cursor {
                fb.fill_rect(x, y + 1, 8, 15, paper);
            } else {
                fb.fill_rect(x, y, 8, self.pitch, paper);
            }
        }
        if c.byte != b' ' {
            fb.draw_char(x, y, c.byte as char, ink, c.bold);
        }
    }
    fn text_cell(&self, byte: u8, ink: u32, i: usize, prefix: usize) -> Cell {
        let ink = if ink == PROMPT {
            if i >= prefix {
                NORMAL
            } else if i + 2 >= prefix {
                if self.style.is_compact() {
                    0xc1c8cc
                } else {
                    0xe8c888
                }
            } else if self.style.is_compact() {
                self.style.bright()
            } else if i >= 3 {
                0x94bce2
            } else {
                PROMPT
            }
        } else if ink == DIM && self.style.is_compact() {
            self.style.palette.muted
        } else {
            ink
        };
        Cell {
            byte,
            ink,
            paper: DEFAULT_BG,
            bold: false,
        }
    }

    fn shell(
        &self,
        fb: &mut Framebuffer,
        lines: &Transcript,
        prompt: Prompt<'_>,
        scroll: &mut usize,
        bar: &mut Scrollbar,
        body: Rect,
        input_state: ControlInput<'_>,
        active: bool,
    ) {
        let cols = self.cols;
        let prefix = prompt.prefix.chars().count();
        let input = prompt.editor.map_or("", |e| e.text.as_str());
        let cursor = prompt
            .editor
            .map(|e| prefix + input[..e.edit.caret(input)].chars().count());
        let selected = prompt
            .editor
            .map(|e| e.edit.selection(input))
            .unwrap_or(0..0);
        let live_cells = (prefix + input.chars().count()).max(cursor.map_or(0, |c| c + 1));
        let live_rows = live_cells.max(1).div_ceil(cols);
        let output_rows: usize = lines.0.iter().map(|l| l.rows(cols)).sum();
        let capacity = self.rows.saturating_sub(live_rows);
        bar.paint(
            fb,
            body,
            self.style,
            input_state,
            scroll,
            output_rows,
            capacity,
        );
        *scroll = (*scroll).min(output_rows.saturating_sub(capacity));
        let browsing = *scroll != 0;
        let start = output_rows.saturating_sub(capacity + *scroll);
        let end = (start + self.rows).min(output_rows);
        let mut row = 0;
        for line in &lines.0 {
            if row >= end {
                break;
            }
            let n = line.rows(cols);
            if row + n > start {
                let first = start.saturating_sub(row) * cols;
                let last = line.len().min((end - row) * cols);
                let base = row.saturating_sub(start) * cols;
                for i in first..last {
                    let cell = match line {
                        Line::Text { ink, text, prompt } => {
                            self.text_cell(text.as_bytes()[i], *ink, i, *prompt)
                        }
                        Line::Styled(cells) => cells[i],
                    };
                    self.cell(fb, base + i - first, cell, false, false);
                }
            }
            row += n;
        }
        let base = (end - start) * cols;
        if browsing {
            return;
        }
        // If a command spans more than the entire viewport, pan by whole
        // rows to keep its insertion point visible, including pending wrap.
        let first = (cursor.unwrap_or(live_cells.saturating_sub(1)) / cols + 1)
            .saturating_sub(self.rows)
            * cols;
        let head = prompt.prefix.chars().map(|c| (c, false));
        let tail = input
            .char_indices()
            .map(|(i, c)| (c, selected.contains(&i)));
        for (i, (c, sel)) in head
            .chain(tail)
            .chain(core::iter::once((' ', false)))
            .enumerate()
            .skip(first)
            .take(self.rows * cols)
        {
            let cell = self.text_cell(
                literal(c),
                if prompt.shell { PROMPT } else { NORMAL },
                i,
                prefix,
            );
            self.cell(
                fb,
                base + i - first,
                cell,
                active && sel,
                active && cursor == Some(i),
            );
        }
    }
}

/// Return the exact cell and pixel geometry for TIOCGWINSZ.
pub fn draw(
    fb: &mut Framebuffer,
    r: Rect,
    style: ControlStyle,
    active: bool,
    lines: &Transcript,
    prompt: Prompt<'_>,
    scroll: &mut usize,
    bar: &mut Scrollbar,
    input: ControlInput<'_>,
    screen: Option<&mut Screen>,
) -> [u16; 4] {
    let view = View::new(r, style, screen.is_some());
    let face = fb.text_face();
    let clip = fb.clip();
    fb.set_text_face(if style.is_compact() {
        TextFace::Terminal
    } else {
        TextFace::Bitmap
    });
    if let Some(bounds) = clip.map_or(Some(r), |c| c.intersect(r)) {
        fb.set_clip(Some(bounds));
        if style.is_compact() {
            style.well(fb, r, view.bg);
        } else {
            fb.fill_rect(r.x, r.y, r.w, r.h, view.bg);
        }
        if let Some(s) = screen {
            bar.paint(fb, r, style, input, scroll, 0, view.rows);
            s.resize(view.cols, view.rows);
            let cursor = s.y * s.width + s.x.min(s.width - 1);
            for (i, &cell) in s.cells.iter().enumerate() {
                view.cell(fb, i, cell, false, active && s.visible && i == cursor);
            }
        } else {
            view.shell(fb, lines, prompt, scroll, bar, r, input, active);
        }
        fb.set_clip(clip);
    }
    fb.set_text_face(face);
    // Clients query TIOCGWINSZ before their first escape sequence. The
    // denser shell layout would advertise a row the VT cannot display.
    let view = View::new(r, style, true);
    [
        view.rows as u16,
        view.cols as u16,
        (view.cols * 8) as u16,
        (view.rows as i32 * view.pitch) as u16,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    const IDLE: ControlInput<'static> = ControlInput {
        pointer: None,
        press: None,
        down: false,
        focus: None,
    };
    use crate::gfx::win95::{ChromeStyle, Win95Palette};

    #[test]
    fn history_keeps_the_draft_and_edits_only_the_selection() {
        let mut edit = Editor::default();
        for n in 0..80 {
            edit.remember(&format!("echo {n}"));
        }
        edit.remember("echo 79");
        assert_eq!(edit.history.len(), 64);
        edit.replace("draft".into());
        edit.key(KeyEvent::Up, 200);
        assert_eq!(edit.text, "echo 79");
        edit.key(KeyEvent::Down, 200);
        assert_eq!(edit.text, "draft");
        edit.key(KeyEvent::SelectLeft, 200);
        edit.key(KeyEvent::Char('s'), 200);
        assert_eq!(edit.take(), "drafs");
        edit.key(KeyEvent::Down, 200);
        assert!(edit.text.is_empty());
    }

    #[test]
    fn transcript_bounds_literal_output_and_preserves_vt_colours() {
        let mut log = Transcript::default();
        log.line(NORMAL, "expired");
        for _ in 0..MAX_LINES {
            log.line(DIM, "test");
        }
        log.line(NORMAL, "\x1b[2Jtext");
        assert!(!log.contains("expired") && log.contains(" [2Jtext"));
        let mut s = Screen::new(8, 2);
        for &b in b"\x1b[31mR\x1b[32mG" {
            s.feed(b);
        }
        log.finish(&s);
        assert_eq!(log.len(), MAX_LINES);
        let Line::Styled(cells) = log.0.back().unwrap() else {
            panic!()
        };
        assert_ne!(cells[0].ink, cells[1].ink);
        assert_eq!(cells.len(), 2);
    }

    #[test]
    fn tty_size_before_first_escape_matches_the_full_screen_grid() {
        let mut fb = Framebuffer::offscreen(676, 376);
        let bounds = Rect::new(0, 0, 676, 376);
        let style = ControlStyle::new(ChromeStyle::Compact, Win95Palette::default());
        let mut paint = |screen| {
            let prompt = Prompt {
                prefix: "$ ",
                shell: true,
                editor: None,
            };
            draw(
                &mut fb,
                bounds,
                style,
                true,
                &Transcript::default(),
                prompt,
                &mut 0,
                &mut Scrollbar::default(),
                IDLE,
                screen,
            )
        };
        let initial = paint(None);
        let mut vt = Screen::new(initial[1] as usize, initial[0] as usize);
        for b in format!("\x1b[{};1HNew file", initial[0]).bytes() {
            vt.feed(b);
        }
        assert_eq!(initial, paint(Some(&mut vt)));
        assert_eq!(initial, [20, 80, 640, 360]);
        assert_eq!(vt.cells[19 * vt.width].byte, b'N');
    }

    #[test]
    fn cursor_wrap_and_reflow_use_real_font_cells_and_restore_clip() {
        let mut editor = Editor::default();
        editor.replace("abcdef".into());
        let mut log = Transcript::default();
        log.line(NORMAL, "history");
        for chrome in [ChromeStyle::Compact, ChromeStyle::Classic] {
            let style = ControlStyle::new(chrome, Win95Palette::default());
            let pitch = if style.is_compact() { 17 } else { 18 };
            let cursor = if style.is_compact() {
                style.bright()
            } else {
                NORMAL
            };
            let mut fb = Framebuffer::offscreen(180, 120);
            let clip = Rect::new(4, 4, 170, 108);
            fb.set_clip(Some(clip));
            let face = fb.text_face();
            for (width, row, col) in [(8, 2, 0), (16, 1, 8)] {
                let bounds = Rect::new(5, 5, 20 + BAR + width * 8, 16 + 4 * pitch);
                let mut paint = |active, echo| {
                    let prompt = Prompt {
                        prefix: "$ ",
                        shell: true,
                        editor: if echo { Some(&editor) } else { None },
                    };
                    draw(
                        &mut fb,
                        bounds,
                        style,
                        active,
                        &log,
                        prompt,
                        &mut 0,
                        &mut Scrollbar::default(),
                        IDLE,
                        None,
                    );
                    let view = View::new(bounds, style, false);
                    assert_eq!(
                        (view.rows, view.cols, view.pitch),
                        (4, width as usize, pitch)
                    );
                    assert_eq!(fb.clip(), Some(clip));
                    assert!(fb.text_face() == face);
                    let x = 15 + col * 8;
                    let y = 13 + row * pitch;
                    (1..16).all(|dy| fb.back[((y + dy) * 180 + x) as usize] == cursor)
                };
                assert!(paint(true, true));
                assert!(!paint(false, true));
                assert!(!paint(true, false));
            }
        }
    }
}

//! Single-line editor state and a shared painted viewport for native and OpenUI fields.

use alloc::string::String;
use core::cell::Cell;
use core::ops::Range;

use crate::drivers::ps2::KeyEvent;
use crate::gfx::{font::CHAR_H, typography::TextFace, Framebuffer, Rect};

#[derive(Default)]
pub struct TextEdit {
    cursor: usize,
    anchor: usize,
    scroll: Cell<i32>,
}

#[derive(Debug, Clone, Copy)]
pub struct FieldView {
    pub rect: Rect,
    pub face: TextFace,
    pub scroll: i32,
}

fn boundary(text: &str, index: usize) -> usize {
    let mut i = index.min(text.len());
    while !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn previous(text: &str, cursor: usize) -> usize {
    text[..cursor]
        .char_indices()
        .next_back()
        .map_or(0, |(i, _)| i)
}

fn next(text: &str, cursor: usize) -> usize {
    cursor + text[cursor..].chars().next().map_or(0, char::len_utf8)
}

impl TextEdit {
    pub fn reset(&mut self, cursor: usize) {
        self.cursor = cursor;
        self.anchor = cursor;
        self.scroll.set(0);
    }

    fn selection(&self, text: &str) -> Range<usize> {
        let cursor = boundary(text, self.cursor);
        let anchor = boundary(text, self.anchor);
        cursor.min(anchor)..cursor.max(anchor)
    }

    pub fn click(&mut self, text: &str, view: FieldView, x: i32) {
        self.reset(view.face.index_at(text, x - view.rect.x + view.scroll));
        self.scroll.set(view.scroll);
    }

    pub fn drag(&mut self, text: &str, view: FieldView, x: i32) {
        let relative = (x - view.rect.x).clamp(-12, view.rect.w.max(0) + 12);
        self.cursor = view.face.index_at(text, relative + self.scroll.get());
    }

    pub fn key(&mut self, text: &mut String, key: KeyEvent, max_bytes: usize) -> bool {
        use KeyEvent::*;

        let mut cursor = boundary(text, self.cursor);
        let mut selection = self.selection(text);
        let selected = !selection.is_empty();
        let (position, extend) = match key {
            Left => (
                if selected {
                    selection.start
                } else {
                    previous(text, cursor)
                },
                false,
            ),
            Right => (
                if selected {
                    selection.end
                } else {
                    next(text, cursor)
                },
                false,
            ),
            SelectLeft => (previous(text, cursor), true),
            SelectRight => (next(text, cursor), true),
            Home => (0, false),
            End => (text.len(), false),
            SelectHome => (0, true),
            SelectEnd => (text.len(), true),
            SelectAll => {
                self.anchor = 0;
                self.cursor = text.len();
                return true;
            }
            Char(ch) => {
                let mut encoded = [0; 4];
                let insert = ch.encode_utf8(&mut encoded);
                if text.len() - selection.len() + insert.len() > max_bytes {
                    return true;
                }
                cursor = selection.start + insert.len();
                text.replace_range(selection, insert);
                (cursor, false)
            }
            Delete | Backspace => {
                if !selected {
                    if key == Backspace {
                        selection.start = previous(text, cursor);
                    } else {
                        selection.end = next(text, cursor);
                    }
                }
                cursor = selection.start;
                text.replace_range(selection, "");
                (cursor, false)
            }
            _ => return false,
        };
        self.cursor = position;
        if !extend {
            self.anchor = position;
        }
        true
    }
}

pub fn paint_field(
    fb: &mut Framebuffer,
    field: Rect,
    text: &str,
    ink: u32,
    selection_colors: (u32, u32),
    edit: Option<&TextEdit>,
    caret_on: bool,
) -> FieldView {
    let face = fb.text_face();
    let view = Rect::new(
        field.x + 6,
        field.y + (field.h - CHAR_H) / 2,
        field.w - 12,
        CHAR_H,
    );
    let mut result = FieldView {
        rect: view,
        face,
        scroll: 0,
    };
    if view.w <= 0 {
        return result;
    }
    let Some(edit) = edit else {
        fb.draw_text_clipped(view.x, view.y, view.w, text, ink, false);
        return result;
    };

    let caret = face.measure(&text[..boundary(text, edit.cursor)], false);
    let width = face.measure(text, false);
    // Leave room for a caret at the last insertion point.
    let maximum_scroll = (width + 1 - view.w).max(0);
    let scroll = edit
        .scroll
        .get()
        .min(maximum_scroll)
        .clamp((caret + 1 - view.w).max(0), caret);
    result.scroll = scroll;
    edit.scroll.set(scroll);

    let previous = fb.clip();
    let clip = previous.map_or(Some(view), |rect| rect.intersect(view));
    if clip.is_none() {
        return result;
    }
    fb.set_clip(clip);

    let x = view.x - scroll;
    let range = edit.selection(text);
    if range.is_empty() {
        fb.draw_text(x, view.y, text, ink, false);
    } else {
        let start = x + face.measure(&text[..range.start], false);
        let end = start + face.measure(&text[range.clone()], false);
        fb.fill_rect(start, view.y, end - start, view.h, selection_colors.0);
        fb.draw_text(x, view.y, &text[..range.start], ink, false);
        fb.draw_text(
            start,
            view.y,
            &text[range.clone()],
            selection_colors.1,
            false,
        );
        fb.draw_text(end, view.y, &text[range.end..], ink, false);
    }
    if caret_on {
        if face == TextFace::Terminal && range.is_empty() {
            fb.fill_rect(x + caret, view.y + 1, 8, 15, ink);
            if let Some(ch) = text[edit.cursor..].chars().next() {
                fb.draw_char(x + caret, view.y, ch, selection_colors.0, false);
            }
        } else if face == TextFace::Bitmap && range.is_empty() && edit.cursor == text.len() {
            fb.draw_char(x + caret, view.y, '_', ink, false);
        } else {
            fb.fill_rect(x + caret, view.y + 1, 1, view.h - 2, ink);
        }
    }
    fb.set_clip(previous);
    result
}

//! Single-line editor state and a shared painted viewport for native and OpenUI fields.

use alloc::string::String;
use core::cell::Cell;
use core::ops::Range;

use crate::input::KeyEvent;
use crate::gfx::{controls::ControlStyle, font::CHAR_H, typography::TextFace, Framebuffer, Rect};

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

    pub(crate) fn caret(&self, text: &str) -> usize { boundary(text, self.cursor) }

    pub(crate) fn selection(&self, text: &str) -> Range<usize> {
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

impl ControlStyle {
    /// Selection fill, selected ink and caret for native and generated editors.
    pub fn edit_colors(self) -> (u32, u32, u32) {
        let p = self.palette;
        if self.is_compact() {
            (p.accent, self.legible(p.text, p.accent), self.bright())
        } else {
            (p.accent, p.field_bg, p.text)
        }
    }
}

pub fn paint_field(
    fb: &mut Framebuffer,
    field: Rect,
    text: &str,
    ink: u32,
    (selection, selected_ink, caret_ink): (u32, u32, u32),
    edit: Option<&TextEdit>,
    caret_on: bool,
) -> FieldView {
    let face = fb.text_face();
    let pad = if face == TextFace::Compact { 7 } else { 6 };
    let view = Rect::new(
        field.x + pad,
        field.y + (field.h - CHAR_H) / 2,
        field.w - 2 * pad,
        CHAR_H,
    );
    let mut result = FieldView {
        rect: view,
        face,
        scroll: 0,
    };
    let previous = fb.clip();
    let clip = if face == TextFace::Compact {
        let inner = Rect::new(field.x + 2, field.y + 2, field.w - 4, field.h - 4);
        view.intersect(inner)
            .and_then(|r| previous.map_or(Some(r), |p| p.intersect(r)))
    } else {
        previous.map_or(Some(view), |rect| rect.intersect(view))
    };
    if view.w <= 0 || clip.is_none() {
        return result;
    }
    let Some(edit) = edit else {
        fb.set_clip(clip);
        fb.draw_text_clipped(view.x, view.y, view.w, text, ink, false);
        fb.set_clip(previous);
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

    fb.set_clip(clip);

    let x = view.x - scroll;
    let range = edit.selection(text);
    if range.is_empty() {
        fb.draw_text(x, view.y, text, ink, false);
    } else {
        let start = x + face.measure(&text[..range.start], false);
        let end = start + face.measure(&text[range.clone()], false);
        fb.fill_rect(start, view.y, end - start, view.h, selection);
        fb.draw_text(x, view.y, &text[..range.start], ink, false);
        fb.draw_text(start, view.y, &text[range.clone()], selected_ink, false);
        fb.draw_text(end, view.y, &text[range.end..], ink, false);
    }
    if caret_on {
        if face == TextFace::Compact {
            fb.fill_rect(x + caret, view.y, 1, view.h, caret_ink);
        } else if face == TextFace::Terminal && range.is_empty() {
            fb.fill_rect(x + caret, view.y + 1, 8, 15, ink);
            if let Some(ch) = text[edit.cursor..].chars().next() {
                fb.draw_char(x + caret, view.y, ch, selection, false);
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

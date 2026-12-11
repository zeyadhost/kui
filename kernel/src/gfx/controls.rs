//! Shared control painting. Callers use the same rectangles for layout and input.

use alloc::vec::Vec;

use super::font::CHAR_H;
use super::typography::TextFace;
use super::win95::{
    draw_bevel_raised, draw_bevel_sunken, draw_bevel_thin_sunken, draw_button, draw_groupbox,
    mix_color, ChromeStyle, Win95Palette,
};
use super::{Framebuffer, Rect};

/// Compact defaults shared by native windows, OpenUI widgets, and shell chrome.
pub mod compact {
    use super::Win95Palette;

    pub const TITLE_HEIGHT: i32 = 28;
    pub const TASKBAR_HEIGHT: i32 = 36;
    pub const STATUS_HEIGHT: i32 = 20;
    pub const TAB_HEIGHT: i32 = 24;
    pub const TAB_MIN_WIDTH: i32 = 68;
    pub const TAB_LABEL_PAD: i32 = 10;
    pub const TAB_PAGE_INSET: i32 = 10;
    pub const TAB_PAGE_EXTRA: i32 = 22;
    pub const CELL_PAD_Y: i32 = 2;
    pub const TABLE_HEADER_END: i32 = 22;
    pub const TABLE_ROWS_Y: i32 = TABLE_HEADER_END + CELL_PAD_Y;
    pub const TABLE_BOTTOM_PAD: i32 = 4;
    pub const ACTION_HEIGHT: i32 = 26;
    pub const ACTION_WIDTH: i32 = 80;
    pub const ACTION_GAP: i32 = 8;
    pub const DIALOG_PAD: i32 = 10;
    pub const RUN_MIN_HEIGHT: i32 = 174;

    pub(in crate::gfx) fn chrome_palette(base: Win95Palette) -> Win95Palette {
        Win95Palette {
            face: 0xD3D5D7,
            light: 0xE4E5E6,
            shadow: 0x9B9FA2,
            dark_shadow: 0x666D72,
            title_active_l: 0x526677,
            title_inactive_l: 0xDBDDE0,
            title_inactive_text: 0x363D43,
            title_text: 0xF6F7F8,
            text: 0x252D33,
            muted: 0x565E65,
            ..base
        }
    }

    pub(super) fn content_palette(base: Win95Palette) -> Win95Palette {
        Win95Palette {
            face: 0xE4E6E8,
            light: 0xEEF0F2,
            field_bg: 0xF9FAFB,
            shadow: 0xA6AFB6,
            dark_shadow: 0x697681,
            accent: 0x395E79,
            text: 0x252D33,
            muted: 0x58636D,
            ok: 0x366047,
            err: 0x973E3D,
            ..base
        }
    }
}

/// Right-aligned, equal-height dialog actions. The row can shrink without overlap.
pub fn dialog_actions(row: Rect) -> [Rect; 2] {
    let gap = compact::ACTION_GAP.min(row.w.max(0));
    let w = ((row.w - gap) / 2).clamp(0, compact::ACTION_WIDTH);
    let trailing = row.x + row.w - w;
    [
        Rect::new(trailing - gap - w, row.y, w, compact::ACTION_HEIGHT),
        Rect::new(trailing, row.y, w, compact::ACTION_HEIGHT),
    ]
}

pub fn trailing_action(row: Rect) -> Rect {
    let w = row.w.clamp(0, compact::ACTION_WIDTH);
    Rect::new(row.x + row.w - w, row.y, w, compact::ACTION_HEIGHT)
}

pub fn compact_tab_rects<'a>(
    bounds: Rect,
    face: TextFace,
    labels: impl Iterator<Item = &'a str>,
    label_pad: i32,
    minimum: i32,
) -> Vec<Rect> {
    let preferred: Vec<i32> = labels
        .map(|label| (face.measure(label, false) + 2 * label_pad).max(minimum))
        .collect();
    let total: i32 = preferred.iter().sum();
    let available = bounds.w.min(total).max(0);
    let mut end = 0;
    let mut preferred_end = 0;
    preferred
        .into_iter()
        .map(|width| {
            preferred_end += width;
            // Round cumulative edges so the row stays contiguous at narrow widths.
            let next = (i64::from(preferred_end) * i64::from(available) / i64::from(total)) as i32;
            let rect = Rect::new(bounds.x + end, bounds.y, next - end, compact::TAB_HEIGHT);
            end = next;
            rect
        })
        .collect()
}

#[derive(Clone, Copy)]
pub struct ControlStyle {
    compact: bool,
    pub palette: Win95Palette,
}

#[derive(Clone, Copy, Default)]
pub struct ControlState {
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
    pub disabled: bool,
}

#[derive(Clone, Copy)]
pub struct ControlInput<'a> {
    pub pointer: Option<(i32, i32)>,
    pub press: Option<(i32, i32)>,
    pub down: bool,
    pub focus: Option<&'a str>,
}

impl ControlInput<'_> {
    pub fn state(self, fb: &Framebuffer, rect: Rect, key: &str, disabled: bool) -> ControlState {
        let contains = |point: Option<(i32, i32)>| {
            point.is_some_and(|(x, y)| {
                rect.contains(x, y) && fb.clip().is_none_or(|clip| clip.contains(x, y))
            })
        };
        let over = contains(self.pointer);
        let held = contains(self.press);
        ControlState {
            hovered: !disabled && over && !self.down,
            pressed: !disabled && over && self.down && held,
            focused: !disabled && self.focus == Some(key),
            disabled,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonRole {
    Normal,
    Primary,
    Destructive,
}

impl ControlStyle {
    pub fn new(style: ChromeStyle, mut palette: Win95Palette) -> Self {
        let compact = style == ChromeStyle::Compact;
        if compact && palette == Win95Palette::default() {
            palette = compact::content_palette(palette);
        }
        Self { compact, palette }
    }

    pub fn is_compact(self) -> bool {
        self.compact
    }

    pub fn selection(self) -> u32 {
        mix_color(self.palette.face, self.palette.accent, 49)
    }

    pub fn ink(self, disabled: bool) -> u32 {
        let p = self.palette;
        if self.compact && disabled {
            mix_color(p.face, p.text, 110)
        } else {
            p.text
        }
    }

    fn plate(self, fb: &mut Framebuffer, r: Rect, fill: u32, border: u32) {
        fb.fill_rect(r.x, r.y, r.w, r.h, fill);
        fb.stroke_rect(r.x, r.y, r.w, r.h, border);
    }

    pub fn focus(self, fb: &mut Framebuffer, r: Rect, state: ControlState) {
        if self.compact && state.focused && !state.disabled && r.w > 5 && r.h > 5 {
            let inset = if r.h <= CHAR_H { 0 } else { 2 };
            fb.stroke_rect(
                r.x + inset,
                r.y + inset,
                r.w - 2 * inset,
                r.h - 2 * inset,
                self.palette.accent,
            );
        }
    }

    pub fn button(
        self,
        fb: &mut Framebuffer,
        r: Rect,
        label: &str,
        role: ButtonRole,
        state: ControlState,
    ) {
        let p = self.palette;
        if !self.compact {
            // The legacy unavailable Power button used bold text.
            draw_button(
                fb,
                r,
                label,
                &p,
                state.pressed,
                role == ButtonRole::Primary,
                state.disabled,
            );
            return;
        }

        let (tint, strength) = match role {
            ButtonRole::Primary => (p.accent, 54),
            ButtonRole::Destructive => (p.err, 22),
            ButtonRole::Normal => (p.text, 0),
        };
        let (fill, border) = if state.disabled {
            (p.face, mix_color(p.face, p.shadow, 110))
        } else if state.pressed {
            (mix_color(p.face, tint, strength + 53), p.dark_shadow)
        } else if state.hovered {
            (mix_color(p.field_bg, tint, strength + 24), p.dark_shadow)
        } else {
            (
                mix_color(p.light, tint, strength),
                match role {
                    ButtonRole::Normal => p.shadow,
                    ButtonRole::Primary => p.accent,
                    ButtonRole::Destructive => mix_color(p.shadow, tint, 114),
                },
            )
        };
        self.plate(fb, r, fill, border);
        self.focus(fb, r, state);
        let bold = !state.disabled && role != ButtonRole::Normal;
        let avail = (r.w - 12).max(0);
        let shown = fb.text_width(label, bold);
        let ink = if !state.disabled && role == ButtonRole::Destructive {
            p.err
        } else {
            self.ink(state.disabled)
        };
        fb.draw_text_clipped(
            r.x + (r.w - shown.min(avail)) / 2,
            fb.text_face().center_line(r.y, r.h),
            avail,
            label,
            ink,
            bold,
        );
    }

    pub fn well(self, fb: &mut Framebuffer, r: Rect, fill: u32) {
        let p = self.palette;
        if self.compact {
            self.plate(fb, r, fill, p.shadow);
        } else {
            draw_bevel_sunken(fb, r, &p);
            fb.fill_rect(r.x + 2, r.y + 2, r.w - 4, r.h - 4, fill);
        }
    }

    pub fn field(self, fb: &mut Framebuffer, r: Rect, state: ControlState) {
        let p = self.palette;
        self.well(
            fb,
            r,
            if self.compact && state.disabled {
                p.light
            } else {
                p.field_bg
            },
        );
        if self.compact && !state.disabled {
            if state.focused {
                fb.stroke_rect(r.x, r.y, r.w, r.h, p.accent);
                self.focus(fb, r, state);
            } else if state.hovered {
                fb.stroke_rect(r.x, r.y, r.w, r.h, p.dark_shadow);
            }
        }
    }

    pub fn panel(self, fb: &mut Framebuffer, r: Rect) {
        let p = self.palette;
        if self.compact {
            self.plate(fb, r, p.face, p.shadow);
        } else {
            draw_bevel_raised(fb, r, &p);
        }
    }

    pub fn rule(self, fb: &mut Framebuffer, x: i32, y: i32, width: i32) {
        let p = self.palette;
        fb.fill_rect(x, y, width, 1, p.shadow);
        if !self.compact {
            fb.fill_rect(x, y + 1, width, 1, p.highlight);
        }
    }

    pub fn group(self, fb: &mut Framebuffer, r: Rect, label: &str) {
        let p = self.palette;
        if !self.compact {
            draw_groupbox(fb, r, label, &p);
        } else if label.is_empty() {
            self.rule(fb, r.x + 10, r.y + 4, r.w - 20);
        } else {
            let width = (r.w - 20).max(0);
            fb.draw_text_clipped(r.x + 10, r.y, width, label, p.text, true);
            let rule_start = (fb.text_width(label, true) + 10).min(width);
            self.rule(
                fb,
                r.x + 10 + rule_start,
                r.y + CHAR_H / 2,
                width - rule_start,
            );
        }
    }

    pub fn compact_tab(
        self,
        fb: &mut Framebuffer,
        rect: Rect,
        label: &str,
        selected: bool,
        last: bool,
        state: ControlState,
        label_pad: i32,
    ) {
        if rect.w <= 0 {
            return;
        }
        let p = self.palette;
        let fill = if selected {
            p.face
        } else if state.pressed {
            self.selection()
        } else if state.hovered {
            p.field_bg
        } else {
            p.light
        };
        let right_border = i32::from(last);
        fb.fill_rect(rect.x, rect.y, rect.w, rect.h, fill);
        fb.fill_rect(rect.x, rect.y, rect.w, 1, p.shadow);
        fb.fill_rect(rect.x, rect.y + 1, 1, rect.h - 1, p.shadow);
        if last {
            fb.fill_rect(rect.x + rect.w - 1, rect.y + 1, 1, rect.h - 1, p.shadow);
        }
        if selected {
            let seam_width = rect.w - 1 - right_border;
            fb.fill_rect(rect.x + 1, rect.y + rect.h, seam_width, 1, p.face);
        }
        self.focus(fb, rect, state);
        fb.draw_text_clipped(
            rect.x + label_pad,
            fb.text_face().center_line(rect.y, rect.h),
            rect.w - 2 * label_pad,
            label,
            p.text,
            false,
        );
    }

    pub fn classic_tab(
        self,
        fb: &mut Framebuffer,
        r: Rect,
        page_y: i32,
        label: &str,
        selected: bool,
    ) {
        let p = self.palette;
        draw_bevel_raised(fb, r, &p);
        if selected {
            fb.fill_rect(r.x + 2, page_y, r.w - 4, 3, p.face);
        }
        fb.draw_text_clipped(
            r.x + 10,
            r.y + (r.h - CHAR_H) / 2,
            r.w - 16,
            label,
            p.text,
            selected,
        );
    }

    pub fn table_header(self, fb: &mut Framebuffer, r: Rect, last: bool) {
        let p = self.palette;
        if self.compact {
            fb.fill_rect(r.x, r.y, r.w, r.h, p.face);
            fb.fill_rect(r.x, r.y + r.h - 1, r.w, 1, p.shadow);
            if !last {
                fb.fill_rect(r.x + r.w - 1, r.y, 1, r.h - 1, p.shadow);
            }
        } else {
            draw_bevel_raised(fb, r, &p);
        }
    }

    pub fn plot_samples(
        self,
        fb: &mut Framebuffer,
        plot: Rect,
        values: &[f64],
        low: f64,
        high: f64,
        ink: u32,
    ) {
        let span = (high - low).max(1.0);
        let intervals = values.len().saturating_sub(1).max(1) as i32;
        let point = |index: usize, value: f64| {
            let x = plot.x + index as i32 * plot.w / intervals;
            let y = plot.y + plot.h - (((value - low) / span) * f64::from(plot.h)) as i32;
            (x, y)
        };
        for (i, pair) in values.windows(2).enumerate() {
            let (x0, y0) = point(i, pair[0]);
            let (x1, y1) = point(i + 1, pair[1]);
            fb.draw_line(x0, y0, x1, y1, ink);
        }
    }

    pub fn progress(self, fb: &mut Framebuffer, r: Rect, fraction: f64) {
        let p = self.palette;
        let fill = ((r.w - 4).max(0) as f64 * fraction) as i32;
        if self.compact {
            self.plate(fb, r, p.light, p.shadow);
            fb.fill_rect(r.x + 2, r.y + 2, fill, r.h - 4, p.accent);
        } else {
            draw_bevel_sunken(fb, r, &p);
            for x in (0..fill).step_by(10) {
                fb.fill_rect(r.x + 2 + x, r.y + 2, (fill - x).min(8), r.h - 4, p.accent);
            }
        }
    }

    pub fn slider(self, fb: &mut Framebuffer, track: Rect, thumb: Rect, state: ControlState) {
        let p = self.palette;
        if self.compact {
            self.plate(fb, track, p.light, p.shadow);
            if !state.disabled {
                let amount = (thumb.x + thumb.w / 2 - track.x - 1).clamp(0, track.w - 2);
                fb.fill_rect(track.x + 1, track.y + 1, amount, track.h - 2, p.accent);
            }
            let fill = if state.pressed {
                self.selection()
            } else if state.hovered {
                p.field_bg
            } else {
                p.light
            };
            let border = if state.disabled {
                p.shadow
            } else {
                p.dark_shadow
            };
            self.plate(fb, thumb, fill, border);
            self.focus(fb, thumb, state);
        } else {
            draw_bevel_thin_sunken(fb, track, &p);
            for i in 0..=10 {
                fb.fill_rect(
                    track.x + i * (track.w - 1) / 10,
                    track.y + 8,
                    1,
                    3,
                    p.shadow,
                );
            }
            draw_bevel_raised(fb, thumb, &p);
        }
    }

    pub fn checkbox(self, fb: &mut Framebuffer, r: Rect, checked: bool, state: ControlState) {
        let p = self.palette;
        if self.compact {
            let fill = if checked || state.pressed {
                self.selection()
            } else {
                p.field_bg
            };
            let border = if state.focused {
                p.accent
            } else if state.hovered {
                p.dark_shadow
            } else {
                p.shadow
            };
            self.plate(fb, r, if state.disabled { p.light } else { fill }, border);
        } else {
            self.well(fb, r, p.field_bg);
        }
        if checked {
            let ink = self.ink(state.disabled);
            for dy in 0..2 {
                fb.draw_line(r.x + 3, r.y + 6 + dy, r.x + 6, r.y + 9 + dy, ink);
                fb.draw_line(r.x + 6, r.y + 9 + dy, r.x + 11, r.y + 4 + dy, ink);
            }
        }
    }
}

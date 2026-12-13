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
    use super::{Rect, Win95Palette};

    pub const UNIT: i32 = 4;
    pub const MENU_WIDTH: i32 = 288;
    pub const MENU_ROW: i32 = 28;
    pub const SHORTCUT_PITCH: i32 = 76;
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
    pub const ACTION_HEIGHT: i32 = 28;
    pub const ACTION_WIDTH: i32 = 88;
    pub const ACTION_GAP: i32 = 2 * UNIT;
    pub const DIALOG_PAD: i32 = 12;
    // 31 px of chrome, 23 px resize clearance, then header, field,
    // one full feedback line, action row and the gap between them.
    pub const RUN_MIN_HEIGHT: i32 = 184;

    /// Reclaim outer margins before shrinking System. Run must keep its
    /// feedback line even on a 600 px tall screen with a visible taskbar.
    pub fn initial_windows(height: i32, width: i32, preferred: i32, minimum: i32) -> (Rect, Rect) {
        let room = height - RUN_MIN_HEIGHT;
        let gap = if room < minimum + DIALOG_PAD { ACTION_GAP } else { DIALOG_PAD };
        let system_h = (room - gap).clamp(minimum, preferred);
        let top = (room - gap - system_h).clamp(0, 24);
        let system = Rect::new(116, top, width, system_h);
        let run = Rect::new(system.x, (top + system_h + gap).min(room).max(0), width, RUN_MIN_HEIGHT);
        (system, run)
    }

    pub const SELECTION: u32 = 0xB9E4DB;
    pub const HOVER: u32 = 0xD5EEE8;
    pub const PRESS: u32 = 0x9BD6CA;
    pub const DIVIDER: u32 = 0xBACDCC;
    pub const ACCENT: u32 = 0x006C65;
    pub const FOCUS: i32 = 2;

    /// Allocate the last complete line to a count when data is clipped.
    pub fn table_rows(total: usize, height: i32, row_height: i32) -> (usize, bool) {
        let capacity = ((height - TABLE_ROWS_Y - TABLE_BOTTOM_PAD).max(0) / row_height) as usize;
        let overflow = total > capacity.min(5);
        let rows = total.min(5).min(capacity.saturating_sub(usize::from(overflow)));
        (rows, overflow && capacity > 0)
    }

    pub(in crate::gfx) fn chrome_palette(base: Win95Palette) -> Win95Palette {
        Win95Palette {
            desktop: 0x126864,
            face: 0xDFE9E8,
            light: 0xEDF3F2,
            field_bg: 0xFFFFFF,
            shadow: 0x748A8C,
            dark_shadow: 0x475F62,
            title_active_l: 0x254B50,
            title_inactive_l: 0xD5E2E1,
            title_inactive_text: 0x475F62,
            title_text: 0xF6FCFA,
            accent: ACCENT,
            text: 0x172F33,
            muted: 0x475F62,
            ok: 0x236542,
            warn: 0x875100,
            err: 0xA03535,
            ..base
        }
    }

    pub(super) fn content_palette(base: Win95Palette) -> Win95Palette {
        let chrome = chrome_palette(base);
        Win95Palette {
            face: chrome.light,
            light: chrome.face,
            ..chrome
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

// A theme switch preserves the window size. Allow 58 px for Classic chrome,
// 144 through the retry line, 6 clearance and 32 for actions and bottom inset.
pub const GATEWAY_MIN_HEIGHT: i32 = 240;

pub fn gateway_footer(body: Rect) -> (i32, [Rect; 2]) {
    let pad = compact::DIALOG_PAD;
    let retry_y = body.y + pad + 116;
    let row = Rect::new(
        body.x + pad,
        body.y + body.h - compact::ACTION_HEIGHT - compact::UNIT,
        body.w - 2 * pad,
        compact::ACTION_HEIGHT,
    );
    (retry_y, dialog_actions(row))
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
        self.tint(compact::SELECTION, 49)
    }

    fn tint(self, token: u32, strength: i32) -> u32 {
        let p = self.palette;
        if self.compact && (p == compact::content_palette(Win95Palette::default())
            || p == compact::chrome_palette(Win95Palette::default())) {
            token
        } else {
            mix_color(p.face, p.accent, strength)
        }
    }

    pub fn hover(self) -> u32 {
        self.tint(compact::HOVER, 28)
    }

    pub fn press(self) -> u32 {
        self.tint(compact::PRESS, 80)
    }

    pub fn row(self, fb: &mut Framebuffer, r: Rect, base: u32, selected: bool, state: ControlState) {
        let fill = if state.disabled {
            base
        } else if state.pressed {
            self.press()
        } else if selected {
            self.selection()
        } else if state.hovered {
            self.hover()
        } else {
            base
        };
        fb.fill_rect(r.x, r.y, r.w, r.h, fill);
        self.focus(fb, r, state);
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
            let width = if r.h < CHAR_H + 4 { 1 } else { compact::FOCUS };
            for i in 0..width {
                fb.stroke_rect(r.x + i, r.y + i, r.w - 2 * i, r.h - 2 * i, self.palette.accent);
            }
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

        let (fill, border) = if state.disabled {
            (p.face, mix_color(p.face, p.shadow, 110))
        } else {
            match role {
                ButtonRole::Normal if state.pressed => (self.press(), p.accent),
                ButtonRole::Normal if state.hovered => (self.hover(), p.accent),
                ButtonRole::Normal => (p.field_bg, p.shadow),
                ButtonRole::Primary => {
                    let fill = if state.pressed {
                        mix_color(p.accent, 0, 54)
                    } else if state.hovered {
                        mix_color(p.accent, p.text, 48)
                    } else {
                        p.accent
                    };
                    (fill, p.accent)
                }
                ButtonRole::Destructive => {
                    let amount = if state.pressed { 60 } else if state.hovered { 32 } else { 10 };
                    (mix_color(p.field_bg, p.err, amount), p.err)
                }
            }
        };
        self.plate(fb, r, fill, border);
        self.focus(fb, r, state);
        if state.focused && !state.disabled && role == ButtonRole::Primary && r.w > 8 && r.h >= 20 {
            fb.stroke_rect(r.x + 2, r.y + 2, r.w - 4, r.h - 4, p.field_bg);
        }
        let bold = !state.disabled && role != ButtonRole::Normal;
        let avail = (r.w - 12).max(0);
        let shown = fb.text_width(label, bold);
        let ink = match role {
            _ if state.disabled => self.ink(true),
            ButtonRole::Primary => p.field_bg,
            ButtonRole::Destructive => p.err,
            ButtonRole::Normal => p.text,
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
        let ink = if self.compact && p == compact::content_palette(Win95Palette::default()) {
            compact::DIVIDER
        } else {
            p.shadow
        };
        fb.fill_rect(x, y, width, 1, ink);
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
        let fill = if state.pressed {
            self.press()
        } else if selected {
            p.face
        } else if state.hovered {
            self.hover()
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
            fb.fill_rect(rect.x, rect.y, rect.w, 2, p.accent);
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
            let fill = if state.disabled {
                p.light
            } else if state.pressed {
                self.press()
            } else if state.hovered {
                self.hover()
            } else {
                p.field_bg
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
            let fill = if state.pressed {
                self.press()
            } else if checked {
                self.selection()
            } else if state.hovered {
                self.hover()
            } else {
                p.field_bg
            };
            let border = if state.disabled {
                p.shadow
            } else if state.focused {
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

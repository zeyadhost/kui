//! Shared control painting. Callers use the same rectangles for layout and input.

use alloc::vec::Vec;

use super::font::CHAR_H;
use super::typography::TextFace;
use super::win95::{
    draw_bevel_raised, draw_bevel_sunken, draw_bevel_thin_sunken, draw_button, draw_groupbox,
    ChromeStyle, Win95Palette,
};
use super::{Framebuffer, Rect};

/// Compact defaults shared by native windows, OpenUI widgets, and shell chrome.
pub mod compact {
    use super::{Rect, Win95Palette};

    pub const UNIT: i32 = 4;
    pub const MENU_WIDTH: i32 = 206;
    pub const MENU_ROW: i32 = 23;
    pub const SHORTCUT_PITCH: i32 = 65;
    pub const TITLE_HEIGHT: i32 = 22;
    pub const TASKBAR_HEIGHT: i32 = 30;
    pub const STATUS_HEIGHT: i32 = 20;
    pub const TAB_HEIGHT: i32 = 24;
    pub const TAB_MIN_WIDTH: i32 = 64;
    pub const TAB_LABEL_PAD: i32 = 10;
    pub const TAB_PAGE_INSET: i32 = 12;
    pub const TAB_PAGE_EXTRA: i32 = 22;
    pub const CELL_PAD_Y: i32 = 2;
    pub const TABLE_HEADER_END: i32 = 22;
    pub const TABLE_ROWS_Y: i32 = TABLE_HEADER_END + CELL_PAD_Y;
    pub const TABLE_BOTTOM_PAD: i32 = 4;
    pub const ACTION_HEIGHT: i32 = 24;
    pub const ACTION_WIDTH: i32 = 88;
    pub const ACTION_GAP: i32 = 2 * UNIT;
    pub const DIALOG_PAD: i32 = 12;
    pub const RUN_MIN_HEIGHT: i32 = 172;

    /// Reclaim outer margins before shrinking System. Run must keep its
    /// feedback line even on a 600 px tall screen with a visible taskbar.
    pub fn initial_windows(height: i32, width: i32, preferred: i32, minimum: i32) -> (Rect, Rect) {
        let run_h = if height < 620 { 184 } else { RUN_MIN_HEIGHT };
        let room = height - run_h;
        let gap = if room < minimum + DIALOG_PAD {
            ACTION_GAP
        } else {
            DIALOG_PAD
        };
        let system_h = (room - gap).clamp(minimum, preferred);
        let top = (room - gap - system_h).clamp(0, 20);
        let system = Rect::new(116, top, width, system_h);
        let run = Rect::new(
            system.x,
            (top + system_h + gap).min(room).max(0),
            600,
            run_h,
        );
        (system, run)
    }

    pub const TASK_HEIGHT: i32 = 23;
    pub const SELECTION: u32 = 0x006B68;
    pub const HOVER: u32 = 0x475055;
    pub const PRESS: u32 = 0x303438;
    pub const DIVIDER: u32 = 0x212427;
    pub const ACCENT: u32 = SELECTION;
    pub const BRIGHT: u32 = 0x32D4C2;
    pub const FOCUS: i32 = 1;

    /// Allocate the last complete line to a count when data is clipped.
    pub fn table_rows(total: usize, height: i32, row_height: i32) -> (usize, bool) {
        let capacity = ((height - TABLE_ROWS_Y - TABLE_BOTTOM_PAD).max(0) / row_height) as usize;
        let overflow = total > capacity.min(5);
        let rows = total
            .min(5)
            .min(capacity.saturating_sub(usize::from(overflow)));
        (rows, overflow && capacity > 0)
    }

    pub(in crate::gfx) fn chrome_palette(_base: Win95Palette) -> Win95Palette {
        Win95Palette {
            desktop: 0x1A3033,
            face: 0x373B3F,
            light: 0x53595F,
            highlight: 0x777F85,
            field_bg: 0x14181B,
            shadow: DIVIDER,
            dark_shadow: 0x0C0E10,
            title_active_l: ACCENT,
            title_active_r: ACCENT,
            title_inactive_l: 0x2A2E32,
            title_inactive_r: 0x2A2E32,
            title_inactive_text: 0xC1C8CC,
            title_text: 0xF3F5F6,
            accent: ACCENT,
            text: 0xF3F5F6,
            muted: 0xC1C8CC,
            ok: BRIGHT,
            warn: 0xF3F5F6,
            err: 0xF3F5F6,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Bevel {
    Raised,
    Container,
    Recess,
    Held,
    Shallow,
    Lift,
    Flat,
}

fn luminance(color: u32) -> f32 {
    let channel = |shift: u32| {
        let v = ((color >> shift) & 255) as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            libm::powf((v + 0.055) / 1.055, 2.4)
        }
    };
    0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0)
}

fn blend(a: u32, b: u32, percent: u32) -> u32 {
    let c = |shift: u32| {
        let x = (a >> shift) & 255;
        let y = (b >> shift) & 255;
        (x * (100 - percent) + y * percent + 50) / 100
    };
    c(16) << 16 | c(8) << 8 | c(0)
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
        .map(|label| {
            (face.measure(label, false).max(face.measure(label, true)) + 2 * label_pad).max(minimum)
        })
        .collect();
    compact_tab_widths(bounds, &preferred)
}

pub fn compact_tab_widths(bounds: Rect, preferred: &[i32]) -> Vec<Rect> {
    let total: i32 = preferred.iter().sum::<i32>().max(1);
    let available = bounds.w.min(total).max(0);
    let mut end = 0;
    let mut preferred_end = 0;
    preferred
        .iter()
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
    /// Paint the taskbar bevel and return the Start button's paint and hit bounds.
    pub fn taskbar_frame(self, fb: &mut Framebuffer, y: i32) -> Rect {
        let p = self.palette;
        let style = if self.is_compact() { ChromeStyle::Compact } else { ChromeStyle::Classic };
        fb.fill_rect(0, y, fb.width, style.taskbar_height(), p.face);
        if self.is_compact() {
            fb.fill_rect(0, y, fb.width, 1, p.light);
            fb.fill_rect(0, y + 1, fb.width, 1, p.highlight);
            fb.fill_rect(85, y + 5, 1, 21, p.shadow);
            fb.fill_rect(86, y + 5, 1, 21, p.highlight);
            Rect::new(4, y + 4, 76, style.task_height())
        } else {
            fb.fill_rect(0, y, fb.width, 1, p.highlight);
            Rect::new(3, y + 4, 82, style.task_height())
        }
    }

    pub fn new(style: ChromeStyle, mut palette: Win95Palette) -> Self {
        let compact = style == ChromeStyle::Compact;
        if compact && palette == Win95Palette::default() {
            palette = compact::chrome_palette(palette);
        }
        Self { compact, palette }
    }

    pub fn is_compact(self) -> bool {
        self.compact
    }

    fn charcoal(self) -> bool {
        self.compact && self.palette == compact::chrome_palette(Win95Palette::default())
    }

    fn role(self, default: u32, custom: u32) -> u32 {
        if self.charcoal() {
            default
        } else {
            custom
        }
    }

    pub fn selection(self) -> u32 {
        self.palette.accent
    }
    pub fn bright(self) -> u32 {
        self.role(compact::BRIGHT, self.palette.accent)
    }
    pub fn plot(self) -> u32 {
        self.role(0x080C0E, self.palette.field_bg)
    }
    pub fn grid(self) -> u32 {
        self.role(0x243639, self.palette.shadow)
    }
    pub fn disabled(self) -> u32 {
        self.role(0x9BA3A9, blend(self.palette.face, self.palette.text, 43))
    }
    pub fn checked(self) -> u32 {
        self.role(0x27514F, blend(self.palette.face, self.palette.accent, 36))
    }
    pub fn hover(self) -> u32 {
        self.role(
            compact::HOVER,
            blend(self.palette.face, self.palette.accent, 12),
        )
    }
    pub fn press(self) -> u32 {
        self.role(
            compact::PRESS,
            blend(self.palette.face, self.palette.accent, 24),
        )
    }

    fn contrast_ink(self, ink: u32, fill: u32, required: f32) -> u32 {
        if !self.compact || self.charcoal() {
            return ink;
        }
        let a = luminance(ink) + 0.05;
        let b = luminance(fill) + 0.05;
        if a.max(b) >= required * a.min(b) {
            ink
        } else if b * b > 0.0525 {
            0
        } else {
            0xffffff
        }
    }

    pub fn legible(self, ink: u32, fill: u32) -> u32 {
        self.contrast_ink(ink, fill, 4.5)
    }

    fn ring(fb: &mut Framebuffer, r: Rect, near: u32, far: u32) {
        if r.w < 2 || r.h < 2 {
            return;
        }
        fb.fill_rect(r.x, r.y, r.w - 1, 1, near);
        fb.fill_rect(r.x, r.y, 1, r.h - 1, near);
        fb.fill_rect(r.x, r.y + r.h - 1, r.w, 1, far);
        fb.fill_rect(r.x + r.w - 1, r.y, 1, r.h, far);
    }

    pub fn bevel(self, fb: &mut Framebuffer, r: Rect, kind: Bevel, fill: u32) {
        use Bevel::*;
        let p = self.palette;
        let (h, l, s, k) = (p.highlight, p.light, p.shadow, p.dark_shadow);
        fb.fill_rect(r.x, r.y, r.w, r.h, fill);
        let (near, far, inner) = match kind {
            Raised => (h, k, Some((l, s))),
            Container => (l, k, Some((h, s))),
            Recess => (s, h, Some((k, l))),
            Held => (k, h, Some((s, l))),
            Shallow => (s, h, None),
            Lift => (h, s, None),
            Flat => return,
        };
        Self::ring(fb, r, near, far);
        if let Some((a, b)) = inner {
            Self::ring(fb, Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 2), a, b);
        }
    }

    pub fn row(
        self,
        fb: &mut Framebuffer,
        r: Rect,
        base: u32,
        selected: bool,
        state: ControlState,
    ) {
        let fill = if state.disabled {
            base
        } else if state.pressed {
            self.checked()
        } else if selected {
            self.selection()
        } else if state.hovered {
            self.hover()
        } else {
            base
        };
        self.bevel(fb, r, Bevel::Flat, fill);
        self.focus_on(fb, r, state, fill);
    }

    pub fn ink(self, disabled: bool) -> u32 {
        if self.compact && disabled {
            self.disabled()
        } else {
            self.palette.text
        }
    }

    pub fn focus(self, fb: &mut Framebuffer, r: Rect, state: ControlState) {
        self.focus_on(fb, r, state, self.palette.face);
    }

    pub fn focus_on(self, fb: &mut Framebuffer, r: Rect, state: ControlState, fill: u32) {
        if !self.compact || !state.focused || state.disabled || r.w < 9 || r.h < 9 {
            return;
        }
        let ink = if fill == self.selection() || fill == self.checked() {
            self.palette.text
        } else {
            self.bright()
        };
        let ink = self.contrast_ink(ink, fill, 3.0);
        for x in 3..r.w - 3 {
            for y in [3, r.h - 4] {
                if (x + y) % 2 == 0 {
                    fb.put_pixel(r.x + x, r.y + y, ink);
                }
            }
        }
        for y in 4..r.h - 4 {
            for x in [3, r.w - 4] {
                if (x + y) % 2 == 0 {
                    fb.put_pixel(r.x + x, r.y + y, ink);
                }
            }
        }
    }

    fn button_face(self, state: ControlState) -> (Bevel, u32) {
        if !state.disabled && state.pressed {
            (Bevel::Held, self.press())
        } else if !state.disabled && state.hovered {
            (Bevel::Raised, self.hover())
        } else {
            (Bevel::Raised, self.palette.face)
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

        let (kind, fill) = self.button_face(state);
        let primary = role == ButtonRole::Primary && !state.disabled;
        let face = if primary {
            Self::ring(fb, r, p.dark_shadow, p.dark_shadow);
            Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 2)
        } else {
            r
        };
        self.bevel(fb, face, kind, fill);
        let bold = !state.disabled && role != ButtonRole::Normal;
        let avail = (r.w - 12).max(0);
        let shown = fb.text_width(label, bold).min(avail);
        let shift = i32::from(state.pressed && !state.disabled);
        if r.h >= CHAR_H {
            fb.draw_text_clipped(
                r.x + (r.w - shown) / 2 + shift,
                fb.text_face().center_line(r.y, r.h) + shift,
                avail,
                label,
                self.legible(self.ink(state.disabled), fill),
                bold,
            );
        }
        self.focus_on(fb, r, state, fill);
    }

    pub fn well(self, fb: &mut Framebuffer, r: Rect, fill: u32) {
        let p = self.palette;
        if self.compact {
            self.bevel(fb, r, Bevel::Recess, fill);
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
                self.press()
            } else {
                p.field_bg
            },
        );
        if self.compact && !state.disabled {
            let inner = Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 2);
            if state.focused {
                let c = self.contrast_ink(self.bright(), p.field_bg, 3.0);
                Self::ring(fb, inner, c, c);
            } else if state.hovered {
                Self::ring(fb, inner, p.dark_shadow, p.highlight);
            }
        }
    }

    pub fn panel(self, fb: &mut Framebuffer, r: Rect) {
        let p = self.palette;
        if self.compact {
            self.bevel(fb, r, Bevel::Raised, p.face);
        } else {
            draw_bevel_raised(fb, r, &p);
        }
    }

    pub fn rule(self, fb: &mut Framebuffer, x: i32, y: i32, width: i32) {
        let p = self.palette;
        fb.fill_rect(x, y, width, 1, p.shadow);
        fb.fill_rect(x, y + 1, width, 1, p.highlight);
    }

    pub fn group(self, fb: &mut Framebuffer, r: Rect, label: &str) {
        let p = self.palette;
        if !self.compact {
            draw_groupbox(fb, r, label, &p);
        } else if label.is_empty() {
            self.rule(fb, r.x + 10, r.y + 4, r.w - 20);
        } else {
            fb.draw_text_clipped(r.x, r.y, r.w, label, self.legible(p.text,p.face), true);
            let start = (fb.text_width(label, true) + 12).min(r.w);
            self.rule(fb, r.x + start, r.y + 7, r.w - start);
        }
    }

    pub fn compact_tab(
        self,
        fb: &mut Framebuffer,
        rect: Rect,
        label: &str,
        selected: bool,
        _last: bool,
        state: ControlState,
        label_pad: i32,
    ) {
        if rect.w <= 0 {
            return;
        }
        let p = self.palette;
        let drop = if selected { 0 } else { 2 };
        let r = Rect::new(rect.x, rect.y + drop, rect.w, rect.h - drop);
        let (kind, fill) = if selected {
            (Bevel::Raised, p.face)
        } else if state.disabled || !(state.pressed || state.hovered) {
            (Bevel::Raised, self.press())
        } else {
            self.button_face(state)
        };
        // The page is already painted. Inactive tabs end above its top edge.
        // The active tab spans both rows of the edge, with no bottom bevel.
        let visible = if selected {
            r
        } else {
            Rect::new(r.x, r.y, r.w, compact::TAB_PAGE_EXTRA - drop)
        };
        let parent = fb.clip();
        let Some(clip) = parent.map_or(Some(visible), |c| c.intersect(visible)) else {
            return;
        };
        fb.set_clip(Some(clip));
        // Place both bottom strokes outside the clip so the sides stay vertical.
        self.bevel(fb, Rect { h: visible.h + 2, ..visible }, kind, fill);
        fb.set_clip(parent);
        let ink = if state.disabled {
            self.disabled()
        } else if selected || state.hovered || state.pressed {
            p.text
        } else {
            p.muted
        };
        let pad = label_pad.min((r.w - 4).max(0) / 2);
        let w = (r.w - 2 * pad).max(0);
        fb.draw_text_clipped(
            r.x + (r.w - fb.text_width(label, selected).min(w)) / 2,
            r.y + 3,
            w,
            label,
            self.legible(ink, fill),
            selected,
        );
        self.focus_on(fb, r, state, fill);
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

    pub fn table_header(self, fb: &mut Framebuffer, r: Rect, _last: bool) {
        self.panel(fb, r);
    }

    pub fn plot_well(self, fb: &mut Framebuffer, r: Rect) -> Rect {
        self.well(fb, r, self.plot());
        let area = Rect::new(r.x + 3, r.y + 3, (r.w - 6).max(0), (r.h - 6).max(0));
        for x in (0..area.w).step_by(16) {
            fb.fill_rect(area.x + x, area.y, 1, area.h, self.grid());
        }
        for y in (0..area.h).step_by(16) {
            fb.fill_rect(area.x, area.y + y, area.w, 1, self.grid());
        }
        area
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
        let fill = ((r.w - 4).max(0) as f64 * fraction.clamp(0.0, 1.0)) as i32;
        if self.compact {
            self.well(fb, r, p.field_bg);
            fb.fill_rect(r.x + 2, r.y + 2, fill, r.h - 4, self.bright());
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
            self.well(fb, track, p.field_bg);
            let amount = (thumb.x + thumb.w / 2 - track.x - 2).clamp(0, (track.w - 4).max(0));
            fb.fill_rect(
                track.x + 2,
                track.y + 2,
                amount,
                track.h - 4,
                if state.disabled {
                    self.disabled()
                } else {
                    self.bright()
                },
            );
            let (kind, fill) = self.button_face(state);
            self.bevel(fb, thumb, kind, fill);
            let x = thumb.x + thumb.w / 2;
            fb.fill_rect(x - 1, thumb.y + 6, 1, 8, p.shadow);
            fb.fill_rect(x, thumb.y + 6, 1, 8, p.highlight);
            self.focus(
                fb,
                Rect::new(track.x, thumb.y - 2, track.w, thumb.h + 4),
                state,
            );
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
            let fill = if state.disabled {
                p.face
            } else if state.pressed {
                self.press()
            } else if state.hovered {
                p.title_inactive_l
            } else {
                p.field_bg
            };
            self.well(fb, r, fill);
        } else {
            self.well(fb, r, p.field_bg);
        }
        if checked {
            let ink = if self.compact && !state.disabled {
                self.bright()
            } else {
                self.ink(state.disabled)
            };
            for dy in 0..2 {
                fb.draw_line(r.x + 3, r.y + 6 + dy, r.x + 6, r.y + 9 + dy, ink);
                fb.draw_line(
                    r.x + 6,
                    r.y + 9 + dy,
                    r.x + 11,
                    r.y + (if self.compact { 3 } else { 4 }) + dy,
                    ink,
                );
            }
        }
    }
}

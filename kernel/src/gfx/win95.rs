//! Classic application controls and the shared Classic and Compact desktop chrome.

use crate::gfx::controls::{compact, Bevel, ControlStyle};
use crate::gfx::font::{CHAR_H, CHAR_W};
use crate::gfx::icons::draw_icon_16;
use crate::gfx::{lighten, Framebuffer, Rect};
use openui_core::themes::ThemeDefinition;

pub use crate::gfx::icons::IconKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Win95Palette {
    pub desktop: u32,
    pub face: u32,
    pub highlight: u32,
    pub light: u32,
    pub shadow: u32,
    pub dark_shadow: u32,
    pub title_active_l: u32,
    pub title_active_r: u32,
    pub title_inactive_l: u32,
    pub title_inactive_r: u32,
    pub title_text: u32,
    pub title_inactive_text: u32,
    pub field_bg: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub ok: u32,
    pub warn: u32,
    pub err: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeStyle {
    Classic,
    Compact,
}

impl ChromeStyle {
    pub fn taskbar_height(self) -> i32 {
        match self {
            Self::Classic => 30,
            Self::Compact => compact::TASKBAR_HEIGHT,
        }
    }

    pub fn task_height(self) -> i32 {
        match self {
            Self::Classic => 23,
            Self::Compact => compact::TASK_HEIGHT,
        }
    }

    /// Only the shell's default chrome uses this palette. Explicit OpenUI themes
    /// continue to supply their own colors without setting any frame metrics.
    pub fn palette(self, base: Win95Palette) -> Win95Palette {
        if self == Self::Compact && base == Win95Palette::default() {
            compact::chrome_palette(base)
        } else {
            base
        }
    }

    pub fn draw_inset(self, fb: &mut Framebuffer, rect: Rect, pal: &Win95Palette) {
        match self {
            Self::Classic => draw_bevel_thin_sunken(fb, rect, pal),
            Self::Compact => {
                let style = ControlStyle::new(self, *pal);
                style.bevel(fb, rect, Bevel::Shallow, style.palette.face);
            }
        }
    }

    pub fn draw_task_button(
        self,
        fb: &mut Framebuffer,
        rect: Rect,
        pal: &Win95Palette,
        selected: bool,
        hovered: bool,
        pressed: bool,
    ) -> u32 {
        if self == Self::Classic {
            draw_button(fb, rect, "", pal, selected || pressed, false, false);
            return pal.face;
        }
        let style = ControlStyle::new(self, *pal);
        let (kind, fill) = if selected {
            (Bevel::Held, style.checked())
        } else if pressed {
            (Bevel::Held, style.press())
        } else if hovered {
            (Bevel::Raised, style.hover())
        } else {
            (Bevel::Raised, style.palette.face)
        };
        style.bevel(fb, rect, kind, fill);
        if selected && pressed && rect.w >= 4 && rect.h >= 4 {
            fb.fill_rect(rect.x + 1, rect.y + 1, rect.w - 3, 1, style.bright());
        }
        fill
    }
}

impl Default for Win95Palette {
    fn default() -> Self {
        Self {
            desktop: 0x008080,
            face: 0xC0C0C0,
            highlight: 0xFFFFFF,
            light: 0xDFDFDF,
            shadow: 0x808080,
            dark_shadow: 0x000000,
            title_active_l: 0x000080,
            title_active_r: 0x1084D0,
            title_inactive_l: 0x808080,
            title_inactive_r: 0xB5B5B5,
            title_text: 0xFFFFFF,
            title_inactive_text: 0xDFDFDF,
            field_bg: 0xFFFFFF,
            text: 0x000000,
            muted: 0x555555,
            accent: 0x000080,
            ok: 0x008000,
            warn: 0xB45309,
            err: 0xB91C1C,
        }
    }
}

impl From<&ThemeDefinition> for Win95Palette {
    fn from(theme: &ThemeDefinition) -> Self {
        let mut palette = Self::from_theme(theme.desktop, theme.surface, theme.accent, theme.text);
        let direction = if luma(palette.face) < 112 { 1 } else { -1 };
        let accent = (0..=255)
            .step_by(8)
            .map(|amount| lighten(theme.accent, amount * direction))
            .find(|&color| {
                (luma(color) - luma(palette.face)).abs() >= 96
                    && (luma(color) - luma(palette.field_bg)).abs() >= 96
            });
        palette.accent = accent.unwrap_or(palette.text);
        palette
    }
}

#[inline]
pub(crate) fn luma(color: u32) -> i32 {
    let r = ((color >> 16) & 0xFF) as i32;
    let g = ((color >> 8) & 0xFF) as i32;
    let b = (color & 0xFF) as i32;
    (299 * r + 587 * g + 114 * b) / 1000
}

#[inline]
pub(super) fn mix_color(a: u32, b: u32, t: i32) -> u32 {
    let t = t.clamp(0, 255);
    let inv = 255 - t;
    let ar = ((a >> 16) & 0xFF) as i32;
    let ag = ((a >> 8) & 0xFF) as i32;
    let ab = (a & 0xFF) as i32;
    let br = ((b >> 16) & 0xFF) as i32;
    let bg = ((b >> 8) & 0xFF) as i32;
    let bb = (b & 0xFF) as i32;
    let r = ((ar * inv + br * t + 128) >> 8).clamp(0, 255) as u32;
    let g = ((ag * inv + bg * t + 128) >> 8).clamp(0, 255) as u32;
    let bl = ((ab * inv + bb * t + 128) >> 8).clamp(0, 255) as u32;
    (r << 16) | (g << 8) | bl
}

impl Win95Palette {
    /// Adapts authentic Win95 bevel highlights, shadows, and titlebar gradients for any
    /// custom OpenUI `Theme(bg, surface, accent, text)` while preserving sharp contrast.
    pub fn from_theme(bg: u32, surface: u32, accent: u32, text: u32) -> Self {
        let surf_luma = luma(surface);
        let dark_surface = surf_luma < 112;

        let (highlight, light, shadow, dark_shadow, field_bg, ok, warn, err) = if dark_surface {
            (
                lighten(surface, 78),
                lighten(surface, 38),
                lighten(surface, -26),
                lighten(surface, -48),
                lighten(surface, -16),
                0x22C55E,
                0xF59E0B,
                0xEF4444,
            )
        } else {
            (
                mix_color(surface, 0xFFFFFF, 235),
                lighten(surface, 31),
                lighten(surface, -64),
                if surf_luma <= 208 {
                    0x000000
                } else {
                    lighten(surface, -176)
                },
                if luma(text) < 128 {
                    0xFFFFFF
                } else {
                    lighten(surface, -28)
                },
                0x008000,
                0xB45309,
                0xB91C1C,
            )
        };

        let accent_luma = luma(accent);
        let title_active_r = if accent == 0x000080 {
            0x1084D0
        } else if accent_luma < 165 {
            lighten(accent, 58)
        } else {
            lighten(accent, -48)
        };
        let title_text = if accent_luma > 165 {
            0x000000
        } else {
            0xFFFFFF
        };

        let title_inactive_l = if dark_surface {
            lighten(surface, 20)
        } else {
            shadow
        };
        let title_inactive_r = lighten(title_inactive_l, 44);
        let title_inactive_text = if luma(title_inactive_l) > 155 {
            mix_color(text, title_inactive_l, 80)
        } else {
            mix_color(0xFFFFFF, title_inactive_l, 60)
        };

        let muted = mix_color(text, surface, 108);

        Self {
            desktop: bg,
            face: surface,
            highlight,
            light,
            shadow,
            dark_shadow,
            title_active_l: accent,
            title_active_r,
            title_inactive_l,
            title_inactive_r,
            title_text,
            title_inactive_text,
            field_bg,
            text,
            muted,
            accent,
            ok,
            warn,
            err,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct WindowChromeRects {
    pub titlebar: Rect,
    pub body: Rect,
    pub statusbar: Rect,
    pub btn_min: Rect,
    pub btn_max: Rect,
    pub btn_close: Rect,
    pub resize_grip: Option<Rect>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CaptionButton {
    Minimize,
    Maximize,
    Close,
}

impl WindowChromeRects {
    pub fn caption_at(self, x: i32, y: i32) -> Option<CaptionButton> {
        [
            (self.btn_min, CaptionButton::Minimize),
            (self.btn_max, CaptionButton::Maximize),
            (self.btn_close, CaptionButton::Close),
        ]
        .into_iter()
        .find_map(|(rect, button)| rect.contains(x, y).then_some(button))
    }
}

pub struct CaptionInput {
    pub pointer: Option<(i32, i32)>,
    pub press: Option<(i32, i32)>,
    pub button_down: bool,
}

/// Classic solid Windows 95 desktop backdrop — crisp teal, zero noisy grids or glow.
pub fn draw_desktop(fb: &mut Framebuffer, pal: &Win95Palette) {
    fb.clear(pal.desktop);
}

/// Authentic 2px Windows 95 raised 3D bevel (`EDGE_RAISED`).
pub fn draw_bevel_raised(fb: &mut Framebuffer, r: Rect, pal: &Win95Palette) {
    if r.w < 2 || r.h < 2 {
        return;
    }
    // Outer ring: highlight on top/left, dark_shadow on bottom/right
    fb.fill_rect(r.x, r.y, r.w - 1, 1, pal.highlight);
    fb.fill_rect(r.x, r.y, 1, r.h - 1, pal.highlight);
    fb.fill_rect(r.x, r.y + r.h - 1, r.w, 1, pal.dark_shadow);
    fb.fill_rect(r.x + r.w - 1, r.y, 1, r.h, pal.dark_shadow);

    // Inner ring: light on top/left, shadow on bottom/right
    if r.w >= 4 && r.h >= 4 {
        fb.fill_rect(r.x + 1, r.y + 1, r.w - 3, 1, pal.light);
        fb.fill_rect(r.x + 1, r.y + 1, 1, r.h - 3, pal.light);
        fb.fill_rect(r.x + 1, r.y + r.h - 2, r.w - 2, 1, pal.shadow);
        fb.fill_rect(r.x + r.w - 2, r.y + 1, 1, r.h - 2, pal.shadow);
    }
}

/// Authentic 2px Windows 95 sunken 3D bevel (`EDGE_SUNKEN`).
pub fn draw_bevel_sunken(fb: &mut Framebuffer, r: Rect, pal: &Win95Palette) {
    if r.w < 2 || r.h < 2 {
        return;
    }
    // Outer ring: shadow on top/left, highlight on bottom/right
    fb.fill_rect(r.x, r.y, r.w - 1, 1, pal.shadow);
    fb.fill_rect(r.x, r.y, 1, r.h - 1, pal.shadow);
    fb.fill_rect(r.x, r.y + r.h - 1, r.w, 1, pal.highlight);
    fb.fill_rect(r.x + r.w - 1, r.y, 1, r.h, pal.highlight);

    // Inner ring: dark_shadow on top/left, light on bottom/right
    if r.w >= 4 && r.h >= 4 {
        fb.fill_rect(r.x + 1, r.y + 1, r.w - 3, 1, pal.dark_shadow);
        fb.fill_rect(r.x + 1, r.y + 1, 1, r.h - 3, pal.dark_shadow);
        fb.fill_rect(r.x + 1, r.y + r.h - 2, r.w - 2, 1, pal.light);
        fb.fill_rect(r.x + r.w - 2, r.y + 1, 1, r.h - 2, pal.light);
    }
}

/// 1px sunken well bevel for statusbar panes and system tray insets.
pub fn draw_bevel_thin_sunken(fb: &mut Framebuffer, r: Rect, pal: &Win95Palette) {
    if r.w < 2 || r.h < 2 {
        return;
    }
    fb.fill_rect(r.x, r.y, r.w - 1, 1, pal.shadow);
    fb.fill_rect(r.x, r.y, 1, r.h - 1, pal.shadow);
    fb.fill_rect(r.x, r.y + r.h - 1, r.w, 1, pal.highlight);
    fb.fill_rect(r.x + r.w - 1, r.y, 1, r.h, pal.highlight);
}

fn draw_dotted_rect(fb: &mut Framebuffer, r: Rect, color: u32) {
    if r.w < 2 || r.h < 2 {
        return;
    }
    let x1 = r.x + r.w - 1;
    let y1 = r.y + r.h - 1;
    for x in r.x..=x1 {
        if ((x + r.y) & 1) == 0 {
            fb.put_pixel(x, r.y, color);
        }
        if ((x + y1) & 1) == 0 {
            fb.put_pixel(x, y1, color);
        }
    }
    for y in (r.y + 1)..y1 {
        if ((r.x + y) & 1) == 0 {
            fb.put_pixel(r.x, y, color);
        }
        if ((x1 + y) & 1) == 0 {
            fb.put_pixel(x1, y, color);
        }
    }
}

/// Classic Windows 95 push button with optional default-button outer ring & dotted focus rect.
pub fn draw_button(
    fb: &mut Framebuffer,
    r: Rect,
    label: &str,
    pal: &Win95Palette,
    pressed: bool,
    primary: bool,
    bold: bool,
) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    fb.fill_rect(r.x, r.y, r.w, r.h, pal.face);

    let bevel_r = if primary && r.w >= 4 && r.h >= 4 {
        fb.stroke_rect(r.x, r.y, r.w, r.h, pal.dark_shadow);
        Rect::new(r.x + 1, r.y + 1, r.w - 2, r.h - 2)
    } else {
        r
    };

    if pressed {
        draw_bevel_sunken(fb, bevel_r, pal);
    } else {
        draw_bevel_raised(fb, bevel_r, pal);
    }

    if primary && bevel_r.w >= 10 && bevel_r.h >= 10 {
        let focus_r = Rect::new(bevel_r.x + 3, bevel_r.y + 3, bevel_r.w - 6, bevel_r.h - 6);
        draw_dotted_rect(fb, focus_r, pal.dark_shadow);
    }

    let avail_w = (bevel_r.w - 8).max(0);
    let line_chars = label.split('\n').next().unwrap_or("").chars().count() as i32;
    let text_w = (line_chars * CHAR_W).min(avail_w);
    let shift = if pressed { 1 } else { 0 };
    let tx = r.x + (r.w - text_w) / 2 + shift;
    let ty = r.y + (r.h - CHAR_H) / 2 + shift;
    fb.draw_text_clipped(tx, ty, avail_w, label, pal.text, bold);
}

/// Classic Windows 95 etched 3D groove groupbox with title breaking the top border.
pub fn draw_groupbox(fb: &mut Framebuffer, r: Rect, title: &str, pal: &Win95Palette) {
    if r.w < 8 || r.h < 14 {
        return;
    }
    let gy = r.y + CHAR_H / 2;
    let gh = (r.y + r.h - gy).max(2);

    // Classic Win95 etched groove: highlight offset (+1, +1), shadow at (0, 0)
    fb.stroke_rect(r.x + 1, gy + 1, r.w - 1, gh - 1, pal.highlight);
    fb.stroke_rect(r.x, gy, r.w - 1, gh - 1, pal.shadow);

    if !title.is_empty() {
        let title_x = r.x + 10;
        let max_title_w = (r.w - 20).max(0);
        let chars = title.split('\n').next().unwrap_or("").chars().count() as i32;
        let shown_w = (chars * CHAR_W).min(max_title_w);
        if shown_w > 0 {
            fb.fill_rect(title_x - 3, gy, shown_w + 6, 2, pal.face);
            fb.draw_text_clipped(title_x, r.y, max_title_w, title, pal.text, false);
        }
    }
}

/// Classic Windows 95 Minimize `_` button (16x14): 6x2 black bar near bottom-left.
fn draw_title_btn_min(fb: &mut Framebuffer, r: Rect, pal: &Win95Palette) {
    fb.fill_rect(r.x, r.y, r.w, r.h, pal.face);
    draw_bevel_raised(fb, r, pal);
    fb.fill_rect(r.x + 4, r.y + 9, 6, 2, pal.dark_shadow);
}

/// Classic Windows 95 Maximize `□` (9x9 box with 2px top bar) or Restore `❐`
/// (two overlapping 7x7 mini-windows with 2px top bars) button (16x14).
fn draw_title_btn_max(fb: &mut Framebuffer, r: Rect, maximized: bool, pal: &Win95Palette) {
    fb.fill_rect(r.x, r.y, r.w, r.h, pal.face);
    draw_bevel_raised(fb, r, pal);

    let col = pal.dark_shadow;
    if !maximized {
        // 9x9 Maximize box with 2px top bar and 1px sides/bottom
        let ox = r.x + 3;
        let oy = r.y + 2;
        fb.fill_rect(ox, oy, 9, 2, col);
        fb.fill_rect(ox, oy + 2, 1, 7, col);
        fb.fill_rect(ox + 8, oy + 2, 1, 7, col);
        fb.fill_rect(ox, oy + 8, 9, 1, col);
    } else {
        // Two overlapping 7x7 Restore mini-windows with 2px top bars
        // Back window (upper-right)
        let bx = r.x + 5;
        let by = r.y + 2;
        fb.fill_rect(bx, by, 7, 2, col);
        fb.fill_rect(bx, by + 2, 1, 5, col);
        fb.fill_rect(bx + 6, by + 2, 1, 5, col);
        fb.fill_rect(bx, by + 6, 7, 1, col);

        // Front window (lower-left), occluding back window cleanly
        let fx = r.x + 3;
        let fy = r.y + 4;
        fb.fill_rect(fx, fy, 7, 7, pal.face);
        fb.fill_rect(fx, fy, 7, 2, col);
        fb.fill_rect(fx, fy + 2, 1, 5, col);
        fb.fill_rect(fx + 6, fy + 2, 1, 5, col);
        fb.fill_rect(fx, fy + 6, 7, 1, col);
    }
}

/// Classic Windows 95 Marlett Close `×` button (16x14): crisp 8x7 bold diagonal X.
fn draw_title_btn_close(fb: &mut Framebuffer, r: Rect, pal: &Win95Palette) {
    fb.fill_rect(r.x, r.y, r.w, r.h, pal.face);
    draw_bevel_raised(fb, r, pal);
    const X_GLYPH: [&str; 7] = [
        "XX....XX",
        ".XX..XX.",
        "..XXXX..",
        "...XX...",
        "..XXXX..",
        ".XX..XX.",
        "XX....XX",
    ];
    let ox = r.x + 4;
    let oy = r.y + 3;
    for (dy, row) in X_GLYPH.iter().enumerate() {
        for (dx, b) in row.bytes().enumerate() {
            if b == b'X' {
                fb.put_pixel(ox + dx as i32, oy + dy as i32, pal.dark_shadow);
            }
        }
    }
}

/// Draw after the client and status panes so their fills cannot hide the grip.
pub fn draw_resize_grip(fb: &mut Framebuffer, rect: Rect, style: ChromeStyle, pal: &Win95Palette) {
    let rx = rect.x + rect.w - 3;
    let ry = rect.y + rect.h - 3;
    if style == ChromeStyle::Compact {
        if rect.w < 16 || rect.h < 16 {
            return;
        }
        // Leave the status pane's own bottom/right bevel clear.
        let inset = i32::from(rect.h == compact::STATUS_HEIGHT);
        let (x, y) = (rx - inset, ry - inset);
        for n in [3, 7, 11] {
            fb.draw_line(x - n, y, x, y - n, pal.highlight);
            fb.draw_line(x - n - 1, y, x, y - n - 1, pal.shadow);
        }
        return;
    }
    for step in [2i32, 5, 8] {
        for i in 0..=step {
            let px = rx - i;
            let py = ry - (step - i);
            fb.put_pixel(px - 1, py - 1, pal.highlight);
            fb.put_pixel(px, py, pal.shadow);
        }
    }
}

fn draw_compact_caption(
    fb: &mut Framebuffer,
    rect: Rect,
    button: CaptionButton,
    restore: bool,
    style: ControlStyle,
    input: &CaptionInput,
) {
    let inside = |(x, y)| rect.contains(x, y);
    let over = input.pointer.is_some_and(inside);
    let held = over && input.button_down && input.press.is_some_and(inside);
    let (kind, fill) = if held {
        (Bevel::Held, style.press())
    } else if over && !input.button_down {
        (Bevel::Raised, style.hover())
    } else {
        (Bevel::Raised, style.palette.face)
    };
    let face = Rect::new(rect.x, rect.y + (rect.h - 16) / 2, 16, 16);
    style.bevel(fb, face, kind, fill);
    let x = face.x + i32::from(held);
    let y = face.y + i32::from(held);
    let ink = style.legible(style.palette.text, fill);
    match button {
        CaptionButton::Minimize => fb.fill_rect(x + 4, y + 10, 7, 2, ink),
        CaptionButton::Maximize if restore => {
            fb.stroke_rect(x + 6, y + 3, 7, 7, ink);
            fb.fill_rect(x + 3, y + 6, 7, 7, fill);
            fb.stroke_rect(x + 3, y + 6, 7, 7, ink);
        }
        CaptionButton::Maximize => {
            fb.stroke_rect(x + 4, y + 4, 8, 8, ink);
            fb.fill_rect(x + 4, y + 5, 8, 1, ink);
        }
        CaptionButton::Close => {
            for i in 0..7 {
                fb.fill_rect(x + 4 + i, y + 4 + i, 2, 1, ink);
                fb.fill_rect(x + 4 + i, y + 10 - i, 2, 1, ink);
            }
        }
    }
}

pub enum WindowFooter {
    Status,
    ResizeOnly,
    None,
}

/// Paint the frame and return the rectangles used for content and mouse input.
pub fn draw_window_frame(
    fb: &mut Framebuffer,
    r: Rect,
    title: &str,
    icon: IconKind,
    active: bool,
    maximized: bool,
    streaming: bool,
    footer: WindowFooter,
    style: ChromeStyle,
    pal: &Win95Palette,
    input: CaptionInput,
) -> WindowChromeRects {
    let compact = style == ChromeStyle::Compact;
    let chrome = style.palette(*pal);
    let controls = ControlStyle::new(style, *pal);
    let (inset, title_h, body_gap) = if compact {
        controls.bevel(fb, r, Bevel::Container, chrome.face);
        (4, compact::TITLE_HEIGHT.min((r.h - 8).max(0)), 2)
    } else {
        fb.fill_rect(r.x, r.y, r.w, r.h, pal.face);
        draw_bevel_raised(fb, r, pal);
        (3, 22, 6)
    };
    let titlebar = Rect::new(r.x + inset, r.y + inset, (r.w - 2 * inset).max(0), title_h);
    let (title_left, title_right, text_col) = if active {
        (chrome.title_active_l, chrome.title_active_r, chrome.title_text)
    } else {
        (chrome.title_inactive_l, chrome.title_inactive_r, chrome.title_inactive_text)
    };
    if compact {
        fb.fill_rect(titlebar.x, titlebar.y, titlebar.w, titlebar.h, title_left);
    } else {
        fb.fill_hgradient(
            titlebar.x,
            titlebar.y,
            titlebar.w,
            titlebar.h,
            title_left,
            title_right,
        );
    }

    let text_col = if compact { controls.legible(text_col, title_left) } else { text_col };
    let (btn_w, btn_h, end_gap, max_gap, min_gap, title_offset) = if compact {
        (16, title_h, 3, 5, 2, 23)
    } else {
        (16, 14, 3, 4, 2, 24)
    };
    let btn_y = titlebar.y + (titlebar.h - btn_h) / 2;
    let close_x = titlebar.x + titlebar.w - end_gap - btn_w;
    let max_x = close_x - max_gap - btn_w;
    let min_x = max_x - min_gap - btn_w;
    let clearance = if compact { 4 } else { 0 };
    let buttons = min_x >= titlebar.x + title_offset + clearance && title_h >= 16;
    let button_width = if buttons { btn_w } else { 0 };
    let btn_close = Rect::new(close_x, btn_y, button_width, btn_h);
    let btn_max = Rect::new(max_x, btn_y, button_width, btn_h);
    let btn_min = Rect::new(min_x, btn_y, button_width, btn_h);

    if titlebar.w >= title_offset && title_h >= 16 {
        let icon_x = titlebar.x + 3;
        let icon_y = titlebar.y + (titlebar.h - 16) / 2;
        if compact {
            super::icons::symbol_16(fb, icon_x, icon_y, icon, text_col);
        } else {
            draw_icon_16(fb, icon_x, icon_y, icon);
        }
    }
    if buttons {
        if compact {
            for (rect, button) in [
                (btn_min, CaptionButton::Minimize),
                (btn_max, CaptionButton::Maximize),
                (btn_close, CaptionButton::Close),
            ] {
                draw_compact_caption(fb, rect, button, maximized, controls, &input);
            }
        } else {
            draw_title_btn_min(fb, btn_min, pal);
            draw_title_btn_max(fb, btn_max, maximized, pal);
            draw_title_btn_close(fb, btn_close, pal);
        }
    }

    let controls_x = if buttons { min_x } else { titlebar.x + titlebar.w };
    let title_x = titlebar.x + title_offset;
    let title_right = if compact {
        let end = controls_x - clearance;
        if streaming && end - title_x >= 12 && title_h >= 6 {
            let ink = controls.legible(chrome.text, title_left);
            fb.fill_rect(end - 6, titlebar.y + (title_h - 6) / 2, 6, 6, ink);
            end - 12
        } else {
            end
        }
    } else if streaming && controls_x - title_x > 24 {
        let led_x = controls_x - 14;
        let led_y = titlebar.y + (titlebar.h - 8) / 2;
        fb.stroke_rect(led_x, led_y, 8, 8, pal.dark_shadow);
        fb.fill_rect(led_x + 1, led_y + 1, 6, 6, 0x22E060);
        fb.put_pixel(led_x + 2, led_y + 2, 0xFFFFFF);
        led_x - 6
    } else {
        controls_x - 6
    };

    // Bold title text cleanly clipped before buttons
    let title_y = titlebar.y + (titlebar.h - CHAR_H) / 2;
    let bold = active || !compact;
    let title_w = (title_right - title_x - i32::from(!compact && bold)).max(0);
    if title_h >= CHAR_H {
        fb.draw_text_clipped(title_x, title_y, title_w, title, text_col, bold);
    }

    let status_h = if matches!(footer, WindowFooter::Status) && r.h >= 54 {
        if compact { compact::STATUS_HEIGHT } else { 20 }
    } else {
        0
    };
    let statusbar = Rect::new(
        titlebar.x,
        r.y + r.h - inset - status_h,
        titlebar.w,
        status_h,
    );
    if statusbar.w >= 8 && statusbar.h >= 4 {
        style.draw_inset(fb, statusbar, &chrome);
    }
    let grip_rect = match footer {
        WindowFooter::Status if statusbar.w >= 40 && status_h > 0 => {
            Some(Rect::new(statusbar.x + statusbar.w - 16, statusbar.y, 16, status_h))
        }
        WindowFooter::ResizeOnly if !compact || (r.w >= 22 && r.h >= 47) => {
            Some(Rect::new(r.x + r.w - 19, r.y + r.h - 19, 16, 16))
        }
        _ => None,
    };
    let resize_grip = grip_rect.filter(|_| !maximized && !streaming);

    let body_top = titlebar.y + titlebar.h + body_gap;
    let body_bottom = if status_h > 0 {
        statusbar.y - 4
    } else if compact {
        r.y + r.h - inset
    } else {
        grip_rect.map_or(r.y + r.h - 6, |grip| grip.y - 4)
    };
    let body_inset = if compact { inset } else { 9 };
    let body = Rect::new(
        r.x + body_inset,
        body_top,
        (r.w - 2 * body_inset).max(0),
        (body_bottom - body_top).max(0),
    );

    WindowChromeRects {
        titlebar,
        body,
        statusbar,
        btn_min,
        btn_max,
        btn_close,
        resize_grip,
    }
}

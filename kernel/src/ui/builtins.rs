//! Built-in desktop views shared by the two shell hosts.
use super::{native_controls::NativeControls, renderer::HitKind};
use crate::gfx::{
    controls::{compact, dialog_actions, ButtonRole, ControlStyle},
    font::CHAR_H,
    icons::{self, draw_icon_32, symbol_16, IconKind},
    Framebuffer, Rect,
};
use crate::input::MouseState;
use alloc::{string::String, vec, vec::Vec};

pub enum Shortcut {
    Run,
    Monitor,
    App(String),
}
pub type Shortcuts = Vec<(Shortcut, String, IconKind)>;
pub fn line_count(n: usize) -> String {
    alloc::format!("{n} {}", if n == 1 { "line" } else { "lines" })
}
pub fn shortcuts() -> Shortcuts {
    vec![
        (
            Shortcut::App("system".into()),
            "System".into(),
            IconKind::Computer,
        ),
        (Shortcut::Run, "Run".into(), IconKind::RunPrompt),
        (Shortcut::Monitor, "OpenUI".into(), IconKind::OpenUi),
    ]
}

pub fn draw_shortcuts(
    fb: &mut Framebuffer,
    area: Rect,
    controls: ControlStyle,
    entries: Shortcuts,
    mouse: MouseState,
    click: bool,
    ink: u32,
    hover: bool,
) -> Option<Shortcut> {
    let compact = controls.is_compact();
    let highlight = compact && hover;
    let mut clicked = None;
    let pitch = if compact
        && entries
            .iter()
            .all(|(_, t, _)| fb.text_width(t, false) <= 94)
    {
        compact::SHORTCUT_PITCH
    } else {
        76
    };
    let rows = ((area.h - 12) / pitch).max(1);
    for (i, (name, label, icon)) in entries.into_iter().enumerate() {
        let x = 4 + i as i32 / rows * 100;
        let y = (if highlight { 12 } else { 10 }) + i as i32 % rows * pitch;
        let cell = Rect::new(x, y - 4, 96, pitch);
        let over = cell.contains(mouse.x, mouse.y);
        if compact {
            icons::symbol_32(fb, x + 32, y, icon, ink);
        } else {
            draw_icon_32(fb, x + 32, y, icon);
        }
        let mut remaining = label.as_str();
        for line in 0..2 {
            if remaining.is_empty() {
                break;
            }
            let width = if compact {
                let fit = fb.text_face().fitting_prefix(remaining, 94, false);
                if fit < remaining.len() {
                    remaining[..fit]
                        .rfind(' ')
                        .filter(|&n| n > 0)
                        .unwrap_or(fit)
                } else {
                    fit
                }
            } else {
                let first = remaining
                    .char_indices()
                    .nth(12)
                    .map_or(remaining.len(), |(i, _)| i);
                if remaining.is_ascii() && remaining.len() > 12 {
                    remaining[..=first]
                        .rfind(' ')
                        .filter(|&n| n > 0)
                        .unwrap_or(first)
                } else {
                    first
                }
            };
            let (text, rest) = remaining.split_at(width);
            remaining = rest.trim_start();
            let tx = x + (96 - fb.text_width(text, false)) / 2;
            let ty = y + (if highlight { 36 } else { 35 }) + line * CHAR_H;
            if highlight && over {
                fb.fill_rect(
                    tx - 1,
                    ty,
                    fb.text_width(text, false) + 2,
                    CHAR_H,
                    if mouse.left {
                        controls.press()
                    } else {
                        controls.hover()
                    },
                );
            }
            if !compact {
                fb.draw_text(tx + 1, ty + 1, text, 0, false);
            }
            fb.draw_text(tx, ty, text, if compact { ink } else { 0xFFFFFF }, false);
        }
        if click
            && if highlight {
                over
            } else {
                Rect::new(x, y, 96, 68).contains(mouse.x, mouse.y)
            }
        {
            clicked = Some(name);
        }
    }
    clicked
}

pub fn monitor_rows(r: Rect) -> usize {
    ((r.h - 8) / CHAR_H).max(0) as usize
}

pub fn monitor(fb: &mut Framebuffer, r: Rect, style: ControlStyle, lines: &[String]) {
    style.well(fb, r, if style.is_compact() { style.plot() } else { 0 });
    let (patch, driver, module, expr, window, normal) = if style.is_compact() {
        (
            style.bright(),
            style.palette.muted,
            style.bright(),
            style.bright(),
            style.palette.text,
            style.palette.muted,
        )
    } else {
        (0xFFFF55, 0xFFAA55, 0x55FFFF, 0x55FF55, 0xAAAAFF, 0xC0C0C0)
    };
    for (i, line) in lines.iter().enumerate() {
        let color = if line.contains("KernelPatch") {
            patch
        } else if line.contains("HardwareDriver") {
            driver
        } else if line.contains("KernelModule") {
            module
        } else if line.trim_start().starts_with('$') {
            expr
        } else if line.contains("Window") {
            window
        } else {
            normal
        };
        fb.draw_mono_text_clipped(
            r.x + 6,
            r.y + 4 + i as i32 * CHAR_H,
            r.w - 12,
            line,
            color,
            false,
        );
    }
}

impl NativeControls<'_> {
    pub fn power_dialog(
        &mut self,
        fb: &mut Framebuffer,
        body: Rect,
        label: &str,
        question: &str,
        enabled: bool,
        error: Option<&str>,
    ) {
        let p = self.style.palette;
        let text = error.unwrap_or(question);
        let failed = error.is_some();
        let compact = self.style.is_compact();
        let x = if compact { compact::DIALOG_PAD } else { 14 };
        let mut offset = x;
        if compact && failed {
            symbol_16(fb, body.x + x, body.y + 12, IconKind::Error, p.err);
            offset += 20;
        }
        fb.draw_text_clipped(
            body.x + offset,
            body.y + 12,
            body.w - offset - x,
            text,
            if compact && failed { p.err } else { p.text },
            compact,
        );
        if !failed {
            fb.draw_text(
                body.x + x,
                body.y + 34,
                "Press Y to confirm or Esc to cancel.",
                p.text,
                false,
            );
        }
        let [confirm, cancel] = if compact {
            let y = body.y + body.h - compact::ACTION_HEIGHT - 4;
            dialog_actions(Rect::new(
                body.x + x,
                y,
                body.w - 2 * x,
                compact::ACTION_HEIGHT,
            ))
        } else {
            let confirm = Rect::new(body.x + body.w - 249, body.y + body.h - 32, 114, 25);
            [
                confirm,
                Rect::new(body.x + body.w - 126, confirm.y, 112, 25),
            ]
        };
        self.button(
            fb,
            confirm,
            label,
            "confirm",
            ButtonRole::Destructive,
            enabled.then_some(HitKind::ConfirmPower),
        );
        self.button(
            fb,
            cancel,
            "Cancel",
            "cancel",
            ButtonRole::Primary,
            Some(HitKind::Close),
        );
    }
}

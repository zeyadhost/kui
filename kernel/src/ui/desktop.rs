//! Shared task strip. Hosts supply their own tray contents and optional widgets.
use super::wm::{Desktop, Window};
use crate::gfx::{
    controls::ControlStyle,
    font::CHAR_H,
    icons::{self, draw_icon_16, IconKind},
    win95::{ChromeStyle, Win95Palette},
    Framebuffer, Rect,
};
use crate::input::MouseState;
use alloc::vec::Vec;

pub fn app_icon(name: &str) -> IconKind {
    let name = name.to_ascii_lowercase();
    if name.contains("linux") || name == "text tools" {
        IconKind::Linux
    } else if name.contains("event") {
        IconKind::Events
    } else if ["stopwatch", "rescue"].iter().any(|key| name.contains(key)) {
        IconKind::Stopwatch
    } else if ["network", "offline"].iter().any(|key| name.contains(key)) {
        IconKind::Watch
    } else if ["terminal", "console"].iter().any(|key| name.contains(key)) {
        IconKind::Console
    } else if ["synth", "audio", "speaker", "mixer"]
        .iter()
        .any(|key| name.contains(key))
    {
        IconKind::Synth
    } else if ["plasma", "shader", "canvas", "vm"]
        .iter()
        .any(|key| name.contains(key))
    {
        IconKind::Shader
    } else if ["theme", "palette"].iter().any(|key| name.contains(key)) {
        IconKind::Theme
    } else if [
        "kernel",
        "system",
        "hardware",
        "inspector",
        "monitor",
        "about",
    ]
    .iter()
    .any(|key| name.contains(key))
    {
        IconKind::Computer
    } else {
        IconKind::App
    }
}

pub fn pane_label(fb: &mut Framebuffer, r: Rect, label: &str, pal: &Win95Palette) {
    fb.draw_text_clipped(
        r.x + 5,
        r.y + (r.h - CHAR_H) / 2,
        r.w - 10,
        label,
        pal.text,
        false,
    );
}

pub struct Taskbar {
    pub tray: Rect,
    pub tab_x: i32,
    pub over_start: bool,
    pub toggle: bool,
    style: ChromeStyle,
    palette: Win95Palette,
    mouse: MouseState,
    down: bool,
    up: bool,
}

pub enum TaskLayout {
    Distributed,
    Fixed,
}

impl<W: Window> Desktop<W> {
    pub fn taskbar(
        &mut self,
        fb: &mut Framebuffer,
        y: i32,
        style: ChromeStyle,
        p: Win95Palette,
        m: MouseState,
        down: bool,
        up: bool,
        open: bool,
        extra_width: i32,
    ) -> Taskbar {
        let compact = style == ChromeStyle::Compact;
        let controls = ControlStyle::new(style, p);
        let start = controls.taskbar_frame(fb, y);
        let row_y = start.y;
        let row_h = start.h;
        let over_start = start.contains(m.x, m.y);
        if down && compact {
            self.pressed_start = over_start;
        }
        let held = compact && self.pressed_start && m.left && over_start;
        style.draw_task_button(
            fb,
            start,
            &p,
            open && !compact,
            !m.left && over_start,
            held || (compact && open),
        );
        let offset = i32::from(open || held);
        let start_y = start.y + (start.h - CHAR_H) / 2 + offset;
        if compact {
            icons::symbol_16(
                fb,
                start.x + 6 + offset,
                start_y,
                IconKind::KuiLogo,
                controls.bright(),
            );
        } else {
            draw_icon_16(fb, start.x + 6 + offset, start_y, IconKind::KuiLogo);
        }
        fb.draw_text(
            start.x + (if compact { 31 } else { 29 }) + offset,
            start_y,
            "Start",
            p.text,
            true,
        );

        // 6px end margins and gutters, three icons, a two-tone etched rule, and eight clock digits.
        let tray_width = (if compact { 164 } else { 150 }) + extra_width;
        let tray = Rect::new(
            fb.width - tray_width - if compact { 4 } else { 3 },
            row_y,
            tray_width,
            row_h,
        );
        let tab_x = if compact { 92 } else { start.x + start.w + 5 };

        let toggle = if compact {
            up && core::mem::take(&mut self.pressed_start) && over_start
        } else {
            down && over_start
        };
        Taskbar {
            tray,
            tab_x,
            over_start,
            toggle,
            style,
            palette: p,
            mouse: m,
            down,
            up,
        }
    }

    /// Returns true if a task button took the pointer from the launcher.
    pub fn tasks(
        &mut self,
        fb: &mut Framebuffer,
        bar: &Taskbar,
        widget_x: i32,
        layout: TaskLayout,
        icon_for: impl Fn(&W) -> IconKind,
    ) -> bool {
        let Taskbar {
            tray,
            tab_x,
            style,
            palette: p,
            mouse: m,
            down,
            up,
            ..
        } = *bar;
        let (row_y, row_h) = (tray.y, tray.h);
        let compact = style == ChromeStyle::Compact;
        let distributed = compact && matches!(layout, TaskLayout::Distributed);
        let controls = ControlStyle::new(style, p);
        let mut dismiss = false;
        let mut ids: Vec<_> = self.windows.iter().map(|w| w.id).collect();
        ids.sort_unstable();
        let active = self.active_id();
        let n = ids.len().max(1) as i64;
        let space = i64::from((widget_x - tab_x - 3).max(0));
        let edge = |i: usize| {
            if distributed {
                ((i as i64 * space.min(n * 154) + n / 2) / n) as i32
            } else {
                (i as i64 * (space / n).min(156)) as i32
            }
        };
        for (i, id) in ids.into_iter().enumerate() {
            let r = Rect::new(
                tab_x + edge(i),
                row_y,
                (edge(i + 1) - edge(i) - if distributed { 3 } else { 2 }).max(0),
                row_h,
            );
            if r.w == 0 {
                break;
            }
            let Some(win) = self.windows.iter().find(|w| w.id == id) else {
                continue;
            };
            let selected = active == Some(id);
            let over = r.contains(m.x, m.y);
            let held = m.left && over && self.pressed_task == Some(id);
            style.draw_task_button(fb, r, &p, selected, over && !m.left, held);
            if selected && !compact {
                for yy in (r.y + 3..r.y + r.h - 3).step_by(2) {
                    for xx in (r.x + 3 + (yy / 2 % 2)..r.x + r.w - 3).step_by(2) {
                        fb.put_pixel(xx, yy, p.light);
                    }
                }
            }
            let icon = icon_for(win);
            let shift = i32::from(distributed && (selected || held));
            let icon_only = compact && r.w < 44;
            let mut label_x = r.x + 4;
            if r.w >= 34 || (icon_only && (distributed || r.w >= 18)) {
                let icon_x = if icon_only {
                    r.x + (r.w - 16) / 2
                } else {
                    r.x + if distributed { 6 } else { 4 }
                };
                let icon_y = r.y + (r.h - 16) / 2;
                if compact {
                    let ink = if distributed {
                        controls.bright()
                    } else if win.minimized {
                        p.muted
                    } else if selected {
                        p.accent
                    } else {
                        p.text
                    };
                    fb.set_clip(Some(r));
                    icons::symbol_16(fb, icon_x + shift, icon_y + shift, icon, ink);
                    fb.set_clip(None);
                } else {
                    draw_icon_16(fb, icon_x, icon_y, icon);
                }
                label_x = r.x + if distributed { 27 + shift } else { 23 };
            }
            if !icon_only {
                let label_y = if compact {
                    r.y + (r.h - CHAR_H) / 2 + shift
                } else {
                    r.y + 4
                };
                fb.draw_text_clipped(
                    label_x,
                    label_y,
                    r.x + r.w - label_x - 4 - i32::from(selected),
                    &win.title,
                    if compact && win.minimized {
                        p.muted
                    } else {
                        p.text
                    },
                    selected,
                );
            }
            if down && over {
                self.pressed_task = Some(id);
                dismiss = true;
            } else if up && over && self.pressed_task == Some(id) {
                if selected {
                    self.minimize(id);
                } else {
                    self.focus(id);
                }
                dismiss = true;
            }
        }
        if up {
            self.pressed_task = None;
        }
        dismiss
    }
}

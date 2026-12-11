//! Win95 shell painting. Hit tests use the rectangles returned by the chrome and controls.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use openui_core::apps::{STOPWATCH_ID, WATCH_ID};
use openui_core::system_change::SystemChange;

use super::{state::WindowKind, KuiOs, Menu, ThemeChoice, KERNEL_APP, TASKBAR_HEIGHT};
use crate::arch::pic_pit;
use crate::drivers::{battery, pcspeaker, ps2::MouseState, rtc};
use crate::gfx::font::{glyph_16, CHAR_H, CHAR_W};
use crate::gfx::icons::{self, draw_icon_16, draw_icon_32, IconKind};
use crate::gfx::win95::{
    draw_bevel_raised, draw_bevel_sunken, draw_bevel_thin_sunken, draw_button, draw_window_frame,
    Win95Palette, WindowChromeRects,
};
use crate::gfx::{Framebuffer, Rect};
use crate::ui::renderer::{estimate_height, render_node, HitTarget, RenderCtx};

const DEMOS: [(&str, &str, IconKind); 8] = [
    (
        "Synth",
        "Build a clean PC speaker synthesizer with piano keys and a note duration slider",
        IconKind::Synth,
    ),
    (
        "Plasma",
        "Build a plasma shader window with a Canvas and a speed slider",
        IconKind::Shader,
    ),
    (
        "Hardware",
        "Build a hardware monitor with memory graph, PCI device list, and timer rate controls",
        IconKind::Computer,
    ),
    (
        "Theme",
        "Preview a slate theme with warm gray windows and dark green title bars",
        IconKind::Theme,
    ),
    ("Room Mixer", "/room mixer", IconKind::Synth),
    ("Network Watch", "/network watch", IconKind::Computer),
    ("Stopwatch", "/stopwatch", IconKind::App),
    ("Audio Workspace", "/setup audio", IconKind::Theme),
];

pub(super) struct WindowView {
    pub id: usize,
    pub chrome: WindowChromeRects,
    pub pin: Option<Rect>,
    pub hits: Vec<HitTarget>,
    pub run_request: Option<String>,
    pub cancel_run: bool,
    pub theme_choice: Option<ThemeChoice>,
}

pub(super) fn app_icon(name: &str) -> IconKind {
    let name = name.to_ascii_lowercase();
    if ["synth", "audio", "speaker", "mixer"]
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
    } else if ["kernel", "system", "hardware", "inspector", "monitor", "about", "network"]
        .iter()
        .any(|key| name.contains(key))
    {
        IconKind::Computer
    } else {
        IconKind::App
    }
}

fn window_icon(kind: WindowKind, title: &str, name: Option<&str>) -> IconKind {
    match kind {
        WindowKind::Run => IconKind::RunPrompt,
        WindowKind::Monitor => IconKind::Console,
        WindowKind::ThemePreview | WindowKind::SetupPreview => IconKind::Theme,
        WindowKind::ControlPreview => IconKind::Computer,
        WindowKind::OpenUi | WindowKind::AppPreview => match app_icon(title) {
            IconKind::App => name.map_or(IconKind::App, app_icon),
            icon => icon,
        },
    }
}

fn status_pane(fb: &mut Framebuffer, r: Rect, label: &str, pal: &Win95Palette) {
    draw_bevel_thin_sunken(fb, r, pal);
    fb.draw_text_clipped(
        r.x + 5,
        r.y + (r.h - CHAR_H) / 2,
        r.w - 10,
        label,
        pal.text,
        false,
    );
}

fn draw_preview_buttons(
    fb: &mut Framebuffer,
    keep: Rect,
    revert: Rect,
    mouse: MouseState,
    press: Option<(i32, i32)>,
    palette: &Win95Palette,
) -> Option<ThemeChoice> {
    let hit = |r: Rect| {
        r.contains(mouse.x, mouse.y) && press.is_some_and(|(x, y)| r.contains(x, y))
    };
    draw_button(fb, keep, "Keep", palette, mouse.left && hit(keep), true, false);
    draw_button(fb, revert, "Revert", palette, mouse.left && hit(revert), false, false);
    if mouse.left {
        None
    } else if hit(keep) {
        Some(ThemeChoice::Keep)
    } else if hit(revert) {
        Some(ThemeChoice::Revert)
    } else {
        None
    }
}

impl KuiOs {
    pub(super) fn draw_window(
        &mut self,
        fb: &mut Framebuffer,
        index: usize,
        mouse: MouseState,
        active: bool,
        pointed: bool,
    ) -> WindowView {
        let p = self.palette();
        let win = &self.shell.windows[index];
        let id = win.id;
        let chrome = draw_window_frame(
            fb,
            win.rect,
            &win.title,
            window_icon(win.kind, &win.title, win.pinned_name.as_deref()),
            active,
            win.restore_rect.is_some(),
            win.streaming,
            &p,
        );
        let status = chrome.statusbar;
        let mut hits = Vec::new();
        let mut pin = None;
        let mut run_request = None;
        let mut cancel_run = false;
        let mut theme_choice = None;
        let grip_space = if win.restore_rect.is_some() { 0 } else { 16 };
        let press = self
            .shell.pressed
            .filter(|(w, _, _)| *w == id && pointed)
            .map(|(_, x, y)| (x, y));
        fb.set_clip(Some(chrome.body));
        match win.kind {
            WindowKind::Monitor => {
                self.draw_console(fb, chrome.body);
                fb.set_clip(None);
                let right_w = 88;
                let left = Rect::new(
                    status.x,
                    status.y,
                    (status.w - right_w - grip_space - 4).max(40),
                    status.h,
                );
                let right = Rect::new(left.x + left.w + 3, status.y, right_w, status.h);
                status_pane(fb, left, &self.shell.hud_status, &p);
                status_pane(
                    fb,
                    right,
                    &format!("{} lines", self.shell.hud_lines.len()),
                    &p,
                );
            }
            WindowKind::Run => {
                let (req, cancel) = self.draw_prompt(fb, chrome.body, mouse, press);
                run_request = req;
                cancel_run = cancel;
                fb.set_clip(None);
                let right_w = 104;
                let left = Rect::new(
                    status.x,
                    status.y,
                    (status.w - right_w - grip_space - 4).max(40),
                    status.h,
                );
                let right = Rect::new(left.x + left.w + 3, status.y, right_w, status.h);
                status_pane(
                    fb,
                    left,
                    if self.shell.stream_target.is_some() {
                        "Building..."
                    } else if self.ai_linked {
                        "Gateway connected"
                    } else {
                        "Waiting for bridge"
                    },
                    &p,
                );
                status_pane(fb, right, "Press Enter", &p);
            }
            WindowKind::ThemePreview => {
                let body = chrome.body;
                if let Some(preview) = self.shell.theme_preview.as_ref().filter(|p| p.id == id) {
                    draw_icon_32(fb, body.x + 12, body.y + 12, IconKind::Theme);
                    fb.draw_text_clipped(body.x + 54, body.y + 12, body.w - 66, &preview.definition.name, p.text, true);
                    fb.draw_text_clipped(body.x + 54, body.y + 30, body.w - 66, "Keep these desktop colors?", p.text, false);
                    let revert = Rect::new(body.x + body.w - 88, body.y + body.h - 36, 76, 24);
                    let keep = Rect::new(revert.x - 82, revert.y, 76, 24);
                    theme_choice = draw_preview_buttons(fb, keep, revert, mouse, press, &p);
                } else {
                    fb.draw_text_clipped(body.x + 12, body.y + 12, body.w - 24, "Reading theme...", p.text, false);
                }
                fb.set_clip(None);
                status_pane(fb, status, if win.streaming { "Streaming..." } else { "Enter to keep  |  Esc to revert" }, &p);
            }
            WindowKind::SetupPreview => {
                let body = chrome.body;
                if let Some(preview) = self.shell.setup_preview.as_ref().filter(|p| p.window == id) {
                    draw_icon_32(fb, body.x + 12, body.y + 12, IconKind::Theme);
                    let x = body.x + 54;
                    let width = body.w - 66;
                    fb.draw_text_clipped(x, body.y + 10, width, &preview.setup.name, p.text, true);
                    fb.draw_text_clipped(x, body.y + 34, width, &format!("Theme  {}", preview.setup.theme.name), p.text, false);
                    fb.draw_text_clipped(x, body.y + 51, width, &preview.app_line, p.text, false);
                    if !preview.controls.is_empty() {
                        fb.draw_text_clipped(x + 12, body.y + 68, width - 12, &preview.controls, p.text, false);
                    }
                    fb.draw_text_clipped(x, body.y + 85, width, &format!("Taskbar  {}", preview.widget_line), p.text, false);
                    let revert = Rect::new(body.x + body.w - 88, body.y + body.h - 31, 76, 24);
                    let keep = Rect::new(revert.x - 82, revert.y, 76, 24);
                    theme_choice = draw_preview_buttons(fb, keep, revert, mouse, press, &p);
                } else {
                    fb.draw_text_clipped(body.x + 12, body.y + 12, body.w - 24, "Reading setup...", p.text, false);
                }
                fb.set_clip(None);
                let label = if win.streaming { "Streaming..." } else { "Enter to keep  |  Esc to revert" };
                status_pane(fb, status, label, &p);
            }
            WindowKind::ControlPreview => {
                let body = chrome.body;
                if let Some((_, change)) = self.shell.control_preview.filter(|(window, _)| *window == id) {
                    let label = match change {
                        SystemChange::Timer(hz) => format!("Kernel timer: {} Hz to {hz} Hz", pic_pit::pit_hz()),
                        SystemChange::Cable(up) => {
                            let action = if up { "Connect" } else { "Disconnect" };
                            format!("{action} this VM's network cable")
                        }
                    };
                    draw_icon_32(fb, body.x + 12, body.y + 12, IconKind::Computer);
                    fb.draw_text_clipped(body.x + 54, body.y + 19, body.w - 66, &label, p.text, true);
                    let revert = Rect::new(body.x + body.w - 88, body.y + body.h - 36, 76, 24);
                    let keep = Rect::new(revert.x - 82, revert.y, 76, 24);
                    theme_choice = draw_preview_buttons(fb, keep, revert, mouse, press, &p);
                }
                fb.set_clip(None);
                let label = if win.streaming { "Reading proposal..." } else { "Enter to keep  |  Esc to revert" };
                status_pane(fb, status, label, &p);
            }
            WindowKind::OpenUi if win.widget_preview.is_some() => {
                let body = chrome.body;
                let pane = Rect::new(body.x + 12, body.y + 12, body.w - 24, 25);
                status_pane(
                    fb,
                    pane,
                    win.widget_preview.as_deref().unwrap_or_default(),
                    &p,
                );
                fb.set_clip(None);
                status_pane(fb, status, "Applies when the reply is complete", &p);
            }
            WindowKind::AppPreview if win.streaming => {
                let body = chrome.body;
                fb.draw_text_clipped(body.x + 12, body.y + 12, body.w - 24, "Reading app...", p.text, false);
                fb.set_clip(None);
                status_pane(fb, status, "Streaming...", &p);
            }
            WindowKind::OpenUi | WindowKind::AppPreview => {
                let streaming = win.streaming;
                let pinned = win.pinned_name.is_some();
                let preview = win.kind == WindowKind::AppPreview;
                let installed = win.installed_id.is_some();
                let watching = win.installed_id.as_deref() == Some(WATCH_ID);
                let stopwatch = win.installed_id.as_deref() == Some(STOPWATCH_ID);
                let is_system = win.pinned_name.as_deref() == Some(KERNEL_APP);
                let body = Rect::new(
                    chrome.body.x + 5,
                    chrome.body.y + 4,
                    chrome.body.w - 10,
                    chrome.body.h - 8,
                );
                let result = self.shell.windows[index].evaluate(&mut self.state);
                if let Some(root) = &result.root {
                    let win = &self.shell.windows[index];
                    if win.fit_content && !streaming && win.restore_rect.is_none() {
                        let height = estimate_height(root, body.w) + win.rect.h - body.h + 4;
                        let fitted = Rect::new(win.rect.x, win.rect.y, win.rect.w, height.max(96));
                        self.shell.windows[index].rect = if win.auto_place {
                            self.place_app(fitted)
                        } else {
                            self.fit_rect(fitted)
                        };
                        self.shell.windows[index].fit_content = false;
                    }
                    let mut ctx = RenderCtx {
                        fb,
                        theme: p,
                        pressed: press.filter(|_| mouse.left),
                        mouse_x: mouse.x,
                        mouse_y: mouse.y,
                        hits: &mut hits,
                        modules: &mut self.state.modules,
                        active_tabs: &self.shell.active_tabs,
                        ticks: pic_pit::ticks() as u32,
                        window_id: id,
                    };
                    render_node(&mut ctx, root, body);
                } else {
                    fb.draw_text_clipped(
                        body.x,
                        body.y + 4,
                        body.w,
                        "Building window...",
                        p.muted,
                        false,
                    );
                }
                fb.set_clip(None);
                if preview {
                    let revert = Rect::new(status.x + status.w - 66 - grip_space, status.y + (status.h - 16) / 2, 62, 16);
                    let keep = Rect::new(revert.x - 66, revert.y, revert.w, revert.h);
                    let left = Rect::new(status.x, status.y, keep.x - status.x - 4, status.h);
                    status_pane(fb, left, "Enter to keep  |  Esc to revert", &p);
                    theme_choice = draw_preview_buttons(fb, keep, revert, mouse, press, &p);
                } else if is_system {
                    let (used_kb, _) = crate::mm::allocator::heap_stats_kb();
                    let right_w = 112;
                    let left = Rect::new(
                        status.x,
                        status.y,
                        (status.w - right_w - grip_space - 4).max(40),
                        status.h,
                    );
                    let right = Rect::new(left.x + left.w + 3, status.y, right_w, status.h);
                    status_pane(
                        fb,
                        left,
                        &format!(
                            "{} drivers, {} modules",
                            self.state.drivers.len(),
                            self.state.modules.len()
                        ),
                        &p,
                    );
                    status_pane(fb, right, &format!("{} KB heap", used_kb), &p);
                } else if installed {
                    let pane = Rect::new(status.x, status.y, status.w - grip_space, status.h);
                    let label = if watching {
                        "Recording link changes"
                    } else if stopwatch {
                        "Native stopwatch"
                    } else {
                        "Settings saved on release"
                    };
                    status_pane(fb, pane, label, &p);
                } else {
                    let button = Rect::new(
                        status.x + status.w - 64 - grip_space,
                        status.y + (status.h - 16) / 2,
                        62,
                        16,
                    );
                    let left = Rect::new(
                        status.x,
                        status.y,
                        (button.x - status.x - 4).max(40),
                        status.h,
                    );
                    status_pane(
                        fb,
                        left,
                        if streaming {
                            "Streaming..."
                        } else if pinned {
                            "Saved to desktop"
                        } else {
                            "Ready"
                        },
                        &p,
                    );
                    draw_button(
                        fb,
                        button,
                        if pinned { "Saved" } else { "Save" },
                        &p,
                        pinned,
                        false,
                        false,
                    );
                    if !pinned && !streaming {
                        pin = Some(button);
                    }
                }
            }
        }
        WindowView {
            id,
            chrome,
            pin,
            hits,
            run_request,
            cancel_run,
            theme_choice,
        }
    }

    pub(super) fn desktop_icons(&mut self, fb: &mut Framebuffer, mouse: MouseState, click: bool) {
        let mut entries = vec![
            (String::from(KERNEL_APP), String::from("System"), IconKind::Computer),
            ("run".into(), "Run".into(), IconKind::RunPrompt),
            ("openui".into(), "OpenUI".into(), IconKind::Console),
        ];
        for name in self.apps() {
            if name != KERNEL_APP {
                let icon = self
                    .pinned_icons
                    .get(&name)
                    .copied()
                    .unwrap_or_else(|| app_icon(&name));
                let label = self.app_title(&name).into();
                entries.push((name, label, icon));
            }
        }
        let rows = ((self.area.h - 12) / 76).max(1);
        for (i, (name, label, icon)) in entries.into_iter().enumerate() {
            let x = 4 + i as i32 / rows * 100;
            let y = 10 + i as i32 % rows * 76;
            draw_icon_32(fb, x + 32, y, icon);
            let mut chars = label.chars();
            for line in 0..2 {
                let remaining = chars.as_str();
                let width = if remaining.is_ascii() && remaining.len() > 12 {
                    remaining[..=12].rfind(' ').filter(|index| *index != 0).unwrap_or(12)
                } else {
                    12
                };
                let text: String = chars.by_ref().take(width).collect();
                chars = chars.as_str().trim_start().chars();
                if text.is_empty() {
                    break;
                }
                let tx = x + (96 - text.chars().count() as i32 * CHAR_W) / 2;
                let ty = y + 35 + line * CHAR_H;
                fb.draw_text(tx + 1, ty + 1, &text, 0, false);
                fb.draw_text(tx, ty, &text, 0xFFFFFF, false);
            }
            if click && Rect::new(x, y, 96, 68).contains(mouse.x, mouse.y) {
                match i {
                    0 => self.open_app(KERNEL_APP),
                    1 => self.open_shell(WindowKind::Run),
                    2 => self.open_shell(WindowKind::Monitor),
                    _ => self.open_app(&name),
                }
            }
        }
    }

    fn draw_console(&self, fb: &mut Framebuffer, r: Rect) {
        let p = self.palette();
        draw_bevel_sunken(fb, r, &p);
        fb.fill_rect(r.x + 2, r.y + 2, r.w - 4, r.h - 4, 0);
        let rows = ((r.h - 8) / CHAR_H).max(0) as usize;
        for (i, line) in self
            .shell.hud_lines
            .iter()
            .skip(self.shell.hud_lines.len().saturating_sub(rows))
            .enumerate()
        {
            let color = if line.contains("KernelPatch") {
                0xffff55
            } else if line.contains("HardwareDriver") {
                0xffaa55
            } else if line.contains("KernelModule") {
                0x55ffff
            } else if line.trim_start().starts_with('$') {
                0x55ff55
            } else if line.contains("Window") {
                0xaaaaff
            } else {
                0xc0c0c0
            };
            fb.draw_text_clipped(
                r.x + 6,
                r.y + 4 + i as i32 * CHAR_H,
                r.w - 12,
                line,
                color,
                false,
            );
        }
    }

    fn draw_prompt(
        &self,
        fb: &mut Framebuffer,
        r: Rect,
        mouse: MouseState,
        press: Option<(i32, i32)>,
    ) -> (Option<String>, bool) {
        let p = self.palette();
        let pad = 10;
        let x0 = r.x + pad;
        let w = r.w - pad * 2;
        let mut y = r.y + 8;

        // Authentic Win95 Run dialog header: 32x32 icon + calm 1-line prompt
        draw_icon_32(fb, x0, y, IconKind::RunPrompt);
        fb.draw_text_clipped(
            x0 + 42,
            y + 8,
            w - 42,
            "Type what you want kui to build or change.",
            p.text,
            false,
        );
        y += 40;

        // "Open:" label + sunken white text box
        fb.draw_text(x0, y + 5, "Open:", p.text, false);
        let input = Rect::new(x0 + 48, y, w - 48, 25);
        draw_bevel_sunken(fb, input, &p);
        fb.fill_rect(
            input.x + 2,
            input.y + 2,
            input.w - 4,
            input.h - 4,
            p.field_bg,
        );
        let mut shown = self.shell.prompt_input.clone();
        let placeholder = shown.is_empty() && !self.shell.prompt_focused;
        if self.shell.prompt_focused {
            if pic_pit::uptime_ms() / 400 % 2 == 0 {
                shown.push('_');
            }
        } else if shown.is_empty() {
            shown = "e.g. a synth, a plasma shader, a clock".into();
        }
        let cells = ((input.w - 10) / CHAR_W).max(0) as usize;
        let skip = shown.chars().count().saturating_sub(cells);
        fb.draw_text_clipped(
            input.x + 6,
            input.y + (input.h - CHAR_H) / 2,
            input.w - 12,
            &shown.chars().skip(skip).collect::<String>(),
            if placeholder { p.muted } else { p.text },
            false,
        );
        y += 33;

        let hit =
            |rect: Rect| rect.contains(mouse.x, mouse.y) && press.is_some_and(|(px, py)| rect.contains(px, py));
        let mut request = None;

        // Bottom row: subtle quick-launch buttons on the left, classic OK / Cancel on the right
        let cancel_btn = Rect::new(x0 + w - 72, y + 2, 72, 24);
        let ok_btn = Rect::new(cancel_btn.x - 78, y + 2, 72, 24);
        draw_button(fb, ok_btn, "OK", &p, hit(ok_btn) && mouse.left, true, false);
        draw_button(
            fb,
            cancel_btn,
            "Cancel",
            &p,
            hit(cancel_btn) && mouse.left,
            false,
            false,
        );
        if hit(ok_btn) && !mouse.left {
            request = Some(self.shell.prompt_input.clone());
        }
        let cancel = hit(cancel_btn) && !mouse.left;

        let quick_w = (ok_btn.x - x0 - 12).max(0);
        let gap = 5;
        let each = (quick_w - gap * 3) / 4;
        if each >= 48 {
            for (i, (label, prompt, _)) in DEMOS.iter().take(4).enumerate() {
                let bx = x0 + i as i32 * (each + gap);
                let btn = Rect::new(bx, y + 2, each, 24);
                draw_button(fb, btn, label, &p, hit(btn) && mouse.left, false, false);
                if hit(btn) && !mouse.left {
                    request = Some((*prompt).into());
                }
            }
        }
        (request, cancel)
    }

    pub(super) fn taskbar(&mut self, fb: &mut Framebuffer, m: MouseState, click: bool) {
        let p = self.palette();
        let y = self.area.h;
        fb.fill_rect(0, y, fb.width, TASKBAR_HEIGHT, p.face);
        fb.fill_rect(0, y, fb.width, 1, p.highlight);
        let start = Rect::new(3, y + 4, 82, 23);
        let pressed = self.shell.menu.is_some();
        draw_button(fb, start, "", &p, pressed, false, false);
        let offset = i32::from(pressed);
        draw_icon_16(
            fb,
            start.x + 6 + offset,
            start.y + 3 + offset,
            IconKind::KuiLogo,
        );
        fb.draw_text(
            start.x + 29 + offset,
            start.y + 3 + offset,
            "Start",
            p.text,
            true,
        );

        // 6px end margins and gutters, three icons, a two-tone etched rule, and eight clock digits.
        let battery = battery::reading();
        let tray_width = 6 * 6 + 3 * 16 + 2 + 8 * CHAR_W + if battery.is_some() { 48 } else { 0 };
        let tray = Rect::new(fb.width - tray_width - 3, y + 4, tray_width, 23);
        let tab_x = start.x + start.w + 5;
        let watch_width = if self.state.installed_apps.get(WATCH_ID).is_some() {
            124.min((tray.x - tab_x - 96).max(0))
        } else {
            0
        };
        let widgets_end = tray.x - watch_width;
        let mut watch_clicked = false;
        if watch_width > 10 {
            let pane = Rect::new(widgets_end, y + 4, watch_width - 4, 23);
            status_pane(fb, pane, &format!("Link: {}", self.state.watch_status()), &p);
            watch_clicked = click && self.shell.menu.is_none() && pane.contains(m.x, m.y);
        }
        let widgets = self.state.widgets.entries();
        let widget_space = (widgets_end - tab_x - 96).max(0);
        let shown = widgets.len().min((widget_space / 104) as usize);
        let widget_width = (widget_space / shown.max(1) as i32).min(184);
        let widget_x = widgets_end - shown as i32 * widget_width;
        for (i, widget) in widgets.iter().take(shown).enumerate() {
            let pane = Rect::new(widget_x + i as i32 * widget_width, y + 4, widget_width - 4, 23);
            status_pane(
                fb,
                pane,
                &format!("{}: {}", widget.label(), widget.value),
                &p,
            );
        }
        let mut ids: Vec<_> = self.shell.windows.iter().map(|w| w.id).collect();
        ids.sort_unstable();
        let active = self.active_id();
        let width = ((widget_x - tab_x - 3) / ids.len().max(1) as i32).clamp(1, 156);
        for (i, id) in ids.into_iter().enumerate() {
            let r = Rect::new(tab_x + i as i32 * width, y + 4, width - 2, 23);
            let Some(win) = self.shell.windows.iter().find(|w| w.id == id) else {
                continue;
            };
            let selected = active == Some(id);
            draw_button(fb, r, "", &p, selected, false, false);
            if selected {
                for yy in (r.y + 3..r.y + r.h - 3).step_by(2) {
                    for xx in (r.x + 3 + (yy / 2 % 2)..r.x + r.w - 3).step_by(2) {
                        fb.put_pixel(xx, yy, p.light);
                    }
                }
            }
            let icon = window_icon(win.kind, &win.title, win.pinned_name.as_deref());
            let label_x = if r.w >= 34 {
                draw_icon_16(fb, r.x + 4, r.y + 3, icon);
                r.x + 23
            } else {
                r.x + 4
            };
            fb.draw_text_clipped(
                label_x,
                r.y + 4,
                r.x + r.w - label_x - 4,
                &win.title,
                p.text,
                selected,
            );
            if click && r.contains(m.x, m.y) {
                if selected {
                    self.minimize(id);
                } else {
                    self.focus(id);
                }
                self.shell.menu = None;
            }
        }
        self.draw_tray(fb, tray, m, click, battery);
        if watch_clicked {
            self.open_installed_app(WATCH_ID);
        }
        if click && start.contains(m.x, m.y) {
            self.shell.menu = if pressed { None } else { Some(Menu::Start) };
        } else if let Some(page) = self.shell.menu {
            self.start_menu(fb, page, m, click);
        }
    }

    fn draw_tray(
        &self,
        fb: &mut Framebuffer,
        tray: Rect,
        mouse: MouseState,
        click: bool,
        battery: Option<battery::Battery>,
    ) {
        let p = self.palette();
        draw_bevel_thin_sunken(fb, tray, &p);
        let x = tray.x + 6;
        let y = tray.y + (tray.h - 16) / 2;
        let speaker = Rect::new(x + 22, y, 16, 16);
        if click && speaker.contains(mouse.x, mouse.y) {
            let enabled = !pcspeaker::is_enabled();
            pcspeaker::set_enabled(enabled);
            if enabled {
                pcspeaker::play_tone(660, 80);
            }
        }
        icons::draw_tray_link(fb, x, y, self.ai_linked);
        icons::draw_tray_speaker(
            fb,
            speaker.x,
            y,
            pcspeaker::is_enabled(),
            pcspeaker::current_hz() > 0,
        );
        icons::draw_tray_meter(fb, x + 44, y, self.state.modules.len().min(4));
        fb.fill_rect(x + 66, y, 1, 16, p.shadow);
        fb.fill_rect(x + 67, y, 1, 16, p.highlight);
        let mut text_x = x + 74;
        let text_y = tray.y + (tray.h - CHAR_H) / 2;
        if let Some(battery) = battery {
            let label = if battery.charging {
                format!("{}%+", battery.percent)
            } else {
                format!("{}%", battery.percent)
            };
            fb.draw_text(text_x, text_y, &label, p.text, false);
            text_x += 48;
        }
        let t = rtc::read_time();
        fb.draw_text(
            text_x,
            text_y,
            &format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second),
            p.text,
            false,
        );
    }

    fn start_menu(&mut self, fb: &mut Framebuffer, page: Menu, mouse: MouseState, click: bool) {
        let p = self.palette();
        let apps = if matches!(page, Menu::Apps) { self.apps() } else { Vec::new() };
        let mut entries: Vec<(String, IconKind)> = match page {
            Menu::Apps => apps.iter()
                .map(|name| {
                    let icon = self
                        .pinned_icons
                        .get(name)
                        .copied()
                        .unwrap_or_else(|| app_icon(name));
                    (self.app_title(name).into(), icon)
                })
                .collect(),
            Menu::Demos => DEMOS
                .iter()
                .map(|(label, _, icon)| ((*label).into(), *icon))
                .collect(),
            Menu::Start => vec![
                ("Run...".into(), IconKind::RunPrompt),
                ("Apps  >".into(), IconKind::Folder),
                ("Examples  >".into(), IconKind::App),
                ("OpenUI Stream".into(), IconKind::Console),
                ("About kui".into(), IconKind::Computer),
                ("Restart Desktop".into(), IconKind::Computer),
                ("Event Recorder".into(), IconKind::Console),
            ],
        };
        if matches!(page, Menu::Start) && self.state.has_setup_undo() {
            entries.push(("Undo Desktop Setup".into(), IconKind::Theme));
        }
        let h = (entries.len() as i32 * 27 + 6).max(60);
        let menu = Rect::new(2, self.area.h - h, 270, h);
        fb.fill_rect(menu.x, menu.y, menu.w, menu.h, p.face);
        draw_bevel_raised(fb, menu, &p);
        fb.fill_rect(menu.x + 3, menu.y + 3, 27, menu.h - 6, 0x000080);
        for (i, ch) in "kui".chars().enumerate() {
            let base = self.area.h - 8 - i as i32 * CHAR_W;
            for (row, bits) in glyph_16(ch).iter().enumerate() {
                for col in 0..CHAR_W {
                    if bits & (0x80 >> col) != 0 {
                        fb.put_pixel(menu.x + 9 + row as i32, base - col, 0xFFFFFF);
                    }
                }
            }
        }
        for (i, (label, icon)) in entries.iter().enumerate() {
            let r = Rect::new(menu.x + 32, menu.y + 3 + i as i32 * 27, menu.w - 35, 27);
            let over = r.contains(mouse.x, mouse.y);
            if over {
                fb.fill_rect(r.x, r.y, r.w, r.h, p.title_active_l);
            }
            draw_icon_16(fb, r.x + 5, r.y + 5, *icon);
            fb.draw_text_clipped(
                r.x + 28,
                r.y + 5,
                r.w - 33,
                label,
                if over { p.title_text } else { p.text },
                false,
            );
            if over && click {
                self.shell.menu = None;
                match page {
                    Menu::Apps => self.open_app(&apps[i]),
                    Menu::Demos => self.send_prompt(DEMOS[i].1),
                    Menu::Start => match i {
                        0 => self.open_shell(WindowKind::Run),
                        1 => self.shell.menu = Some(Menu::Apps),
                        2 => self.shell.menu = Some(Menu::Demos),
                        3 => self.open_shell(WindowKind::Monitor),
                        4 => self.system_info(),
                        5 => self.restart_shell(),
                        6 => self.open_app("events"),
                        _ => self.send_prompt("/setup undo"),
                    },
                }
                return;
            }
        }
        if click {
            self.shell.menu = None;
        }
    }
}

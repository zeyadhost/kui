//! Win95 shell painting. Hit tests use the rectangles returned by the chrome and controls.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::{state::WindowKind, KuiOs, Menu, KERNEL_APP, TASKBAR_HEIGHT};
use crate::arch::pic_pit;
use crate::drivers::{pcspeaker, ps2::MouseState, rtc};
use crate::gfx::font::{glyph_16, CHAR_H, CHAR_W};
use crate::gfx::icons::{self, draw_icon_16, draw_icon_32, IconKind};
use crate::gfx::win95::{
    draw_bevel_raised, draw_bevel_sunken, draw_bevel_thin_sunken, draw_button, draw_window_frame,
    Win95Palette, WindowChromeRects,
};
use crate::gfx::{Framebuffer, Rect};
use crate::ui::renderer::{estimate_height, render_node, HitTarget, RenderCtx};

const DEMOS: [(&str, &str, IconKind); 4] = [
    (
        "PC-Speaker Synth",
        "Install a PC speaker synth driver and build a playable keyboard",
        IconKind::Synth,
    ),
    (
        "Plasma Shader",
        "Load an animated plasma KuiVm shader in a Canvas with a speed slider",
        IconKind::Shader,
    ),
    (
        "Kernel Inspector",
        "Open a kernel inspector with live memory, IRQ and PCI information",
        IconKind::Computer,
    ),
    (
        "Classic Dark",
        "Apply a dark classic desktop theme with silver windows and navy title bars",
        IconKind::Theme,
    ),
];

pub(super) struct WindowView {
    pub id: usize,
    pub chrome: WindowChromeRects,
    pub pin: Option<Rect>,
    pub hits: Vec<HitTarget>,
    pub run_request: Option<String>,
}

pub(super) fn app_icon(name: &str) -> IconKind {
    let name = name.to_ascii_lowercase();
    if ["synth", "audio", "speaker"]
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
    } else if ["kernel", "inspector", "monitor"]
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
        WindowKind::OpenUi => match app_icon(title) {
            IconKind::App => name.map_or(IconKind::App, app_icon),
            icon => icon,
        },
    }
}

fn status_text(fb: &mut Framebuffer, r: Rect, label: &str, pal: &Win95Palette) {
    fb.draw_text_clipped(
        r.x + 5,
        r.y + (r.h - CHAR_H) / 2,
        r.w - 10,
        label,
        pal.text,
        false,
    );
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
        let p = self.state.theme;
        let win = &self.windows[index];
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
        let press = self
            .pressed
            .filter(|(w, _, _)| *w == id && pointed)
            .map(|(_, x, y)| (x, y));
        fb.set_clip(Some(chrome.body));
        match win.kind {
            WindowKind::Monitor => {
                self.draw_console(fb, chrome.body);
                fb.set_clip(None);
                status_text(fb, status, &format!("{}  |  /dev/ai0", self.hud_status), &p);
            }
            WindowKind::Run => {
                run_request = self.draw_prompt(fb, chrome.body, mouse, press);
                fb.set_clip(None);
                status_text(
                    fb,
                    status,
                    if self.stream_target.is_some() {
                        "Waiting for OpenUI..."
                    } else {
                        "Enter to run  |  /dev/ai0"
                    },
                    &p,
                );
            }
            WindowKind::OpenUi => {
                let streaming = win.streaming;
                let grip_space = if win.restore_rect.is_some() { 0 } else { 16 };
                let pinned = win.pinned_name.is_some();
                let body = Rect::new(
                    chrome.body.x + 3,
                    chrome.body.y + 2,
                    chrome.body.w - 6,
                    chrome.body.h - 4,
                );
                let result = self.windows[index].evaluate(&mut self.state);
                if let Some(root) = &result.root {
                    let win = &self.windows[index];
                    if win.fit_content && !streaming && win.restore_rect.is_none() {
                        let height = estimate_height(root, body.w) + win.rect.h - body.h;
                        let fitted = Rect::new(win.rect.x, win.rect.y, win.rect.w, height.max(96));
                        self.windows[index].rect = if win.auto_place {
                            self.place_app(fitted)
                        } else {
                            self.fit_rect(fitted)
                        };
                        self.windows[index].fit_content = false;
                    }
                    let mut ctx = RenderCtx {
                        fb,
                        theme: p,
                        pressed: press.filter(|_| mouse.left),
                        mouse_x: mouse.x,
                        mouse_y: mouse.y,
                        hits: &mut hits,
                        modules: &mut self.state.modules,
                        active_tabs: &self.active_tabs,
                        ticks: pic_pit::ticks() as u32,
                        window_id: id,
                    };
                    render_node(&mut ctx, root, body);
                } else {
                    fb.draw_text_clipped(
                        body.x,
                        body.y + 4,
                        body.w,
                        "Waiting for OpenUI Lang...",
                        p.muted,
                        false,
                    );
                }
                fb.set_clip(None);
                let button = Rect::new(
                    status.x + status.w - 60 - grip_space,
                    status.y + (status.h - 16) / 2,
                    58,
                    16,
                );
                status_text(
                    fb,
                    Rect::new(status.x, status.y, button.x - status.x - 2, status.h),
                    if streaming {
                        "Streaming from /dev/ai0..."
                    } else {
                        "OpenUI Lang 1.0  |  Ring-0"
                    },
                    &p,
                );
                draw_button(
                    fb,
                    button,
                    if pinned { "Pinned" } else { "Pin" },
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
        WindowView {
            id,
            chrome,
            pin,
            hits,
            run_request,
        }
    }

    pub(super) fn desktop_icons(&mut self, fb: &mut Framebuffer, mouse: MouseState, click: bool) {
        let mut entries = vec![
            (String::from("My Kernel"), IconKind::Computer),
            ("Run kui".into(), IconKind::RunPrompt),
            ("OpenUI Log".into(), IconKind::Console),
        ];
        for name in self.apps() {
            if name != KERNEL_APP {
                let icon = self
                    .pinned_icons
                    .get(&name)
                    .copied()
                    .unwrap_or_else(|| app_icon(&name));
                entries.push((name, icon));
            }
        }
        let rows = ((self.area.h - 12) / 76).max(1);
        for (i, (label, icon)) in entries.into_iter().enumerate() {
            let x = 4 + i as i32 / rows * 100;
            let y = 10 + i as i32 % rows * 76;
            draw_icon_32(fb, x + 32, y, icon);
            let mut chars = label.chars();
            for line in 0..2 {
                let text: String = chars.by_ref().take(12).collect();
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
                    _ => self.open_app(&label),
                }
            }
        }
    }

    fn draw_console(&self, fb: &mut Framebuffer, r: Rect) {
        let p = self.state.theme;
        draw_bevel_sunken(fb, r, &p);
        fb.fill_rect(r.x + 2, r.y + 2, r.w - 4, r.h - 4, 0);
        let rows = ((r.h - 8) / CHAR_H).max(0) as usize;
        for (i, line) in self
            .hud_lines
            .iter()
            .skip(self.hud_lines.len().saturating_sub(rows))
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
    ) -> Option<String> {
        let p = self.state.theme;
        let margin = 8;
        let gap = 6;
        let content = Rect::new(
            r.x + margin,
            r.y + ((r.h - 60) / 2).max(0),
            r.w - margin * 2,
            60,
        );
        let run = Rect::new(content.x + content.w - 70, content.y, 70, 27);
        let input = Rect::new(content.x, content.y, content.w - run.w - gap, 27);
        draw_bevel_sunken(fb, input, &p);
        fb.fill_rect(
            input.x + 2,
            input.y + 2,
            input.w - 4,
            input.h - 4,
            p.field_bg,
        );
        let mut shown = self.prompt_input.clone();
        if self.prompt_focused {
            if pic_pit::uptime_ms() / 400 % 2 == 0 {
                shown.push('_');
            }
        } else if shown.is_empty() {
            shown = "Type a request or choose a preset".into();
        }
        let cells = ((input.w - 10) / CHAR_W).max(0) as usize;
        let skip = shown.chars().count().saturating_sub(cells);
        fb.draw_text_clipped(
            input.x + 5,
            input.y + (input.h - CHAR_H) / 2,
            input.w - 10,
            &shown.chars().skip(skip).collect::<String>(),
            p.text,
            false,
        );
        let hit =
            |r: Rect| r.contains(mouse.x, mouse.y) && press.is_some_and(|(x, y)| r.contains(x, y));
        draw_button(fb, run, "Run", &p, hit(run) && mouse.left, true, true);
        let mut request = if hit(run) && !mouse.left {
            Some(self.prompt_input.clone())
        } else {
            None
        };
        let available = content.w - 3 * gap;
        for (i, (label, prompt, _)) in DEMOS.iter().enumerate() {
            let i = i as i32;
            let x = available * i / 4;
            let w = available * (i + 1) / 4 - x;
            let btn = Rect::new(content.x + x + i * gap, content.y + 34, w, 26);
            draw_button(fb, btn, label, &p, hit(btn) && mouse.left, false, false);
            if hit(btn) && !mouse.left {
                request = Some((*prompt).into());
            }
        }
        request
    }

    pub(super) fn taskbar(&mut self, fb: &mut Framebuffer, m: MouseState, click: bool) {
        let p = self.state.theme;
        let y = self.area.h;
        fb.fill_rect(0, y, fb.width, TASKBAR_HEIGHT, p.face);
        fb.fill_rect(0, y, fb.width, 1, p.highlight);
        let start = Rect::new(3, y + 4, 82, 23);
        let pressed = self.menu.is_some();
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
        let tray_width = 6 * 6 + 3 * 16 + 2 + 8 * CHAR_W;
        let tray = Rect::new(fb.width - tray_width - 3, y + 4, tray_width, 23);
        let tab_x = start.x + start.w + 5;
        let mut ids: Vec<_> = self.windows.iter().map(|w| w.id).collect();
        ids.sort_unstable();
        let active = self.active_id();
        let width = ((tray.x - tab_x - 3) / ids.len().max(1) as i32).clamp(1, 156);
        for (i, id) in ids.into_iter().enumerate() {
            let r = Rect::new(tab_x + i as i32 * width, y + 4, width - 2, 23);
            let Some(win) = self.windows.iter().find(|w| w.id == id) else {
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
                self.menu = None;
            }
        }
        self.draw_tray(fb, tray, m, click);
        if click && start.contains(m.x, m.y) {
            self.menu = if pressed { None } else { Some(Menu::Start) };
        } else if let Some(page) = self.menu {
            self.start_menu(fb, page, m, click);
        }
    }

    fn draw_tray(&self, fb: &mut Framebuffer, tray: Rect, mouse: MouseState, click: bool) {
        let p = self.state.theme;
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
        let t = rtc::read_time();
        fb.draw_text(
            x + 74,
            tray.y + (tray.h - CHAR_H) / 2,
            &format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second),
            p.text,
            false,
        );
    }

    fn start_menu(&mut self, fb: &mut Framebuffer, page: Menu, mouse: MouseState, click: bool) {
        let p = self.state.theme;
        let entries: Vec<(String, IconKind)> = match page {
            Menu::Apps => self
                .apps()
                .into_iter()
                .map(|name| {
                    let icon = self
                        .pinned_icons
                        .get(&name)
                        .copied()
                        .unwrap_or_else(|| app_icon(&name));
                    (name, icon)
                })
                .collect(),
            Menu::Demos => DEMOS
                .iter()
                .map(|(label, _, icon)| ((*label).into(), *icon))
                .collect(),
            Menu::Start => vec![
                ("Run kui...".into(), IconKind::RunPrompt),
                ("Installed Apps  >".into(), IconKind::Folder),
                ("Quick Demos  >".into(), IconKind::App),
                ("OpenUI Stream Monitor".into(), IconKind::Console),
                ("System Information".into(), IconKind::Computer),
            ],
        };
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
                self.menu = None;
                match page {
                    Menu::Apps => self.open_app(label),
                    Menu::Demos => self.send_prompt(DEMOS[i].1),
                    Menu::Start => match i {
                        0 => self.open_shell(WindowKind::Run),
                        1 => self.menu = Some(Menu::Apps),
                        2 => self.menu = Some(Menu::Demos),
                        3 => self.open_shell(WindowKind::Monitor),
                        _ => self.system_info(),
                    },
                }
                return;
            }
        }
        if click {
            self.menu = None;
        }
    }
}

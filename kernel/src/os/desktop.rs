//! Desktop shell painting. Hit tests use the same rectangles as the painted controls.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use openui_core::apps::{LINUX_TOOL_ID, STOPWATCH_ID, WATCH_ID};
use openui_core::system_change::SystemChange;

use super::launcher::DEMOS;
use super::{state::WindowKind, KuiOs, RunFeedback, KERNEL_APP};
use crate::arch::pic_pit;
use crate::drivers::{battery, pcspeaker, ps2::MouseState, rtc};
use crate::gfx::controls::{Bevel, compact, dialog_actions, trailing_action, ButtonRole, ControlInput, ControlStyle};
use crate::gfx::font::{CHAR_H, CHAR_W};
use crate::gfx::icons::{self, draw_icon_16, draw_icon_32, IconKind};
use crate::gfx::win95::{
    draw_resize_grip, draw_window_frame,
    CaptionInput, ChromeStyle, Win95Palette, WindowChromeRects, WindowFooter,
};
use crate::gfx::{Framebuffer, Rect};
use crate::ui::text_edit::paint_field;
use crate::ui::renderer::{estimate_height, render_node, HitKind, HitTarget, RenderCtx};

pub(super) struct WindowView {
    pub id: usize,
    pub chrome: WindowChromeRects,
    pub hits: Vec<HitTarget>,
}

pub(super) fn app_icon(name: &str) -> IconKind {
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
    } else if ["kernel", "system", "hardware", "inspector", "monitor", "about"]
        .iter()
        .any(|key| name.contains(key))
    {
        IconKind::Computer
    } else {
        IconKind::App
    }
}

pub(super) fn compact_app_icon(label: &str, fallback: IconKind) -> IconKind {
    use IconKind::*;
    match label.to_ascii_lowercase().as_str() {
        "examples" => Examples,
        "open file…" => OpenFile,
        "wi-fi" => Wifi,
        "undo desktop setup" => Undo,
        "doom shareware" | "doom" => Games,
        "reddit search" | "help search" => Find,
        "audio workspace" => Audio,
        name if name.contains("openui 3d") => Cube,
        name if name.contains("emacs") => Emacs,
        name if name.contains("mixer") => Mixer,
        name if name.contains("weather") => Weather,
        name if name.contains("issue") => Issues,
        name if name.contains("question") || name.contains("answer") => Question,
        name if name.contains("pulse") => Activity,
        name if name.contains("clock") => Clock,
        name if name.contains("report") || name.contains("replay") => Report,
        _ => fallback,
    }
}

fn window_icon(style: ChromeStyle, win: &super::state::OsWindow) -> IconKind {
    if win.native_canvas == Some(super::NativeCanvas::Files) {
        return IconKind::Folder;
    }
    let (kind, title, name) = (win.kind, win.title.as_str(), win.pinned_name.as_deref());
    if style == ChromeStyle::Compact {
        match kind {
            WindowKind::ControlPreview => return IconKind::Controls,
            WindowKind::Reddit => return IconKind::Find,
            WindowKind::Wat => return IconKind::Console,
            #[cfg(feature = "lab-https")]
            WindowKind::Wifi => return IconKind::Wifi,
            WindowKind::OpenUi | WindowKind::AppPreview | WindowKind::Surface(_) => {
                let icon = compact_app_icon(title, compact_app_icon(name.unwrap_or(""), IconKind::App));
                if icon != IconKind::App {
                    return icon;
                }
            }
            _ => {}
        }
    }
    match kind {
        WindowKind::Files => IconKind::Folder,
        WindowKind::Viewer(_) => IconKind::App,
        WindowKind::Run => IconKind::RunPrompt,
        WindowKind::System => IconKind::Computer,
        WindowKind::Terminal => IconKind::Console,
        WindowKind::Surface(_) if style == ChromeStyle::Compact && title.starts_with("files  [") => IconKind::Folder,
        WindowKind::Surface(_) => IconKind::App,
        WindowKind::Monitor => IconKind::OpenUi,
        WindowKind::ThemePreview | WindowKind::SetupPreview => IconKind::Theme,
        WindowKind::About => IconKind::KuiLogo,
        WindowKind::Power(crate::drivers::power::Action::Restart) if style == ChromeStyle::Compact => IconKind::Restart,
        WindowKind::Power(_) => IconKind::Power,
        #[cfg(feature = "lab-https")]
        WindowKind::Wifi => IconKind::Watch,
        WindowKind::Wat | WindowKind::Desk(_) | WindowKind::Reddit => IconKind::Events,
        WindowKind::Gateway => IconKind::Gateway,
        WindowKind::ControlPreview => IconKind::Computer,
        WindowKind::OpenUi | WindowKind::AppPreview => match app_icon(title) {
            IconKind::App => name.map_or(IconKind::App, app_icon),
            icon => icon,
        },
    }
}

fn dialog_icon(fb: &mut Framebuffer, x: i32, y: i32, icon: IconKind, style: ControlStyle) {
    if style.is_compact() {
        icons::symbol_32(fb, x, y, icon, style.bright());
    } else {
        draw_icon_32(fb, x, y, icon);
    }
}

fn status_pane(fb: &mut Framebuffer, r: Rect, label: &str, style: ChromeStyle, pal: &Win95Palette) {
    style.draw_inset(fb,r,pal);
    if style == ChromeStyle::Compact {
        fb.draw_text_clipped(r.x+6,r.y+2,r.w-12,label,pal.muted,false);
        return;
    }
    pane_label(fb, r, label, pal);
}

fn counter_pane(fb: &mut Framebuffer, r: Rect, label: &str, style: ChromeStyle, pal: &Win95Palette) {
    if style == ChromeStyle::Classic {
        status_pane(fb, r, label, style, pal);
    } else {
        style.draw_inset(fb,r,pal);
        let width = (r.w - 10).max(0);
        let x = r.x + 5 + width - fb.text_width(label, false).min(width);
        fb.draw_text_clipped(x, r.y + (r.h - CHAR_H) / 2, width, label, pal.text, false);
    }
}

fn pane_label(fb: &mut Framebuffer, r: Rect, label: &str, pal: &Win95Palette) {
    fb.draw_text_clipped(
        r.x + 5,
        r.y + (r.h - CHAR_H) / 2,
        r.w - 10,
        label,
        pal.text,
        false,
    );
}

pub(super) struct NativeControls<'a> {
    pub style: ControlStyle,
    pub(super) input: ControlInput<'a>,
    pub(super) hits: Vec<HitTarget>,
}

impl NativeControls<'_> {
    pub(super) fn add(&mut self, fb: &Framebuffer, rect: Rect, key: &str, kind: HitKind) {
        let visible = fb.clip().map_or(Some(rect), |clip| rect.intersect(clip));
        if let Some(rect) = visible {
            self.hits.push(HitTarget { key: key.into(), rect, kind });
        }
    }

    pub(super) fn button(
        &mut self,
        fb: &mut Framebuffer,
        rect: Rect,
        label: &str,
        key: &str,
        role: ButtonRole,
        action: Option<HitKind>,
    ) {
        let state = self.input.state(fb, rect, key, action.is_none());
        self.style.button(fb, rect, label, role, state);
        if let Some(action) = action {
            self.add(fb, rect, key, action);
        }
    }

    fn review(&mut self, fb: &mut Framebuffer, panel: Rect, review: &super::mutations::Review) {
        use super::mutations::Choice;
        let pad = compact::DIALOG_PAD;
        let p = self.style.palette;
        self.style.panel(fb, panel);
        let x = panel.x + pad;
        let w = panel.w - 2 * pad;
        dialog_icon(fb, x, panel.y + 8, IconKind::Computer, self.style);
        fb.draw_text_clipped(x + 42, panel.y + 15, w - 216, review.title(), p.text, true);
        let row = Rect::new(x, panel.y + panel.h - compact::ACTION_HEIGHT - 8, w, compact::ACTION_HEIGHT);
        let [approve, discard] = dialog_actions(row);
        let count = format!("{}   {} / {}", review.reference(), review.page.saturating_add(1), review.pages.len());
        fb.draw_mono_text_clipped(x + w - count.len() as i32 * CHAR_W, panel.y + 15, w, &count, p.muted, false);
        let Some(lines) = review.pages.get(review.page) else {
            fb.draw_text_clipped(x, panel.y + 43, w, "Preview unavailable. Discard these changes.", p.text, false);
            self.button(fb, discard, "Discard", "@discard", ButtonRole::Normal, Some(review.hit(Choice::Discard)));
            return;
        };
        for (i, line) in lines.iter().enumerate() {
            fb.draw_mono_text_clipped(x, panel.y + 43 + i as i32 * CHAR_H, w, line, p.text, false);
        }
        let last = review.last_page();
        if review.pages.len() > 1 {
            let back = Rect::new(x, row.y, 68, row.h);
            let next = Rect::new(back.x + back.w + compact::ACTION_GAP, row.y, back.w, row.h);
            self.button(fb, back, "Back", "@back", ButtonRole::Normal,
                (review.page > 0).then(|| review.hit(Choice::Back)));
            self.button(fb, next, "Next", "@next", ButtonRole::Normal,
                (!last).then(|| review.hit(Choice::Next)));
        }
        self.button(fb, approve, "Approve", "@approve", ButtonRole::Primary,
            last.then(|| review.hit(Choice::Approve)));
        self.button(fb, discard, "Discard", "@discard", ButtonRole::Normal, Some(review.hit(Choice::Discard)));
    }

    fn preview_dialog(&mut self, fb: &mut Framebuffer, body: Rect, legacy_offset: i32) {
        let [keep, revert] = if self.style.is_compact() {
            let pad = compact::DIALOG_PAD;
            let top = body.y + body.h - compact::ACTION_HEIGHT - 4;
            dialog_actions(Rect::new(body.x + pad, top, body.w - 2 * pad, compact::ACTION_HEIGHT))
        } else {
            let revert = Rect::new(body.x + body.w - 88, body.y + body.h - legacy_offset, 76, 24);
            [Rect::new(revert.x - 82, revert.y, 76, 24), revert]
        };
        self.preview(fb, keep, revert);
    }

    fn preview(&mut self, fb: &mut Framebuffer, keep: Rect, revert: Rect) {
        self.button(fb, keep, "Keep", "@keep", ButtonRole::Primary, Some(HitKind::PreviewChoice(true)));
        self.button(fb, revert, "Revert", "@revert", ButtonRole::Normal, Some(HitKind::PreviewChoice(false)));
    }
}

impl KuiOs {
    pub(super) fn draw_window(
        &mut self,
        fb: &mut Framebuffer,
        index: usize,
        mouse: MouseState,
        wheel: i32,
        active: bool,
        pointed: bool,
    ) -> WindowView {
        // Do not let a palette supplied by the same reply hide native consent.
        let trusted = self.shell.windows[index].review.is_some() || matches!(self.shell.windows[index].kind, WindowKind::Wat | WindowKind::Reddit | WindowKind::Desk(_));
        #[cfg(feature = "lab-https")]
        let trusted = trusted || self.shell.windows[index].kind == WindowKind::Wifi;
        let base = if trusted {
            Win95Palette::default()
        } else {
            self.palette()
        };
        let style = self.chrome_style;
        let controls = ControlStyle::new(style, base);
        let p = controls.palette;
        let chrome_p = style.palette(base);
        let win = &self.shell.windows[index];
        let id = win.id;
        let press = self.shell.pressed
            .filter(|(w, _, _)| *w == id && pointed)
            .map(|(_, x, y)| (x, y));
        let borderless_surface = win.borderless && matches!(win.kind, WindowKind::Surface(_));
        let chrome = if borderless_surface {
            let zero = Rect::new(0, 0, 0, 0);
            WindowChromeRects {
                titlebar: zero,
                body: win.rect,
                statusbar: zero,
                btn_min: zero,
                btn_max: zero,
                btn_close: zero,
                resize_grip: None,
            }
        } else {
            draw_window_frame(
                fb,
                win.rect,
                &win.title,
                window_icon(style, win),
                active,
                win.restore_rect.is_some(),
                win.streaming,
                match win.kind {
                    WindowKind::Surface(_) | WindowKind::Terminal | WindowKind::Files | WindowKind::Viewer(_) => WindowFooter::ResizeOnly,
                    #[cfg(feature = "lab-https")]
                    WindowKind::Wifi => WindowFooter::None,
                    WindowKind::About | WindowKind::Wat | WindowKind::Desk(_) | WindowKind::Reddit => WindowFooter::None,
                    WindowKind::Run | WindowKind::Power(_) | WindowKind::Gateway
                        if controls.is_compact() => WindowFooter::ResizeOnly,
                    _ => WindowFooter::Status,
                },
                style,
                &base,
                CaptionInput {
                    pointer: pointed.then_some((mouse.x, mouse.y)),
                    press: press.filter(|_| mouse.left),
                    button_down: mouse.left,
                },
            )
        };
        let status = chrome.statusbar;
        let status_button_h = if controls.is_compact() { 18 } else { 16 };
        let pointer = pointed.then_some((mouse.x, mouse.y));
        let focus = self.shell.control_focus.as_ref()
            .filter(|(window, _)| *window == id && active && self.shell.menu.is_none())
            .map(|(_, key)| key.as_str());
        let mut native = NativeControls {
            style: controls,
            input: ControlInput { pointer, press, down: mouse.left, focus },
            hits: Vec::new(),
        };
        let grip_space = chrome.resize_grip.map_or(0, |rect| rect.w);
        fb.set_clip(Some(chrome.body));
        match win.kind {
            WindowKind::Files => self.draw_picker(fb, chrome.body, &mut native),
            WindowKind::Viewer(app) => self.draw_viewer(fb, chrome.body, win, app, &mut native),
            WindowKind::System => {
                self.shell.inspector.draw_system(fb, chrome.body, &self.state, &mut native, active);
                fb.set_clip(None);
                let w = (status.w - 130).max(0);
                status_pane(fb, Rect::new(status.x,status.y,w,status.h),
                    &format!("{} drivers",self.state.drivers.len()),style,&chrome_p);
                status_pane(fb, Rect::new(status.x+w+2,status.y,128,status.h),
                    &format!("{} VM modules",self.state.modules.len()),style,&chrome_p);
            }
            WindowKind::About => self.draw_about(fb, chrome.body, controls),
            #[cfg(feature = "lab-https")]
            WindowKind::Wifi => self.wifi.draw(fb, chrome.body, &mut native, active),
            WindowKind::Desk(tool) => {
                let app = &mut self.desks[tool.slot()];
                app.draw(fb, chrome.body, &mut native, active, &mut self.shell.windows[index]);
                if let Some(review) = &self.shell.windows[index].review {
                    native.hits.clear();
                    let h = super::mutations::HEIGHT;
                    let panel = Rect::new(chrome.body.x, chrome.body.y + chrome.body.h - h, chrome.body.w, h);
                    native.review(fb, panel, review);
                }
            }
            WindowKind::Wat => {
                if let Some(panel) = &self.wat { panel.draw(fb, chrome.body, &mut native); }
            }
            WindowKind::Reddit => self.reddit.draw(fb, chrome.body, &mut native, active),
            WindowKind::Gateway => self.draw_gateway_setup(fb, chrome.body, &mut native),
            WindowKind::Power(action) => {
                self.draw_power_dialog(fb, chrome.body, action, &mut native);
            }
            WindowKind::Surface(pid) => super::surface::paint(
                fb, pid, chrome.body,
                super::surface::ClientState {
                    native_canvas: win.native_canvas.is_some(),
                    teal: (controls.is_compact() && base == Win95Palette::default()).then_some(p.face),
                    focused: active && self.shell.menu.is_none(),
                    pointer: pointed.then_some(mouse),
                    press: self.shell.pressed
                        .filter(|(window, _, _)| *window == id && mouse.left)
                        .map(|(_, x, y)| (x, y)),
                    wheel: if active && self.shell.menu.is_none() { wheel } else { 0 },
                },
            ),
            WindowKind::Terminal => self.terminal.draw(fb, chrome.body, active && self.shell.menu.is_none(), controls),
            WindowKind::Monitor => {
                self.draw_console(fb, chrome.body, controls);
                fb.set_clip(None);
                let right_w = 88;
                let left = Rect::new(
                    status.x,
                    status.y,
                    (status.w - right_w - grip_space - 4).max(40),
                    status.h,
                );
                let right = Rect::new(left.x + left.w + 3, status.y, right_w, status.h);
                status_pane(fb, left, &self.shell.hud_status, style, &chrome_p);
                counter_pane(
                    fb,
                    right,
                    &format!("{} lines", self.shell.hud_lines.len()),
                    style,
                    &chrome_p,
                );
            }
            WindowKind::Run => {
                self.draw_prompt(fb, chrome.body, active, &mut native);
                if !controls.is_compact() {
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
                        } else if self.gateway_key.is_some() {
                            "Gateway paired"
                        } else if self.ai_linked {
                            "Bridge connected"
                        } else {
                            "Demo mode"
                        },
                        style,
                        &chrome_p,
                    );
                    status_pane(fb, right, "Press Enter", style, &chrome_p);
                }
            }
            WindowKind::ThemePreview => {
                let body = chrome.body;
                if let Some(preview) = self.shell.theme_preview.as_ref().filter(|p| p.id == id) {
                    dialog_icon(fb, body.x + 12, body.y + 12, IconKind::Theme, controls);
                    fb.draw_text_clipped(body.x + 54, body.y + 12, body.w - 66, &preview.definition.name, p.text, true);
                    fb.draw_text_clipped(body.x + 54, body.y + 30, body.w - 66, "Keep these desktop colors?", p.text, false);
                    native.preview_dialog(fb, body, 36);
                } else {
                    fb.draw_text_clipped(body.x + 12, body.y + 12, body.w - 24, pending_label!(controls.is_compact(), "Reading theme"), p.text, false);
                }
                fb.set_clip(None);
                status_pane(fb, status, if win.streaming { pending_label!(controls.is_compact(), "Streaming") } else { "Enter to keep  |  Esc to revert" }, style, &chrome_p);
            }
            WindowKind::SetupPreview => {
                let body = chrome.body;
                if let Some(preview) = self.shell.setup_preview.as_ref().filter(|p| p.window == id) {
                    dialog_icon(fb, body.x + 12, body.y + 12, IconKind::Theme, controls);
                    let x = body.x + 54;
                    let width = body.w - 66;
                    fb.draw_text_clipped(x, body.y + 10, width, &preview.setup.name, p.text, true);
                    fb.draw_text_clipped(x, body.y + 34, width, &format!("Theme  {}", preview.setup.theme.name), p.text, false);
                    fb.draw_text_clipped(x, body.y + 51, width, &preview.app_line, p.text, false);
                    if !preview.controls.is_empty() {
                        fb.draw_text_clipped(x + 12, body.y + 68, width - 12, &preview.controls, p.text, false);
                    }
                    fb.draw_text_clipped(x, body.y + 85, width, &format!("Taskbar  {}", preview.widget_line), p.text, false);
                    native.preview_dialog(fb, body, 31);
                } else {
                    fb.draw_text_clipped(body.x + 12, body.y + 12, body.w - 24, pending_label!(controls.is_compact(), "Reading setup"), p.text, false);
                }
                fb.set_clip(None);
                let label = if win.streaming { pending_label!(controls.is_compact(), "Streaming") } else { "Enter to keep  |  Esc to revert" };
                status_pane(fb, status, label, style, &chrome_p);
            }
            WindowKind::ControlPreview => {
                let body = chrome.body;
                if let Some((_, change)) = self.shell.control_preview.filter(|(window, _)| *window == id) {
                    let label = match change {
                        SystemChange::Timer(hz) => format!("Kernel timer: {} Hz to {hz} Hz", pic_pit::timer_hz()),
                        SystemChange::Cable(up) => {
                            let action = if up { "Connect" } else { "Disconnect" };
                            format!("{action} this VM's network cable")
                        }
                    };
                    dialog_icon(fb, body.x + 12, body.y + 12, IconKind::Computer, controls);
                    fb.draw_text_clipped(body.x + 54, body.y + 19, body.w - 66, &label, p.text, true);
                    native.preview_dialog(fb, body, 36);
                }
                fb.set_clip(None);
                let label = if win.streaming { pending_label!(controls.is_compact(), "Reading proposal") } else { "Enter to keep  |  Esc to revert" };
                status_pane(fb, status, label, style, &chrome_p);
            }
            WindowKind::OpenUi if win.widget_preview.is_some() => {
                let body = chrome.body;
                let pane = Rect::new(body.x + 12, body.y + 12, body.w - 24, 25);
                if controls.is_compact() {
                    controls.well(fb, pane, p.light);
                }
                status_pane(
                    fb,
                    pane,
                    win.widget_preview.as_deref().unwrap_or_default(),
                    style,
                    &p,
                );
                fb.set_clip(None);
                status_pane(fb, status, "Applies when the reply is complete", style, &chrome_p);
            }
            WindowKind::AppPreview if win.streaming => {
                let body = chrome.body;
                fb.draw_text_clipped(body.x + 12, body.y + 12, body.w - 24, pending_label!(controls.is_compact(), "Reading app"), p.text, false);
                fb.set_clip(None);
                status_pane(fb, status, pending_label!(controls.is_compact(), "Streaming"), style, &chrome_p);
            }
            WindowKind::OpenUi | WindowKind::AppPreview => {
                let streaming = win.streaming;
                let pinned = win.pinned_name.is_some();
                let preview = win.kind == WindowKind::AppPreview;
                let installed = win.installed_id.is_some();
                let watching = win.installed_id.as_deref() == Some(WATCH_ID);
                let stopwatch = win.installed_id.as_deref() == Some(STOPWATCH_ID);
                let linux_tool = win.installed_id.as_deref() == Some(LINUX_TOOL_ID);
                let is_system = win.pinned_name.as_deref() == Some(KERNEL_APP);
                let mut body = if controls.is_compact() {
                    Rect::new(chrome.body.x+12, chrome.body.y+12, chrome.body.w-24, chrome.body.h-24)
                } else { Rect::new(
                    chrome.body.x + 5,
                    chrome.body.y + 4,
                    chrome.body.w - 10,
                    chrome.body.h - 8,
                ) };
                let partial = win.stream_error.is_some();
                if let Some(error) = &win.stream_error {
                    body.h = (body.h - 22).max(0);
                    fb.draw_text_clipped(body.x, body.y + body.h + 3, body.w, error, p.err, false);
                }
                let reviewing = win.review.is_some();
                let discarded = matches!(win.outcome, super::mutations::Outcome::Discarded);
                if reviewing {
                    body.h = (body.h - super::mutations::HEIGHT).max(0);
                    fb.set_clip(Some(body));
                }
                let save = if !partial && !reviewing && !discarded && controls.is_compact() && !preview && !installed && !is_system && !streaming {
                    let y = body.y + body.h - compact::ACTION_HEIGHT;
                    let row = Rect::new(body.x, y, body.w, compact::ACTION_HEIGHT);
                    body.h = (body.h - compact::ACTION_HEIGHT - compact::ACTION_GAP).max(0);
                    Some(trailing_action(row))
                } else {
                    None
                };
                // A partial response is a read-only snapshot. Do not evaluate the
                // failed program again or offer to save its incomplete source.
                let result = if partial {
                    Ok(None)
                } else {
                    self.shell.windows[index].evaluate(&mut self.state).map(|r| r.root)
                };
                if let Ok(Some(root)) = &result {
                    let win = &self.shell.windows[index];
                    if win.fit_content && !streaming && win.restore_rect.is_none() {
                        let height = estimate_height(root, body.w, fb.text_face()) + win.rect.h - body.h + 4;
                        let minimum = if reviewing { super::mutations::MIN_HEIGHT } else { 96 };
                        let fitted = Rect::new(win.rect.x, win.rect.y, win.rect.w, height.max(minimum));
                        self.shell.windows[index].rect = if win.auto_place {
                            self.place_app(fitted)
                        } else {
                            self.fit_rect(fitted)
                        };
                        self.shell.windows[index].fit_content = false;
                    }
                }
                let root = if partial {
                    self.shell.windows[index].stream_root.as_ref()
                } else {
                    result.as_ref().ok().and_then(Option::as_ref)
                };
                if let Some(root) = root {
                    let mut ctx = RenderCtx {
                        fb,
                        controls,
                        input: native.input,
                        mouse_x: mouse.x,
                        mouse_y: mouse.y,
                        hits: &mut native.hits,
                        // Never resolve a Canvas by name in a failed preview,
                        // even if another program later replaces the module.
                        modules: (!partial).then_some(&mut self.state.modules),
                        active_tabs: &self.shell.active_tabs,
                        ticks: pic_pit::ticks() as u32,
                        window_id: id,
                        focused_text: self.shell.text_focus.as_ref()
                            .filter(|(window, _)| *window == id && active && self.shell.menu.is_none())
                            .map(|(_, name)| (name.as_str(), &self.shell.text_edit)),
                    };
                    render_node(&mut ctx, root, body);
                } else if let Err(error) = result {
                    fb.draw_text_clipped(body.x, body.y + 4, body.w, &format!("{error}"), p.text, false);
                } else {
                    fb.draw_text_clipped(
                        body.x,
                        body.y + 4,
                        body.w,
                        if reviewing { "Kernel changes only" } else { pending_label!(controls.is_compact(), "Building window") },
                        p.muted,
                        false,
                    );
                }
                if partial {
                    native.hits.clear();
                }
                let mut review_hint = None;
                if let Some(review) = &self.shell.windows[index].review {
                    // Only native review controls receive input while the tree is a preview.
                    native.hits.clear();
                    fb.set_clip(Some(chrome.body));
                    let panel = Rect::new(body.x, body.y + body.h + 4, body.w, super::mutations::HEIGHT - 4);
                    native.review(fb, panel, review);
                    review_hint = Some(if review.last_page() {
                        "Enter to approve  |  Esc to discard"
                    } else {
                        "Left / Right to review  |  Esc to discard"
                    });
                } else if let Some(button) = save {
                    native.button(fb, button, if pinned { "Saved" } else { "Save" }, "@save",
                        ButtonRole::Normal, (!pinned).then_some(HitKind::Pin));
                }
                fb.set_clip(None);
                if let Some(hint) = review_hint {
                    status_pane(fb, status, hint, style, &chrome_p);
                } else if discarded {
                    status_pane(fb, status, "Changes discarded", style, &chrome_p);
                } else if preview {
                    let revert = Rect::new(status.x + status.w - 66 - grip_space, status.y + (status.h - status_button_h) / 2, 62, status_button_h);
                    let keep = Rect::new(revert.x - 66, revert.y, revert.w, revert.h);
                    let left = Rect::new(status.x, status.y, keep.x - status.x - 4, status.h);
                    status_pane(fb, left, "Enter to keep  |  Esc to revert", style, &chrome_p);
                    native.preview(fb, keep, revert);
                } else if partial {
                    status_pane(fb, status, "Error: partial response", style, &chrome_p);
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
                        style,
                        &chrome_p,
                    );
                    counter_pane(fb, right, &format!("{} KB heap", used_kb), style, &chrome_p);
                } else if installed {
                    let pane = Rect::new(status.x, status.y, status.w - grip_space, status.h);
                    let label = if watching {
                        "Recording link changes"
                    } else if stopwatch {
                        "Native stopwatch"
                    } else if linux_tool {
                        "Runs locally in Ring 3"
                    } else {
                        "Settings saved on release"
                    };
                    status_pane(fb, pane, label, style, &chrome_p);
                } else {
                    let classic_button = Rect::new(
                        status.x + status.w - 64 - grip_space,
                        status.y + (status.h - status_button_h) / 2,
                        62,
                        status_button_h,
                    );
                    let text_width = if controls.is_compact() {
                        status.w - grip_space
                    } else {
                        (classic_button.x - status.x - 4).max(40)
                    };
                    let pane = Rect::new(status.x, status.y, text_width, status.h);
                    let notice = self.shell.windows[index].runtime.tool_notice();
                    let label = if let Some(notice) = notice.as_deref() {
                        notice
                    } else if streaming {
                        pending_label!(controls.is_compact(), "Streaming")
                    } else if pinned {
                        "Saved to desktop"
                    } else {
                        "Ready"
                    };
                    status_pane(fb, pane, label, style, &chrome_p);
                    if !controls.is_compact() {
                        controls.button(fb, classic_button, if pinned { "Saved" } else { "Save" }, ButtonRole::Normal,
                            crate::gfx::controls::ControlState { pressed: pinned, ..Default::default() });
                        if !pinned && !streaming {
                            native.add(fb, classic_button, "@save", HitKind::Pin);
                        }
                    }
                }
            }
        }
        fb.set_clip(None);
        if let Some(grip) = chrome.resize_grip {
            draw_resize_grip(fb, grip, style, &chrome_p);
        }
        WindowView { id, chrome, hits: native.hits }
    }

    pub(super) fn desktop_icons(&mut self, fb: &mut Framebuffer, mouse: MouseState, click: bool) {
        let mut entries = vec![
            (String::from(KERNEL_APP), String::from("System"), IconKind::Computer),
            ("run".into(), "Run".into(), IconKind::RunPrompt),
            ("openui".into(), "OpenUI".into(), IconKind::OpenUi),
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
        let compact = self.chrome_style == ChromeStyle::Compact;
        let p = self.chrome_style.palette(self.palette());
        let controls = ControlStyle::new(self.chrome_style,p);
        let ink = controls.legible(p.text,p.desktop);
        let pitch = if compact && entries.iter().all(|(_,t,_)| fb.text_width(t,false)<=94) { compact::SHORTCUT_PITCH } else { 76 };
        let rows = ((self.area.h - 12) / pitch).max(1);
        for (i, (name, label, icon)) in entries.into_iter().enumerate() {
            let x = 4 + i as i32 / rows * 100;
            let y = (if compact {12} else {10}) + i as i32 % rows * pitch;
            let cell = Rect::new(x,y-4,96,pitch);
            let over = cell.contains(mouse.x,mouse.y);
            if compact {
                icons::symbol_32(fb, x + 32, y, compact_app_icon(&label, icon), ink);
            } else {
                draw_icon_32(fb, x + 32, y, icon);
            }
            let mut remaining = label.as_str();
            for line in 0..2 {
                if remaining.is_empty() {
                    break;
                }
                let width = if self.chrome_style == ChromeStyle::Compact {
                    let fit = fb.text_face().fitting_prefix(remaining, 94, false);
                    if fit < remaining.len() {
                        remaining[..fit].rfind(' ').filter(|&n| n > 0).unwrap_or(fit)
                    } else {
                        fit
                    }
                } else {
                    let first = remaining.char_indices().nth(12).map_or(remaining.len(), |(i, _)| i);
                    if remaining.is_ascii() && remaining.len() > 12 {
                        remaining[..=first].rfind(' ').filter(|&n| n > 0).unwrap_or(first)
                    } else {
                        first
                    }
                };
                let (text, rest) = remaining.split_at(width);
                remaining = rest.trim_start();
                let tx = x + (96 - fb.text_width(text, false)) / 2;
                let ty = y + (if compact {36} else {35}) + line * CHAR_H;
                if compact && over {
                    fb.fill_rect(tx-1,ty,fb.text_width(text,false)+2,CHAR_H,
                        if mouse.left { controls.press() } else { controls.hover() });
                }
                if !compact {
                    fb.draw_text(tx + 1, ty + 1, text, 0, false);
                }
                fb.draw_text(tx, ty, text, if compact { ink } else { 0xFFFFFF }, false);
            }
            if click && if compact { over } else { Rect::new(x, y, 96, 68).contains(mouse.x, mouse.y) } {
                match i {
                    0 => self.open_app(KERNEL_APP),
                    1 => self.open_shell(WindowKind::Run),
                    2 => self.open_shell(WindowKind::Monitor),
                    _ => self.open_app(&name),
                }
            }
        }
    }

    fn draw_console(&self, fb: &mut Framebuffer, r: Rect, style: ControlStyle) {
        style.well(fb, r, if style.is_compact() { style.plot() } else { 0 });
        let (patch, driver, module, expr, window, normal) = if style.is_compact() {
            (style.bright(), style.palette.muted, style.bright(), style.bright(), style.palette.text, style.palette.muted)
        } else {
            (0xFFFF55, 0xFFAA55, 0x55FFFF, 0x55FF55, 0xAAAAFF, 0xC0C0C0)
        };
        let rows = ((r.h - 8) / CHAR_H).max(0) as usize;
        for (i, line) in self
            .shell.hud_lines
            .iter()
            .skip(self.shell.hud_lines.len().saturating_sub(rows))
            .enumerate()
        {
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

    fn draw_prompt(
        &self,
        fb: &mut Framebuffer,
        r: Rect,
        active: bool,
        controls: &mut NativeControls<'_>,
    ) {
        let style = controls.style;
        let p = style.palette;
        let pad = if style.is_compact() { compact::DIALOG_PAD } else { 10 };
        let x0 = r.x + pad;
        let w = r.w - pad * 2;
        let mut y = r.y + 8;
        if style.is_compact() {
            dialog_icon(fb, x0+2, r.y+16, IconKind::RunPrompt, style);
            fb.draw_text_clipped(x0+48, r.y+13, w-48, "What should kui build or change?", p.text, true);
            if self.shell.run_feedback.is_none() {
                fb.draw_text_clipped(x0+48,r.y+34,w-48,"Describe a tool or enter a command.",p.muted,false);
            }
        } else {
            draw_icon_32(fb, x0, y, IconKind::RunPrompt);
            fb.draw_text_clipped(x0 + 42, y + 8, w - 42,
                "Type what you want kui to build or change.", p.text, false);
        }
        y += 40;

        let input = if style.is_compact() {
            Rect::new(x0, r.y+60, w, 26)
        } else {
            fb.draw_text(x0, y + 5, "Open:", p.text, false);
            Rect::new(x0 + 48, y, w - 48, 25)
        };
        let mut state = controls.input.state(fb, input, "@input", false);
        let editing = active && self.shell.prompt_focused
            && (!style.is_compact() || self.shell.menu.is_none());
        state.focused |= editing;
        style.field(fb, input, state);
        let placeholder = self.shell.prompt_input.is_empty() && !editing;
        let shown = if placeholder {
            if style.is_compact() { "" } else { "e.g. a synth, a plasma shader, a clock" }
        } else {
            &self.shell.prompt_input
        };
        let caret_on = pic_pit::uptime_ms() / 400 % 2 == 0;
        let view = paint_field(
            fb, input, shown, if placeholder { p.muted } else { p.text },
            style.edit_colors(), editing.then_some(&self.shell.prompt_edit), caret_on,
        );
        controls.add(fb, input, "@input", HitKind::RunInput(view));
        let [submit, cancel] = if style.is_compact() {
            if let Some(feedback) = self.shell.run_feedback {
                let ty = r.y+34;
                let (icon, ink, feedback) = match feedback {
                    RunFeedback::Waiting(text) => (IconKind::Info, p.text, text),
                    RunFeedback::Error(text) => (IconKind::Error, p.err, text),
                };
                icons::symbol_16(fb, x0+48, ty, icon, ink);
                fb.draw_text_clipped(x0 + 68, ty, w - 68, feedback, ink, false);
            }
            let y = r.y + r.h - compact::ACTION_HEIGHT - 14;
            dialog_actions(Rect::new(x0, y, w, compact::ACTION_HEIGHT))
        } else {
            let cancel = Rect::new(x0 + w - 72, y + 35, 72, 24);
            [Rect::new(cancel.x - 78, cancel.y, 72, 24), cancel]
        };

        let quick_w = (submit.x - x0 - 12).max(0);
        let gap = if style.is_compact() { 4 } else { 5 };
        let each = ((quick_w - gap * 3) / 4).min(if style.is_compact() {83} else {i32::MAX});
        let demos = &DEMOS[..4];
        let quick_fit = if style.is_compact() {
            demos.iter().all(|(label, _, _)| fb.text_width(label, false) + 12 <= each)
        } else {
            each >= 48
        };
        if quick_fit {
            for (i, (label, _, _)) in demos.iter().enumerate() {
                let rect = Rect::new(x0 + i as i32 * (each + gap), submit.y, each, submit.h);
                controls.button(fb, rect, label, label, ButtonRole::Normal, Some(HitKind::RunExample(i)));
            }
        }
        let can_submit = !style.is_compact() || !self.shell.prompt_input.trim().is_empty();
        controls.button(fb, submit, if style.is_compact() { "Run" } else { "OK" }, "submit", ButtonRole::Primary, can_submit.then_some(HitKind::RunSubmit));
        controls.button(fb, cancel, "Cancel", "cancel", ButtonRole::Normal, Some(HitKind::Close));
    }

    pub(super) fn taskbar(&mut self, fb: &mut Framebuffer, m: MouseState, down: bool, up: bool) {
        let style = self.chrome_style;
        let compact = style == ChromeStyle::Compact;
        let p = style.palette(self.palette());
        let y = self.area.h;
        let row_y = y + 4;
        let row_h = style.task_height();
        fb.fill_rect(0, y, fb.width, style.taskbar_height(), p.face);
        let controls = ControlStyle::new(style,p);
        fb.fill_rect(0,y,fb.width,1,if compact {p.light} else {p.highlight});
        let start = if compact {
            fb.fill_rect(0,y+1,fb.width,1,p.highlight);
            fb.fill_rect(85,y+5,1,21,p.shadow);
            fb.fill_rect(86,y+5,1,21,p.highlight);
            Rect::new(4,row_y,76,row_h)
        } else { Rect::new(3,row_y,82,row_h) };
        let open = self.shell.menu.is_some();
        let over_start = start.contains(m.x, m.y);
        if down && compact {
            self.shell.pressed_start = over_start;
        }
        let held = compact && self.shell.pressed_start && m.left && over_start;
        style.draw_task_button(fb, start, &p, open && !compact, !m.left && over_start, held || (compact && open));
        let offset = i32::from(open || held);
        let start_y = start.y + (start.h - CHAR_H) / 2 + offset;
        if compact {
            icons::symbol_16(fb, start.x + 6 + offset, start_y, IconKind::KuiLogo, controls.bright());
        } else {
            draw_icon_16(fb, start.x + 6 + offset, start_y, IconKind::KuiLogo);
        }
        fb.draw_text(
            start.x + (if compact {31} else {29}) + offset,
            start_y,
            "Start",
            p.text,
            true,
        );

        // 6px end margins and gutters, three icons, a two-tone etched rule, and eight clock digits.
        let battery = battery::reading();
        let tray_width = (if compact {164} else {150}) + if battery.is_some() { 48 } else { 0 };
        let tray = Rect::new(fb.width - tray_width - if compact {4} else {3}, row_y, tray_width, row_h);
        let tab_x = if compact {92} else {start.x + start.w + 5};
        let watch_width = if self.state.installed_apps.get(WATCH_ID).is_some() {
            124.min((tray.x - tab_x - 96).max(0))
        } else {
            0
        };
        let widgets_end = tray.x - watch_width;
        let mut watch_clicked = false;
        if watch_width > 10 {
            let pane = Rect::new(widgets_end, row_y, watch_width - 4, row_h);
            style.draw_inset(fb, pane, &p);
            pane_label(fb, pane, &format!("Link: {}", self.state.watch_status()), &p);
            watch_clicked = down && self.shell.menu.is_none() && pane.contains(m.x, m.y);
        }
        let widgets = self.state.widgets.entries();
        let widget_space = (widgets_end - tab_x - 96).max(0);
        let shown = widgets.len().min((widget_space / 104) as usize);
        let widget_width = (widget_space / shown.max(1) as i32).min(184);
        let widget_x = widgets_end - shown as i32 * widget_width;
        for (i, widget) in widgets.iter().take(shown).enumerate() {
            let pane = Rect::new(widget_x + i as i32 * widget_width, row_y, widget_width - 4, row_h);
            style.draw_inset(fb, pane, &p);
            pane_label(fb, pane, &format!("{}: {}", widget.label(), widget.value), &p);
        }
        let mut ids: Vec<_> = self.shell.windows.iter().map(|w| w.id).collect();
        ids.sort_unstable();
        let active = self.active_id();
        let n = ids.len().max(1) as i64;
        let space = i64::from((widget_x-tab_x-3).max(0));
        let edge = |i: usize| if compact {
            ((i as i64 * space.min(n*154) + n/2)/n) as i32
        } else { (i as i64 * (space/n).min(156)) as i32 };
        for (i, id) in ids.into_iter().enumerate() {
            let r = Rect::new(tab_x+edge(i),row_y,(edge(i+1)-edge(i)-if compact {3} else {2}).max(0),row_h);
            if r.w == 0 {
                break;
            }
            let Some(win) = self.shell.windows.iter().find(|w| w.id == id) else {
                continue;
            };
            let selected = active == Some(id);
            let over = r.contains(m.x, m.y);
            let held = m.left && over && self.shell.pressed_task == Some(id);
            style.draw_task_button(fb, r, &p, selected, over && !m.left, held);
            if selected && !compact {
                for yy in (r.y + 3..r.y + r.h - 3).step_by(2) {
                    for xx in (r.x + 3 + (yy / 2 % 2)..r.x + r.w - 3).step_by(2) {
                        fb.put_pixel(xx, yy, p.light);
                    }
                }
            }
            let icon = window_icon(style, win);
            let shift = i32::from(compact && (selected || held));
            let icon_only = compact && r.w < 44;
            let mut label_x = r.x + 4;
            if r.w >= 34 || icon_only {
                let icon_x = if icon_only { r.x + (r.w - 16) / 2 } else { r.x + if compact {6} else {4} };
                let icon_y = r.y + (r.h - 16) / 2;
                if compact {
                    fb.set_clip(Some(r));
                    icons::symbol_16(fb, icon_x+shift, icon_y+shift, icon, controls.bright());
                    fb.set_clip(None);
                } else {
                    draw_icon_16(fb, icon_x, icon_y, icon);
                }
                label_x = r.x + if compact {27+shift} else {23};
            }
            if !icon_only {
                let label_y = if compact { r.y + (r.h - CHAR_H) / 2 + shift } else { r.y + 4 };
                fb.draw_text_clipped(
                    label_x,
                    label_y,
                    r.x + r.w - label_x - 4 - i32::from(selected),
                    &win.title,
                    if compact && win.minimized { p.muted } else { p.text },
                    selected,
                );
            }
            if down && over {
                self.shell.pressed_task = Some(id);
                self.shell.menu = None;
            } else if up && over && self.shell.pressed_task == Some(id) {
                if selected {
                    self.minimize(id);
                } else {
                    self.focus(id);
                }
                self.shell.menu = None;
            }
        }
        if up {
            self.shell.pressed_task = None;
        }
        self.draw_tray(fb, tray, m, down, battery, &p);
        if watch_clicked {
            self.open_installed_app(WATCH_ID);
        }
        if compact && up && core::mem::take(&mut self.shell.pressed_start) {
            if over_start {
                self.toggle_start_pointer();
            }
        } else if !compact && down && over_start {
            self.toggle_start();
        }
        if self.shell.menu.is_some() {
            self.draw_start_menu(fb, m, down && !over_start, up);
        }
    }

    fn draw_tray(
        &self,
        fb: &mut Framebuffer,
        tray: Rect,
        mouse: MouseState,
        click: bool,
        battery: Option<battery::Battery>,
        p: &Win95Palette,
    ) {
        let compact = self.chrome_style == ChromeStyle::Compact;
        self.chrome_style.draw_inset(fb, tray, p);
        let x = tray.x + if compact {8} else {6};
        let y = tray.y + (tray.h - 16) / 2;
        let speaker = Rect::new(x + 22, y, 16, 16);
        if click && speaker.contains(mouse.x, mouse.y) {
            let enabled = !pcspeaker::is_enabled();
            pcspeaker::set_enabled(enabled);
            if enabled {
                pcspeaker::play_tone(660, 80);
            }
        }
        let enabled = pcspeaker::is_enabled();
        let playing = pcspeaker::current_hz() > 0;
        let level = self.state.modules.len().min(4);
        // On radio desktops the tray follows the adopted lease. COM1's
        // bridge heartbeat is independent of Wi-Fi and Gateway pairing.
        let linked = if crate::net::adapter_name() == "Intel 8260" {
            let net = crate::net::stats();
            net.link_up && net.dhcp_bound
        } else {
            self.ai_linked
        };
        if self.chrome_style == ChromeStyle::Compact {
            let link = if linked { IconKind::LinkUp } else { IconKind::LinkDown };
            icons::symbol_16(fb, x, y, link, if linked { p.accent } else { p.muted });
            if speaker.contains(mouse.x, mouse.y) {
                let controls = ControlStyle::new(self.chrome_style, *p);
                controls.bevel(fb, Rect::new(speaker.x-3,y-2,22,20),
                    if mouse.left {Bevel::Shallow} else {Bevel::Lift},
                    if mouse.left { controls.press() } else { controls.hover() });
            }
            let sound = if enabled { IconKind::Speaker } else { IconKind::Muted };
            icons::symbol_16(fb, speaker.x, y, sound, if playing { p.accent } else { p.text });
            icons::symbol_16(fb, x + 44, y, IconKind::Activity, p.text);
            for i in 0..4 {
                fb.fill_rect(x+46+3*i,y+16,2,2,if i < level as i32 {ControlStyle::new(self.chrome_style,*p).bright()} else {p.shadow});
            }
        } else {
            icons::draw_tray_link(fb, x, y, linked);
            icons::draw_tray_speaker(fb, speaker.x, y, enabled, playing);
            icons::draw_tray_meter(fb, x + 44, y, level);
            fb.fill_rect(x + 67, y, 1, 16, p.highlight);
        }
        if compact {
            fb.fill_rect(tray.x+75,y,1,16,p.shadow);
            fb.fill_rect(tray.x+76,y,1,16,p.highlight);
        } else { fb.fill_rect(x + 66, y, 1, 16, p.shadow); }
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
        let clock = format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second);
        let clock_x = if compact { tray.x+tray.w-44-fb.text_width(&clock,false)/2 }
            else { text_x + 8 * CHAR_W - fb.text_width(&clock, false) };
        fb.draw_text(clock_x, text_y, &clock, p.text, false);
    }

}

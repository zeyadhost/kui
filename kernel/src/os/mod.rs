//! Desktop event loop, window lifecycle, and the line-framed /dev/ai0 connection.

mod control;
mod desktop;
mod desktop_store;
mod events;
mod installed_apps;
mod launcher;
mod system_windows;
mod setups;
mod state;

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::arch::pic_pit;
use crate::drivers::{
    pci::PciDevice,
    pcspeaker,
    ps2::{self, KeyEvent, MouseState},
    serial,
};
use crate::gfx::{
    icons::IconKind,
    win95::{draw_desktop, Win95Palette},
    Framebuffer, Rect,
};
use crate::mm::allocator;
use crate::ui::renderer::{HitKind, HitTarget};
use openui_core::apps::{starts_app_command, AppCommand, MAX_APP_SOURCE, STOPWATCH_ID, WATCH_ID};
use openui_core::desktop_setup::{DesktopSetup, MAX_SETUP_SOURCE};
use openui_core::system_change::SystemChange;
use openui_core::themes::{starts_theme_command, ThemeDefinition, MAX_THEME_SOURCE};
use openui_core::widgets::{starts_widget_command, WidgetCommand, MAX_WIDGET_SOURCE};
use openui_core::Value;

use desktop::WindowView;
use events::DesktopEvent;
use installed_apps::AppPreview;
use launcher::MenuState;
use setups::SetupPreview;
use state::{KernelState, OsWindow, WindowKind};

const TASKBAR_HEIGHT: i32 = 30;
const KERNEL_APP: &str = "system";
const MAX_SERIAL_LINE: usize = 4096;

fn is_system_app(name: &str) -> bool {
    matches!(name, KERNEL_APP | "events" | "linux-demo")
}

struct SliderDrag {
    id: usize,
    variable: String,
    min: f64,
    max: f64,
    x: i32,
    width: i32,
}

struct ThemePreview {
    id: usize,
    definition: ThemeDefinition,
    palette: Win95Palette,
}

enum ThemeChoice {
    Keep,
    Revert,
}

impl SliderDrag {
    fn value(&self, x: i32) -> Value {
        let fraction = (f64::from(x - self.x) / f64::from(self.width.max(1))).clamp(0.0, 1.0);
        Value::Num(self.min + fraction * (self.max - self.min))
    }
}

struct DesktopShell {
    windows: Vec<OsWindow>, // back to front
    next_id: usize,
    menu: Option<MenuState>,
    active_tabs: BTreeMap<String, String>,
    prompt_focused: bool,
    prompt_input: String,
    hud_lines: Vec<String>,
    hud_status: String,
    stream_target: Option<usize>,
    in_stream: bool,
    theme_preview: Option<ThemePreview>,
    setup_preview: Option<SetupPreview>,
    app_preview: Option<AppPreview>,
    control_preview: Option<(usize, SystemChange)>,
    power_error: Option<&'static str>,
    offline_workspace: bool,
    offline_window: Option<usize>,
    prev_left: bool,
    pressed: Option<(usize, i32, i32)>,
    dragging_win: Option<(usize, i32, i32)>,
    dragging_slider: Option<SliderDrag>,
}

pub struct KuiOs {
    state: KernelState,
    shell: DesktopShell,
    generation: u64,
    bridge_sync_pending: bool,
    host_request_id: u64,
    host_request: Option<(u64, bool, u64)>,
    area: Rect,
    pinned_icons: BTreeMap<String, IconKind>,
    ai_linked: bool,
    serial_present: bool,
    rx_line: Vec<u8>,
    rx_line_overflow: bool,
    widget_error: Option<String>,
    last_ping_tick: u64,
    last_rx_tick: u64,
    last_sample_tick: u64,
}

impl DesktopShell {
    fn new(mouse_down: bool) -> Self {
        Self {
            windows: Vec::new(),
            next_id: 1,
            menu: None,
            active_tabs: BTreeMap::new(),
            prompt_focused: false,
            prompt_input: String::new(),
            hud_lines: Vec::new(),
            hud_status: "Idle".into(),
            stream_target: None,
            in_stream: false,
            theme_preview: None,
            setup_preview: None,
            app_preview: None,
            control_preview: None,
            power_error: None,
            offline_workspace: false,
            offline_window: None,
            prev_left: mouse_down,
            pressed: None,
            dragging_win: None,
            dragging_slider: None,
        }
    }
}

impl KuiOs {
    pub fn new(
        pci_devices: Vec<PciDevice>,
        width: i32,
        height: i32,
        linux: Option<&'static [u8]>,
        ps2_ports: crate::drivers::ps2::Ports,
        serial_present: bool,
    ) -> Self {
        let mut os = Self {
            state: KernelState::new(pci_devices, linux, ps2_ports, serial_present),
            shell: DesktopShell::new(ps2::mouse_state().left),
            generation: 1,
            bridge_sync_pending: false,
            host_request_id: 0,
            host_request: None,
            area: Rect::new(0, 0, width, (height - TASKBAR_HEIGHT).max(1)),
            pinned_icons: BTreeMap::new(),
            ai_linked: false,
            serial_present,
            rx_line: Vec::new(),
            rx_line_overflow: false,
            widget_error: None,
            last_ping_tick: 0,
            last_rx_tick: 0,
            last_sample_tick: 0,
        };
        os.open_default_windows();
        crate::serial_println!("KUI_HELLO");
        os
    }

    fn open_default_windows(&mut self) {
        self.open_shell(WindowKind::Monitor);
        self.open_shell(WindowKind::Run);
        self.open_app(KERNEL_APP);
    }

    fn restart_shell(&mut self) {
        self.shell = DesktopShell::new(ps2::mouse_state().left);
        self.generation += 1;
        self.bridge_sync_pending = true;
        self.send_bridge_sync();
        self.open_default_windows();
        self.shell.hud_status = "Desktop restarted".into();
        self.state.events.push(DesktopEvent::ShellRestart(self.generation));
        self.state.log(format!("[SHELL] Restarted generation {} at {} ms ({} context switches)",
            self.generation, pic_pit::uptime_ms(), crate::task::context_switches()));
    }

    fn send_bridge_sync(&self) {
        crate::serial_println!("KUI_SYNC:{}", self.generation);
    }

    fn create_window(&mut self, kind: WindowKind, title: &str, rect: Rect) -> OsWindow {
        let id = self.shell.next_id;
        self.shell.next_id += 1;
        OsWindow::new(id, kind, title, self.fit_rect(rect))
    }

    fn fit_rect(&self, mut rect: Rect) -> Rect {
        rect.w = rect.w.min(self.area.w);
        rect.h = rect.h.min(self.area.h);
        rect.x = rect.x.clamp(0, self.area.w - rect.w);
        rect.y = rect.y.clamp(0, self.area.h - rect.h);
        rect
    }

    /// Keep the Run dialog accessible when there is room above it or to its right.
    fn place_app(&self, rect: Rect) -> Rect {
        let mut r = self.fit_rect(rect);
        if let Some(run) = self
            .shell.windows
            .iter()
            .find(|w| w.kind == WindowKind::Run && !w.minimized)
        {
            let dialog = run.rect;
            if r.intersect(dialog).is_some() {
                if r.h + 6 <= dialog.y {
                    r.y = dialog.y - r.h - 6;
                } else if r.w + 6 <= self.area.w - dialog.x - dialog.w {
                    r.x = dialog.x + dialog.w + 6;
                } else if r.h <= dialog.y {
                    r.y = 0;
                }
            }
        }
        r
    }

    fn launch(&mut self, title: &str, source: &str, rect: Rect, app: Option<&str>) {
        let mut win = self.create_window(WindowKind::OpenUi, title, rect);
        win.raw_source = source.into();
        win.pinned_name = app.map(String::from);
        win.parser.push_chunk(source);
        win.parser.finish();
        let result = win.evaluate(&mut self.state);
        win.read_window_spec(&result, self.area);
        win.rect = self.place_app(win.rect);
        win.fit_content = true;
        self.shell.windows.push(win);
        self.shell.prompt_focused = false;
    }

    fn open_shell(&mut self, kind: WindowKind) {
        if matches!(kind, WindowKind::Power(_)) {
            self.shell.power_error = None;
        }
        if let Some(id) = self.shell.windows.iter().find(|w| w.kind == kind).map(|w| w.id) {
            self.focus(id);
            return;
        }
        let (title, rect) = match kind {
            WindowKind::Run => ("Run", Rect::new(116, 434, 540, 174)),
            WindowKind::Monitor => (
                "OpenUI",
                Rect::new(self.area.w - 416, 24, 400, 290),
            ),
            WindowKind::About => ("About kui", self.center_window(512, 324)),
            WindowKind::Gateway => ("Gateway setup", self.center_window(544, 245)),
            WindowKind::Power(action) => (action.label(), self.center_window(416, 151)),
            _ => return,
        };
        let window = self.create_window(kind, title, rect);
        self.shell.windows.push(window);
        self.shell.prompt_focused = kind == WindowKind::Run;
    }

    fn center_window(&self, width: i32, height: i32) -> Rect {
        Rect::new(((self.area.w - width) / 2).max(0), ((self.area.h - height) / 2).max(0), width, height)
    }

    fn active_id(&self) -> Option<usize> {
        self.shell.windows
            .iter()
            .rev()
            .find(|w| !w.minimized)
            .map(|w| w.id)
    }

    fn focus(&mut self, id: usize) {
        if let Some(i) = self.shell.windows.iter().position(|w| w.id == id) {
            let mut win = self.shell.windows.remove(i);
            win.minimized = false;
            self.shell.prompt_focused = win.kind == WindowKind::Run;
            self.shell.windows.push(win);
        }
    }

    fn sync_focus(&mut self) {
        self.shell.prompt_focused = self
            .shell.windows
            .iter()
            .rev()
            .find(|w| !w.minimized)
            .is_some_and(|w| w.kind == WindowKind::Run);
    }

    fn minimize(&mut self, id: usize) {
        if let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) {
            win.minimized = true;
            self.sync_focus();
        }
    }

    fn maximize_or_restore(&mut self, id: usize) {
        if let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) {
            if let Some(normal) = win.restore_rect.take() {
                win.rect = normal;
            } else {
                win.restore_rect = Some(win.rect);
                win.rect = self.area;
            }
        }
    }

    fn close(&mut self, id: usize) {
        if self.shell.setup_preview.as_ref().is_some_and(|preview| preview.window == id) {
            self.shell.setup_preview = None;
            self.report_setup(Ok("Reverted setup preview".into()));
        }
        if self.shell.control_preview.is_some_and(|(window, _)| window == id) {
            self.shell.control_preview = None;
            self.report_control("Canceled system change".into());
        }
        if self.shell.app_preview.as_ref().is_some_and(|preview| preview.window == id) {
            self.shell.app_preview = None;
            self.report_app(Ok("Reverted app preview".into()));
        }
        if self.shell.theme_preview.as_ref().is_some_and(|preview| preview.id == id) {
            self.shell.theme_preview = None;
            self.report_theme(Ok("Reverted theme preview".into()));
        }
        self.shell.windows.retain(|w| w.id != id);
        let prefix = format!("w{}_", id);
        self.shell.active_tabs.retain(|key, _| !key.starts_with(&prefix));
        self.shell.dragging_win = None;
        self.shell.dragging_slider = None;
        self.shell.pressed = None;
        self.sync_focus();
    }

    fn pin_window(&mut self, id: usize, name: Option<String>) {
        let Some(w) = self.shell.windows.iter_mut().find(|w| w.id == id) else {
            return;
        };
        if w.streaming || w.kind != WindowKind::OpenUi {
            return;
        }
        let slug = name.unwrap_or_else(|| {
            w.title
                .to_ascii_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
                .collect()
        });
        if is_system_app(&slug) {
            self.report_app(Err("That name belongs to a built-in window".into()));
            return;
        }
        let path = format!("/apps/{}.oui", slug);
        self.state.vfs.insert(path.clone(), w.raw_source.clone());
        let icon = match desktop::app_icon(&w.title) {
            IconKind::App => desktop::app_icon(&slug),
            icon => icon,
        };
        self.pinned_icons.insert(slug.clone(), icon);
        w.pinned_name = Some(slug);
        self.state.log(format!("[VFS] Installed {}", path));
        pcspeaker::play_tone(880, 70);
    }

    fn open_app(&mut self, name: &str) {
        if self.state.installed_apps.get(name).is_some() {
            self.open_installed_app(name);
            return;
        }
        if let Some(id) = self
            .shell.windows
            .iter()
            .find(|w| w.pinned_name.as_deref() == Some(name))
            .map(|w| w.id)
        {
            self.focus(id);
        } else if let Some(source) = self.state.vfs.get(&format!("/apps/{}.oui", name)).cloned() {
            let rect = if name == KERNEL_APP {
                Rect::new(116, 24, 540, 390)
            } else {
                Rect::new(160, 56, 540, 220)
            };
            self.launch(name, &source, rect, Some(name));
        }
    }

    fn apps(&self) -> Vec<String> {
        self.state
            .vfs
            .keys()
            .filter_map(|s| Some(s.strip_prefix("/apps/")?.strip_suffix(".oui")?.into()))
            .filter(|name: &String| self.state.installed_apps.get(name).is_none())
            .chain(self.state.installed_apps.entries().iter().map(|app| app.id.clone()))
            .collect()
    }

    fn send_prompt(&mut self, prompt: &str) {
        let prompt = prompt.trim();
        if prompt == "/about" || prompt == "/gateway" {
            self.open_shell(if prompt == "/about" { WindowKind::About } else { WindowKind::Gateway });
            return;
        }
        if prompt == "/shell restart" {
            self.restart_shell();
            return;
        }
        if prompt.is_empty() || self.shell.stream_target.is_some() {
            return;
        }
        self.shell.prompt_input.clear();
        self.open_shell(WindowKind::Monitor);
        self.shell.hud_lines.clear();
        self.shell.hud_lines.push(format!("> {}", prompt));
        if self.local_app_command(prompt) {
            return;
        }
        if prompt == "/events" {
            self.open_app("events");
            return;
        }
        if prompt == "/setup undo" {
            self.choose_setup(ThemeChoice::Revert);
            let result = self.state.undo_setup();
            self.finish_setup(result);
            return;
        }
        if prompt == "/linux" {
            match self.state.run_linux() {
                Ok(()) => self.open_app("linux-demo"),
                Err(error) => self.report_app(Err(error.into())),
            }
            return;
        }
        if let Some(id) = prompt.strip_prefix("/widget undo ") {
            let result = self
                .state
                .widgets
                .undo_command(id.trim())
                .and_then(|command| self.state.apply_widget(command));
            self.report_widget(result);
            return;
        }
        if matches!(prompt, "/theme undo" | "/theme reset") {
            if let Some(preview) = &self.shell.theme_preview {
                self.close(preview.id);
            }
            let result = if prompt == "/theme undo" {
                self.state.undo_theme()
            } else {
                self.state.reset_theme()
            };
            self.report_theme(result);
            return;
        }
        let edit_id = if let Some(tail) = prompt.strip_prefix("/app edit ") {
            let id = tail.split_whitespace().next().unwrap_or_default();
            if self.state.installed_apps.get(id).is_none() {
                self.report_app(Err("App is not installed".into()));
                return;
            }
            Some(id)
        } else {
            None
        };
        if !self.serial_present {
            self.shell.hud_status = "No serial bridge on this machine".into();
            self.shell.hud_lines.push("Open Start > Gateway setup for connection details.".into());
            self.open_shell(WindowKind::Gateway);
            return;
        }
        if self.bridge_sync_pending {
            self.shell.hud_status = "Waiting for bridge after restart".into();
            self.send_bridge_sync();
            return;
        }
        self.shell.hud_status = "Waiting...".into();
        let mut win = self.create_window(
            WindowKind::OpenUi,
            "Loading...",
            Rect::new(160, 56, 540, 124),
        );
        win.streaming = true;
        win.edit_app = edit_id.map(String::from);
        win.expect_control = prompt.starts_with("/timer ") || prompt.starts_with("/cable ");
        win.expect_setup = prompt.starts_with("/setup ");
        self.shell.stream_target = Some(win.id);
        self.shell.windows.push(win);
        self.shell.prompt_focused = false;
        let widgets = self
            .state
            .widgets
            .entries()
            .iter()
            .map(|widget| format!("{}@{}", widget.id, widget.revision))
            .collect::<Vec<_>>();
        let palette = self.palette();
        let installed = self.state.installed_apps.entries().iter()
            .map(|app| format!("{}@{}", app.id, app.revision))
            .collect::<Vec<_>>();
        let edit_source = edit_id
            .and_then(|id| self.state.installed_apps.get(id))
            .and_then(|app| app.source().lines().map(str::trim).find(|line| starts_app_command(line)))
            .unwrap_or("");
        let ctx = format!(
            "drivers=[{}];modules=[{}];apps=[{}];widgets=[{}];widget_error=[{}];theme=[#{:06x},#{:06x},#{:06x},#{:06x}];installed=[{}];edit_source=[{}]",
            self.state.drivers.join(","),
            self.state
                .modules
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(","),
            self.state.vfs.keys().cloned().collect::<Vec<_>>().join(","),
            widgets.join(","),
            self.widget_error.as_deref().unwrap_or(""),
            palette.desktop, palette.face, palette.title_active_l, palette.text,
            installed.join(","), edit_source
        );
        crate::serial_println!(
            "KUI_PROMPT:{}|||{}",
            prompt.replace(['\r', '\n'], " "),
            ctx.replace(['\r', '\n'], " ")
        );
        self.state
            .log(format!("[AI] Sent prompt -> /dev/ai0: {}", prompt));
    }

    pub fn tick(&mut self) {
        let now = pic_pit::ticks();
        let hz = u64::from(pic_pit::timer_hz().max(1));
        if now.saturating_sub(self.last_ping_tick) >= 2 * hz {
            self.last_ping_tick = now;
            crate::serial_println!("KUI_PING");
            if self.bridge_sync_pending {
                self.send_bridge_sync();
            }
            if now.saturating_sub(self.last_rx_tick) > 8 * hz && !self.shell.in_stream {
                self.ai_linked = false;
            }
        }
        if now.saturating_sub(self.last_sample_tick) >= (hz / 4).max(1) {
            self.last_sample_tick = now;
            let (used, _) = allocator::heap_stats_kb();
            if self.state.heap_history.len() >= 24 {
                self.state.heap_history.remove(0);
            }
            self.state.heap_history.push(used as f64);
            self.state.refresh_widgets();
            self.state.sample_link_event();
            self.state.sample_network_watch();
            self.state.sample_linux();
            self.check_control_timeout();
        }
        self.poll_serial();
        self.state.poll_stopwatch_recovery();
        self.sync_offline_workspace();
        self.state.run_tasks(now);
        while let Some(key) = ps2::pop_key() {
            self.handle_key(key);
        }
    }

    fn poll_serial(&mut self) {
        for _ in 0..2048 {
            match serial::pop_byte() {
                None => break,
                Some(b'\r') => {}
                Some(b'\n') if self.rx_line_overflow => {
                    self.rx_line.clear();
                    self.rx_line_overflow = false;
                    if self.shell.in_stream {
                        self.shell.hud_status = "Error: OpenUI line is too long".into();
                    }
                }
                Some(b'\n') => {
                    let mut bytes = core::mem::take(&mut self.rx_line);
                    self.handle_serial_line(&String::from_utf8_lossy(&bytes));
                    bytes.clear();
                    self.rx_line = bytes;
                }
                Some(b) if self.rx_line.len() < MAX_SERIAL_LINE => self.rx_line.push(b),
                Some(_) => self.rx_line_overflow = true,
            }
        }
    }

    fn report_widget(&mut self, result: Result<String, String>) {
        self.shell.hud_status = match result {
            Ok(status) => {
                self.widget_error = None;
                status
            }
            Err(error) => {
                self.widget_error = Some(error.clone());
                format!("Error: {}", error)
            }
        };
        self.state.log(format!("[WIDGET] {}", self.shell.hud_status));
        self.shell.hud_lines.push(self.shell.hud_status.clone());
    }

    fn report_theme(&mut self, result: Result<String, String>) {
        self.shell.hud_status = result.unwrap_or_else(|error| format!("Error: {}", error));
        self.state.log(format!("[THEME] {}", self.shell.hud_status));
        self.shell.hud_lines.push(self.shell.hud_status.clone());
    }

    fn palette(&self) -> Win95Palette {
        if let Some(preview) = &self.shell.setup_preview {
            return preview.palette;
        }
        if let Some(preview) = &self.shell.theme_preview {
            return preview.palette;
        }
        self.state.offline_theme().map_or(self.state.theme, Win95Palette::from)
    }

    fn sync_offline_workspace(&mut self) {
        let theme = self.state.offline_theme();
        let active = theme.is_some();
        if self.shell.offline_workspace == active {
            return;
        }
        let theme_name = theme.map(|theme| theme.name.clone());
        self.shell.offline_workspace = active;
        self.state.events.push(DesktopEvent::OfflineWorkspace(active));
        if let Some(name) = theme_name {
            self.state.log(format!("Offline workspace: {}", name));
            let already_open = self.installed_window(WATCH_ID).is_some();
            self.open_installed_app(WATCH_ID);
            if !already_open {
                self.shell.offline_window = self.installed_window(WATCH_ID);
            }
        } else {
            if let Some(window) = self.shell.offline_window.take() {
                self.close(window);
            }
            self.state.log("Restored previous desktop".into());
        }
    }

    fn open_theme_preview(&mut self, id: usize, definition: ThemeDefinition) {
        self.choose_setup(ThemeChoice::Revert);
        if let Some(preview) = &self.shell.theme_preview {
            self.close(preview.id);
        }
        let rect = self.fit_rect(Rect::new(
            (self.area.w - 400) / 2,
            (self.area.h - 148) / 2,
            400,
            148,
        ));
        if let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) {
            win.rect = rect;
            win.restore_rect = None;
            win.streaming = false;
        }
        let palette = Win95Palette::from(&definition);
        self.report_theme(Ok(format!("Previewing {}", definition.name)));
        self.shell.theme_preview = Some(ThemePreview { id, definition, palette });
        self.focus(id);
    }

    fn choose_theme(&mut self, choice: ThemeChoice) {
        if let Some(preview) = self.shell.theme_preview.take() {
            let result = match choice {
                ThemeChoice::Keep => self.state.keep_theme(preview.definition),
                ThemeChoice::Revert => Ok("Reverted theme preview".into()),
            };
            self.report_theme(result);
            self.close(preview.id);
        }
    }

    fn handle_serial_line(&mut self, line: &str) {
        if let Some(result) = line.strip_prefix("KUI_HOST_RESULT:") {
            self.host_result(result);
            return;
        }
        if let Some(generation) = line.strip_prefix("KUI_SYNCED:") {
            if generation.parse() == Ok(self.generation) {
                self.bridge_sync_pending = false;
                self.ai_linked = true;
                self.last_rx_tick = pic_pit::ticks();
            }
            return;
        }
        if self.bridge_sync_pending && line != "KUI_PONG" {
            return;
        }
        match line {
            "KUI_PONG" => {}
            "KUI_BEGIN" => {
                // A fresh reply must not inherit a previously interrupted definition.
                if self.shell.in_stream || self.shell.hud_status.starts_with("Error") {
                    if let Some(id) = self.shell.stream_target.take() {
                        self.close(id);
                    }
                }
                self.shell.in_stream = true;
                self.shell.hud_status = "Streaming...".into();
                if self.shell.stream_target.is_none() {
                    let mut win = self.create_window(
                        WindowKind::OpenUi,
                        "Loading...",
                        Rect::new(160, 56, 540, 124),
                    );
                    win.streaming = true;
                    self.shell.stream_target = Some(win.id);
                    self.shell.windows.push(win);
                }
            }
            "KUI_END" => {
                self.shell.in_stream = false;
                if let Some(id) = self.shell.stream_target.take() {
                    if self.shell.hud_status.starts_with("Error") {
                        if self
                            .shell.windows
                            .iter()
                            .any(|w| w.id == id && w.widget_preview.is_some())
                        {
                            self.widget_error = Some(self.shell.hud_status.clone());
                        }
                        self.close(id);
                        return;
                    }
                    self.shell.hud_status = "Done".into();
                    if let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) {
                        if win.kind == WindowKind::SetupPreview || win.expect_setup {
                            let result = DesktopSetup::parse(&win.raw_source)
                                .and_then(|setup| self.preview_setup(id, setup));
                            if let Err(error) = result {
                                self.report_setup(Err(error));
                                self.close(id);
                            }
                            return;
                        }
                        if win.kind == WindowKind::ControlPreview || win.expect_control {
                            match SystemChange::parse(&win.raw_source) {
                                Ok(change) => self.preview_control(id, change),
                                Err(error) => {
                                    self.report_control(format!("Error: {error}"));
                                    self.close(id);
                                }
                            }
                            return;
                        }
                        if win.kind == WindowKind::AppPreview {
                            let result = AppCommand::parse(&win.raw_source).and_then(|command| {
                                if win.edit_app.as_deref().is_some_and(|id| command.id() != id) {
                                    Err("Reply changed the app ID".into())
                                } else {
                                    Ok(command)
                                }
                            })
                                .and_then(|command| self.preview_app(id, command));
                            if let Err(error) = result {
                                self.report_app(Err(error));
                                self.close(id);
                            }
                            return;
                        }
                        if win.kind == WindowKind::ThemePreview {
                            match ThemeDefinition::parse(&win.raw_source) {
                                Ok(theme) => self.open_theme_preview(id, theme),
                                Err(error) => {
                                    self.report_theme(Err(error));
                                    self.close(id);
                                }
                            }
                            return;
                        }
                        if win.widget_preview.is_some() {
                            let command = WidgetCommand::parse(&win.raw_source);
                            let result =
                                command.and_then(|command| self.state.apply_widget(command));
                            self.report_widget(result);
                            self.close(id);
                            return;
                        }
                        win.parser.finish();
                        win.streaming = false;
                        let result = win.evaluate(&mut self.state);
                        win.read_window_spec(&result, self.area);
                        win.fit_content = true;
                        if let Some(summary) = result.summary {
                            self.state.log(format!("[PATCH] {}", summary));
                        }
                        if result.root.is_none() {
                            self.close(id);
                        }
                    }
                }
            }
            _ if line.starts_with("KUI_ERR:") => {
                let message = &line["KUI_ERR:".len()..];
                self.shell.in_stream = false;
                self.shell.hud_status = format!("Error: {}", message);
                self.state.log(format!("[AI ERR] {}", message));
            }
            _ => {
                let Some(raw) = line
                    .strip_prefix("OUI:")
                    .filter(|_| self.shell.in_stream && !self.shell.hud_status.starts_with("Error"))
                else {
                    return;
                };
                let content = raw.trim();
                if content.is_empty() || content.starts_with("```") {
                    return;
                }
                if self.shell.hud_lines.len() >= 18 {
                    self.shell.hud_lines.remove(1);
                }
                self.shell.hud_lines.push(raw.to_string());
                if let Some(win) = self
                    .shell.windows
                    .iter_mut()
                    .find(|w| Some(w.id) == self.shell.stream_target)
                {
                    let first_statement = win.raw_source.is_empty();
                    if first_statement && (content.starts_with("//") || content.starts_with('#')) {
                        return;
                    }
                    if first_statement && win.edit_app.is_some() && !starts_app_command(raw) {
                        self.report_app(Err("An app edit requires a DesktopApp reply".into()));
                        return;
                    }
                    if first_statement && win.expect_control && !SystemChange::starts(raw) {
                        self.report_control("Error: Expected a SystemChange reply".into());
                        return;
                    }
                    if first_statement && win.expect_setup && !DesktopSetup::starts(raw) {
                        self.report_setup(Err("Expected a DesktopSetup reply".into()));
                        return;
                    }
                    if first_statement && starts_widget_command(raw) {
                        win.title = "Widget Preview".into();
                        win.widget_preview = Some("Reading widget definition...".into());
                    } else if first_statement && starts_theme_command(raw) {
                        win.kind = WindowKind::ThemePreview;
                        win.title = "Theme Preview".into();
                    } else if first_statement && starts_app_command(raw) {
                        win.kind = WindowKind::AppPreview;
                        win.title = "App Preview".into();
                    } else if first_statement && SystemChange::starts(raw) {
                        win.kind = WindowKind::ControlPreview;
                        win.title = "Review System Change".into();
                    } else if first_statement && DesktopSetup::starts(raw) {
                        win.kind = WindowKind::SetupPreview;
                        win.title = "Review Desktop Setup".into();
                    }
                    let start = win.raw_source.len();
                    let bounded = match win.kind {
                        WindowKind::AppPreview | WindowKind::ControlPreview => Some(MAX_APP_SOURCE),
                        WindowKind::ThemePreview => Some(MAX_THEME_SOURCE),
                        WindowKind::SetupPreview => Some(MAX_SETUP_SOURCE),
                        _ => None,
                    };
                    if let Some(limit) = bounded {
                        if start + raw.len() + 1 > limit {
                            self.shell.hud_status = "Error: Proposal is too long".into();
                        } else {
                            win.raw_source.push_str(raw);
                            win.raw_source.push('\n');
                        }
                        return;
                    }
                    if win.widget_preview.is_some() && start + raw.len() + 1 > MAX_WIDGET_SOURCE {
                        self.shell.hud_status = "Error: Widget definition is too long".into();
                        return;
                    }
                    win.raw_source.push_str(raw);
                    win.raw_source.push('\n');
                    if win.widget_preview.is_some() {
                        if let Ok(preview) = WidgetCommand::parse(&win.raw_source)
                            .and_then(|command| command.preview(&mut self.state))
                        {
                            win.widget_preview = Some(preview);
                        }
                    } else if !win.parser.push_chunk(&win.raw_source[start..]).is_empty() {
                        let result = win.evaluate(&mut self.state);
                        win.read_window_spec(&result, self.area);
                    }
                }
            }
        }
        self.ai_linked = true;
        self.last_rx_tick = pic_pit::ticks();
    }

    fn handle_key(&mut self, key: KeyEvent) {
        if self.menu_key(key) {
            return;
        }
        if let Some((id, _)) = self.active_power_window() {
            match key {
                KeyEvent::Escape => self.close(id),
                KeyEvent::Char('y' | 'Y') => self.confirm_power(),
                KeyEvent::Super => self.toggle_start(),
                _ => {}
            }
            return;
        }
        match key {
            KeyEvent::Super => self.toggle_start(),
            KeyEvent::F5 => self.restart_shell(),
            KeyEvent::F2 => {
                if let Some(id) = self
                    .shell.windows
                    .iter()
                    .find(|w| w.kind == WindowKind::Monitor && !w.minimized)
                    .map(|w| w.id)
                {
                    self.close(id);
                } else {
                    self.open_shell(WindowKind::Monitor);
                }
            }
            KeyEvent::Escape => {
                self.choose_setup(ThemeChoice::Revert);
                self.choose_control(ThemeChoice::Revert);
                self.choose_app(ThemeChoice::Revert);
                self.choose_theme(ThemeChoice::Revert);
                self.shell.prompt_focused = false;
                self.shell.menu = None;
            }
            KeyEvent::Char('/') | KeyEvent::Tab if !self.shell.prompt_focused => {
                self.open_shell(WindowKind::Run)
            }
            KeyEvent::Enter if self.shell.prompt_focused => self.send_prompt(&self.shell.prompt_input.clone()),
            KeyEvent::Enter if self.shell.setup_preview.as_ref().is_some_and(|p| self.active_id() == Some(p.window)) => {
                self.choose_setup(ThemeChoice::Keep);
            }
            KeyEvent::Enter if self.shell.control_preview.is_some_and(|(id, _)| self.active_id() == Some(id)) => {
                self.choose_control(ThemeChoice::Keep);
            }
            KeyEvent::Enter if self.shell.app_preview.as_ref().is_some_and(|p| self.active_id() == Some(p.window)) => {
                self.choose_app(ThemeChoice::Keep);
            }
            KeyEvent::Enter if self.shell.theme_preview.as_ref().is_some_and(|p| self.active_id() == Some(p.id)) => {
                self.choose_theme(ThemeChoice::Keep);
            }
            KeyEvent::Backspace if self.shell.prompt_focused => {
                self.shell.prompt_input.pop();
            }
            KeyEvent::Char(c) if self.shell.prompt_focused && self.shell.prompt_input.len() < 180 => {
                self.shell.prompt_input.push(c)
            }
            _ => {}
        }
    }

    fn drag(&mut self, m: MouseState) {
        if let Some((id, dx, dy)) = self.shell.dragging_win {
            if let Some(w) = self.shell.windows.iter_mut().find(|w| w.id == id) {
                w.rect.x = (m.x - dx).clamp(0, (self.area.w - w.rect.w).max(0));
                w.rect.y = (m.y - dy).clamp(0, (self.area.h - w.rect.h).max(0));
                w.auto_place = false;
            }
        }
        if let Some(slider) = &self.shell.dragging_slider {
            if let Some(w) = self.shell.windows.iter_mut().find(|w| w.id == slider.id) {
                w.runtime.set_var(&slider.variable, slider.value(m.x));
            }
        }
    }

    fn dispatch_widget(&mut self, id: usize, hit: HitKind, x: i32) {
        let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) else {
            return;
        };
        match hit {
            HitKind::Action(actions) => {
                let stopwatch = win.installed_id.as_deref() == Some(STOPWATCH_ID);
                let can_test_fault = stopwatch && win.kind == WindowKind::OpenUi;
                for action in
                    win.runtime
                        .run_actions(&actions, &win.parser.program, &mut self.state)
                {
                    let arg = action.args.first().map(Value::to_display_string);
                    match action.name.as_str() {
                        "ToAssistant" => {
                            if let Some(prompt) = arg {
                                self.send_prompt(&prompt);
                            }
                        }
                        "InstallApp" | "PinApp" => self.pin_window(id, arg),
                        "CloseWindow" => self.close(id),
                        "NativeStopwatch" if stopwatch => {
                            let command = action.args.first().map(Value::as_i64).unwrap_or_default();
                            if (1..=3).contains(&command) {
                                if let Err(error) = self.state.control_stopwatch(command as u8) {
                                    self.report_app(Err(error));
                                }
                            }
                        }
                        "TestStopwatchFault" if can_test_fault => {
                            if let Err(error) = self.state.test_stopwatch_fault() {
                                self.report_app(Err(error));
                            }
                        }
                        _ => {}
                    }
                }
                if self.shell.windows.iter().any(|win| win.id == id) {
                    self.save_app_settings(id);
                }
            }
            HitKind::ToggleVar(name, value) => win.runtime.set_var(&name, Value::Bool(value)),
            HitKind::SliderVar {
                var_name,
                min,
                max,
                track_x,
                track_w,
            } => {
                let slider = SliderDrag {
                    id,
                    variable: var_name,
                    min,
                    max,
                    x: track_x,
                    width: track_w,
                };
                win.runtime.set_var(&slider.variable, slider.value(x));
                self.shell.dragging_slider = Some(slider);
            }
            HitKind::TabSelect { tab_group, value } => {
                self.shell.active_tabs.insert(tab_group, value);
            }
        }
    }

    fn window_input(&mut self, view: WindowView, m: MouseState, down: bool, up: bool) {
        let WindowView {
            id,
            chrome,
            pin,
            hits,
            run_request,
            cancel_run,
            theme_choice,
            confirm_power,
        } = view;
        let over = |r: Rect| r.contains(m.x, m.y);
        if down {
            self.focus(id);
            if over(chrome.btn_min) {
                self.minimize(id);
                return;
            }
            if over(chrome.btn_max) {
                self.maximize_or_restore(id);
                return;
            }
            if over(chrome.btn_close) {
                self.close(id);
                return;
            }
            if pin.is_some_and(over) {
                self.pin_window(id, None);
                return;
            }
            if over(chrome.titlebar) {
                if let Some(w) = self.shell.windows.last().filter(|w| w.restore_rect.is_none()) {
                    self.shell.dragging_win = Some((id, m.x - w.rect.x, m.y - w.rect.y));
                }
                return;
            }
            if over(chrome.body) || over(chrome.statusbar) {
                self.shell.pressed = Some((id, m.x, m.y));
            }
        }
        if up {
            if confirm_power {
                self.confirm_power();
                return;
            }
            if let Some(choice) = theme_choice {
                if self.shell.setup_preview.as_ref().is_some_and(|p| p.window == id) {
                    self.choose_setup(choice);
                } else if self.shell.control_preview.is_some_and(|(window, _)| window == id) {
                    self.choose_control(choice);
                } else if self.shell.app_preview.as_ref().is_some_and(|preview| preview.window == id) {
                    self.choose_app(choice);
                } else {
                    self.choose_theme(choice);
                }
                return;
            }
            if cancel_run {
                self.close(id);
                return;
            }
            if let Some(request) = run_request {
                self.send_prompt(&request);
                return;
            }
        }
        for HitTarget { rect, kind } in hits.into_iter().rev() {
            if over(rect) {
                let activate = match &kind {
                    HitKind::Action(_) => {
                        up && self
                            .shell.pressed
                            .is_some_and(|(wid, x, y)| wid == id && rect.contains(x, y))
                    }
                    _ => down,
                };
                if activate {
                    self.dispatch_widget(id, kind, m.x);
                }
                break;
            }
        }
    }

    pub fn render_and_interact(&mut self, fb: &mut Framebuffer) {
        let mouse = ps2::mouse_state();
        let down = mouse.left && !self.shell.prev_left;
        let up = !mouse.left && self.shell.prev_left;
        self.shell.prev_left = mouse.left;
        if mouse.left || up {
            self.drag(mouse);
        }
        // Streaming Window statements can change dimensions between frames.
        if let Some(i) = self
            .shell.stream_target
            .and_then(|id| self.shell.windows.iter().position(|w| w.id == id))
        {
            let w = &self.shell.windows[i];
            if w.restore_rect.is_none() {
                self.shell.windows[i].rect = if w.auto_place {
                    self.place_app(w.rect)
                } else {
                    self.fit_rect(w.rect)
                };
            }
        }
        draw_desktop(fb, &self.palette());
        let target = self
            .shell.windows
            .iter()
            .rev()
            .find(|w| !w.minimized && w.rect.contains(mouse.x, mouse.y))
            .map(|w| w.id);
        let desktop_input = mouse.y < self.area.h && self.shell.menu.is_none();
        self.desktop_icons(fb, mouse, down && desktop_input && target.is_none());
        let active = self.active_id();
        let mut input = None;
        for i in 0..self.shell.windows.len() {
            if self.shell.windows[i].minimized {
                continue;
            }
            let id = self.shell.windows[i].id;
            let view = self.draw_window(
                fb,
                i,
                mouse,
                active == Some(id),
                desktop_input && target == Some(id),
            );
            if (down || up) && desktop_input && target == Some(id) {
                input = Some(view);
            }
        }
        if let Some(view) = input {
            self.window_input(view, mouse, down, up);
        }
        if up {
            if let Some(slider) = &self.shell.dragging_slider {
                self.save_app_settings(slider.id);
            }
            self.shell.pressed = None;
            self.shell.dragging_win = None;
            self.shell.dragging_slider = None;
        }
        self.taskbar(fb, mouse, down);
    }
}

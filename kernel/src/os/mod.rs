//! Desktop event loop, window lifecycle, and the line-framed /dev/ai0 connection.

// The Inter atlas includes U+2026. The Classic bitmap font only has ASCII.
macro_rules! pending_label {
    ($compact:expr, $label:literal) => {
        if $compact { concat!($label, "…") } else { concat!($label, "...") }
    };
}

mod control;
pub(crate) mod mutations;
mod desktop;
mod desktop_store;
mod events;
pub(crate) mod files;
mod installed_apps;
mod launcher;
mod keys;
mod reddit;
pub(crate) mod desk;
mod desk_snapshot;
mod desk_view;
mod messages;
pub(crate) mod system_inspector;
mod system_windows;
mod setups;
mod state;
mod vm_tasks;
#[cfg(feature = "lab-https")]
pub(crate) mod wifi;
mod terminal;
pub(crate) mod wat;
mod surface;

use crate::input::{KeyEvent, MouseState};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::arch::pic_pit;
use crate::task::sched::gateway;
use crate::drivers::{
    pci::PciDevice,
    pcspeaker,
    ps2,
    serial,
};
use crate::gfx::{
    controls::{compact, GATEWAY_MIN_HEIGHT},
    icons::IconKind,
    typography::TextFace,
    win95::{draw_desktop, CaptionButton, ChromeStyle, Win95Palette},
    Framebuffer, Rect,
};
use crate::mm::allocator;
use crate::ui::renderer::{HitKind, HitTarget};
use crate::ui::text_edit::{FieldView, TextEdit};
use openui_core::apps::{starts_app_command, AppCommand, LinuxMode, LINUX_TOOL_ID, MAX_APP_SOURCE, STOPWATCH_ID, WATCH_ID};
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
use state::{KernelState, NativeCanvas, OsWindow, WindowKind};
use system_inspector::Inspector;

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

struct TextDrag {
    id: usize,
    variable: Option<String>,
    view: FieldView,
    start_x: i32,
    extended: bool,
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

#[derive(Clone, Copy)]
enum RunFeedback {
    Waiting(&'static str),
    Error(&'static str),
}

struct DesktopShell {
    picker: files::Picker,
    inspector: Inspector,
    windows: Vec<OsWindow>, // back to front
    next_id: usize,
    menu: Option<MenuState>,
    active_tabs: BTreeMap<String, String>,
    prompt_focused: bool,
    prompt_input: String,
    run_feedback: Option<RunFeedback>,
    prompt_edit: TextEdit,
    text_edit: TextEdit,
    text_drag: Option<TextDrag>,
    text_focus: Option<(usize, String)>,
    control_focus: Option<(usize, String)>,
    control_hits: Option<(usize, Vec<HitTarget>)>,
    file_job: Option<(u32, Option<u32>)>,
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
    pressed_start: bool,
    pressed_task: Option<usize>,
    dragging_win: Option<(usize, i32, i32)>,
    resizing_win: Option<(usize, i32, i32)>,
    dragging_slider: Option<SliderDrag>,
}

pub struct KuiOs {
    keys: Option<keys::Popup>,
    reddit: reddit::Search,
    desks: [desk::Desk; 3],
    boot_console: crate::gfx::boot_console::BootConsole,
    terminal: terminal::Terminal,
    wat: Option<wat::Panel>,
    pub(crate) data: Result<&'static crate::drivers::data::Volume, &'static str>,
    file_request: u64,
    state: KernelState,
    transcript: messages::Transcript,
    shell: DesktopShell,
    chrome_style: ChromeStyle,
    generation: u64,
    bridge_sync_pending: bool,
    host_request_id: u64,
    host_request: Option<(u64, bool, u64)>,
    area: Rect,
    pinned_icons: BTreeMap<String, IconKind>,
    #[cfg(feature = "lab-https")]
    wifi: wifi::Panel,
    gateway_key: Option<String>,
    gateway_status: String,
    gateway_retry: String,
    gateway_stream: bool,
    gateway_stage: &'static str,
    gateway_saw_statement: bool,
    ai_linked: bool,
    rx_line: Vec<u8>,
    rx_line_overflow: bool,
    raw_target: Option<crate::task::sched::tty::surface::Id>,
    widget_error: Option<String>,
    last_ping_tick: u64,
    last_rx_tick: u64,
    last_sample_tick: u64,
}

impl DesktopShell {
    fn new(mouse_down: bool) -> Self {
        Self {
            picker: files::Picker::default(),
            inspector: Inspector::default(),
            windows: Vec::new(),
            next_id: 1,
            menu: None,
            active_tabs: BTreeMap::new(),
            prompt_focused: false,
            prompt_input: String::new(),
            run_feedback: None,
            prompt_edit: TextEdit::default(),
            text_edit: TextEdit::default(),
            text_drag: None,
            text_focus: None,
            control_focus: None,
            control_hits: None,
            file_job: None,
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
            pressed_start: false,
            pressed_task: None,
            dragging_win: None,
            resizing_win: None,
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
        linux_text: Option<&'static [u8]>,
        ps2_ports: crate::drivers::ps2::Ports,
        serial_present: bool,
        chrome_style: ChromeStyle,
        boot_console: crate::gfx::boot_console::BootConsole,
    ) -> Self {
        let mut os = Self {
            keys: None,
            reddit: reddit::Search::default(),
            desks: desk::windows(),
            boot_console,
            terminal: terminal::Terminal::new(),
            wat: None,
            data: crate::drivers::data::mount(&pci_devices),
            file_request: 0,
            state: KernelState::new(pci_devices, linux, linux_text, ps2_ports, serial_present),
            transcript: messages::Transcript::default(),
            shell: DesktopShell::new(ps2::mouse_state().left),
            chrome_style,
            generation: 1,
            bridge_sync_pending: false,
            host_request_id: 0,
            host_request: None,
            area: Rect::new(0, 0, width, (height - chrome_style.taskbar_height()).max(1)),
            pinned_icons: BTreeMap::new(),
            #[cfg(feature = "lab-https")]
            wifi: wifi::Panel::new(),
            gateway_key: None,
            gateway_status: String::new(),
            gateway_retry: String::new(),
            gateway_stream: false,
            gateway_stage: "startup",
            gateway_saw_statement: false,
            ai_linked: false,
            rx_line: Vec::new(),
            rx_line_overflow: false,
            raw_target: None,
            widget_error: None,
            last_ping_tick: 0,
            last_rx_tick: 0,
            last_sample_tick: 0,
        };
        if crate::home::with(|fs| fs.stat("/home/.kui-gateway/vault", 0)).is_ok() {
            os.gateway_key = Some("pending verification".into());
            os.gateway_setup("status");
        }
        os.open_default_windows();
        #[cfg(feature = "lab-https")]
        if crate::iwl8260::desktop::panel_boot() && crate::iwl8260::desktop::available() {
            os.open_shell(WindowKind::Wifi);
        }
        #[cfg(feature = "lab-https")]
        if crate::monid::enabled() { os.monid_receipt(); }
        crate::serial_println!("KUI_HELLO");
        os
    }

    fn open_default_windows(&mut self) {
        self.open_shell(WindowKind::Monitor);
        self.open_shell(WindowKind::Run);
        self.open_app(KERNEL_APP);
    }

    fn restart_shell(&mut self) {
        if let Some(id) = self.transcript.current { self.save_message(id, false); }
        self.transcript = messages::Transcript::default();
        gateway::cancel_setup();
        #[cfg(feature = "lab-https")]
        self.wifi.dismiss();
        self.wat = None;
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
        if app.is_some_and(is_system_app) {
            win.runtime = openui_core::Runtime::sampled();
        }
        win.raw_source = source.into();
        win.pinned_name = app.map(String::from);
        let result = match win.parser.push_chunk(source)
            .and_then(|_| win.parser.finish())
            .and_then(|_| win.evaluate(&mut self.state))
        {
            Ok(result) => result,
            Err(error) => return self.openui_error(error),
        };
        win.read_window_spec(&result, self.area);
        win.rect = self.place_app(win.rect);
        win.fit_content = true;
        self.shell.windows.push(win);
        self.shell.prompt_focused = false;
    }

    #[cfg(feature = "wifi-probe")]
    pub(crate) fn gateway_greeting(&mut self, text: &str) {
        let source = format!(r#"root = Text("{text}")"#);
        self.launch("Gateway reply", &source, self.center_window(540, 180), None);
    }

    #[cfg(feature = "wifi-probe")]
    pub(crate) fn gateway_rendered(&mut self) {
        let line = "gateway: first statement rendered, done";
        crate::serial_println!("{}", line);
        self.boot_console.record(line.into());
    }

    fn gateway_setup(&mut self, command: &str) {
        if gateway::busy() { return; }
        self.gateway_retry.clear();
        self.gateway_status = if gateway::launch(command, Vec::new()) {
            "Checking Gateway…"
        } else {
            "Could not start /bin/gateway"
        }.into();
    }

    fn open_shell(&mut self, kind: WindowKind) {
        if kind == WindowKind::Gateway {
            self.gateway_setup(if self.gateway_key.is_some() { "status" } else { "pair" });
        }
        if matches!(kind, WindowKind::Power(_)) {
            self.shell.power_error = None;
        }
        if let Some(id) = self.shell.windows.iter().find(|w| w.kind == kind).map(|w| w.id) {
            self.focus(id);
            return;
        }
        let initial = || compact::initial_windows(
            self.area.h, system_inspector::WINDOW_WIDTH,
            system_inspector::WINDOW_HEIGHT, system_inspector::MIN_HEIGHT,
        );
        let (title, rect) = match kind {
            WindowKind::Files => {
                self.shell.picker = files::Picker::default();
                ("Open with a viewer", self.center_window(536, 320))
            }
            WindowKind::Viewer(id) => {
                self.open_viewer(id);
                return;
            }
            WindowKind::Run if self.chrome_style == ChromeStyle::Compact => ("Run", initial().1),
            WindowKind::Run => ("Run", Rect::new(116, 434, 540, 174)),
            WindowKind::System => {
                self.shell.inspector = Inspector::default();
                ("System", initial().0)
            }
            WindowKind::Wat => ("Wat  /  Terminal", self.center_window(660, 420)),
            WindowKind::Terminal => { self.terminal.start(); ("Terminal", self.center_window(684, 420)) },
            WindowKind::Monitor => (
                "OpenUI",
                Rect::new(self.area.w - 416, 24, 400, 290),
            ),
            WindowKind::About => ("About kui", self.center_window(512, 324)),
            #[cfg(feature = "lab-https")]
            WindowKind::Wifi => {
                self.wifi.open();
                ("Wi-Fi", self.center_window(wifi::WIDTH, wifi::HEIGHT))
            }
            WindowKind::Desk(tool) => (tool.title(), self.center_window(720, 510)),
            WindowKind::Reddit => ("Reddit search  -  Monid", self.center_window(720, 488)),
            WindowKind::Gateway => ("Gateway setup", self.center_window(544, 245)),
            WindowKind::Power(action) => (action.label(), self.center_window(416, 151)),
            _ => return,
        };
        let mut window = self.create_window(kind, title, rect);
        if let WindowKind::Desk(tool) = kind {
            window.runtime = openui_core::Runtime::sampled();
            if let Err(error) = window.parser.push_chunk(desk_view::program(tool)).and_then(|_| window.parser.finish()) {
                return self.openui_error(error);
            }
        }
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
            if self.shell.prompt_focused {
                self.shell.control_focus = None;
            }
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
        if self.shell.prompt_focused {
            self.shell.control_focus = None;
        }
    }

    fn minimize(&mut self, id: usize) {
        if let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) {
            win.minimized = true;
            if self.shell.text_focus.as_ref().is_some_and(|(window, _)| *window == id) {
                self.shell.text_focus = None;
            }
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
        if self.shell.windows.iter().any(|w| w.id == id && w.kind == WindowKind::Wat)
            && !self.wat.as_ref().is_some_and(|p| p.running)
        {
            self.wat = None;
        }
        #[cfg(feature = "lab-https")]
        if self.shell.windows.iter().any(|w| w.id == id && w.kind == WindowKind::Wifi) {
            self.wifi.dismiss();
        }
        if let Some(hit) = self.shell.windows.iter().find(|w| w.id == id)
            .and_then(|w| w.review.as_ref()).map(|review| review.hit(mutations::Choice::Discard))
        {
            self.dispatch_widget(id, hit, 0);
        }
        if self.shell.windows.iter().any(|w| w.id == id && w.kind == WindowKind::Gateway) {
            gateway::cancel_setup();
        }
        self.save_message(id, false);
        if self.transcript.current == Some(id) { self.transcript.current = None; }
        if let Some(WindowKind::Surface(pid))=self.shell.windows.iter().find(|w|w.id==id).map(|w|w.kind){
            crate::task::sched::tty::surface::close(pid);
        }
        if self.shell.windows.iter().any(|w| w.id == id && w.kind == WindowKind::Terminal) {
            self.terminal.shutdown();
            if let Some(panel) = self.shell.windows.iter().find(|w| w.kind == WindowKind::Wat).map(|w| w.id) {
                self.close(panel);
            }
        }
        if self.chrome_style == ChromeStyle::Compact
            && self.shell.windows.iter().any(|w| w.id == id && w.kind == WindowKind::Run)
        {
            self.shell.prompt_input.clear();
            self.shell.prompt_edit.reset(0);
            self.shell.run_feedback = None;
        }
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
        if self.shell.text_focus.as_ref().is_some_and(|(window, _)| *window == id) {
            self.shell.text_focus = None;
        }
        let prefix = format!("w{}_", id);
        self.shell.active_tabs.retain(|key, _| !key.starts_with(&prefix));
        self.shell.dragging_win = None;
        self.shell.resizing_win = None;
        self.shell.dragging_slider = None;
        self.shell.pressed = None;
        self.sync_focus();
    }

    fn pin_window(&mut self, id: usize, name: Option<String>) {
        let Some(w) = self.shell.windows.iter_mut().find(|w| w.id == id) else {
            return;
        };
        if w.streaming || w.stream_error.is_some() || w.review.is_some() || matches!(w.outcome, mutations::Outcome::Discarded) || w.kind != WindowKind::OpenUi {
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
        if name == "openui3d" {
            self.open_shell(WindowKind::Terminal);
            self.terminal.type_text("openui3d\n");
            return;
        }
        if self.chrome_style == ChromeStyle::Compact && name == KERNEL_APP {
            self.open_shell(WindowKind::System);
            return;
        }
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
        let mut apps: Vec<String> = self
            .state
            .vfs
            .keys()
            .filter_map(|s| Some(s.strip_prefix("/apps/")?.strip_suffix(".oui")?.into()))
            .filter(|name: &String| self.state.installed_apps.get(name).is_none())
            .chain(self.state.installed_apps.entries().iter().map(|app| app.id.clone()))
            .collect();
        if !apps.iter().any(|name| name == "openui3d") {
            apps.push("openui3d".into());
        }
        apps
    }

    fn active_compact_run(&self) -> Option<usize> {
        let id = self.active_id()?;
        (self.chrome_style == ChromeStyle::Compact
            && self.shell.windows.iter().any(|w| w.id == id && w.kind == WindowKind::Run))
            .then_some(id)
    }

    fn show_run_feedback(&mut self, id: usize, prompt: &str, message: RunFeedback) {
        self.shell.prompt_input = prompt.into();
        self.shell.prompt_edit.reset(prompt.len());
        self.shell.run_feedback = Some(message);
        self.focus(id);
    }

    // Only a submission from the native Run field can grant file access.
    // OpenUI ToAssistant actions enter send_prompt directly.
    fn submit_run(&mut self) {
        let prompt = self.shell.prompt_input.clone();
        if let Some(tool) = desk::command(prompt.trim()) {
            self.shell.prompt_input.clear();
            self.shell.prompt_edit.reset(0);
            self.shell.run_feedback = None;
            self.desks[tool.slot()].answers_focused = false;
            self.open_shell(WindowKind::Desk(tool));
            return;
        }
        if prompt.trim() == "/reddit" {
            self.shell.prompt_input.clear();
            self.shell.prompt_edit.reset(0);
            self.shell.run_feedback = None;
            self.open_shell(WindowKind::Reddit);
            return;
        }
        if prompt.trim() == "/keys" {
            self.shell.prompt_input.clear();
            self.shell.prompt_edit.reset(0);
            self.shell.run_feedback = None;
            self.shell.pressed = None;
            self.keys = Some(keys::Popup::new());
            return;
        }
        if prompt.trim() == "/resume" {
            if let Err(error) = self.resume_message() {
                self.shell.run_feedback = Some(RunFeedback::Error(error));
            }
            return;
        }
        let Some(path) = prompt.trim().strip_prefix("/linux ").map(str::trim)
            .filter(|arg| arg.starts_with('/')) else {
            self.send_prompt(&prompt);
            return;
        };
        if self.shell.stream_target.is_some() {
            self.shell.run_feedback = Some(RunFeedback::Waiting("Wait for the current request to finish."));
            return;
        }
        let (path, filter) = path.split_once('|')
            .map_or((path, None), |(name, mode)| (name.trim(), Some(mode.trim())));
        let result = self.data.and_then(|d| d.grant(path))
            .and_then(|file| self.state.run_linux_file(path, file, filter));
        self.open_shell(WindowKind::Monitor);
        self.shell.hud_lines.clear();
        self.shell.hud_lines.push(format!("> {}", prompt.trim()));
        match result {
            Ok((pid, source)) => {
                self.shell.prompt_input.clear();
                self.shell.prompt_edit.reset(0);
                self.shell.run_feedback = None;
                self.shell.file_job = Some((pid, source));
                self.shell.hud_status = format!("PID {pid}  Read only");
            }
            Err(error) => {
                self.shell.hud_lines.push(error.into());
                self.shell.hud_status = "Could not open file".into();
                self.shell.run_feedback = Some(RunFeedback::Error(error));
            }
        }
    }

    fn poll_file_program(&mut self) {
        let Some((pid, source)) = self.shell.file_job else { return };
        let Some(result) = crate::task::linux_snapshot("linux-file")
            .filter(|r| r.pid == pid && r.state == "exited") else { return };
        if let Some(writer) = source {
            let Some(reader) = crate::task::linux_snapshot("linux-cat")
                .filter(|r| r.pid == writer && r.state == "exited") else { return };
            if reader.exit != Some(0) {
                self.shell.file_job = None;
                self.shell.hud_status = format!("PID {writer}  File reader failed");
                return;
            }
            self.shell.hud_lines.push(format!("PID {writer} stdout -> PID {pid} stdin"));
        }
        self.shell.file_job = None;
        for line in result.output.lines() {
            let mut chars = line.chars().peekable();
            while chars.peek().is_some() {
                self.shell.hud_lines.push(chars.by_ref().take(46).collect());
            }
        }
        self.shell.hud_status = match (result.fault, result.exit) {
            (Some(vector), _) => format!("PID {pid}  Fault {vector}"),
            (_, Some(code)) => format!("PID {pid}  Exit {code}"),
            _ => format!("PID {pid}  Stopped"),
        };
    }

    #[cfg(feature = "lab-https")]
    fn monid_receipt(&mut self) {
        let receipt = crate::monid::receipt();
        let rect = self.center_window(504, 324);
        self.launch("Monid", &receipt.surface(), rect, None);
    }

    fn send_prompt(&mut self, prompt: &str) {
        let prompt = prompt.trim();
        let run = self.active_compact_run();
        if run.is_some() {
            self.shell.run_feedback = None;
        }
        if prompt.strip_prefix("/linux ").is_some_and(|s| s.trim().starts_with('/')) {
            return;
        }
        #[cfg(feature = "lab-https")]
        if prompt == "/monid" {
            self.monid_receipt();
            return;
        }
        if prompt == "/about" || prompt == "/gateway" {
            self.open_shell(if prompt == "/about" { WindowKind::About } else { WindowKind::Gateway });
            return;
        }
        if prompt == "/shell restart" {
            self.restart_shell();
            return;
        }
        if prompt.is_empty() {
            return;
        }
        if self.shell.stream_target.is_some() {
            if run.is_some() {
                self.shell.run_feedback = Some(RunFeedback::Waiting("Wait for the current request to finish."));
            }
            return;
        }
        self.shell.prompt_input.clear();
        self.shell.prompt_edit.reset(0);
        self.open_shell(WindowKind::Monitor);
        self.shell.hud_lines.clear();
        self.shell.file_job = None;
        self.shell.hud_lines.push(format!("> {}", prompt));
        if self.local_app_command(prompt) {
            return;
        }
        if prompt == "/pulse" {
            self.launch("Pulse", include_str!("../../../bridge/examples/pulse.oui"),
                self.center_window(524, 360), None);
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
        // A paired guest never forwards its prompt to COM1. A live bridge
        // still handles unpaired QEMU sessions, including its richer demos.
        let nebius = self.gateway_key.is_none() && crate::home::with(|fs| {
            Ok(fs.status() == "persistent" && fs.provider_key(crate::home::Provider::Nebius)?.is_some())
        }).unwrap_or(true); // Never redirect a damaged credential to COM1.
        let local = nebius || self.gateway_key.is_some() || !self.ai_linked;
        if gateway::busy() {
            if let Some(id) = run {
                self.show_run_feedback(id, prompt, RunFeedback::Waiting("Gateway is busy."));
            }
            return;
        }
        if !local && self.bridge_sync_pending {
            self.shell.hud_status = "Waiting for bridge after restart".into();
            self.send_bridge_sync();
            if let Some(run) = run {
                self.show_run_feedback(run, prompt, RunFeedback::Waiting("Waiting for the bridge to reconnect."));
            }
            return;
        }
        self.shell.hud_status = pending_label!(self.chrome_style == ChromeStyle::Compact, "Waiting").into();
        let mut win = self.create_window(
            WindowKind::OpenUi,
            pending_label!(self.chrome_style == ChromeStyle::Compact, "Loading"),
            Rect::new(160, 56, 540, 124),
        );
        win.begin_stream();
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
        if local {
            let input = format!("{}\n{}", prompt.replace(['\r', '\n'], " "), ctx);
            self.gateway_stream = gateway::launch(if nebius { "nebius" } else { "desktop" }, input.into_bytes());
            if self.gateway_stream {
                self.gateway_stage = "startup";
                self.gateway_saw_statement = false;
                self.gateway_trace("started");
            } else {
                self.gateway_trace("launch failed");
                self.handle_ai_line("KUI_ERR:Could not start Gateway");
                self.handle_ai_line("KUI_END");
            }
            return;
        }
        crate::serial_println!(
            "KUI_PROMPT:{}|||{}",
            prompt.replace(['\r', '\n'], " "),
            ctx.replace(['\r', '\n'], " ")
        );
        self.state
            .log(format!("[AI] Sent prompt -> /dev/ai0: {}", prompt));
    }

    pub fn tick(&mut self) {
        self.reddit.poll();
        for desk in &mut self.desks { desk.poll(); }
        #[cfg(feature = "lab-https")]
        if crate::wifi_desktop() {
            let active = self.wifi_active() && self.shell.menu.is_none() && !self.boot_console.visible();
            self.wifi.poll(self.state.pci_devices(), active, &mut self.boot_console);
        }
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
            self.poll_messages(pic_pit::uptime_ms());
            self.state.record_heap_sample(used);
            self.state.refresh_widgets();
            self.state.sample_link_event();
            self.state.sample_network_watch();
            self.state.sample_linux();
            self.poll_file_program();
            self.check_control_timeout();
        }
        self.poll_gateway();
        self.poll_serial();
        if self.terminal.poll(self.data) || self.terminal.replay(self.data) {
            if let Some(w) = self.shell.windows.iter().find(|w| w.kind == WindowKind::Terminal) {
                self.close(w.id);
            }
        }
        self.poll_wat();
        self.sync_surfaces();
        self.state.poll_stopwatch_recovery();
        self.sync_offline_workspace();
        self.state.run_tasks(now);
        self.route_raw_input();
        while let Some((key, modifiers)) = ps2::pop_key_with_modifiers() {
            self.handle_key(key, modifiers);
        }
    }

    // Only fixed lifecycle labels and numeric outcomes enter F1 and serial.
    // STATUS, KEY, prompts, provider data and arbitrary error text stay private.
    fn gateway_trace(&mut self, label: &str) {
        let net = crate::net::stats();
        let state = if !net.link_up { "down" } else if net.dhcp_bound { "bound" } else { "no lease" };
        let line = format!("gateway: {label} [{} {state}]", crate::net::gateway_interface());
        crate::serial_println!("{line}");
        self.boot_console.record(line);
    }

    fn poll_gateway(&mut self) {
        let (frames, exit, fault_detail) = gateway::take();
        for line in frames {
            if let Some(stage) = line.strip_prefix("STAGE:") {
                self.gateway_stage = match stage {
                    "pairing" => "pairing",
                    "credentials" => "credentials",
                    "input" => "input",
                    "DNS/TCP" => "DNS/TCP",
                    "TLS" => "TLS",
                    "connected" => "connected, POST sent",
                    "DNS" => "DNS",
                    "TCP" => "TCP",
                    "reply timeout" => "reply timeout",
                    "closing" => "closing",
                    "wiping" => "wiping",
                    "finish" => "finish",
                    "error" => "error",
                    "end" => "end",
                    _ => continue,
                };
                self.gateway_trace(self.gateway_stage);
            } else if let Some(value) = line.strip_prefix("HTTP:") {
                if let Ok(code @ 100..=599) = value.parse::<u16>() {
                    self.gateway_trace(&format!("HTTP {code}"));
                }
            } else if let Some(text) = line.strip_prefix("RETRY:") {
                self.gateway_retry = text.into();
            } else if let Some(text) = line.strip_prefix("STATUS:") {
                self.gateway_retry.clear();
                self.gateway_status = text.into();
            } else if let Some(fp) = line.strip_prefix("KEY:") {
                self.gateway_retry.clear();
                self.gateway_trace("paired");
                self.gateway_key = Some(fp.into());
                self.gateway_status = "Paired with OpenUI Gateway".into();
            } else if line == "EMPTY" {
                self.gateway_key = None;
            } else if line == "KUI_BEGIN" {
                if self.shell.stream_target.is_none() || self.gateway_stream {
                    self.gateway_stream = true;
                    self.gateway_stage = "request";
                    self.gateway_saw_statement = false;
                    self.gateway_trace("request");
                    self.handle_ai_line(&line);
                }
            } else if self.gateway_stream {
                if line.starts_with("OUI:") && !self.gateway_saw_statement {
                    self.gateway_saw_statement = true;
                    self.gateway_stage = "stream";
                    self.gateway_trace("first statement");
                } else if line.starts_with("KUI_ERR:") {
                    self.gateway_trace(&format!("error at {}", self.gateway_stage));
                }
                self.handle_ai_line(&line);
                if line == "KUI_END" {
                    self.gateway_stream = false;
                    self.gateway_trace("end");
                }
            }
        }
        if let Some(reason) = exit {
            self.gateway_retry.clear();
            let stage = self.gateway_stage;
            if self.gateway_stream || !matches!(reason, gateway::Exit::Code(0)) {
                self.gateway_trace(&format!("stopped at {stage}: {reason}"));
                if let (gateway::Exit::Fault(vector), Some((rip, err, rsp, cr2))) =
                    (&reason, fault_detail)
                {
                    self.gateway_trace(&format!(
                        "fault vec={vector} rip={rip:#x} err={err:#x} rsp={rsp:#x} cr2={cr2:#x}"
                    ));
                }
            } else {
                self.gateway_trace("client finished");
            }
            if self.gateway_status.starts_with("kernelui.pages.dev/pair  ") {
                self.gateway_status = format!("Pairing stopped ({reason}). Request a new code.");
            }
            if self.gateway_stream {
                self.handle_ai_line(&format!("KUI_ERR:Gateway {stage}: {reason}"));
                self.handle_ai_line("KUI_END");
                self.gateway_stream = false;
            }
            self.gateway_stage = "startup";
            self.gateway_saw_statement = false;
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
                        self.handle_ai_line("KUI_ERR:OpenUI line is too long");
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
        if let Some(reply) = line.strip_prefix("KUI_VIEWER_REPLY:") {
            self.viewer_reply(reply);
            return;
        }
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
        if !self.gateway_stream || line == "KUI_PONG" {
            if matches!(line, "KUI_PONG" | "KUI_BEGIN" | "KUI_END") || line.starts_with("OUI:") || line.starts_with("KUI_ERR:") {
                self.handle_ai_line(line);
                self.ai_linked = true;
                self.last_rx_tick = pic_pit::ticks();
            }
        }
    }

    fn openui_error(&mut self, error: openui_core::Diagnostic) {
        self.shell.hud_status = format!("Error: {} @byte {}", error.code.as_str(), error.offset);
        self.shell.hud_lines.push(format!("{error}"));
    }

    // Revoke cached input immediately. An event can arrive before the next
    // paint, and a slider drag bypasses the normal widget dispatch path.
    fn fail_stream(&mut self, id: usize, message: String) {
        let shell = &mut self.shell;
        if let Some(win) = shell.windows.iter_mut().find(|w| w.id == id) {
            win.review = None;
            // A later transport error must not hide the original diagnostic.
            shell.hud_status = win.stream_error.get_or_insert(message).clone();
        }
        if shell.control_hits.as_ref().is_some_and(|(owner, _)| *owner == id) {
            shell.control_hits = None;
        }
        if shell.control_focus.as_ref().is_some_and(|(owner, _)| *owner == id) {
            shell.control_focus = None;
        }
        if shell.text_focus.as_ref().is_some_and(|(owner, _)| *owner == id) {
            shell.text_focus = None;
        }
        if shell.text_drag.as_ref().is_some_and(|drag| drag.id == id) {
            shell.text_drag = None;
        }
        if shell.dragging_slider.as_ref().is_some_and(|drag| drag.id == id) {
            shell.dragging_slider = None;
        }
        if shell.pressed.is_some_and(|(owner, _, _)| owner == id) {
            shell.pressed = None;
        }
    }

    fn stream_diagnostic(&mut self, id: usize, error: openui_core::Diagnostic) {
        if error.code == openui_core::ErrorCode::BudgetExceeded {
            self.shell.in_stream = false;
        }
        self.openui_error(error);
        self.fail_stream(id, format!("Error: {error}"));
    }

    fn handle_ai_line(&mut self, line: &str) {
        match line {
            "KUI_PONG" => {}
            "KUI_BEGIN" => {
                // A fresh reply must not inherit a previously interrupted definition.
                if self.shell.in_stream || self.shell.windows.iter().any(|w|
                    Some(w.id) == self.shell.stream_target && w.stream_error.is_some()) {
                    if let Some(id) = self.shell.stream_target.take() {
                        self.close(id);
                    }
                }
                self.shell.in_stream = true;
                self.shell.hud_status = pending_label!(self.chrome_style == ChromeStyle::Compact, "Streaming").into();
                if self.shell.stream_target.is_none() {
                    let mut win = self.create_window(
                        WindowKind::OpenUi,
                        pending_label!(self.chrome_style == ChromeStyle::Compact, "Loading"),
                        Rect::new(160, 56, 540, 124),
                    );
                    win.begin_stream();
                    self.shell.stream_target = Some(win.id);
                    self.shell.windows.push(win);
                }
            }
            "KUI_END" => {
                self.shell.in_stream = false;
                if let Some(id) = self.shell.stream_target.take() {
                    if let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) {
                        // Monitor also displays unrelated file jobs. Only the
                        // target owns the acceptance decision for this stream.
                        if let Some(error) = &win.stream_error {
                            self.shell.hud_status = error.clone();
                            if win.widget_preview.is_some() {
                                self.widget_error = Some(self.shell.hud_status.clone());
                            }
                            if win.stream_root.is_none() {
                                self.close(id);
                            } else {
                                win.streaming = false;
                            }
                            return;
                        }
                        self.shell.hud_status = "Done".into();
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
                        win.streaming = false;
                        let result = match win.parser.finish().and_then(|_| win.evaluate(&mut self.state)) {
                            Ok(result) => result,
                            Err(error) => {
                                let empty = win.stream_root.is_none();
                                self.stream_diagnostic(id, error);
                                if empty { self.close(id); }
                                return;
                            }
                        };
                        if result.root.is_none() && !win.parser.program.is_mutation_only_patch() {
                            let offset = win.parser.program.find("root").map_or(win.stream_bytes, |s| s.offset);
                            let error = openui_core::Diagnostic::new(openui_core::ErrorCode::NoRoot, "entry does not render")
                                .at(offset);
                            let empty = win.stream_root.is_none();
                            self.stream_diagnostic(id, error);
                            if empty { self.close(id); }
                            return;
                        }
                        win.stream_root = None;
                        win.read_window_spec(&result, self.area);
                        win.fit_content = true;
                        if let Some(warning) = win.parser.entry_warning() {
                            self.shell.hud_lines.push(format!("Warning: {warning}"));
                        }
                        if win.review.is_some() {
                            self.shell.hud_status = "Review kernel changes".into();
                            // A press on the streamed UI cannot release on Approve.
                            self.shell.pressed = None;
                            self.shell.control_focus = None;
                            self.shell.text_focus = None;
                            self.shell.control_hits = None;
                        } else if let mutations::Outcome::Replay(receipt) = &win.outcome {
                            self.shell.hud_status = receipt.clone();
                        } else if let Some(summary) = result.summary {
                            self.state.log(format!("[PATCH] {}", summary));
                        }
                        if result.root.is_none() && win.review.is_none() {
                            self.close(id);
                        } else {
                            self.save_message(id, true);
                        }
                    }
                }
            }
            _ if line.starts_with("KUI_ERR:") => {
                let message = &line["KUI_ERR:".len()..];
                self.shell.in_stream = false;
                self.shell.hud_status = format!("Error: {}", message);
                if let Some(id) = self.shell.stream_target {
                    self.fail_stream(id, self.shell.hud_status.clone());
                }
                self.state.log(format!("[AI ERR] {}", message));
            }
            _ => {
                let Some(raw) = line
                    .strip_prefix("OUI:")
                    .filter(|_| self.shell.in_stream)
                else {
                    return;
                };
                let content = raw.trim();
                if let Some(win) = self
                    .shell.windows
                    .iter_mut()
                    .find(|w| Some(w.id) == self.shell.stream_target)
                {
                    let id = win.id;
                    let limit = openui_core::diagnostic::MAX_SOURCE_BYTES;
                    // Include every OUI payload and newline, even trivia that
                    // must be skipped before choosing the proposal dialect.
                    if raw.len() + 1 > limit.saturating_sub(win.stream_bytes) {
                        return self.stream_diagnostic(id, openui_core::Diagnostic::budget("source too large").at(limit));
                    }
                    win.stream_bytes += raw.len() + 1;
                    if self.shell.hud_lines.len() >= 18 {
                        self.shell.hud_lines.remove(1);
                    }
                    self.shell.hud_lines.push(raw.to_string());
                    let first_statement = win.raw_source.is_empty();
                    if content.is_empty() || content.starts_with("```")
                        || (first_statement && (content.starts_with("//") || content.starts_with('#'))) {
                        // Preserve wire offsets without making a leading comment
                        // count as an app, widget or system proposal.
                        if let Err(error) = win.parser.push_chunk(&format!("{raw}\n")) {
                            self.stream_diagnostic(id, error);
                        }
                        return;
                    }
                    if first_statement && win.edit_app.is_some() && !starts_app_command(raw) {
                        self.report_app(Err("An app edit requires a DesktopApp reply".into()));
                        self.shell.in_stream = false;
                        self.fail_stream(id, self.shell.hud_status.clone());
                        return;
                    }
                    if first_statement && win.expect_control && !SystemChange::starts(raw) {
                        self.report_control("Error: Expected a SystemChange reply".into());
                        self.shell.in_stream = false;
                        self.fail_stream(id, self.shell.hud_status.clone());
                        return;
                    }
                    if first_statement && win.expect_setup && !DesktopSetup::starts(raw) {
                        self.report_setup(Err("Expected a DesktopSetup reply".into()));
                        self.shell.in_stream = false;
                        self.fail_stream(id, self.shell.hud_status.clone());
                        return;
                    }
                    if first_statement && starts_widget_command(raw) {
                        win.title = "Widget Preview".into();
                        win.widget_preview = Some(pending_label!(self.chrome_style == ChromeStyle::Compact, "Reading widget definition").into());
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
                            self.shell.in_stream = false;
                            self.fail_stream(id, "Error: Proposal is too long".into());
                        } else {
                            win.raw_source.push_str(raw);
                            win.raw_source.push('\n');
                        }
                        return;
                    }
                    if win.widget_preview.is_some() && start + raw.len() + 1 > MAX_WIDGET_SOURCE {
                        self.shell.in_stream = false;
                        self.fail_stream(id, "Error: Widget definition is too long".into());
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
                    } else {
                        let update = win.parser.push_chunk(&win.raw_source[start..])
                            .and_then(|added| if added.is_empty() {
                                Ok(None)
                            } else {
                                win.evaluate(&mut self.state).map(Some)
                            });
                        match update {
                            Ok(Some(result)) if result.root.is_some() => {
                                win.read_window_spec(&result, self.area);
                                win.stream_root = result.root;
                            }
                            Ok(_) => {}
                            Err(error) => self.stream_diagnostic(id, error),
                        }
                    }
                }
            }
        }
    }

    fn focus_control(&mut self, id: usize, target: &HitTarget) {
        self.shell.control_focus = Some((id, target.key.clone()));
        self.shell.text_focus = None;
        if let HitKind::TextVar(name, _) = &target.kind {
            let length = self.shell.windows.iter().find(|win| win.id == id)
                .and_then(|win| win.runtime.vars.get(name))
                .and_then(|value| match value { Value::Str(text) => Some(text.len()), _ => None })
                .unwrap_or(0);
            self.shell.text_edit.reset(length);
            self.shell.text_focus = Some((id, name.clone()));
        }
        self.shell.prompt_focused = matches!(target.kind, HitKind::RunInput(_));
    }

    fn handle_control_key(&mut self, key: KeyEvent) -> bool {
        if self.chrome_style != ChromeStyle::Compact {
            return false;
        }
        let Some((id, hits)) = &self.shell.control_hits else {
            return false;
        };
        let id = *id;
        if self.active_id() != Some(id) || hits.is_empty() {
            return false;
        }
        let current = self.shell.control_focus.as_ref()
            .filter(|(window, _)| *window == id)
            .and_then(|(_, key)| hits.iter().position(|hit| hit.key == *key))
            .or_else(|| self.shell.prompt_focused
                .then(|| hits.iter().position(|hit| matches!(hit.kind, HitKind::RunInput(_))))
                .flatten());

        if key == KeyEvent::Tab {
            let start = current.map_or(0, |i| i + 1);
            let next = hits.iter().cycle().skip(start % hits.len()).take(hits.len())
                .find(|target| match &target.kind {
                    HitKind::ConfirmPower => false,
                    HitKind::Inspector(target) => target.takes_tab_focus(),
                    _ => true,
                });
            if let Some(target) = next.cloned() {
                self.focus_control(id, &target);
            }
            return true;
        }
        let Some(target) = current.map(|i| &hits[i]) else {
            return false;
        };

        if let HitKind::Inspector(target) = &target.kind {
            let target = target.clone();
            if self.inspector_key(id, &target, key) {
                return true;
            }
            if matches!(key, KeyEvent::Enter | KeyEvent::Char(' ')) {
                self.inspector_action(id, target);
                return true;
            }
            return false;
        }
        if let HitKind::SliderVar { var_name, min, max, .. } = &target.kind {
            let direction = match key {
                KeyEvent::Left | KeyEvent::Down => -1.0,
                KeyEvent::Right | KeyEvent::Up => 1.0,
                _ => return false,
            };
            let span = max - min;
            let step = (span / 100.0).max(span.min(1.0));
            if let Some(win) = self.shell.windows.iter_mut().find(|w| w.id == id) {
                let value = win.runtime.vars.get(var_name).map_or(*min, Value::as_f64);
                win.runtime.set_var(var_name, Value::Num((value + direction * step).clamp(*min, *max)));
                self.save_app_settings(id);
            }
            return true;
        }
        if !matches!(key, KeyEvent::Enter | KeyEvent::Char(' ')) {
            return false;
        }
        match target.kind {
            HitKind::RunInput(_) | HitKind::ConfirmPower => return false,
            HitKind::TextVar(..) => {
                if key == KeyEvent::Enter && self.shell.text_focus.is_none() {
                    let target = target.clone();
                    self.focus_control(id, &target);
                    return true;
                }
                return false;
            }
            _ => {}
        }
        let target = target.clone();
        self.dispatch_widget(id, target.kind, target.rect.x);
        true
    }

    fn handle_key(&mut self, key: KeyEvent, modifiers: u8) {
        use crate::gfx::boot_console::Navigation;
        if let Some(popup) = &mut self.keys {
            if popup.key(key) { self.keys = None; }
            return;
        }
        if self.boot_console.visible() {
            self.boot_console.navigate(match key {
                KeyEvent::Up | KeyEvent::PageUp => Navigation::Older,
                KeyEvent::Down | KeyEvent::PageDown => Navigation::Newer,
                KeyEvent::Home => Navigation::First,
                KeyEvent::End => Navigation::Last,
                KeyEvent::Escape => Navigation::Close,
                _ => return,
            });
            return;
        }
        // A raw client already received the physical transitions. Keep
        // desktop escape routes available without forwarding a second copy.
        if self.raw_target.is_some() {
            match key {
                KeyEvent::Super => {
                    self.toggle_start();
                    return;
                }
                // Desktop navigation stays live so the user can always leave
                // a fullscreen raw-input session: Ctrl+C is an ordinary key
                // combination for X clients (and Emacs's C-c prefix), not a
                // kill switch.
                KeyEvent::F1 | KeyEvent::F2 | KeyEvent::F3 | KeyEvent::F5 => {}
                _ => return,
            }
        }
        if key == KeyEvent::F1 {
            self.boot_console.navigate(Navigation::Open);
            return;
        }
        if self.menu_key(key) {
            return;
        }
        #[cfg(feature = "lab-https")]
        if self.wifi_active() {
            if self.wifi.key(key) { return; }
            if key == KeyEvent::Escape {
                if let Some(id) = self.active_id() { self.close(id); }
                return;
            }
        }
        if let Some(id) = self.active_id().filter(|id| self.shell.windows.iter()
            .any(|w| w.id == *id && w.kind == WindowKind::Reddit)) {
            if key == KeyEvent::Escape { self.close(id); return; }
            if self.reddit.key(key) { return; }
        }
        if self.wat_key(key) { return; }
        if self.desk_key(key) { return; }
        if key == KeyEvent::F3 {
            self.open_shell(WindowKind::Terminal);
            return;
        }
        if !matches!(key, KeyEvent::Super | KeyEvent::F2 | KeyEvent::F5) {
            if let Some(id) = self.active_id().filter(|id| self.shell.windows.iter()
                .any(|w| w.id == *id && w.kind == WindowKind::Terminal)) {
                if self.terminal.key(key, self.data) { self.close(id); }
                return;
            }
        }
        if let Some(OsWindow { kind: WindowKind::Surface(pid), native_canvas, .. }) =
            self.shell.windows.iter().rev().find(|w| !w.minimized)
        {
            let files = *native_canvas == Some(NativeCanvas::Files);
            let code = match key {
                KeyEvent::Control(n @ 1..=26) if files => Some(i32::from(n)),
                KeyEvent::F2 if files => Some(0x10a),
                KeyEvent::Left if files && modifiers & 4 != 0 => Some(0x110),
                KeyEvent::Right if files && modifiers & 4 != 0 => Some(0x111),
                KeyEvent::Enter if files && modifiers & 4 != 0 => Some(0x112),
                KeyEvent::Tab if files && modifiers & 1 != 0 => Some(0x113),
                KeyEvent::Escape=>Some(27),KeyEvent::Enter=>Some(13),KeyEvent::Tab=>Some(9),
                KeyEvent::Up=>Some(0x101),KeyEvent::Down=>Some(0x102),
                KeyEvent::Left=>Some(0x103),KeyEvent::Right=>Some(0x104),
                KeyEvent::Home=>Some(0x105),KeyEvent::End=>Some(0x106),
                KeyEvent::Delete=>Some(0x107),KeyEvent::PageUp=>Some(0x108),
                KeyEvent::PageDown=>Some(0x109),
                KeyEvent::Backspace=>Some(8),
                KeyEvent::Char(c)=>Some(c as i32),
                KeyEvent::SelectAll=>Some(1),
                KeyEvent::Interrupt=>Some(3),
                KeyEvent::Eof=>Some(4),
                _=>None,
            };
            if let Some(code) = code {
                crate::task::sched::tty::surface::key(*pid, code);
                return;
            }
        }
        if let Some(run) = self.active_compact_run() {
            match key {
                KeyEvent::Escape => {
                    self.close(run);
                    return;
                }
                KeyEvent::Enter => {
                    self.dispatch_widget(run, HitKind::RunSubmit, 0);
                    return;
                }
                _ => {}
            }
        }
        if self.handle_control_key(key) || self.review_key(key) {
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
        if self.edit_text_field(key) {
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
                self.shell.control_focus = None;
                self.choose_setup(ThemeChoice::Revert);
                self.choose_control(ThemeChoice::Revert);
                self.choose_app(ThemeChoice::Revert);
                self.choose_theme(ThemeChoice::Revert);
                self.shell.prompt_focused = false;
                self.shell.menu = None;
            }
            KeyEvent::Char('/') | KeyEvent::Tab if !self.shell.prompt_focused => {
                self.shell.control_focus = None;
                self.open_shell(WindowKind::Run)
            }
            KeyEvent::Enter if self.shell.prompt_focused => self.submit_run(),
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
            key if self.shell.prompt_focused => {
                if self.shell.prompt_edit.key(&mut self.shell.prompt_input, key, 180)
                    && matches!(key, KeyEvent::Char(_) | KeyEvent::Backspace | KeyEvent::Delete)
                {
                    self.shell.run_feedback = None;
                }
            }
            _ => {}
        }
    }

    fn edit_text_field(&mut self, key: KeyEvent) -> bool {
        let Some((id, name)) = &self.shell.text_focus else { return false; };
        if self.active_id() != Some(*id) {
            self.shell.text_focus = None;
            return false;
        }
        match key {
            KeyEvent::Escape => {
                self.shell.text_focus = None;
                self.shell.control_focus = None;
            }
            KeyEvent::Enter => self.shell.text_focus = None,
            _ => {
                let Some(Value::Str(value)) = self.shell.windows.iter_mut().find(|win| win.id == *id)
                    .and_then(|win| win.runtime.vars.get_mut(name)) else {
                    return false;
                };
                if name == "@filter" {
                    let id = *id;
                    let handled = self.shell.text_edit.key(value, key, openui_core::apps::FILTER_BYTES);
                    if handled { self.filter_viewer(id, false); }
                    return handled;
                }
                return self.shell.text_edit.key(value, key, crate::task::LINUX_INPUT_BYTES);
            }
        }
        true
    }

    fn drag_text(&mut self, x: i32) {
        let active = self.active_id();
        let Some(drag) = &mut self.shell.text_drag else { return; };
        if active != Some(drag.id) || self.shell.menu.is_some() {
            return;
        }
        drag.extended |= x != drag.start_x;
        if !drag.extended {
            return;
        }
        if let Some(name) = &drag.variable {
            if !self.shell.text_focus.as_ref().is_some_and(|(id, field)| *id == drag.id && field == name) {
                return;
            }
            if let Some(Value::Str(value)) = self.shell.windows.iter().find(|win| win.id == drag.id)
                .and_then(|win| win.runtime.vars.get(name)) {
                self.shell.text_edit.drag(value, drag.view, x);
            }
        } else if self.shell.prompt_focused {
            self.shell.prompt_edit.drag(&self.shell.prompt_input, drag.view, x);
        }
    }

    fn drag(&mut self, m: MouseState) {
        self.drag_text(m.x);
        if let Some((id, dx, dy)) = self.shell.dragging_win {
            if let Some(w) = self.shell.windows.iter_mut().find(|w| w.id == id) {
                (w.rect.x, w.rect.y) = crate::task::sched::compositor::drag(
                    (m.x, m.y), (-dx, -dy), (0, 0),
                    ((self.area.w - w.rect.w).max(0), (self.area.h - w.rect.h).max(0)),
                );
                w.auto_place = false;
            }
        }
        if let Some((id, dx, dy)) = self.shell.resizing_win {
            if let Some(win) = self.shell.windows.iter_mut().find(|win| win.id == id) {
                let max_w = self.area.w - win.rect.x;
                let max_h = self.area.h - win.rect.y;
                let min_w = match win.kind {
                    _ if win.review.is_some() => mutations::MIN_WIDTH,
                    #[cfg(feature = "lab-https")]
                    WindowKind::Wifi => wifi::WIDTH,
                    WindowKind::Desk(_) => 680,
                    WindowKind::Wat => 660,
                    WindowKind::Reddit => 600,
                    WindowKind::Files => 536,
                    WindowKind::Surface(_) => match win.native_canvas {
                        Some(NativeCanvas::Files) => surface::FILES_MIN_WIDTH,
                        Some(NativeCanvas::Fixed([w, _])) => w + 8,
                        None => 320,
                    },
                    WindowKind::Viewer(_) => 480,
                    _ => 320,
                };
                let min_h = match win.kind {
                    _ if win.review.is_some() => mutations::MIN_HEIGHT,
                    WindowKind::Run if self.chrome_style == ChromeStyle::Compact => compact::RUN_MIN_HEIGHT,
                    WindowKind::Power(_) | WindowKind::ThemePreview | WindowKind::ControlPreview
                        if self.chrome_style == ChromeStyle::Compact => 148,
                    WindowKind::SetupPreview if self.chrome_style == ChromeStyle::Compact => 204,
                    WindowKind::Gateway => GATEWAY_MIN_HEIGHT,
                    #[cfg(feature = "lab-https")]
                    WindowKind::Wifi => wifi::HEIGHT,
                    WindowKind::Desk(_) => 510,
                    WindowKind::Wat => 420,
                    WindowKind::Reddit => 380,
                    WindowKind::Files => 320,
                    WindowKind::Surface(_) => match win.native_canvas {
                        Some(NativeCanvas::Files) => surface::FILES_MIN_HEIGHT,
                        Some(NativeCanvas::Fixed([_, h])) => h + 32,
                        None => 96,
                    },
                    WindowKind::Viewer(_) => 240,
                    WindowKind::System => system_inspector::MIN_HEIGHT,
                    _ => 96,
                };
                (win.rect.w, win.rect.h) = crate::task::sched::compositor::drag(
                    (m.x, m.y), (dx, dy), (min_w.min(max_w), min_h.min(max_h)), (max_w, max_h),
                );
                win.auto_place = false;
                win.fit_content = false;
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
        if win.stream_error.is_some() {
            return;
        }
        if win.review.is_some() && !matches!(hit, HitKind::Review(_)) { return; }
        match hit {
            HitKind::Review(hit) => self.review_action(id, hit),
            HitKind::File(target) => self.file_action(id, target),
            HitKind::Inspector(target) => self.inspector_action(id, target),
            HitKind::Action(actions) => {
                if win.streaming { return; }
                let stopwatch = win.installed_id.as_deref() == Some(STOPWATCH_ID);
                let can_test_fault = stopwatch && win.kind == WindowKind::OpenUi;
                let linux_tool = win.installed_id.as_deref() == Some(LINUX_TOOL_ID)
                    && win.kind == WindowKind::OpenUi;
                let external = match win.runtime.run_actions(&actions, &win.parser.program, &mut self.state) {
                    Ok(actions) => actions,
                    Err(failure) => {
                        self.openui_error(failure.diagnostic);
                        self.shell.hud_lines.push(format!("Stopped after {} of {} actions", failure.completed, actions.len()));
                        failure.external
                    }
                };
                self.review_call(id);
                for action in external {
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
                        "RunLinuxText" if linux_tool => {
                            if let [Value::Str(mode), Value::Str(input)] = action.args.as_slice() {
                                if let Some(mode) = LinuxMode::parse(mode) {
                                    if let Err(error) = self.state.run_linux_text(mode, input) {
                                        self.report_app(Err(error.into()));
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if self.shell.windows.iter().any(|win| win.id == id) {
                    self.save_app_settings(id);
                }
            }
            HitKind::TextVar(name, view) => {
                if let Some(Value::Str(value)) = win.runtime.vars.get(&name) {
                    self.shell.text_edit.click(value, view, x);
                    self.shell.text_focus = Some((id, name.clone()));
                    self.shell.text_drag = Some(TextDrag {
                        id, variable: Some(name), view, start_x: x, extended: false,
                    });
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
            HitKind::Wat(action) => self.wat_action(id, action),
            HitKind::Desk(action) => self.desk_action(id, action, x),
            HitKind::RedditInput(view) => self.reddit.click(view, x),
            HitKind::RedditSearch => self.reddit.submit(),
            HitKind::RedditPage(next) => self.reddit.page(next),
            HitKind::RunInput(view) => {
                self.shell.prompt_focused = true;
                self.shell.prompt_edit.click(&self.shell.prompt_input, view, x);
                self.shell.text_drag = Some(TextDrag {
                    id, variable: None, view, start_x: x, extended: false,
                });
            }
            HitKind::RunSubmit => {
                self.submit_run();
            }
            HitKind::RunExample(index) => {
                self.send_prompt(launcher::DEMOS[index].1);
            }
            HitKind::Close => {
                self.close(id);
            }
            HitKind::Pin => {
                self.pin_window(id, None);
            }
            #[cfg(feature = "lab-https")]
            HitKind::Wifi(action) => self.wifi.action(action),
            HitKind::Gateway(forget) => {
                self.gateway_setup(if forget { "forget" } else { "pair" });
            }
            HitKind::ConfirmPower => {
                self.confirm_power();
            }
            HitKind::PreviewChoice(keep) => {
                let choice = if keep { ThemeChoice::Keep } else { ThemeChoice::Revert };
                if self.shell.setup_preview.as_ref().is_some_and(|p| p.window == id) {
                    self.choose_setup(choice);
                } else if self.shell.control_preview.is_some_and(|(window, _)| window == id) {
                    self.choose_control(choice);
                } else if self.shell.app_preview.as_ref().is_some_and(|preview| preview.window == id) {
                    self.choose_app(choice);
                } else {
                    self.choose_theme(choice);
                }
            }
        }
    }

    fn window_input(&mut self, view: WindowView, m: MouseState, down: bool, up: bool) {
        let WindowView { id, chrome, hits } = view;
        let over = |r: Rect| r.contains(m.x, m.y);
        let caption = chrome.caption_at(m.x, m.y);
        if down {
            if caption.is_some() {
                self.shell.pressed = Some((id, m.x, m.y));
                return;
            }
            self.focus(id);
            if chrome.resize_grip.is_some_and(over) {
                if let Some(win) = self.shell.windows.last() {
                    self.shell.resizing_win = Some((id, win.rect.w - m.x, win.rect.h - m.y));
                }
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
            if let Some(button) = caption.filter(|button| self.shell.pressed.is_some_and(|(window, x, y)| {
                window == id && chrome.caption_at(x, y) == Some(*button)
            })) {
                match button {
                    CaptionButton::Minimize => self.minimize(id),
                    CaptionButton::Maximize => {
                        self.focus(id);
                        self.maximize_or_restore(id);
                    }
                    CaptionButton::Close => self.close(id),
                }
                return;
            }
        }
        if let Some(target) = hits.into_iter().rev().find(|hit| over(hit.rect)) {
            if down && (self.chrome_style == ChromeStyle::Compact || matches!(target.kind, HitKind::TextVar(..))) {
                self.focus_control(id, &target);
            }
            let activate = match &target.kind {
                #[cfg(feature = "lab-https")]
                HitKind::Wifi(_) => up && self.shell.pressed.is_some_and(|(window, x, y)| {
                    window == id && target.rect.contains(x, y)
                }),
                HitKind::Inspector(action) if !action.on_release() => down,
                HitKind::File(_) | HitKind::Inspector(_) => up && self.shell.pressed.is_some_and(|(window, x, y)| {
                    window == id && target.rect.contains(x, y)
                }),
                HitKind::Pin if self.chrome_style == ChromeStyle::Classic => down,
                HitKind::Wat(_) | HitKind::Desk(_) | HitKind::RedditSearch | HitKind::RedditPage(_) | HitKind::Pin | HitKind::Action(_) | HitKind::RunSubmit | HitKind::RunExample(_) | HitKind::Close
                | HitKind::ConfirmPower | HitKind::Gateway(_) | HitKind::PreviewChoice(_) | HitKind::Review(_) => {
                    up && self.shell.pressed.is_some_and(|(window, x, y)| {
                        window == id && target.rect.contains(x, y)
                    })
                }
                _ => down,
            };
            if activate {
                self.dispatch_widget(id, target.kind, m.x);
            }
        }
    }

    pub fn render_and_interact(&mut self, fb: &mut Framebuffer) {
        if self.boot_console.visible() {
            self.shell.prev_left = ps2::mouse_state().left;
            let _ = ps2::take_wheel();
            self.boot_console.render(fb);
            return;
        }
        fb.set_text_face(match self.chrome_style {
            ChromeStyle::Classic => TextFace::Bitmap,
            ChromeStyle::Compact => TextFace::Compact,
        });
        let mouse = ps2::mouse_state();
        let wheel = i32::from(ps2::take_wheel());
        let down = mouse.left && !self.shell.prev_left;
        let up = !mouse.left && self.shell.prev_left;
        self.shell.prev_left = mouse.left;
        if let Some(popup) = &mut self.keys {
            draw_desktop(fb, &self.chrome_style.palette(Win95Palette::default()));
            if popup.draw(fb, self.chrome_style, mouse, down, up, self.gateway_key.is_some()) {
                self.keys = None;
            }
            return;
        }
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
        gpu_trace!("raster");
        draw_desktop(fb, &self.chrome_style.palette(self.palette()));
        gpu_trace!("done");
        let rects: Vec<_> = self.shell.windows.iter().map(|w| {
            if w.minimized { Rect::new(0, 0, 0, 0) } else { w.rect }
        }).collect();
        let mut scene = crate::task::sched::compositor::compose(
            Rect::new(0, 0, fb.width, fb.height), mouse.x, mouse.y, &rects,
        );
        let target = match &scene {
            Some(s) => s.target.map(|i| self.shell.windows[i].id),
            None => self.shell.windows.iter().rev()
                .find(|w| !w.minimized && w.rect.contains(mouse.x, mouse.y))
                .map(|w| w.id),
        };
        let desktop_input = mouse.y < self.area.h && self.shell.menu.is_none();
        let icon_click = down && desktop_input && target.is_none();
        gpu_trace!("raster");
        self.desktop_icons(fb, mouse, icon_click);
        gpu_trace!("done");
        // Opening an icon may reorder the stack during this frame.
        if icon_click { scene = None; }
        let active = match &scene {
            Some(s) => s.active.map(|i| self.shell.windows[i].id),
            None => self.active_id(),
        };
        gpu_trace!("pack");
        let mut layers = scene.as_ref().and_then(|_| {
            crate::drivers::gpu::Layers::start(fb.width,fb.height,&fb.back,&rects)
        });
        let mut output = Vec::new();
        gpu_trace!("done");
        if layers.is_none() && scene.is_some() && rects.len() > 1 && output.try_reserve_exact(fb.back.len()).is_ok() {
            output.extend_from_slice(&fb.back);
        }
        let mut input = None;
        self.shell.control_hits = None;
        for i in 0..self.shell.windows.len() {
            if self.shell.windows[i].minimized {
                continue;
            }
            let id = self.shell.windows[i].id;
            gpu_trace!("raster");
            let view = self.draw_window(
                fb,
                i,
                mouse,
                wheel,
                active == Some(id),
                desktop_input && target == Some(id),
            );
            gpu_trace!("done");
            if let Some(ref mut frame)=layers {
                gpu_trace!("pack");
                frame.capture(rects[i],&fb.back);
                gpu_trace!("done");
            }
            // Rasterize built-ins with their original chrome, then blit only
            // the visible spans selected by the userspace display service.
            if !output.is_empty() {
                let stride = fb.width as usize;
                for &(_, r) in scene.as_ref().unwrap().spans.iter().filter(|(owner, _)| *owner == i) {
                    for y in r.y..r.y + r.h {
                        let start = y as usize * stride + r.x as usize;
                        let row = start..start + r.w as usize;
                        output[row.clone()].copy_from_slice(&fb.back[row]);
                    }
                }
            }
            let remember_hits = active == Some(id) && (self.chrome_style == ChromeStyle::Compact
                || self.shell.windows[i].review.is_some());
            if (down || up) && desktop_input && target == Some(id) {
                if remember_hits {
                    self.shell.control_hits = Some((id, view.hits.clone()));
                }
                input = Some(view);
            } else if remember_hits {
                self.shell.control_hits = Some((id, view.hits));
            }
        }
        if let Some(frame)=layers {
            // The sequential raster remains available on a failed submission.
            frame.finish(&mut fb.back);
        }
        if !output.is_empty() { fb.back = output; }
        if down {
            // Build hit targets before dropping focus so a click uses the visible scroll offset.
            self.shell.text_focus = None;
            self.shell.control_focus = None;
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
            self.shell.resizing_win = None;
            self.shell.dragging_slider = None;
            self.shell.text_drag = None;
        }
        gpu_trace!("raster");
        self.taskbar(fb, mouse, down, up);
        gpu_trace!("done");
    }
}

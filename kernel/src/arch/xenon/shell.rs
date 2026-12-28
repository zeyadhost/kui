//! Interactive `kui` desktop shell for Xbox 360 (and host reference rendering).
//!
//! Uses kui's real `gfx` chrome, `ControlStyle`, OpenUI renderer (`render_node`),
//! `TextEdit`, font atlases, and icon pack. Initial window geometry, desktop
//! icons, taskbar, Start menu, and Run dialog mirror `KuiOs` (`crate::os`) so the
//! desktop at boot is 1:1 with the x86_64 ISO's default Compact desktop.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use openui_core::eval::KernelHost;
use openui_core::vm::KuiVm;
use openui_core::{KernelMutation, Runtime, StreamingParser, Value};

use crate::drivers::pcspeaker;
use crate::drivers::ps2::{KeyEvent, MouseState};
use crate::gfx::boot_console::{BootConsole, Navigation};
use crate::gfx::controls::{
    compact, compact_tab_rects, dialog_actions, trailing_action, ButtonRole, ControlInput,
    ControlState, ControlStyle,
};
use crate::gfx::font::{CHAR_H, CHAR_W};
use crate::gfx::icons::{self, draw_icon_16, draw_icon_32, symbol_16, symbol_32, IconKind};
use crate::gfx::typography::TextFace;
use crate::gfx::win95::{
    draw_desktop, draw_resize_grip, draw_window_frame, luma, CaptionButton,
    CaptionInput, ChromeStyle, Win95Palette, WindowChromeRects, WindowFooter,
};
use crate::gfx::{Framebuffer, Rect};
use crate::ui::renderer::{estimate_height, render_node, HitKind, HitTarget, RenderCtx};
use crate::ui::text_edit::{paint_field, FieldView, TextEdit};

pub const SYS_WINDOW_WIDTH: i32 = 592;
pub const SYS_WINDOW_HEIGHT: i32 = 380;
pub const SYS_MIN_HEIGHT: i32 = 370;
const PAGE_LABELS: [&str; 6] = ["General", "Processes", "Network", "Hardware", "Widgets", "Clock"];
const INSET: i32 = 10;

const PLASMA_OUI: &str = include_str!("../../../../bridge/examples/plasma.oui");
const SYNTH_OUI: &str = include_str!("../../../../bridge/examples/synth.oui");
const PULSE_OUI: &str = include_str!("../../../../bridge/examples/pulse.oui");
const DASHBOARD_OUI: &str = include_str!("../../../../bridge/examples/dashboard.oui");
const INSPECTOR_OUI: &str = include_str!("../../../../bridge/examples/inspector.oui");

pub const OUI_EXAMPLES: [(&str, &str, &str); 5] = [
    ("Plasma", "plasma", PLASMA_OUI),
    ("Synth", "synth", SYNTH_OUI),
    ("Pulse", "pulse", PULSE_OUI),
    ("Hardware", "dashboard", DASHBOARD_OUI),
    ("Workers", "inspector", INSPECTOR_OUI),
];

fn example_source(id: &str) -> Option<&'static str> {
    OUI_EXAMPLES
        .iter()
        .find(|(_, slug, _)| *slug == id)
        .map(|(_, _, src)| *src)
}

#[derive(Clone)]
pub struct ShellHardware {
    pub ram_mib: u64,
    pub cpu_online: u32,
    pub cpu_total: u32,
    pub timer_hz: u32,
    pub timer_name: String,
    pub audio_name: String,
    pub heap_used_kb: usize,
    pub heap_cap_kb: usize,
    pub drivers: Vec<String>,
    pub fdt_model: String,
    pub fb_base: usize,
    pub boot_from_xell: bool,
    pub usb_text: String,
    pub usb_ports: usize,
    pub usb_connected: usize,
    pub clock_hms: String,
    pub link_up: bool,
    pub wifi_text: String,
}

impl Default for ShellHardware {
    fn default() -> Self {
        Self {
            ram_mib: 512,
            cpu_online: 1,
            cpu_total: 6,
            timer_hz: 100,
            timer_name: "xenon-tb".into(),
            audio_name: "Xenon DAC".into(),
            heap_used_kb: 16 * 1024,
            heap_cap_kb: 32 * 1024,
            drivers: vec![
                "framebuffer".into(),
                "xenos".into(),
                "xenon-tb".into(),
                "smc-uart".into(),
            ],
            fdt_model: "Xbox 360 Xenon".into(),
            fb_base: 0x1E00_0000,
            boot_from_xell: true,
            usb_text: "OHCI probing".into(),
            usb_ports: 0,
            usb_connected: 0,
            clock_hms: "00:00:00".into(),
            link_up: false,
            wifi_text: "Not detected".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PowerAction {
    Shutdown,
    Restart,
}

impl PowerAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Shutdown => "Shut down",
            Self::Restart => "Restart",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiApView {
    pub ssid: String,
    pub channel: u8,
    pub rssi_dbm: i32,
    pub security_label: String,
    pub is_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WifiStatusView {
    pub phase: String,
    pub detail: String,
    pub connected: bool,
    pub l2_connected: bool,
    pub authorized: bool,
    pub ip_text: String,
    pub gateway_text: String,
    pub dns_text: String,
    pub ping_note: String,
    pub fetch_note: String,
    pub busy: bool,
}

/// Platform bridge between the shell UI and a background Wi-Fi network stack.
/// Implementations must never block the UI on association or HTTP deadlines.
pub trait WifiBridge {
    fn status(&self) -> WifiStatusView;
    fn networks(&self) -> Vec<WifiApView>;
    fn rescan(&mut self);
    fn connect(&mut self, index: usize, ssid: &str, passphrase: &str) -> Result<(), String>;
    fn disconnect(&mut self);
    fn ping_gateway(&mut self) -> Result<(), String>;
    fn fetch_url(&mut self, url: &str) -> Result<(), String>;
    fn take_fetched_oui(&mut self) -> Option<(String, String)>;
}

struct NullWifiBridge;

impl WifiBridge for NullWifiBridge {
    fn status(&self) -> WifiStatusView {
        WifiStatusView {
            phase: "Unavailable".into(),
            detail: "Wi-Fi manager is active on Xbox 360 hardware".into(),
            connected: false,
            l2_connected: false,
            authorized: false,
            ip_text: "—".into(),
            gateway_text: "—".into(),
            dns_text: "—".into(),
            ping_note: String::new(),
            fetch_note: String::new(),
            busy: false,
        }
    }
    fn networks(&self) -> Vec<WifiApView> { Vec::new() }
    fn rescan(&mut self) {}
    fn connect(&mut self, _: usize, _: &str, _: &str) -> Result<(), String> { Err("Wi-Fi bridge not attached".into()) }
    fn disconnect(&mut self) {}
    fn ping_gateway(&mut self) -> Result<(), String> { Err("Wi-Fi bridge not attached".into()) }
    fn fetch_url(&mut self, _: &str) -> Result<(), String> { Err("Wi-Fi bridge not attached".into()) }
    fn take_fetched_oui(&mut self) -> Option<(String, String)> { None }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinKind {
    Monitor,
    Wifi,
    Run,
    System,
    OpenUi,
    Events,
    Terminal,
    Info,
    About,
    Power(PowerAction),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RunFeedback {
    Waiting(&'static str),
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuPage {
    Start,
    Apps,
    Examples,
    Power,
}

impl MenuPage {
    fn title(self) -> &'static str {
        match self {
            Self::Start => "kui",
            Self::Apps => "Apps",
            Self::Examples => "Examples",
            Self::Power => "Power",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum MenuAction {
    Back(MenuPage),
    Page(MenuPage),
    Window(WinKind),
    App(&'static str),
    Example(&'static str),
    Prompt(&'static str),
    RestartDesktop,
    ThemeClassic,
}

#[derive(Clone)]
struct MenuEntry {
    label: String,
    icon: IconKind,
    action: MenuAction,
}

struct ShellMenu {
    page: MenuPage,
    index: usize,
    first: usize,
    keyboard: bool,
    pressed: Option<usize>,
}

struct OpenUiState {
    parser: StreamingParser,
    runtime: Runtime,
    fit_content: bool,
    error: Option<String>,
}

struct ShellWindow {
    pub id: usize,
    pub kind: WinKind,
    pub title: String,
    pub rect: Rect,
    pub restore_rect: Option<Rect>,
    pub minimized: bool,
    pub pinned_name: Option<String>,
    pub body_text: String,
    oui: Option<OpenUiState>,
    scrollback: usize,
}

const WHEEL_ROWS: i32 = 3;

impl ShellWindow {
    // Offset from the newest line. Clamp on every paint, including resize and clear.
    fn history<'a>(&mut self, lines: &'a [String], rows: usize, wheel: i32) -> &'a [String] {
        let limit = lines.len().saturating_sub(rows);
        self.scrollback = self.scrollback.min(limit)
            .saturating_add_signed(wheel.saturating_mul(WHEEL_ROWS) as isize)
            .min(limit);
        let end = lines.len() - self.scrollback;
        &lines[end.saturating_sub(rows)..end]
    }
}

struct SliderDrag {
    id: usize,
    variable: String,
    min: f64,
    max: f64,
    x: i32,
    width: i32,
}

impl SliderDrag {
    fn value(&self, x: i32) -> Value {
        let f = (f64::from(x - self.x) / f64::from(self.width.max(1))).clamp(0.0, 1.0);
        Value::Num(self.min + f * (self.max - self.min))
    }
}

#[derive(Clone)]
struct VmTask {
    name: String,
    module: String,
    hz: u32,
    runs: u64,
    paused: bool,
    last: Option<f64>,
    fault: bool,
    last_tick: u32,
}

struct OuiContext {
    modules: BTreeMap<String, KuiVm>,
    custom_syscalls: BTreeMap<String, KuiVm>,
    drivers: Vec<String>,
    tasks: Vec<VmTask>,
    heap_history: Vec<f64>,
    heap_sample_count: usize,
}

impl OuiContext {
    fn new(drivers: Vec<String>, used_kb: usize) -> Self {
        Self {
            modules: BTreeMap::new(),
            custom_syscalls: BTreeMap::new(),
            drivers,
            tasks: Vec::new(),
            heap_history: vec![used_kb.max(1) as f64; 24],
            heap_sample_count: 0,
        }
    }

    fn record_heap(&mut self, used_kb: usize) {
        if self.heap_history.len() >= 24 {
            self.heap_history.remove(0);
        }
        self.heap_history.push(used_kb as f64);
        self.heap_sample_count = (self.heap_sample_count + 1).min(24);
    }

    fn samples(&self) -> &[f64] {
        &self.heap_history[self.heap_history.len().saturating_sub(self.heap_sample_count)..]
    }

    fn task_index(&self, name: &str) -> Option<usize> {
        self.tasks.iter().position(|t| t.name == name)
    }

    fn task_detail(&self, name: &str) -> Value {
        let Some(t) = self.tasks.iter().find(|t| t.name == name) else {
            return Value::object_from(vec![("present", Value::Bool(false))]);
        };
        Value::object_from(vec![
            ("present", Value::Bool(true)),
            ("module", Value::Str(t.module.clone())),
            ("hz", Value::Num(t.hz.into())),
            ("runs", Value::Num(t.runs as f64)),
            ("paused", Value::Bool(t.paused)),
            ("last", t.last.map_or(Value::Null, Value::Num)),
            ("fault", Value::Bool(t.fault)),
        ])
    }
}

/// OpenUI host callbacks backed by live Xenon telemetry.
struct XenonHost<'a> {
    hw: &'a ShellHardware,
    now_ms: u64,
    context: &'a mut OuiContext,
    events: &'a [String],
}

impl KernelHost for XenonHost<'_> {
    fn query(&mut self, name: &str, args: &Value) -> Option<Value> {
        match name {
            "sys.mem" => {
                let used_kb = self.hw.heap_used_kb;
                let total_kb = self.hw.heap_cap_kb;
                Some(Value::object_from(vec![
                    ("used_kb", Value::Num(used_kb as f64)),
                    ("total_kb", Value::Num(total_kb as f64)),
                    ("free_kb", Value::Num(total_kb.saturating_sub(used_kb) as f64)),
                    ("ram_mb", Value::Num(self.hw.ram_mib as f64)),
                    (
                        "history",
                        Value::Array(self.context.samples().iter().map(|&v| Value::Num(v)).collect()),
                    ),
                ]))
            }
            "sys.info" | "sys.ticks" => Some(Value::object_from(vec![
                ("ticks", Value::Num((self.now_ms / 10) as f64)),
                ("uptime_s", Value::Num((self.now_ms / 1000) as f64)),
                ("pit_hz", Value::Num(self.hw.timer_hz as f64)),
                ("irqs", Value::Num(0.0)),
                ("drivers", Value::Num(self.context.drivers.len() as f64)),
                ("modules", Value::Num(self.context.modules.len() as f64)),
                ("tasks", Value::Num(self.context.tasks.len() as f64)),
                ("speaker_hz", Value::Num(pcspeaker::current_hz() as f64)),
            ])),
            "sys.hw" => Some(Value::object_from(vec![
                ("cpus_online", Value::Num(self.hw.cpu_online as f64)),
                ("cpus_total", Value::Num(self.hw.cpu_total as f64)),
                ("usb_present", Value::Bool(self.hw.usb_ports > 0)),
                ("usb_ports", Value::Num(self.hw.usb_ports as f64)),
                ("usb_connected", Value::Num(self.hw.usb_connected as f64)),
                ("usb_ver", Value::Str("ohci 1.0".into())),
                ("ac97", Value::Bool(false)),
                ("hda", Value::Bool(false)),
                ("audio_name", Value::Str(self.hw.audio_name.clone())),
                ("audio_rate", Value::Num(48000.0)),
            ])),
            "sys.task" => {
                let name = args.get_field("name").as_str().unwrap_or("").to_string();
                Some(self.context.task_detail(&name))
            }
            "sys.tasks" => Some(Value::Array(
                self.context
                    .tasks
                    .iter()
                    .map(|t| Value::Str(format!("{} ({})", t.name, t.hz)))
                    .collect(),
            )),
            "sys.pci" => {
                let vendors: Vec<Value> = self.context.drivers.iter().map(|d| Value::Str(d.clone())).collect();
                let classes: Vec<Value> = self.context.drivers.iter().map(|_| Value::Str("Xenon SoC".into())).collect();
                let ids: Vec<Value> = self.context.drivers.iter().map(|d| Value::Str(d.clone())).collect();
                Some(Value::object_from(vec![
                    ("count", Value::Num(self.context.drivers.len() as f64)),
                    ("vendors", Value::Array(vendors)),
                    ("classes", Value::Array(classes)),
                    ("ids", Value::Array(ids)),
                ]))
            }
            "sys.events" => {
                let lines: Vec<Value> = self.events.iter().rev().take(32).map(|s| Value::Str(s.clone())).collect();
                Some(Value::object_from(vec![
                    ("lines", Value::Array(lines)),
                    ("count", Value::Num(self.events.len() as f64)),
                ]))
            }
            "sys.widgets" => Some(Value::object_from(vec![
                ("count", Value::Num(0.0)),
                ("ids", Value::Array(Vec::new())),
                ("labels", Value::Array(Vec::new())),
                ("values", Value::Array(Vec::new())),
            ])),
            "sys.procs" => {
                let names = vec![
                    Value::Str("xenon-shell".into()),
                    Value::Str("ouitasks".into()),
                ];
                Some(Value::object_from(vec![
                    ("pids", Value::Array(vec![Value::Str("1".into()), Value::Str("2".into())])),
                    ("names", Value::Array(names)),
                    ("rings", Value::Array(vec![Value::Str("Ring 0".into()), Value::Str("VM".into())])),
                    ("states", Value::Array(vec![Value::Str("Running".into()), Value::Str("Ready".into())])),
                    ("ticks", Value::Array(vec![Value::Str((self.now_ms / 10).to_string()), Value::Str("0".into())])),
                    ("syscalls", Value::Array(vec![Value::Str("0".into()), Value::Str("0".into())])),
                    ("switches", Value::Num(0.0)),
                    ("total_syscalls", Value::Num(0.0)),
                ]))
            }
            _ => None,
        }
    }

    fn syscall(&mut self, name: &str, args: &Value) -> Value {
        match name {
            "audio.play" => {
                let hz = args.get_field("hz").as_i64().clamp(30, 16000) as u32;
                let ms = args.get_field("ms").as_i64().clamp(10, 5000) as u32;
                let wave = args.get_field("wave").as_i64().clamp(0, 3) as u32;
                pcspeaker::set_enabled(true);
                pcspeaker::play_wave(hz, ms, wave);
                Value::object_from(vec![("ok", Value::Bool(true)), ("hz", Value::Num(hz.into()))])
            }
            "audio.stop" => {
                pcspeaker::stop_all();
                Value::Bool(true)
            }
            "task.pause" => {
                if let Some(n) = args.get_field("name").as_str().and_then(|n| self.context.task_index(n)) {
                    self.context.tasks[n].paused = true;
                }
                Value::Bool(true)
            }
            "task.resume" => {
                if let Some(n) = args.get_field("name").as_str().and_then(|n| self.context.task_index(n)) {
                    self.context.tasks[n].paused = false;
                }
                Value::Bool(true)
            }
            "task.rate" => {
                let hz = args.get_field("hz").as_i64().clamp(1, 100) as u32;
                if let Some(n) = args.get_field("name").as_str().and_then(|n| self.context.task_index(n)) {
                    self.context.tasks[n].hz = hz;
                }
                Value::Bool(true)
            }
            "task.stop" => {
                if let Some(n) = args.get_field("name").as_str() {
                    self.context.tasks.retain(|t| t.name != n);
                }
                Value::Bool(true)
            }
            "proc.spawn" => {
                let name = args.get_field("name").as_str().unwrap_or("worker").to_string();
                if self.context.tasks.iter().all(|t| t.name != name) {
                    self.context.tasks.push(VmTask {
                        name,
                        module: String::new(),
                        hz: 1,
                        runs: 0,
                        paused: false,
                        last: None,
                        fault: false,
                        last_tick: (self.now_ms / 10) as u32,
                    });
                }
                Value::Bool(true)
            }
            _ if self.context.custom_syscalls.contains_key(name) => {
                if let Some(vm) = self.context.custom_syscalls.get_mut(name) {
                    let mut host = NullCanvasHost;
                    let params = [
                        ("a", args.get_field("a").as_i64() as i32),
                        ("b", args.get_field("b").as_i64() as i32),
                    ];
                    if let Ok(v) = vm.run(&params, &mut host, 20_000) {
                        return Value::Num(v.into());
                    }
                }
                Value::Bool(true)
            }
            _ => Value::Bool(true),
        }
    }
}

struct NullCanvasHost;
impl openui_core::vm::HostCall for NullCanvasHost {
    fn ticks(&self) -> u32 {
        0
    }
    fn set_pixel(&mut self, _: i32, _: i32, _: u32) {}
    fn fill_rect(&mut self, _: i32, _: i32, _: i32, _: i32, _: u32) {}
    fn clear(&mut self, _: u32) {}
    fn beep(&mut self, hz: u32, ms: u32) {
        pcspeaker::play_tone(hz, ms);
    }
}

fn apply_mutations(
    context: &mut OuiContext,
    mutations: Vec<KernelMutation>,
    hud_lines: &mut Vec<String>,
) {
    for m in mutations {
        match m {
            KernelMutation::HardwareDriver { device, .. } => {
                if !context.drivers.iter().any(|d| d == &device) {
                    context.drivers.push(device.clone());
                }
                hud_lines.push(format!("HardwareDriver({device})"));
            }
            KernelMutation::KernelModule { name, kind, code } => match KuiVm::compile(&code) {
                Ok(vm) => {
                    context.modules.insert(name.clone(), vm);
                    hud_lines.push(format!("KernelModule({name}, {kind})"));
                }
                Err(_) => {
                    hud_lines.push(format!("Compile error in module {name}"));
                }
            },
            KernelMutation::SyscallDef { name, code, .. } => {
                if let Ok(vm) = KuiVm::compile(&code) {
                    context.custom_syscalls.insert(name, vm);
                }
            }
            KernelMutation::KernelTask { name, hz, module } => {
                if let Some(i) = context.task_index(&name) {
                    context.tasks[i].hz = hz.clamp(1, 100);
                    context.tasks[i].module = module;
                } else {
                    context.tasks.push(VmTask {
                        name: name.clone(),
                        module,
                        hz: hz.clamp(1, 100),
                        runs: 0,
                        paused: false,
                        last: None,
                        fault: false,
                        last_tick: 0,
                    });
                }
                hud_lines.push(format!("KernelTask({name})"));
            }
            KernelMutation::Theme { bg, surface, accent, text } => {
                let _ = (bg, surface, accent, text);
            }
            KernelMutation::FsWrite { .. } | KernelMutation::Summary(_) => {}
        }
    }
}

#[derive(Clone, Debug)]
enum ShellAction {
    RunInput(FieldView),
    RunSubmit,
    Close,
    ConfirmPower,
    PlayChord,
    OpenSynth,
    OpenExample(&'static str),
    ClearEvents,
    SysTab(usize),
    ClockShift(i64),
    OpenUi(HitKind),
    OpenShellKind(WinKind),
    WifiSelect(usize),
    WifiRescan,
    WifiConnect,
    WifiDisconnect,
    WifiPing,
    WifiFetch,
    WifiField(u8),
}

#[derive(Clone)]
struct ShellHit {
    rect: Rect,
    kind: ShellAction,
}

struct WindowView {
    id: usize,
    chrome: WindowChromeRects,
    hits: Vec<ShellHit>,
}

pub struct ShellInput {
    pub mouse: MouseState,
    /// Relative USB detents for this frame, positive toward older lines.
    pub wheel: i32,
    pub keys: Vec<KeyEvent>,
    pub now_ms: u64,
}

pub struct Shell {
    chrome_style: ChromeStyle,
    windows: Vec<ShellWindow>,
    next_id: usize,
    area: Rect,
    menu: Option<ShellMenu>,
    active_tabs: BTreeMap<String, String>,
    oui_ctx: OuiContext,
    prompt_input: String,
    last_run_quick: [Rect; 4],
    prompt_focused: bool,
    prompt_edit: TextEdit,
    run_feedback: Option<RunFeedback>,
    text_edit: TextEdit,
    text_focus: Option<(usize, String)>,
    text_drag: Option<(usize, FieldView, i32)>,
    control_focus: Option<(usize, String)>,
    pressed: Option<(usize, i32, i32)>,
    pressed_start: bool,
    pressed_task: Option<usize>,
    dragging_win: Option<(usize, i32, i32)>,
    resizing_win: Option<(usize, i32, i32)>,
    dragging_slider: Option<SliderDrag>,
    prev_left: bool,
    prev_right: bool,
    prev_middle: bool,
    sys_page: usize,
    hud_lines: Vec<String>,
    hud_status: String,
    events: Vec<String>,
    boot_console: BootConsole,
    usb: super::usb_browser::Browser,
    terminal_lines: Vec<String>,
    terminal_input: String,
    terminal_edit: TextEdit,
    terminal_history: Vec<String>,
    terminal_hist_idx: usize,
    clock_offset_secs: i64,
    now_ms: u64,
    pending_power: Option<PowerAction>,
    boot_hardware: ShellHardware,
    wifi_bridge: alloc::boxed::Box<dyn WifiBridge>,
    wifi_sel: usize,
    wifi_pass: String,
    wifi_ssid_field: String,
    wifi_url: String,
    wifi_field: u8,
    wifi_edit: TextEdit,
    wifi_msg: String,
}

impl Shell {
    pub fn new(width: i32, height: i32, style: ChromeStyle, hw: ShellHardware, console: BootConsole) -> Self {
        let taskbar_h = style.taskbar_height();
        let area = Rect::new(0, 0, width, (height - taskbar_h).max(1));
        let mut shell = Self {
            chrome_style: style,
            windows: Vec::new(),
            next_id: 1,
            area,
            menu: None,
            active_tabs: BTreeMap::new(),
            oui_ctx: OuiContext::new(hw.drivers.clone(), hw.heap_used_kb),
            prompt_input: String::new(),
            last_run_quick: [Rect::new(0, 0, 0, 0); 4],
            prompt_focused: true,
            prompt_edit: TextEdit::default(),
            run_feedback: None,
            text_edit: TextEdit::default(),
            text_focus: None,
            text_drag: None,
            control_focus: None,
            pressed: None,
            pressed_start: false,
            pressed_task: None,
            dragging_win: None,
            resizing_win: None,
            dragging_slider: None,
            prev_left: false,
            prev_right: false,
            prev_middle: false,
            sys_page: 0,
            hud_lines: Vec::new(),
            hud_status: "Idle".into(),
            events: Vec::new(),
            boot_console: console,
            usb: super::usb_browser::Browser::new(None),
            terminal_lines: vec![
                format!("kui {} for Xbox 360 (powerpc64-be)", env!("CARGO_PKG_VERSION")),
                "Type 'help' for commands. OpenUI apps run natively on PowerPC.".into(),
            ],
            terminal_input: String::new(),
            terminal_edit: TextEdit::default(),
            terminal_history: Vec::new(),
            terminal_hist_idx: 0,
            clock_offset_secs: 0,
            now_ms: 0,
            pending_power: None,
            boot_hardware: hw,
            wifi_bridge: alloc::boxed::Box::new(NullWifiBridge),
            wifi_sel: 0,
            wifi_pass: String::new(),
            wifi_ssid_field: String::new(),
            wifi_url: String::from("http://192.168.1.1/"),
            wifi_field: 0,
            wifi_edit: TextEdit::default(),
            wifi_msg: String::new(),
        };
        shell.open_default_windows();
        shell
    }

    fn log_event(&mut self, msg: String) {
        if self.events.len() >= 128 {
            self.events.remove(0);
        }
        self.events.push(format!("[{:05}.{:02}] {}", self.now_ms / 1000, (self.now_ms / 10) % 100, msg));
    }

    #[allow(dead_code)] // Public inspection helper used by host UI tests.
    pub fn window_kind_labels(&self) -> Vec<&'static str> {
        self.windows.iter().map(|w| kind_label(w.kind)).collect()
    }

    #[allow(dead_code)] // Public Wi-Fi window entry point used by tests and external callers.
    pub fn open_wifi_window(&mut self) {
        self.open_shell(WinKind::Wifi);
    }

    pub fn set_storage(&mut self, media: Option<alloc::boxed::Box<dyn super::fat32::Media>>) {
        self.usb = super::usb_browser::Browser::new(media);
    }

    pub fn set_wifi_bridge(&mut self, bridge: alloc::boxed::Box<dyn WifiBridge>) {
        self.wifi_bridge = bridge;
    }

    pub fn push_external_log(&mut self, fb: &mut Framebuffer, line: &str) {
        self.boot_console.push(fb, line, None);
        self.log_event(line.into());
    }

    fn open_default_windows(&mut self) {
        self.open_shell(WinKind::Monitor);
        self.open_shell(WinKind::Run);
        self.open_app("system");
    }

    fn restart_shell(&mut self) {
        self.windows.clear();
        self.menu = None;
        self.active_tabs.clear();
        self.prompt_input.clear();
        self.prompt_edit.reset(0);
        self.run_feedback = None;
        self.text_focus = None;
        self.control_focus = None;
        self.oui_ctx.modules.clear();
        self.oui_ctx.tasks.clear();
        self.hud_lines.clear();
        self.hud_status = "Desktop restarted".into();
        self.open_default_windows();
        self.log_event("Desktop shell restarted".into());
    }

    pub fn take_pending_power(&mut self) -> Option<PowerAction> {
        self.pending_power.take()
    }

    fn open_window_by_name(&mut self, name: &str) {
        match name {
            "plasma" | "synth" | "pulse" | "dashboard" | "inspector" => self.launch_example(name),
            "system" => self.open_app("system"),
            "events" => self.open_shell(WinKind::Events),
            "wifi" => self.open_shell(WinKind::Wifi),
            _ => {}
        }
    }

    fn fit_rect(&self, mut rect: Rect) -> Rect {
        rect.w = rect.w.min(self.area.w).max(1);
        rect.h = rect.h.min(self.area.h).max(1);
        rect.x = rect.x.clamp(0, (self.area.w - rect.w).max(0));
        rect.y = rect.y.clamp(0, (self.area.h - rect.h).max(0));
        rect
    }

    fn center_window(&self, width: i32, height: i32) -> Rect {
        Rect::new(
            ((self.area.w - width) / 2).max(0),
            ((self.area.h - height) / 2).max(0),
            width,
            height,
        )
    }

    fn create_window(&mut self, kind: WinKind, title: &str, rect: Rect) -> ShellWindow {
        let id = self.next_id;
        self.next_id += 1;
        ShellWindow {
            id,
            kind,
            title: title.into(),
            rect: self.fit_rect(rect),
            restore_rect: None,
            minimized: false,
            pinned_name: None,
            body_text: String::new(),
            oui: None,
            scrollback: 0,
        }
    }

    fn active_id(&self) -> Option<usize> {
        self.windows.iter().rev().find(|w| !w.minimized).map(|w| w.id)
    }

    fn focus(&mut self, id: usize) {
        if let Some(i) = self.windows.iter().position(|w| w.id == id) {
            let mut win = self.windows.remove(i);
            win.minimized = false;
            self.prompt_focused = win.kind == WinKind::Run;
            if self.prompt_focused {
                self.control_focus = None;
            }
            self.windows.push(win);
        }
    }

    fn cycle_windows(&mut self) {
        if self.windows.len() < 2 {
            return;
        }
        let active = self.active_id();
        let len = self.windows.len();
        if let Some(pos) = self.windows.iter().position(|w| Some(w.id) == active) {
            for step in 1..=len {
                let idx = (pos + step) % len;
                if !self.windows[idx].minimized {
                    let id = self.windows[idx].id;
                    self.focus(id);
                    break;
                }
            }
        }
    }

    fn sync_focus(&mut self) {
        self.prompt_focused = self
            .windows
            .iter()
            .rev()
            .find(|w| !w.minimized)
            .is_some_and(|w| w.kind == WinKind::Run);
        if self.prompt_focused {
            self.control_focus = None;
        }
    }

    fn minimize(&mut self, id: usize) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            w.minimized = true;
        }
        self.sync_focus();
    }

    fn maximize_or_restore(&mut self, id: usize) {
        if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
            if let Some(normal) = w.restore_rect.take() {
                w.rect = normal;
            } else {
                w.restore_rect = Some(w.rect);
                w.rect = self.area;
            }
        }
    }

    fn close(&mut self, id: usize) {
        if self.windows.iter().any(|w| w.id == id && w.kind == WinKind::Terminal) {
            self.usb.cancel();
        }
        let closing_wifi = self.windows.iter().any(|w| w.id == id && w.kind == WinKind::Wifi);
        self.windows.retain(|w| w.id != id);
        if closing_wifi {
            self.wifi_pass.clear();
            self.wifi_field = 0;
        }
        if self.text_focus.as_ref().is_some_and(|(w, _)| *w == id) {
            self.text_focus = None;
        }
                let prefix = format!("w{id}_");
        self.active_tabs.retain(|k, _| !k.starts_with(&prefix));
        self.dragging_win = None;
        self.resizing_win = None;
        self.dragging_slider = None;
        self.pressed = None;
        self.sync_focus();
    }

    fn open_shell(&mut self, kind: WinKind) {
        self.menu = None;
        if let Some(id) = self.windows.iter().find(|w| w.kind == kind).map(|w| w.id) {
            self.focus(id);
            return;
        }
        let initial = || {
            compact::initial_windows(
                self.area.h,
                SYS_WINDOW_WIDTH,
                SYS_WINDOW_HEIGHT,
                SYS_MIN_HEIGHT,
            )
        };
        let (title, rect) = match kind {
            WinKind::Run if self.chrome_style == ChromeStyle::Compact => ("Run", initial().1),
            WinKind::Run => ("Run", Rect::new(116, 434, 540, 174)),
            WinKind::System => ("System", initial().0),
            WinKind::Monitor => ("OpenUI", Rect::new(self.area.w - 416, 24, 400, 290)),
            WinKind::Terminal => ("Terminal", self.center_window(684, 420)),
            WinKind::Events => ("Event Recorder", self.center_window(660, 420)),
            WinKind::About => ("About kui", self.center_window(512, 324)),
            WinKind::Info => ("Information", self.center_window(520, 240)),
            WinKind::Power(a) => (a.label(), self.center_window(416, 151)),
            WinKind::OpenUi => return,
            WinKind::Wifi => ("Wi-Fi", self.center_window(740, 560)),
        };
        let win = self.create_window(kind, title, rect);
        self.shell_push(win, kind == WinKind::Run);
        if kind == WinKind::Wifi && self.wifi_bridge.networks().is_empty() {
            self.wifi_bridge.rescan();
        }
    }

    fn shell_push(&mut self, win: ShellWindow, prompt_focus: bool) {
        let kind = win.kind;
        self.windows.push(win);
        self.prompt_focused = prompt_focus;
        self.log_event(format!("Opened {} window", kind_label(kind)));
    }

    fn open_app(&mut self, name: &str) {
        if name == "system" {
            self.open_shell(WinKind::System);
            return;
        }
        if name == "events" {
            self.open_shell(WinKind::Events);
            return;
        }
        if name == "linux-demo" {
            self.open_info(
                "Linux Program",
                "x86-64 Linux ELF programs run on PC CPUs only.\n\nThis console runs PowerPC64 natively. All OpenUI apps, the desktop shell, sound, and USB input are native PowerPC code.",
            );
            return;
        }
        if name == "openui3d" {
            // OpenUI 3D on x86 uses Ring-3 + OpenGL; offer the native OpenUI Plasma/Dashboard suite.
            self.open_info(
                "OpenUI 3D",
                "The PC OpenUI 3D viewer requires x86-64 userland + OpenGL.\n\nNative OpenUI examples (Plasma, Synth, Pulse, Hardware) are available in Start -> Apps.",
            );
            return;
        }
        self.open_shell(WinKind::System);
    }

    fn open_info(&mut self, title: &str, text: &str) {
        self.menu = None;
        let mut win = self.create_window(WinKind::Info, title, self.center_window(540, 230));
        win.body_text = text.into();
        self.shell_push(win, false);
    }

    fn place_app(&self, rect: Rect) -> Rect {
        let mut r = self.fit_rect(rect);
        if let Some(run) = self.windows.iter().find(|w| w.kind == WinKind::Run && !w.minimized) {
            let d = run.rect;
            if r.intersect(d).is_some() {
                if r.h + 6 <= d.y {
                    r.y = d.y - r.h - 6;
                } else if r.w + 6 <= self.area.w - d.x - d.w {
                    r.x = d.x + d.w + 6;
                } else if r.h <= d.y {
                    r.y = 0;
                }
            }
        }
        r
    }

    fn launch_oui(&mut self, title: &str, source: &str, pinned: Option<&str>) {
        self.menu = None;
        if let Some(name) = pinned {
            if let Some(id) = self
                .windows
                .iter()
                .find(|w| w.pinned_name.as_deref() == Some(name))
                .map(|w| w.id)
            {
                self.focus(id);
                return;
            }
        }
        let mut win = self.create_window(WinKind::OpenUi, title, Rect::new(160, 56, 540, 380));
        let mut state = OpenUiState {
            parser: StreamingParser::new(),
            runtime: Runtime::new(),
            fit_content: true,
            error: None,
        };
        state.runtime.set_streaming(false);
        if let Err(e) = state.parser.push_chunk(source).and_then(|_| state.parser.finish()) {
            state.error = Some(format!("{e}"));
        } else {
            let eval = {
                let mut host = XenonHost {
                    hw: &self.boot_hardware,
                    now_ms: self.now_ms,
                    context: &mut self.oui_ctx,
                    events: &self.events,
                };
                state.runtime.evaluate(&state.parser.program, &mut host)
            };
            match eval {
                Ok(mut result) => {
                    apply_mutations(
                        &mut self.oui_ctx,
                        core::mem::take(&mut result.new_mutations),
                        &mut self.hud_lines,
                    );
                    if let Some(root) = result.root.as_ref().filter(|n| n.kind == "Window") {
                        if let Some(t) = root.str_arg(0) {
                            win.title = t.into();
                        }
                        if let Some(w) = root.num_arg(1) {
                            win.rect.w = (w as i32).clamp(320, 900).min(self.area.w);
                        }
                        if let Some(h) = root.num_arg(2) {
                            win.rect.h = (h as i32).clamp(96, self.area.h.max(96)).min(self.area.h);
                        }
                    }
                }
                Err(e) => state.error = Some(format!("{e}")),
            }
        }
        win.oui = Some(state);
        win.pinned_name = pinned.map(String::from);
        win.rect = self.place_app(win.rect);
        self.shell_push(win, false);
    }

    fn launch_example(&mut self, slug: &str) {
        if let Some(src) = example_source(slug) {
            let label = OUI_EXAMPLES
                .iter()
                .find(|(_, id, _)| *id == slug)
                .map_or(slug, |(l, _, _)| *l);
            self.launch_oui(label, src, None);
        }
    }

    fn run_prompt_command(&mut self, text: &str) {
        let cmd = text.trim();
        if cmd.is_empty() {
            return;
        }
        self.log_event(format!("Run: {cmd}"));
        let lower = cmd.to_ascii_lowercase();
        match lower.as_str() {
            "plasma" => self.launch_example("plasma"),
            "synth" => self.launch_example("synth"),
            "pulse" => self.launch_example("pulse"),
            "hardware" | "inspector" => self.launch_example("dashboard"),
            "dashboard" => self.launch_example("dashboard"),
            "workers" => self.launch_example("inspector"),
            "/stopwatch" | "stopwatch" => self.open_info("Stopwatch", "Native stopwatch on PowerPC timebase is tracked in the Clock tab of System."),
            "theme" | "classic" => {
                self.chrome_style = ChromeStyle::Classic;
            }
            "compact" => self.chrome_style = ChromeStyle::Compact,
            "help" | "/help" => self.open_shell(WinKind::Terminal),
            "wifi" | "wireless" => self.open_shell(WinKind::Wifi),
            _ if cmd.starts_with('/') => {
                self.open_info("Command", "Commands for the PC assistant are not connected on PowerPC. Try 'plasma', 'synth', 'hardware', 'pulse', or 'theme'.");
            }
            _ => {
                // Look for an embedded OpenUI example by label or exact OpenUI Window source.
                if let Some((_, _, src)) = OUI_EXAMPLES.iter().find(|(l, _, _)| l.eq_ignore_ascii_case(cmd)) {
                    let src_copy = *src;
                    self.launch_oui(cmd, src_copy, None);
                } else if cmd.starts_with("Window(") || cmd.starts_with("root") {
                    self.launch_oui("OpenUI", cmd, None);
                } else {
                    self.run_feedback = Some(RunFeedback::Error("Try Plasma, Synth, Hardware, or Theme".into()));
                }
            }
        }
    }

    fn submit_run(&mut self) {
        let text = self.prompt_input.clone();
        if text.trim().is_empty() {
            self.run_feedback = Some(RunFeedback::Error("Enter a command or choose an example".into()));
            return;
        }
        self.run_feedback = Some(RunFeedback::Waiting("Running..."));
        self.run_prompt_command(&text);
        if self.chrome_style == ChromeStyle::Compact {
            self.prompt_input.clear();
            self.prompt_edit.reset(0);
        }
        if self.run_feedback.is_none() || matches!(self.run_feedback, Some(RunFeedback::Waiting(_))) {
            self.run_feedback = None;
        }
    }

    fn clock_string(&self, base: &str) -> String {
        // Apply user offset (minutes/hours) to HH:MM:SS in base string.
        let parts: Vec<&str> = base.split(':').collect();
        if parts.len() != 3 {
            return base.into();
        }
        let (Ok(h), Ok(m), Ok(s)) = (
            parts[0].parse::<i64>(),
            parts[1].parse::<i64>(),
            parts[2].parse::<i64>(),
        ) else {
            return base.into();
        };
        let total = ((h * 3600 + m * 60 + s + self.clock_offset_secs) % 86_400 + 86_400) % 86_400;
        format!("{:02}:{:02}:{:02}", total / 3600, (total % 3600) / 60, total % 60)
    }

    fn update_telemetry(&mut self, mut hw: ShellHardware) -> ShellHardware {
        hw.clock_hms = self.clock_string(&hw.clock_hms);
        self.boot_hardware = hw.clone();
        self
            .oui_ctx
            .record_heap(hw.heap_used_kb);
        let now_ticks = (self.now_ms / 10) as u32;
        let mut to_run: Vec<(usize, String)> = Vec::new();
        for (i, t) in self.oui_ctx.tasks.iter().enumerate() {
            if !t.paused && t.hz > 0 && now_ticks.wrapping_sub(t.last_tick) >= (100 / t.hz).max(1) {
                to_run.push((i, t.module.clone()));
            }
        }
        for (i, modname) in to_run {
            let mut host = NullCanvasHost;
            let result: Result<i32, ()> = if let Some(vm) = self.oui_ctx.modules.get_mut(&modname) {
                let dt = (now_ticks.wrapping_sub(self.oui_ctx.tasks[i].last_tick)) as i32;
                vm.run(&[("w", 1), ("h", 1), ("t", now_ticks as i32), ("p", dt), ("mx", 0), ("my", 0)], &mut host, 20_000)
                    .map_err(|_| ())
            } else {
                Err(())
            };
            self.oui_ctx.tasks[i].last_tick = now_ticks;
            self.oui_ctx.tasks[i].runs += 1;
            match result {
                Ok(v) => {
                    self.oui_ctx.tasks[i].last = Some(f64::from(v));
                    self.oui_ctx.tasks[i].fault = false;
                }
                Err(()) => {
                    self.oui_ctx.tasks[i].fault = true;
                }
            }
        }
        hw
    }

    pub fn animating(&self) -> bool {
        !self.oui_ctx.tasks.is_empty()
            || self.windows.iter().any(|w| !w.minimized && w.kind == WinKind::OpenUi)
    }

    pub fn render_and_interact(&mut self, fb: &mut Framebuffer, input: &ShellInput, hw: ShellHardware) {
        self.now_ms = input.now_ms;
        self.area = Rect::new(0, 0, fb.width, (fb.height - self.chrome_style.taskbar_height()).max(1));
        let hw = self.update_telemetry(hw);
        fb.set_text_face(match self.chrome_style {
            ChromeStyle::Compact => TextFace::Compact,
            ChromeStyle::Classic => TextFace::Bitmap,
        });

        if self.boot_console.visible() {
            self.boot_console.scroll_lines(input.wheel.saturating_mul(-WHEEL_ROWS));
            for key in &input.keys {
                match key {
                    KeyEvent::Escape | KeyEvent::F1 => self.boot_console.navigate(Navigation::Close),
                    KeyEvent::Up | KeyEvent::PageUp => self.boot_console.navigate(Navigation::Older),
                    KeyEvent::Down | KeyEvent::PageDown => self.boot_console.navigate(Navigation::Newer),
                    _ => {}
                }
            }
            self.boot_console.render(fb);
            self.prev_left = input.mouse.left;
            return;
        }

        for &key in &input.keys {
            self.handle_key(key, &hw);
        }

        let mouse = input.mouse;
        let down = mouse.left && !self.prev_left;
        let up = !mouse.left && self.prev_left;
        let right_down = mouse.right && !self.prev_right;
        let middle_down = mouse.middle && !self.prev_middle;
        self.prev_left = mouse.left;
        self.prev_right = mouse.right;
        self.prev_middle = mouse.middle;
        if middle_down && mouse.y < self.area.h && self.menu.is_none() {
            self.cycle_windows();
        }

        if mouse.left || up {
            self.drag(mouse);
        }

        let chrome_pal = self.chrome_style.palette(Win95Palette::default());
        draw_desktop(fb, &chrome_pal);

        let desktop_input = mouse.y < self.area.h && self.menu.is_none();
        let target_win = if desktop_input {
            self.windows
                .iter()
                .rev()
                .find(|w| !w.minimized && w.rect.contains(mouse.x, mouse.y))
                .map(|w| w.id)
        } else {
            None
        };
        let icon_click = down && desktop_input && target_win.is_none();
        self.desktop_icons(fb, mouse, icon_click);
        if right_down && desktop_input && target_win.is_none() {
            self.toggle_start(false);
        }
        if icon_click {
            // Icons may open or focus windows.
        }

        let active = self.active_id();
        let mut input_view: Option<WindowView> = None;
        for i in 0..self.windows.len() {
            if self.windows[i].minimized {
                continue;
            }
            let id = self.windows[i].id;
            let pointed = desktop_input && target_win == Some(id);
            let view = self.draw_window(fb, i, input, active == Some(id), pointed, &hw);
            if (down || up) && desktop_input && target_win == Some(id) {
                input_view = Some(view);
            }
        }

        if down {
            self.text_focus = None;
        }
        if let Some(view) = input_view {
            self.window_input(view, mouse, down, up);
        }
        if up {
            self.pressed = None;
            self.dragging_win = None;
            self.resizing_win = None;
            self.dragging_slider = None;
            self.text_drag = None;
        }
        if let Some((title, src)) = self.wifi_bridge.take_fetched_oui() {
            self.launch_oui(&title, &src, None);
        }
        self.draw_taskbar(fb, input, down, up, &hw);
    }

    fn wifi_connect_selected(&mut self) {
        let aps = self.wifi_bridge.networks();
        if aps.is_empty() || self.wifi_sel >= aps.len() {
            self.wifi_msg = "Select a network from the list first".into();
            return;
        }
        let ssid = self.wifi_ssid_field.trim().to_string();
        if ssid.is_empty() && aps[self.wifi_sel].ssid == "<hidden>" {
            self.wifi_msg = "Enter the hidden network's SSID in the SSID field".into();
            self.wifi_field = 1;
            return;
        }
        let idx = self.wifi_sel;
        if !aps[idx].is_open && (self.wifi_pass.len() < 8 || self.wifi_pass.len() > 63) {
            self.wifi_msg = "WPA2 password must be 8..63 characters".into();
            self.wifi_field = 2;
            self.wifi_edit.reset(self.wifi_pass.len());
            return;
        }
        let mut pass = core::mem::take(&mut self.wifi_pass);
        let res = self.wifi_bridge.connect(idx, &ssid, &pass);
        match res {
            Ok(()) => {
                pass.clear();
                self.wifi_pass.clear();
                self.wifi_field = 0;
                self.wifi_msg = "Connecting (progress also appears on F1)".into();
            }
            Err(e) => {
                // Restore typed password and keep focus so user can correct and retry.
                self.wifi_pass = pass;
                if !aps[idx].is_open {
                    self.wifi_field = 2;
                    self.wifi_edit.reset(self.wifi_pass.len());
                }
                self.wifi_msg = e;
            }
        }
    }

    fn wifi_fetch_action(&mut self) {
        let url = self.wifi_url.trim().to_string();
        self.wifi_field = 0;
        self.wifi_msg = match self.wifi_bridge.fetch_url(&url) {
            Ok(()) => "Fetching OpenUI from URL...".into(),
            Err(e) => e,
        };
    }

    fn wifi_key(&mut self, key: KeyEvent) -> bool {
        let Some(id) = self.active_id() else { return false; };
        if !self.windows.iter().any(|w| w.id == id && w.kind == WinKind::Wifi) {
            return false;
        }
        if self.wifi_field != 0 {
            match key {
                KeyEvent::Escape => {
                    self.wifi_field = 0;
                    return true;
                }
                KeyEvent::Enter => {
                    match self.wifi_field {
                        1 => {
                            self.wifi_field = 2;
                            self.wifi_edit.reset(self.wifi_pass.len());
                        }
                        2 => self.wifi_connect_selected(),
                        _ => self.wifi_fetch_action(),
                    }
                    return true;
                }
                KeyEvent::Tab => {
                    self.wifi_field = match self.wifi_field {
                        1 => 2,
                        2 => 3,
                        _ => 1,
                    };
                    let len = match self.wifi_field {
                        1 => self.wifi_ssid_field.len(),
                        2 => self.wifi_pass.len(),
                        _ => self.wifi_url.len(),
                    };
                    self.wifi_edit.reset(len);
                    return true;
                }
                _ => {
                    match self.wifi_field {
                        1 => self.wifi_edit.key(&mut self.wifi_ssid_field, key, 32),
                        2 => self.wifi_edit.key(&mut self.wifi_pass, key, 63),
                        _ => self.wifi_edit.key(&mut self.wifi_url, key, 200),
                    };
                    return true;
                }
            }
        }
        match key {
            KeyEvent::Up | KeyEvent::Down => {
                let n = self.wifi_bridge.networks().len();
                if n > 0 {
                    self.wifi_sel = if key == KeyEvent::Up {
                        (self.wifi_sel + n - 1) % n
                    } else {
                        (self.wifi_sel + 1) % n
                    };
                    let aps = self.wifi_bridge.networks();
                    self.wifi_ssid_field = aps[self.wifi_sel].ssid.clone();
                    if self.wifi_ssid_field == "<hidden>" {
                        self.wifi_ssid_field.clear();
                    }
                }
                true
            }
            KeyEvent::Enter => {
                let aps = self.wifi_bridge.networks();
                if self.wifi_sel < aps.len() && aps[self.wifi_sel].is_open {
                    self.wifi_connect_selected();
                } else {
                    self.wifi_field = 2;
                    self.wifi_edit.reset(self.wifi_pass.len());
                }
                true
            }
            _ => false,
        }
    }

    fn draw_wifi(
        &mut self,
        fb: &mut Framebuffer,
        body: Rect,
        style: ControlStyle,
        input: &mut ControlInput<'_>,
        hits: &mut Vec<ShellHit>,
        active: bool,
    ) {
        let p = style.palette;
        fb.fill_rect(body.x, body.y, body.w, body.h, p.face);
        let pad = 12;
        let x = body.x + pad;
        let w = (body.w - 2 * pad).max(120);
        let lh = fb.text_face().line_height();
        let st = self.wifi_bridge.status();
        let aps = self.wifi_bridge.networks();
        if self.wifi_sel >= aps.len() && !aps.is_empty() {
            self.wifi_sel = aps.len() - 1;
        }

        let mut y = body.y + 6;
        let busy_tag = if st.busy { " (busy)" } else { "" };
        fb.draw_text_clipped(x, y, w, &alloc::format!("Wi-Fi: {}{} — {}", st.phase, busy_tag, st.detail), p.text, false);
        y += lh + 4;
        let link_tag = alloc::format!(
            "L2 {} / port {}",
            if st.l2_connected { "up" } else { "down" },
            if st.authorized { "open" } else { "locked" }
        );
        let ping_part = if !st.ping_note.is_empty() { st.ping_note.clone() } else if st.connected { String::from("IP lease active") } else { String::new() };
        let net_line = alloc::format!(
            "{} | IP {} | GW {} | DNS {} {}",
            link_tag, st.ip_text, st.gateway_text, st.dns_text, ping_part
        );
        fb.draw_text_clipped(x, y, w, &net_line, p.muted, false);
        y += lh + 6;

        // AP list well (up to 7 rows visible around selection).
        let list_h = 7 * (lh + 3) + 8;
        let list_rect = Rect::new(x, y, w, list_h);
        style.well(fb, list_rect, if style.is_compact() { p.field_bg } else { p.field_bg });
        let row_h = lh + 3;
        let max_rows = 7usize;
        let start = if aps.len() > max_rows {
            self.wifi_sel.saturating_sub(max_rows - 1).min(aps.len() - max_rows)
        } else {
            0
        };
        for (vis, idx) in (start..(start + max_rows).min(aps.len())).enumerate() {
            let ap = &aps[idx];
            let r = Rect::new(list_rect.x + 3, list_rect.y + 4 + vis as i32 * row_h, list_rect.w - 6, row_h);
            let selected = idx == self.wifi_sel;
            if selected {
                fb.fill_rect(r.x, r.y, r.w, r.h, p.face);
                fb.fill_rect(r.x, r.y, 3, r.h, p.accent);
            }
            let label = alloc::format!(
                "ch {:2}  {:4} dBm  {:11} {}",
                ap.channel, ap.rssi_dbm, ap.security_label, ap.ssid
            );
            fb.draw_text_clipped(r.x + 7, r.y + 1, r.w - 10, &label, p.text, selected);
            hits.push(ShellHit { rect: r, kind: ShellAction::WifiSelect(idx) });
        }
        if aps.is_empty() {
            fb.draw_text_clipped(list_rect.x + 8, list_rect.y + 8, list_rect.w - 16, "No networks listed yet — press Rescan (radio firmware must have booted at startup).", p.muted, false);
        }
        y += list_h + 8;

        // Action buttons row.
        self.sys_button_row(
            fb,
            style,
            input,
            hits,
            Rect::new(x, y, w, compact::ACTION_HEIGHT),
            &[
                ("Rescan", "@wifi-rescan", ShellAction::WifiRescan),
                ("Connect", "@wifi-connect", ShellAction::WifiConnect),
                ("Disconnect", "@wifi-disc", ShellAction::WifiDisconnect),
                ("Ping gateway", "@wifi-ping", ShellAction::WifiPing),
            ],
        );
        y += compact::ACTION_HEIGHT + 8;

        // Two text fields side by side: SSID override and password.
        let half = (w - 12) / 2;
        let ssid_label_w = fb.text_width("SSID: ", false) + 4;
        let ssid_r = Rect::new(x + ssid_label_w, y, (half - ssid_label_w).max(60), 24);
        fb.draw_text_clipped(x, y + 4, ssid_label_w, "SSID:", p.muted, false);
        style.field(fb, ssid_r, ControlState { focused: active && self.wifi_field == 1, ..ControlState::default() });
        let caret_on = self.now_ms / 400 % 2 == 0;
        paint_field(
            fb,
            ssid_r,
            &self.wifi_ssid_field,
            p.text,
            style.edit_colors(),
            if active && self.wifi_field == 1 { Some(&self.wifi_edit) } else { None },
            caret_on,
        );
        hits.push(ShellHit { rect: Rect::new(x, y, half, 24), kind: ShellAction::WifiField(1) });

        let px = x + half + 12;
        let pass_label_w = fb.text_width("Pass: ", false) + 4;
        let pass_r = Rect::new(px + pass_label_w, y, (half - pass_label_w).max(60), 24);
        fb.draw_text_clipped(px, y + 4, pass_label_w, "Pass:", p.muted, false);
        let masked = "*".repeat(self.wifi_pass.chars().count());
        style.field(fb, pass_r, ControlState { focused: active && self.wifi_field == 2, ..ControlState::default() });
        paint_field(
            fb,
            pass_r,
            &masked,
            p.text,
            style.edit_colors(),
            if active && self.wifi_field == 2 { Some(&self.wifi_edit) } else { None },
            caret_on,
        );
        hits.push(ShellHit { rect: Rect::new(px, y, half, 24), kind: ShellAction::WifiField(2) });
        y += 30;

        // HTTP OpenUI URL row.
        let fetch_w = 76;
        let url_label_w = fb.text_width("URL: ", false) + 4;
        let url_r = Rect::new(x + url_label_w, y, (w - url_label_w - fetch_w - 8).max(60), 24);
        fb.draw_text_clipped(x, y + 4, url_label_w, "URL:", p.muted, false);
        style.field(fb, url_r, ControlState { focused: active && self.wifi_field == 3, ..ControlState::default() });
        paint_field(
            fb,
            url_r,
            &self.wifi_url,
            p.text,
            style.edit_colors(),
            if active && self.wifi_field == 3 { Some(&self.wifi_edit) } else { None },
            caret_on,
        );
        hits.push(ShellHit { rect: url_r, kind: ShellAction::WifiField(3) });
        self.paint_button(
            fb,
            style,
            input,
            hits,
            Rect::new(url_r.x + url_r.w + 8, y, fetch_w, 24),
            "Fetch",
            "@wifi-fetch-btn",
            ButtonRole::Normal,
            Some(ShellAction::WifiFetch),
        );
        y += 32;

        if !self.wifi_msg.is_empty() {
            fb.draw_text_clipped(x, y, w, &self.wifi_msg, p.accent, false);
            y += lh + 4;
        }
        if !st.fetch_note.is_empty() {
            fb.draw_text_clipped(x, y, w, &st.fetch_note, p.muted, false);
        }
    }

    fn handle_key(&mut self, key: KeyEvent, _hw: &ShellHardware) {
        if key == KeyEvent::F1 {
            if self.boot_console.visible() {
                self.boot_console.navigate(Navigation::Close);
            } else {
                self.boot_console.navigate(Navigation::Open);
            }
            return;
        }
        if self.wifi_key(key) {
            return;
        }
        if self.edit_text_field(key) {
            return;
        }
        if self.menu.is_some() {
            if self.menu_key(key) {
                return;
            }
        }
        if self.terminal_key(key) {
            return;
        }
        // Power confirm shortcut 'Y' (matches draw_power_dialog hint).
        if matches!(key, KeyEvent::Char('y' | 'Y')) && self.active_power_id().is_some() {
            self.execute_power_dialog();
            return;
        }
        match key {
            KeyEvent::Super => self.toggle_start(true),
            KeyEvent::F5 => self.restart_shell(),
            KeyEvent::F2 => {
                if let Some(id) = self.windows.iter().find(|w| w.kind == WinKind::Monitor && !w.minimized).map(|w| w.id) {
                    self.close(id);
                } else {
                    self.open_shell(WinKind::Monitor);
                }
            }
            KeyEvent::Escape => {
                self.control_focus = None;
                self.text_focus = None;
                self.prompt_focused = false;
                self.menu = None;
            }
            KeyEvent::Char('/') | KeyEvent::Tab if !self.prompt_focused => {
                self.control_focus = None;
                self.open_shell(WinKind::Run);
            }
            KeyEvent::Enter if self.prompt_focused => self.submit_run(),
            key if self.prompt_focused => {
                if self.prompt_edit.key(&mut self.prompt_input, key, 180)
                    && matches!(key, KeyEvent::Char(_) | KeyEvent::Backspace | KeyEvent::Delete)
                {
                    self.run_feedback = None;
                }
            }
            _ => {}
        }
    }

    fn terminal_key(&mut self, key: KeyEvent) -> bool {
        let Some(active) = self.windows.iter().rev().find(|w| !w.minimized).map(|w| w.kind) else {
            return false;
        };
        if active != WinKind::Terminal {
            return false;
        }
        match key {
            KeyEvent::Enter => {
                self.run_terminal_command();
                true
            }
            KeyEvent::Up => {
                if !self.terminal_history.is_empty() && self.terminal_hist_idx > 0 {
                    self.terminal_hist_idx -= 1;
                    self.terminal_input = self.terminal_history[self.terminal_hist_idx].clone();
                    self.terminal_edit.reset(self.terminal_input.len());
                }
                true
            }
            KeyEvent::Down => {
                if self.terminal_hist_idx + 1 < self.terminal_history.len() {
                    self.terminal_hist_idx += 1;
                    self.terminal_input = self.terminal_history[self.terminal_hist_idx].clone();
                } else {
                    self.terminal_hist_idx = self.terminal_history.len();
                    self.terminal_input.clear();
                }
                self.terminal_edit.reset(self.terminal_input.len());
                true
            }
            KeyEvent::Escape => {
                self.usb.cancel();
                true
            }
            k => {
                self.terminal_edit.key(&mut self.terminal_input, k, 200);
                true
            }
        }
    }

    fn run_terminal_command(&mut self) {
        if let Some(win) = self.windows.iter_mut().find(|w| w.kind == WinKind::Terminal) {
            win.scrollback = 0;
        }
        let line = self.terminal_input.trim().to_string();
        self.terminal_lines.push(format!("$ {line}"));
        if line != "confirm" {
            self.usb.cancel();
        }
        if !line.is_empty() && line != "confirm" {
            self.terminal_history.push(line.clone());
            self.terminal_hist_idx = self.terminal_history.len();
        }
        self.terminal_input.clear();
        self.terminal_edit.reset(0);
        let cmd = line.as_str();
        match cmd {
            "" => {}
            "clear" => self.terminal_lines.clear(),
            "help" => {
                for l in [
                    "help, version, sysinfo, mem, drivers, open <app>",
                    "USB: use boot (read only), use data (KUI_DATA only)",
                    "ls [path], cd [path], pwd, cat <file>, more",
                    "create <file>, write <file> <text>, rename <old> <new>",
                    "rm <file>, confirm, cancel. Quote names with spaces.",
                    "plasma, synth, pulse, hardware, theme compact|classic",
                    "echo <text>, uptime, events, wifi, reboot, poweroff",
                ] {
                    self.terminal_lines.push(l.into());
                }
            }
            "version" => self.terminal_lines.push(format!("kui {} powerpc64-be (Xbox 360 Xenon)", env!("CARGO_PKG_VERSION"))),
            "sysinfo" => {
                self.terminal_lines.push(format!("CPU: Xenon PPE ({} threads), RAM {} MiB", self.boot_hardware.cpu_total, self.boot_hardware.ram_mib));
                self.terminal_lines.push(format!("FB: {}x{} @ {:#x}", self.area.w, self.area.h, self.boot_hardware.fb_base));
                self.terminal_lines.push(format!("USB: {}", self.boot_hardware.usb_text));
            }
            "mem" => {
                self.terminal_lines.push(format!("heap {} / {} KiB", self.boot_hardware.heap_used_kb, self.boot_hardware.heap_cap_kb));
            }
            "drivers" => {
                for d in &self.boot_hardware.drivers {
                    self.terminal_lines.push(format!("  {d}"));
                }
            }
            _ if matches!(cmd.split(' ').next(), Some("ls" | "cd" | "cat" | "pwd" | "more" | "use" | "create" | "write" | "rename" | "rm" | "confirm" | "cancel")) => {
                let width = self.windows.iter().find(|w| w.kind == WinKind::Terminal)
                    .map_or(60, |w| ((w.rect.w - 32) / CHAR_W).max(1) as usize);
                if let Err(msg) = self.usb.command(cmd, width, &mut self.terminal_lines) {
                    self.terminal_lines.push(format!("USB: {msg}"));
                }
            }
            "uptime" => self.terminal_lines.push(format!("up {} s", self.now_ms / 1000)),
            "events" => {
                for e in self.events.iter().rev().take(10) {
                    self.terminal_lines.push(e.clone());
                }
            }
            "reboot" => {
                self.pending_power = Some(PowerAction::Restart);
            }
            "poweroff" => {
                self.pending_power = Some(PowerAction::Shutdown);
            }
            "theme compact" => self.chrome_style = ChromeStyle::Compact,
            "theme classic" => self.chrome_style = ChromeStyle::Classic,
            "plasma" => self.launch_example("plasma"),
            "synth" => self.launch_example("synth"),
            "pulse" => self.launch_example("pulse"),
            "hardware" => self.launch_example("dashboard"),
            "wifi" => self.open_shell(WinKind::Wifi),
            _ if cmd.starts_with("open ") => {
                let target = cmd.trim_start_matches("open ").trim();
                self.open_window_by_name(target);
            }
            _ if cmd.starts_with("echo ") => {
                self.terminal_lines.push(cmd[5..].to_string());
            }
            _ => {
                self.terminal_lines.push(format!("unknown command '{cmd}' (try 'help')"));
            }
        }
        if self.terminal_lines.len() > 400 {
            let drop = self.terminal_lines.len() - 400;
            self.terminal_lines.drain(..drop);
        }
    }

    fn edit_text_field(&mut self, key: KeyEvent) -> bool {
        let Some((id, name)) = &self.text_focus else { return false; };
        if self.active_id() != Some(*id) {
            self.text_focus = None;
            return false;
        }
        match key {
            KeyEvent::Escape | KeyEvent::Enter => {
                self.text_focus = None;
                true
            }
            _ => {
                let Some(Value::Str(value)) = self.windows.iter_mut().find(|w| w.id == *id)
                    .and_then(|w| w.oui.as_mut())
                    .and_then(|o| o.runtime.vars.get_mut(name))
                else {
                    return false;
                };
                self.text_edit.key(value, key, 256);
                true
            }
        }
    }

    fn active_power_id(&self) -> Option<usize> {
        self.windows
            .iter()
            .rev()
            .find(|w| !w.minimized && matches!(w.kind, WinKind::Power(_)))
            .map(|w| w.id)
    }

    fn execute_power_dialog(&mut self) {
        let Some(id) = self.active_power_id() else { return; };
        let action = self.windows.iter().find(|w| w.id == id).and_then(|w| match w.kind {
            WinKind::Power(a) => Some(a),
            _ => None,
        });
        if let Some(a) = action {
            self.menu = None;
            self.pending_power = Some(a);
        }
    }

    fn drag(&mut self, m: MouseState) {
        if let Some((id, view, start_x)) = &self.text_drag {
            let (id, view, start_x) = (*id, *view, *start_x);
            if m.x != start_x && self.active_id() == Some(id) {
                if let Some((_, name)) = self.text_focus.clone() {
                    if let Some(Value::Str(value)) = self.windows.iter().find(|w| w.id == id)
                        .and_then(|w| w.oui.as_ref())
                        .and_then(|o| o.runtime.vars.get(&name))
                    {
                        self.text_edit.drag(value, view, m.x);
                    }
                }
            }
        }
        if let Some((id, dx, dy)) = self.dragging_win {
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                w.rect.x = (m.x - dx).clamp(0, (self.area.w - w.rect.w).max(0));
                w.rect.y = (m.y - dy).clamp(0, (self.area.h - w.rect.h).max(0));
            }
        }
        if let Some((id, dx, dy)) = self.resizing_win {
            if let Some(win) = self.windows.iter_mut().find(|w| w.id == id) {
                let max_w = (self.area.w - win.rect.x).max(1);
                let max_h = (self.area.h - win.rect.y).max(1);
                let min_w = 320.min(max_w);
                let min_h = match win.kind {
                    WinKind::Run if self.chrome_style == ChromeStyle::Compact => compact::RUN_MIN_HEIGHT,
                    WinKind::System => SYS_MIN_HEIGHT,
                    WinKind::Power(_) if self.chrome_style == ChromeStyle::Compact => 148,
                    _ => 96,
                }
                .min(max_h);
                win.rect.w = (m.x + dx).clamp(min_w, max_w);
                win.rect.h = (m.y + dy).clamp(min_h, max_h);
                if let Some(o) = win.oui.as_mut() {
                    o.fit_content = false;
                }
            }
        }
        if let Some(slider) = &self.dragging_slider {
            if let Some(w) = self.windows.iter_mut().find(|w| w.id == slider.id) {
                if let Some(o) = w.oui.as_mut() {
                    o.runtime.set_var(&slider.variable, slider.value(m.x));
                }
            }
        }
    }

}

fn kind_label(kind: WinKind) -> &'static str {
    match kind {
        WinKind::Monitor => "OpenUI",
        WinKind::Run => "Run",
        WinKind::System => "System",
        WinKind::OpenUi => "OpenUI app",
        WinKind::Events => "Event Recorder",
        WinKind::Terminal => "Terminal",
        WinKind::Info => "Information",
        WinKind::About => "About",
        WinKind::Power(_) => "Power",
        WinKind::Wifi => "Wi-Fi",
    }
}

fn app_icon(name: &str) -> IconKind {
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
    } else if ["synth", "audio", "speaker", "mixer"].iter().any(|key| name.contains(key)) {
        IconKind::Synth
    } else if ["plasma", "shader", "canvas", "vm"].iter().any(|key| name.contains(key)) {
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

fn app_title(id: &str) -> &'static str {
    match id {
        "events" => "Event Recorder",
        "linux-demo" => "Linux Program",
        "openui3d" => "OpenUI 3D",
        _ => "System",
    }
}

fn window_icon(style: ChromeStyle, kind: WinKind, title: &str, name: Option<&str>) -> IconKind {
    match kind {
        WinKind::Run => IconKind::RunPrompt,
        WinKind::System => IconKind::Computer,
        WinKind::Wifi => IconKind::Watch,
        WinKind::Terminal => IconKind::Console,
        WinKind::Monitor => IconKind::OpenUi,
        WinKind::About => IconKind::KuiLogo,
        WinKind::Power(PowerAction::Restart) if style == ChromeStyle::Compact => IconKind::Restart,
        WinKind::Power(_) => IconKind::Power,
        WinKind::Events => IconKind::Events,
        WinKind::Info => IconKind::Computer,
        WinKind::OpenUi => match app_icon(title) {
            IconKind::App => name.map_or(IconKind::App, app_icon),
            icon => icon,
        },
    }
}

fn dialog_icon(fb: &mut Framebuffer, x: i32, y: i32, icon: IconKind, style: ControlStyle) {
    if style.is_compact() {
        symbol_32(fb, x, y, icon, style.palette.accent);
    } else {
        draw_icon_32(fb, x, y, icon);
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

fn status_pane(fb: &mut Framebuffer, r: Rect, label: &str, style: ChromeStyle, pal: &Win95Palette) {
    if style == ChromeStyle::Classic {
        style.draw_inset(fb, r, pal);
    }
    pane_label(fb, r, label, pal);
}

fn counter_pane(fb: &mut Framebuffer, r: Rect, label: &str, style: ChromeStyle, pal: &Win95Palette) {
    if style == ChromeStyle::Classic {
        status_pane(fb, r, label, style, pal);
    } else {
        let width = (r.w - 10).max(0);
        let x = r.x + 5 + width - fb.text_width(label, false).min(width);
        fb.draw_text_clipped(x, r.y + (r.h - CHAR_H) / 2, width, label, pal.text, false);
    }
}

fn sys_title(fb: &mut Framebuffer, style: ControlStyle, bounds: Rect, y: i32, text: &str) {
    fb.draw_text_clipped(bounds.x, y, bounds.w, text, style.palette.text, true);
}

fn sys_line(fb: &mut Framebuffer, style: ControlStyle, bounds: Rect, y: i32, text: &str) {
    fb.draw_text_clipped(bounds.x, y, bounds.w, text, style.palette.muted, false);
}

fn sys_properties(
    fb: &mut Framebuffer,
    style: ControlStyle,
    bounds: Rect,
    y: i32,
    rows: &[(&str, String)],
) {
    let gap = 9;
    let label_width = rows
        .iter()
        .map(|(label, _)| fb.text_width(label, false))
        .max()
        .unwrap_or(0)
        .min(bounds.w / 2);
    let row_h = fb.text_face().line_height() + 3;
    for (i, (label, value)) in rows.iter().enumerate() {
        let yy = y + i as i32 * row_h;
        fb.draw_text_clipped(bounds.x, yy, label_width, label, style.palette.muted, false);
        fb.draw_text_clipped(
            bounds.x + label_width + gap,
            yy,
            bounds.w - label_width - gap,
            value,
            style.palette.text,
            false,
        );
    }
}

const DEMOS: [(&str, &str, IconKind); 11] = [
    ("Synth", "synth", IconKind::Synth),
    ("Plasma", "plasma", IconKind::Shader),
    ("Hardware", "dashboard", IconKind::Computer),
    ("Theme", "theme", IconKind::Theme),
    ("Pulse", "pulse", IconKind::Watch),
    ("Workers", "inspector", IconKind::Events),
    ("Offline Desk", "info-offline", IconKind::Watch),
    ("Linux Text Tools", "info-linux", IconKind::Linux),
    ("Audio Workspace", "synth", IconKind::Synth),
    ("Plasma Lab", "plasma", IconKind::Shader),
    ("Hardware Inspector", "dashboard", IconKind::Computer),
];

impl Shell {
    fn paint_button(
        &self,
        fb: &mut Framebuffer,
        controls: ControlStyle,
        input: &ControlInput<'_>,
        hits: &mut Vec<ShellHit>,
        rect: Rect,
        label: &str,
        key: &str,
        role: ButtonRole,
        action: Option<ShellAction>,
    ) {
        let state = input.state(fb, rect, key, action.is_none());
        controls.button(fb, rect, label, role, state);
        if let Some(kind) = action {
            let visible = fb.clip().map_or(Some(rect), |clip| rect.intersect(clip));
            if let Some(rect) = visible {
                hits.push(ShellHit { rect, kind });
            }
        }
    }

    fn draw_window(
        &mut self,
        fb: &mut Framebuffer,
        index: usize,
        frame: &ShellInput,
        active: bool,
        pointed: bool,
        hw: &ShellHardware,
    ) -> WindowView {
        let mouse = frame.mouse;
        let style = self.chrome_style;
        let base = Win95Palette::default();
        let controls = ControlStyle::new(style, base);
        let p = controls.palette;
        let chrome_p = style.palette(base);
        let id = self.windows[index].id;
        let press = self
            .pressed
            .filter(|(w, _, _)| *w == id && pointed)
            .map(|(_, x, y)| (x, y));

        let (title, kind, rect, is_max, pinned_name) = {
            let w = &self.windows[index];
            (w.title.clone(), w.kind, w.rect, w.restore_rect.is_some(), w.pinned_name.clone())
        };
        let footer = match kind {
            WinKind::Terminal => WindowFooter::ResizeOnly,
            WinKind::About | WinKind::Info => WindowFooter::None,
            WinKind::Run | WinKind::Power(_) if controls.is_compact() => WindowFooter::ResizeOnly,
            _ => WindowFooter::Status,
        };
        let chrome = draw_window_frame(
            fb,
            rect,
            &title,
            window_icon(style, kind, &title, pinned_name.as_deref()),
            active,
            is_max,
            false,
            footer,
            style,
            &base,
            CaptionInput {
                pointer: pointed.then_some((mouse.x, mouse.y)),
                press: press.filter(|_| mouse.left),
                button_down: mouse.left,
            },
        );
        let status = chrome.statusbar;
        let grip_space = chrome.resize_grip.map_or(0, |r| r.w);
        let focus_key: Option<String> = self
            .control_focus
            .as_ref()
            .filter(|(window, _)| *window == id && active && self.menu.is_none())
            .map(|(_, key)| key.clone());
        let mut input = ControlInput {
            pointer: pointed.then_some((mouse.x, mouse.y)),
            press,
            down: mouse.left,
            focus: focus_key.as_deref(),
        };
        let mut hits: Vec<ShellHit> = Vec::new();

        let wheel = if pointed && !mouse.left && self.pressed.is_none() && chrome.body.contains(mouse.x, mouse.y) {
            frame.wheel
        } else {
            0
        };
        fb.set_clip(Some(chrome.body));
        match kind {
            WinKind::System => {
                self.draw_system(fb, chrome.body, controls, &mut input, &mut hits, hw, active);
                fb.set_clip(None);
                let pane = Rect::new(status.x, status.y, (status.w - grip_space).max(0), status.h);
                status_pane(
                    fb,
                    pane,
                    &format!(
                        "USB {}   |   {} drivers   {} VM modules",
                        hw.usb_text, self.oui_ctx.drivers.len(), self.oui_ctx.modules.len()
                    ),
                    style,
                    &chrome_p,
                );
            }
            WinKind::Monitor => {
                self.draw_console(fb, chrome.body, controls, index, wheel);
                fb.set_clip(None);
                let right_w = 88;
                let left = Rect::new(
                    status.x,
                    status.y,
                    (status.w - right_w - grip_space - 4).max(40),
                    status.h,
                );
                let right = Rect::new(left.x + left.w + 3, status.y, right_w, status.h);
                status_pane(fb, left, &self.hud_status, style, &chrome_p);
                counter_pane(fb, right, &format!("{} lines", self.hud_lines.len()), style, &chrome_p);
            }
            WinKind::Run => {
                self.draw_prompt(fb, chrome.body, active, controls, &mut input, &mut hits);
                if !controls.is_compact() {
                    fb.set_clip(None);
                    let right_w = 104;
                    let left = Rect::new(status.x, status.y, (status.w - right_w - grip_space - 4).max(40), status.h);
                    let right = Rect::new(left.x + left.w + 3, status.y, right_w, status.h);
                    status_pane(fb, left, "Local commands", style, &chrome_p);
                    status_pane(fb, right, "Press Enter", style, &chrome_p);
                }
            }
            WinKind::OpenUi => {
                self.draw_openui_window(fb, index, chrome, controls, mouse, active, &mut input, &mut hits, hw);
            }
            WinKind::About => {
                self.draw_about(fb, chrome.body, controls, hw);
            }
            WinKind::Power(action) => {
                self.draw_power(fb, chrome.body, action, controls, &mut input, &mut hits);
            }
            WinKind::Info => {
                fb.fill_rect(chrome.body.x, chrome.body.y, chrome.body.w, chrome.body.h, p.face);
                dialog_icon(fb, chrome.body.x + 12, chrome.body.y + 12, IconKind::Info, controls);
                let text = self.windows[index].body_text.clone();
                let pad = if controls.is_compact() { compact::DIALOG_PAD } else { 12 };
                let mut yy = chrome.body.y + pad + 40;
                for line in text.split('\n') {
                    fb.draw_text_clipped(chrome.body.x + pad, yy, chrome.body.w - 2 * pad, line, p.text, false);
                    yy += fb.text_face().line_height() + 6;
                    if yy > chrome.body.y + chrome.body.h - 34 {
                        break;
                    }
                }
                if chrome.statusbar.h > 0 {
                    fb.set_clip(None);
                    let pane = Rect::new(status.x, status.y, (status.w - grip_space).max(0), status.h);
                    status_pane(fb, pane, "PowerPC64 native", style, &chrome_p);
                    fb.set_clip(Some(chrome.body));
                }
            }
            WinKind::Events => {
                self.draw_events(fb, chrome.body, controls, &mut input, &mut hits, index, wheel);
                fb.set_clip(None);
                if chrome.statusbar.h > 0 {
                    let pane = Rect::new(status.x, status.y, (status.w - grip_space).max(0), status.h);
                    status_pane(fb, pane, &format!("{} events recorded", self.events.len()), style, &chrome_p);
                }
            }
            WinKind::Terminal => {
                self.draw_terminal(fb, chrome.body, active && self.menu.is_none(), controls, index, wheel);
            }
            WinKind::Wifi => {
                self.draw_wifi(fb, chrome.body, controls, &mut input, &mut hits, active && self.menu.is_none());
                fb.set_clip(None);
                if chrome.statusbar.h > 0 {
                    let pane = Rect::new(status.x, status.y, (status.w - grip_space).max(0), status.h);
                    let st = self.wifi_bridge.status();
                    status_pane(fb, pane, &format!("Wi-Fi: {}", st.phase), style, &chrome_p);
                }
            }
        }
        fb.set_clip(None);
        if let Some(grip) = chrome.resize_grip {
            draw_resize_grip(fb, grip, style, &chrome_p);
        }
        WindowView { id, chrome, hits }
    }

    fn draw_console(&mut self, fb: &mut Framebuffer, r: Rect, style: ControlStyle, index: usize, wheel: i32) {
        style.well(fb, r, if style.is_compact() { style.plot() } else { 0 });
        let (patch, driver, module, expr, window, normal) = if style.is_compact() {
            (style.bright(), style.palette.muted, style.bright(), style.bright(), style.palette.text, style.palette.muted)
        } else {
            (0xFFFF55, 0xFFAA55, 0x55FFFF, 0x55FF55, 0xAAAAFF, 0xC0C0C0)
        };
        let rows = ((r.h - 8) / CHAR_H).max(0) as usize;
        let lines = self.windows[index].history(&self.hud_lines, rows, wheel);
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
            fb.draw_mono_text_clipped(r.x + 6, r.y + 4 + i as i32 * CHAR_H, r.w - 12, line, color, false);
        }
    }

    fn draw_prompt(
        &mut self,
        fb: &mut Framebuffer,
        r: Rect,
        active: bool,
        style: ControlStyle,
        input: &mut ControlInput<'_>,
        hits: &mut Vec<ShellHit>,
    ) {
        let p = style.palette;
        let pad = if style.is_compact() { compact::DIALOG_PAD } else { 10 };
        let x0 = r.x + pad;
        let w = r.w - pad * 2;
        let mut y = r.y + 8;
        if style.is_compact() {
            dialog_icon(fb, x0+2, r.y+16, IconKind::RunPrompt, style);
            fb.draw_text_clipped(x0+48, r.y+13, w-48, "What should kui build or change?", p.text, true);
            if self.run_feedback.is_none() {
                fb.draw_text_clipped(x0+48,r.y+34,w-48,"Describe a tool or enter a command.",p.muted,false);
            }
        } else {
            draw_icon_32(fb, x0, y, IconKind::RunPrompt);
            fb.draw_text_clipped(x0 + 42, y + 8, w - 42,
                "Type what you want kui to build or change.", p.text, false);
        }
        y += 40;

        let field_rect = if style.is_compact() {
            Rect::new(x0, r.y+60, w, 26)
        } else {
            fb.draw_text(x0, y + 5, "Open:", p.text, false);
            Rect::new(x0 + 48, y, w - 48, 25)
        };
        let mut state = input.state(fb, field_rect, "@input", false);
        let editing = active && self.prompt_focused && (!style.is_compact() || self.menu.is_none());
        state.focused |= editing;
        style.field(fb, field_rect, state);
        let placeholder = self.prompt_input.is_empty() && !editing;
        let shown = if placeholder {
            if style.is_compact() { "" } else { "e.g. a synth, a plasma shader, a clock" }
        } else {
            &self.prompt_input
        };
        let caret_on = self.now_ms / 400 % 2 == 0;
        let view = paint_field(
            fb,
            field_rect,
            shown,
            if placeholder { p.muted } else { p.text },
            style.edit_colors(),
            editing.then_some(&self.prompt_edit),
            caret_on,
        );
        if let Some(rect) = fb.clip().and_then(|c| field_rect.intersect(c)).or(Some(field_rect)) {
            hits.push(ShellHit { rect, kind: ShellAction::RunInput(view) });
        }

        let [submit, cancel] = if style.is_compact() {
            if let Some(feedback) = &self.run_feedback {
                let ty = r.y + 34;
                let (icon, ink) = match feedback {
                    RunFeedback::Waiting(_) => (IconKind::Info, p.text),
                    RunFeedback::Error(_) => (IconKind::Error, p.err),
                };
                let text: &str = match feedback {
                    RunFeedback::Waiting(t) => t,
                    RunFeedback::Error(t) => t.as_str(),
                };
                symbol_16(fb, x0 + 48, ty, icon, ink);
                fb.draw_text_clipped(x0 + 68, ty, w - 68, text, ink, false);
            }
            let y = r.y + r.h - compact::ACTION_HEIGHT - 14;
            dialog_actions(Rect::new(x0, y, w, compact::ACTION_HEIGHT))
        } else {
            let cancel = Rect::new(x0 + w - 72, y + 35, 72, 24);
            [Rect::new(cancel.x - 78, cancel.y, 72, 24), cancel]
        };

        let quick_w = (submit.x - x0 - 12).max(0);
        let gap = if style.is_compact() { 4 } else { 5 };
        let each = ((quick_w - gap * 3) / 4).min(if style.is_compact() { 83 } else { i32::MAX });
        let demos = [
            ("Synth", "synth"),
            ("Plasma", "plasma"),
            ("Hardware", "dashboard"),
            ("Theme", "theme"),
        ];
        let quick_fit = if style.is_compact() {
            demos.iter().all(|(label, _)| fb.text_width(label, false) + 12 <= each)
        } else {
            each >= 48
        };
        let mut quick_rects = [Rect::new(0, 0, 0, 0); 4];
        if quick_fit {
            for (i, (label, slug)) in demos.iter().enumerate() {
                let rect = Rect::new(x0 + i as i32 * (each + gap), submit.y, each, submit.h);
                quick_rects[i] = rect;
                let action = if *slug == "theme" {
                    ShellAction::OpenExample("theme")
                } else {
                    ShellAction::OpenExample(slug)
                };
                self.paint_button(fb, style, input, hits, rect, label, label, ButtonRole::Normal, Some(action));
            }
        }
        let can_submit = !style.is_compact() || !self.prompt_input.trim().is_empty();
        self.last_run_quick = quick_rects;
        self.paint_button(
            fb,
            style,
            input,
            hits,
            submit,
            if style.is_compact() { "Run" } else { "OK" },
            "submit",
            ButtonRole::Primary,
            can_submit.then_some(ShellAction::RunSubmit),
        );
        self.paint_button(fb, style, input, hits, cancel, "Cancel", "cancel", ButtonRole::Normal, Some(ShellAction::Close));
    }

    fn draw_openui_window(
        &mut self,
        fb: &mut Framebuffer,
        index: usize,
        chrome: WindowChromeRects,
        controls: ControlStyle,
        mouse: MouseState,
        active: bool,
        input: &mut ControlInput<'_>,
        hits: &mut Vec<ShellHit>,
        hw: &ShellHardware,
    ) {
        let id = self.windows[index].id;
        let p = controls.palette;
        let chrome_p = self.chrome_style.palette(Win95Palette::default());
        let status = chrome.statusbar;
        let grip_space = chrome.resize_grip.map_or(0, |r| r.w);
        let mut body = Rect::new(chrome.body.x + 5, chrome.body.y + 4, chrome.body.w - 10, chrome.body.h - 8);

        let pinned = self.windows[index].pinned_name.is_some();
        let save = if controls.is_compact() && !pinned {
            let y = body.y + body.h - compact::ACTION_HEIGHT;
            let row = Rect::new(body.x, y, body.w, compact::ACTION_HEIGHT);
            body.h = (body.h - compact::ACTION_HEIGHT - compact::ACTION_GAP).max(0);
            Some(trailing_action(row))
        } else {
            None
        };

        // Evaluate this window's OpenUI program with live host queries.
        let eval_result = {
            let Some(o) = self.windows[index].oui.as_mut() else {
                fb.draw_text_clipped(body.x, body.y + 4, body.w, "Program unavailable", p.text, false);
                return;
            };
            let mut host = XenonHost {
                hw,
                now_ms: self.now_ms,
                context: &mut self.oui_ctx,
                events: &self.events,
            };
            o.runtime.evaluate(&o.parser.program, &mut host)
        };
        let root_opt = match eval_result {
            Ok(mut result) => {
                apply_mutations(
                    &mut self.oui_ctx,
                    core::mem::take(&mut result.new_mutations),
                    &mut self.hud_lines,
                );
                if let Some(root) = result.root.as_ref() {
                    if let Some(t) = root.str_arg(0).filter(|_| root.kind == "Window") {
                        self.windows[index].title = t.into();
                    }
                    if root.kind == "Window" {
                        if let Some(w) = root.num_arg(1) {
                            self.windows[index].rect.w = (w as i32).clamp(320, 900).min(self.area.w);
                        }
                        if let Some(h) = root.num_arg(2) {
                            self.windows[index].rect.h = (h as i32).clamp(96, self.area.h.max(96)).min(self.area.h);
                        }
                    }
                }
                if let Some(o) = self.windows[index].oui.as_mut() {
                    o.error = None;
                }
                result.root
            }
            Err(err) => {
                let msg = format!("{err}");
                if let Some(o) = self.windows[index].oui.as_mut() {
                    o.error = Some(msg);
                }
                None
            }
        };

        if let Some(root) = root_opt.as_ref() {
            let fit_now = self.windows[index]
                .oui
                .as_ref()
                .is_some_and(|o| o.fit_content);
            if fit_now && self.windows[index].restore_rect.is_none() {
                let height = estimate_height(root, body.w, fb.text_face()) + self.windows[index].rect.h - body.h + 4;
                let fitted = Rect::new(
                    self.windows[index].rect.x,
                    self.windows[index].rect.y,
                    self.windows[index].rect.w,
                    height.max(96),
                );
                self.windows[index].rect = self.place_app(fitted);
                if let Some(o) = self.windows[index].oui.as_mut() {
                    o.fit_content = false;
                }
            }
            let mut raw_hits: Vec<HitTarget> = Vec::new();
            let err_now = self.windows[index].oui.as_ref().and_then(|o| o.error.clone());
            if err_now.is_some() {
                let mut b2 = body;
                b2.h = (b2.h - 22).max(0);
                let mut ctx = RenderCtx {
                    fb,
                    controls,
                    input: *input,
                    mouse_x: mouse.x,
                    mouse_y: mouse.y,
                    hits: &mut raw_hits,
                    modules: None,
                    active_tabs: &self.active_tabs,
                    ticks: (self.now_ms / 10) as u32,
                    window_id: id,
                    focused_text: None,
                };
                render_node(&mut ctx, root, b2);
            } else {
                let text_focus = self
                    .text_focus
                    .as_ref()
                    .filter(|(window, _)| *window == id && active && self.menu.is_none())
                    .and_then(|(_, name)| {
                        let val = self.windows[index].oui.as_ref()?.runtime.vars.get(name)?;
                        if let Value::Str(s) = val {
                            Some((name.as_str(), s))
                        } else {
                            None
                        }
                    });
                // text_edit shared across text vars: pass reference when focused.
                let mut ctx = RenderCtx {
                    fb,
                    controls,
                    input: *input,
                    mouse_x: mouse.x,
                    mouse_y: mouse.y,
                    hits: &mut raw_hits,
                    modules: Some(&mut self.oui_ctx.modules),
                    active_tabs: &self.active_tabs,
                    ticks: (self.now_ms / 10) as u32,
                    window_id: id,
                    focused_text: text_focus.map(|(name, _)| (name, &self.text_edit)),
                };
                render_node(&mut ctx, root, body);
            }
            for h in raw_hits {
                hits.push(ShellHit { rect: h.rect, kind: ShellAction::OpenUi(h.kind) });
            }
        } else if let Some(o) = self.windows[index].oui.as_ref() {
            let msg = o.error.clone().unwrap_or_else(|| "Building window...".into());
            fb.draw_text_clipped(body.x, body.y + 4, body.w, &msg, p.text, false);
        }

        if let Some(button) = save {
            self.paint_button(
                fb,
                controls,
                input,
                hits,
                button,
                if pinned { "Saved" } else { "Save" },
                "@save",
                ButtonRole::Normal,
                (!pinned).then_some(ShellAction::OpenUi(HitKind::Pin)),
            );
        }
        fb.set_clip(None);
        if chrome.statusbar.h > 0 {
            let pane = Rect::new(status.x, status.y, (status.w - grip_space).max(0), status.h);
            let label = if pinned { "Saved to desktop" } else { "Ready" };
            status_pane(fb, pane, label, self.chrome_style, &chrome_p);
        }
    }

    fn draw_about(&self, fb: &mut Framebuffer, body: Rect, style: ControlStyle, hw: &ShellHardware) {
        let p = style.palette;
        fb.fill_rect(body.x, body.y, body.w, body.h, p.face);
        if body.w < 120 || body.h < 120 {
            return;
        }
        let sheet_w = (body.w - 2).min(492);
        let sheet_h = (body.h - 4).min(282);
        let sheet = Rect::new(
            body.x + (body.w - sheet_w) / 2,
            body.y + (body.h - sheet_h) / 2,
            sheet_w,
            sheet_h,
        );
        let paper = Rect::new(sheet.x + 2, sheet.y + 2, sheet.w - 4, sheet.h - 4);
        let (paper_bg, ink, secondary, heavy_rule, hairline) = if style.is_compact() {
            (p.face, p.text, p.muted, p.accent, p.light)
        } else {
            (0xF7F6F1, 0x1A1E24, 0x595F68, 0x1E242B, 0xDFDCD2)
        };
        if !style.is_compact() {
            style.well(fb, sheet, paper_bg);
        }
        let pad = if style.is_compact() { compact::DIALOG_PAD } else { 22 };
        let left_x = paper.x + pad;
        let right_x = paper.x + paper.w - pad;
        let rule_w = (right_x - left_x).max(0);
        let label_col = (paper.w / 4).clamp(84, 110);
        let value_x = left_x + label_col;
        let value_w = (right_x - value_x).max(0);
        let py = paper.y;

        if style.is_compact() {
            symbol_32(fb, left_x, py + 20, IconKind::KuiLogo, p.accent);
            fb.draw_text(value_x, py + 24, "kui", ink, true);
        } else {
            draw_icon_32(fb, left_x - 2, py + 21, IconKind::KuiLogo);
            fb.draw_text_scaled(value_x - 1, py + 14, "kui", ink, 2);
        }
        let version = concat!("v", env!("CARGO_PKG_VERSION"));
        let ver_x = right_x - fb.text_width(version, false);
        if ver_x >= value_x + 56 {
            fb.draw_text(ver_x, py + 26, version, ink, false);
        }
        fb.draw_text_clipped(value_x, py + 44, value_w, "Rust kernel", secondary, false);
        let arch = "powerpc64";
        let arch_x = right_x - fb.text_width(arch, false);
        if arch_x >= value_x + fb.text_width("Rust kernel ", false) {
            fb.draw_text(arch_x, py + 44, arch, secondary, false);
        }

        fb.fill_rect(left_x, py + 70, rule_w, 2, heavy_rule);
        fb.draw_text(left_x, py + 82, "Processor", secondary, false);
        fb.draw_text_clipped(value_x, py + 82, value_w, "Xbox 360 Xenon PPE", ink, false);
        fb.draw_text_clipped(value_x, py + 101, value_w, &format!("{} of {} online", hw.cpu_online, hw.cpu_total), secondary, false);
        fb.fill_rect(left_x, py + 122, rule_w, 1, hairline);

        let rows = [
            ("Memory", format!("{} MiB", hw.ram_mib)),
            ("Display", format!("{}x{}", fb.width, fb.height)),
            ("Timer", format!("{} Hz", hw.timer_hz)),
            ("Boot", if hw.boot_from_xell { "XeLL Reloaded" } else { "Direct ELF" }.into()),
        ];
        let mut yy = py + 134;
        for (label, val) in rows {
            fb.draw_text(left_x, yy, label, secondary, false);
            fb.draw_text_clipped(value_x, yy, value_w, &val, ink, false);
            yy += 24;
        }
    }

    fn draw_power(
        &self,
        fb: &mut Framebuffer,
        body: Rect,
        action: PowerAction,
        style: ControlStyle,
        input: &mut ControlInput<'_>,
        hits: &mut Vec<ShellHit>,
    ) {
        let p = style.palette;
        let text = match action {
            PowerAction::Shutdown => "Shut down this computer?",
            PowerAction::Restart => "Restart this computer?",
        };
        let compact_mode = style.is_compact();
        let x = if compact_mode { compact::DIALOG_PAD } else { 14 };
        fb.draw_text_clipped(body.x + x, body.y + 12, body.w - 2 * x, text, p.text, compact_mode);
        fb.draw_text(body.x + x, body.y + 34, "Press Y to confirm or Esc to cancel.", p.text, false);
        let [confirm, cancel] = if compact_mode {
            let y = body.y + body.h - compact::ACTION_HEIGHT - 4;
            dialog_actions(Rect::new(body.x + x, y, body.w - 2 * x, compact::ACTION_HEIGHT))
        } else {
            let confirm = Rect::new(body.x + body.w - 249, body.y + body.h - 32, 114, 25);
            [confirm, Rect::new(body.x + body.w - 126, confirm.y, 112, 25)]
        };
        self.paint_button(fb, style, input, hits, confirm, action.label(), "confirm", ButtonRole::Destructive, Some(ShellAction::ConfirmPower));
        self.paint_button(fb, style, input, hits, cancel, "Cancel", "cancel", ButtonRole::Primary, Some(ShellAction::Close));
    }

    fn draw_events(
        &mut self,
        fb: &mut Framebuffer,
        body: Rect,
        style: ControlStyle,
        input: &mut ControlInput<'_>,
        hits: &mut Vec<ShellHit>,
        index: usize,
        wheel: i32,
    ) {
        let p = style.palette;
        fb.fill_rect(body.x, body.y, body.w, body.h, p.face);
        let pad = if style.is_compact() { compact::DIALOG_PAD } else { 12 };
        let row = Rect::new(body.x + pad, body.y + body.h - compact::ACTION_HEIGHT - 6, body.w - 2 * pad, compact::ACTION_HEIGHT);
        self.paint_button(fb, style, input, hits, Rect::new(row.x, row.y, 96, row.h), "Clear", "@clr-ev", ButtonRole::Normal, Some(ShellAction::ClearEvents));
        let rows_h = ((row.y - body.y - 12).max(CHAR_H) / CHAR_H) as usize;
        let lines = self.windows[index].history(&self.events, rows_h, wheel);
        for (i, line) in lines.iter().enumerate() {
            fb.draw_mono_text_clipped(body.x + pad, body.y + 8 + i as i32 * CHAR_H, body.w - 2 * pad, line, p.text, false);
        }
    }

    fn draw_terminal(&mut self, fb: &mut Framebuffer, r: Rect, active: bool, style: ControlStyle, index: usize, wheel: i32) {
        let original_face = fb.text_face();
        if style.is_compact() {
            fb.set_text_face(TextFace::Terminal);
        }
        style.well(fb, r, if style.is_compact() { style.plot() } else { 0 });
        let pad = 8;
        let usable_h = (r.h - 38).max(CHAR_H);
        let rows = (usable_h / CHAR_H).max(1) as usize;
        let lines = self.windows[index].history(&self.terminal_lines, rows, wheel);
        for (i, line) in lines.iter().enumerate() {
            fb.draw_mono_text_clipped(r.x + pad, r.y + pad + i as i32 * CHAR_H, r.w - 2 * pad, line, 0xD5EAE6, false);
        }
        let field = Rect::new(r.x + 4, r.y + r.h - 28, r.w - 8, 24);
        style.field(fb, field, ControlState { focused: active, ..ControlState::default() });
        let shown = format!("$ {}", self.terminal_input);
        let caret_on = self.now_ms / 400 % 2 == 0;
        paint_field(
            fb,
            field,
            &shown,
            style.palette.text,
            style.edit_colors(),
            active.then_some(&self.terminal_edit),
            caret_on,
        );
        fb.set_text_face(original_face);
    }

    fn desktop_icons(&mut self, fb: &mut Framebuffer, mouse: MouseState, click: bool) {
        let mut entries: Vec<(String, String, IconKind)> = vec![
            ("system".into(), "System".into(), IconKind::Computer),
            ("run".into(), "Run".into(), IconKind::RunPrompt),
            ("openui".into(), "OpenUI".into(), IconKind::OpenUi),
        ];
        for name in ["events", "linux-demo", "openui3d"] {
            let icon = if self.chrome_style == ChromeStyle::Compact && name == "openui3d" {
                IconKind::Cube
            } else {
                app_icon(name)
            };
            let label = app_title(name).to_string();
            entries.push((name.to_string(), label, icon));
        }
        let compact_mode = self.chrome_style == ChromeStyle::Compact;
        let p = self.chrome_style.palette(Win95Palette::default());
        let ink = if luma(p.desktop) < 140 { 0xF6FCFA } else { 0x172F33 };
        let pitch = if compact_mode && entries.iter().all(|(_, t, _)| fb.text_width(t, false) <= 94) { compact::SHORTCUT_PITCH } else { 76 };
        let rows = ((self.area.h - 12) / pitch).max(1);
        let mut clicked_action: Option<u32> = None;
        for (i, (name, label, icon)) in entries.into_iter().enumerate() {
            let x = 4 + i as i32 / rows * 100;
            let y = 10 + i as i32 % rows * pitch;
            if compact_mode {
                symbol_32(fb, x + 32, y, icon, ink);
            } else {
                draw_icon_32(fb, x + 32, y, icon);
            }
            let mut remaining = label.as_str();
            for line in 0..2 {
                if remaining.is_empty() {
                    break;
                }
                let width = if compact_mode {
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
                let ty = y + 35 + line as i32 * CHAR_H;
                if !compact_mode {
                    fb.draw_text(tx + 1, ty + 1, text, 0, false);
                }
                fb.draw_text(tx, ty, text, if compact_mode { ink } else { 0xFFFFFF }, false);
            }
            if click && Rect::new(x, y, 96, 68).contains(mouse.x, mouse.y) {
                clicked_action = Some(match i {
                    0 => 1,
                    1 => 2,
                    2 => 3,
                    3 => 4,
                    4 => 5,
                    _ => 6,
                });
            }
            let _ = name;
        }
        match clicked_action {
            Some(1) => self.open_app("system"),
            Some(2) => self.open_shell(WinKind::Run),
            Some(3) => self.open_shell(WinKind::Monitor),
            Some(4) => self.open_app("events"),
            Some(5) => self.open_app("linux-demo"),
            Some(6) => self.open_app("openui3d"),
            _ => {}
        }
    }

    fn sys_button_row(
        &self,
        fb: &mut Framebuffer,
        style: ControlStyle,
        input: &mut ControlInput<'_>,
        hits: &mut Vec<ShellHit>,
        bounds: Rect,
        buttons: &[(&str, &str, ShellAction)],
    ) {
        let gap = compact::ACTION_GAP;
        let total_gap = gap * buttons.len().saturating_sub(1) as i32;
        let available = (bounds.w - total_gap).max(0);
        let widths: Vec<i32> = buttons.iter().map(|(label, _, _)| (fb.text_width(label, false) + 20).max(66)).collect();
        let natural: i32 = widths.iter().sum();
        let mut x = bounds.x;
        let mut remaining = available.min(natural);
        let mut preferred = natural;
        for ((label, key, action), width) in buttons.iter().zip(widths.into_iter()) {
            let button_w = remaining * width / preferred.max(1);
            remaining -= button_w;
            preferred -= width;
            let rect = Rect::new(x, bounds.y, button_w, compact::ACTION_HEIGHT);
            self.paint_button(fb, style, input, hits, rect, label, key, ButtonRole::Normal, Some(action.clone()));
            x += button_w + gap;
        }
    }

    fn draw_system(
        &mut self,
        fb: &mut Framebuffer,
        body: Rect,
        style: ControlStyle,
        input: &mut ControlInput<'_>,
        hits: &mut Vec<ShellHit>,
        hw: &ShellHardware,
        active: bool,
    ) {
        let tabs = Rect::new(body.x + 5, body.y + 4, body.w - 10, compact::TAB_HEIGHT);
        let pane = Rect::new(tabs.x, tabs.y + tabs.h, tabs.w, body.h - tabs.h - 7);
        style.panel(fb, pane);
        let page = self.sys_page;
        let text_width = PAGE_LABELS.iter().map(|label| fb.text_width(label, false)).sum::<i32>();
        let minimum_fits = PAGE_LABELS
            .iter()
            .map(|label| (fb.text_width(label, false) + 2 * compact::TAB_LABEL_PAD).max(compact::TAB_MIN_WIDTH))
            .sum::<i32>()
            <= tabs.w;
        let pad = ((tabs.w - text_width) / (2 * PAGE_LABELS.len() as i32)).clamp(2, compact::TAB_LABEL_PAD);
        let minimum = if minimum_fits { compact::TAB_MIN_WIDTH } else { 0 };
        let rects = compact_tab_rects(tabs, fb.text_face(), PAGE_LABELS.into_iter(), pad, minimum);
        for (i, (label, rect)) in PAGE_LABELS.iter().zip(rects).enumerate() {
            let key = format!("@system-tab-{i}");
            let st = input.state(fb, rect, &key, false);
            style.compact_tab(fb, rect, label, page == i, i + 1 == PAGE_LABELS.len(), st, pad);
            hits.push(ShellHit { rect, kind: ShellAction::SysTab(i) });
        }

        let content = Rect::new(pane.x + INSET, pane.y + INSET, pane.w - 2 * INSET, pane.h - 2 * INSET);
        let footer = Rect::new(
            content.x,
            content.y + content.h - compact::ACTION_HEIGHT,
            content.w,
            compact::ACTION_HEIGHT,
        );
        let previous = fb.clip();
        let Some(clip) = previous.map_or(Some(pane), |clip| clip.intersect(pane)) else {
            return;
        };
        fb.set_clip(Some(clip));
        match page {
            0 => {
                sys_title(fb, style, content, content.y, "System overview");
                sys_properties(
                    fb,
                    style,
                    content,
                    content.y + 22,
                    &[
                        ("Usable memory", format!("{} MiB", hw.ram_mib)),
                        ("Processors", format!("{} of {} online", hw.cpu_online, hw.cpu_total)),
                        ("Timer", format!("{} Hz   {}", hw.timer_hz, hw.timer_name)),
                        ("Audio", hw.audio_name.clone()),
                    ],
                );
                let y = content.y + 109;
                style.rule(fb, content.x, y, content.w);
                sys_title(fb, style, content, y + 8, "Kernel heap");
                let used_kb = hw.heap_used_kb;
                sys_line(
                    fb,
                    style,
                    content,
                    y + 27,
                    &format!("{:.2} MiB allocated / {} MiB capacity", used_kb as f64 / 1024.0, hw.heap_cap_kb / 1024),
                );
                let history = &self.oui_ctx.samples();
                let graph_y = y + 51;
                let axis = fb.text_width("00.00 MiB", false) + compact::ACTION_GAP;
                let h = (content.y + content.h - graph_y - 62).clamp(36, 82);
                let graph = Rect::new(content.x + axis, graph_y, content.w - axis, h);
                if graph.w > 4 && history.len() >= 2 {
                    let min = history.iter().copied().fold(f64::MAX, f64::min).min(used_kb as f64);
                    let max = history.iter().copied().fold(0.0_f64, f64::max).max(used_kb as f64);
                    let low = ((min as i32 / 256 * 256).max(0)) as f64;
                    let high = (((max as i32 + 255) / 256 * 256).max(256)) as f64;
                    style.well(fb, graph, style.palette.field_bg);
                    for gy in [graph.y + 3, graph.y + graph.h / 2, graph.y + graph.h - 4] {
                        fb.fill_rect(graph.x + 1, gy, graph.w - 2, 1, style.palette.light);
                    }
                    for (value, gy) in [(high, graph.y), (low, graph.y + graph.h - 16)] {
                        let label = format!("{:.2} MiB", value / 1024.0);
                        sys_line(fb, style, Rect::new(content.x, gy, axis - 4, 16), gy, &label);
                    }
                    let plot = Rect::new(graph.x + 3, graph.y + 3, graph.w - 7, graph.h - 7);
                    style.plot_samples(fb, plot, history, low, high, style.palette.accent);
                    sys_line(fb, style, graph, graph.y + graph.h + 4, "Recent samples (oldest to newest)");
                } else {
                    sys_line(fb, style, content, graph_y, "Collecting heap samples...");
                }
                self.sys_button_row(
                    fb,
                    style,
                    input,
                    hits,
                    footer,
                    &[
                        ("Play Chord", "@system-chord", ShellAction::PlayChord),
                        ("Open Synth", "@system-synth", ShellAction::OpenSynth),
                    ],
                );
            }
            1 => {
                sys_title(fb, style, content, content.y, "Hardware threads and windows");
                sys_properties(
                    fb,
                    style,
                    content,
                    content.y + 24,
                    &[
                        ("Scheduler", "Cooperative desktop on thread 0".into()),
                        ("Secondary threads", "Parked (entry + 0x60)".into()),
                        ("Open windows", format!("{}", self.windows.len())),
                    ],
                );
                let mut yy = content.y + 96;
                style.rule(fb, content.x, yy, content.w);
                yy += 8;
                for w in self.windows.iter().take(12) {
                    let state = if w.minimized { "Minimized" } else if Some(w.id) == self.active_id() { "Active" } else { "Open" };
                    fb.draw_text_clipped(content.x, yy, content.w - 120, &w.title, style.palette.text, false);
                    fb.draw_text_clipped(content.x + content.w - 110, yy, 110, state, style.palette.muted, false);
                    yy += CHAR_H + 4;
                }
            }
            2 => {
                sys_title(fb, style, content, content.y, "Network and USB");
                sys_properties(
                    fb,
                    style,
                    content,
                    content.y + 24,
                    &[
                        ("Ethernet", if hw.link_up { "Link up".into() } else { "Link down (unconfigured)".into() }),
                        ("Network stack", "Not enabled on PowerPC yet".into()),
                        ("Wi-Fi", hw.wifi_text.clone()),
                        ("USB host", hw.usb_text.clone()),
                        ("USB ports", format!("{} connected / {} total", hw.usb_connected, hw.usb_ports)),
                    ],
                );
                sys_line(fb, style, content, content.y + 160, "Keyboards, mice and Xbox 360 controllers are polled over OHCI.");
                self.sys_button_row(
                    fb,
                    style,
                    input,
                    hits,
                    Rect::new(content.x, content.y + 186, content.w.min(320), compact::ACTION_HEIGHT),
                    &[("Wi-Fi networks...", "@sys-wifi-btn", ShellAction::OpenShellKind(WinKind::Wifi))],
                );
            }
            3 => {
                sys_title(fb, style, content, content.y, "Xbox 360 hardware");
                sys_properties(
                    fb,
                    style,
                    content,
                    content.y + 24,
                    &[
                        ("Model", if hw.fdt_model.is_empty() { "Xbox 360".into() } else { hw.fdt_model.clone() }),
                        ("Architecture", "PowerPC64 big-endian".into()),
                        ("Display", format!("Xenos {}x{} (32x32 tiled)", fb.width, fb.height)),
                        ("Framebuffer", format!("{:#010x}", hw.fb_base)),
                        ("Boot path", if hw.boot_from_xell { "XeLL Reloaded (ELF32)".into() } else { "Direct ELF".into() }),
                    ],
                );
                style.rule(fb, content.x, content.y + 156, content.w);
                sys_title(fb, style, content, content.y + 164, "Input controls");
                for (i, l) in [
                    "USB keyboard/mouse and Xbox 360 pads: plug and use.",
                    "Controller: left stick moves, A clicks, X right-clicks.",
                    "B / Back = Esc, Start = Start menu, Y = Run dialog.",
                ]
                .iter()
                .enumerate()
                {
                    sys_line(fb, style, content, content.y + 186 + i as i32 * (CHAR_H + 4), l);
                }
            }
            4 => {
                sys_title(fb, style, content, content.y, "OpenUI and quick actions");
                sys_properties(
                    fb,
                    style,
                    content,
                    content.y + 24,
                    &[
                        ("VM modules", format!("{}", self.oui_ctx.modules.len())),
                        ("VM tasks", format!("{}", self.oui_ctx.tasks.len())),
                    ],
                );
                let y0 = content.y + 96;
                self.sys_button_row(
                    fb,
                    style,
                    input,
                    hits,
                    Rect::new(content.x, y0, content.w, compact::ACTION_HEIGHT),
                    &[
                        ("Open Plasma", "@q-plasma", ShellAction::OpenExample("plasma")),
                        ("Open Synth", "@q-synth", ShellAction::OpenExample("synth")),
                    ],
                );
                self.sys_button_row(
                    fb,
                    style,
                    input,
                    hits,
                    Rect::new(content.x, y0 + 40, content.w, compact::ACTION_HEIGHT),
                    &[
                        ("Hardware App", "@q-hw", ShellAction::OpenExample("dashboard")),
                        ("Pulse App", "@q-pulse", ShellAction::OpenExample("pulse")),
                    ],
                );
                sys_line(fb, style, content, y0 + 92, &active_str(active));
            }
            _ => {
                sys_title(fb, style, content, content.y, "Time and clock");
                sys_properties(
                    fb,
                    style,
                    content,
                    content.y + 24,
                    &[
                        ("Clock", hw.clock_hms.clone()),
                        ("Source", "PowerPC 64-bit timebase".into()),
                        ("Uptime", format!("{} s", self.now_ms / 1000)),
                    ],
                );
                style.rule(fb, content.x, content.y + 110, content.w);
                sys_title(fb, style, content, content.y + 120, "Clock display offset");
                self.sys_button_row(
                    fb,
                    style,
                    input,
                    hits,
                    Rect::new(content.x, content.y + 146, content.w, compact::ACTION_HEIGHT),
                    &[
                        ("-1 hour", "@ck-1", ShellAction::ClockShift(-3600)),
                        ("-15 min", "@cm-1", ShellAction::ClockShift(-900)),
                        ("+15 min", "@cm1", ShellAction::ClockShift(900)),
                        ("+1 hour", "@ck1", ShellAction::ClockShift(3600)),
                    ],
                );
            }
        }
        fb.set_clip(previous);
    }

    fn draw_taskbar(&mut self, fb: &mut Framebuffer, frame: &ShellInput, down: bool, up: bool, hw: &ShellHardware) {
        let mouse = frame.mouse;
        let style = self.chrome_style;
        let compact_mode = style == ChromeStyle::Compact;
        let p = style.palette(Win95Palette::default());
        let y = self.area.h;
        let controls = ControlStyle::new(style, p);
        let start = controls.taskbar_frame(fb, y);
        let row_y = start.y;
        let row_h = start.h;
        let open = self.menu.is_some();
        let over_start = start.contains(mouse.x, mouse.y);
        if down && compact_mode {
            self.pressed_start = over_start;
        }
        let held = compact_mode && self.pressed_start && mouse.left && over_start;
        style.draw_task_button(fb, start, &p, open && !compact_mode, !mouse.left && over_start, held || (compact_mode && open));
        let offset = i32::from(open || held);
        let start_y = start.y + (start.h - CHAR_H) / 2 + offset;
        if compact_mode {
            symbol_16(fb, start.x + 6 + offset, start_y, IconKind::KuiLogo, controls.bright());
        } else {
            draw_icon_16(fb, start.x + 6 + offset, start_y, IconKind::KuiLogo);
        }
        fb.draw_text(
            start.x + (if compact_mode {31} else {29}) + offset,
            start_y,
            "Start",
            p.text,
            true,
        );

        let tray_width = if compact_mode { 164 } else { 150 };
        let tray = Rect::new(fb.width - tray_width - if compact_mode { 4 } else { 3 }, row_y, tray_width, row_h);
        let tab_x = if compact_mode { 92 } else { start.x + start.w + 5 };

        let mut ids: Vec<usize> = self.windows.iter().map(|w| w.id).collect();
        ids.sort_unstable();
        let active = self.active_id();
        let widget_x = tray.x;
        let width = ((widget_x - tab_x - 3).max(0) / ids.len().max(1) as i32).min(156);
        for (i, id) in ids.into_iter().enumerate() {
            let r = Rect::new(tab_x + i as i32 * width, row_y, (width - 2).max(0), row_h);
            if r.w == 0 {
                break;
            }
            let Some(win) = self.windows.iter().find(|w| w.id == id) else { continue; };
            let selected = active == Some(id) && !win.minimized;
            let over = r.contains(mouse.x, mouse.y);
            let held = mouse.left && over && self.pressed_task == Some(id);
            style.draw_task_button(fb, r, &p, selected, over && !mouse.left, held);
            if selected && !compact_mode {
                for yy in (r.y + 3..r.y + r.h - 3).step_by(2) {
                    for xx in (r.x + 3 + (yy / 2 % 2)..r.x + r.w - 3).step_by(2) {
                        fb.put_pixel(xx, yy, p.light);
                    }
                }
            }
            let icon = window_icon(style, win.kind, &win.title, win.pinned_name.as_deref());
            let icon_only = compact_mode && r.w < 44;
            let mut label_x = r.x + 4;
            if r.w >= 34 || (icon_only && r.w >= 18) {
                let icon_x = if icon_only { r.x + (r.w - 16) / 2 } else { r.x + 4 };
                let icon_y = r.y + (r.h - 16) / 2;
                if compact_mode {
                    let ink = if win.minimized { p.muted } else if selected { p.accent } else { p.text };
                    symbol_16(fb, icon_x, icon_y, icon, ink);
                } else {
                    draw_icon_16(fb, icon_x, icon_y, icon);
                }
                label_x = r.x + 23;
            }
            if !icon_only {
                let label_y = if compact_mode { r.y + (r.h - CHAR_H) / 2 } else { r.y + 4 };
                fb.draw_text_clipped(
                    label_x,
                    label_y,
                    (r.x + r.w - label_x - 4 - i32::from(selected)).max(0),
                    &win.title,
                    if compact_mode && win.minimized { p.muted } else { p.text },
                    selected,
                );
            }
            if down && over {
                self.pressed_task = Some(id);
                self.menu = None;
            } else if up && over && self.pressed_task == Some(id) {
                if active == Some(id) && !win.minimized {
                    self.minimize(id);
                } else {
                    self.focus(id);
                }
                self.menu = None;
            }
        }
        if up {
            self.pressed_task = None;
        }
        self.draw_tray(fb, tray, mouse, down && self.menu.is_none(), hw, &p);
        if compact_mode && up && core::mem::take(&mut self.pressed_start) {
            if over_start {
                self.toggle_start(false);
            }
        } else if !compact_mode && down && over_start {
            self.toggle_start(true);
        }
        if self.menu.is_some() {
            self.draw_start_menu(fb, frame, down && !over_start, up);
        }
    }

    fn draw_tray(&self, fb: &mut Framebuffer, tray: Rect, mouse: MouseState, click: bool, hw: &ShellHardware, p: &Win95Palette) {
        let style = self.chrome_style;
        style.draw_inset(fb, tray, p);
        let x = tray.x + 6;
        let y = tray.y + (tray.h - 16) / 2;
        let speaker = Rect::new(x + 22, y, 16, 16);
        if click && speaker.contains(mouse.x, mouse.y) {
            pcspeaker::set_enabled(!pcspeaker::is_enabled());
        }
        let enabled = pcspeaker::is_enabled();
        let playing = pcspeaker::current_hz() > 0;
        let linked = hw.link_up;
        if style == ChromeStyle::Compact {
            let link = if linked { IconKind::LinkUp } else { IconKind::LinkDown };
            symbol_16(fb, x, y, link, if linked { p.accent } else { p.muted });
            if speaker.contains(mouse.x, mouse.y) {
                let controls = ControlStyle::new(style, *p);
                fb.fill_rect(speaker.x - 3, y - 4, 22, 24, if mouse.left { controls.press() } else { controls.hover() });
            }
            let sound = if enabled { IconKind::Speaker } else { IconKind::Muted };
            symbol_16(fb, speaker.x, y, sound, if playing { p.accent } else { p.text });
            symbol_16(fb, x + 44, y, IconKind::Activity, p.text);
        } else {
            icons::draw_tray_link(fb, x, y, linked);
            icons::draw_tray_speaker(fb, speaker.x, y, enabled, playing);
            icons::draw_tray_meter(fb, x + 44, y, 0);
            fb.fill_rect(x + 67, y, 1, 16, p.highlight);
        }
        fb.fill_rect(x + 66, y, 1, 16, p.shadow);
        let text_x = x + 74;
        let text_y = tray.y + (tray.h - CHAR_H) / 2;
        let clock_x = text_x + 8 * CHAR_W - fb.text_width(&hw.clock_hms, false);
        fb.draw_text(clock_x, text_y, &hw.clock_hms, p.text, false);
    }

    fn toggle_start(&mut self, keyboard: bool) {
        self.pressed_start = false;
        self.menu = if self.menu.is_none() {
            Some(ShellMenu { first: 0, page: MenuPage::Start, index: 0, keyboard, pressed: None })
        } else {
            None
        };
    }

    fn menu_entries(&self, page: MenuPage) -> Vec<MenuEntry> {
        use IconKind::{Apps, ChevronLeft, Computer, Console, Events, Folder, Gateway, KuiLogo, OpenUi, Power, Restart, RestartDesktop, RunPrompt};
        let compact_mode = self.chrome_style == ChromeStyle::Compact;
        let mut entries = match page {
            MenuPage::Start => vec![
                MenuEntry { label: "Run...".into(), icon: RunPrompt, action: MenuAction::Window(WinKind::Run) },
                MenuEntry { label: "Apps".into(), icon: if compact_mode { Apps } else { Folder }, action: MenuAction::Page(MenuPage::Apps) },
                MenuEntry { label: "Examples".into(), icon: IconKind::App, action: MenuAction::Page(MenuPage::Examples) },
                MenuEntry { label: "Open file...".into(), icon: Folder, action: MenuAction::Window(WinKind::Info) },
                MenuEntry { label: "Terminal".into(), icon: Console, action: MenuAction::Window(WinKind::Terminal) },
                MenuEntry { label: "GNU Emacs".into(), icon: IconKind::App, action: MenuAction::App("emacs") },
                MenuEntry { label: "Event Recorder".into(), icon: Events, action: MenuAction::Window(WinKind::Events) },
                MenuEntry { label: "OpenUI".into(), icon: OpenUi, action: MenuAction::Window(WinKind::Monitor) },
                MenuEntry { label: "Gateway setup".into(), icon: Gateway, action: MenuAction::App("gateway") },
                MenuEntry { label: "About kui".into(), icon: KuiLogo, action: MenuAction::Window(WinKind::About) },
                MenuEntry { label: "Power".into(), icon: Power, action: MenuAction::Page(MenuPage::Power) },
            ],
            MenuPage::Apps => {
                let mut v = vec![
                    MenuEntry { label: "System".into(), icon: Computer, action: MenuAction::App("system") },
                    MenuEntry { label: "Event Recorder".into(), icon: Events, action: MenuAction::App("events") },
                    MenuEntry { label: "Linux Program".into(), icon: IconKind::Linux, action: MenuAction::App("linux-demo") },
                    MenuEntry { label: "OpenUI 3D".into(), icon: IconKind::App, action: MenuAction::App("openui3d") },
                ];
                for (label, slug, _) in OUI_EXAMPLES {
                    v.push(MenuEntry { label: label.into(), icon: app_icon(slug), action: MenuAction::Example(slug) });
                }
                v
            }
            MenuPage::Examples => DEMOS
                .iter()
                .map(|(label, slug, icon)| {
                    let action = match *slug {
                        "theme" => MenuAction::ThemeClassic,
                        s if s.starts_with("info-") => MenuAction::Prompt(s),
                        s => MenuAction::Example(s),
                    };
                    MenuEntry { label: (*label).into(), icon: *icon, action }
                })
                .collect(),
            MenuPage::Power => vec![
                MenuEntry { label: "Shut down".into(), icon: Power, action: MenuAction::Window(WinKind::Power(PowerAction::Shutdown)) },
                MenuEntry { label: "Restart".into(), icon: if compact_mode { Restart } else { Power }, action: MenuAction::Window(WinKind::Power(PowerAction::Restart)) },
                MenuEntry { label: "Restart desktop".into(), icon: if compact_mode { RestartDesktop } else { Power }, action: MenuAction::RestartDesktop },
            ],
        };
        if compact_mode && page != MenuPage::Start {
            entries.insert(0, MenuEntry { label: "Back".into(), icon: ChevronLeft, action: MenuAction::Back(page) });
        }
        entries
    }

    fn menu_back(&mut self, page: MenuPage, keyboard: bool) {
        if page == MenuPage::Start {
            self.menu = None;
        } else {
            let entries = self.menu_entries(MenuPage::Start);
            let index = entries
                .iter()
                .position(|e| matches!(e.action, MenuAction::Page(p) if p == page))
                .unwrap_or(0);
            self.menu = Some(ShellMenu { first: 0, page: MenuPage::Start, index, keyboard, pressed: None });
        }
    }

    fn menu_key(&mut self, key: KeyEvent) -> bool {
        let Some(menu) = self.menu.as_mut() else { return false; };
        menu.pressed = None;
        menu.keyboard = true;
        let page = menu.page;
        let index = menu.index;
        let first = menu.first;
        let entries = self.menu_entries(page);
        let len = entries.len().max(1);
        match key {
            KeyEvent::Up | KeyEvent::Down | KeyEvent::Tab => {
                let step = if key == KeyEvent::Up { len - 1 } else { 1 };
                self.menu = Some(ShellMenu { page, first, index: (index + step) % len, keyboard: true, pressed: None });
            }
            KeyEvent::Enter => self.menu_action(&entries, index, true),
            KeyEvent::Right if entries.get(index).is_some_and(|e| matches!(e.action, MenuAction::Page(_))) => {
                self.menu_action(&entries, index, true);
            }
            KeyEvent::Escape | KeyEvent::Left => self.menu_back(page, true),
            KeyEvent::Super => self.toggle_start(true),
            _ => {}
        }
        true
    }

    fn menu_action(&mut self, entries: &[MenuEntry], index: usize, keyboard: bool) {
        let Some(entry) = entries.get(index).cloned() else { return; };
        self.menu = None;
        match entry.action {
            MenuAction::Back(page) => self.menu_back(page, keyboard),
            MenuAction::Page(page) => {
                let first = usize::from(self.chrome_style == ChromeStyle::Compact);
                self.menu = Some(ShellMenu { first: 0, page, index: first, keyboard, pressed: None });
            }
            MenuAction::Window(WinKind::Info) => {
                self.open_info("Open file", "Embedded OpenUI examples on this console:\n  plasma.oui, synth.oui, pulse.oui,\n  dashboard.oui, inspector.oui\n\nOpen them from Start -> Apps.");
            }
            MenuAction::Window(kind) => self.open_shell(kind),
            MenuAction::App(app) => match app {
                "emacs" => self.open_info("GNU Emacs", "GNU Emacs on x86 runs inside kui's Linux userland ABI (ELF64).\n\nPowerPC cannot execute x86-64 ELF binaries natively; native PowerPC terminal and OpenUI apps are available from Start."),
                "gateway" => self.open_info("Gateway setup", "The PC Gateway bridge uses x86 userland helpers over a serial socket.\n\nOn Xbox 360, native OpenUI programs can be launched directly from Start -> Apps."),
                _ => self.open_app(app),
            },
            MenuAction::Example(slug) => self.launch_example(slug),
            MenuAction::Prompt(s) => {
                if s.contains("linux") {
                    self.open_app("linux-demo");
                } else {
                    self.open_info("Offline Desk", "All OpenUI apps run directly on PowerPC without network access.");
                }
            }
            MenuAction::RestartDesktop => self.restart_shell(),
            MenuAction::ThemeClassic => {
                self.chrome_style = if self.chrome_style == ChromeStyle::Compact {
                    ChromeStyle::Classic
                } else {
                    ChromeStyle::Compact
                };
            }
        }
    }

    fn draw_start_menu(&mut self, fb: &mut Framebuffer, frame: &ShellInput, down: bool, up: bool) {
        let mouse = frame.mouse;
        let Some(menu) = self.menu.as_ref() else { return; };
        let entries = self.menu_entries(menu.page);
        let controls = ControlStyle::new(self.chrome_style, Win95Palette::default());
        let page = menu.page;
        let keyboard = menu.keyboard;
        let mut index = menu.index.min(entries.len().saturating_sub(1));
        let pressed_in = menu.pressed;

        // Port of launcher.rs MenuState::draw layout (identical geometry and dividers).
        use crate::gfx::controls::compact::{
            ACTION_GAP as GAP, MENU_ROW as ROW, MENU_WIDTH as WIDTH, UNIT as PAD,
        };
        let area = self.area;
        let p = controls.palette;
        let is_div = |idx: usize| -> bool {
            match page {
                MenuPage::Start => matches!(
                    entries[idx].action,
                    MenuAction::Window(WinKind::Info) | MenuAction::Window(WinKind::Monitor) | MenuAction::Page(MenuPage::Power)
                ),
                _ => idx == 1,
            }
        };
        let groups = (0..entries.len()).filter(|&i| is_div(i)).count() as i32;
        let capacity = ((area.h - 2 * PAD) / ROW).max(1) as usize;
        let visible = entries.len().min(capacity);
        let max_first = entries.len() - visible;
        let mut first = menu.first.min(max_first).clamp(index.saturating_sub(visible - 1), index);
        let rows_height = 2 * PAD + visible as i32 * ROW;
        let grouped = visible == entries.len() && rows_height + groups * GAP <= area.h;
        let height = (rows_height + if grouped { groups * GAP } else { 0 }).min(area.h);
        let margin = PAD.min(area.w / 2);
        let bounds = Rect::new(
            area.x + margin,
            area.y + area.h - height,
            WIDTH.min(area.w - 2 * margin),
            height,
        );

        if frame.wheel != 0 && !mouse.left && !up && bounds.contains(mouse.x, mouse.y) {
            first = first.saturating_add_signed(frame.wheel.saturating_mul(-WHEEL_ROWS) as isize).min(max_first);
            index = index.clamp(first, first + visible - 1);
        }

        let old_clip = fb.clip();
        fb.set_clip(Some(bounds));
        controls.panel(fb, bounds);

        let mut new_pressed = pressed_in;
        let mut hit = None;
        let mut y = bounds.y + PAD;
        let scrolling = visible < entries.len();
        let width = (bounds.w - 2 * PAD - if scrolling { GAP } else { 0 }).max(0);
        if scrolling {
            let track = visible as i32 * ROW;
            let thumb = (track * visible as i32 / entries.len() as i32).max(4);
            let offset = (track - thumb) * first as i32 / (entries.len() - visible) as i32;
            fb.fill_rect(bounds.x + bounds.w - 8, y + offset, 4, thumb, p.muted);
        }
        if down {
            new_pressed = None;
        }
        for (idx, entry) in entries.iter().enumerate().skip(first).take(visible) {
            if grouped && is_div(idx) {
                controls.rule(fb, bounds.x + 12, y + GAP / 2, width - 16);
                y += GAP;
            }
            let row = Rect::new(bounds.x + PAD, y, width, ROW);
            let over = row.contains(mouse.x, mouse.y) && bounds.contains(mouse.x, mouse.y);
            if over {
                hit = Some(idx);
                if down {
                    new_pressed = Some(idx);
                }
            }
            let selected = idx == index;
            let state = ControlState {
                hovered: over && !mouse.left,
                pressed: over
                    && mouse.left
                    && new_pressed == Some(idx),
                focused: selected && keyboard,
                disabled: false,
            };
            controls.row(fb, row, p.face, selected, state);
            let icon_y = row.y + (ROW - 16) / 2;
            let line_y = fb.text_face().center_line(row.y, ROW);
            symbol_16(fb, row.x + 8, icon_y, entry.icon, p.text);
            let right = row.x + row.w - 8;
            let trailing = match entry.action {
                MenuAction::Page(_) if row.w >= 64 => {
                    symbol_16(fb, right - 16, icon_y, IconKind::ChevronRight, p.muted);
                    24
                }
                MenuAction::Back(page) => {
                    let title = page.title();
                    let w = fb.text_width(title, true).min((row.w - 96).max(0));
                    fb.draw_text_clipped(right - w, line_y, w, title, p.muted, true);
                    w + 8
                }
                _ => 0,
            };
            fb.draw_text_clipped(
                row.x + 32,
                line_y,
                row.w - 40 - trailing,
                &entry.label,
                p.text,
                false,
            );
            y += ROW;
        }
        fb.set_clip(old_clip);

        if let Some(m) = self.menu.as_mut() {
            m.pressed = new_pressed;
            m.index = index;
            m.first = first;
        }

        if down && !bounds.contains(mouse.x, mouse.y) {
            self.menu = None;
        } else if up {
            if let Some(pressed_idx) = new_pressed {
                if hit == Some(pressed_idx) {
                    self.menu_action(&entries, pressed_idx, false);
                    return;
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
                self.pressed = Some((id, m.x, m.y));
                return;
            }
            self.focus(id);
            if chrome.resize_grip.is_some_and(over) {
                if let Some(win) = self.windows.iter().find(|w| w.id == id) {
                    self.resizing_win = Some((id, win.rect.w - m.x, win.rect.h - m.y));
                }
                return;
            }
            if over(chrome.titlebar) {
                if let Some(w) = self.windows.iter().find(|w| w.id == id).filter(|w| w.restore_rect.is_none()) {
                    self.dragging_win = Some((id, m.x - w.rect.x, m.y - w.rect.y));
                }
                return;
            }
            if over(chrome.body) || over(chrome.statusbar) {
                self.pressed = Some((id, m.x, m.y));
            }
        }
        if up {
            if let Some(button) = caption.filter(|button| {
                self.pressed.is_some_and(|(window, x, y)| window == id && chrome.caption_at(x, y) == Some(*button))
            }) {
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
        let Some(target) = hits.into_iter().rev().find(|hit| over(hit.rect)) else { return; };
        let activate_on_down = matches!(
            target.kind,
            ShellAction::SysTab(_) | ShellAction::ClockShift(_) | ShellAction::RunInput(_) | ShellAction::WifiField(_)
        ) || matches!(
            target.kind,
            ShellAction::OpenUi(HitKind::TextVar(..) | HitKind::SliderVar { .. } | HitKind::ToggleVar(..) | HitKind::TabSelect { .. })
        );
        let activate = if activate_on_down {
            down
        } else {
            up && self.pressed.is_some_and(|(w, x, y)| w == id && target.rect.contains(x, y))
        };
        if down {
            self.control_focus = Some((id, format!("hit-{}", target.rect.x)));
        }
        if activate {
            self.dispatch_shell_action(id, target.kind, m.x, target.rect);
        }
    }

    fn dispatch_shell_action(&mut self, id: usize, kind: ShellAction, x: i32, _rect: Rect) {
        match kind {
            ShellAction::RunInput(view) => {
                self.prompt_focused = true;
                self.control_focus = None;
                self.prompt_edit.click(&self.prompt_input, view, x);
            }
            ShellAction::RunSubmit => self.submit_run(),
            ShellAction::Close => self.close(id),
            ShellAction::ConfirmPower => self.execute_power_dialog(),
            ShellAction::PlayChord => {
                pcspeaker::set_enabled(true);
                pcspeaker::play_tone(440, 260);
            }
            ShellAction::OpenSynth => self.launch_example("synth"),
            ShellAction::OpenExample(slug) => {
                if slug == "theme" {
                    self.chrome_style = ChromeStyle::Classic;
                } else {
                    self.launch_example(slug);
                }
            }
            ShellAction::ClearEvents => {
                self.events.clear();
                self.log_event("Event log cleared".into());
            }
            ShellAction::SysTab(page) => {
                self.sys_page = page.min(PAGE_LABELS.len() - 1);
                self.prompt_focused = false;
            }
            ShellAction::ClockShift(delta) => {
                self.clock_offset_secs += delta;
            }
            ShellAction::OpenUi(hk) => self.dispatch_openui(id, hk, x),
            ShellAction::OpenShellKind(k) => self.open_shell(k),
            ShellAction::WifiSelect(i) => {
                let aps = self.wifi_bridge.networks();
                if i < aps.len() {
                    self.wifi_sel = i;
                    self.wifi_field = 0;
                    self.wifi_ssid_field = aps[i].ssid.clone();
                    if self.wifi_ssid_field == "<hidden>" {
                        self.wifi_ssid_field.clear();
                    }
                }
            }
            ShellAction::WifiRescan => {
                self.wifi_bridge.rescan();
                self.wifi_msg.clear();
            }
            ShellAction::WifiConnect => self.wifi_connect_selected(),
            ShellAction::WifiDisconnect => {
                self.wifi_bridge.disconnect();
                self.wifi_msg = "Disconnect requested".into();
            }
            ShellAction::WifiPing => {
                self.wifi_msg = match self.wifi_bridge.ping_gateway() {
                    Ok(()) => "Gateway ping started".into(),
                    Err(e) => e,
                };
            }
            ShellAction::WifiFetch => self.wifi_fetch_action(),
            ShellAction::WifiField(field) => {
                self.wifi_field = field.clamp(1, 3);
                let len = match self.wifi_field {
                    1 => self.wifi_ssid_field.len(),
                    2 => self.wifi_pass.len(),
                    _ => self.wifi_url.len(),
                };
                self.wifi_edit.reset(len);
            }
        }
    }

    fn dispatch_openui(&mut self, id: usize, hk: HitKind, x: i32) {
        match hk {
            HitKind::Pin => {
                if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                    let slug = w.title.to_ascii_lowercase().replace(' ', "-");
                    w.pinned_name = Some(slug);
                }
            }
            HitKind::Close => self.close(id),
            HitKind::Action(actions) => {
                let mut external = Vec::new();
                if let Some(o) = self.windows.iter_mut().find(|w| w.id == id).and_then(|w| w.oui.as_mut()) {
                    let mut host = XenonHost {
                        hw: &self.boot_hardware,
                        now_ms: self.now_ms,
                        context: &mut self.oui_ctx,
                        events: &self.events,
                    };
                    match o.runtime.run_actions(&actions, &o.parser.program, &mut host) {
                        Ok(ext) => external = ext,
                        Err(failure) => {
                            o.error = Some(format!("{}", failure.diagnostic));
                        }
                    }
                }
                let mut close_requested = false;
                for action in external {
                    match action.name.as_str() {
                        "CloseWindow" => close_requested = true,
                        "InstallApp" | "PinApp" => {
                            if let Some(w) = self.windows.iter_mut().find(|w| w.id == id) {
                                w.pinned_name = Some(w.title.to_ascii_lowercase().replace(' ', "-"));
                            }
                        }
                        "ToAssistant" => {
                            if let Some(Value::Str(prompt)) = action.args.first() {
                                let p = prompt.to_ascii_lowercase();
                                if p.contains("synth") {
                                    self.launch_example("synth");
                                } else if p.contains("plasma") {
                                    self.launch_example("plasma");
                                } else {
                                    self.open_info("OpenUI action", prompt);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if close_requested {
                    self.close(id);
                    return;
                }
                self.reeval_window(id);
            }
            HitKind::ToggleVar(name, value) => {
                if let Some(o) = self.windows.iter_mut().find(|w| w.id == id).and_then(|w| w.oui.as_mut()) {
                    o.runtime.set_var(&name, Value::Bool(value));
                }
                self.reeval_window(id);
            }
            HitKind::SliderVar { var_name, min, max, track_x, track_w } => {
                let frac = (f64::from(x - track_x) / f64::from(track_w.max(1))).clamp(0.0, 1.0);
                let val = min + frac * (max - min);
                if let Some(o) = self.windows.iter_mut().find(|w| w.id == id).and_then(|w| w.oui.as_mut()) {
                    o.runtime.set_var(&var_name, Value::Num(val));
                }
                self.dragging_slider = Some(SliderDrag {
                    id,
                    variable: var_name,
                    min,
                    max,
                    x: track_x,
                    width: track_w,
                });
                self.reeval_window(id);
            }
            HitKind::TabSelect { tab_group, value } => {
                self.active_tabs.insert(tab_group, value);
            }
            HitKind::TextVar(name, view) => {
                let value = self.windows.iter().find(|w| w.id == id)
                    .and_then(|w| w.oui.as_ref())
                    .and_then(|o| o.runtime.vars.get(&name))
                    .and_then(|v| match v { Value::Str(s) => Some(s.clone()), _ => None });
                if let Some(value) = value {
                    self.text_edit.click(&value, view, x);
                    self.text_focus = Some((id, name));
                    self.text_drag = Some((id, view, x));
                }
            }
            HitKind::RunSubmit => self.submit_run(),
            HitKind::RunInput(view) => {
                self.prompt_focused = true;
                self.prompt_edit.click(&self.prompt_input, view, x);
            }
            _ => {}
        }
    }

    fn reeval_window(&mut self, id: usize) {
        let Some(o) = self.windows.iter_mut().find(|w| w.id == id).and_then(|w| w.oui.as_mut()) else { return; };
        let mut host = XenonHost {
            hw: &self.boot_hardware,
            now_ms: self.now_ms,
            context: &mut self.oui_ctx,
            events: &self.events,
        };
        if let Ok(mut result) = o.runtime.evaluate(&o.parser.program, &mut host) {
            apply_mutations(&mut self.oui_ctx, core::mem::take(&mut result.new_mutations), &mut self.hud_lines);
        }
    }
}

fn active_str(active: bool) -> String {
    if active {
        "Window focused".into()
    } else {
        "Window inactive".into()
    }
}

/// Deterministic reference scene used to prove bit-exact cross-architecture parity
/// between PowerPC QEMU and native x86_64 host rendering (and for image diffs).
pub fn reference_hardware() -> ShellHardware {
    ShellHardware {
        ram_mib: 512,
        cpu_online: 1,
        cpu_total: 6,
        timer_hz: 100,
        timer_name: "xenon-tb".into(),
        audio_name: "Xenon DAC".into(),
        heap_used_kb: 16 * 1024 + 234,
        heap_cap_kb: 32 * 1024,
        drivers: vec![
            "framebuffer".into(),
            "xenos".into(),
            "xenon-tb".into(),
            "smc-uart".into(),
            "usb-ohci".into(),
        ],
        fdt_model: "Xbox 360".into(),
        fb_base: 0x1E00_0000,
        boot_from_xell: true,
        usb_text: "ohci0: 4 ports ready".into(),
        usb_ports: 4,
        usb_connected: 0,
        clock_hms: "20:48:30".into(),
        link_up: false,
        wifi_text: "Not detected".into(),
    }
}

pub fn reference_script(width: i32, height: i32, style: ChromeStyle) -> Vec<Vec<u32>> {
    let mut fb = Framebuffer::offscreen(width as usize, height as usize);
    let console = BootConsole::new(&fb);
    let hw = reference_hardware();
    let mut shell = Shell::new(width, height, style, hw.clone(), console);

    let idle_mouse = |x, y| MouseState { x, y, left: false, right: false, middle: false };
    let step = |shell: &mut Shell, fb: &mut Framebuffer, mouse: MouseState, keys: Vec<KeyEvent>, now_ms: u64| {
        shell.render_and_interact(fb, &ShellInput { mouse, wheel: 0, keys, now_ms }, hw.clone());
    };

    // Checkpoint 0: default desktop settle.
    for i in 0..3 {
        step(&mut shell, &mut fb, idle_mouse(800, 360), Vec::new(), 4_000 + i * 33);
    }
    let mut frames: Vec<Vec<u32>> = Vec::new();
    frames.push(fb.back.clone());

    // Checkpoint 1: real mouse click on Start button opens Start menu.
    let (sx, sy) = (40, height - 16);
    step(&mut shell, &mut fb, MouseState { x: sx, y: sy, left: true, right: false, middle: false }, Vec::new(), 4_200);
    step(&mut shell, &mut fb, MouseState { x: sx, y: sy, left: false, right: false, middle: false }, Vec::new(), 4_230);
    step(&mut shell, &mut fb, idle_mouse(800, 360), Vec::new(), 4_260);
    assert!(shell.menu.is_some(), "mouse click on Start button must open menu");
    frames.push(fb.back.clone());

    // Checkpoint 2: Escape closes menu, then real mouse click on Run window's Plasma button.
    step(&mut shell, &mut fb, idle_mouse(800, 360), vec![KeyEvent::Escape], 4_400);
    let pb = shell.last_run_quick[1]; // index 1 = Plasma quick button painted in Run dialog
    assert!(pb.w > 0 && pb.h > 0, "Plasma quick button must be laid out");
    let (px, py) = (pb.x + pb.w / 2, pb.y + pb.h / 2);
    step(&mut shell, &mut fb, MouseState { x: px, y: py, left: true, right: false, middle: false }, Vec::new(), 4_500);
    step(&mut shell, &mut fb, idle_mouse(px, py), Vec::new(), 4_520);
    step(&mut shell, &mut fb, idle_mouse(px, py), Vec::new(), 4_540);
    assert!(
        shell.windows.iter().any(|w| w.kind == WinKind::OpenUi && w.title.contains("Plasma")),
        "clicking Run Plasma button must launch OpenUI Plasma window"
    );
    for i in 0..4 {
        step(&mut shell, &mut fb, idle_mouse(800, 360), Vec::new(), 5_000 + i * 100);
    }
    frames.push(fb.back.clone());

    // Checkpoint 3: open Terminal and type "help" + Enter via keyboard events.
    shell.open_shell(WinKind::Terminal);
    let before_lines = shell.terminal_lines.len();
    let mut now_ms = 6_000;
    for k in [
        KeyEvent::Char('h'),
        KeyEvent::Char('e'),
        KeyEvent::Char('l'),
        KeyEvent::Char('p'),
        KeyEvent::Enter,
    ] {
        step(&mut shell, &mut fb, idle_mouse(800, 360), vec![k], now_ms);
        now_ms += 40;
    }
    assert!(shell.terminal_lines.len() > before_lines, "typed help command must execute in terminal");
    assert!(
        shell.terminal_lines.iter().any(|l| l.contains("open <app>")),
        "terminal help output must list commands"
    );
    frames.push(fb.back.clone());

    // Checkpoints 4 and 5: stationary pointer, same time, only the wheel changes.
    shell.terminal_lines = (1..=60).map(|n| format!("Terminal history line {n}")).collect();
    let mut tick = ShellInput { mouse: idle_mouse(width / 2, height / 2), wheel: 0, keys: vec![], now_ms };
    shell.render_and_interact(&mut fb, &tick, hw.clone());
    frames.push(fb.back.clone());
    tick.wheel = 1;
    shell.render_and_interact(&mut fb, &tick, hw);
    assert_eq!(shell.windows.last().unwrap().scrollback, 3);
    frames.push(fb.back);

    frames
}

#[cfg(test)]
mod wheel_tests {
    use super::*;

    fn render(shell: &mut Shell, fb: &mut Framebuffer, x: i32, y: i32, wheel: i32) {
        let mouse = MouseState { x, y, left: false, right: false, middle: false };
        let input = ShellInput { mouse, wheel, keys: vec![], now_ms: 6000 };
        shell.render_and_interact(fb, &input, reference_hardware());
    }

    #[test]
    fn terminal_wheel_moves_output_once_and_reverses() {
        for style in [ChromeStyle::Compact, ChromeStyle::Classic] {
            let mut fb = Framebuffer::offscreen(800, 600);
            let mut shell = Shell::new(800, 600, style, reference_hardware(), BootConsole::new(&fb));
            shell.windows.clear();
            shell.open_shell(WinKind::Terminal);
            shell.terminal_lines = (1..=60).map(|n| format!("row {n}")).collect();
            render(&mut shell, &mut fb, 400, 300, 0);
            // Compare the entire output and prompt. Parallel icon tests can
            // install a pack that changes desktop and caption pixels mid-test.
            let r = shell.windows[0].rect;
            let terminal_pixels = |fb: &Framebuffer| {
                fb.back.chunks_exact(fb.width as usize)
                    .skip((r.y + 32) as usize)
                    .take((r.h - 36) as usize)
                    .flat_map(|row| &row[r.x as usize..(r.x + r.w) as usize])
                    .copied().collect::<Vec<_>>()
            };
            let latest = terminal_pixels(&fb);
            render(&mut shell, &mut fb, 400, 300, 1);
            assert!(latest != terminal_pixels(&fb), "wheel-up left the terminal unchanged");
            let older = terminal_pixels(&fb);
            render(&mut shell, &mut fb, 400, 300, 0);
            assert!(terminal_pixels(&fb) == older, "wheel tick repeated on idle frame");
            render(&mut shell, &mut fb, 400, 300, -1);
            assert!(terminal_pixels(&fb) == latest, "wheel-down did not restore the terminal");
            render(&mut shell, &mut fb, 400, 300, -16);
            assert!(terminal_pixels(&fb) == latest, "scrolled past the newest line");
            render(&mut shell, &mut fb, 400, 300, 16);
            let oldest = terminal_pixels(&fb);
            render(&mut shell, &mut fb, 400, 300, 1);
            assert!(terminal_pixels(&fb) == oldest, "scrolled past the oldest line");
            shell.terminal_input = "version".into();
            shell.run_terminal_command();
            assert_eq!(shell.windows[0].scrollback, 0);
        }
    }

    #[test]
    fn wheel_targets_only_exposed_history_and_preserves_focus() {
        let mut fb = Framebuffer::offscreen(800, 600);
        let mut shell = Shell::new(800, 600, ChromeStyle::Compact, reference_hardware(), BootConsole::new(&fb));
        shell.windows.clear();
        shell.open_shell(WinKind::Events);
        shell.open_shell(WinKind::Monitor);
        shell.events = (0..64).map(|n| format!("event {n}")).collect();
        shell.hud_lines = shell.events.clone();
        let active = shell.active_id();
        render(&mut shell, &mut fb, 500, 200, 2); // monitor covers events
        render(&mut shell, &mut fb, 200, 200, 1); // exposed part of events
        render(&mut shell, &mut fb, 500, 28, 1);  // monitor title
        render(&mut shell, &mut fb, 500, 597, 1); // taskbar
        assert_eq!(shell.active_id(), active);
        assert_eq!(shell.windows[1].scrollback, 6);
        assert_eq!(shell.windows[0].scrollback, 3);
        shell.events.clear();
        render(&mut shell, &mut fb, 200, 200, 0);
        assert_eq!(shell.windows[0].scrollback, 0);
        shell.windows[1].rect.h = 540;
        shell.hud_lines.truncate(25);
        render(&mut shell, &mut fb, 500, 200, 0);
        assert_eq!(shell.windows[1].scrollback, 0);
    }

    #[test]
    fn menu_and_boot_log_consume_wheel_without_scrolling_underneath() {
        let mut fb = Framebuffer::offscreen(640, 240);
        let mut shell = Shell::new(640, 240, ChromeStyle::Compact, reference_hardware(), BootConsole::new(&fb));
        shell.windows.clear();
        shell.open_shell(WinKind::Terminal);
        for n in 0..40 {
            shell.terminal_lines.push(format!("row {n}"));
            shell.boot_console.record(format!("log {n}"));
        }
        shell.toggle_start(false);
        render(&mut shell, &mut fb, 80, 100, -1);
        assert_eq!(shell.menu.as_ref().unwrap().first, 3);
        render(&mut shell, &mut fb, 400, 100, 1);
        assert_eq!(shell.menu.as_ref().unwrap().first, 3);
        render(&mut shell, &mut fb, 80, 100, 1);
        assert_eq!(shell.menu.as_ref().unwrap().first, 0);
        shell.toggle_start(false);
        shell.boot_console.navigate(Navigation::Open);
        render(&mut shell, &mut fb, 80, 100, 0);
        let latest = fb.back.clone();
        render(&mut shell, &mut fb, 80, 100, 1);
        assert!(latest != fb.back);
        render(&mut shell, &mut fb, 80, 100, -1);
        assert!(latest == fb.back);
        assert_eq!(shell.windows[0].scrollback, 0);
    }
}

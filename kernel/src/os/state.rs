//! OpenUI runtime state, kernel queries, and hardware-backed actions.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::arch::{pic_pit, smp};
use crate::drivers::{ac97, pci::PciDevice, pcspeaker, rtc, touchpad, xhci};
use crate::gfx::{win95::Win95Palette, Rect};
use crate::mm::allocator;
use crate::net;
use crate::task;
use openui_core::approval::{Approvals, DriverEffect, Stage};
use openui_core::apps::{AppRegistry, LinkEvent, LinkTracker, LinuxMode, MAX_LINK_EVENTS, MIXER_ID, STOPWATCH_ID, WATCH_ID};
use openui_core::desktop_setup::DesktopSetup;
use openui_core::eval::{EvalResult, KernelHost, KernelMutation, Runtime};
use openui_core::parser::StreamingParser;
use openui_core::themes::{ThemeDefinition, ThemeHistory};
use openui_core::vm::{HostCall, KuiVm};
use openui_core::widgets::{WidgetCommand, WidgetRegistry};
use openui_core::Value;

use super::desktop_store::{DesktopSave, DesktopStore, DesktopView, SetupUndo};
use super::events::{DesktopEvent, EventRecorder};
use super::mutations::{self, Outcome, Review};

const EVENT_VIEW: &str = r#"root = Window("Event Recorder", 560, 350, [filters, log, guide])
$filter = "all"
filters = Buttons([Button("All", @Set($filter, "all"), $filter == "all" ? "primary" : "secondary"), Button("Shell", @Set($filter, "shell"), $filter == "shell" ? "primary" : "secondary"), Button("Network", @Set($filter, "network"), $filter == "network" ? "primary" : "secondary"), Button("Processes", @Set($filter, "process"), $filter == "process" ? "primary" : "secondary")], "row")
events = Query("sys.events", {filter: $filter, limit: 10}, {lines: []})
log = LogView(events.lines, "Seconds    Latest events first", events.levels)
guide = Text("Showing the last ten matches. Times are seconds since boot.", "muted")
"#;

const LINUX_VIEW: &str = r#"root = Window("Linux Program", 540, 240, [status, log, guide])
app = Query("sys.linux", {}, {})
status = Stat("Linux x86-64 process", app.status, "Boot-loaded ELF")
log = LogView(app.lines, "Standard output")
guide = Text("In Run, use /linux to run again or /linux /data/FILE to pass a path.", "muted")
"#;

const WELCOME_OUI: &str = r#"root = Window("System", 560, 400, [Tabs([tab_ov, tab_proc, tab_net, tab_hw, tab_widgets])])
mem = Query("sys.mem", {})
sys = Query("sys.info", {})
pci = Query("sys.pci", {})
procs = Query("sys.procs", {})
netinfo = Query("sys.net", {})
hw = Query("sys.hw", {})
tab_ov = TabItem("overview", "General", Stack([stats, mem_box, actions]))
stats = Row([Stat("Usable RAM", mem.ram_mb + " MiB", "Physical memory"), Stat("CPUs", hw.cpus_online + "/" + hw.cpus_total, "SMP online"), Stat("Audio", hw.audio_name, hw.ac97 || hw.hda ? "PCM output" : "Single tone")])
mem_box = GroupBox("Heap usage", [Progress("Allocated", mem.used_kb, mem.total_kb), Sparkline(mem.history)])
actions = Buttons([Button("Test tone", @Syscall("audio.play", {hz: 523, ms: 220, wave: 0}), "secondary"), Button("Open Synth", @ToAssistant("Build a clean stereo synthesizer with piano keys, waveform selector, and note duration slider"), "primary")], "row")
tab_proc = TabItem("procs", "Processes", Stack([pstats, ptbl, pbtns]))
pstats = Row([Stat("Context switches", procs.switches, "IRQ0 preemptive"), Stat("int 0x80 calls", procs.total_syscalls, "Ring-3 ABI")])
ptbl = Table([Col("PID", procs.pids), Col("Name", procs.names), Col("Ring", procs.rings), Col("Ticks", procs.ticks), Col("Syscalls", procs.syscalls)])
pbtns = Buttons([Button("Spawn User Task", @Syscall("proc.spawn", {name: "worker"}), "primary")], "row")
tab_net = TabItem("net", "Network", netinfo.present ? Stack([nstats, nbox, nbtns]) : Text("No network adapter detected.", "muted"))
nstats = Row([Stat("IP Address", netinfo.ip, netinfo.adapter), Stat("Gateway", netinfo.gateway, netinfo.ping_label), Stat("Packets", netinfo.rx + " / " + netinfo.tx, "RX / TX")])
nbox = GroupBox("Interface", [TextContent("MAC: " + netinfo.mac, "normal")])
nbtns = netinfo.link ? Button("Ping Gateway", @Syscall("net.ping", {ip: netinfo.gateway}), "primary") : Text("Link down", "muted")
tab_hw = TabItem("hardware", "Hardware", Stack([hw_stats, pci_tbl, timer_box]))
hw_stats = Row([Stat("USB xHCI", hw.usb_connected + "/" + hw.usb_ports, "ports active"), Stat("Drivers", sys.drivers, sys.modules + " VM modules"), Stat("Timer", sys.pit_hz + " Hz", sys.ticks + " ticks")])
pci_tbl = Table([Col("Vendor", pci.vendors), Col("Device", pci.classes), Col("ID", pci.ids)])
timer_box = GroupBox("System timer", [Buttons([Button("100 Hz", @Syscall("pit.set_hz", {hz: 100}), "secondary"), Button("250 Hz", @Syscall("pit.set_hz", {hz: 250}), "secondary")], "row")])
widgets = Query("sys.widgets", {})
tab_widgets = TabItem("widgets", "Widgets", widgets_page)
widgets_page = widgets.count > 0 ? widget_table : empty_widgets
widget_table = Table([Col("ID", widgets.ids), Col("Label", widgets.labels), Col("Value", widgets.values), Col("Revision", widgets.revisions)])
empty_widgets = TextContent("Try widget memory in Run to show free heap space.", "muted")
"#;

struct ScheduledTask {
    name: String,
    hz: u32,
    module: String,
    last_tick: u64,
    runs: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WindowKind {
    Files,
    Viewer(u32),
    OpenUi,
    System,
    Run,
    Monitor,
    Terminal,
    Surface((u32,u8)),
    ThemePreview,
    SetupPreview,
    AppPreview,
    ControlPreview,
    About,
    #[cfg(feature = "lab-https")]
    Wifi,
    Reddit,
    Gateway,
    Power(crate::drivers::power::Action),
}

pub(super) struct OsWindow {
    pub file_view: Option<super::files::FileView>,
    pub id: usize,
    pub kind: WindowKind,
    pub title: String,
    pub rect: Rect,
    pub restore_rect: Option<Rect>,
    pub minimized: bool,
    pub parser: StreamingParser,
    pub runtime: Runtime,
    pub raw_source: String,
    pub streaming: bool,
    // Keep the last usable frame even when a later definition fails preflight.
    pub stream_root: Option<openui_core::UiNode>,
    pub stream_error: Option<String>,
    pub stream_bytes: usize,
    pub review: Option<Review>,
    pub outcome: Outcome,
    pub widget_preview: Option<String>,
    pub pinned_name: Option<String>,
    pub installed_id: Option<String>,
    pub edit_app: Option<String>,
    pub expect_control: bool,
    pub expect_setup: bool,
    pub fit_content: bool,
    pub auto_place: bool,
}

impl OsWindow {
    pub fn new(id: usize, kind: WindowKind, title: &str, rect: Rect) -> Self {
        Self {
            id,
            file_view: None,
            kind,
            title: title.into(),
            rect,
            restore_rect: None,
            minimized: false,
            parser: StreamingParser::new(),
            runtime: Runtime::new(),
            raw_source: String::new(),
            streaming: false,
            stream_root: None,
            stream_error: None,
            stream_bytes: 0,
            review: None,
            outcome: Outcome::None,
            widget_preview: None,
            pinned_name: None,
            installed_id: None,
            edit_app: None,
            expect_control: false,
            expect_setup: false,
            fit_content: false,
            auto_place: true,
        }
    }

    pub fn begin_stream(&mut self) {
        self.streaming = true;
        self.outcome = Outcome::None;
        self.review = None;
    }

    pub fn evaluate(&mut self, state: &mut KernelState) -> Result<EvalResult, openui_core::Diagnostic> {
        self.runtime.set_streaming(self.streaming);
        let mut result = self.runtime.evaluate(&self.parser.program, state)?;
        if self.stream_error.is_none() && !result.new_mutations.is_empty() {
            let (immediate, held) = state.approvals.stage(core::mem::take(&mut result.new_mutations));
            for change in immediate {
                state.apply_mutation(change);
            }
            match held {
                Stage::VisualOnly => {}
                Stage::Pending(batch) => {
                    self.outcome = Outcome::None;
                    self.review = Some(Review::new(batch));
                }
                Stage::AlreadyApproved { count, reference } => {
                    let receipt = mutations::replay_receipt(count, &reference);
                    state.log(format!("[REVIEW] {receipt}"));
                    self.outcome = Outcome::Replay(receipt);
                }
            }
        }
        Ok(result)
    }

    pub fn read_window_spec(&mut self, result: &EvalResult, area: Rect) {
        if let Some(root) = result.root.as_ref().filter(|node| node.kind == "Window") {
            if let Some(title) = root.str_arg(0) {
                if self.title != title {
                    self.title = title.into();
                }
            }
            // A late Window statement must preserve the geometry captured by Maximize.
            if self.restore_rect.is_none() {
                let rect = &mut self.rect;
                if let Some(w) = root.num_arg(1) {
                    rect.w = (w as i32).clamp(320, 900).min(area.w);
                }
                if let Some(h) = root.num_arg(2) {
                    rect.h = (h as i32).clamp(96, area.h.max(96)).min(area.h);
                }
            }
        }
        if self.review.is_some() {
            let rect = self.restore_rect.as_mut().unwrap_or(&mut self.rect);
            rect.w = rect.w.max(super::mutations::MIN_WIDTH).min(area.w);
            rect.h = (rect.h + super::mutations::HEIGHT).max(super::mutations::MIN_HEIGHT).min(area.h);
            rect.x = rect.x.clamp(0, area.w - rect.w);
            rect.y = rect.y.clamp(0, area.h - rect.h);
        }
    }
}

struct TaskVmHost {
    ticks: u32,
}

impl HostCall for TaskVmHost {
    fn set_pixel(&mut self, _x: i32, _y: i32, _color: u32) {}
    fn fill_rect(&mut self, _x: i32, _y: i32, _w: i32, _h: i32, _color: u32) {}
    fn clear(&mut self, _color: u32) {}
    fn beep(&mut self, hz: u32, ms: u32) {
        pcspeaker::play_tone(hz, ms);
    }
    fn ticks(&self) -> u32 {
        self.ticks
    }
}

pub(super) struct KernelState {
    pub approvals: Approvals,
    pci_devices: Vec<PciDevice>,
    pub drivers: Vec<String>,
    pub modules: BTreeMap<String, KuiVm>,
    custom_syscalls: BTreeMap<String, KuiVm>,
    tasks: Vec<ScheduledTask>,
    pub vfs: BTreeMap<String, String>,
    pub widgets: WidgetRegistry,
    pub installed_apps: AppRegistry,
    pub events: EventRecorder,
    event_link: LinkTracker,
    linux_image: Option<&'static [u8]>,
    linux_text_image: Option<&'static [u8]>,
    pipeline_source: Option<u32>,
    linux_active: Option<(u32, &'static str)>,
    linux_text_mode: Option<LinuxMode>,
    last_recovery: Option<(u64, String)>,
    pub link_tracker: LinkTracker,
    watch_save_pending: bool,
    desktop_store: Option<DesktopStore>,
    setup_undo: Option<SetupUndo>,
    pub theme_history: ThemeHistory,
    pub theme: Win95Palette,
    kernel_log: Vec<String>,
    heap_history: Vec<f64>,
    heap_sample_count: usize,
}

impl KernelState {
    pub(super) fn pci_devices(&self) -> &[PciDevice] {
        &self.pci_devices
    }

    pub(super) fn record_heap_sample(&mut self, used_kib: usize) {
        if self.heap_history.len() >= 24 {
            self.heap_history.remove(0);
        }
        self.heap_history.push(used_kib as f64);
        self.heap_sample_count = (self.heap_sample_count + 1).min(self.heap_history.len());
    }

    pub(super) fn heap_samples(&self) -> &[f64] {
        &self.heap_history[self.heap_history.len() - self.heap_sample_count..]
    }

    pub fn new(
        pci_devices: Vec<PciDevice>,
        linux_image: Option<&'static [u8]>,
        linux_text_image: Option<&'static [u8]>,
        ps2_ports: crate::drivers::ps2::Ports,
        serial_present: bool,
    ) -> Self {
        let mut drivers = vec![
            "framebuffer".to_string(),
            pic_pit::timer_driver().to_string(),
            "cmos-rtc".to_string(),
        ];
        if crate::drivers::bochs::active() { drivers.push("bochs-dispi".into()); }
        if ps2_ports.keyboard {
            drivers.push("ps2-kbd".into());
        }
        if ps2_ports.mouse {
            drivers.push("ps2-mouse".into());
        }
        if serial_present {
            drivers.push("uart-com1".to_string());
        }
        if touchpad::ready() {
            drivers.push("i2c-clickpad".into());
        }
        if net::stats().present {
            drivers.push(net::adapter_name().to_string());
        }
        if xhci::info().present {
            drivers.push("usb-xhci".to_string());
        }
        if crate::drivers::hda::present() { drivers.push("intel-hda".into()); }
        if ac97::info().present {
            drivers.push("intel-ac97".to_string());
        }
        let mut state = Self {
            approvals: Approvals::default(),
            pci_devices,
            drivers,
            modules: BTreeMap::new(),
            custom_syscalls: BTreeMap::new(),
            tasks: Vec::new(),
            vfs: BTreeMap::new(),
            widgets: WidgetRegistry::default(),
            installed_apps: AppRegistry::default(),
            events: EventRecorder::default(),
            event_link: LinkTracker::default(),
            linux_image,
            linux_text_image,
            linux_active: None,
            pipeline_source: None,
            linux_text_mode: None,
            last_recovery: None,
            link_tracker: LinkTracker::default(),
            watch_save_pending: false,
            desktop_store: None,
            setup_undo: None,
            theme_history: ThemeHistory::default(),
            theme: Win95Palette::default(),
            kernel_log: Vec::new(),
            heap_history: vec![12.0; 24],
            heap_sample_count: 0,
        };
        state.vfs.insert(
            "/apps/system.oui".to_string(),
            WELCOME_OUI.to_string(),
        );
        state.vfs.insert("/apps/events.oui".into(), EVENT_VIEW.into());
        if linux_image.is_some() {
            state.vfs.insert("/apps/linux-demo.oui".into(), LINUX_VIEW.into());
        }
        match DesktopStore::open(&state.pci_devices) {
            Ok(Some((store, saved))) => {
                state.drivers.push("widget-disk".into());
                state.desktop_store = Some(store);
                state.widgets = saved.widgets;
                state.setup_undo = saved.undo;
                state.refresh_widgets();
                state.log(format!(
                    "[WIDGET] Loaded {} from disk (generation {})",
                    state.widgets.entries().len(),
                    state.widgets.generation()
                ));
                state.theme_history = saved.themes;
                #[cfg(feature = "selftest")]
                crate::serial_println!("KUI_TEST app_generation={}", saved.apps.generation());
                state.installed_apps = saved.apps;
                if state.installed_apps.get(MIXER_ID).is_some() {
                    state.apply_mixer_output();
                }
                if !state.installed_apps.entries().is_empty() {
                    state.log(format!(
                        "[APP] Loaded {} from disk",
                        state.installed_apps.entries().len()
                    ));
                }
                if let Some(theme) = state.theme_history.active() {
                    state.theme = theme.into();
                    state.log(format!("[THEME] Loaded {}", theme.name));
                }
            }
            Ok(None) => {}
            Err(error) => state.log(format!("[WIDGET] Store unavailable: {}", error)),
        }
        state.events.push(DesktopEvent::Boot);

        state
    }

    pub fn run_tasks(&mut self, now: u64) {
        let timer_hz = pic_pit::timer_hz().max(1) as u64;
        for task in &mut self.tasks {
            let hz = task.hz.max(1) as u64;
            let period = (timer_hz / hz).max(1);
            if now.saturating_sub(task.last_tick) >= period {
                task.last_tick = now;
                task.runs += 1;
                let runs = task.runs as i32;
                if let Some(vm) = self.modules.get_mut(&task.module) {
                    let mut host = TaskVmHost { ticks: now as u32 };
                    let _ = vm.run(&[("t", now as i32), ("step", runs)], &mut host, 30_000);
                }
            }
        }
    }

    pub fn apply_widget(&mut self, command: WidgetCommand) -> Result<String, String> {
        let mut next = self.widgets.clone();
        let status = next.apply(command, self)?;
        self.save_desktop(DesktopSave::Widgets(&next), "Widget")?;
        self.widgets = next;
        Ok(status)
    }

    pub fn keep_theme(&mut self, theme: ThemeDefinition) -> Result<String, String> {
        let status = format!("Kept {}", theme.name);
        let mut next = self.theme_history.clone();
        next.set(Some(theme))?;
        self.apply_theme(next)?;
        Ok(status)
    }

    pub fn undo_theme(&mut self) -> Result<String, String> {
        let mut next = self.theme_history.clone();
        next.undo()?;
        let name = next.active().map_or("Classic", |theme| theme.name.as_str());
        let status = format!("Restored {}", name);
        self.apply_theme(next)?;
        Ok(status)
    }

    pub fn reset_theme(&mut self) -> Result<String, String> {
        // Restore a usable palette immediately even if the disk cannot be written.
        self.theme = Win95Palette::default();
        let mut next = self.theme_history.clone();
        next.set(None)?;
        self.apply_theme(next)?;
        Ok("Reset to Classic".into())
    }

    fn apply_theme(&mut self, next: ThemeHistory) -> Result<(), String> {
        if next.generation() != self.theme_history.generation() {
            self.save_desktop(DesktopSave::Theme(&next), "Theme")?;
        }
        self.replace_theme(next);
        Ok(())
    }

    fn replace_theme(&mut self, next: ThemeHistory) {
        if next.generation() != self.theme_history.generation() {
            self.events.push(DesktopEvent::ThemeChanged);
        }
        self.theme = next.active().map(Win95Palette::from).unwrap_or_default();
        self.theme_history = next;
    }

    pub fn refresh_widgets(&mut self) {
        if !self.widgets.entries().is_empty() {
            let mut widgets = core::mem::take(&mut self.widgets);
            widgets.refresh(self);
            self.widgets = widgets;
        }
    }

    pub(super) fn has_state_disk(&self) -> bool { self.desktop_store.is_some() }

    pub fn publish_apps(&mut self, next: AppRegistry) -> Result<(), String> {
        if self.installed_apps.generation() == next.generation() {
            return Ok(());
        }
        self.save_desktop(DesktopSave::Apps(&next), "App")?;
        self.replace_apps(next);
        Ok(())
    }

    fn replace_apps(&mut self, next: AppRegistry) {
        if self.installed_apps.get(WATCH_ID).is_some() != next.get(WATCH_ID).is_some() {
            self.link_tracker = LinkTracker::default();
            self.watch_save_pending = false;
        }
        if self.installed_apps.entries().iter().map(|app| (&app.id, app.revision))
            .ne(next.entries().iter().map(|app| (&app.id, app.revision))) {
            self.events.push(DesktopEvent::AppChanged);
        }
        let output_changed = mixer_output(&self.installed_apps) != mixer_output(&next);
        if self.installed_apps.get(STOPWATCH_ID).is_some() && next.get(STOPWATCH_ID).is_none() {
            if let Some(pid) = task::stop_stopwatch() {
                self.events.push(DesktopEvent::ProcessStopped(pid));
            }
        }
        self.installed_apps = next;
        if !self.stopwatch_protected() {
            self.last_recovery = None;
        }
        if output_changed {
            self.apply_mixer_output();
        }
    }

    fn save_desktop(&mut self, change: DesktopSave, label: &str) -> Result<(), String> {
        let Some(store) = &mut self.desktop_store else {
            return if matches!(change, DesktopSave::Setup(_)) {
                Err("Desktop setups need a state disk".into())
            } else {
                Ok(())
            };
        };
        store.save(change, DesktopView {
            widgets: &self.widgets,
            themes: &self.theme_history,
            apps: &self.installed_apps,
            undo: self.setup_undo.as_ref(),
        }).map_err(|error| format!("{label} save failed: {error}"))
    }

    pub fn preview_setup_widget(&mut self, command: &WidgetCommand) -> Result<String, String> {
        // Validate the expected revision and available slot before opening the review.
        let action = if self.widgets.check_install(command)? { "Update" } else { "Add" };
        Ok(format!("{action} {}", command.preview(self)?))
    }

    pub fn keep_setup(&mut self, setup: DesktopSetup) -> Result<(String, String), String> {
        let mut themes = self.theme_history.clone();
        let mut apps = self.installed_apps.clone();
        let mut widgets = self.widgets.clone();
        let app_id = setup.app.id().to_string();
        let widget_id = setup.widget.id().to_string();
        let remove_app = apps.get(&app_id).is_none();
        themes.set(Some(setup.theme))?;
        let app_revision = apps.apply(setup.app)?;
        widgets.apply(setup.widget, self)?;
        let undo = SetupUndo {
            name: setup.name,
            theme_revision: (themes.generation() != self.theme_history.generation())
                .then_some(themes.generation()),
            app_id,
            app_revision,
            remove_app,
            widget_id,
            widget_revision: widgets.generation(),
        };
        let status = format!("Kept {}. Undo with /setup undo", undo.name);
        let app_id = undo.app_id.clone();
        self.publish_setup(widgets, themes, apps, Some(undo))?;
        Ok((status, app_id))
    }

    pub fn undo_setup(&mut self) -> Result<(String, String), String> {
        let undo = self.setup_undo.as_ref().ok_or("No saved setup to undo")?;
        if undo.theme_revision.is_some_and(|revision| revision != self.theme_history.generation())
            || self.installed_apps.get(&undo.app_id).map(|app| app.revision) != Some(undo.app_revision)
            || !self.widgets.entries().iter().any(|widget| {
                widget.id == undo.widget_id && widget.revision == undo.widget_revision
            })
        {
            return Err("A theme, app, or widget in this setup was edited. Undo canceled.".into());
        }
        let mut themes = self.theme_history.clone();
        let mut apps = self.installed_apps.clone();
        let mut widgets = self.widgets.clone();
        if undo.theme_revision.is_some() {
            themes.undo()?;
        }
        if undo.remove_app {
            apps.remove(&undo.app_id)?;
        } else {
            apps.undo(&undo.app_id)?;
        }
        let app_id = undo.app_id.clone();
        let status = format!("Undid {}", undo.name);
        let command = widgets.undo_command(&undo.widget_id)?;
        widgets.apply(command, self)?;
        self.publish_setup(widgets, themes, apps, None)?;
        Ok((status, app_id))
    }

    pub fn has_setup_undo(&self) -> bool {
        self.setup_undo.is_some()
    }

    fn publish_setup(
        &mut self,
        widgets: WidgetRegistry,
        themes: ThemeHistory,
        apps: AppRegistry,
        undo: Option<SetupUndo>,
    ) -> Result<(), String> {
        self.save_desktop(DesktopSave::Setup(DesktopView {
            widgets: &widgets,
            themes: &themes,
            apps: &apps,
            undo: undo.as_ref(),
        }), "Setup")?;
        self.widgets = widgets;
        self.replace_theme(themes);
        self.replace_apps(apps);
        self.refresh_widgets();
        self.setup_undo = undo;
        Ok(())
    }

    pub fn control_stopwatch(&mut self, command: u8) -> Result<(), String> {
        let Some((pid, started)) = task::stopwatch_command(command) else {
            return Err("Stopwatch process is busy or unavailable".into());
        };
        if started {
            self.events.push(DesktopEvent::ProcessStarted(pid));
        }
        self.log(format!("[NATIVE] Stopwatch PID {pid} queued command {command}"));
        Ok(())
    }

    pub fn stopwatch_protected(&self) -> bool {
        self.installed_apps.get(STOPWATCH_ID)
            .is_some_and(|app| app.layout().recovers_stopwatch())
    }

    pub fn test_stopwatch_fault(&mut self) -> Result<(), String> {
        if !self.stopwatch_protected() {
            return Err("Keep a recovery rule before testing".into());
        }
        let pid = task::test_stopwatch_fault().ok_or("Start the stopwatch before testing")?;
        self.log(format!("Test fault requested for PID {pid}"));
        Ok(())
    }

    pub fn poll_stopwatch_recovery(&mut self) {
        let Some(fault) = task::take_stopwatch_fault() else {
            return;
        };
        self.events.push(DesktopEvent::ProcessFault(fault.pid, fault.vector));
        if !self.stopwatch_protected() {
            return;
        }
        let now = pic_pit::uptime_ms();
        let status = if self.last_recovery.as_ref().is_some_and(|(ms, _)| now.saturating_sub(*ms) < 1000) {
            format!("PID {} faulted again. Start to try again.", fault.pid)
        } else if let Some(new_pid) = task::resume_stopwatch(fault) {
            self.events.push(DesktopEvent::ProcessRecovered(fault.pid, new_pid, fault.elapsed_ms));
            format!("PID {} -> {} at {} ms", fault.pid, new_pid, fault.elapsed_ms)
        } else {
            format!("Could not restart PID {}", fault.pid)
        };
        self.log(format!("Stopwatch recovery: {status}"));
        self.last_recovery = Some((now, status));
    }

    pub fn offline_theme(&self) -> Option<&ThemeDefinition> {
        if self.event_link.status() != Some(false) {
            return None;
        }
        self.installed_apps.get(WATCH_ID)?.layout().offline_theme()
    }

    pub fn sample_link_event(&mut self) {
        let net = net::stats();
        if let Some((up, _)) = self.event_link.observe(net.present.then_some(net.link_up), pic_pit::uptime_ms() / 1000) {
            self.events.push(DesktopEvent::Link(up));
        }
    }

    pub(super) fn run_linux_file(
        &mut self, path: &str, file: crate::vfs::File, filter: Option<&str>,
    ) -> Result<(u32, Option<u32>), &'static str> {
        self.sample_linux();
        if self.linux_active.is_some() {
            return Err("Another Linux program is running");
        }
        let pid = if let Some(mode) = filter {
            if !matches!(mode, "words" | "lines") {
                return Err("Choose words or lines after the pipe.");
            }
            let cat = crate::boot_asset(b"linux-cat.elf").ok_or("Missing file reader")?;
            let text = self.linux_text_image.ok_or("Missing text utility")?;
            let (source, sink) = task::run_pipeline(
                (cat, &["linux-cat", path]), (text, &["linux-file", mode]), Some(file),
            ).ok_or("Could not launch pipeline")?;
            self.pipeline_source = Some(source);
            self.events.push(DesktopEvent::ProcessStarted(source));
            sink
        } else {
            let image = self.linux_image.ok_or("No Linux executable on the boot image")?;
            task::run_linux_with_file(image, &["linux-file", path], b"", Some(file))
                .ok_or("Could not launch this static x86-64 ELF")?
        };
        self.linux_active = Some((pid, "linux-file"));
        self.events.push(DesktopEvent::ProcessStarted(pid));
        Ok((pid, self.pipeline_source))
    }

    pub fn run_linux(&mut self) -> Result<(), &'static str> {
        self.sample_linux();
        if self.linux_active.is_some_and(|(_, name)| name == "linux-demo") {
            return Ok(());
        }
        let image = self.linux_image.ok_or("No Linux executable on the boot image")?;
        let pid = self.launch_linux(image, &["linux-demo"], b"")?;
        self.log(format!("[LINUX] Started ELF as Ring-3 PID {pid}"));
        Ok(())
    }

    pub fn run_linux_text(&mut self, mode: LinuxMode, input: &str) -> Result<(), &'static str> {
        if input.len() > task::LINUX_INPUT_BYTES {
            return Err("Linux input exceeds 180 bytes");
        }
        let pid = if mode == LinuxMode::Program {
            let image = self.linux_image.ok_or("No Linux executable on the boot image")?;
            self.launch_linux(image, &["linux-program"], input.as_bytes())?
        } else {
            let image = self.linux_text_image.ok_or("No Linux text utility on the boot image")?;
            self.launch_linux(image, &["linux-text", mode.arg()], input.as_bytes())?
        };
        self.linux_text_mode = Some(mode);
        let command = if mode == LinuxMode::Program {
            "linux-program".into()
        } else {
            format!("linux-text {}", mode.arg())
        };
        self.log(format!("[LINUX] Started {command} as Ring-3 PID {pid}"));
        Ok(())
    }

    fn launch_linux(
        &mut self,
        image: &[u8],
        argv: &[&'static str],
        input: &[u8],
    ) -> Result<u32, &'static str> {
        self.sample_linux();
        if self.linux_active.is_some() {
            return Err("Another Linux program is running");
        }
        let pid = task::run_linux(image, argv, input).ok_or("Could not launch this static x86-64 ELF")?;
        self.linux_active = Some((pid, argv[0]));
        self.events.push(DesktopEvent::ProcessStarted(pid));
        Ok(pid)
    }

    pub fn sample_linux(&mut self) {
        let Some((pid, name)) = self.linux_active else { return; };
        let Some(result) = task::linux_snapshot(name).filter(|result| result.pid == pid && result.state == "exited") else {
            return;
        };
        if let Some(source) = self.pipeline_source {
            let Some(reader) = task::linux_snapshot("linux-cat")
                .filter(|r| r.pid == source && r.state == "exited") else { return };
            self.record_linux_exit(reader);
            self.pipeline_source = None;
        }
        self.linux_active = None;
        self.record_linux_exit(result);
    }

    fn record_linux_exit(&mut self, result: task::sched::LinuxSnapshot) {
        let pid = result.pid;
        if let Some(vector) = result.fault {
            self.events.push(DesktopEvent::ProcessFault(pid, vector));
            self.log(format!("[LINUX] PID {pid} faulted (vector {vector})"));
        } else {
            self.events.push(DesktopEvent::ProcessStopped(pid));
            let status = result.exit.map_or_else(|| "stopped before exit".into(), |code| format!("exited with status {code}"));
            self.log(format!("[LINUX] PID {pid} {status}"));
        }
    }

    fn apply_mixer_output(&mut self) {
        let (level, balance) = mixer_output(&self.installed_apps);
        if let Some(register) = ac97::set_output(level, balance) {
            self.log(format!("[MIXER] Output {}%, balance {} ({} {:#06x})", level, balance, ac97::audio_name(), register));
        }
    }

    pub fn sample_network_watch(&mut self) {
        if self.installed_apps.get(WATCH_ID).is_none() {
            return;
        }
        let net = net::stats();
        let mut tracker = self.link_tracker.clone();
        if let Some((up, downtime_seconds)) = tracker.observe(
            net.present.then_some(net.link_up),
            pic_pit::uptime_ms() / 1000,
        ) {
            // Journal timestamps predate desktop offsets and carry no zone.
            // Keep the firmware basis even across session edits and reboots.
            let (_, raw) = rtc::snapshot();
            let time = raw.to_string();
            let mut next = self.installed_apps.clone();
            let result = next.record(LinkEvent { time, up, downtime_seconds })
                .map_err(String::from)
                .and_then(|_| self.publish_apps(next));
            match result {
                Ok(()) => {
                    self.watch_save_pending = false;
                    self.log(format!(
                        "[WATCH] Link {} ({} recorded)",
                        if up { "up" } else { "down" },
                        self.installed_apps.events().len()
                    ));
                }
                Err(error) => {
                    if !self.watch_save_pending {
                        self.log(format!("[WATCH] {}", error));
                    }
                    self.watch_save_pending = true;
                    return;
                }
            }
        }
        self.link_tracker = tracker;
    }

    pub fn watch_status(&self) -> &'static str {
        match self.link_tracker.status() {
            Some(true) => "Up",
            Some(false) => "Down",
            None => "Waiting",
        }
    }

    pub fn log(&mut self, msg: String) {
        // Keep free-form log text out of the serial bridge's line-framed protocol.
        crate::serial_println!("[kui] {}", msg.replace(['\r', '\n'], " "));
        if self.kernel_log.len() >= 24 {
            self.kernel_log.remove(0);
        }
        self.kernel_log.push(msg);
    }

    pub(super) fn apply_mutation(&mut self, m: KernelMutation) -> bool {
        match m {
            KernelMutation::HardwareDriver { device, config } => {
                match DriverEffect::resolve(&device, &config) {
                    DriverEffect::Speaker(tone) => {
                        pcspeaker::set_enabled(true);
                        if let Some(hz) = tone {
                            pcspeaker::play_tone(hz, 90);
                        }
                    }
                    DriverEffect::Timer(hz) => { pic_pit::set_timer_rate(hz); }
                    DriverEffect::RegisterOnly => {}
                }
                if !self.drivers.iter().any(|d| d == &device) {
                    self.drivers.push(device.clone());
                }
                self.log(format!("[DRV] Registered hardware driver '{}'", device));
            }
            KernelMutation::KernelModule { name, kind, code } => match KuiVm::compile(&code) {
                Ok(vm) => {
                    let ops = vm.program.ops.len();
                    self.modules.insert(name.clone(), vm);
                    self.log(format!(
                        "[VM] Loaded {} module '{}' ({} ops)",
                        kind, name, ops
                    ));
                }
                Err(_) => {
                    self.log(format!("[VM] Compile error in module '{}'", name));
                    return false;
                }
            },
            KernelMutation::SyscallDef {
                name,
                code,
                description,
            } => match KuiVm::compile(&code) {
                Ok(vm) => {
                    let ops = vm.program.ops.len();
                    self.custom_syscalls.insert(name.clone(), vm);
                    self.log(format!(
                        "[SYS] Installed syscall '{}' ({} ops) {}",
                        name, ops, description
                    ));
                }
                Err(_) => {
                    self.log(format!("[SYS] Compile error in syscall '{}'", name));
                    return false;
                }
            },
            KernelMutation::KernelTask { name, hz, module } => {
                if let Some(existing) = self.tasks.iter_mut().find(|t| t.name == name) {
                    existing.hz = hz;
                    existing.module = module.clone();
                } else {
                    self.tasks.push(ScheduledTask {
                        name: name.clone(),
                        hz,
                        module: module.clone(),
                        last_tick: pic_pit::ticks(),
                        runs: 0,
                    });
                }
                self.log(format!(
                    "[TASK] Scheduled '{}' @ {}Hz -> {}",
                    name, hz, module
                ));
            }
            KernelMutation::FsWrite { path, content } => {
                if path.strip_prefix("/apps/").and_then(|name| name.strip_suffix(".oui"))
                    .is_some_and(super::is_system_app) {
                    self.log("[VFS] Built-in windows are read-only".into());
                    return false;
                }
                self.vfs.insert(path.clone(), content);
                self.log(format!("[VFS] Wrote {}", path));
            }
            KernelMutation::Theme {
                bg,
                surface,
                accent,
                text,
            } => {
                self.theme = Win95Palette::from_theme(bg, surface, accent, text);
                self.log(format!(
                    "[THEME] Mutated compositor palette #{:06x}",
                    accent
                ));
            }
            KernelMutation::Summary(s) => {
                self.log(format!("[PATCH] {}", s));
            }
        }
        true
    }
}

fn mixer_output(registry: &AppRegistry) -> (u8, i8) {
    let mixer = registry.get(MIXER_ID);
    let level = mixer.and_then(|app| app.setting_by_key("level")).unwrap_or(100.0);
    let balance = mixer.and_then(|app| app.setting_by_key("balance")).unwrap_or(0.0);
    (level.clamp(0.0, 100.0) as u8, balance.clamp(-100.0, 100.0) as i8)
}

impl KernelHost for KernelState {
    fn query(&mut self, name: &str, args: &Value) -> Option<Value> {
        match name {
            "sys.events" => Some(self.events.query(
                &args.get_field("filter").to_display_string(),
                args.get_field("limit").as_i64().clamp(1, 64) as usize,
            )),
            "sys.linux" | "sys.linux-text" => {
                let (program, command, empty) = if name == "sys.linux" {
                    ("linux-demo", String::new(), "Use /linux to start")
                } else if self.linux_text_mode == Some(LinuxMode::Program) {
                    ("linux-program", "Boot-loaded ELF".into(), "")
                } else {
                    ("linux-text", self.linux_text_mode.map_or_else(String::new, |mode| format!("linux-text {}", mode.arg())), "Enter text and choose a command")
                };
                let (status, lines) = if let Some(result) = task::linux_snapshot(program) {
                    let pid = result.pid;
                    let status = match (result.exit, result.fault) {
                        (Some(code), _) => format!("PID {pid}: exit {code}"),
                        (_, Some(vector)) => format!("PID {pid}: fault {vector}"),
                        _ => format!("PID {pid}: {}", result.state),
                    };
                    let lines = if name == "sys.linux-text" {
                        result.output.lines().flat_map(|line| {
                            let mut breaks = line.char_indices().step_by(58).map(|(index, _)| index).peekable();
                            core::iter::from_fn(move || {
                                let start = breaks.next()?;
                                let end = breaks.peek().copied().unwrap_or(line.len());
                                Some(Value::Str(line[start..end].into()))
                            })
                        }).collect()
                    } else {
                        result.output.lines().map(|line| Value::Str(line.into())).collect()
                    };
                    (status, lines)
                } else {
                    (empty.into(), Vec::new())
                };
                Some(Value::object_from(vec![("status", Value::Str(status)), ("command", Value::Str(command)), ("lines", Value::Array(lines))]))
            }
            "sys.stopwatch" => {
                let (pid, ms, running) = task::stopwatch_snapshot().unwrap_or_default();
                let state = match (pid, running) {
                    (0, _) => "Ready".into(),
                    (_, true) => format!("Running · PID {pid}"),
                    (_, false) => format!("Paused · PID {pid}"),
                };
                Some(Value::object_from(vec![
                    ("elapsed", Value::Str(format!("{:02}:{:02}.{:02}", ms / 60_000, ms / 1000 % 60, ms / 10 % 100))),
                    ("state", Value::Str(state)),
                    ("recovery", Value::Str(self.last_recovery.as_ref()
                        .map(|(_, status)| status.as_str()).unwrap_or_else(|| {
                            if self.stopwatch_protected() { "Armed" } else { "Keep to arm the rule" }
                        }).into())),
                ]))
            }
            "sys.mem" => {
                let (used_kb, total_kb) = allocator::heap_stats_kb();
                let ram_mb = allocator::total_ram_kb() / 1024;
                Some(Value::object_from(vec![
                    ("used_kb", Value::Num(used_kb as f64)),
                    ("total_kb", Value::Num(total_kb as f64)),
                    (
                        "free_kb",
                        Value::Num(total_kb.saturating_sub(used_kb) as f64),
                    ),
                    ("ram_mb", Value::Num(ram_mb as f64)),
                    (
                        "history",
                        Value::Array(self.heap_samples().iter().map(|&v| Value::Num(v)).collect()),
                    ),
                ]))
            }
            "sys.info" | "sys.ticks" => Some(Value::object_from(vec![
                ("ticks", Value::Num(pic_pit::ticks() as f64)),
                ("uptime_s", Value::Num((pic_pit::uptime_ms() / 1000) as f64)),
                ("pit_hz", Value::Num(pic_pit::timer_hz() as f64)),
                ("irqs", Value::Num(pic_pit::irq_count() as f64)),
                ("drivers", Value::Num(self.drivers.len() as f64)),
                ("modules", Value::Num(self.modules.len() as f64)),
                ("tasks", Value::Num(self.tasks.len() as f64)),
                ("speaker_hz", Value::Num(pcspeaker::current_hz() as f64)),
            ])),
            "sys.rtc" => {
                let t = rtc::read_time();
                let time_str = format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second);
                let date_str = format!("{:04}-{:02}-{:02}", t.year, t.month, t.day);
                Some(Value::object_from(vec![
                    ("time", Value::Str(time_str)),
                    ("date", Value::Str(date_str)),
                    ("hour", Value::Num(t.hour as f64)),
                    ("minute", Value::Num(t.minute as f64)),
                    ("second", Value::Num(t.second as f64)),
                ]))
            }
            "sys.pci" => {
                let vendors = self
                    .pci_devices
                    .iter()
                    .map(|d| Value::Str(d.vendor_name().to_string()))
                    .collect();
                let classes = self
                    .pci_devices
                    .iter()
                    .map(|d| Value::Str(d.class_name().to_string()))
                    .collect();
                let ids = self
                    .pci_devices
                    .iter()
                    .map(|d| Value::Str(format!("{:04x}:{:04x}", d.vendor_id, d.device_id)))
                    .collect();
                Some(Value::object_from(vec![
                    ("count", Value::Num(self.pci_devices.len() as f64)),
                    ("vendors", Value::Array(vendors)),
                    ("classes", Value::Array(classes)),
                    ("ids", Value::Array(ids)),
                ]))
            }
            "sys.tasks" => {
                let names = self
                    .tasks
                    .iter()
                    .map(|t| Value::Str(t.name.clone()))
                    .collect();
                let hzs = self.tasks.iter().map(|t| Value::Num(t.hz as f64)).collect();
                let runs = self
                    .tasks
                    .iter()
                    .map(|t| Value::Num(t.runs as f64))
                    .collect();
                Some(Value::object_from(vec![
                    ("names", Value::Array(names)),
                    ("hz", Value::Array(hzs)),
                    ("runs", Value::Array(runs)),
                ]))
            }
            "sys.procs" => {
                let procs = task::snapshot();
                let pids = procs
                    .iter()
                    .map(|p| Value::Str(format!("{}", p.pid)))
                    .collect();
                let names = procs.iter().map(|p| Value::Str(p.name.clone())).collect();
                let rings = procs
                    .iter()
                    .map(|p| Value::Str(format!("Ring {}", p.ring)))
                    .collect();
                let states = procs
                    .iter()
                    .map(|p| Value::Str(p.state.to_string()))
                    .collect();
                let ticks = procs
                    .iter()
                    .map(|p| Value::Str(format!("{}", p.ticks)))
                    .collect();
                let syscalls = procs
                    .iter()
                    .map(|p| Value::Str(format!("{}", p.syscalls)))
                    .collect();
                let msgs = procs
                    .iter()
                    .map(|p| Value::Str(p.last_msg.clone()))
                    .collect();
                Some(Value::object_from(vec![
                    ("count", Value::Num(procs.len() as f64)),
                    ("pids", Value::Array(pids)),
                    ("names", Value::Array(names)),
                    ("rings", Value::Array(rings)),
                    ("states", Value::Array(states)),
                    ("ticks", Value::Array(ticks)),
                    ("syscalls", Value::Array(syscalls)),
                    ("msgs", Value::Array(msgs)),
                    ("switches", Value::Num(task::context_switches() as f64)),
                    ("total_syscalls", Value::Num(task::total_syscalls() as f64)),
                ]))
            }
            "sys.net" => {
                let st = net::stats();
                let ping_label = match st.last_ping_ms {
                    Some(ms) => format!("Ping {} ms", ms),
                    None => "Not tested".to_string(),
                };
                Some(Value::object_from(vec![
                    ("present", Value::Bool(st.present)),
                    ("adapter", Value::Str(net::adapter_name().into())),
                    ("link", Value::Bool(st.link_up)),
                    ("mac", Value::Str(net::format_mac(st.mac))),
                    ("ip", Value::Str(net::format_ipv4(st.ip))),
                    ("gateway", Value::Str(net::format_ipv4(st.gateway))),
                    ("dns", Value::Str(net::format_ipv4(st.dns))),
                    ("dhcp", Value::Bool(st.dhcp_bound)),
                    ("rx", Value::Num(st.rx_packets as f64)),
                    ("tx", Value::Num(st.tx_packets as f64)),
                    ("arp", Value::Num(st.arp_entries as f64)),
                    ("ping_ms", Value::Num(st.last_ping_ms.unwrap_or(0) as f64)),
                    ("ping_label", Value::Str(ping_label)),
                ]))
            }
            "sys.network-watch" => {
                let show_downtime = matches!(args.get_field("downtime"), Value::Bool(true));
                let mut lines = Vec::with_capacity(MAX_LINK_EVENTS);
                for event in self.installed_apps.events() {
                    let link = if event.up { "Up" } else { "Down" };
                    let line = if show_downtime {
                        let duration = event.downtime_seconds
                            .map(|seconds| format!("{:.2} min", f64::from(seconds) / 60.0))
                            .unwrap_or_else(|| "--".into());
                        format!("{}  {:<7}  {}", event.time, link, duration)
                    } else {
                        format!("{}  {}", event.time, link)
                    };
                    lines.push(Value::Str(line));
                }
                if lines.is_empty() {
                    lines.push(Value::Str("No transitions yet".into()));
                }
                lines.resize_with(MAX_LINK_EVENTS, || Value::Str(String::new()));
                Some(Value::object_from(vec![
                    ("status", Value::Str(self.watch_status().into())),
                    ("lines", Value::Array(lines)),
                ]))
            }
            "sys.hw" => {
                let s = smp::info();
                let u = xhci::info();
                let a = ac97::info();
                Some(Value::object_from(vec![
                    ("cpus_online", Value::Num(s.online_cpus as f64)),
                    ("cpus_total", Value::Num(s.total_cpus as f64)),
                    ("usb_present", Value::Bool(u.present)),
                    ("usb_ports", Value::Num(u.max_ports as f64)),
                    ("usb_connected", Value::Num(u.connected_ports as f64)),
                    ("usb_ver", Value::Str(format!("{:#x}", u.hci_version))),
                    ("ac97", Value::Bool(a.present)),
                    ("hda", Value::Bool(crate::drivers::hda::present())),
                    (
                        "audio_name",
                        Value::Str(ac97::audio_name().to_string()),
                    ),
                    ("audio_rate", Value::Num(if crate::drivers::hda::present(){48000.0}else{a.sample_rate as f64})),
                ]))
            }
            "sys.widgets" => {
                let entries = self.widgets.entries();
                let mut ids = Vec::with_capacity(entries.len());
                let mut labels = Vec::with_capacity(entries.len());
                let mut values = Vec::with_capacity(entries.len());
                let mut revisions = Vec::with_capacity(entries.len());
                for widget in entries {
                    ids.push(Value::Str(widget.id.clone()));
                    labels.push(Value::Str(widget.label().into()));
                    values.push(Value::Str(widget.value.clone()));
                    revisions.push(Value::Str(widget.revision.to_string()));
                }
                Some(Value::object_from(vec![
                    ("count", Value::Num(entries.len() as f64)),
                    ("ids", Value::Array(ids)),
                    ("labels", Value::Array(labels)),
                    ("values", Value::Array(values)),
                    ("revisions", Value::Array(revisions)),
                ]))
            }
            "sys.widget" => {
                let id = args.get_field("id");
                let Value::Str(id) = id else {
                    return None;
                };
                let widget = self.widgets.entries().iter().find(|w| w.id == id)?;
                Some(Value::object_from(vec![
                    ("label", Value::Str(widget.label().into())),
                    ("value", Value::Str(widget.value.clone())),
                    ("revision", Value::Num(f64::from(widget.revision))),
                ]))
            }
            "sys.logs" => Some(Value::Array(
                self.kernel_log
                    .iter()
                    .map(|l| Value::Str(l.clone()))
                    .collect(),
            )),
            "sys.files" => {
                let paths = self.vfs.keys().map(|k| Value::Str(k.clone())).collect();
                Some(Value::Array(paths))
            }
            _ => None,
        }
    }

    fn fetch(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        self.query(name, args).ok_or_else(|| match name {
            "sys.widget" => "widget not found".into(),
            _ => format!("tool-not-found: {name}"),
        })
    }

    fn mutate(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        match self.syscall(name, args) {
            Value::Null if matches!(name, "proc.spawn" | "net.ping") || self.custom_syscalls.contains_key(name) =>
                Err(format!("tool failed: {name}")),
            Value::Null => Err(format!("tool-not-found: {name}")),
            Value::Bool(false) if name == "proc.kill" => Err("process could not be stopped".into()),
            value => Ok(value),
        }
    }

    fn syscall(&mut self, name: &str, args: &Value) -> Value {
        match name {
            "pcspeaker.tone" | "speaker.beep" | "sys.beep" | "audio.play" => {
                let hz = args.get_field("hz").as_i64().max(40) as u32;
                let ms = args.get_field("ms").as_i64().clamp(20, 1200) as u32;
                let wave = args.get_field("wave").as_i64().clamp(0, 3) as u8;
                if !ac97::play_tone(hz, ms, wave) {
                    pcspeaker::play_tone(hz, ms);
                }
                Value::Bool(true)
            }
            "pcspeaker.stop" | "audio.stop" => {
                ac97::stop();
                pcspeaker::stop();
                Value::Bool(true)
            }
            "proc.spawn" => {
                let wname = args.get_field("name").to_display_string();
                let label = if wname.is_empty() { "worker" } else { wname.as_str() };
                if let Some(pid) = task::spawn_user_worker(label) {
                    self.events.push(DesktopEvent::ProcessStarted(pid));
                    self.log(format!("[PROC] Spawned Ring-3 PID {} '{}'", pid, label));
                    Value::Num(pid as f64)
                } else {
                    Value::Null
                }
            }
            "proc.kill" => {
                let pid = args.get_field("pid").as_i64().max(1) as u32;
                let ok = task::kill_user(pid);
                if ok {
                    self.events.push(DesktopEvent::ProcessStopped(pid));
                }
                Value::Bool(ok)
            }
            "net.ping" => {
                let ip_str = args.get_field("ip").to_display_string();
                let target = net::parse_ipv4(&ip_str).unwrap_or(net::stats().gateway);
                if let Some(ms) = net::ping(target) {
                    self.log(format!("[NET] Ping {} -> {} ms", net::format_ipv4(target), ms));
                    Value::Num(ms as f64)
                } else {
                    self.log(format!("[NET] Ping {} timed out", net::format_ipv4(target)));
                    Value::Null
                }
            }
            "pit.set_hz" => {
                let hz = args.get_field("hz").as_i64().clamp(20, 1000) as u32;
                pic_pit::set_timer_rate(hz);
                self.events.push(DesktopEvent::KernelProfile(hz));
                self.log(format!("[timer] Rate set to {} Hz", hz));
                Value::Num(hz as f64)
            }
            "theme.set" => {
                let accent = openui_core::eval::parse_hex_color(
                    &args.get_field("accent").to_display_string(),
                )
                .unwrap_or(0xFF5A1F);
                let bg =
                    openui_core::eval::parse_hex_color(&args.get_field("bg").to_display_string())
                        .unwrap_or(self.theme.desktop);
                self.theme = Win95Palette::from_theme(bg, self.theme.face, accent, self.theme.text);
                Value::Bool(true)
            }
            "task.stop" => {
                let tname = args.get_field("name").to_display_string();
                self.tasks.retain(|t| t.name != tname);
                self.log(format!("[TASK] Stopped '{}'", tname));
                Value::Bool(true)
            }
            _ => {
                // Execute AI-installed custom Ring-0 syscall!
                if let Some(vm) = self.custom_syscalls.get_mut(name) {
                    let a0 = args.get_field("a").as_i64() as i32;
                    let a1 = args.get_field("b").as_i64() as i32;
                    let a2 = args.get_field("c").as_i64() as i32;
                    let mut host = TaskVmHost {
                        ticks: pic_pit::ticks() as u32,
                    };
                    if let Ok(ret) = vm.run(&[("a", a0), ("b", a1), ("c", a2)], &mut host, 60_000) {
                        return Value::Num(ret as f64);
                    }
                }
                Value::Null
            }
        }
    }
}

//! OpenUI runtime state, kernel queries, and hardware-backed actions.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use crate::arch::pic_pit;
use crate::drivers::{pci::PciDevice, pcspeaker, rtc};
use crate::gfx::{win95::Win95Palette, Rect};
use crate::mm::allocator;
use openui_core::eval::{EvalResult, KernelHost, KernelMutation, Runtime};
use openui_core::parser::StreamingParser;
use openui_core::vm::{HostCall, KuiVm};
use openui_core::Value;

const WELCOME_OUI: &str = r#"root = Window("System", 540, 390, [tabs])
mem = Query("sys.mem", {}, {used_kb: 0, total_kb: 1, ram_mb: 0, history: []})
sys = Query("sys.info", {}, {ticks: 0, uptime_s: 0, pit_hz: 100, irqs: 0, drivers: 0, modules: 0})
pci = Query("sys.pci", {}, {vendors: [], classes: [], ids: []})
tabs = Tabs([tab_ov, tab_hw])
tab_ov = TabItem("overview", "General", Stack([stats, mem_box, actions]))
stats = Row([Stat("Memory", mem.used_kb + " KB", mem.ram_mb + " MB total"), Stat("Uptime", sys.uptime_s + "s", sys.pit_hz + " Hz timer"), Stat("Loaded", sys.drivers + " drv", sys.modules + " modules")])
mem_box = GroupBox("Heap usage", [Progress("Allocated", mem.used_kb, mem.total_kb), Sparkline(mem.history)])
actions = Buttons([Button("Beep", @Syscall("pcspeaker.tone", {hz: 523, ms: 110}), "secondary"), Button("Open Synth", @ToAssistant("Build a clean PC speaker synthesizer with piano keys and a note duration slider"), "primary")], "row")
tab_hw = TabItem("hardware", "Hardware", Stack([pci_tbl, timer_box]))
pci_tbl = Table([Col("Vendor", pci.vendors), Col("Device", pci.classes), Col("ID", pci.ids)])
timer_box = GroupBox("System timer", [Buttons([Button("100 Hz", @Syscall("pit.set_hz", {hz: 100}), "secondary"), Button("250 Hz", @Syscall("pit.set_hz", {hz: 250}), "secondary")], "row")])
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
    OpenUi,
    Run,
    Monitor,
}

pub(super) struct OsWindow {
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
    pub pinned_name: Option<String>,
    pub fit_content: bool,
    pub auto_place: bool,
}

impl OsWindow {
    pub fn new(id: usize, kind: WindowKind, title: &str, rect: Rect) -> Self {
        Self {
            id,
            kind,
            title: title.into(),
            rect,
            restore_rect: None,
            minimized: false,
            parser: StreamingParser::new(),
            runtime: Runtime::new(),
            raw_source: String::new(),
            streaming: false,
            pinned_name: None,
            fit_content: false,
            auto_place: true,
        }
    }

    pub fn evaluate(&mut self, state: &mut KernelState) -> EvalResult {
        let mut result = self.runtime.evaluate(&self.parser.program, state);
        for change in result.new_mutations.drain(..) {
            state.apply_mutation(change);
        }
        result
    }

    pub fn read_window_spec(&mut self, result: &EvalResult, area: Rect) {
        if let Some(root) = result.root.as_ref().filter(|node| node.kind == "Window") {
            if let Some(title) = root.str_arg(0) {
                if self.title != title {
                    self.title = title.into();
                }
            }
            // A late Window statement must preserve the geometry captured by Maximize.
            if self.restore_rect.is_some() {
                return;
            }
            let rect = &mut self.rect;
            if let Some(w) = root.num_arg(1) {
                rect.w = (w as i32).clamp(320, 900).min(area.w);
            }
            if let Some(h) = root.num_arg(2) {
                rect.h = (h as i32).clamp(96, area.h.max(96)).min(area.h);
            }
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
    pci_devices: Vec<PciDevice>,
    pub drivers: Vec<String>,
    pub modules: BTreeMap<String, KuiVm>,
    custom_syscalls: BTreeMap<String, KuiVm>,
    tasks: Vec<ScheduledTask>,
    pub vfs: BTreeMap<String, String>,
    pub theme: Win95Palette,
    kernel_log: Vec<String>,
    pub heap_history: Vec<f64>,
}

impl KernelState {
    pub fn new(pci_devices: Vec<PciDevice>) -> Self {
        let mut state = Self {
            pci_devices,
            drivers: vec![
                "framebuffer".to_string(),
                "ps2-kbd".to_string(),
                "ps2-mouse".to_string(),
                "pit-8254".to_string(),
                "cmos-rtc".to_string(),
                "uart-com1".to_string(),
            ],
            modules: BTreeMap::new(),
            custom_syscalls: BTreeMap::new(),
            tasks: Vec::new(),
            vfs: BTreeMap::new(),
            theme: Win95Palette::default(),
            kernel_log: Vec::new(),
            heap_history: vec![12.0; 24],
        };
        state.vfs.insert(
            "/apps/system.oui".to_string(),
            WELCOME_OUI.to_string(),
        );
        state.log("kui booted".to_string());

        state
    }

    pub fn run_tasks(&mut self, now: u64) {
        let pit_hz = pic_pit::pit_hz().max(1) as u64;
        for task in &mut self.tasks {
            let hz = task.hz.max(1) as u64;
            let period = (pit_hz / hz).max(1);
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

    pub fn log(&mut self, msg: String) {
        crate::serial_println!("[kui] {}", msg);
        if self.kernel_log.len() >= 24 {
            self.kernel_log.remove(0);
        }
        self.kernel_log.push(msg);
    }

    fn apply_mutation(&mut self, m: KernelMutation) {
        match m {
            KernelMutation::HardwareDriver { device, config } => {
                let low = device.to_lowercase();
                if low.contains("speaker") || low.contains("audio") || low.contains("synth") {
                    pcspeaker::set_enabled(true);
                    let hz = config.get_field("baseHz").as_i64();
                    if hz > 0 {
                        pcspeaker::play_tone(hz as u32, 90);
                    }
                } else if low.contains("pit") || low.contains("timer") {
                    let hz = config.get_field("hz").as_i64();
                    if hz >= 20 {
                        pic_pit::init_pit(hz as u32);
                    }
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
    }
}

impl KernelHost for KernelState {
    fn query(&mut self, name: &str, _args: &Value) -> Option<Value> {
        match name {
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
                        Value::Array(self.heap_history.iter().map(|&v| Value::Num(v)).collect()),
                    ),
                ]))
            }
            "sys.info" | "sys.ticks" => Some(Value::object_from(vec![
                ("ticks", Value::Num(pic_pit::ticks() as f64)),
                ("uptime_s", Value::Num((pic_pit::uptime_ms() / 1000) as f64)),
                ("pit_hz", Value::Num(pic_pit::pit_hz() as f64)),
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

    fn syscall(&mut self, name: &str, args: &Value) -> Value {
        match name {
            "pcspeaker.tone" | "speaker.beep" | "sys.beep" => {
                let hz = args.get_field("hz").as_i64().max(40) as u32;
                let ms = args.get_field("ms").as_i64().clamp(20, 2000) as u32;
                pcspeaker::play_tone(hz, ms);
                Value::Bool(true)
            }
            "pcspeaker.stop" => {
                pcspeaker::stop();
                Value::Bool(true)
            }
            "pit.set_hz" => {
                let hz = args.get_field("hz").as_i64().clamp(20, 1000) as u32;
                pic_pit::init_pit(hz);
                self.log(format!("[PIT] Hardware timer reconfigured to {} Hz", hz));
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

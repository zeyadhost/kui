use alloc::collections::VecDeque;
use alloc::format;
use alloc::vec::Vec;

use openui_core::Value;

use crate::arch::pic_pit;

const CAPACITY: usize = 64;

pub(super) enum DesktopEvent {
    Boot,
    ShellRestart(u64),
    Link(bool),
    AppChanged,
    ThemeChanged,
    ProcessStarted(u32),
    ProcessStopped(u32),
    ProcessFault(u32, u8),
    ProcessRecovered(u32, u32, u64),
    OfflineWorkspace(bool),
    KernelProfile(u32),
    VirtualCable(bool),
}

#[derive(Default)]
pub(super) struct EventRecorder {
    entries: VecDeque<(u64, DesktopEvent)>,
}

impl EventRecorder {
    pub fn push(&mut self, event: DesktopEvent) {
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back((pic_pit::uptime_ms(), event));
    }

    pub fn query(&self, filter: &str, limit: usize) -> Value {
        let limit = limit.clamp(1, CAPACITY);
        let (mut lines, mut levels): (Vec<_>, Vec<_>) = self
            .entries
            .iter()
            .rev()
            .filter_map(|(ms, event)| {
                let category = match event {
                    DesktopEvent::Boot | DesktopEvent::KernelProfile(_) => "kernel",
                    DesktopEvent::ShellRestart(_) => "shell",
                    DesktopEvent::Link(_) | DesktopEvent::VirtualCable(_) | DesktopEvent::OfflineWorkspace(_) => "network",
                    DesktopEvent::AppChanged | DesktopEvent::ThemeChanged => "desktop",
                    DesktopEvent::ProcessStarted(_) | DesktopEvent::ProcessStopped(_)
                    | DesktopEvent::ProcessFault(..) | DesktopEvent::ProcessRecovered(..) => "process",
                };
                if !filter.is_empty() && filter != "all" && filter != category {
                    return None;
                }
                let message = match event {
                    DesktopEvent::Boot => "Kernel started".into(),
                    DesktopEvent::ShellRestart(generation) => {
                        format!("Desktop restarted (#{generation})")
                    }
                    DesktopEvent::Link(true) => "Ethernet link up".into(),
                    DesktopEvent::Link(false) => "Ethernet link down".into(),
                    DesktopEvent::AppChanged => "Installed app changed".into(),
                    DesktopEvent::ThemeChanged => "Desktop theme changed".into(),
                    DesktopEvent::ProcessStarted(pid) => format!("Started process {pid}"),
                    DesktopEvent::ProcessStopped(pid) => format!("Stopped process {pid}"),
                    DesktopEvent::ProcessFault(pid, vector) => format!("Process {pid} faulted (vector {vector})"),
                    DesktopEvent::ProcessRecovered(old, new, ms) => format!("Restored PID {old} as PID {new} from {ms} ms"),
                    DesktopEvent::OfflineWorkspace(true) => "Opened offline workspace".into(),
                    DesktopEvent::OfflineWorkspace(false) => "Restored previous desktop".into(),
                    DesktopEvent::KernelProfile(hz) => format!("Kernel timer set to {hz} Hz"),
                    DesktopEvent::VirtualCable(true) => "Hypervisor connected virtual cable".into(),
                    DesktopEvent::VirtualCable(false) => {
                        "Hypervisor disconnected virtual cable".into()
                    }
                };
                let level = match event {
                    DesktopEvent::ProcessFault(..) => "fault",
                    DesktopEvent::ProcessRecovered(..) => "recovery",
                    DesktopEvent::ShellRestart(..) => "restart",
                    _ => "",
                };
                Some((Value::Str(format!(
                    "{:5}.{:03}  {message}",
                    ms / 1000,
                    ms % 1000
                )), Value::Str(level.into())))
            })
            .take(limit)
            .unzip();
        if lines.is_empty() {
            lines.push(Value::Str("No matching events".into()));
        }
        lines.resize_with(limit, || Value::Str(alloc::string::String::new()));
        levels.resize_with(limit, || Value::Str(alloc::string::String::new()));
        Value::object_from(alloc::vec![
            ("lines", Value::Array(lines)),
            ("levels", Value::Array(levels)),
        ])
    }
}

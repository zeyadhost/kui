use alloc::format;
use alloc::string::String;

use openui_core::system_change::SystemChange;

use crate::arch::pic_pit;
use crate::gfx::Rect;

use super::{DesktopEvent, KuiOs, ThemeChoice};

impl KuiOs {
    pub(super) fn report_control(&mut self, message: String) {
        self.state.log(format!("[CONTROL] {message}"));
        self.shell.hud_status = message.clone();
        self.shell.hud_lines.push(message);
    }

    pub(super) fn preview_control(&mut self, id: usize, change: SystemChange) {
        if let Some((old, _)) = self.shell.control_preview {
            self.close(old);
        }
        let rect = self.fit_rect(Rect::new(
            (self.area.w - 420) / 2,
            (self.area.h - 148) / 2,
            420,
            148,
        ));
        if let Some(window) = self.shell.wm.windows.iter_mut().find(|window| window.id == id) {
            window.rect = rect;
            window.restore_rect = None;
            window.streaming = false;
        }
        self.shell.control_preview = Some((id, change));
        self.focus(id);
        self.report_control("System change ready for review".into());
    }

    pub(super) fn choose_control(&mut self, choice: ThemeChoice) {
        let Some((id, change)) = self.shell.control_preview.take() else {
            return;
        };
        self.close(id);
        if matches!(choice, ThemeChoice::Revert) {
            self.report_control("Canceled system change".into());
            return;
        }
        match change {
            SystemChange::Timer(hz) => {
                pic_pit::set_timer_rate(hz);
                self.state.events.push(DesktopEvent::KernelProfile(hz));
                self.report_control(format!("Kernel timer set to {} Hz", pic_pit::timer_hz()));
            }
            SystemChange::Cable(up) => {
                if self.host_request.is_some() {
                    self.report_control("Another hypervisor request is pending".into());
                    return;
                }
                self.host_request_id += 1;
                let id = self.host_request_id;
                self.host_request = Some((id, up, pic_pit::uptime_ms()));
                crate::serial_println!("KUI_HOST_CABLE:{id}:{}", u8::from(up));
                self.report_control("Waiting for the hypervisor".into());
            }
        }
    }

    pub(super) fn host_result(&mut self, result: &str) {
        let Some((sequence, result)) = result.split_once(':') else {
            return;
        };
        let Some((id, up, _)) = self.host_request else {
            return;
        };
        if sequence.parse() != Ok(id) {
            return;
        }
        let backend = match result {
            "kvm" => Some("KVM"),
            "tcg" => Some("QEMU TCG"),
            "disabled" | "failed" => None,
            _ => return,
        };
        self.host_request = None;
        if let Some(backend) = backend {
            self.state.events.push(DesktopEvent::VirtualCable(up));
            let state = if up { "connected" } else { "disconnected" };
            self.report_control(format!("Virtual cable {state} via {backend}"));
        } else if result == "disabled" {
            self.report_control("Hypervisor controls are disabled on the host".into());
        } else {
            self.report_control("Hypervisor did not confirm the cable state".into());
        }
    }

    pub(super) fn check_control_timeout(&mut self) {
        if self
            .host_request
            .is_some_and(|(_, _, start)| pic_pit::uptime_ms().saturating_sub(start) >= 10_000)
        {
            self.host_request = None;
            self.report_control("No reply from the hypervisor".into());
        }
    }
}

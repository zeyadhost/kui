use alloc::{format, string::String};
use core::arch::x86_64::__cpuid;

use super::{desktop::NativeControls, KuiOs, WindowKind};
use crate::{
    arch::{pic_pit, smp},
    drivers::{battery, power, touchpad},
    gfx::{
        controls::{compact, dialog_actions, gateway_footer, ButtonRole, ControlStyle},
        icons::{draw_icon_32, symbol_16, symbol_32, IconKind},
        Framebuffer, Rect,
    },
    mm::allocator,
    ui::renderer::HitKind,
};

impl KuiOs {
    pub(super) fn active_power_window(&self) -> Option<(usize, power::Action)> {
        let window = self
            .shell.wm
            .windows
            .iter()
            .rev()
            .find(|window| !window.minimized)?;
        match window.kind {
            WindowKind::Power(action) => Some((window.id, action)),
            _ => None,
        }
    }

    pub(super) fn confirm_power(&mut self) {
        let Some((_, action)) = self.active_power_window() else {
            return;
        };
        if action.available() {
            crate::serial_println!("power: {}", action.label());
            self.shell.power_error = action.execute().err();
        }
    }

    pub(super) fn draw_about(&self, fb: &mut Framebuffer, body: Rect, style: ControlStyle) {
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
        let (paper_bg, ink, secondary, qualifier, heavy_rule, hairline) = if style.is_compact() {
            (p.face, p.text, p.muted, p.muted, style.bright(), p.light)
        } else if is_dark(p.face) {
            (p.field_bg, p.text, p.muted, p.muted, p.highlight, p.shadow)
        } else {
            (0xF7F6F1, 0x1A1E24, 0x595F68, 0x6E747D, 0x1E242B, 0xDFDCD2)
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
            symbol_32(fb, left_x, py + 20, IconKind::KuiLogo, style.bright());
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
        let arch = "x86-64";
        let arch_x = right_x - fb.text_width(arch, false);
        if arch_x >= value_x + fb.text_width("Rust kernel ", false) {
            fb.draw_text(arch_x, py + 44, arch, secondary, false);
        }

        fb.fill_rect(left_x, py + 70, rule_w, 2, heavy_rule);

        let smp = smp::info();
        let cpu = cpu_model();
        let online = format!("{}/{} online", smp.online_cpus, smp.total_cpus);
        fb.draw_text(left_x, py + 82, "Processor", secondary, false);
        fb.draw_text_clipped(value_x, py + 82, value_w, &cpu, ink, false);
        fb.draw_text_clipped(value_x, py + 101, value_w, &online, secondary, false);
        fb.fill_rect(left_x, py + 122, rule_w, 1, hairline);

        let battery = battery::reading();
        let touchpad = touchpad::ready();
        let rows: [(&str, String, &str, bool); 5] = [
            (
                "Memory",
                format!("{} MiB", allocator::total_ram_kb() / 1024),
                "Usable RAM",
                true,
            ),
            (
                "Display",
                format!("{}x{}", fb.width, fb.height),
                "Framebuffer",
                true,
            ),
            (
                "Timer",
                format!("{} Hz", pic_pit::timer_hz()),
                if pic_pit::timer_driver() == "lapic-timer" {
                    "Local APIC"
                } else {
                    "8254 PIT"
                },
                true,
            ),
            (
                "Battery",
                battery.map_or_else(|| String::from("No reading"), |b| format!("{}%", b.percent)),
                if battery.is_some_and(|b| b.charging) {
                    "Charging"
                } else {
                    ""
                },
                battery.is_some(),
            ),
            (
                "Touchpad",
                String::from(if touchpad { "Ready" } else { "Unavailable" }),
                if touchpad { "I2C HID" } else { "" },
                touchpad,
            ),
        ];

        for (i, (label, value, detail, available)) in rows.iter().enumerate() {
            let ry = py + 130 + i as i32 * 29;
            fb.draw_text(left_x, ry, label, secondary, false);
            let value_color = if *available { ink } else { secondary };
            let detail_w = fb.text_width(detail, false);
            let val_w = fb.text_width(value, false);
            let show_detail = !detail.is_empty() && value_w >= val_w + detail_w + 16;
            let max_val_w = if show_detail {
                value_w - detail_w - 12
            } else {
                value_w
            };
            fb.draw_text_clipped(value_x, ry, max_val_w, value, value_color, false);
            if show_detail {
                fb.draw_text(right_x - detail_w, ry, detail, qualifier, false);
            }
            if i + 1 < rows.len() {
                fb.fill_rect(left_x, ry + 21, rule_w, 1, hairline);
            }
        }
    }

    pub(super) fn draw_gateway_setup(&self, fb: &mut Framebuffer, body: Rect, controls: &mut NativeControls<'_>) {
        let p = controls.style.palette;
        let pad = compact::DIALOG_PAD;
        let (x, y, width) = (body.x + pad, body.y + pad, body.w - 2 * pad);
        let storage = crate::home::with(|fs| Ok(fs.status())).unwrap_or("offline");
        let paired = self.gateway_key.is_some();
        let hint = if let Some(fp) = &self.gateway_key {
            format!("SHA-256 fingerprint   {fp}")
        } else if self.gateway_status.starts_with("kernelui.pages.dev/pair  ") {
            String::from("On your phone, open the address below and enter the code.")
        } else {
            String::from("Pair an OpenUI Gateway key from your phone.")
        };
        let warning = match storage {
            "persistent" if paired => "Key saved in /home. Keep the disk private.",
            "persistent" => "Keys will be saved in /home across reboots.",
            #[cfg(feature = "wifi-probe")]
            "RAM only" if crate::wifi_lab() => "Lab mode keeps /home offline. Keys expire at reboot.",
            #[cfg(feature = "lab-https")]
            _ if crate::wifi_desktop() => "Intel 8260 requires a mounted tagged /home.",
            "RAM only" => "No persistent /home. Keys expire at reboot.",
            _ => "Home disk unavailable.",
        };
        fb.draw_text_clipped(x, y, width, &hint, p.text, false);
        fb.draw_text_clipped(x, y + 32, width, &self.gateway_status, p.text, true);
        let (retry_y, [action, close]) = gateway_footer(body);
        if !self.gateway_retry.is_empty() {
            let label = pending_label!(controls.style.is_compact(), "Retrying");
            let retry = format!("{label} {}", self.gateway_retry);
            fb.draw_text_clipped(x, retry_y, width, &retry, p.text, false);
        }
        fb.draw_text_clipped(x, y + 68, width, warning, p.muted, false);
        let route = format!("Network: {}. Never type a key into Run.", crate::net::gateway_interface());
        fb.draw_text_clipped(x, y + 92, width, &route, p.muted, false);
        controls.button(fb, action, if paired {"Forget"} else {"Pair"}, "gateway",
            if paired {ButtonRole::Destructive} else {ButtonRole::Primary},
            (!crate::task::sched::gateway::busy()).then_some(HitKind::Gateway(paired)));
        controls.button(fb, close, "Close", "close", ButtonRole::Normal, Some(HitKind::Close));
    }

    pub(super) fn draw_power_dialog(
        &self,
        fb: &mut Framebuffer,
        body: Rect,
        action: power::Action,
        controls: &mut NativeControls<'_>,
    ) {
        let p = controls.style.palette;
        let enabled = action.available();
        let text = if let Some(error) = self.shell.power_error {
            error
        } else if !enabled {
            "ACPI shutdown is unavailable on this machine."
        } else {
            match action {
                power::Action::Shutdown => "Shut down this computer?",
                power::Action::Restart => "Restart this computer?",
            }
        };
        let compact = controls.style.is_compact();
        let failed = self.shell.power_error.is_some() || !enabled;
        let x = if compact { compact::DIALOG_PAD } else { 14 };
        let mut offset = x;
        if compact && failed {
            symbol_16(fb, body.x + x, body.y + 12, IconKind::Error, p.err);
            offset += 20;
        }
        fb.draw_text_clipped(body.x + offset, body.y + 12, body.w - offset - x, text,
            if compact && failed { p.err } else { p.text }, compact);
        if enabled && self.shell.power_error.is_none() {
            fb.draw_text(
                body.x + x,
                body.y + 34,
                "Press Y to confirm or Esc to cancel.",
                p.text,
                false,
            );
        }
        let [confirm, cancel] = if compact {
            let y = body.y + body.h - compact::ACTION_HEIGHT - 4;
            dialog_actions(Rect::new(body.x + x, y, body.w - 2 * x, compact::ACTION_HEIGHT))
        } else {
            let confirm = Rect::new(body.x + body.w - 249, body.y + body.h - 32, 114, 25);
            [confirm, Rect::new(body.x + body.w - 126, confirm.y, 112, 25)]
        };
        controls.button(fb, confirm, action.label(), "confirm", ButtonRole::Destructive,
            enabled.then_some(HitKind::ConfirmPower));
        controls.button(fb, cancel, "Cancel", "cancel", ButtonRole::Primary, Some(HitKind::Close));
    }
}

fn is_dark(color: u32) -> bool {
    let r = ((color >> 16) & 0xFF) as i32;
    let g = ((color >> 8) & 0xFF) as i32;
    let b = (color & 0xFF) as i32;
    (299 * r + 587 * g + 114 * b) / 1000 < 112
}

fn cpu_model() -> String {
    if __cpuid(0x8000_0000).eax < 0x8000_0004 {
        return "x86-64".into();
    }
    let mut name = [0u8; 48];
    for (leaf, bytes) in (0x8000_0002..=0x8000_0004).zip(name.chunks_exact_mut(16)) {
        let r = __cpuid(leaf);
        for (reg, word) in [r.eax, r.ebx, r.ecx, r.edx]
            .iter()
            .zip(bytes.chunks_exact_mut(4))
        {
            word.copy_from_slice(&reg.to_le_bytes());
        }
    }
    core::str::from_utf8(&name)
        .unwrap_or("x86-64")
        .trim_matches(|ch: char| ch == '\0' || ch.is_whitespace())
        .into()
}

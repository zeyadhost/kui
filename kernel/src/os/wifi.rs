// SPDX-License-Identifier: MIT
//! Native desktop-only Wi-Fi controls. Credentials never enter the Run
//! editor, an OpenUI variable, a window title, or the saved desktop.
use super::{desktop::NativeControls, KuiOs, WindowKind};
use crate::{
    drivers::{pci::PciDevice, ps2::KeyEvent},
    gfx::{
        controls::{compact, ButtonRole, ControlState},
        Framebuffer, Rect,
    },
    iwl8260::desktop::{self, Row, Security},
    net,
    ui::renderer::HitKind,
};
use alloc::{format, string::String, vec::Vec};
use zeroize::{Zeroize, Zeroizing};

pub(super) const WIDTH: i32 = 564;
pub(super) const HEIGHT: i32 = 446;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Action {
    Scan,
    Select(usize),
    Back,
    Reveal,
    Connect,
    Disconnect,
}

pub(super) struct Panel {
    rows: Vec<Row>,
    current: Option<Row>,
    selected: usize,
    details: bool,
    password: Zeroizing<Vec<u8>>,
    reveal: bool,
    excess: usize,
    job: Option<Action>,
    painted: bool,
    status: &'static str,
}

impl KuiOs {
    pub(super) fn wifi_active(&self) -> bool {
        self.shell
            .windows
            .iter()
            .rev()
            .find(|w| !w.minimized)
            .is_some_and(|w| w.kind == WindowKind::Wifi)
    }
}

impl Panel {
    pub(super) fn new() -> Self {
        let mut panel = Self {
            rows: Vec::new(),
            current: None,
            selected: 0,
            details: false,
            password: Zeroizing::new(Vec::with_capacity(63)),
            reveal: false,
            excess: 0,
            job: None,
            painted: false,
            status: "",
        };
        panel.update_scan();
        panel
    }

    fn update_scan(&mut self) {
        let (mut rows, current) = desktop::take_scan();
        if let Some(active) = &current {
            rows.retain(|row| row.name != active.name || row.high() != active.high());
            self.status = "Connected. Open Start > Gateway setup to pair.";
        } else {
            self.status = if rows.is_empty() {
                "No visible networks. Try scanning again."
            } else {
                "Up / Down to select. Enter for details."
            };
        }
        self.current = current;
        self.rows = rows;
        self.selected = 0;
    }

    fn rows(&self) -> impl Iterator<Item = &Row> {
        self.current.iter().chain(self.rows.iter())
    }

    fn editable(&self) -> bool {
        self.details
            && self.current.is_none()
            && !desktop::quarantined()
            && self
                .rows
                .get(self.selected)
                .is_some_and(|r| r.security == Security::Wpa2)
    }

    pub(super) fn open(&mut self) {
        if self.current.is_none() && !desktop::quarantined() {
            self.action(Action::Scan);
        }
    }

    pub(super) fn dismiss(&mut self) {
        self.password.zeroize();
        self.excess = 0;
        self.details = false;
        self.reveal = false;
        self.job = None;
    }

    fn schedule(&mut self, job: Action, message: &'static str) {
        self.reveal = false;
        self.status = message;
        self.painted = false;
        self.job = Some(job);
    }

    pub(super) fn action(&mut self, action: Action) {
        if self.job.is_some() {
            return;
        }
        match action {
            Action::Scan if !desktop::quarantined() && self.current.is_none() => {
                self.dismiss();
                self.schedule(action, "Scanning 2.4 and 5 GHz...");
            }
            Action::Select(index) if self.rows().nth(index).is_some() => {
                self.dismiss();
                self.selected = index;
                self.details = true;
                self.status = if self.editable() {
                    "Enter joins this access point. F2 shows or hides."
                } else if self.current.is_some() && index == 0 {
                    "Connected. Signal is from the joining scan."
                } else if desktop::quarantined() {
                    "Radio stop failed. Restart before scanning."
                } else if self.current.is_some() {
                    "Disconnect before joining another network."
                } else {
                    "Only compatible WPA2-PSK / CCMP networks can be joined."
                };
            }
            Action::Back => {
                self.dismiss();
                self.status = "Up / Down to select. Enter for details.";
            }
            Action::Reveal if self.editable() => self.reveal = !self.reveal,
            Action::Connect if self.editable() => {
                if self.excess != 0 || self.password.len() < 8 {
                    self.status = "Use 8 to 63 printable US ASCII characters.";
                } else {
                    self.schedule(
                        action,
                        "Connecting... Checking WPA2 and requesting an address.",
                    );
                }
            }
            Action::Disconnect if self.current.is_some() => {
                self.schedule(action, "Disconnecting...");
            }
            _ => {}
        }
    }

    pub(super) fn key(&mut self, key: KeyEvent) -> bool {
        if self.job.is_some() {
            return true;
        }
        if self.details {
            match key {
                KeyEvent::Escape => self.action(Action::Back),
                KeyEvent::F2 => self.action(Action::Reveal),
                KeyEvent::Enter => self.action(Action::Connect),
                KeyEvent::Char(c @ ' '..='~') if self.editable() => {
                    if self.password.len() < 63 {
                        self.password.push(c as u8);
                    } else {
                        self.excess = self.excess.saturating_add(1);
                        self.status = "Too long. Backspace removes extra characters.";
                    }
                }
                KeyEvent::Backspace if self.excess > 0 => {
                    self.excess -= 1;
                    if self.excess == 0 {
                        self.status = "Enter connects.";
                    }
                }
                KeyEvent::Backspace => {
                    if let Some(b) = self.password.last_mut() {
                        *b = 0;
                    }
                    self.password.pop();
                }
                _ => {}
            }
            return true;
        }
        match key {
            KeyEvent::Up => self.selected = self.selected.saturating_sub(1),
            KeyEvent::Down => {
                let n = self.rows().count();
                self.selected = (self.selected + 1).min(n.saturating_sub(1));
            }
            KeyEvent::Enter => self.action(Action::Select(self.selected)),
            KeyEvent::Char('r' | 'R') => self.action(Action::Scan),
            KeyEvent::Char('d' | 'D') => self.action(Action::Disconnect),
            KeyEvent::Char(_) => {}
            _ => return false,
        }
        true
    }

    fn offline(&mut self, message: &'static str) {
        self.dismiss();
        self.current = None;
        drop(desktop::take_scan());
        self.rows.clear();
        self.selected = 0;
        net::forget_wifi_lease();
        self.status = if desktop::quarantined() {
            "Radio stop failed. Restart before scanning."
        } else {
            message
        };
    }

    pub(super) fn poll(
        &mut self,
        devices: &[PciDevice],
        active: bool,
        console: &mut crate::gfx::boot_console::BootConsole,
    ) {
        if let Some(line) = desktop::take_chub() {
            console.record(line);
        }
        if self.current.is_some() && !desktop::link_up() {
            self.offline("Link lost or lease expired. Press R to scan again.");
        }
        if !active {
            if self.details {
                self.dismiss();
                self.status = "Select a network to view details.";
            }
            return;
        }
        // Show the busy state before entering the bounded, synchronous driver.
        if !self.painted {
            return;
        }
        let Some(job) = self.job.take() else {
            return;
        };
        let log = &mut |line: &str| {
            crate::serial_println!("{line}");
            console.record(line.into());
        };
        let result = match job {
            Action::Disconnect => {
                desktop::shutdown();
                self.offline("Disconnected. Press R to scan again.");
                return;
            }
            Action::Scan => desktop::request(devices, None, log),
            Action::Connect if self.editable() => {
                let Some(row) = self.rows.get(self.selected) else {
                    self.dismiss();
                    return;
                };
                let result = desktop::request(devices, Some((row, &mut self.password)), log);
                self.password.zeroize();
                crate::drivers::ps2::clear_boot_keys();
                result
            }
            _ => return,
        };
        if let Err(reason) = result {
            if desktop::quarantined() {
                self.offline("Radio stop failed. Restart before scanning.");
                return;
            }
            // Keep the last list on a scan error. A join always performs a
            // fresh scan and rechecks the SSID and security before any TX.
            if matches!(job, Action::Scan) && !self.rows.is_empty() {
                self.status = "Scan failed. Showing previous results. F1 for details.";
                return;
            }
            self.status = match reason {
                "M3 MIC failed" => "WPA2 key check failed. Check the passphrase and retry.",
                "M3 timeout" => "M3 timeout. Check the passphrase and signal, then retry.",
                "DHCP OFFER timeout" => "DHCP OFFER timeout. No matching offer. F1 for details.",
                "DHCP ACK timeout" => "DHCP ACK timeout. Offer received, no ACK. F1 for details.",
                "DHCP NAK" => "DHCP NAK. Server refused the lease. F1 for details.",
                "matching response timeout" => "The access point did not answer. Scan again.",
                _ => reason,
            };
            return;
        }
        self.dismiss();
        self.update_scan();
        if matches!(job, Action::Connect) {
            if net::init(devices, log) {
                crate::home::set_resolver(net::stats().dns);
            } else {
                self.status = "Intel 8260 offline. The lease was not installed.";
            }
        }
    }
}

fn label(row: &Row) -> Zeroizing<String> {
    // Treat untrusted bytes as local display data only.
    Zeroizing::new(
        row.name
            .iter()
            .flat_map(|b| b.escape_ascii())
            .map(char::from)
            .collect(),
    )
}
fn security(row: &Row) -> &'static str {
    match row.security {
        Security::ListenOnly => "Listen only",
        Security::Open => "Open",
        Security::Locked => "Locked",
        Security::Wpa2 => "WPA2-PSK",
    }
}

impl Panel {
    pub(super) fn draw(
        &mut self,
        fb: &mut Framebuffer,
        body: Rect,
        c: &mut NativeControls,
        active: bool,
    ) {
        let p = c.style.palette;
        let pad = compact::DIALOG_PAD;
        let (x, y, w) = (body.x + pad, body.y + pad, body.w - 2 * pad);
        let bottom = body.y + body.h - pad;
        let busy = self.job.is_some();
        self.painted = true;
        c.style.rule(fb, x, bottom - 26, w);
        fb.draw_text_clipped(
            x,
            bottom - 18,
            w,
            self.status,
            if busy { p.accent } else { p.text },
            false,
        );
        if self.details {
            let Some(row) = self.rows().nth(self.selected) else {
                return;
            };
            c.button(
                fb,
                Rect::new(x, y, 84, 28),
                "< Back",
                "wifi-back",
                ButtonRole::Normal,
                (!busy).then_some(HitKind::Wifi(Action::Back)),
            );
            fb.draw_text_clipped(x + 98, y + 6, w - 98, &label(row), p.text, true);
            c.style.rule(fb, x, y + 40, w);
            let band = if !row.high() { "2.4 GHz" } else { "5 GHz" };
            let mut detail = |i, title: &str, value: &str| {
                fb.draw_text_clipped(x, y + 56 + i * 29, 144, title, p.muted, false);
                fb.draw_text_clipped(x + 150, y + 56 + i * 29, w - 150, value, p.text, true);
            };
            detail(
                0,
                "Band / channel",
                &format!("{band}  /  {}", row.identity.channel),
            );
            detail(1, "Signal", &format!("{} dBm", row.dbm));
            detail(
                2,
                "Security",
                if row.security == Security::Wpa2 {
                    "WPA2-PSK / CCMP"
                } else {
                    security(row)
                },
            );
            if self.current.is_some() && self.selected == 0 {
                let stats = net::stats();
                detail(3, "IPv4", &net::format_ipv4(stats.ip));
                detail(4, "DNS", &net::format_ipv4(stats.dns));
                c.button(
                    fb,
                    Rect::new(x, y + 225, 120, 28),
                    "Disconnect",
                    "wifi-stop",
                    ButtonRole::Destructive,
                    (!busy).then_some(HitKind::Wifi(Action::Disconnect)),
                );
            } else if self.editable() {
                fb.draw_text_clipped(x, y + 167, w, "Passphrase", p.text, true);
                let field = Rect::new(x, y + 192, w - 94, 32);
                c.style.field(
                    fb,
                    field,
                    ControlState {
                        focused: active && !busy,
                        ..Default::default()
                    },
                );
                let masked = "*".repeat(self.password.len());
                let mut text = if self.reveal && active && !busy {
                    core::str::from_utf8(&self.password).unwrap_or("")
                } else {
                    &masked
                };
                while !text.is_empty() && fb.text_width(text, false) > field.w - 20 {
                    text = &text[1..];
                }
                fb.draw_text_clipped(x + 8, field.y + 8, field.w - 16, text, p.text, false);
                c.button(
                    fb,
                    Rect::new(x + w - 86, field.y, 86, 32),
                    if self.reveal { "Hide" } else { "Show" },
                    "wifi-show",
                    ButtonRole::Normal,
                    (!busy).then_some(HitKind::Wifi(Action::Reveal)),
                );
                c.button(
                    fb,
                    Rect::new(x + w - 108, y + 246, 108, 30),
                    "Connect",
                    "wifi-connect",
                    ButtonRole::Primary,
                    (!busy).then_some(HitKind::Wifi(Action::Connect)),
                );
            }
            return;
        }

        let connected = self.current.is_some();
        let title = if connected {
            "Connected"
        } else {
            "Available networks"
        };
        fb.draw_text_clipped(
            x,
            y + 6,
            w - 140,
            title,
            if connected { p.ok } else { p.text },
            true,
        );
        let action = if connected {
            Action::Disconnect
        } else {
            Action::Scan
        };
        c.button(
            fb,
            Rect::new(x + w - 120, y, 120, 28),
            if connected {
                "Disconnect"
            } else {
                "Scan again"
            },
            "wifi-action",
            ButtonRole::Normal,
            (!busy && !desktop::quarantined()).then_some(HitKind::Wifi(action)),
        );
        let mut top = y + 39;
        for (index, row) in self.rows().enumerate() {
            if index == 1 && connected {
                fb.draw_text_clipped(
                    x,
                    top + 4,
                    w,
                    "Available networks at connection time",
                    p.muted,
                    true,
                );
                top += 28;
            }
            let r = Rect::new(x, top, w, 32);
            let key = format!("wifi-{index}");
            let state = c.input.state(fb, r, &key, busy);
            c.style.row(fb, r, p.face, self.selected == index, state);
            if !busy {
                c.add(fb, r, &key, HitKind::Wifi(Action::Select(index)));
            }
            let strength = match row.dbm {
                -55.. => 4,
                -67.. => 3,
                -78.. => 2,
                _ => 1,
            };
            for i in 0..4 {
                let height = 4 + i * 4;
                fb.fill_rect(
                    x + 8 + i * 5,
                    top + 24 - height,
                    3,
                    height,
                    if i < strength { p.accent } else { p.shadow },
                );
            }
            fb.draw_text_clipped(x + 36, top + 8, w - 268, &label(row), p.text, true);
            fb.draw_text_clipped(
                x + w - 224,
                top + 8,
                86,
                &format!("{} dBm", row.dbm),
                p.text,
                false,
            );
            fb.draw_text_clipped(
                x + w - 140,
                top + 8,
                52,
                &format!("ch {}", row.identity.channel),
                p.muted,
                false,
            );
            fb.draw_text_clipped(x + w - 84, top + 8, 84, security(row), p.text, false);
            top += 34;
        }
    }
}

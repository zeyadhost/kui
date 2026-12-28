use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use openui_core::apps::{AppCommand, AppLayout};
use openui_core::{Runtime, StreamingParser, Value};

use crate::gfx::Rect;

use super::{KuiOs, ThemeChoice, WindowKind};

pub(super) struct AppPreview {
    pub window: usize,
    command: AppCommand,
}

impl KuiOs {
    pub(super) fn app_title<'a>(&'a self, id: &'a str) -> &'a str {
        match id {
            "events" => return "Event Recorder",
            "linux-demo" => return "Linux Program",
            "openui3d" => return "OpenUI 3D",
            _ => {}
        }
        self.state
            .installed_apps
            .get(id)
            .map_or(id, |app| app.layout().title())
    }

    pub(super) fn report_app(&mut self, result: Result<String, String>) {
        self.shell.hud_status = result.unwrap_or_else(|error| format!("Error: {}", error));
        self.state.log(format!("[APP] {}", self.shell.hud_status));
        self.shell.hud_lines.push(self.shell.hud_status.clone());
    }

    pub(super) fn local_app_command(&mut self, prompt: &str) -> bool {
        let Some((action, id)) = prompt
            .strip_prefix("/app ")
            .and_then(|tail| tail.split_once(' '))
        else {
            return false;
        };
        let id = id.trim();
        let result = match action {
            "open" => {
                if self.state.installed_apps.get(id).is_some() {
                    self.open_installed_app(id);
                    Ok(format!("Opened {}", id))
                } else {
                    Err("App is not installed".into())
                }
            }
            "close" => {
                if let Some(window) = self.installed_window(id) {
                    self.close(window);
                    Ok(format!("Closed {}", id))
                } else {
                    Err("App window is not open".into())
                }
            }
            "undo" => {
                let mut next = self.state.installed_apps.clone();
                next.undo(id).map_err(String::from).and_then(|revision| {
                    self.state.publish_apps(next)?;
                    self.reload_installed_app(id);
                    Ok(format!("Restored {} (r{})", id, revision))
                })
            }
            "remove" => {
                let mut next = self.state.installed_apps.clone();
                next.remove(id).map_err(String::from).and_then(|()| {
                    self.state.publish_apps(next)?;
                    if let Some(window) = self.installed_window(id) {
                        self.close(window);
                    }
                    Ok(format!("Removed {}", id))
                })
            }
            _ => return false,
        };
        self.report_app(result);
        true
    }

    pub(super) fn installed_window(&self, id: &str) -> Option<usize> {
        self.shell.wm.windows
            .iter()
            .find(|win| win.installed_id.as_deref() == Some(id))
            .map(|win| win.id)
    }

    pub(super) fn open_installed_app(&mut self, id: &str) {
        if let Some(window) = self.installed_window(id) {
            self.focus(window);
        } else {
            self.reload_installed_app(id);
        }
    }

    fn reload_installed_app(&mut self, id: &str) {
        let Some(app) = self.state.installed_apps.get(id) else {
            return;
        };
        let layout = app.layout().clone();
        let existing = self.installed_window(id);
        let window_id = if let Some(window) = existing {
            window
        } else {
            let mut win = self.create_window(
                WindowKind::OpenUi,
                layout.title(),
                Rect::new(160, 56, 490, 300),
            );
            win.installed_id = Some(id.into());
            win.pinned_name = Some(id.into());
            let window = win.id;
            self.shell.wm.windows.push(win);
            window
        };
        if let Err(e) = self.load_app_window(window_id, id, &layout) {
            self.report_app(Err(e));
            self.close(window_id);
            return;
        }
        self.focus(window_id);
    }

    pub(super) fn load_app_window(&mut self, window_id: usize, app_id: &str, layout: &AppLayout) -> Result<(), String> {
        let Some(win) = self.shell.wm.windows.iter_mut().find(|win| win.id == window_id) else {
            return Err("App window closed".into());
        };
        win.title = layout.title().into();
        win.raw_source = layout.window_source();
        win.parser = StreamingParser::new();
        win.parser.push_chunk(&win.raw_source).and_then(|_| win.parser.finish())
            .map_err(|e| e.to_string())?;
        win.runtime = Runtime::sampled();
        if let Some(app) = self.state.installed_apps.get(app_id) {
            for fader in layout.faders() {
                win.runtime
                    .set_var(&fader.key, Value::Num(app.setting(fader)));
            }
        }
        let result = win.evaluate(&mut self.state).map_err(|e| e.to_string())?;
        win.read_window_spec(&result, self.area);
        win.streaming = false;
        win.fit_content = true;
        Ok(())
    }

    pub(super) fn preview_app(&mut self, window: usize, command: AppCommand) -> Result<(), String> {
        self.state.installed_apps.check(&command)?;
        if let Some(preview) = &self.shell.app_preview {
            self.close(preview.window);
        }
        self.load_app_window(window, command.id(), command.layout())?;
        self.report_app(Ok(format!("Previewing {}", command.layout().title())));
        self.shell.app_preview = Some(AppPreview { window, command });
        self.focus(window);
        Ok(())
    }

    pub(super) fn choose_app(&mut self, choice: ThemeChoice) {
        let Some(preview) = self.shell.app_preview.take() else {
            return;
        };
        self.close(preview.window);
        let result = match choice {
            ThemeChoice::Keep => {
                let id = preview.command.id().to_string();
                let action = if self.state.installed_apps.get(&id).is_some() {
                    "Updated"
                } else {
                    "Installed"
                };
                let mut next = self.state.installed_apps.clone();
                next.apply(preview.command).and_then(|revision| {
                    self.state.publish_apps(next)?;
                    self.reload_installed_app(&id);
                    Ok(format!("{} {} (r{})", action, id, revision))
                })
            }
            ThemeChoice::Revert => Ok("Reverted app preview".into()),
        };
        self.report_app(result);
    }

    pub(super) fn save_app_settings(&mut self, window: usize) {
        let Some(win) = self.shell.wm.windows.iter().find(|win| win.id == window) else {
            return;
        };
        let Some(id) = win.installed_id.clone() else {
            return;
        };
        let values: Vec<_> = win
            .runtime
            .vars
            .iter()
            .filter_map(|(key, value)| {
                if let Value::Num(value) = value {
                    Some((key.clone(), *value))
                } else {
                    None
                }
            })
            .collect();
        let mut next = self.state.installed_apps.clone();
        if let Err(error) = next
            .set_settings(&id, &values)
            .map_err(String::from)
            .and_then(|()| self.state.publish_apps(next))
        {
            self.reload_installed_app(&id);
            self.report_app(Err(error));
        }
    }
}

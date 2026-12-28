use alloc::{format, string::String, vec::Vec};

use openui_core::desktop_setup::DesktopSetup;

use crate::gfx::{win95::Win95Palette, Rect};

use super::{KuiOs, ThemeChoice};

pub(super) struct SetupPreview {
    pub window: usize,
    pub setup: DesktopSetup,
    pub palette: Win95Palette,
    pub app_line: String,
    pub controls: String,
    pub widget_line: String,
    theme_revision: u32,
}

impl KuiOs {
    pub(super) fn preview_setup(&mut self, id: usize, setup: DesktopSetup) -> Result<(), String> {
        self.state.installed_apps.check(&setup.app)?;
        let widget_line = self.state.preview_setup_widget(&setup.widget)?;
        let app_action = if self.state.installed_apps.get(setup.app.id()).is_some() {
            "Update"
        } else {
            "Install"
        };
        let layout = setup.app.layout();
        let app_line = format!("{app_action} {}", layout.title());
        let controls = layout
            .faders()
            .iter()
            .map(|fader| fader.label.as_str())
            .collect::<Vec<_>>()
            .join(", ");

        self.choose_setup(ThemeChoice::Revert);
        self.choose_theme(ThemeChoice::Revert);
        let rect = self.fit_rect(Rect::new(
            (self.area.w - 452) / 2,
            (self.area.h - 204) / 2,
            452,
            204,
        ));
        if let Some(window) = self.shell.wm.windows.iter_mut().find(|window| window.id == id) {
            window.rect = rect;
            window.restore_rect = None;
            window.streaming = false;
        }
        self.report_setup(Ok(format!("Previewing {}", setup.name)));
        self.shell.setup_preview = Some(SetupPreview {
            window: id,
            palette: Win95Palette::from(&setup.theme),
            theme_revision: self.state.theme_history.generation(),
            setup,
            app_line,
            controls,
            widget_line,
        });
        self.focus(id);
        Ok(())
    }

    pub(super) fn choose_setup(&mut self, choice: ThemeChoice) {
        let Some(preview) = self.shell.setup_preview.take() else {
            return;
        };
        self.close(preview.window);
        match choice {
            ThemeChoice::Keep => {
                let result = if preview.theme_revision == self.state.theme_history.generation() {
                    self.state.keep_setup(preview.setup)
                } else {
                    Err("Theme changed during preview. Ask for the setup again.".into())
                };
                self.finish_setup(result);
            }
            ThemeChoice::Revert => self.report_setup(Ok("Reverted setup preview".into())),
        }
    }

    pub(super) fn finish_setup(&mut self, result: Result<(String, String), String>) {
        let status = result.and_then(|(status, app_id)| {
            if let Some(window) = self.installed_window(&app_id) {
                if let Some(app) = self.state.installed_apps.get(&app_id) {
                    let layout = app.layout().clone();
                    self.load_app_window(window, &app_id, &layout)?;
                } else {
                    self.close(window);
                }
            }
            Ok(status)
        });
        self.report_setup(status);
    }

    pub(super) fn report_setup(&mut self, result: Result<String, String>) {
        self.shell.hud_status = result.unwrap_or_else(|error| format!("Error: {error}"));
        self.state.log(format!("[SETUP] {}", self.shell.hud_status));
        self.shell.hud_lines.push(self.shell.hud_status.clone());
    }
}

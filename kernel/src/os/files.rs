//! Native picker owns the disk. Viewer definitions only receive rows from an approved file.
use super::*;
use crate::gfx::controls::ButtonRole::{Destructive, Normal, Primary};
use crate::ui::text_edit::paint_field;
use desktop::NativeControls;
use openui_core::viewer::{Rows, Viewer};

#[derive(Clone, Debug)]
pub enum Target {
    Pick(usize),
    Grant,
    Locate,
    Toggle,
    Remove,
    Page(i32),
    Browse(i32),
}

#[derive(Default)]
pub(super) struct Picker {
    first: usize,
    replace: Option<u32>,
    name: String,
    pending: Option<u64>,
    source: Option<String>,
    message: String,
}
pub(super) struct FileView {
    text: Result<String, &'static str>,
    rows: Option<Rows>,
    offset: usize,
    error: String,
}
impl KuiOs {
    pub(super) fn open_viewer(&mut self, id: u32) {
        let Some(app) = self.state.installed_apps.viewer(id) else {
            return;
        };
        let text = self
            .data
            .as_ref()
            .map_err(|_| "Data disk unavailable")
            .and_then(|d| app.open(&d.id, |name| d.read(name)));
        let def = app.definition();
        let filter = app.filter().to_string();
        let mut win = self.create_window(
            WindowKind::Viewer(id),
            &def.title,
            self.center_window(650, 410),
        );
        win.file_view = Some(FileView {
            text,
            rows: None,
            offset: 0,
            error: String::new(),
        });
        win.runtime.set_var("@filter", Value::Str(filter));
        let window = win.id;
        self.shell.wm.windows.push(win);
        self.focus(window);
        self.filter_viewer(window, false);
    }

    pub(super) fn filter_viewer(&mut self, window: usize, toggle: bool) {
        let Some(win) = self.shell.wm.windows.iter_mut().find(|w| w.id == window) else {
            return;
        };
        let WindowKind::Viewer(id) = win.kind else {
            return;
        };
        let Some(view) = &mut win.file_view else {
            return;
        };
        let Ok(text) = &view.text else { return };
        let Some(Value::Str(filter)) = win.runtime.vars.get("@filter") else {
            return;
        };
        let Some(app) = self.state.installed_apps.viewer(id) else {
            return;
        };
        let errors = app.errors() ^ toggle;
        let changed = toggle || filter != app.filter();
        let result = app
            .definition()
            .rows(text, filter, errors)
            .and_then(|rows| {
                if changed {
                    let mut next = self.state.installed_apps.clone();
                    next.filter_viewer(id, filter, errors)?;
                    self.state.publish_apps(next)?;
                }
                Ok(rows)
            });
        match result {
            Ok(rows) => {
                view.rows = Some(rows);
                view.offset = 0;
                view.error.clear();
            }
            Err(e) => {
                view.error = e;
                if let Some(app) = self.state.installed_apps.viewer(id) {
                    win.runtime
                        .set_var("@filter", Value::Str(app.filter().into()));
                }
            }
        }
    }

    pub(super) fn viewer_reply(&mut self, reply: &str) {
        let Some((seq, source)) = reply.split_once(':') else {
            return;
        };
        let p = &mut self.shell.picker;
        if p.pending.is_none() || seq.parse::<u64>().ok() != p.pending {
            return;
        }
        p.pending = None;
        match Viewer::parse(source) {
            Ok(v) if source.len() <= 256 && v.csv == p.name.ends_with(".csv") => {
                p.source = Some(source.into());
                p.message.clear();
            }
            _ => p.message = "Invalid viewer response. Choose a file to retry.".into(),
        }
    }

    fn approve_file(&mut self) -> Result<u32, String> {
        let p = &self.shell.picker;
        let disk = self.data.as_ref().map_err(|e| e.to_string())?;
        if !self.state.has_state_disk() {
            return Err("Connect a desktop state disk to install.".into());
        }
        let source = p.source.as_deref().ok_or("Select a file first")?;
        let text = disk.read(&p.name)?;
        let mut next = self.state.installed_apps.clone();
        let id = next.grant_viewer(p.replace, source, &disk.id, &p.name, &text)?;
        self.state.publish_apps(next)?;
        Ok(id)
    }
    pub(super) fn file_action(&mut self, window: usize, target: Target) {
        let Some(kind) = self
            .shell.wm
            .windows
            .iter()
            .find(|w| w.id == window)
            .map(|w| w.kind)
        else {
            return;
        };
        match (kind, target) {
            (WindowKind::Files, Target::Pick(index)) => {
                let Ok(disk) = &self.data else { return };
                let Some(name) = disk.names.get(index) else {
                    return;
                };
                let p = &mut self.shell.picker;
                p.name = name.clone();
                p.source = None;
                p.pending = None;
                p.message.clear();
                if let Some(id) = p.replace {
                    if let Some(source) = self.state.installed_apps.viewer_source(id) {
                        if Viewer::parse(source).is_ok_and(|v| v.csv == name.ends_with(".csv")) {
                            p.source = Some(source.into());
                        } else {
                            p.message = "Select the same file type.".into();
                        }
                    }
                } else if self.ai_linked {
                    self.file_request += 1;
                    p.pending = Some(self.file_request);
                    p.message = "Generating viewer... Select again to retry.".into();
                    crate::serial_println!(
                        "KUI_VIEWER:{}:{}",
                        self.file_request,
                        if name.ends_with(".csv") { "csv" } else { "log" }
                    );
                } else {
                    p.message = "Connect the OpenUI bridge to generate a viewer.".into();
                }
            }
            (WindowKind::Files, Target::Browse(delta)) => {
                let p = &mut self.shell.picker;
                p.first = p.first.saturating_add_signed(delta as isize);
            }
            (WindowKind::Files, Target::Grant) => match self.approve_file() {
                Ok(id) => {
                    self.close(window);
                    if let Some(w) = self
                        .shell.wm
                        .windows
                        .iter()
                        .find(|w| w.kind == WindowKind::Viewer(id))
                    {
                        self.close(w.id);
                    }
                    self.open_viewer(id);
                }
                Err(e) => self.shell.picker.message = e,
            },
            (WindowKind::Viewer(id), Target::Locate) => {
                self.open_shell(WindowKind::Files);
                self.shell.picker = Picker {
                    replace: Some(id),
                    ..Default::default()
                };
            }
            (WindowKind::Viewer(id), Target::Remove) => {
                let mut next = self.state.installed_apps.clone();
                match next
                    .remove_viewer(id)
                    .and_then(|_| self.state.publish_apps(next))
                {
                    Ok(()) => self.close(window),
                    Err(e) => self.report_app(Err(e)),
                }
            }
            (WindowKind::Viewer(_), Target::Toggle) => self.filter_viewer(window, true),
            (WindowKind::Viewer(_), Target::Page(delta)) => {
                if let Some(v) = self
                    .shell.wm
                    .windows
                    .iter_mut()
                    .find(|w| w.id == window)
                    .and_then(|w| w.file_view.as_mut())
                {
                    v.offset = v.offset.saturating_add_signed(delta as isize);
                }
            }
            _ => {}
        }
    }

    pub(super) fn draw_picker(&self, fb: &mut Framebuffer, r: Rect, c: &mut NativeControls) {
        let p = c.style.palette;
        let x = r.x + 14;
        let y = r.y + 12;
        let w = r.w - 28;
        let action_h = if c.style.is_compact() { 24 } else { 28 };
        let picker = &self.shell.picker;
        let Ok(disk) = &self.data else {
            fb.draw_text(x, y, "No readable data disk", p.text, true);
            let hint = "Attach the read-only data image and restart kui.";
            #[cfg(feature = "wifi-probe")]
            let hint = if crate::wifi_lab() {
                "Restart and select plain kui."
            } else {
                hint
            };
            fb.draw_text(x, y + 26, hint, p.text, false);
            if let Err(e) = self.data.as_ref() {
                fb.draw_text_clipped(x, y + 54, w, e, p.muted, false);
            }
            return;
        };
        let regrant = picker.replace.is_some();
        fb.draw_text(
            x,
            y,
            if regrant {
                "Locate a replacement file"
            } else {
                "Choose a file to generate a viewer"
            },
            p.text,
            true,
        );
        fb.draw_text(
            x,
            y + 23,
            &format!("Read-only disk   {}", disk.id),
            p.muted,
            false,
        );
        if c.style.is_compact() {
            c.style.well(fb, Rect::new(x,y+48,w-70,44),p.field_bg);
        }
        for (i, name) in disk.names.iter().enumerate().skip(picker.first).take(2) {
            let row = Rect::new(x, y + 50 + (i - picker.first) as i32 * 31, w - 70, 28);
            let selected = name == &picker.name;
            let hit = HitKind::File(Target::Pick(i));
            if c.style.is_compact() {
                let row = Rect::new(row.x+2, y+50+(i-picker.first) as i32*20, row.w-4, 20);
                let state = c.input.state(fb, row, name, false);
                c.style.row(fb, row, p.field_bg, selected, state);
                fb.draw_text_clipped(row.x + 8, row.y + 2, row.w - 16, name, c.style.legible(p.text,if selected {p.accent} else {p.field_bg}), false);
                c.add(fb, row, name, hit);
            } else {
                c.button(fb, row, name, name, if selected { Primary } else { Normal }, Some(hit));
            }
        }
        if disk.names.is_empty() {
            fb.draw_text(
                x,
                y + 57,
                "No .log or .csv files on this disk.",
                p.muted,
                false,
            );
        }
        if disk.names.len() > 2 {
            for (i, (label, d, enabled)) in [
                ("Prev", -2, picker.first > 0),
                ("Next", 2, picker.first + 2 < disk.names.len()),
            ]
            .into_iter()
            .enumerate()
            {
                c.button(
                    fb,
                    Rect::new(x + w - 64, y + 50 + i as i32 * 31, 64, action_h),
                    label,
                    label,
                    Normal,
                    enabled.then_some(HitKind::File(Target::Browse(d))),
                );
            }
        }
        c.style.rule(fb, x, y + 120, w);
        if let Some(v) = picker.source.as_deref().and_then(|s| Viewer::parse(s).ok()) {
            fb.draw_text_clipped(
                x,
                y + 132,
                w,
                &format!(
                    "{}   /   {}",
                    v.title,
                    if v.csv {
                        "Table and filter"
                    } else {
                        "Search and Errors only"
                    }
                ),
                p.text,
                true,
            );
            fb.draw_text(
                x,
                y + 155,
                &format!("Allow read access only to /{}", picker.name),
                p.text,
                false,
            );
        } else {
            fb.draw_text(
                x,
                y + 132,
                if regrant {
                    "Review the new grant before opening."
                } else {
                    "OpenUI receives only the file type."
                },
                p.text,
                false,
            );
            fb.draw_text(
                x,
                y + 155,
                "File names and contents stay on this computer.",
                p.muted,
                false,
            );
        }
        fb.draw_text_clipped(x, y + 178, w, &picker.message, p.text, false);
        let bottom = r.y + r.h - 43;
        c.button(
            fb,
            Rect::new(x + w - 235, bottom, 140, action_h),
            if regrant {
                "Grant access"
            } else {
                "Install viewer"
            },
            "grant",
            Primary,
            picker.source.as_ref().map(|_| HitKind::File(Target::Grant)),
        );
        c.button(
            fb,
            Rect::new(x + w - 87, bottom, 87, action_h),
            "Cancel",
            "cancel",
            Normal,
            Some(HitKind::Close),
        );
    }

    pub(super) fn draw_viewer(
        &self,
        fb: &mut Framebuffer,
        r: Rect,
        win: &OsWindow,
        id: u32,
        c: &mut NativeControls,
    ) {
        let Some(app) = self.state.installed_apps.viewer(id) else {
            return;
        };
        let Some(view) = &win.file_view else { return };
        let p = c.style.palette;
        let x = r.x + 12;
        let y = r.y + 10;
        let w = r.w - 24;
        let bottom = r.y + r.h - 30;
        let action_h = if c.style.is_compact() {24} else {26};
        let (header_h,row_h) = if c.style.is_compact() {(20,20)} else {(24,22)};
        fb.draw_text_clipped(
            x,
            y,
            w,
            &format!("/{}    ·    Read only", app.name()),
            p.text,
            true,
        );
        let remove = |fb: &mut Framebuffer, c: &mut NativeControls| {
            c.button(
                fb,
                Rect::new(x + w - 124, bottom, 124, action_h),
                "Remove viewer",
                "remove",
                Destructive,
                Some(HitKind::File(Target::Remove)),
            );
        };
        if let Err(e) = view.text {
            fb.draw_text_clipped(
                x,
                y + 33,
                w,
                &format!("{}. Grant access again to continue.", e),
                p.text,
                false,
            );
            fb.draw_text_clipped(
                x,
                y + 58,
                w,
                &format!("Expected disk   {}", app.volume()),
                p.muted,
                false,
            );
            c.button(
                fb,
                Rect::new(x, y + 88, 130, 27),
                "Locate file...",
                "locate",
                Primary,
                Some(HitKind::File(Target::Locate)),
            );
            remove(fb, c);
            return;
        }
        let def = app.definition();
        let field = Rect::new(
            x + 54,
            y + 27,
            w - 54 - if def.errors { 122 } else { 0 },
            action_h,
        );
        fb.draw_text(
            x,
            y + 32,
            if def.csv { "Filter" } else { "Search" },
            p.text,
            false,
        );
        let editing = self.shell.menu.is_none()
            && self
                .shell.wm
                .text_focus
                .as_ref()
                .is_some_and(|(i, _)| *i == win.id)
            && self.active_id() == Some(win.id);
        let mut state = c.input.state(fb, field, "@filter", false);
        state.focused |= editing;
        c.style.field(fb, field, state);
        let fv = paint_field(
            fb,
            field,
            app.filter(),
            p.text,
            c.style.edit_colors(),
            editing.then_some(&self.shell.text_edit),
            pic_pit::uptime_ms() / 400 % 2 == 0,
        );
        c.add(fb, field, "@filter", HitKind::TextVar("@filter".into(), fv));
        if def.errors {
            let hit = Rect::new(x + w - 111, y + 27, 111, 26);
            c.style.checkbox(
                fb,
                Rect::new(hit.x, hit.y + 6, 14, 14),
                app.errors(),
                c.input.state(fb, hit, "errors", false),
            );
            fb.draw_text(hit.x + 21, hit.y + 5, "Errors only", p.text, false);
            c.add(fb, hit, "errors", HitKind::File(Target::Toggle));
        }
        remove(fb, c);
        let Some(rows) = &view.rows else {
            fb.draw_text_clipped(x, y + 70, w, &view.error, p.text, false);
            return;
        };
        let table = Rect::new(x, y + 64, w, bottom - y - 74);
        c.style.well(fb, table, p.field_bg);
        let inner = table.w - 4;
        let mut top = table.y + 2;
        let count = ((table.h - 4 - if def.csv { header_h } else { 0 }) / row_h).max(1) as usize;
        let len = rows.rows.len();
        let page = &rows.rows[view.offset.min(len)..(view.offset + count).min(len)];
        // Use a single set of measured column edges for headers and data.
        let mut edges = alloc::vec![0];
        if def.csv {
            let widths: Vec<_> = rows
                .header
                .iter()
                .enumerate()
                .map(|(i, label)| {
                    page.iter()
                        .map(|row| fb.text_width(&row[i], false))
                        .fold(fb.text_width(label, true), i32::max)
                        + 16
                })
                .collect();
            let total = widths.iter().sum::<i32>();
            let mut used = 0i64;
            for (i, width) in widths.iter().enumerate() {
                used += i64::from(*width);
                let right = (used * i64::from(inner) / i64::from(total)) as i32;
                edges.push(right);
                let cell = Rect::new(x + 2 + edges[i], top, right - edges[i], header_h);
                c.style.table_header(fb, cell, i + 1 == widths.len());
                fb.draw_text_clipped(
                    cell.x + 6,
                    top + (header_h-16)/2,
                    cell.w - 12,
                    &rows.header[i],
                    p.text,
                    true,
                );
            }
            top += header_h;
        } else {
            edges.push(inner);
        }
        for (i, row) in page.iter().enumerate() {
            for (j, value) in row.iter().enumerate() {
                fb.draw_text_clipped(
                    x + 8 + edges[j],
                    top + (row_h-16)/2 + i as i32 * row_h,
                    edges[j + 1] - edges[j] - 12,
                    value,
                    p.text,
                    false,
                );
            }
        }
        if len == 0 {
            fb.draw_text(x + 8, top + 4, "No matching rows", p.muted, false);
        }
        let note = if view.error.is_empty() {
            if len == 1 {
                "1 row".into()
            } else if len > count || view.offset > 0 {
                format!(
                    "{}-{} of {} rows",
                    view.offset + 1,
                    (view.offset + count).min(len),
                    len
                )
            } else {
                format!("{} rows", len)
            }
        } else {
            view.error.clone()
        };
        fb.draw_text_clipped(x, bottom + 5, w - 280, &note, p.text, false);
        for (i, (label, delta, enabled)) in [
            ("Prev", -(count as i32), view.offset > 0),
            ("Next", count as i32, view.offset + count < len),
        ]
        .into_iter()
        .enumerate()
        {
            if view.offset > 0 || len > count {
                c.button(
                    fb,
                    Rect::new(x + w - 270 + 68 * i as i32, bottom, 62, action_h),
                    label,
                    label,
                    Normal,
                    enabled.then_some(HitKind::File(Target::Page(delta))),
                );
            }
        }
    }
}

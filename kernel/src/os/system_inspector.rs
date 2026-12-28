//! Compact System inspector. Data comes from the running kernel and desktop registry.

use crate::input::KeyEvent;
use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use openui_core::{eval::KernelHost, Value};

use crate::{
    arch::{pic_pit, smp},
    drivers::{ac97, i219, intel_gpu, rtc, xhci},
    gfx::{
        controls::{compact, compact_tab_widths, ButtonRole, ControlState, ControlStyle},
        Framebuffer, Rect,
    },
    mm::allocator,
    net, task,
    ui::renderer::HitKind,
};

use super::{desktop::NativeControls, state::KernelState, KuiOs};

pub(super) const MIN_HEIGHT: i32 = 370;
pub(super) const WINDOW_HEIGHT: i32 = 380;
pub(super) const WINDOW_WIDTH: i32 = 592;
const TABLE_KEY: &str = "@system-table";
const PAGE_LABELS: [&str; 6] = ["General", "Processes", "Network", "Hardware", "Widgets", "Clock"];
const COL_PAD: i32 = 8;
const NARROW_COL_PAD: i32 = 5;
const TAB_WIDTHS: [i32; PAGE_LABELS.len()] = [78, 88, 78, 84, 76, 64];
const DETAIL_HEIGHT: i32 = 36;
const WIDGET_DETAIL_HEIGHT: i32 = 52;
const ROW_GUTTER: i32 = 8;

#[derive(Clone, Debug)]
pub(crate) enum InspectorTarget {
    Tab(usize),
    Table,
    Row(String),
    Page(isize),
    PlayChord,
    OpenSynth,
    Spawn,
    Ping,
    Timer(u32),
    Clock(rtc::ClockEdit),
    Report,
    AddWidget,
    UndoWidget,
}

impl InspectorTarget {
    pub(crate) fn takes_tab_focus(&self) -> bool {
        !matches!(self, Self::Row(_) | Self::Page(_))
    }

    pub(crate) fn on_release(&self) -> bool {
        !matches!(self, Self::Tab(_) | Self::Table | Self::Row(_))
    }
}

#[derive(Default)]
pub(super) struct Inspector {
    page: usize,
    processes: ListState,
    hardware: ListState,
    widgets: ListState,
    process_note: Option<String>,
    ping_note: Option<([u8; 4], [u8; 4], Option<u32>)>,
}

#[derive(Default)]
struct ListState {
    keys: Vec<String>,
    selected: Option<String>,
    first: usize,
    visible: usize,
}

impl ListState {
    fn refresh(&mut self, rows: &[Row], visible: usize) {
        if self.keys.len() != rows.len()
            || self.keys.iter().zip(rows).any(|(key, row)| *key != row.key)
        {
            if let Some(anchor) = self.keys.get(self.first) {
                self.first = rows
                    .iter()
                    .position(|row| row.key == *anchor)
                    .unwrap_or(self.first);
            }
            self.keys = rows.iter().map(|row| row.key.clone()).collect();
            if self
                .selected
                .as_ref()
                .is_some_and(|key| !self.keys.contains(key))
            {
                self.selected = None;
            }
        }
        self.visible = visible;
        self.first = self.first.min(self.last_page());
    }

    fn last_page(&self) -> usize {
        self.keys.len().saturating_sub(self.visible)
    }

    fn scroll(&mut self, pages: isize) {
        self.first = self
            .first
            .saturating_add_signed(pages * self.visible.max(1) as isize)
            .min(self.last_page());
    }

    fn key(&mut self, key: KeyEvent) -> bool {
        let current = self
            .selected
            .as_ref()
            .and_then(|key| self.keys.iter().position(|id| id == key));
        let last = self.keys.len().saturating_sub(1);
        let index = match key {
            KeyEvent::Up => current.map_or(self.first, |i| i.saturating_sub(1)),
            KeyEvent::Down => current.map_or(self.first, |i| (i + 1).min(last)),
            KeyEvent::Home => 0,
            KeyEvent::End => last,
            _ => return false,
        };
        if let Some(key) = self.keys.get(index) {
            self.selected = Some(key.clone());
            if self.visible != 0 {
                if index < self.first {
                    self.first = index;
                } else if index >= self.first + self.visible {
                    self.first = index + 1 - self.visible;
                }
            }
        }
        true
    }
}

impl Inspector {
    fn list(&mut self) -> Option<&mut ListState> {
        match self.page {
            1 => Some(&mut self.processes),
            3 => Some(&mut self.hardware),
            4 => Some(&mut self.widgets),
            _ => None,
        }
    }
}

struct Row {
    key: String,
    cells: Vec<String>,
}

struct Column {
    label: &'static str,
    weight: i32,
    minimum: i32,
    right: bool,
}

impl Column {
    const fn text(label: &'static str, weight: i32, minimum: i32) -> Self {
        Self {
            label,
            weight,
            minimum,
            right: false,
        }
    }

    const fn count(label: &'static str, minimum: i32) -> Self {
        Self {
            label,
            weight: 0,
            minimum,
            right: true,
        }
    }
}

fn title(fb: &mut Framebuffer, style: ControlStyle, bounds: Rect, y: i32, text: &str) {
    let p = style.palette;
    fb.draw_text_clipped(bounds.x, y, bounds.w, text, style.legible(p.text, p.face), true);
}

fn line(fb: &mut Framebuffer, style: ControlStyle, bounds: Rect, y: i32, text: &str) {
    let p = style.palette;
    fb.draw_text_clipped(bounds.x, y, bounds.w, text, style.legible(p.muted, p.face), false);
}

fn properties(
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
        let y = y + i as i32 * row_h;
        line(fb, style, Rect::new(bounds.x, y, label_width, row_h), y, label);
        fb.draw_text_clipped(
            bounds.x + label_width + gap,
            y,
            bounds.w - label_width - gap,
            value,
            style.legible(style.palette.text, style.palette.face),
            false,
        );
    }
}

fn actions(
    fb: &mut Framebuffer,
    controls: &mut NativeControls<'_>,
    bounds: Rect,
    buttons: &[(&str, &str, Option<InspectorTarget>)],
) {
    let gap = compact::ACTION_GAP;
    let total_gap = gap * buttons.len().saturating_sub(1) as i32;
    let available = (bounds.w - total_gap).max(0);
    let minimum = if buttons.len() == 2 { 96 } else { 64 };
    let widths: Vec<_> = buttons
        .iter()
        .map(|(label, _, _)| (fb.text_width(label, false) + 16).max(minimum))
        .collect();
    let natural = widths.iter().sum::<i32>();
    let mut x = bounds.x;
    let mut remaining = available.min(natural);
    let mut preferred = natural;
    for ((label, key, action), width) in buttons.iter().zip(widths) {
        let button_w = remaining * width / preferred;
        remaining -= button_w;
        preferred -= width;
        let rect = Rect::new(x, bounds.y, button_w, compact::ACTION_HEIGHT);
        controls.button(
            fb,
            rect,
            label,
            key,
            ButtonRole::Normal,
            action.clone().map(HitKind::Inspector),
        );
        x += button_w + gap;
    }
}

fn draw_table(
    fb: &mut Framebuffer,
    controls: &mut NativeControls<'_>,
    bounds: Rect,
    list: &mut ListState,
    columns: &[Column],
    rows: &[Row],
    active: bool,
) {
    let style = controls.style;
    let p = style.palette;
    let row_h = fb.text_face().line_height() + 2 * compact::CELL_PAD_Y;
    let nav_h = compact::ACTION_HEIGHT;
    // Include both recessed edges and the gap before the page controls.
    let visible = ((bounds.h - nav_h - 6) / row_h - 1).max(0) as usize;
    list.refresh(rows, visible);
    let table = Rect::new(
        bounds.x,
        bounds.y,
        bounds.w,
        (4 + row_h * (1 + visible as i32)).min(bounds.h).max(0),
    );
    let header = Rect::new(table.x + 2, table.y + 2, table.w - 4, row_h);
    let focused = controls.input.focus == Some(TABLE_KEY);
    style.well(fb, table, p.field_bg);
    if !rows.is_empty() {
        controls.add(
            fb,
            table,
            TABLE_KEY,
            HitKind::Inspector(InspectorTarget::Table),
        );
    }

    let available = header.w.max(0);
    let pad = if available < 360 {
        NARROW_COL_PAD
    } else {
        COL_PAD
    };
    let mut base = Vec::new();
    for (i, column) in columns.iter().enumerate() {
        let label = fb.text_width(column.label, false);
        let content = if column.right {
            rows.iter()
                .map(|row| fb.text_width(&row.cells[i], false) + 2 * pad)
                .max()
                .unwrap_or(0)
                .min(available / 4)
        } else {
            0
        };
        base.push(
            (column.minimum - 2 * (COL_PAD - pad))
                .max(label + 2 * pad)
                .max(content),
        );
    }
    let minimum = base.iter().sum::<i32>();
    let extra = (available - minimum).max(0);
    let weight = columns
        .iter()
        .map(|column| column.weight)
        .sum::<i32>()
        .max(1);
    let mut x = header.x;
    let mut cells = Vec::with_capacity(columns.len());
    for (i, (&base, column)) in base.iter().zip(columns).enumerate() {
        let last = i + 1 == columns.len();
        let w = if last {
            header.x + available - x
        } else if minimum > available {
            base * available / minimum
        } else {
            base + extra * column.weight / weight
        };
        let cell = Rect::new(x, header.y, w, row_h);
        style.table_header(fb, cell, last);
        table_label(fb, cell, column.label, column.right, style.legible(p.text, p.face), pad);
        cells.push(cell);
        x += w;
    }

    let mut row_focused = false;
    for (i, row) in rows.iter().enumerate().skip(list.first).take(visible) {
        let y = header.y + row_h * (1 + (i - list.first) as i32);
        let r = Rect::new(header.x, y, header.w, row_h);
        let selected = list.selected.as_ref() == Some(&row.key);
        let state = controls.input.state(fb, r, TABLE_KEY, false);
        let fill = if state.pressed {
            style.checked()
        } else if selected {
            if active { style.selection() } else { p.light }
        } else if state.hovered {
            style.hover()
        } else {
            p.field_bg
        };
        fb.fill_rect(r.x, r.y, r.w, r.h, fill);
        let ink = style.legible(p.text, fill);
        for ((cell, column), value) in cells.iter().zip(columns).zip(&row.cells) {
            table_label(
                fb,
                Rect::new(cell.x, y, cell.w, row_h),
                value,
                column.right,
                ink,
                pad,
            );
        }
        if selected && focused {
            style.focus_on(fb, r, state, fill);
            row_focused = true;
        }
        controls.add(
            fb,
            r,
            TABLE_KEY,
            HitKind::Inspector(InspectorTarget::Row(row.key.clone())),
        );
    }

    if focused && !row_focused {
        style.focus_on(fb, table, ControlState { focused, ..Default::default() }, p.field_bg);
    }
    if rows.is_empty() && visible > 0 {
        let row = Rect::new(header.x, header.y + row_h, header.w, row_h);
        table_label(fb, row, "No rows", false, style.legible(p.muted, p.field_bg), pad);
    }

    let footer = Rect::new(bounds.x, table.y + table.h + 2, bounds.w, nav_h);
    let button_w = 64.min(footer.w / 4).max(0);
    let next = Rect::new(footer.x + footer.w - button_w, footer.y, button_w, footer.h);
    let previous = Rect::new(next.x - button_w - compact::ACTION_GAP, footer.y, button_w, footer.h);
    let caption = if rows.is_empty() {
        String::from("No entries")
    } else if visible == 0 {
        format!("{} entries", rows.len())
    } else {
        format!(
            "{}-{} of {}",
            list.first + 1,
            (list.first + visible).min(rows.len()),
            rows.len()
        )
    };
    line(
        fb,
        style,
        Rect::new(
            footer.x,
            footer.y,
            (previous.x - footer.x - 5).max(0),
            footer.h,
        ),
        fb.text_face().center_line(footer.y, footer.h),
        &caption,
    );
    if list.last_page() != 0 && visible != 0 {
        for (rect, name, direction, enabled) in [
            (previous, "Prev", -1, list.first != 0),
            (next, "Next", 1, list.first < list.last_page()),
        ] {
            controls.button(
                fb,
                rect,
                name,
                "@system-page",
                ButtonRole::Normal,
                enabled.then_some(HitKind::Inspector(InspectorTarget::Page(direction))),
            );
        }
    }
}

fn table_label(
    fb: &mut Framebuffer,
    cell: Rect,
    value: &str,
    right: bool,
    color: u32,
    pad: i32,
) {
    let pad = if right { pad } else { pad.min(6) };
    let width = (cell.w - 2 * pad).max(0);
    let offset = if right {
        width - fb.text_width(value, false).min(width)
    } else {
        0
    };
    fb.draw_text_clipped(
        cell.x + pad + offset,
        fb.text_face().center_line(cell.y, cell.h),
        width - offset,
        value,
        color,
        false,
    );
}

fn detail(fb: &mut Framebuffer, style: ControlStyle, bounds: Rect, label: &str, description: &str) {
    style.rule(fb, bounds.x, bounds.y, bounds.w);
    title(fb, style, bounds, bounds.y + 3, label);
    line(fb, style, bounds, bounds.y + 19, description);
}

impl Inspector {
    pub(super) fn draw_system(
        &mut self,
        fb: &mut Framebuffer,
        body: Rect,
        state: &KernelState,
        controls: &mut NativeControls<'_>,
        active: bool,
    ) {
        let style = controls.style;
        let tabs = Rect::new(body.x + 8, body.y + 6, body.w - 16, compact::TAB_HEIGHT);
        let pane = Rect::new(
            tabs.x,
            tabs.y + compact::TAB_PAGE_EXTRA,
            tabs.w,
            body.h - compact::TAB_PAGE_EXTRA - 16,
        );
        style.panel(fb, pane);
        let page = self.page;
        let rects = compact_tab_widths(tabs, &TAB_WIDTHS);
        // Keep keyboard traversal in label order, but paint the selected seam last.
        let mut states = [ControlState::default(); PAGE_LABELS.len()];
        for (i, &rect) in rects.iter().enumerate() {
            let key = format!("@system-tab-{i}");
            states[i] = controls.input.state(fb, rect, &key, false);
            controls.add(fb, rect, &key, HitKind::Inspector(InspectorTarget::Tab(i)));
        }
        for i in (0..rects.len()).filter(|&i| i != page).chain([page]) {
            let rect = rects[i];
            style.compact_tab(
                fb,
                rect,
                PAGE_LABELS[i],
                page == i,
                i + 1 == PAGE_LABELS.len(),
                states[i],
                compact::TAB_LABEL_PAD.min((rect.w / 6).max(2)),
            );
        }
        let inset = compact::TAB_PAGE_INSET;
        let content = Rect::new(
            pane.x + inset,
            pane.y + inset,
            (pane.w - 2 * inset).max(0),
            (pane.h - inset - 3).max(0),
        );
        let footer = Rect::new(
            content.x,
            content.y + content.h - compact::ACTION_HEIGHT,
            content.w,
            compact::ACTION_HEIGHT,
        );
        let previous = fb.clip();
        let Some(clip) = previous.map_or(Some(content), |clip| clip.intersect(content)) else {
            return;
        };
        fb.set_clip(Some(clip));
        match page {
            0 => self.draw_system_general(fb, content, footer, state, controls),
            1 => self.draw_system_processes(fb, content, footer, controls, active),
            2 => self.draw_system_network(fb, content, footer, controls),
            3 => self.draw_system_hardware(fb, content, footer, state, controls, active),
            4 => self.draw_system_widgets(fb, content, footer, state, controls, active),
            5 => self.draw_clock(fb, content, footer, controls),
            _ => unreachable!(),
        }
        fb.set_clip(previous);
    }

    fn draw_clock(
        &self,
        fb: &mut Framebuffer,
        r: Rect,
        footer: Rect,
        controls: &mut NativeControls<'_>,
    ) {
        let style = controls.style;
        let (clock, raw) = rtc::snapshot();
        let source = if clock.local_rtc { "local time" } else { "UTC" };
        title(fb, style, r, r.y, "Time and date");
        properties(
            fb,
            style,
            r,
            r.y + 24,
            &[
                ("Raw RTC", format!("{raw}   ({source})")),
                ("Desktop", format!("{}   {clock}", clock.local(raw))),
                (
                    "UTC for HTTPS",
                    if clock.unix_seconds(raw).is_some() {
                        clock.utc(raw).to_string()
                    } else {
                        String::from("Invalid RTC. Set the firmware clock.")
                    },
                ),
            ],
        );
        style.rule(fb, r.x, r.y + 92, r.w);
        title(fb, style, r, r.y + 104, "Desktop offset from UTC");
        use rtc::ClockEdit::{LocalRtc, Reset, Shift};
        let step = |n| clock.adjusted(n).map(|_| InspectorTarget::Clock(Shift(n)));
        actions(
            fb,
            controls,
            Rect::new(r.x, r.y + 128, r.w, compact::ACTION_HEIGHT),
            &[
                ("-1 hour", "@clock-h-minus", step(-60)),
                ("-15 min", "@clock-m-minus", step(-15)),
                ("+15 min", "@clock-m-plus", step(15)),
                ("+1 hour", "@clock-h-plus", step(60)),
            ],
        );
        line(
            fb,
            style,
            r,
            r.y + 168,
            "Match the RTC setting to your firmware. Changes last until reboot.",
        );
        actions(
            fb,
            controls,
            footer,
            &[
                (
                    "RTC is UTC",
                    "@clock-utc",
                    clock.local_rtc.then_some(InspectorTarget::Clock(LocalRtc(false))),
                ),
                (
                    "RTC is local",
                    "@clock-local",
                    (!clock.local_rtc).then_some(InspectorTarget::Clock(LocalRtc(true))),
                ),
                (
                    "Reset",
                    "@clock-reset",
                    (clock != rtc::Clock::UTC).then_some(InspectorTarget::Clock(Reset)),
                ),
            ],
        );
    }

    fn draw_system_general(
        &self,
        fb: &mut Framebuffer,
        r: Rect,
        footer: Rect,
        state: &KernelState,
        controls: &mut NativeControls<'_>,
    ) {
        let style = controls.style;
        let cpu = smp::info();
        let (used, capacity) = allocator::heap_stats_kb();
        let p = style.palette;
        let rows = [
            ("Usable memory", format!("{} MiB", allocator::total_ram_kb() / 1024)),
            ("Processors", format!("{} of {} online", cpu.online_cpus, cpu.total_cpus)),
            ("Timer", format!("{} Hz   {}", pic_pit::timer_hz(), pic_pit::timer_driver())),
            ("Audio", String::from(ac97::audio_name())),
        ];
        let column = (r.w - 20) / 2;
        let offsets = [118, 100];
        let paired = rows.iter().enumerate().all(|(i, (label, value))| {
            let offset = offsets[i % 2];
            fb.text_width(label, false) + 8 <= offset
                && offset + fb.text_width(value, true) + 8 <= column
        });
        let group = |fb: &mut Framebuffer, y, label: &str, start: i32| {
            title(fb, style, r, y, label);
            let start = start.max(fb.text_width(label, true) + 12);
            style.rule(fb, r.x + start, y + 7, r.w - start);
        };
        group(fb, r.y, "System overview", 128);
        for (i, (label, value)) in rows.iter().enumerate() {
            let (col, row, width) = if paired { (i % 2, i / 2, column) } else { (0, i, r.w) };
            let x = r.x + col as i32 * (column + 20);
            let y = r.y + 26 + row as i32 * 21;
            let offset = offsets[col];
            line(fb, style, Rect::new(x, y, offset - 8, 16), y, label);
            title(fb, style, Rect::new(x + offset, y, width - offset, 16), y, value);
        }
        let y = r.y + if paired { 78 } else { 120 };
        group(fb, y, "Kernel heap", 96);
        let percent = format!("{}% used", used * 100 / capacity.max(1));
        let width = fb.text_width(&percent, true).min(r.w);
        fb.draw_text_clipped(r.x + r.w - width, y + 23, width, &percent,
            style.legible(style.bright(), p.face), true);
        line(
            fb,
            style,
            Rect::new(r.x, y + 23, r.w - width - 8, 16),
            y + 23,
            &format!(
                "{:.2} MiB allocated / {} MiB capacity",
                used as f64 / 1024.0,
                capacity / 1024
            ),
        );
        let history = state.heap_samples();
        let graph_y = y + 47;
        let axis = 72;
        let h = (footer.y - graph_y - 30).clamp(0, 92);
        let graph = Rect::new(r.x + axis, graph_y, r.w - axis, h);
        if graph.w > 7 && graph.h >= 32 && history.len() >= 2 {
            let min = history
                .iter()
                .copied()
                .fold(f64::MAX, f64::min)
                .min(used as f64);
            let max = history
                .iter()
                .copied()
                .fold(0.0_f64, f64::max)
                .max(used as f64);
            let low = (min as i32 / 256 * 256).max(0);
            let high = ((max as i32 + 255) / 256 * 256).max(low + 256);
            let plot = style.plot_well(fb, graph);
            for (value, y) in [(high, graph.y), (low, graph.y + graph.h - 16)] {
                let label = format!("{:.2} MiB", f64::from(value) / 1024.0);
                line(fb, style, Rect::new(r.x, y, axis - 4, 16), y, &label);
            }
            let plot = Rect::new(plot.x, plot.y, plot.w - 1, plot.h - 1);
            style.plot_samples(
                fb,
                plot,
                history,
                f64::from(low),
                f64::from(high),
                style.bright(),
            );
            line(
                fb,
                style,
                graph,
                graph.y + graph.h + 4,
                "Recent samples (oldest to newest)",
            );
        } else if graph_y + 16 <= footer.y {
            line(fb, style, r, graph_y, pending_label!(style.is_compact(), "Collecting heap samples"));
        }
        actions(
            fb,
            controls,
            footer,
            &[
                (
                    "Play Chord",
                    "@system-chord",
                    Some(InspectorTarget::PlayChord),
                ),
                (
                    "Open Synth",
                    "@system-synth",
                    Some(InspectorTarget::OpenSynth),
                ),
            ],
        );
    }

    fn draw_system_processes(
        &mut self,
        fb: &mut Framebuffer,
        r: Rect,
        footer: Rect,
        controls: &mut NativeControls<'_>,
        active: bool,
    ) {
        let style = controls.style;
        let processes = task::snapshot();
        title(fb, style, r, r.y, "Processes");
        line(
            fb,
            style,
            r,
            r.y + 19,
            &format!(
                "{} context switches    {} int 0x80 calls",
                task::context_switches(),
                task::total_syscalls()
            ),
        );
        let rows: Vec<_> = processes
            .iter()
            .map(|proc| Row {
                key: proc.pid.to_string(),
                cells: vec![
                    proc.pid.to_string(),
                    proc.name.clone(),
                    format!("Ring {}", proc.ring),
                    proc.ticks.to_string(),
                    proc.syscalls.to_string(),
                ],
            })
            .collect();
        let d = footer.y - DETAIL_HEIGHT - ROW_GUTTER;
        draw_table(
            fb,
            controls,
            Rect::new(r.x, r.y + 40, r.w, d - r.y - 44),
            &mut self.processes,
            &[
                Column::count("PID", 38),
                Column::text("Name", 1, 48),
                Column::text("Ring", 0, fb.text_width("Ring 3", false) + 2 * COL_PAD + 2),
                Column::count("Ticks", 62),
                Column::count("Syscalls", 69),
            ],
            &rows,
            active,
        );
        let selected = self
            .processes
            .selected
            .as_ref()
            .and_then(|key| processes.iter().find(|proc| proc.pid.to_string() == *key));
        let details = Rect::new(r.x, d, r.w, DETAIL_HEIGHT);
        if let Some(proc) = selected {
            detail(
                fb,
                style,
                details,
                &proc.name,
                &format!("PID {}   Ring {}   {}", proc.pid, proc.ring, proc.state),
            );
        } else {
            detail(
                fb,
                style,
                details,
                "Process details",
                self.process_note
                    .as_deref()
                    .unwrap_or("Select a row to inspect the process."),
            );
        }
        actions(
            fb,
            controls,
            footer,
            &[(
                "Spawn User Task",
                "@system-spawn",
                Some(InspectorTarget::Spawn),
            )],
        );
    }

    fn draw_system_network(
        &mut self,
        fb: &mut Framebuffer,
        r: Rect,
        footer: Rect,
        controls: &mut NativeControls<'_>,
    ) {
        let style = controls.style;
        let st = net::stats();
        let connected = st.present && st.link_up;
        let wireless = net::adapter_name() == "Intel 8260";
        title(fb, style, r, r.y, if wireless { "Wi-Fi connection" } else { "Ethernet connection" });
        let state = if wireless && !connected {
            "Offline. Check F1 and reboot."
        } else if !st.present {
            i219::probe_failure().unwrap_or("Adapter unavailable")
        } else if !st.link_up {
            "Disconnected"
        } else if st.ip == [0; 4] {
            "Link up, no IPv4 address"
        } else {
            "Connected"
        };
        let address = |ip| {
            if connected && ip != [0; 4] {
                net::format_ipv4(ip)
            } else {
                String::from("Unavailable")
            }
        };
        let mac = if st.present {
            net::format_mac(st.mac)
        } else {
            String::from("Unavailable")
        };
        let ping_enabled = connected && st.ip != [0; 4] && st.gateway != [0; 4];
        if !ping_enabled {
            self.ping_note = None;
        }
        let tested_gateway = self
            .ping_note
            .filter(|(ip, gateway, _)| *ip == st.ip && *gateway == st.gateway);
        let ping = if !ping_enabled {
            String::from("Unavailable")
        } else if let Some((_, _, result)) = tested_gateway {
            result.map_or_else(|| "Timed out".into(), |ms| format!("{ms} ms"))
        } else if st.last_ping_ip == st.gateway {
            st.last_ping_ms
                .map_or_else(|| "Not tested".into(), |ms| format!("{ms} ms"))
        } else {
            "Not tested".into()
        };
        properties(
            fb,
            style,
            r,
            r.y + 22,
            &[
                ("Link", state.into()),
                ("Adapter", net::gateway_interface().into()),
                ("MAC address", mac),
                ("IPv4 address", address(st.ip)),
                ("Gateway", address(st.gateway)),
                ("Gateway ping", ping),
            ],
        );
        let y = r.y + 147;
        style.rule(fb, r.x, y, r.w);
        title(fb, style, r, y + 9, "Traffic counters");
        if st.present {
            properties(
                fb,
                style,
                r,
                y + 30,
                &[
                    ("Received", format!("{} packets", st.rx_packets)),
                    ("Transmitted", format!("{} packets", st.tx_packets)),
                    ("ARP cache", format!("{} entries", st.arp_entries)),
                ],
            );
        } else {
            line(
                fb,
                style,
                r,
                y + 30,
                "Counters unavailable without an adapter.",
            );
        }
        actions(
            fb,
            controls,
            footer,
            &[(
                "Ping Gateway",
                "@system-ping",
                ping_enabled.then_some(InspectorTarget::Ping),
            )],
        );
    }

    fn draw_system_hardware(
        &mut self,
        fb: &mut Framebuffer,
        r: Rect,
        footer: Rect,
        state: &KernelState,
        controls: &mut NativeControls<'_>,
        active: bool,
    ) {
        let style = controls.style;
        let usb = xhci::info();
        title(fb, style, r, r.y, "PCI devices");
        let bus = if usb.present {
            format!(
                "USB xHCI   {} of {} ports connected",
                usb.connected_ports, usb.max_ports
            )
        } else {
            "USB xHCI unavailable".into()
        };
        line(fb, style, r, r.y + 19, &bus);
        let devices = state.pci_devices();
        let rows: Vec<_> = devices
            .iter()
            .map(|device| Row {
                key: format!("{:02x}:{:02x}.{}", device.bus, device.slot, device.func),
                cells: vec![
                    device.class_name().into(),
                    device.vendor_name().into(),
                    format!("{:04x}:{:04x}", device.vendor_id, device.device_id),
                ],
            })
            .collect();
        let d = footer.y - DETAIL_HEIGHT - ROW_GUTTER;
        draw_table(
            fb,
            controls,
            Rect::new(r.x, r.y + 40, r.w, d - r.y - 44),
            &mut self.hardware,
            &[
                Column::text("Device", 3, 70),
                Column::text("Vendor", 2, 66),
                Column::text("PCI ID", 0, 92),
            ],
            &rows,
            active,
        );
        let details = Rect::new(r.x, d, r.w, DETAIL_HEIGHT);
        let selected = self
            .hardware
            .selected
            .as_ref()
            .and_then(|key| rows.iter().position(|row| row.key == *key));
        if let Some(i) = selected {
            let dev = &devices[i];
            let native = intel_gpu::inventory().filter(|gpu| gpu.device_id == dev.device_id);
            let description = if let Some(gpu) = native {
                let graphics = gpu.graphics.map_or_else(
                    || "unavailable".into(),
                    |ip| format!("{}.{}", ip.architecture, ip.release),
                );
                let guc = match gpu.firmware {
                    intel_gpu::FirmwareStatus::Ready(_) if gpu.staged => "staged",
                    intel_gpu::FirmwareStatus::Ready(_) => "validated",
                    intel_gpu::FirmwareStatus::Missing => "missing",
                    intel_gpu::FirmwareStatus::Invalid => "rejected",
                };
                let probe = gpu.probe_summary();
                format!("IP {graphics}   GuC {guc}   {probe}   CPU rendering")
            } else {
                format!(
                    "{}   {}   Class {:02x}:{:02x}   IRQ {}",
                    dev.vendor_name(),
                    rows[i].cells[2],
                    dev.class_code,
                    dev.subclass,
                    dev.irq_line
                )
            };
            detail(
                fb,
                style,
                details,
                &format!("{}   {}", dev.class_name(), rows[i].key),
                &description,
            );
        } else {
            detail(
                fb,
                style,
                details,
                "Device details",
                &format!("Select a device. Timer at {} Hz.", pic_pit::timer_hz()),
            );
        }
        let hz = pic_pit::timer_hz();
        actions(
            fb,
            controls,
            footer,
            &[
                (
                    "100 Hz",
                    "@system-timer-100",
                    (hz != 100).then_some(InspectorTarget::Timer(100)),
                ),
                (
                    "250 Hz",
                    "@system-timer-250",
                    (hz != 250).then_some(InspectorTarget::Timer(250)),
                ),
                (
                    "Hardware Report",
                    "@system-report",
                    Some(InspectorTarget::Report),
                ),
            ],
        );
    }

    fn draw_system_widgets(
        &mut self,
        fb: &mut Framebuffer,
        r: Rect,
        footer: Rect,
        state: &KernelState,
        controls: &mut NativeControls<'_>,
        active: bool,
    ) {
        let style = controls.style;
        let entries = state.widgets.entries();
        title(fb, style, r, r.y, "Taskbar widgets");
        let mut can_undo = false;
        if entries.is_empty() {
            self.widgets.refresh(&[], 0);
            style.rule(fb, r.x, r.y + 23, r.w);
            title(fb, style, r, r.y + 39, "No widgets installed");
            line(fb, style, r, r.y + 58, "Add Widget requests a live meter.");
            line(
                fb,
                style,
                r,
                r.y + 76,
                "Keep the preview to add it to the taskbar.",
            );
        } else {
            let rows: Vec<_> = entries
                .iter()
                .map(|widget| Row {
                    key: widget.id.clone(),
                    cells: vec![
                        widget.label().into(),
                        if widget.value == "--" {
                            "Unavailable".into()
                        } else {
                            widget.value.clone()
                        },
                        if widget.value == "--" {
                            "No reading".into()
                        } else {
                            "Installed".into()
                        },
                    ],
                })
                .collect();
            let d = footer.y - WIDGET_DETAIL_HEIGHT - ROW_GUTTER;
            draw_table(
                fb,
                controls,
                Rect::new(r.x, r.y + 23, r.w, d - r.y - 27),
                &mut self.widgets,
                &[
                    Column::text("Widget", 2, 54),
                    Column::text("Value", 3, 52),
                    Column::text("State", 0, 88),
                ],
                &rows,
                active,
            );
            let details = Rect::new(r.x, d, r.w, WIDGET_DETAIL_HEIGHT);
            if let Some(widget) = entries
                .iter()
                .find(|w| Some(&w.id) == self.widgets.selected.as_ref())
            {
                can_undo = state.widgets.undo_command(&widget.id).is_ok();
                detail(
                    fb,
                    style,
                    details,
                    widget.label(),
                    &format!("{}   Revision {}", widget.id, widget.revision),
                );
                line(
                    fb,
                    style,
                    details,
                    d + 35,
                    if widget.value == "--" {
                        "Current value unavailable"
                    } else {
                        &widget.value
                    },
                );
            } else {
                detail(
                    fb,
                    style,
                    details,
                    "Widget details",
                    "Select a widget to see its ID and revision.",
                );
            }
        }
        actions(
            fb,
            controls,
            footer,
            &[
                (
                    "Add Widget",
                    "@system-widget-add",
                    Some(InspectorTarget::AddWidget),
                ),
                (
                    "Undo Selected",
                    "@system-widget-undo",
                    can_undo.then_some(InspectorTarget::UndoWidget),
                ),
            ],
        );
    }
}

impl KuiOs {
    pub(super) fn inspector_key(
        &mut self,
        id: usize,
        target: &InspectorTarget,
        key: KeyEvent,
    ) -> bool {
        match target {
            InspectorTarget::Tab(current) if matches!(key, KeyEvent::Left | KeyEvent::Right) => {
                let n = PAGE_LABELS.len();
                let next = (current + if key == KeyEvent::Right { 1 } else { n - 1 }) % n;
                self.inspector_action(id, InspectorTarget::Tab(next));
                true
            }
            InspectorTarget::Table => self
                .shell
                .inspector
                .list()
                .is_some_and(|list| list.key(key)),
            _ => false,
        }
    }

    pub(super) fn inspector_action(&mut self, id: usize, target: InspectorTarget) {
        let inspector = &mut self.shell.inspector;
        match target {
            InspectorTarget::Tab(page) => {
                inspector.page = page;
                self.shell.wm.control_focus = Some((id, format!("@system-tab-{page}")));
            }
            InspectorTarget::Table => {}
            InspectorTarget::Row(key) => {
                if let Some(list) = inspector.list() {
                    list.selected = Some(key);
                }
                self.shell.wm.control_focus = Some((id, TABLE_KEY.into()));
            }
            InspectorTarget::Page(direction) => {
                if let Some(list) = inspector.list() {
                    list.scroll(direction);
                }
                self.shell.wm.control_focus = Some((id, TABLE_KEY.into()));
            }
            InspectorTarget::PlayChord => {
                self.state.syscall("audio.play", &Value::object_from(vec![
                    ("hz", Value::Num(523.0)), ("ms", Value::Num(220.0)), ("wave", Value::Num(3.0)),
                ]));
            }
            InspectorTarget::OpenSynth => self.send_prompt(
                "Build a clean stereo synthesizer with piano keys, waveform selector, and note duration slider"),
            InspectorTarget::Spawn => {
                let result = self.state.syscall("proc.spawn", &Value::object_from(vec![
                    ("name", Value::Str("worker".into())),
                ]));
                inspector.process_note = Some(match result {
                    Value::Num(pid) => format!("Started worker (PID {}).", pid as u32),
                    _ => "Unable to start a worker.".into(),
                });
            }
            InspectorTarget::Ping => {
                let st = net::stats();
                if st.present && st.link_up && st.ip != [0; 4] && st.gateway != [0; 4] {
                    let result = self.state.syscall("net.ping", &Value::object_from(vec![
                        ("ip", Value::Str(net::format_ipv4(st.gateway))),
                    ]));
                    let ms = match result { Value::Num(ms) => Some(ms as u32), _ => None };
                    inspector.ping_note = Some((st.ip, st.gateway, ms));
                }
            }
            InspectorTarget::Timer(rate) => {
                self.state.set_timer(rate);
            }
            InspectorTarget::Clock(change) => rtc::edit(change),
            InspectorTarget::Report => self.open_hardware_report(),
            InspectorTarget::AddWidget => self.send_prompt("widget memory"),
            InspectorTarget::UndoWidget => {
                if let Some(id) = &inspector.widgets.selected {
                    let result = self.state.widgets.undo_command(id).and_then(|command| self.state.apply_widget(command));
                    self.report_widget(result);
                }
            }
        }
    }

    fn open_hardware_report(&mut self) {
        let devices = self.state.pci_devices();
        let selected = self
            .shell
            .inspector
            .hardware
            .selected
            .as_ref()
            .and_then(|key| {
                devices
                    .iter()
                    .find(|dev| format!("{:02x}:{:02x}.{}", dev.bus, dev.slot, dev.func) == *key)
            });
        let device = selected.map_or_else(
            || "No PCI device selected".into(),
            |dev| {
                format!(
                    "{} / {} / {:04x}:{:04x} / {:02x}:{:02x}.{}",
                    dev.class_name(),
                    dev.vendor_name(),
                    dev.vendor_id,
                    dev.device_id,
                    dev.bus,
                    dev.slot,
                    dev.func
                )
            },
        );
        let cpu = smp::info();
        let usb = xhci::info();
        let usb_summary = if usb.present {
            format!(
                "USB xHCI: {} of {} ports connected",
                usb.connected_ports, usb.max_ports
            )
        } else {
            "USB xHCI unavailable".into()
        };
        let source = format!(
            "root = Window(\"Hardware Report\", 490, 244, [head, cpu, memory, pci, usb, selection])\n\
             head = Header(\"Hardware Report\", \"Local snapshot\")\n\
             cpu = TextContent({:?}, \"normal\")\n\
             memory = TextContent({:?}, \"normal\")\n\
             pci = TextContent({:?}, \"normal\")\n\
             usb = TextContent({usb_summary:?}, \"normal\")\n\
             selection = TextContent({device:?}, \"normal\")",
            format!("{} of {} processors online, {} Hz timer", cpu.online_cpus, cpu.total_cpus, pic_pit::timer_hz()),
            format!("{} MiB usable memory", allocator::total_ram_kb() / 1024),
            format!("{} PCI devices, {} drivers, {} VM modules", devices.len(), self.state.drivers.len(), self.state.modules.len()),
        );
        let rect = self.center_window(490, 244);
        self.launch("Hardware Report", &source, rect, None);
    }
}

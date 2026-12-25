use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use openui_core::eval::{ResolvedAction, UiNode, UiProp};
use openui_core::vm::{HostCall, KuiVm};
use openui_core::Value;

use crate::gfx::{lighten, Framebuffer, Rect};

use crate::drivers::pcspeaker;
use crate::gfx::font::CHAR_H;
use crate::gfx::typography::TextFace;
use crate::ui::text_edit::{paint_field, FieldView, TextEdit};
use crate::gfx::icons::{draw_icon_16, symbol_16, IconKind};
use crate::gfx::controls::{compact, compact_tab_rects, ButtonRole, ControlInput, ControlStyle};

const WINDOW_GAP: i32 = 8;

fn graph(fb: &mut Framebuffer, r: Rect, controls: ControlStyle) {
    controls.well(fb, r, if controls.is_compact() { 0x252D33 } else { 0 });
    let grid = if controls.is_compact() { 0x3F5257 } else { 0x004000 };
    for x in (r.x + 3..r.x + r.w - 2).step_by(16) {
        fb.fill_rect(x, r.y + 2, 1, r.h - 4, grid);
    }
    for y in (r.y + 3..r.y + r.h - 2).step_by(12) {
        fb.fill_rect(r.x + 2, y, r.w - 4, 1, grid);
    }
}

#[derive(Debug, Clone)]
pub enum HitKind {
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    File(crate::os::files::Target),
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    Inspector(crate::os::system_inspector::InspectorTarget),
    RunInput(FieldView),
    RunSubmit,
    RunExample(usize),
    Close,
    Pin,
    PreviewChoice(bool),
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    Review(crate::os::mutations::ReviewHit),
    ConfirmPower,
    #[cfg(all(target_arch = "x86_64", target_os = "none", feature = "lab-https"))]
    Wifi(crate::os::wifi::Action),
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    Desk(crate::os::desk::Action),
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    Wat(crate::os::wat::Action),
    RedditSearch,
    RedditPage(bool),
    RedditInput(FieldView),
    Gateway(bool),
    Action(Vec<ResolvedAction>),
    TextVar(String, FieldView),
    ToggleVar(String, bool),
    SliderVar {
        var_name: String,
        min: f64,
        max: f64,
        track_x: i32,
        track_w: i32,
    },
    TabSelect {
        tab_group: String,
        value: String,
    },
}

#[derive(Debug, Clone)]
pub struct HitTarget {
    pub key: String,
    pub rect: Rect,
    pub kind: HitKind,
}

pub struct RenderCtx<'a> {
    pub fb: &'a mut Framebuffer,
    pub controls: ControlStyle,
    pub input: ControlInput<'a>,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub hits: &'a mut Vec<HitTarget>,
    pub modules: Option<&'a mut BTreeMap<String, KuiVm>>,
    pub active_tabs: &'a BTreeMap<String, String>,
    pub ticks: u32,
    pub window_id: usize,
    pub focused_text: Option<(&'a str, &'a TextEdit)>,
}

impl RenderCtx<'_> {
    fn control_key(&self, id: &str) -> String {
        // A program can reuse the same node more than once in a window.
        format!("{}:{}", id, self.hits.len())
    }
}

struct CanvasHost<'a> {
    fb: &'a mut Framebuffer,
    ox: i32,
    oy: i32,
    w: i32,
    h: i32,
    ticks: u32,
}

impl<'a> HostCall for CanvasHost<'a> {
    fn set_pixel(&mut self, x: i32, y: i32, color: u32) {
        if x >= 0 && y >= 0 && x < self.w && y < self.h {
            self.fb.put_pixel(self.ox + x, self.oy + y, color);
        }
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: u32) {
        let rx0 = x.max(0);
        let ry0 = y.max(0);
        let rx1 = x.saturating_add(w).min(self.w);
        let ry1 = y.saturating_add(h).min(self.h);
        if rx1 > rx0 && ry1 > ry0 {
            self.fb
                .fill_rect(self.ox + rx0, self.oy + ry0, rx1 - rx0, ry1 - ry0, color);
        }
    }

    fn clear(&mut self, color: u32) {
        self.fb.fill_rect(self.ox, self.oy, self.w, self.h, color);
    }

    fn beep(&mut self, hz: u32, ms: u32) {
        pcspeaker::play_tone(hz, ms);
    }

    fn ticks(&self) -> u32 {
        self.ticks
    }
}

/// Renders an OpenUI Lang node inside `bounds`, returning total consumed height.
pub fn render_node(ctx: &mut RenderCtx<'_>, node: &UiNode, bounds: Rect) -> i32 {
    let previous = ctx.fb.clip();
    let clip = match previous {
        Some(r) => r.intersect(bounds),
        None => Some(bounds),
    };
    if clip.is_none() {
        return 0;
    }
    ctx.fb.set_clip(clip);
    let start = ctx.hits.len();
    let used = render_contents(ctx, node, bounds);
    let clip = clip.unwrap();
    let mut i = start;
    while i < ctx.hits.len() {
        if let Some(r) = clip.intersect(ctx.hits[i].rect) {
            ctx.hits[i].rect = r;
            i += 1;
        } else {
            ctx.hits.remove(i);
        }
    }
    ctx.fb.set_clip(previous);
    used
}

fn render_contents(ctx: &mut RenderCtx<'_>, node: &UiNode, bounds: Rect) -> i32 {
    let style = ctx.controls;
    let face = ctx.fb.text_face();
    let p = style.palette;
    let r = |h| Rect::new(bounds.x, bounds.y, bounds.w, h);
    if bounds.w <= 8 || bounds.h <= 4 {
        return 0;
    }

    match node.kind.as_str() {
        "Window" => {
            // Window chrome is drawn by the OS compositor; render children inside body
            let children = node.children_arg(3);
            render_vertical_children(ctx, children, bounds, WINDOW_GAP)
        }
        "Stack" | "Column" => {
            let children = node.children_arg(0);
            let dir = node.str_arg(1).unwrap_or("column");
            if dir == "row" {
                render_row_children(ctx, children, bounds, 8)
            } else {
                render_vertical_children(ctx, children, bounds, 8)
            }
        }
        "Row" => {
            let children = node.children_arg(0);
            render_row_children(ctx, children, bounds, 8)
        }
        "Card" => {
            let children = node.children_arg(0);
            let title = node.str_arg(1).unwrap_or("");
            let top_pad = if title.is_empty() { 10 } else { 18 };
            let bot_pad = 10;
            let est_h = estimate_height(node, bounds.w, face).min(bounds.h);
            style.group(ctx.fb, r(est_h), title);
            let inner = Rect::new(
                bounds.x + 10,
                bounds.y + top_pad,
                bounds.w - 20,
                (est_h - top_pad - bot_pad).max(0),
            );
            let used = render_vertical_children(ctx, children, inner, 8);
            (used + top_pad + bot_pad).max(est_h)
        }
        "GroupBox" => {
            let title = node.display_arg(0);
            let children = node.children_arg(1);
            let top_pad = 18;
            let bot_pad = 10;
            let est_h = estimate_height(node, bounds.w, face).min(bounds.h);
            style.group(ctx.fb, r(est_h), &title);
            let inner = Rect::new(
                bounds.x + 10,
                bounds.y + top_pad,
                bounds.w - 20,
                (est_h - top_pad - bot_pad).max(0),
            );
            let used = render_vertical_children(ctx, children, inner, 8);
            (used + top_pad + bot_pad).max(est_h)
        }
        "Header" | "CardHeader" => {
            let title = node.display_arg(0);
            let sub = node.display_arg(1);
            ctx.fb
                .draw_text_clipped(bounds.x, bounds.y, bounds.w, &title, p.text, true);
            let rule = if sub.is_empty() { 18 } else { 36 };
            style.rule(ctx.fb, bounds.x, bounds.y + rule, bounds.w);
            if !sub.is_empty() {
                ctx.fb.draw_text_clipped(
                    bounds.x,
                    bounds.y + 20,
                    bounds.w,
                    &sub,
                    p.muted,
                    false,
                );
                38
            } else {
                20
            }
        }
        "Text" | "TextContent" => {
            let text = node.display_arg(0);
            let size = node.str_arg(1).unwrap_or("normal");
            let (scale, color, line_h) = match size {
                "large-heavy" | "large" | "title" => (2, p.text, 20),
                "muted" | "small" => (1, p.muted, 16),
                "accent" => (1, p.accent, 16),
                _ => (1, p.text, 16),
            };
            let mut lines = wrap_text(&text, bounds.w, face, scale == 2);
            let visible = lines.len().min(6).min((bounds.h / line_h) as usize);
            if style.is_compact() && visible > 0 && visible < lines.len() {
                // The label painter reserves suffix width if this line was already full.
                lines[visible - 1].push('…');
            }
            for (i, line) in lines.iter().take(visible).enumerate() {
                ctx.fb.draw_text_clipped(
                    bounds.x, bounds.y + i as i32 * line_h, bounds.w, line, color, scale == 2,
                );
            }
            visible.max(1) as i32 * line_h
        }
        "Stat" => {
            let label = node.display_arg(0);
            let val = node.display_arg(1);
            let sub = node.display_arg(2);
            let h = 56.min(bounds.h);
            if style.is_compact() {
                style.rule(ctx.fb, bounds.x, bounds.y + h - 1, bounds.w);
            } else {
                style.well(ctx.fb, r(h), p.field_bg);
            }
            ctx.fb.draw_text_clipped(
                bounds.x + 10,
                bounds.y + 3,
                bounds.w - 20,
                &label,
                p.muted,
                false,
            );
            ctx.fb.draw_text_clipped(
                bounds.x + 10,
                bounds.y + 22,
                bounds.w - 20,
                &val,
                p.accent,
                true,
            );
            if !sub.is_empty() {
                ctx.fb.draw_text_clipped(
                    bounds.x + 10,
                    bounds.y + 37,
                    bounds.w - 20,
                    &sub,
                    p.ok,
                    false,
                );
            }
            h
        }
        "Badge" => {
            let label = node.display_arg(0);
            let variant = node.str_arg(1).unwrap_or("accent");
            let col = match variant {
                "success" | "ok" => p.ok,
                "warn" | "warning" => p.warn,
                "error" | "danger" => p.err,
                "info" if !style.is_compact() => 0x38BDF8,
                _ => p.accent,
            };
            let bw = (face.measure(&label, false) + 16).min(bounds.w);
            let bh = 20;
            style.panel(ctx.fb, Rect::new(bounds.x, bounds.y, bw, bh));
            ctx.fb.fill_circle(bounds.x + 7, bounds.y + 10, 3, col);
            ctx.fb
                .draw_text_clipped(bounds.x + 14, bounds.y + 2, bw - 16, &label, p.text, false);
            bh + 2
        }
        "Callout" => {
            let variant = node.str_arg(0).unwrap_or("info");
            let title = node.display_arg(1);
            let body = node.display_arg(2);
            let (icon, bar_col) = match variant {
                "success" | "ok" => (IconKind::Info, p.ok),
                "warn" | "warning" => (IconKind::Warning, p.warn),
                "error" | "danger" => (IconKind::Error, p.err),
                _ => (IconKind::Info, p.accent),
            };
            let text_x = bounds.x + 32;
            let text_width = bounds.w - 38;
            let lines = wrap_text(&body, text_width, face, false);
            let h = (12 + CHAR_H * (1 + lines.len() as i32)).min(bounds.h);
            if style.is_compact() {
                style.well(ctx.fb, r(h), p.light);
            } else {
                style.well(ctx.fb, r(h), p.face);
            }
            ctx.fb.fill_rect(bounds.x + 2, bounds.y + 3, 3, h - 6, bar_col);
            if style.is_compact() {
                symbol_16(ctx.fb, bounds.x + 10, bounds.y + 6, icon, bar_col);
            } else {
                draw_icon_16(ctx.fb, bounds.x + 10, bounds.y + 6, IconKind::Info);
            }
            ctx.fb
                .draw_text_clipped(text_x, bounds.y + 5, text_width, &title, p.text, true);
            for (i, line) in lines.iter().enumerate() {
                ctx.fb.draw_text_clipped(
                    text_x,
                    bounds.y + 7 + (i as i32 + 1) * CHAR_H,
                    text_width,
                    line,
                    p.muted,
                    false,
                );
            }
            h
        }
        "Divider" => {
            style.rule(ctx.fb, bounds.x, bounds.y + 3, bounds.w);
            8
        }
        "Progress" => {
            let label = node.display_arg(0);
            let val = node.num_arg(1).unwrap_or(0.0);
            let max = node.num_arg(2).unwrap_or(100.0).max(1.0);
            let pct = (val / max).clamp(0.0, 1.0);
            let pct_text = format!("{} ({}%)", label, (pct * 100.0) as i32);
            ctx.fb.draw_text_clipped(
                bounds.x,
                bounds.y,
                bounds.w,
                &pct_text,
                p.text,
                false,
            );
            let trough = Rect::new(bounds.x, bounds.y + 17, bounds.w, 13);
            style.progress(ctx.fb, trough, pct);
            32
        }
        "TextField" | "Input" => {
            // TextField(label, $value) and Input(name, placeholder, ..., ..., $value).
            let labeled = node.kind == "TextField";
            let binding = if labeled { 1 } else { 4 };
            let rect = Rect::new(bounds.x, bounds.y + if labeled { 20 } else { 0 }, bounds.w, 26);
            if labeled {
                ctx.fb.draw_text_clipped(bounds.x, bounds.y, bounds.w, &node.display_arg(0), p.text, false);
            }
            let value = node.display_arg(binding);
            let variable = node.var_name_arg(binding);
            let key = ctx.control_key(&node.id);
            let edit = ctx.focused_text
                .filter(|(name, _)| variable == Some(*name) && ctx.input.focus == Some(&key))
                .map(|(_, edit)| edit);
            let mut state = ctx.input.state(ctx.fb, rect, &key, variable.is_none());
            state.focused |= edit.is_some();
            style.field(ctx.fb, rect, state);
            let placeholder = !labeled && value.is_empty() && edit.is_none();
            let shown = if placeholder { node.display_arg(1) } else { value };
            let view = paint_field(
                ctx.fb, rect, &shown, style.ink(state.disabled || placeholder), (p.accent, p.field_bg), edit, true,
            );
            if let Some(name) = variable {
                ctx.hits.push(HitTarget { key, rect, kind: HitKind::TextVar(name.into(), view) });
            }
            if labeled { 48 } else { 30 }
        }
        "Button" => {
            let label = node.display_arg(0);
            let variant = node.str_arg(2).unwrap_or("secondary");
            let bh = 26;
            let bw = button_width(node, bounds.w, face);
            let rect = Rect::new(bounds.x, bounds.y, bw, bh);
            let actions = node.action_arg(1);
            let role = match variant {
                "primary" => ButtonRole::Primary,
                "danger" => ButtonRole::Destructive,
                _ => ButtonRole::Normal,
            };
            let key = ctx.control_key(&node.id);
            let disabled = style.is_compact() && actions.is_none_or(|a| a.is_empty());
            let state = ctx.input.state(ctx.fb, rect, &key, disabled);
            style.button(ctx.fb, rect, &label, role, state);
            if let Some(actions) = actions.filter(|a| !a.is_empty()) {
                ctx.hits.push(HitTarget {
                    key,
                    rect,
                    kind: HitKind::Action(actions.to_vec()),
                });
            }
            bh + 2
        }
        "Buttons" => {
            let children = node.children_arg(0);
            let dir = node.str_arg(1).unwrap_or("row");
            if dir == "column" {
                render_vertical_children(ctx, children, bounds, 6)
            } else {
                button_rows(children, bounds.w, face, |btn, x, y, w| {
                    render_node(ctx, btn, Rect::new(bounds.x + x, bounds.y + y, w, 30));
                })
            }
        }
        "Slider" => {
            let label = node.display_arg(0);
            let min = node.num_arg(1).unwrap_or(0.0);
            let max = node.num_arg(2).unwrap_or(100.0);
            let val = node.num_arg(3).unwrap_or(min);
            let var_name = node.var_name_arg(3).unwrap_or("").to_string();
            let pct = if max > min {
                ((val - min) / (max - min)).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let title = format!("{}: {}", label, val as i32);
            ctx.fb
                .draw_text_clipped(bounds.x, bounds.y, bounds.w, &title, p.text, false);
            let ty = bounds.y + 16;
            let tw = bounds.w.max(20);
            let groove = Rect::new(bounds.x + 4, ty + 6, tw - 8, 4);
            let knob = bounds.x + ((tw - 10) as f64 * pct) as i32;
            let compact = style.is_compact();
            let rect = Rect::new(bounds.x, ty - 6, tw, if compact { 21 } else { 20 });
            let key = ctx.control_key(&node.id);
            let state = ctx.input.state(ctx.fb, rect, &key, var_name.is_empty() || max <= min);
            style.slider(ctx.fb, groove, Rect::new(knob, ty, 10, 15), state);
            if !var_name.is_empty() && (!style.is_compact() || max > min) {
                ctx.hits.push(HitTarget {
                    key,
                    rect,
                    kind: HitKind::SliderVar {
                        var_name,
                        min,
                        max,
                        track_x: bounds.x + if compact { 5 } else { 0 },
                        track_w: tw - if compact { 10 } else { 0 },
                    },
                });
            }
            34
        }
        "Toggle" | "Switch" => {
            let label = node.display_arg(0);
            let checked = node.bool_arg(1).unwrap_or(false);
            let var_name = node.var_name_arg(1).unwrap_or("").to_string();
            let sw_w = 14;
            let sw_h = 18;
            let box_r = Rect::new(bounds.x, bounds.y + 1, 14, 14);
            let rect = Rect::new(bounds.x, bounds.y, bounds.w, sw_h);
            let key = ctx.control_key(&node.id);
            let state = ctx.input.state(ctx.fb, rect, &key, var_name.is_empty());
            style.checkbox(ctx.fb, box_r, checked, state);
            ctx.fb.draw_text_clipped(
                bounds.x + sw_w + 8,
                bounds.y,
                bounds.w - sw_w - 8,
                &label,
                style.ink(state.disabled),
                false,
            );
            if !var_name.is_empty() {
                ctx.hits.push(HitTarget {
                    key,
                    rect,
                    kind: HitKind::ToggleVar(var_name, !checked),
                });
            }
            22
        }
        "BarChart" => {
            let labels = extract_str_array(node.args.first());
            let values = extract_num_array(node.args.get(1));
            let chart_h = node.num_arg(5).unwrap_or(110.0).clamp(60.0, 180.0) as i32;
            let h = chart_h.min(bounds.h);
            graph(ctx.fb, r(h), style);
            let count = values.len().max(1);
            let max_v = values
                .iter()
                .copied()
                .fold(1.0f64, |acc, v| if v > acc { v } else { acc });
            let pad = 12;
            let inner_w = (bounds.w - pad * 2).max(1);
            let slot_w = (inner_w / count as i32).max(10);
            let bar_w = (slot_w - 8).max(6);
            let usable_h = (h - 32).max(16);
            for (i, &val) in values.iter().enumerate() {
                let bx = bounds.x + pad + (i as i32) * slot_w + 4;
                let bh = ((val / max_v).clamp(0.0, 1.0) * usable_h as f64) as i32;
                let by = bounds.y + h - 18 - bh;
                let col = match (style.is_compact(), i % 2) {
                    (true, 0) => 0xA1BACA,
                    (true, _) => 0x82B3A9,
                    (false, 0) => 0x00FF00,
                    (false, _) => 0x00FFFF,
                };
                ctx.fb.fill_rect(bx, by, bar_w, bh.max(2), col);
                if let Some(lbl) = labels.get(i) {
                    ctx.fb
                        .draw_text_clipped(bx, bounds.y + h - 18, slot_w, lbl, 0xc0c0c0, false);
                }
            }
            h + 4
        }
        "Sparkline" => {
            let values = extract_num_array(node.args.first());
            let h = 54.min(bounds.h);
            graph(ctx.fb, r(h), style);
            if values.len() >= 2 {
                let min_v = values.iter().copied().fold(f64::MAX, f64::min);
                let max_v = values.iter().copied().fold(f64::MIN, f64::max);
                let pad = 8;
                let ih = (h - pad * 2).max(1);
                let plot = Rect::new(bounds.x + pad, bounds.y + h - pad - ih,
                    (bounds.w - pad * 2).max(1), ih);
                style.plot_samples(ctx.fb, plot, &values, min_v, max_v,
                    if style.is_compact() { 0x82B3A9 } else { 0x00FF00 });
            }
            h + 4
        }
        "Table" => {
            let cols = node.children_arg(0);
            if cols.is_empty() {
                if !style.is_compact() {
                    return 0;
                }
                let h = table_row_height(face);
                if bounds.h >= h {
                    ctx.fb.draw_text_clipped(bounds.x + 8, face.center_line(bounds.y, h),
                        bounds.w - 16, "No rows", p.muted, false);
                }
                return h + 4;
            }
            let num_cols = cols.len() as i32;
            let inset = if style.is_compact() { 1 } else { 2 };
            let col_w = ((bounds.w - 2 * inset) / num_cols).max(1);
            let mut max_rows = 0usize;
            let mut col_data: Vec<(String, Vec<String>)> = Vec::new();
            for col in cols {
                let header = col.display_arg(0);
                let rows = extract_str_array(col.args.get(1));
                max_rows = max_rows.max(rows.len());
                col_data.push((header, rows));
            }
            let row_h = table_row_height(face);
            let total_h = table_height(max_rows, face).min(bounds.h);
            let (shown_rows, overflow) = if style.is_compact() {
                compact::table_rows(max_rows, total_h, row_h)
            } else {
                (max_rows.min(5), false)
            };
            style.well(ctx.fb, r(total_h), p.field_bg);
            for (ci, (hdr, _)) in col_data.iter().enumerate() {
                let x = bounds.x + inset + ci as i32 * col_w;
                let last = ci + 1 == col_data.len();
                let width = if last && style.is_compact() {
                    (bounds.x + bounds.w - inset - x).max(0)
                } else {
                    col_w
                };
                let header_h = compact::TABLE_HEADER_END - inset;
                style.table_header(ctx.fb, Rect::new(x, bounds.y + inset, width, header_h), last);
                let text_y = if style.is_compact() {
                    face.center_line(bounds.y + inset, header_h)
                } else {
                    bounds.y + 4
                };
                ctx.fb.draw_text_clipped(
                    bounds.x + 8 + (ci as i32) * col_w, text_y,
                    col_w - 10,
                    hdr,
                    if style.is_compact() { p.text } else { p.accent },
                    false,
                );
            }
            let rows_y = bounds.y + if style.is_compact() { compact::TABLE_ROWS_Y } else { 24 };
            for ri in 0..shown_rows {
                let ry = rows_y + (ri as i32) * row_h;
                if ry + row_h > bounds.y + total_h {
                    break;
                }
                if ri % 2 == 1 {
                    ctx.fb.fill_rect(
                        bounds.x + 1,
                        if style.is_compact() { ry } else { ry - 2 },
                        bounds.w - 2,
                        row_h,
                        lighten(p.field_bg, -8),
                    );
                }
                let text_y = if style.is_compact() { face.center_line(ry, row_h) } else { ry + 2 };
                for (ci, (_, rows)) in col_data.iter().enumerate() {
                    if let Some(cell) = rows.get(ri) {
                        ctx.fb.draw_text_clipped(
                            bounds.x + 8 + (ci as i32) * col_w,
                            text_y,
                            col_w - 10,
                            cell,
                            p.text,
                            false,
                        );
                    }
                }
            }
            if style.is_compact() && max_rows == 0
                && rows_y + row_h + compact::TABLE_BOTTOM_PAD <= bounds.y + total_h
            {
                ctx.fb.draw_text_clipped(bounds.x + 8, face.center_line(rows_y, row_h),
                    bounds.w - 16, "No rows", p.muted, false);
            }
            if overflow {
                let y = rows_y + shown_rows as i32 * row_h;
                let count = max_rows - shown_rows;
                let more = format!("{count} more row{}", if count == 1 { "" } else { "s" });
                ctx.fb.draw_text_clipped(bounds.x + 8, face.center_line(y, row_h),
                    bounds.w - 16, &more, p.muted, false);
            }
            total_h + 4
        }
        "Tabs" => {
            let items = node.children_arg(0);
            if items.is_empty() {
                return 0;
            }
            let group_key = format!("w{}_{}", ctx.window_id, node.id);
            let labels: Vec<_> = items.iter().map(|item| (item.display_arg(0), item.display_arg(1))).collect();
            let selected_index = ctx.active_tabs.get(&group_key)
                .and_then(|value| labels.iter().position(|(val, _)| val == value))
                .unwrap_or(0);
            let active_item = &items[selected_index];
            let offset = if style.is_compact() { compact::TAB_HEIGHT } else { 22 };
            let page_y = bounds.y + offset;
            let page_width = bounds.w - 2 * compact::TAB_PAGE_INSET;
            let content_est = match active_item.args.get(2) {
                Some(UiProp::Node(child)) => estimate_height(child, page_width, face),
                _ => column_height(active_item.children_arg(2), page_width, 8, face),
            };
            let natural_h = content_est + compact::TAB_PAGE_EXTRA;
            let page_h = if style.is_compact() {
                natural_h.max(40).min((bounds.h - offset).max(0))
            } else {
                natural_h.min(bounds.h - offset).max(40)
            };
            style.panel(ctx.fb, Rect::new(bounds.x, page_y, bounds.w, page_h));
            let rects = if style.is_compact() {
                compact_tab_rects(bounds, face, labels.iter().map(|(_, label)| label.as_str()),
                    compact::TAB_LABEL_PAD, compact::TAB_MIN_WIDTH)
            } else {
                let mut x = bounds.x + 2;
                labels.iter().enumerate().map(|(i, (_, label))| {
                    let w = (face.measure(label, true) + 22).max(68);
                    let offset = if i == selected_index { 0 } else { 2 };
                    let rect = Rect::new(x, bounds.y + offset, w, 24 - offset);
                    x += w + 2;
                    rect
                }).collect()
            };
            let last_index = rects.iter().rposition(|rect| rect.w > 0);
            for (i, ((val, label), r)) in labels.into_iter().zip(rects).enumerate() {
                if r.w <= 0 {
                    continue;
                }
                let is_active = i == selected_index;
                let key = ctx.control_key(&format!("{}:{}", group_key, val));
                let state = ctx.input.state(ctx.fb, r, &key, false);
                if style.is_compact() {
                    style.compact_tab(ctx.fb, r, &label, is_active, last_index == Some(i), state,
                        compact::TAB_LABEL_PAD);
                } else {
                    style.classic_tab(ctx.fb, r, page_y, &label, is_active);
                }
                ctx.hits.push(HitTarget {
                    key,
                    rect: r,
                    kind: HitKind::TabSelect {
                        tab_group: group_key.clone(),
                        value: val,
                    },
                });
            }
            let content_bounds = Rect::new(
                bounds.x + compact::TAB_PAGE_INSET,
                page_y + compact::TAB_PAGE_INSET,
                page_width.max(0),
                (page_h - 18).max(0),
            );
            if let Some(UiProp::Node(child)) = active_item.args.get(2) {
                render_node(ctx, child, content_bounds);
            } else {
                render_vertical_children(ctx, active_item.children_arg(2), content_bounds, 8);
            }
            offset + page_h
        }
        "Canvas" => {
            let mod_name = node.display_arg(0);
            let cw = node
                .num_arg(1)
                .unwrap_or(bounds.w as f64)
                .max(1.0)
                .min(bounds.w as f64) as i32;
            let ch = node
                .num_arg(2)
                .unwrap_or(160.0)
                .max(1.0)
                .min(bounds.h.min(260) as f64) as i32;
            let param = node.num_arg(3).unwrap_or(1.0) as i32;
            let cx = bounds.x + ((bounds.w - cw) / 2).max(0);
            let cy = bounds.y;
            ctx.fb.fill_rect(cx, cy, cw, ch, 0x05070B);
            if ctx.modules.is_none() {
                ctx.fb.draw_text_clipped(cx + 10, cy + ch / 2 - 4, cw - 20, "Canvas paused", p.muted, false);
            } else if let Some(vm) = ctx.modules.as_deref_mut().and_then(|modules| modules.get_mut(&mod_name)) {
                let mut host = CanvasHost {
                    fb: ctx.fb,
                    ox: cx,
                    oy: cy,
                    w: cw,
                    h: ch,
                    ticks: ctx.ticks,
                };
                let _ = vm.run(
                    &[
                        ("w", cw),
                        ("h", ch),
                        ("t", ctx.ticks as i32),
                        ("p", param),
                        ("mx", (ctx.mouse_x - cx).clamp(0, cw)),
                        ("my", (ctx.mouse_y - cy).clamp(0, ch)),
                    ],
                    &mut host,
                    120_000,
                );
            } else {
                ctx.fb.draw_text_clipped(
                    cx + 10,
                    cy + ch / 2 - 4,
                    cw - 20,
                    &format!("Waiting for Ring-0 module '{}'{}", mod_name,
                        if style.is_compact() { "…" } else { "..." }),
                    p.muted,
                    false,
                );
            }
            ctx.fb.stroke_rect(cx, cy, cw, ch, p.shadow);
            if !style.is_compact() {
                ctx.fb.fill_rect(cx, cy + ch - 1, cw, 1, p.highlight);
                ctx.fb.fill_rect(cx + cw - 1, cy, 1, ch, p.highlight);
            }
            ch + 6
        }
        "LogView" => {
            let lines = extract_str_array(node.args.first());
            let levels = extract_str_array(node.args.get(2));
            let header = node.str_arg(1);
            let header_height = if header.is_some() { CHAR_H + 4 } else { 0 };
            let h = (lines.len().clamp(3, 10) as i32 * CHAR_H + header_height + 14).min(bounds.h);
            style.well(ctx.fb, r(h), if style.is_compact() { 0x252D33 } else { 0 });
            if let Some(header) = header {
                ctx.fb.draw_mono_text_clipped(
                    bounds.x + 8, bounds.y + 7, bounds.w - 16, header, 0xC0C0C0, false,
                );
            }
            for (i, line) in lines.iter().take(10).enumerate() {
                let color = match levels.get(i).map(String::as_str) {
                    Some("fault") => 0xFF827A,
                    Some("recovery") => 0x65D8CE,
                    Some("restart") => 0xF5CB80,
                    _ if style.is_compact() => 0xDAE3E7,
                    _ => 0x00FF00,
                };
                ctx.fb.draw_mono_text_clipped(
                    bounds.x + 8,
                    bounds.y + 7 + header_height + i as i32 * CHAR_H,
                    bounds.w - 16,
                    line,
                    color,
                    false,
                );
            }
            h + 4
        }
        "Form" => {
            // Form(name, buttons, fields?)
            let mut cy = bounds.y;
            let fields = node.children_arg(2);
            cy += render_vertical_children(
                ctx,
                fields,
                Rect::new(bounds.x, cy, bounds.w, bounds.h),
                8,
            ) + 6;
            if let Some(UiProp::Node(btns)) = node.args.get(1) {
                cy += render_node(
                    ctx,
                    btns,
                    Rect::new(bounds.x, cy, bounds.w, (bounds.y + bounds.h - cy).max(0)),
                );
            }
            cy - bounds.y
        }
        "FormControl" => {
            let label = node.display_arg(0);
            ctx.fb
                .draw_text_clipped(bounds.x, bounds.y, bounds.w, &label, p.muted, false);
            let mut used = 16;
            if let Some(UiProp::Node(input)) = node.args.get(1) {
                used += render_node(
                    ctx,
                    input,
                    Rect::new(bounds.x, bounds.y + 16, bounds.w, (bounds.h - 16).max(0)),
                );
            }
            used
        }
        _ => {
            // Generic fallback: render any child nodes cleanly
            let mut cy = bounds.y;
            for arg in &node.args {
                match arg {
                    UiProp::Node(child) => {
                        let rem = (bounds.y + bounds.h - cy).max(0);
                        cy += render_node(ctx, child, Rect::new(bounds.x, cy, bounds.w, rem)) + 6;
                    }
                    UiProp::Nodes(children) => {
                        let rem = (bounds.y + bounds.h - cy).max(0);
                        cy += render_vertical_children(
                            ctx,
                            children,
                            Rect::new(bounds.x, cy, bounds.w, rem),
                            6,
                        ) + 6;
                    }
                    _ => {}
                }
            }
            (cy - bounds.y).max(0)
        }
    }
}

fn render_vertical_children(
    ctx: &mut RenderCtx<'_>,
    children: &[UiNode],
    bounds: Rect,
    gap: i32,
) -> i32 {
    let mut cy = bounds.y;
    for child in children {
        let rem = bounds.y + bounds.h - cy;
        if rem <= 4 {
            break;
        }
        let h = render_node(ctx, child, Rect::new(bounds.x, cy, bounds.w, rem));
        if h > 0 {
            cy += h + gap;
        }
    }
    (cy - bounds.y - gap).max(0)
}

fn render_row_children(
    ctx: &mut RenderCtx<'_>,
    children: &[UiNode],
    bounds: Rect,
    gap: i32,
) -> i32 {
    if children.is_empty() {
        return 0;
    }
    let n = children.len() as i32;
    let cell_w = ((bounds.w - gap * (n - 1)) / n).max(32);
    let mut max_h = 0;
    for (i, child) in children.iter().enumerate() {
        let cx = bounds.x + (i as i32) * (cell_w + gap);
        let h = render_node(ctx, child, Rect::new(cx, bounds.y, cell_w, bounds.h));
        max_h = max_h.max(h);
    }
    max_h
}

fn button_width(node: &UiNode, width: i32, face: TextFace) -> i32 {
    let bold = matches!(node.str_arg(2), Some("primary" | "danger"));
    (face.measure(&node.display_arg(0), bold) + 22)
        .max(68)
        .min(width)
}

fn button_rows(
    children: &[UiNode],
    width: i32,
    face: TextFace,
    mut visit: impl FnMut(&UiNode, i32, i32, i32),
) -> i32 {
    let (mut x, mut y) = (0, 0);
    for btn in children {
        let w = button_width(btn, width, face);
        if x > 0 && x + w > width {
            x = 0;
            y += 32;
        }
        visit(btn, x, y, w);
        x += w + 8;
    }
    if children.is_empty() {
        0
    } else {
        y + 28
    }
}

fn column_height(children: &[UiNode], width: i32, gap: i32, face: TextFace) -> i32 {
    children
        .iter()
        .map(|n| estimate_height(n, width, face))
        .filter(|h| *h > 0)
        .reduce(|a, b| a + gap + b)
        .unwrap_or(0)
}

fn row_height(children: &[UiNode], width: i32, face: TextFace) -> i32 {
    let count = children.len().max(1) as i32;
    let cell = ((width - 8 * (count - 1)) / count).max(32);
    children
        .iter()
        .map(|n| estimate_height(n, cell, face))
        .max()
        .unwrap_or(0)
}

fn array_len(prop: Option<&UiProp>) -> usize {
    if let Some(UiProp::Val(Value::Array(items))) = prop {
        items.len()
    } else {
        0
    }
}

fn table_row_height(face: TextFace) -> i32 {
    if face == TextFace::Compact {
        face.line_height() + 2 * compact::CELL_PAD_Y
    } else {
        18
    }
}

fn table_height(rows: usize, face: TextFace) -> i32 {
    let frame = if face == TextFace::Compact {
        compact::TABLE_ROWS_Y + compact::TABLE_BOTTOM_PAD
    } else {
        28
    };
    let lines = if face == TextFace::Compact { rows.clamp(1, 6) } else { rows.min(5) };
    frame + lines as i32 * table_row_height(face)
}

/// Natural client height at the actual layout width, without running a canvas or dispatching actions.
pub fn estimate_height(node: &UiNode, width: i32, face: TextFace) -> i32 {
    let children = node.children_arg(0);
    match node.kind.as_str() {
        "Window" => column_height(node.children_arg(3), width, WINDOW_GAP, face),
        "Card" => {
            let pad = if node.str_arg(1).unwrap_or("").is_empty() {
                20
            } else {
                28
            };
            pad + column_height(children, width - 20, 8, face)
        }
        "GroupBox" => 28 + column_height(node.children_arg(1), width - 20, 8, face),
        "Stack" | "Column" if node.str_arg(1) != Some("row") => column_height(children, width, 8, face),
        "Row" | "Stack" | "Column" => row_height(children, width, face),
        "Header" | "CardHeader" => {
            if node.display_arg(1).is_empty() {
                20
            } else {
                38
            }
        }
        "Text" | "TextContent" => {
            let large = matches!(node.str_arg(1), Some("large-heavy" | "large" | "title"));
            let lines = wrap_text(&node.display_arg(0), width, face, large);
            lines.len().min(6) as i32 * if large { 20 } else { CHAR_H }
        }
        "Stat" => 56,
        "TextField" => 48,
        "Badge" => 22,
        "Callout" => {
            12 + CHAR_H
                * (1 + wrap_text(
                    &node.display_arg(2),
                    width - 38,
                    face,
                    false,
                )
                .len() as i32)
        }
        "Divider" => 8,
        "Progress" => 32,
        "Button" => 28,
        "Input" => 30,
        "Buttons" if node.str_arg(1) == Some("column") => column_height(children, width, 6, face),
        "Buttons" => button_rows(children, width, face, |_, _, _, _| {}),
        "Slider" => 34,
        "Toggle" | "Switch" => 22,
        "BarChart" => node.num_arg(5).unwrap_or(110.0).clamp(60.0, 180.0) as i32 + 4,
        "Sparkline" => 58,
        "Table" if children.is_empty() && face == TextFace::Compact => table_row_height(face) + 4,
        "Table" => children
            .iter()
            .map(|col| array_len(col.args.get(1)))
            .max()
            .map_or(0, |rows| table_height(rows, face) + 4),
        "Canvas" => node.num_arg(2).unwrap_or(160.0).clamp(1.0, 260.0) as i32 + 6,
        "LogView" => {
            let header_height = if node.str_arg(1).is_some() { CHAR_H + 4 } else { 0 };
            array_len(node.args.first()).clamp(3, 10) as i32 * CHAR_H + header_height + 18
        }
        "Tabs" => children
            .iter()
            .map(|item| match item.args.get(2) {
                Some(UiProp::Node(child)) => estimate_height(child, width - 2 * compact::TAB_PAGE_INSET, face),
                _ => column_height(item.children_arg(2), width - 2 * compact::TAB_PAGE_INSET, 8, face),
            })
            .max()
            .map_or(0, |h| {
                let bar = if face == TextFace::Compact { compact::TAB_HEIGHT } else { 22 };
                bar + compact::TAB_PAGE_EXTRA + h
            }),
        "FormControl" => {
            16 + match node.args.get(1) {
                Some(UiProp::Node(input)) => estimate_height(input, width, face),
                _ => 0,
            }
        }
        "Form" => {
            column_height(node.children_arg(2), width, 8, face)
                + 6
                + match node.args.get(1) {
                    Some(UiProp::Node(buttons)) => estimate_height(buttons, width, face),
                    _ => 0,
                }
        }
        _ => node
            .args
            .iter()
            .map(|arg| match arg {
                UiProp::Node(child) => estimate_height(child, width, face) + 6,
                UiProp::Nodes(items) => column_height(items, width, 6, face) + 6,
                _ => 0,
            })
            .sum(),
    }
}

fn extract_str_array(prop: Option<&UiProp>) -> Vec<String> {
    match prop {
        Some(UiProp::Val(Value::Array(items))) => {
            items.iter().map(|v| v.to_display_string()).collect()
        }
        _ => Vec::new(),
    }
}

fn extract_num_array(prop: Option<&UiProp>) -> Vec<f64> {
    match prop {
        Some(UiProp::Val(Value::Array(items))) => items.iter().map(|v| v.as_f64()).collect(),
        _ => Vec::new(),
    }
}

fn wrap_text(text: &str, width: i32, face: TextFace, bold: bool) -> Vec<String> {
    let mut lines = Vec::new();
    let space = face.advance(' ', bold);
    let width = width.max(space);
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut columns = 0;
        for word in paragraph.split_whitespace() {
            if columns > 0 {
                if columns + space + face.measure(word, bold) > width {
                    lines.push(core::mem::take(&mut line));
                    columns = 0;
                } else {
                    line.push(' ');
                    columns += space;
                }
            }
            for ch in word.chars() {
                let advance = face.advance(ch, bold);
                if columns > 0 && columns + advance > width {
                    lines.push(core::mem::take(&mut line));
                    columns = 0;
                }
                line.push(ch);
                columns += advance;
            }
        }
        lines.push(line);
    }
    lines
}

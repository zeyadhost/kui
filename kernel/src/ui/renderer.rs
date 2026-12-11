use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use openui_core::eval::{ResolvedAction, UiNode, UiProp};
use openui_core::vm::{HostCall, KuiVm};
use openui_core::Value;

use crate::gfx::{lighten, Framebuffer, Rect};

use crate::drivers::pcspeaker;
use crate::gfx::font::{CHAR_H, CHAR_W};
use crate::gfx::icons::{draw_icon_16, IconKind};
use crate::gfx::win95::{
    draw_bevel_raised, draw_bevel_sunken, draw_bevel_thin_sunken, draw_button, draw_groupbox,
    Win95Palette,
};
const WINDOW_GAP: i32 = 8;

fn graph(fb: &mut Framebuffer, r: Rect, p: &Win95Palette) {
    draw_bevel_sunken(fb, r, p);
    fb.fill_rect(r.x + 2, r.y + 2, r.w - 4, r.h - 4, 0);
    for x in (r.x + 3..r.x + r.w - 2).step_by(16) {
        fb.fill_rect(x, r.y + 2, 1, r.h - 4, 0x004000);
    }
    for y in (r.y + 3..r.y + r.h - 2).step_by(12) {
        fb.fill_rect(r.x + 2, y, r.w - 4, 1, 0x004000);
    }
}

#[derive(Debug, Clone)]
pub enum HitKind {
    Action(Vec<ResolvedAction>),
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
    pub rect: Rect,
    pub kind: HitKind,
}

pub struct RenderCtx<'a> {
    pub fb: &'a mut Framebuffer,
    pub theme: Win95Palette,
    pub pressed: Option<(i32, i32)>,
    pub mouse_x: i32,
    pub mouse_y: i32,
    pub hits: &'a mut Vec<HitTarget>,
    pub modules: &'a mut BTreeMap<String, KuiVm>,
    pub active_tabs: &'a BTreeMap<String, String>,
    pub ticks: u32,
    pub window_id: usize,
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
    let p = ctx.theme;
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
            let est_h = estimate_height(node, bounds.w).min(bounds.h);
            draw_groupbox(ctx.fb, r(est_h), title, &p);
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
            let est_h = estimate_height(node, bounds.w).min(bounds.h);
            draw_groupbox(ctx.fb, r(est_h), &title, &p);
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
                .draw_text_clipped(bounds.x, bounds.y, bounds.w, &title, ctx.theme.text, true);
            let rule = if sub.is_empty() { 18 } else { 36 };
            ctx.fb
                .fill_rect(bounds.x, bounds.y + rule, bounds.w, 1, p.shadow);
            ctx.fb
                .fill_rect(bounds.x, bounds.y + rule + 1, bounds.w, 1, p.highlight);
            if !sub.is_empty() {
                ctx.fb.draw_text_clipped(
                    bounds.x,
                    bounds.y + 20,
                    bounds.w,
                    &sub,
                    ctx.theme.muted,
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
                "large-heavy" | "large" | "title" => (2, ctx.theme.text, 20),
                "muted" | "small" => (1, ctx.theme.muted, 16),
                "accent" => (1, ctx.theme.accent, 16),
                _ => (1, ctx.theme.text, 16),
            };
            let max_chars = (bounds.w / CHAR_W).max(1) as usize;
            let mut cy = bounds.y;
            for line in wrap_text(&text, max_chars).into_iter().take(6) {
                if cy + line_h > bounds.y + bounds.h {
                    break;
                }
                ctx.fb
                    .draw_text_clipped(bounds.x, cy, bounds.w, &line, color, scale == 2);
                cy += line_h;
            }
            (cy - bounds.y).max(line_h)
        }
        "Stat" => {
            let label = node.display_arg(0);
            let val = node.display_arg(1);
            let sub = node.display_arg(2);
            let h = 56.min(bounds.h);
            draw_bevel_sunken(ctx.fb, r(h), &p);
            ctx.fb
                .fill_rect(bounds.x + 2, bounds.y + 2, bounds.w - 4, h - 4, p.field_bg);
            ctx.fb.draw_text_clipped(
                bounds.x + 10,
                bounds.y + 3,
                bounds.w - 20,
                &label,
                ctx.theme.muted,
                false,
            );
            ctx.fb.draw_text_clipped(
                bounds.x + 10,
                bounds.y + 22,
                bounds.w - 20,
                &val,
                ctx.theme.accent,
                true,
            );
            if !sub.is_empty() {
                ctx.fb.draw_text_clipped(
                    bounds.x + 10,
                    bounds.y + 37,
                    bounds.w - 20,
                    &sub,
                    ctx.theme.ok,
                    false,
                );
            }
            h
        }
        "Badge" => {
            let label = node.display_arg(0);
            let variant = node.str_arg(1).unwrap_or("accent");
            let col = match variant {
                "success" | "ok" => ctx.theme.ok,
                "warn" | "warning" => ctx.theme.warn,
                "error" | "danger" => ctx.theme.err,
                "info" => 0x38BDF8,
                _ => ctx.theme.accent,
            };
            let bw = ((label.len() as i32) * 8 + 16).min(bounds.w);
            let bh = 20;
            draw_bevel_raised(ctx.fb, Rect::new(bounds.x, bounds.y, bw, bh), &p);
            ctx.fb.fill_circle(bounds.x + 7, bounds.y + 10, 3, col);
            ctx.fb
                .draw_text_clipped(bounds.x + 14, bounds.y + 2, bw - 16, &label, p.text, false);
            bh + 2
        }
        "Callout" => {
            let variant = node.str_arg(0).unwrap_or("info");
            let title = node.display_arg(1);
            let body = node.display_arg(2);
            let bar_col = match variant {
                "success" | "ok" => ctx.theme.ok,
                "warn" | "warning" => ctx.theme.warn,
                "error" | "danger" => ctx.theme.err,
                _ => ctx.theme.accent,
            };
            let text_x = bounds.x + 32;
            let text_width = bounds.w - 38;
            let lines = wrap_text(&body, (text_width / CHAR_W).max(1) as usize);
            let h = (12 + CHAR_H * (1 + lines.len() as i32)).min(bounds.h);
            draw_bevel_sunken(ctx.fb, r(h), &p);
            ctx.fb
                .fill_rect(bounds.x + 2, bounds.y + 3, 3, h - 6, bar_col);
            draw_icon_16(ctx.fb, bounds.x + 10, bounds.y + 6, IconKind::Info);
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
            ctx.fb
                .fill_rect(bounds.x, bounds.y + 3, bounds.w, 1, p.shadow);
            ctx.fb
                .fill_rect(bounds.x, bounds.y + 4, bounds.w, 1, p.highlight);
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
                ctx.theme.text,
                false,
            );
            let trough = Rect::new(bounds.x, bounds.y + 17, bounds.w, 13);
            draw_bevel_sunken(ctx.fb, trough, &p);
            let fill = ((bounds.w - 4) as f64 * pct) as i32;
            for x in (0..fill).step_by(10) {
                ctx.fb.fill_rect(
                    bounds.x + 2 + x,
                    trough.y + 2,
                    (fill - x).min(8),
                    9,
                    p.accent,
                );
            }
            32
        }
        "Button" => {
            let label = node.display_arg(0);
            let variant = node.str_arg(2).unwrap_or("secondary");
            let bh = 26;
            let bw = button_width(&label, bounds.w);
            let rect = Rect::new(bounds.x, bounds.y, bw, bh);
            let hovered = rect.contains(ctx.mouse_x, ctx.mouse_y);
            draw_button(
                ctx.fb,
                rect,
                &label,
                &p,
                hovered && ctx.pressed.map_or(false, |(x, y)| rect.contains(x, y)),
                variant == "primary",
                false,
            );
            if let Some(actions) = node.action_arg(1) {
                ctx.hits.push(HitTarget {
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
                button_rows(children, bounds.w, |btn, x, y, w| {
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
                .draw_text_clipped(bounds.x, bounds.y, bounds.w, &title, ctx.theme.text, false);
            let ty = bounds.y + 16;
            let tw = bounds.w.max(20);
            let groove = Rect::new(bounds.x + 4, ty + 6, tw - 8, 4);
            draw_bevel_thin_sunken(ctx.fb, groove, &p);
            for i in 0..=10 {
                ctx.fb
                    .fill_rect(groove.x + i * (groove.w - 1) / 10, ty + 14, 1, 3, p.shadow);
            }
            let knob = bounds.x + ((tw - 10) as f64 * pct) as i32;
            draw_bevel_raised(ctx.fb, Rect::new(knob, ty, 10, 15), &p);
            if !var_name.is_empty() {
                ctx.hits.push(HitTarget {
                    rect: Rect::new(bounds.x, ty - 6, tw, 20),
                    kind: HitKind::SliderVar {
                        var_name,
                        min,
                        max,
                        track_x: bounds.x,
                        track_w: tw,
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
            draw_bevel_sunken(ctx.fb, box_r, &p);
            ctx.fb
                .fill_rect(box_r.x + 2, box_r.y + 2, 10, 10, p.field_bg);
            if checked {
                for dy in 0..2 {
                    ctx.fb.draw_line(
                        box_r.x + 3,
                        box_r.y + 6 + dy,
                        box_r.x + 6,
                        box_r.y + 9 + dy,
                        p.text,
                    );
                    ctx.fb.draw_line(
                        box_r.x + 6,
                        box_r.y + 9 + dy,
                        box_r.x + 11,
                        box_r.y + 4 + dy,
                        p.text,
                    );
                }
            }
            ctx.fb.draw_text_clipped(
                bounds.x + sw_w + 8,
                bounds.y,
                bounds.w - sw_w - 8,
                &label,
                ctx.theme.text,
                false,
            );
            if !var_name.is_empty() {
                ctx.hits.push(HitTarget {
                    rect: Rect::new(bounds.x, bounds.y, bounds.w, sw_h),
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
            graph(ctx.fb, r(h), &p);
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
                let col = if i % 2 == 0 { 0x00FF00 } else { 0x00FFFF };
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
            graph(ctx.fb, r(h), &p);
            if values.len() >= 2 {
                let min_v = values.iter().copied().fold(f64::MAX, f64::min);
                let max_v = values.iter().copied().fold(f64::MIN, f64::max);
                let span = (max_v - min_v).max(1.0);
                let pad = 8;
                let iw = (bounds.w - pad * 2).max(1);
                let ih = (h - pad * 2).max(1);
                for i in 0..values.len() - 1 {
                    let x0 = bounds.x + pad + (i as i32) * iw / ((values.len() - 1) as i32);
                    let x1 = bounds.x + pad + ((i + 1) as i32) * iw / ((values.len() - 1) as i32);
                    let y0 = bounds.y + h - pad - (((values[i] - min_v) / span) * ih as f64) as i32;
                    let y1 =
                        bounds.y + h - pad - (((values[i + 1] - min_v) / span) * ih as f64) as i32;
                    ctx.fb.draw_line(x0, y0, x1, y1, 0x00FF00);
                }
            }
            h + 4
        }
        "Table" => {
            let cols = node.children_arg(0);
            if cols.is_empty() {
                return 0;
            }
            let num_cols = cols.len() as i32;
            let col_w = ((bounds.w - 4) / num_cols).max(1);
            let mut max_rows = 0usize;
            let mut col_data: Vec<(String, Vec<String>)> = Vec::new();
            for col in cols {
                let header = col.display_arg(0);
                let rows = extract_str_array(col.args.get(1));
                max_rows = max_rows.max(rows.len());
                col_data.push((header, rows));
            }
            let shown_rows = max_rows.min(5);
            let row_h = 18;
            let total_h = (22 + (shown_rows as i32) * row_h + 6).min(bounds.h);
            draw_bevel_sunken(ctx.fb, r(total_h), &p);
            ctx.fb.fill_rect(
                bounds.x + 2,
                bounds.y + 2,
                bounds.w - 4,
                total_h - 4,
                p.field_bg,
            );
            for (ci, (hdr, _)) in col_data.iter().enumerate() {
                draw_bevel_raised(
                    ctx.fb,
                    Rect::new(bounds.x + 2 + ci as i32 * col_w, bounds.y + 2, col_w, 20),
                    &p,
                );
                ctx.fb.draw_text_clipped(
                    bounds.x + 8 + (ci as i32) * col_w,
                    bounds.y + 4,
                    col_w - 10,
                    hdr,
                    ctx.theme.accent,
                    false,
                );
            }
            for ri in 0..shown_rows {
                let ry = bounds.y + 24 + (ri as i32) * row_h;
                if ry + row_h > bounds.y + total_h {
                    break;
                }
                if ri % 2 == 1 {
                    ctx.fb.fill_rect(
                        bounds.x + 1,
                        ry - 2,
                        bounds.w - 2,
                        row_h,
                        lighten(p.field_bg, -8),
                    );
                }
                for (ci, (_, rows)) in col_data.iter().enumerate() {
                    if let Some(cell) = rows.get(ri) {
                        ctx.fb.draw_text_clipped(
                            bounds.x + 8 + (ci as i32) * col_w,
                            ry + 2,
                            col_w - 10,
                            cell,
                            ctx.theme.text,
                            false,
                        );
                    }
                }
            }
            total_h + 4
        }
        "Tabs" => {
            let items = node.children_arg(0);
            if items.is_empty() {
                return 0;
            }
            let group_key = format!("w{}_{}", ctx.window_id, node.id);
            let active_val = ctx
                .active_tabs
                .get(&group_key)
                .cloned()
                .unwrap_or_else(|| items[0].display_arg(0));
            let tab_h = 24;
            let page_y = bounds.y + tab_h - 2;
            let active_item = items
                .iter()
                .find(|it| it.display_arg(0) == active_val)
                .or_else(|| items.first());
            let content_est = active_item.map_or(40, |it| match it.args.get(2) {
                Some(UiProp::Node(child)) => estimate_height(child, bounds.w - 20),
                _ => column_height(it.children_arg(2), bounds.w - 20, 8),
            });
            let page_h = (content_est + 22)
                .min(bounds.h - (tab_h - 2))
                .max(40);
            draw_bevel_raised(ctx.fb, Rect::new(bounds.x, page_y, bounds.w, page_h), &p);
            let mut tx = bounds.x + 2;
            for item in items {
                let val = item.display_arg(0);
                let trig = item.display_arg(1);
                let tw = ((trig.len() as i32) * CHAR_W + 22).max(68);
                let is_active = val == active_val;
                let top = if is_active { bounds.y } else { bounds.y + 2 };
                let r = Rect::new(tx, top, tw, tab_h - (top - bounds.y));
                draw_bevel_raised(ctx.fb, r, &p);
                if is_active {
                    ctx.fb
                        .fill_rect(r.x + 2, page_y, r.w - 4, 3, p.face);
                }
                ctx.fb.draw_text_clipped(
                    r.x + 10,
                    r.y + (r.h - CHAR_H) / 2,
                    r.w - 16,
                    &trig,
                    p.text,
                    is_active,
                );
                ctx.hits.push(HitTarget {
                    rect: r,
                    kind: HitKind::TabSelect {
                        tab_group: group_key.clone(),
                        value: val,
                    },
                });
                tx += tw + 2;
            }
            if let Some(active_item) = active_item {
                let content_bounds = Rect::new(
                    bounds.x + 10,
                    page_y + 10,
                    (bounds.w - 20).max(0),
                    (page_h - 18).max(0),
                );
                if let Some(UiProp::Node(child)) = active_item.args.get(2) {
                    render_node(ctx, child, content_bounds);
                } else {
                    let children = active_item.children_arg(2);
                    render_vertical_children(ctx, children, content_bounds, 8);
                }
            }
            (tab_h - 2) + page_h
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
            if let Some(vm) = ctx.modules.get_mut(&mod_name) {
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
                    &format!("Waiting for Ring-0 module '{}'...", mod_name),
                    ctx.theme.muted,
                    false,
                );
            }
            ctx.fb.stroke_rect(cx, cy, cw, ch, p.shadow);
            ctx.fb.fill_rect(cx, cy + ch - 1, cw, 1, p.highlight);
            ctx.fb.fill_rect(cx + cw - 1, cy, 1, ch, p.highlight);
            ch + 6
        }
        "LogView" => {
            let lines = extract_str_array(node.args.first());
            let header = node.str_arg(1);
            let header_height = if header.is_some() { CHAR_H + 4 } else { 0 };
            let h = (lines.len().clamp(3, 10) as i32 * CHAR_H + header_height + 14).min(bounds.h);
            draw_bevel_sunken(ctx.fb, r(h), &p);
            ctx.fb
                .fill_rect(bounds.x + 2, bounds.y + 2, bounds.w - 4, h - 4, 0);
            if let Some(header) = header {
                ctx.fb.draw_text_clipped(
                    bounds.x + 8, bounds.y + 7, bounds.w - 16, header, 0xC0C0C0, false,
                );
            }
            for (i, line) in lines.iter().take(10).enumerate() {
                ctx.fb.draw_text_clipped(
                    bounds.x + 8,
                    bounds.y + 7 + header_height + i as i32 * CHAR_H,
                    bounds.w - 16,
                    line,
                    0x00FF00,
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
                .draw_text_clipped(bounds.x, bounds.y, bounds.w, &label, ctx.theme.muted, false);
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
        "Input" => {
            let placeholder = node.display_arg(1);
            let val = node.display_arg(4);
            let shown = if val.is_empty() { placeholder } else { val };
            let h = 26;
            draw_bevel_sunken(ctx.fb, r(h), &p);
            ctx.fb
                .fill_rect(bounds.x + 2, bounds.y + 2, bounds.w - 4, h - 4, p.field_bg);
            ctx.fb.draw_text_clipped(
                bounds.x + 8,
                bounds.y + (h - CHAR_H) / 2,
                bounds.w - 16,
                &shown,
                ctx.theme.text,
                false,
            );
            h + 4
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

fn button_width(label: &str, width: i32) -> i32 {
    (label.chars().count() as i32 * CHAR_W + 22)
        .max(68)
        .min(width)
}

fn button_rows(
    children: &[UiNode],
    width: i32,
    mut visit: impl FnMut(&UiNode, i32, i32, i32),
) -> i32 {
    let (mut x, mut y) = (0, 0);
    for btn in children {
        let w = button_width(&btn.display_arg(0), width);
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

fn column_height(children: &[UiNode], width: i32, gap: i32) -> i32 {
    children
        .iter()
        .map(|n| estimate_height(n, width))
        .filter(|h| *h > 0)
        .reduce(|a, b| a + gap + b)
        .unwrap_or(0)
}

fn row_height(children: &[UiNode], width: i32) -> i32 {
    let count = children.len().max(1) as i32;
    let cell = ((width - 8 * (count - 1)) / count).max(32);
    children
        .iter()
        .map(|n| estimate_height(n, cell))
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

/// Natural client height at the actual layout width, without running a canvas or dispatching actions.
pub fn estimate_height(node: &UiNode, width: i32) -> i32 {
    let children = node.children_arg(0);
    match node.kind.as_str() {
        "Window" => column_height(node.children_arg(3), width, WINDOW_GAP),
        "Card" => {
            let pad = if node.str_arg(1).unwrap_or("").is_empty() {
                20
            } else {
                28
            };
            pad + column_height(children, width - 20, 8)
        }
        "GroupBox" => 28 + column_height(node.children_arg(1), width - 20, 8),
        "Stack" | "Column" if node.str_arg(1) != Some("row") => column_height(children, width, 8),
        "Row" | "Stack" | "Column" => row_height(children, width),
        "Header" | "CardHeader" => {
            if node.display_arg(1).is_empty() {
                20
            } else {
                38
            }
        }
        "Text" | "TextContent" => {
            let large = matches!(node.str_arg(1), Some("large-heavy" | "large" | "title"));
            let lines = wrap_text(&node.display_arg(0), (width / CHAR_W).max(1) as usize);
            lines.len().min(6) as i32 * if large { 20 } else { CHAR_H }
        }
        "Stat" => 56,
        "Badge" => 22,
        "Callout" => {
            12 + CHAR_H
                * (1 + wrap_text(
                    &node.display_arg(2),
                    ((width - 38) / CHAR_W).max(1) as usize,
                )
                .len() as i32)
        }
        "Divider" => 8,
        "Progress" => 32,
        "Button" => 28,
        "Input" => 30,
        "Buttons" if node.str_arg(1) == Some("column") => column_height(children, width, 6),
        "Buttons" => button_rows(children, width, |_, _, _, _| {}),
        "Slider" => 34,
        "Toggle" | "Switch" => 22,
        "BarChart" => node.num_arg(5).unwrap_or(110.0).clamp(60.0, 180.0) as i32 + 4,
        "Sparkline" => 58,
        "Table" => children
            .iter()
            .map(|col| array_len(col.args.get(1)))
            .max()
            .map_or(0, |rows| 32 + 18 * rows.min(5) as i32),
        "Canvas" => node.num_arg(2).unwrap_or(160.0).clamp(1.0, 260.0) as i32 + 6,
        "LogView" => {
            let header_height = if node.str_arg(1).is_some() { CHAR_H + 4 } else { 0 };
            array_len(node.args.first()).clamp(3, 10) as i32 * CHAR_H + header_height + 18
        }
        "Tabs" => children
            .iter()
            .map(|item| match item.args.get(2) {
                Some(UiProp::Node(child)) => estimate_height(child, width - 20),
                _ => column_height(item.children_arg(2), width - 20, 8),
            })
            .max()
            .map_or(0, |h| 44 + h),
        "FormControl" => {
            16 + match node.args.get(1) {
                Some(UiProp::Node(input)) => estimate_height(input, width),
                _ => 0,
            }
        }
        "Form" => {
            column_height(node.children_arg(2), width, 8)
                + 6
                + match node.args.get(1) {
                    Some(UiProp::Node(buttons)) => estimate_height(buttons, width),
                    _ => 0,
                }
        }
        _ => node
            .args
            .iter()
            .map(|arg| match arg {
                UiProp::Node(child) => estimate_height(child, width) + 6,
                UiProp::Nodes(items) => column_height(items, width, 6) + 6,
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

fn wrap_text(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut columns = 0;
        for word in paragraph.split_whitespace() {
            if columns > 0 {
                if columns + 1 + word.chars().count() > max_chars {
                    lines.push(core::mem::take(&mut line));
                    columns = 0;
                } else {
                    line.push(' ');
                    columns += 1;
                }
            }
            for ch in word.chars() {
                if columns == max_chars {
                    lines.push(core::mem::take(&mut line));
                    columns = 0;
                }
                line.push(ch);
                columns += 1;
            }
        }
        lines.push(line);
    }
    lines
}

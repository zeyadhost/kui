use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use openui_core::eval::{ResolvedAction, UiNode, UiProp};
use openui_core::vm::{HostCall, KuiVm};
use openui_core::Value;

use crate::gfx::{lighten, Framebuffer, Rect};

use crate::drivers::pcspeaker;
use crate::gfx::controls::{compact, compact_tab_rects, Bevel, ButtonRole, ControlInput, ControlStyle};
use crate::gfx::font::CHAR_H;
use crate::gfx::icons::{draw_icon_16, symbol_16, IconKind};
use crate::gfx::typography::TextFace;
use crate::ui::text_edit::{paint_field, FieldView, TextEdit};

const WINDOW_GAP: i32 = 8;

fn graph(fb: &mut Framebuffer, r: Rect, controls: ControlStyle) -> Rect {
    if controls.is_compact() {
        return controls.plot_well(fb, r);
    }
    controls.well(fb, r, 0);
    let grid = 0x004000;
    for x in (r.x + 3..r.x + r.w - 2).step_by(16) {
        fb.fill_rect(x, r.y + 2, 1, r.h - 4, grid);
    }
    for y in (r.y + 3..r.y + r.h - 2).step_by(12) {
        fb.fill_rect(r.x + 2, y, r.w - 4, 1, grid);
    }
    r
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
            self.fb.fill_rect(self.ox + rx0, self.oy + ry0, rx1 - rx0, ry1 - ry0, color);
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
    let compact = style.is_compact();
    let ink = style.legible(p.text, p.face);
    let muted = style.legible(p.muted, p.face);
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
        "Card" | "GroupBox" => {
            let card = node.kind == "Card";
            let title = if card { node.str_arg(1).unwrap_or("").into() } else { node.display_arg(0) };
            let children = node.children_arg(if card { 0 } else { 1 });
            let h = estimate_height(node, bounds.w, face).min(bounds.h);
            let (pad, top) = group_padding(node, face);
            let group = Rect::new(bounds.x + pad, bounds.y + pad, bounds.w - 2 * pad, h - 2 * pad);
            if compact {
                if card {
                    style.panel(ctx.fb, r(h));
                }
                if !title.is_empty() {
                    style.group(ctx.fb, group, &title);
                }
            } else {
                style.group(ctx.fb, r(h), &title);
            }
            let inner = Rect::new(group.x, bounds.y + top, group.w, (h - top - pad).max(0));
            let used = render_vertical_children(ctx, children, inner, 8);
            (used + top + pad).max(h)
        }
        "Header" | "CardHeader" => {
            let title = node.display_arg(0);
            let sub = node.display_arg(1);
            ctx.fb.draw_text_clipped(
                bounds.x,
                bounds.y + if compact { 2 } else { 0 },
                bounds.w,
                &title,
                ink,
                true,
            );
            let rule = if sub.is_empty() { 18 } else { 36 };
            style.rule(ctx.fb, bounds.x, bounds.y + rule, bounds.w);
            if !sub.is_empty() {
                ctx.fb.draw_text_clipped(bounds.x, bounds.y + 20, bounds.w, &sub, muted, false);
                38
            } else {
                20
            }
        }
        "Text" | "TextContent" => {
            let text = node.display_arg(0);
            let size = node.str_arg(1).unwrap_or("normal");
            let (scale, color, line_h) = match size {
                "large-heavy" | "large" | "title" => (2, ink, 20),
                "muted" | "small" => (1, muted, 16),
                "accent" if compact => (1, style.legible(style.bright(), p.face), 16),
                "accent" => (1, p.accent, 16),
                _ => (1, ink, 16),
            };
            let mut lines = wrap_text(&text, bounds.w, face, scale == 2);
            let visible = lines.len().min(6).min((bounds.h / line_h) as usize);
            if style.is_compact() && visible > 0 && visible < lines.len() {
                // The label painter reserves suffix width if this line was already full.
                lines[visible - 1].push('…');
            }
            for (i, line) in lines.iter().take(visible).enumerate() {
                ctx.fb.draw_text_clipped(
                    bounds.x,
                    bounds.y + i as i32 * line_h + if compact { (line_h - CHAR_H) / 2 } else { 0 },
                    bounds.w,
                    line,
                    color,
                    scale == 2,
                );
            }
            visible.max(1) as i32 * line_h
        }
        "Stat" => {
            let label = node.display_arg(0);
            let val = node.display_arg(1);
            let sub = node.display_arg(2);
            if compact {
                ctx.fb.draw_text_clipped(bounds.x, bounds.y, bounds.w, &label, muted, false);
                ctx.fb.draw_text_clipped(bounds.x, bounds.y + 20, bounds.w, &val, ink, true);
                if !sub.is_empty() {
                    ctx.fb.draw_text_clipped(bounds.x, bounds.y + 40, bounds.w, &sub, muted, false);
                }
                return estimate_height(node, bounds.w, face).min(bounds.h);
            }
            let h = 56.min(bounds.h);
            style.well(ctx.fb, r(h), p.field_bg);
            ctx.fb.draw_text_clipped(bounds.x + 10, bounds.y + 3, bounds.w - 20, &label, p.muted, false);
            ctx.fb.draw_text_clipped(bounds.x + 10, bounds.y + 22, bounds.w - 20, &val, p.accent, true);
            if !sub.is_empty() {
                ctx.fb.draw_text_clipped(bounds.x + 10, bounds.y + 37, bounds.w - 20, &sub, p.ok, false);
            }
            h
        }
        "Badge" => {
            let label = node.display_arg(0);
            let variant = node.str_arg(1).unwrap_or("accent");
            if compact {
                let width = (face.measure(&label, false) + 12).min(bounds.w);
                let bg = p.title_inactive_l;
                style.bevel(ctx.fb, Rect::new(bounds.x, bounds.y, width, 20), Bevel::Shallow, bg);
                let text = if variant == "accent" { p.muted } else { p.text };
                ctx.fb.draw_text_clipped(
                    bounds.x + 6,
                    bounds.y + 2,
                    width - 12,
                    &label,
                    style.legible(text, bg),
                    false,
                );
                return 20;
            }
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
            ctx.fb.draw_text_clipped(bounds.x + 14, bounds.y + 2, bw - 16, &label, p.text, false);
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
            let text_x = bounds.x + if compact { 30 } else { 32 };
            let text_width = bounds.w - 38;
            let mut lines = wrap_text(&body, text_width, face, false);
            let pad = if compact { 8 } else { 6 };
            if compact {
                let visible = ((bounds.h - pad * 2 - CHAR_H).max(0) / CHAR_H).min(6) as usize;
                if lines.len() > visible {
                    lines.truncate(visible);
                    if let Some(last) = lines.last_mut() {
                        last.push('…');
                    }
                }
            }
            let h = (pad * 2 + CHAR_H * (1 + lines.len() as i32)).min(bounds.h);
            if compact {
                style.bevel(ctx.fb, r(h), Bevel::Shallow, p.face);
                ctx.fb.fill_rect(bounds.x + 1, bounds.y + 1, 3, h - 2, style.bright());
                symbol_16(ctx.fb, bounds.x + 8, bounds.y + 8, icon, style.bright());
            } else {
                style.well(ctx.fb, r(h), p.face);
                ctx.fb.fill_rect(bounds.x + 2, bounds.y + 3, 3, h - 6, bar_col);
                draw_icon_16(ctx.fb, bounds.x + 10, bounds.y + 6, IconKind::Info);
            }
            ctx.fb.draw_text_clipped(
                text_x,
                bounds.y + if compact { 8 } else { 5 },
                text_width,
                &title,
                ink,
                true,
            );
            for (i, line) in lines.iter().enumerate() {
                ctx.fb.draw_text_clipped(
                    text_x,
                    bounds.y + if compact { 8 } else { 7 } + (i as i32 + 1) * CHAR_H,
                    text_width,
                    line,
                    muted,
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
            let pending = compact
                && matches!(
                    node.args.get(1),
                    None | Some(UiProp::Val(Value::Null) | UiProp::VarBinding(_, Value::Null))
                );
            let pct_text = if pending {
                format!("{label} (pending)")
            } else {
                format!("{} ({}%)", label, (pct * 100.0) as i32)
            };
            ctx.fb.draw_text_clipped(bounds.x, bounds.y, bounds.w, &pct_text, ink, false);
            if compact {
                let trough = Rect::new(bounds.x, bounds.y + 20, bounds.w, 16);
                style.progress(ctx.fb, trough, pct);
                if pending {
                    ctx.fb.fill_rect(trough.x + 2, trough.y + 2, (trough.w - 4).min(12), 12, style.checked());
                }
                return 36;
            }
            let trough = Rect::new(bounds.x, bounds.y + 17, bounds.w, 13);
            style.progress(ctx.fb, trough, pct);
            32
        }
        "TextField" | "Input" => {
            // TextField(label, $value) and Input(name, placeholder, ..., ..., $value).
            let labeled = node.kind == "TextField";
            let binding = if labeled { 1 } else { 4 };
            let rect = Rect::new(
                bounds.x,
                bounds.y + if labeled { 20 } else { 0 },
                bounds.w,
                if compact { 24 } else { 26 },
            );
            if labeled {
                ctx.fb.draw_text_clipped(bounds.x, bounds.y, bounds.w, &node.display_arg(0), ink, false);
            }
            let value = node.display_arg(binding);
            let variable = node.var_name_arg(binding);
            let key = ctx.control_key(&node.id);
            let edit = ctx
                .focused_text
                .filter(|(name, _)| variable == Some(*name) && ctx.input.focus == Some(&key))
                .map(|(_, edit)| edit);
            let mut state = ctx.input.state(ctx.fb, rect, &key, variable.is_none());
            state.focused |= edit.is_some();
            style.field(ctx.fb, rect, state);
            let placeholder = !labeled && value.is_empty() && edit.is_none();
            let shown = if placeholder { node.display_arg(1) } else { value };
            let field_ink = if compact && state.disabled {
                style.legible(style.disabled(), style.press())
            } else if compact && placeholder {
                style.legible(p.muted, p.field_bg)
            } else {
                style.legible(p.text, p.field_bg)
            };
            let view = paint_field(ctx.fb, rect, &shown, field_ink, style.edit_colors(), edit, true);
            if let Some(name) = variable {
                ctx.hits.push(HitTarget { key, rect, kind: HitKind::TextVar(name.into(), view) });
            }
            estimate_height(node, bounds.w, face)
        }
        "Button" => {
            let label = node.display_arg(0);
            let variant = node.str_arg(2).unwrap_or("secondary");
            let bh = if compact { compact::ACTION_HEIGHT } else { 26 };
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
                ctx.hits.push(HitTarget { key, rect, kind: HitKind::Action(actions.to_vec()) });
            }
            if compact {
                bh
            } else {
                bh + 2
            }
        }
        "Buttons" => {
            let children = node.children_arg(0);
            let dir = node.str_arg(1).unwrap_or("row");
            if dir == "column" {
                render_vertical_children(ctx, children, bounds, if compact { 8 } else { 6 })
            } else {
                button_rows(children, bounds.w, face, |btn, x, y, w| {
                    render_node(
                        ctx,
                        btn,
                        Rect::new(
                            bounds.x + x,
                            bounds.y + y,
                            w,
                            if compact { compact::ACTION_HEIGHT } else { 30 },
                        ),
                    );
                })
            }
        }
        "Slider" => {
            let label = node.display_arg(0);
            let min = node.num_arg(1).unwrap_or(0.0);
            let max = node.num_arg(2).unwrap_or(100.0);
            let val = node.num_arg(3).unwrap_or(min);
            let var_name = node.var_name_arg(3).unwrap_or("").to_string();
            let pct = if max > min { ((val - min) / (max - min)).clamp(0.0, 1.0) } else { 0.0 };
            let title = format!("{}: {}", label, val as i32);
            let ty = bounds.y + if compact { 20 } else { 16 };
            let tw = if compact { bounds.w } else { bounds.w.max(20) };
            let (rect, groove, thumb) = if compact {
                let knob = bounds.x + (((tw - 12).max(0) as f64 * pct) + 0.5) as i32;
                (
                    Rect::new(bounds.x, ty, tw, 24),
                    Rect::new(bounds.x, ty + 9, tw, 6),
                    Rect::new(knob, ty + 2, 12, 20),
                )
            } else {
                let knob = bounds.x + ((tw - 10) as f64 * pct) as i32;
                (
                    Rect::new(bounds.x, ty - 6, tw, 20),
                    Rect::new(bounds.x + 4, ty + 6, tw - 8, 4),
                    Rect::new(knob, ty, 10, 15),
                )
            };
            let key = ctx.control_key(&node.id);
            let state = ctx.input.state(
                ctx.fb,
                rect,
                &key,
                var_name.is_empty() || max <= min || (compact && tw <= 12),
            );
            let label_ink =
                if compact && state.disabled { style.legible(style.disabled(), p.face) } else { ink };
            ctx.fb.draw_text_clipped(bounds.x, bounds.y, bounds.w, &title, label_ink, false);
            style.slider(ctx.fb, groove, thumb, state);
            if !var_name.is_empty() && (!compact || (max > min && tw > 12)) {
                ctx.hits.push(HitTarget {
                    key,
                    rect,
                    kind: HitKind::SliderVar {
                        var_name,
                        min,
                        max,
                        track_x: bounds.x + if compact { 6 } else { 0 },
                        track_w: tw - if compact { 12 } else { 0 },
                    },
                });
            }
            if compact {
                44
            } else {
                34
            }
        }
        "Toggle" | "Switch" | "Checkbox" => {
            let label = node.display_arg(0);
            let checked = node.bool_arg(1).unwrap_or(false);
            let var_name = node.var_name_arg(1).unwrap_or("").to_string();
            let sw_h = if compact { 20 } else { 18 };
            let box_r = Rect::new(bounds.x, bounds.y + if compact { 3 } else { 1 }, 14, 14);
            let rect = r(sw_h);
            let key = ctx.control_key(&node.id);
            let state = ctx.input.state(ctx.fb, rect, &key, var_name.is_empty());
            style.checkbox(ctx.fb, box_r, checked, state);
            let dx = if compact { 20 } else { 22 };
            if compact
                && matches!(
                    node.args.get(1),
                    Some(UiProp::Val(Value::Null) | UiProp::VarBinding(_, Value::Null))
                )
            {
                let mark = if state.disabled { style.disabled() } else { style.bright() };
                ctx.fb.fill_rect(box_r.x + 3, box_r.y + 6, 8, 2, mark);
            }
            ctx.fb.draw_text_clipped(
                bounds.x + dx,
                bounds.y + if compact { 2 } else { 0 },
                bounds.w - dx,
                &label,
                style.legible(style.ink(state.disabled), p.face),
                false,
            );
            if compact {
                let focus = if label.is_empty() {
                    rect
                } else {
                    Rect::new(
                        bounds.x + dx - 5,
                        bounds.y - 3,
                        (face.measure(&label, false) + 10).min(bounds.w - dx + 8),
                        sw_h + 6,
                    )
                };
                style.focus(ctx.fb, focus, state);
            }
            if !var_name.is_empty() {
                ctx.hits.push(HitTarget { key, rect, kind: HitKind::ToggleVar(var_name, !checked) });
            }
            if compact {
                20
            } else {
                22
            }
        }
        "BarChart" => {
            let labels = extract_str_array(node.args.first());
            let values = extract_num_array(node.args.get(1));
            let chart_h = node.num_arg(5).unwrap_or(110.0).clamp(60.0, 180.0) as i32;
            let h = chart_h.min(bounds.h);
            let plot = graph(ctx.fb, r(h), style);
            if compact {
                let text = style.legible(p.muted, style.plot());
                if values.is_empty() && plot.h >= CHAR_H {
                    ctx.fb.draw_text_clipped(plot.x, plot.y, plot.w, "No data", text, false);
                }
                let max = values.iter().copied().fold(1.0f64, f64::max);
                let labels_h = if labels.is_empty() || plot.h < 20 { 0 } else { CHAR_H };
                let base = plot.y + plot.h - labels_h;
                let count = values.len().max(1) as i64;
                let edge = |i: usize| plot.x + (i as i64 * plot.w as i64 / count) as i32;
                for (i, &v) in values.iter().enumerate() {
                    let x = edge(i);
                    let width = edge(i + 1) - x - 2;
                    if width < 1 {
                        continue;
                    }
                    let height = ((v / max).clamp(0.0, 1.0) * (base - plot.y) as f64) as i32;
                    let color = if i % 2 == 0 { style.bright() } else { p.muted };
                    ctx.fb.fill_rect(x, base - height, width, height, color);
                    if let Some(label) = labels.get(i).filter(|_| labels_h > 0) {
                        ctx.fb.draw_text_clipped(x, base, width, label, text, false);
                    }
                }
                return h;
            }
            let count = values.len().max(1);
            let max_v = values.iter().copied().fold(1.0f64, |acc, v| if v > acc { v } else { acc });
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
                    ctx.fb.draw_text_clipped(bx, bounds.y + h - 18, slot_w, lbl, 0xc0c0c0, false);
                }
            }
            h + 4
        }
        "Sparkline" => {
            let values = extract_num_array(node.args.first());
            let h = 54.min(bounds.h);
            let plot = graph(ctx.fb, r(h), style);
            if compact && plot.h == 0 {
                return h;
            }
            if compact && values.is_empty() && plot.h >= CHAR_H {
                ctx.fb.draw_text_clipped(
                    plot.x,
                    plot.y,
                    plot.w,
                    "No data",
                    style.legible(p.muted, style.plot()),
                    false,
                );
            } else if compact && values.len() == 1 {
                ctx.fb.put_pixel(plot.x, plot.y + plot.h / 2, style.bright());
            } else if values.len() >= 2 {
                let min_v = values.iter().copied().fold(f64::MAX, f64::min);
                let max_v = values.iter().copied().fold(f64::MIN, f64::max);
                let pad = 8;
                let ih = (h - pad * 2).max(1);
                // plot_samples takes the inclusive distance to the final sample.
                let plot = if compact {
                    Rect::new(plot.x, plot.y, plot.w - 1, plot.h - 1)
                } else {
                    Rect::new(bounds.x + pad, bounds.y + h - pad - ih, (bounds.w - pad * 2).max(1), ih)
                };
                style.plot_samples(
                    ctx.fb,
                    plot,
                    &values,
                    min_v,
                    max_v,
                    if compact { style.bright() } else { 0x00FF00 },
                );
            }
            if compact {
                h
            } else {
                h + 4
            }
        }
        "Table" => {
            let cols = node.children_arg(0);
            if cols.is_empty() {
                if !style.is_compact() {
                    return 0;
                }
                let h = table_row_height(face);
                style.well(ctx.fb, r((h + 4).min(bounds.h)), p.field_bg);
                if bounds.h >= h + 4 {
                    ctx.fb.draw_text_clipped(
                        bounds.x + 8,
                        face.center_line(bounds.y + 2, h),
                        bounds.w - 16,
                        "No rows",
                        style.legible(p.muted, p.field_bg),
                        false,
                    );
                }
                return h + 4;
            }
            let num_cols = cols.len() as i32;
            let inset = 2;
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
            let column_width = |i: usize| {
                let remaining = bounds.w - 2 * inset - i as i32 * col_w;
                if !compact {
                    col_w
                } else if i + 1 == cols.len() {
                    remaining.max(0)
                } else {
                    remaining.clamp(0, col_w)
                }
            };
            for (ci, (hdr, _)) in col_data.iter().enumerate() {
                let x = bounds.x + inset + ci as i32 * col_w;
                let last = ci + 1 == col_data.len();
                let width = column_width(ci);
                if width == 0 {
                    break;
                }
                let header_h =
                    if compact { (compact::TABLE_HEADER_END - inset).min(total_h - 4) } else { 20 };
                if compact && header_h < 20 {
                    break;
                }
                style.table_header(ctx.fb, Rect::new(x, bounds.y + inset, width, header_h), last);
                let text_y = if style.is_compact() {
                    face.center_line(bounds.y + inset, header_h)
                } else {
                    bounds.y + 4
                };
                ctx.fb.draw_text_clipped(
                    bounds.x + 8 + (ci as i32) * col_w,
                    text_y,
                    if compact { width - 12 } else { col_w - 10 },
                    hdr,
                    if compact { ink } else { p.accent },
                    false,
                );
            }
            let rows_y = bounds.y + if style.is_compact() { compact::TABLE_ROWS_Y } else { 24 };
            for ri in 0..shown_rows {
                let ry = rows_y + (ri as i32) * row_h;
                if ry + row_h > bounds.y + total_h {
                    break;
                }
                if !compact && ri % 2 == 1 {
                    ctx.fb.fill_rect(bounds.x + 1, ry - 2, bounds.w - 2, row_h, lighten(p.field_bg, -8));
                }
                let text_y = if style.is_compact() { face.center_line(ry, row_h) } else { ry + 2 };
                for (ci, (_, rows)) in col_data.iter().enumerate() {
                    if let Some(cell) = rows.get(ri) {
                        let x = bounds.x + 8 + ci as i32 * col_w;
                        let numeric = compact
                            && matches!(cols[ci].args.get(1),
                            Some(UiProp::Val(Value::Array(values))) if matches!(values.get(ri), Some(Value::Num(_))));
                        let width = column_width(ci)
                            - if numeric {
                                14
                            } else if compact {
                                12
                            } else {
                                10
                            };
                        let dx = if numeric { (width - face.measure(cell, false)).max(0) } else { 0 };
                        ctx.fb.draw_text_clipped(
                            x + dx,
                            text_y,
                            width - dx,
                            cell,
                            style.legible(p.text, p.field_bg),
                            false,
                        );
                    }
                }
            }
            if style.is_compact()
                && max_rows == 0
                && rows_y + row_h + compact::TABLE_BOTTOM_PAD <= bounds.y + total_h
            {
                ctx.fb.draw_text_clipped(
                    bounds.x + 8,
                    face.center_line(rows_y, row_h),
                    bounds.w - 16,
                    "No rows",
                    style.legible(p.muted, p.field_bg),
                    false,
                );
            }
            if overflow {
                let y = rows_y + shown_rows as i32 * row_h;
                let count = max_rows - shown_rows;
                let more = format!("{count} more row{}", if count == 1 { "" } else { "s" });
                ctx.fb.draw_text_clipped(
                    bounds.x + 8,
                    face.center_line(y, row_h),
                    bounds.w - 16,
                    &more,
                    style.legible(p.muted, p.field_bg),
                    false,
                );
            }
            if compact {
                total_h
            } else {
                total_h + 4
            }
        }
        "Tabs" => {
            let items = node.children_arg(0);
            if items.is_empty() {
                return 0;
            }
            let group_key = format!("w{}_{}", ctx.window_id, node.id);
            let labels: Vec<_> =
                items.iter().map(|item| (item.display_arg(0), item.display_arg(1))).collect();
            let selected_index = ctx
                .active_tabs
                .get(&group_key)
                .and_then(|value| labels.iter().position(|(val, _)| val == value))
                .unwrap_or(0);
            let active_item = &items[selected_index];
            let offset = if compact { compact::TAB_PAGE_EXTRA } else { 22 };
            let page_y = bounds.y + offset;
            let inset = if compact { compact::TAB_PAGE_INSET } else { 10 };
            let page_width = bounds.w - 2 * inset;
            let content_est = match active_item.args.get(2) {
                Some(UiProp::Node(child)) => estimate_height(child, page_width, face),
                _ => column_height(active_item.children_arg(2), page_width, 8, face),
            };
            let natural_h = content_est + if compact { 2 * inset } else { 22 };
            let page_h = if style.is_compact() {
                natural_h.max(40).min((bounds.h - offset).max(0))
            } else {
                natural_h.min(bounds.h - offset).max(40)
            };
            style.panel(ctx.fb, Rect::new(bounds.x, page_y, bounds.w, page_h));
            let rects = if style.is_compact() {
                compact_tab_rects(
                    bounds,
                    face,
                    labels.iter().map(|(_, label)| label.as_str()),
                    compact::TAB_LABEL_PAD,
                    compact::TAB_MIN_WIDTH,
                )
            } else {
                let mut x = bounds.x + 2;
                labels
                    .iter()
                    .enumerate()
                    .map(|(i, (_, label))| {
                        let w = (face.measure(label, true) + 22).max(68);
                        let offset = if i == selected_index { 0 } else { 2 };
                        let rect = Rect::new(x, bounds.y + offset, w, 24 - offset);
                        x += w + 2;
                        rect
                    })
                    .collect()
            };
            let last_index = rects.iter().rposition(|rect| rect.w > 0);
            let mut selected_tab = None;
            for (i, ((val, label), r)) in labels.into_iter().zip(rects).enumerate() {
                if r.w <= 0 {
                    continue;
                }
                let is_active = i == selected_index;
                let key = ctx.control_key(&format!("{}:{}", group_key, val));
                let state = ctx.input.state(ctx.fb, r, &key, false);
                if compact && is_active {
                    selected_tab = Some((r, label, state));
                } else if compact {
                    style.compact_tab(
                        ctx.fb,
                        r,
                        &label,
                        is_active,
                        last_index == Some(i),
                        state,
                        compact::TAB_LABEL_PAD,
                    );
                } else {
                    style.classic_tab(ctx.fb, r, page_y, &label, is_active);
                }
                ctx.hits.push(HitTarget {
                    key,
                    rect: r,
                    kind: HitKind::TabSelect { tab_group: group_key.clone(), value: val },
                });
            }
            if let Some((rect, label, state)) = selected_tab {
                style.compact_tab(
                    ctx.fb,
                    rect,
                    &label,
                    true,
                    last_index == Some(selected_index),
                    state,
                    compact::TAB_LABEL_PAD,
                );
            }
            let content_bounds = Rect::new(
                bounds.x + inset,
                page_y + inset,
                page_width.max(0),
                (page_h - if compact { 2 * inset } else { 18 }).max(0),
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
            let cw = node.num_arg(1).unwrap_or(bounds.w as f64).max(1.0).min(bounds.w as f64) as i32;
            let ch = node.num_arg(2).unwrap_or(160.0).max(1.0).min(bounds.h.min(260) as f64) as i32;
            let param = node.num_arg(3).unwrap_or(1.0) as i32;
            let cx = bounds.x + ((bounds.w - cw) / 2).max(0);
            let cy = bounds.y;
            let background = if compact { style.plot() } else { 0x05070B };
            let caption = style.legible(p.muted, background);
            ctx.fb.fill_rect(cx, cy, cw, ch, background);
            if ctx.modules.is_none() {
                ctx.fb.draw_text_clipped(cx + 10, cy + ch / 2 - 4, cw - 20, "Canvas paused", caption, false);
            } else if let Some(vm) = ctx.modules.as_deref_mut().and_then(|modules| modules.get_mut(&mod_name))
            {
                let mut host = CanvasHost { fb: ctx.fb, ox: cx, oy: cy, w: cw, h: ch, ticks: ctx.ticks };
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
                    &format!(
                        "Waiting for Ring-0 module '{}'{}",
                        mod_name,
                        if style.is_compact() { "…" } else { "..." }
                    ),
                    caption,
                    false,
                );
            }
            ctx.fb.stroke_rect(cx, cy, cw, ch, p.shadow);
            if !style.is_compact() {
                ctx.fb.fill_rect(cx, cy + ch - 1, cw, 1, p.highlight);
                ctx.fb.fill_rect(cx + cw - 1, cy, 1, ch, p.highlight);
            }
            if compact {
                ch
            } else {
                ch + 6
            }
        }
        "LogView" => {
            let lines = extract_str_array(node.args.first());
            let levels = extract_str_array(node.args.get(2));
            let header = node.str_arg(1);
            let header_height = if header.is_some() { CHAR_H + 4 } else { 0 };
            let h = (lines.len().clamp(3, 10) as i32 * CHAR_H + header_height + 14).min(bounds.h);
            if compact {
                style.well(ctx.fb, r(h), style.plot());
                let meta = style.legible(p.muted, style.plot());
                let text = style.legible(p.text, style.plot());
                if let Some(header) = header.filter(|_| h >= header_height + 14) {
                    ctx.fb.draw_text_clipped(bounds.x + 8, bounds.y + 7, bounds.w - 16, header, meta, false);
                }
                let count = ((h - header_height - 14).max(0) / CHAR_H) as usize;
                for (i, line) in lines.iter().take(count).enumerate() {
                    let y = bounds.y + 7 + header_height + i as i32 * CHAR_H;
                    let mut x = bounds.x + 8;
                    let mut body = line.as_str();
                    // Event Recorder supplies a right-aligned seconds.millis column.
                    if !levels.is_empty() {
                        if let Some((stamp, message)) = line.trim_start().split_once("  ") {
                            if stamp.split_once('.').is_some_and(|(s, ms)| {
                                ms.len() == 3
                                    && !s.is_empty()
                                    && s.bytes().chain(ms.bytes()).all(|b| b.is_ascii_digit())
                            }) {
                                let advance = face.measure(stamp, false);
                                let width = face.measure("00000.000", false).max(advance);
                                let dx = width - advance;
                                ctx.fb.draw_text_clipped(x + dx, y, bounds.w - 16 - dx, stamp, meta, false);
                                x += width + 8;
                                body = message;
                            }
                        }
                    }
                    ctx.fb.draw_text_clipped(x, y, bounds.x + bounds.w - 8 - x, body, text, false);
                }
                return h;
            }
            style.well(ctx.fb, r(h), 0);
            if let Some(header) = header {
                ctx.fb.draw_mono_text_clipped(
                    bounds.x + 8,
                    bounds.y + 7,
                    bounds.w - 16,
                    header,
                    0xC0C0C0,
                    false,
                );
            }
            for (i, line) in lines.iter().take(10).enumerate() {
                let color = match levels.get(i).map(String::as_str) {
                    Some("fault") => 0xFF827A,
                    Some("recovery") => 0x65D8CE,
                    Some("restart") => 0xF5CB80,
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
            cy += render_vertical_children(ctx, fields, Rect::new(bounds.x, cy, bounds.w, bounds.h), 8);
            if !compact {
                cy += 6;
            }
            if let Some(UiProp::Node(btns)) = node.args.get(1) {
                if compact && cy > bounds.y {
                    cy += 8;
                }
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
            ctx.fb.draw_text_clipped(bounds.x, bounds.y, bounds.w, &label, muted, false);
            let mut used = 16;
            if let Some(UiProp::Node(input)) = node.args.get(1) {
                if compact {
                    used += 4;
                }
                used += render_node(
                    ctx,
                    input,
                    Rect::new(bounds.x, bounds.y + used, bounds.w, (bounds.h - used).max(0)),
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

fn render_vertical_children(ctx: &mut RenderCtx<'_>, children: &[UiNode], bounds: Rect, gap: i32) -> i32 {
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

fn render_row_children(ctx: &mut RenderCtx<'_>, children: &[UiNode], bounds: Rect, gap: i32) -> i32 {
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
    let (pad, minimum) = if face == TextFace::Compact { (16, 64) } else { (22, 68) };
    (face.measure(&node.display_arg(0), bold) + pad).max(minimum).min(width)
}

fn button_rows(
    children: &[UiNode],
    width: i32,
    face: TextFace,
    mut visit: impl FnMut(&UiNode, i32, i32, i32),
) -> i32 {
    let height = if face == TextFace::Compact { compact::ACTION_HEIGHT } else { 28 };
    let (mut x, mut y) = (0, 0);
    for btn in children {
        let w = button_width(btn, width, face);
        if x > 0 && x + w > width {
            x = 0;
            y += height + 4;
        }
        visit(btn, x, y, w);
        x += w + 8;
    }
    if children.is_empty() {
        0
    } else {
        y + height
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
    children.iter().map(|n| estimate_height(n, cell, face)).max().unwrap_or(0)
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
    let frame =
        if face == TextFace::Compact { compact::TABLE_ROWS_Y + compact::TABLE_BOTTOM_PAD } else { 28 };
    let lines = if face == TextFace::Compact { rows.clamp(1, 6) } else { rows.min(5) };
    frame + lines as i32 * table_row_height(face)
}

fn group_padding(node: &UiNode, face: TextFace) -> (i32, i32) {
    let card = node.kind == "Card";
    let labeled =
        if card { !node.str_arg(1).unwrap_or("").is_empty() } else { !node.display_arg(0).is_empty() };
    if face == TextFace::Compact {
        let pad = if card { compact::DIALOG_PAD } else { 0 };
        (pad, pad + if labeled { 24 } else { 0 })
    } else {
        (10, if card && !labeled { 10 } else { 18 })
    }
}

/// Natural client height at the actual layout width, without running a canvas or dispatching actions.
pub fn estimate_height(node: &UiNode, width: i32, face: TextFace) -> i32 {
    let children = node.children_arg(0);
    let compact = face == TextFace::Compact;
    match node.kind.as_str() {
        "Window" => column_height(node.children_arg(3), width, WINDOW_GAP, face),
        "Card" | "GroupBox" => {
            let (pad, top) = group_padding(node, face);
            let items = if node.kind == "Card" { children } else { node.children_arg(1) };
            top + pad + column_height(items, width - 2 * pad, 8, face)
        }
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
        "Stat" if compact && node.display_arg(2).is_empty() => 36,
        "Stat" => 56,
        "TextField" => {
            if compact {
                44
            } else {
                48
            }
        }
        "Badge" => {
            if compact {
                20
            } else {
                22
            }
        }
        "Callout" => {
            (if compact { 16 } else { 12 })
                + CHAR_H
                    * (1 + wrap_text(&node.display_arg(2), width - 38, face, false).len().min(if compact {
                        6
                    } else {
                        usize::MAX
                    }) as i32)
        }
        "Divider" => 8,
        "Progress" => {
            if compact {
                36
            } else {
                32
            }
        }
        "Button" => {
            if compact {
                compact::ACTION_HEIGHT
            } else {
                28
            }
        }
        "Input" => {
            if compact {
                24
            } else {
                30
            }
        }
        "Buttons" if node.str_arg(1) == Some("column") => {
            column_height(children, width, if compact { 8 } else { 6 }, face)
        }
        "Buttons" => button_rows(children, width, face, |_, _, _, _| {}),
        "Slider" => {
            if compact {
                44
            } else {
                34
            }
        }
        "Toggle" | "Switch" | "Checkbox" => {
            if compact {
                20
            } else {
                22
            }
        }
        "BarChart" => {
            node.num_arg(5).unwrap_or(110.0).clamp(60.0, 180.0) as i32 + if compact { 0 } else { 4 }
        }
        "Sparkline" => {
            if compact {
                54
            } else {
                58
            }
        }
        "Table" if children.is_empty() && face == TextFace::Compact => table_row_height(face) + 4,
        "Table" => children
            .iter()
            .map(|col| array_len(col.args.get(1)))
            .max()
            .map_or(0, |rows| table_height(rows, face) + if compact { 0 } else { 4 }),
        "Canvas" => node.num_arg(2).unwrap_or(160.0).clamp(1.0, 260.0) as i32 + if compact { 0 } else { 6 },
        "LogView" => {
            let header_height = if node.str_arg(1).is_some() { CHAR_H + 4 } else { 0 };
            array_len(node.args.first()).clamp(3, 10) as i32 * CHAR_H
                + header_height
                + if compact { 14 } else { 18 }
        }
        "Tabs" => {
            let inset = if compact { compact::TAB_PAGE_INSET } else { 10 };
            let inner = width - 2 * inset;
            children
                .iter()
                .map(|item| match item.args.get(2) {
                    Some(UiProp::Node(child)) => estimate_height(child, inner, face),
                    _ => column_height(item.children_arg(2), inner, 8, face),
                })
                .max()
                .map_or(
                    0,
                    |h| {
                        if compact {
                            compact::TAB_PAGE_EXTRA + (2 * inset + h).max(40)
                        } else {
                            44 + h
                        }
                    },
                )
        }
        "FormControl" => {
            16 + match node.args.get(1) {
                Some(UiProp::Node(input)) => {
                    estimate_height(input, width, face) + if compact { 4 } else { 0 }
                }
                _ => 0,
            }
        }
        "Form" => {
            let fields = column_height(node.children_arg(2), width, 8, face);
            let buttons = match node.args.get(1) {
                Some(UiProp::Node(buttons)) => estimate_height(buttons, width, face),
                _ => 0,
            };
            fields
                + buttons
                + if !compact {
                    6
                } else if fields > 0 && buttons > 0 {
                    8
                } else {
                    0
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
        Some(UiProp::Val(Value::Array(items))) => items.iter().map(|v| v.to_display_string()).collect(),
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

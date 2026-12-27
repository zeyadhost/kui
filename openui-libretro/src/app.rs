use crate::abi::{HEIGHT, WIDTH};
use crate::drivers::ps2::KeyEvent;
use crate::gfx::{
    controls::{compact, ControlInput, ControlStyle},
    typography::TextFace,
    win95::ChromeStyle,
    Framebuffer, Rect,
};
use crate::renderer::{render_node, HitKind, HitTarget, RenderCtx};
use crate::text_edit::TextEdit;
use openui_core::{eval::UiProp, KernelHost, Program, Runtime, StreamingParser, UiNode, Value};
use std::{collections::BTreeMap, fs::File, io::Read};

const MAX_SOURCE: u64 = openui_core::diagnostic::MAX_SOURCE_BYTES as u64;
const TOP: i32 = 52;
const VIEW: i32 = 384;
const MARGIN: i32 = 24;
const DOCUMENT: i32 = 65536;

#[derive(Default)]
struct Host {
    count: u32,
}

impl KernelHost for Host {
    fn query(&mut self, name: &str, _: &Value) -> Option<Value> {
        (name == "retro.count").then_some(Value::Num(self.count.into()))
    }
    fn syscall(&mut self, name: &str, _: &Value) -> Value {
        if name == "retro.increment" {
            self.count = self.count.saturating_add(1);
        }
        Value::Null
    }
}

// The shared renderer on this base edits TextField. Use Input's placeholder
// as a persistent label, keeping its fifth argument as the live binding.
fn fields(node: &mut UiNode) {
    if node.kind == "Input" && node.var_name_arg(4).is_some() {
        node.kind = "TextField".into();
        node.args = vec![node.args[1].clone(), node.args[4].clone()];
    }
    for prop in &mut node.args {
        match prop {
            UiProp::Node(n) => fields(n),
            UiProp::Nodes(nodes) => nodes.iter_mut().for_each(fields),
            _ => {}
        }
    }
}

#[derive(Default)]
pub struct App {
    pub pixels: Vec<u32>,
    program: Program,
    runtime: Runtime,
    host: Host,
    tabs: BTreeMap<String, String>,
    hits: Vec<HitTarget>,
    focus: Option<usize>,
    edit: TextEdit,
    scroll: i32,
    max_scroll: i32,
}

impl App {
    pub fn load(path: &str) -> Option<Self> {
        let mut text = String::new();
        File::open(path)
            .ok()?
            .take(MAX_SOURCE + 1)
            .read_to_string(&mut text)
            .ok()?;
        if text.len() as u64 > MAX_SOURCE {
            return None;
        }
        Self::parse(&text)
    }

    fn parse(text: &str) -> Option<Self> {
        let mut parser = StreamingParser::new();
        parser
            .push_chunk(text)
            .and_then(|_| parser.finish())
            .inspect_err(|e| eprintln!("OpenUI: {e}"))
            .ok()?;
        Self::start(parser.program)
    }

    fn start(program: Program) -> Option<Self> {
        let mut app = Self {
            program,
            // This host draws synchronously and has no desktop tool poll.
            runtime: Runtime::sampled(),
            ..Self::default()
        };
        app.draw()?;
        // Never jump past introductory text to reach a distant first field.
        if app
            .hits
            .first()
            .is_some_and(|h| h.rect.y + h.rect.h <= TOP + VIEW)
        {
            app.select(0);
            app.draw()?;
        }
        Some(app)
    }

    pub fn reset(&mut self) {
        // Recreate the initial state from the same parsed program, not the file.
        if let Some(fresh) = Self::start(self.program.clone()) {
            *self = fresh;
        }
    }

    fn current(&self) -> Option<&HitTarget> {
        self.focus.and_then(|i| self.hits.get(i))
    }

    fn select(&mut self, index: usize) {
        self.focus = (index < self.hits.len()).then_some(index);
        if let Some(hit) = self.current() {
            let r = hit.rect;
            if let HitKind::TextVar(name, _) = &hit.kind {
                self.edit
                    .reset(self.runtime.get_var(name).to_display_string().len());
            }
            let delta = (r.y - TOP - 20).min(0) + (r.y + r.h - TOP - VIEW).max(0);
            self.scroll = (self.scroll + delta).clamp(0, self.max_scroll);
        }
    }

    pub fn input(&mut self, event: KeyEvent) {
        use KeyEvent::*;
        match event {
            PageUp | PageDown => {
                let step = if event == PageDown {
                    VIEW - 32
                } else {
                    32 - VIEW
                };
                let new = (self.scroll + step).clamp(0, self.max_scroll);
                if new == self.scroll {
                    return;
                }
                self.scroll = new;
                // Never activate a hidden control after paging.
                self.focus = None;
            }
            Up | Down => {
                let n = self.hits.len();
                if n == 0 {
                    return;
                }
                let next = match (self.focus, event) {
                    (Some(i), Down) => (i + 1) % n,
                    (Some(i), _) => (i + n - 1) % n,
                    (None, Down) => self.hits.iter().position(|h| h.rect.y >= TOP).unwrap_or(0),
                    (None, _) => self
                        .hits
                        .iter()
                        .rposition(|h| h.rect.y + h.rect.h <= TOP + VIEW)
                        .unwrap_or(n - 1),
                };
                self.select(next);
            }
            _ => {
                let Some(kind) = self.current().map(|h| h.kind.clone()) else {
                    return;
                };
                match kind {
                    HitKind::TextVar(name, _) => {
                        let mut s = self.runtime.get_var(&name).to_display_string();
                        if !self.edit.key(&mut s, event, 1024) {
                            return;
                        }
                        if matches!(event, Char(_) | Delete | Backspace) {
                            self.runtime.set_var(&name, Value::Str(s));
                        }
                    }
                    HitKind::Action(mut steps) if event == Enter => {
                        // No direct @Syscall or external desktop actions in this host.
                        steps.retain(|s| matches!(s.name.as_str(), "Set" | "Reset" | "Run"));
                        if let Err(e) =
                            self.runtime
                                .run_actions(&steps, &self.program, &mut self.host)
                        {
                            eprintln!("OpenUI: {} after {} actions", e.diagnostic, e.completed);
                        }
                    }
                    HitKind::ToggleVar(name, value) if event == Enter => {
                        self.runtime.set_var(&name, Value::Bool(value));
                    }
                    HitKind::TabSelect { tab_group, value } if event == Enter => {
                        self.tabs.insert(tab_group, value);
                    }
                    HitKind::SliderVar {
                        var_name, min, max, ..
                    } if matches!(event, Left | Right) => {
                        let step = if event == Left { -1.0 } else { 1.0 };
                        let value = self.runtime.get_var(&var_name).as_f64();
                        self.runtime
                            .set_var(&var_name, Value::Num((value + step).clamp(min, max)));
                    }
                    _ => return,
                }
            }
        }
        self.draw();
    }

    fn draw(&mut self) -> Option<()> {
        // Only the visual tree crosses into the painter. No kernel declarations
        // are installed, no VM modules are loaded, and no disk state is saved.
        let mut root = self
            .runtime
            .evaluate(&self.program, &mut self.host)
            .inspect_err(|e| eprintln!("OpenUI: {e}"))
            .ok()?
            .root?;
        fields(&mut root);
        let style = ControlStyle::new(ChromeStyle::Compact, Default::default());
        let p = style.palette;
        // The back buffer is owned RAM. Never call present() on a host.
        let mut fb = unsafe { Framebuffer::new(std::ptr::null_mut(), WIDTH, HEIGHT, WIDTH * 4) };
        fb.set_text_face(TextFace::Compact);
        loop {
            fb.clear(p.face);
            let mut hits = Vec::new();
            let hit = self.current();
            let mut ctx = RenderCtx {
                fb: &mut fb,
                controls: style,
                input: ControlInput {
                    pointer: None,
                    press: None,
                    down: false,
                    focus: hit.map(|h| h.key.as_str()),
                },
                mouse_x: -1,
                mouse_y: -1,
                hits: &mut hits,
                modules: None,
                active_tabs: &self.tabs,
                ticks: 0,
                window_id: 0,
                focused_text: hit.and_then(|h| match &h.kind {
                    HitKind::TextVar(name, _) => Some((name.as_str(), &self.edit)),
                    _ => None,
                }),
            };
            // Keep all hit rectangles, including offscreen ones. The physical
            // framebuffer clips pixels, so no document-sized allocation is needed.
            let used = render_node(
                &mut ctx,
                &root,
                Rect::new(
                    MARGIN,
                    TOP - self.scroll,
                    WIDTH as i32 - MARGIN * 2,
                    DOCUMENT,
                ),
            );
            self.max_scroll = (used - VIEW).max(0);
            self.hits = hits;
            if self.scroll > self.max_scroll {
                self.scroll = self.max_scroll;
                continue;
            }
            break;
        }
        let title = if root.kind == "Window" {
            root.str_arg(0)
        } else {
            None
        };
        fb.fill_rect(0, 0, 640, TOP, p.face);
        fb.fill_rect(0, 0, 640, 36, p.title_active_l);
        fb.draw_text_clipped(
            MARGIN,
            10,
            460,
            title.unwrap_or("OpenUI"),
            p.title_text,
            true,
        );
        fb.draw_text(502, 10, "OpenUI   /   libretro", p.title_text, false);
        fb.fill_rect(0, TOP + VIEW, 640, HEIGHT as i32 - TOP - VIEW, p.face);
        style.rule(&mut fb, MARGIN, 448, 592);
        fb.draw_text(
            MARGIN,
            457,
            "Up / Down    Focus        A / Enter    Activate        L / R    Page",
            p.muted,
            false,
        );
        if self.max_scroll > 0 {
            let h = (VIEW * VIEW / (VIEW + self.max_scroll)).max(10);
            fb.fill_rect(628, TOP, 3, VIEW, compact::DIVIDER);
            fb.fill_rect(
                628,
                TOP + self.scroll * (VIEW - h) / self.max_scroll,
                3,
                h,
                p.accent,
            );
        }
        self.pixels = fb.back;
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyEvent::*;

    #[test]
    fn focus_scrolls_and_paging_clears_hidden_actions() {
        let spacers = "Text(\"line\"),".repeat(42);
        let mut app = App::parse(&format!(
            r#"$v = false
root = Column([Button("First", @Set($v, true)), {spacers} Toggle("Last", $v)])"#
        ))
        .unwrap();
        app.input(Down);
        assert!(app.scroll > VIEW);
        let r = app.current().unwrap().rect;
        assert!(r.y >= TOP && r.y + r.h <= TOP + VIEW);
        app.input(Enter);
        assert!(app.runtime.get_var("v").is_truthy());
        app.input(PageUp);
        app.input(Enter);
        assert!(app.runtime.get_var("v").is_truthy());
        app.input(PageUp);
        assert_eq!(app.scroll, 0);
    }

    #[test]
    fn introduction_stays_visible_until_focus_moves() {
        let spacers = "Text(\"line\"),".repeat(24);
        let mut app = App::parse(&format!(
            r#"$note = ""
root = Column([{spacers} TextField("Last", $note)])"#
        ))
        .unwrap();
        assert_eq!(app.scroll, 0);
        assert!(app.current().is_none());
        app.input(Down);
        assert!(app.scroll > 0);
        app.input(Char('x'));
        assert_eq!(app.runtime.get_var("note").to_display_string(), "x");
    }

    #[test]
    fn host_tools_are_local_and_direct_syscalls_are_ignored() {
        let mut app = App::parse(
            r#"op = Mutation("retro.increment", {})
root = Button("Local", Action([@Syscall("retro.increment", {}), @Run(op)]))"#,
        )
        .unwrap();
        app.input(Enter);
        assert_eq!(app.host.count, 1);
        app.reset();
        assert_eq!(app.host.count, 0);
    }
}

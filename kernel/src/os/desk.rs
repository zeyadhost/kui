//! Only native, user-triggered actions can buy a result. Each built-in has
//! a private OpenUI runtime and a read-only host over its in-memory snapshot.
//! Neither its inputs nor its rows are added to chat, logs or /resume.
use super::{
    desk_snapshot::{self, Row, Snapshot, Tool},
    desk_view,
    desktop::NativeControls,
    *,
};
use crate::gfx::controls::{ButtonRole, ControlState};
use crate::task;
use crate::ui::{
    renderer::{render_node, RenderCtx},
    text_edit::paint_field,
};
use openui_core::Runtime;

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Input(FieldView),
    Submit,
    Step(bool),
    Answers,
    Mark,
    Save,
}

pub(super) fn command(input: &str) -> Option<Tool> {
    match input {
        "/weather" => Some(Tool::Weather),
        "/help" => Some(Tool::Search),
        "/issues" => Some(Tool::Issues),
        _ => None,
    }
}

impl Tool {
    pub(super) fn slot(self) -> usize {
        match self {
            Self::Weather => 0,
            Self::Search | Self::Answers => 1,
            Self::Issues => 2,
        }
    }
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Weather => "Weather planner  -  Monid",
            Self::Search | Self::Answers => "Compiler assistant  -  Monid",
            Self::Issues => "Issue desk  -  Monid",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Self::Weather => "City or place",
            Self::Search | Self::Answers => {
                "Type a C diagnostic or keywords. Only this text is sent."
            }
            Self::Issues => "Public repository (owner/repo)",
        }
    }
}

pub(super) fn windows() -> [Desk; 3] {
    [Tool::Weather, Tool::Search, Tool::Issues].map(Desk::new)
}

struct Job {
    pid: u32,
    deadline: u64,
    tool: Tool,
}

struct Page {
    data: Snapshot,
    status: String,
    index: usize,
}

impl Page {
    fn sample(tool: Tool, reason: &str) -> Self {
        Self {
            data: desk_snapshot::sample(tool),
            status: format!("Sample  |  {reason}"),
            index: 0,
        }
    }
    fn response(tool: Tool, data: Snapshot) -> Self {
        let billed = data
            .charge
            .map(|v| format!("Charged $0.{v:06}"))
            .unwrap_or_else(|| "Charge not reported".into());
        let status = format!(
            "Verified $0.{:06}   |   {billed}   |   {} bytes{}",
            tool.price(),
            data.bytes,
            if data.rows.is_empty() {
                "   |   No results"
            } else {
                ""
            }
        );
        Self {
            data,
            status,
            index: 0,
        }
    }
}

pub(super) struct Desk {
    tool: Tool,
    input: String,
    edit: TextEdit,
    submitted: String,
    job: Option<Job>,
    page: Page,
    questions: Option<Page>,
    pub(super) answers_focused: bool,
    selected: u8,
    pub(super) notice: String,
}

impl Desk {
    fn new(tool: Tool) -> Self {
        Self {
            tool,
            input: String::new(),
            edit: TextEdit::default(),
            submitted: String::new(),
            job: None,
            page: Page::sample(tool, "Offline example. Enter submits one paid request."),
            questions: None,
            answers_focused: false,
            selected: 0,
            notice: String::new(),
        }
    }
    fn ready(&self) -> bool {
        let input = self.input.trim();
        self.job.is_none() && input != self.submitted && self.tool.valid(input)
    }
    fn can_answer(&self) -> bool {
        self.job.is_none()
            && matches!(self.page.data.rows.get(self.page.index),Some(Row::Question{count,..}) if *count>0)
    }
    fn start(&mut self, tool: Tool, input: &str) {
        self.answers_focused = false;
        self.notice.clear();
        if let Some(pid) = task::sched::monid_job(tool.flag(), input.as_bytes()) {
            self.job = Some(Job {
                pid,
                deadline: pic_pit::uptime_ms() + 45_000,
                tool,
            });
            self.page.status = format!(
                "Checking the fixed $0.{:06} price. One request, no retries.",
                tool.price()
            );
            self.page.data.rows.clear();
        } else {
            self.page = Page::sample(tool, "Could not start the Monid client.");
        }
    }
    fn submit(&mut self) {
        if !self.ready() {
            return;
        }
        let input = String::from(self.input.trim());
        self.submitted = input.clone();
        self.questions = None;
        self.selected = 0;
        self.start(self.tool, &input);
    }
    fn answers(&mut self) {
        self.answers_focused = false;
        if let Some(previous) = self.questions.take() {
            self.page = previous;
            return;
        }
        if !self.can_answer() {
            return;
        }
        let Row::Question { id, .. } = self.page.data.rows[self.page.index] else {
            return;
        };
        let sample = Page::sample(Tool::Answers, "Example answers. No request sent.");
        self.questions = Some(core::mem::replace(&mut self.page, sample));
        // The sample IDs never leave the machine.
        if self.questions.as_ref().is_some_and(|p| p.data.bytes > 0) {
            self.start(Tool::Answers, &id.to_string());
        }
    }
    pub(super) fn poll(&mut self) {
        let Some(job) = &mut self.job else {
            return;
        };
        let Some(result) = task::take_job(job.pid) else {
            if job.deadline != 0 && pic_pit::uptime_ms() >= job.deadline {
                task::kill_user(job.pid);
                job.deadline = 0;
            }
            return;
        };
        let tool = job.tool;
        self.page = if job.deadline == 0 {
            Page::sample(tool, "Timed out. Check Monid runs before retrying.")
        } else if result.status != 0 {
            let error = core::str::from_utf8(&result.err)
                .ok()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Request failed. Check Monid runs.")
                .replace('\n', " ");
            Page::sample(tool, &error)
        } else if let Some(snapshot) = core::str::from_utf8(&result.out)
            .ok()
            .and_then(|text| desk_snapshot::parse(tool, text))
        {
            Page::response(tool, snapshot)
        } else {
            Page::sample(tool, "Malformed result. Check Monid runs.")
        };
        self.job = None;
    }

    fn step(&mut self, next: bool) {
        let n = self.page.data.rows.len();
        if n == 0 {
            return;
        }
        self.answers_focused = false;
        let step = if self.tool == Tool::Weather { 4 } else { 1 };
        if !next {
            self.page.index = self.page.index.saturating_sub(step);
        } else if self.page.index + step < n {
            self.page.index += step;
        }
    }
    fn action(&mut self, action: Action, x: i32) -> Option<String> {
        if self.job.is_some() {
            return None;
        }
        self.answers_focused = false;
        match action {
            Action::Input(view) => self.edit.click(&self.input, view, x),
            Action::Submit => self.submit(),
            Action::Step(next) => self.step(next),
            Action::Answers if self.tool == Tool::Search => self.answers(),
            Action::Mark
                if self.tool == Tool::Issues && self.page.index < self.page.data.rows.len() =>
            {
                self.selected ^= 1 << self.page.index;
                self.notice.clear();
            }
            Action::Save if self.tool == Tool::Issues && self.page.data.bytes > 0 => {
                return desk_snapshot::worklist(
                    &self.submitted,
                    &self.page.data.rows,
                    self.selected,
                );
            }
            _ => {}
        }
        None
    }

    fn key(&mut self, key: KeyEvent, rt: &mut Runtime) -> Option<Action> {
        use KeyEvent::*;
        if self.job.is_some() {
            return None;
        }
        match key {
            Enter if self.answers_focused => return Some(Action::Answers),
            Enter => return Some(Action::Submit),
            Tab if self.tool == Tool::Issues => return Some(Action::Mark),
            Tab if self.tool == Tool::Search => {
                self.answers_focused =
                    !self.answers_focused && (self.can_answer() || self.questions.is_some());
            }
            PageDown if self.tool == Tool::Issues => return Some(Action::Save),
            Up | Down | PageUp | PageDown if self.tool == Tool::Weather => {
                let (name, step, lo, hi) = if matches!(key, Up | Down) {
                    ("heat", 1., -10., 50.)
                } else {
                    ("rain", 5., 0., 100.)
                };
                let value = rt.get_var(name).as_f64()
                    + if matches!(key, Up | PageUp) {
                        step
                    } else {
                        -step
                    };
                rt.set_var(name, Value::Num(value.clamp(lo, hi)));
            }
            Up | PageUp => return Some(Action::Step(false)),
            Down | PageDown => return Some(Action::Step(true)),
            Char(c) if !(' '..='~').contains(&c) => {}
            _ => {
                self.answers_focused = false;
                let old = self.input.clone();
                self.edit.key(&mut self.input, key, 96);
                if old != self.input {
                    self.notice.clear();
                    self.selected = 0;
                    self.questions = None;
                    self.submitted.clear();
                    self.page = Page::sample(
                        self.tool,
                        if self.input.is_empty() || self.tool.valid(self.input.trim()) {
                            "Enter sends only the field above. No automatic retries."
                        } else {
                            "Check the input. Use owner/repo for a public repository."
                        },
                    );
                }
            }
        }
        None
    }
    pub(super) fn draw(
        &self,
        fb: &mut Framebuffer,
        body: Rect,
        c: &mut NativeControls,
        active: bool,
        win: &mut OsWindow,
    ) {
        let p = c.style.palette;
        let pad = compact::DIALOG_PAD;
        let (x, y, w) = (body.x + pad, body.y + pad, body.w - 2 * pad);
        let bottom = body.y + body.h - pad;
        let editing = active && self.job.is_none() && !self.answers_focused;
        let field = Rect::new(x, y, w - 190, 34);
        c.style.field(
            fb,
            field,
            ControlState {
                focused: editing,
                ..Default::default()
            },
        );
        let view = paint_field(
            fb,
            field,
            &self.input,
            p.text,
            c.style.edit_colors(),
            editing.then_some(&self.edit),
            pic_pit::uptime_ms() / 400 % 2 == 0,
        );
        if self.input.is_empty() {
            fb.draw_text_clipped(
                x + 13,
                y + 9,
                field.w - 19,
                self.tool.hint(),
                p.muted,
                false,
            );
        }
        c.add(fb, field, "desk-input", HitKind::Desk(Action::Input(view)));
        let label = match self.tool {
            Tool::Weather => "Forecast  $0.000950",
            Tool::Issues => "Load  $0.000150",
            _ => "Search  $0.000150",
        };
        c.button(
            fb,
            Rect::new(x + w - 182, y, 182, 34),
            label,
            "desk-submit",
            ButtonRole::Primary,
            self.ready().then_some(HitKind::Desk(Action::Submit)),
        );
        fb.draw_text_clipped(x, y + 46, w, &self.page.status, p.text, false);
        let rows = &self.page.data.rows;
        if rows.is_empty() {
            let msg = if self.job.is_some() {
                "Waiting for Monid..."
            } else if self.questions.is_some() {
                if self.answers_focused {
                    "No answers. Enter returns to questions."
                } else {
                    "No answers. Tab then Enter returns to questions."
                }
            } else {
                "No results. Edit the field to try another request."
            };
            fb.draw_text_clipped(x, y + 94, w, msg, c.style.bright(), true);
            return;
        }
        let mut view = desk_view::View {
            snapshot: &self.page.data,
            index: self.page.index,
            selected: self.selected,
        };
        let top = y + 78;
        let bounds = Rect::new(x, top, w, bottom - top - 48);
        let root = win
            .runtime
            .evaluate(&win.parser.program, &mut view)
            .ok()
            .and_then(|v| v.root);
        if let Some(root) = root {
            let mut ctx = RenderCtx {
                fb,
                controls: c.style,
                input: c.input,
                mouse_x: 0,
                mouse_y: 0,
                hits: &mut c.hits,
                modules: None,
                active_tabs: &BTreeMap::new(),
                ticks: 0,
                window_id: win.id,
                focused_text: None,
            };
            render_node(&mut ctx, &root, bounds);
        } else {
            fb.draw_text_clipped(x, top, w, "Could not render this snapshot.", p.err, false);
        }
        let row = bottom - 32;
        let step = if self.tool == Tool::Weather { 4 } else { 1 };
        for (next, dx, label, enabled) in [
            (false, 0, "Previous", self.page.index > 0),
            (true, 100, "Next", self.page.index + step < rows.len()),
        ] {
            c.button(
                fb,
                Rect::new(x + dx, row, 92, 32),
                label,
                label,
                ButtonRole::Normal,
                enabled.then_some(HitKind::Desk(Action::Step(next))),
            );
        }
        match self.tool {
            Tool::Weather => {
                fb.draw_text_clipped(
                    x + 208,
                    row + 8,
                    w - 208,
                    "Up / Down: high     PgUp / PgDn: rain     Filters are free",
                    p.muted,
                    false,
                );
            }
            Tool::Search | Tool::Answers => {
                let label = if self.questions.is_some() {
                    "Back to questions"
                } else if self.page.data.bytes == 0 {
                    "Sample answers"
                } else {
                    "Answers  $0.000150"
                };
                let role = if self.answers_focused {
                    ButtonRole::Primary
                } else {
                    ButtonRole::Normal
                };
                fb.draw_text_clipped(
                    x + 206,
                    row + 8,
                    w - 410,
                    if self.answers_focused {
                        "Enter confirms"
                    } else {
                        "Tab to select"
                    },
                    p.muted,
                    false,
                );
                c.button(
                    fb,
                    Rect::new(x + w - 192, row, 192, 32),
                    label,
                    "desk-answer",
                    role,
                    (self.can_answer() || self.questions.is_some())
                        .then_some(HitKind::Desk(Action::Answers)),
                );
            }
            Tool::Issues => {
                let label = if self.selected & (1 << self.page.index) != 0 {
                    "Remove  (Tab)"
                } else {
                    "Shortlist  (Tab)"
                };
                c.button(
                    fb,
                    Rect::new(x + 202, row, 146, 32),
                    label,
                    "desk-mark",
                    ButtonRole::Normal,
                    Some(HitKind::Desk(Action::Mark)),
                );
                c.button(
                    fb,
                    Rect::new(x + w - 200, row, 200, 32),
                    "Review save  (PgDn)",
                    "desk-save",
                    ButtonRole::Normal,
                    (self.selected != 0 && self.page.data.bytes > 0)
                        .then_some(HitKind::Desk(Action::Save)),
                );
                if !self.notice.is_empty() {
                    fb.draw_text_clipped(x, row - 23, w, &self.notice, p.text, false);
                }
            }
        }
    }
}

impl KuiOs {
    pub(super) fn desk_key(&mut self, key: KeyEvent) -> bool {
        let Some(id) = self.active_id() else {
            return false;
        };
        let Some(win) = self.shell.wm.windows.iter_mut().find(|w| w.id == id) else {
            return false;
        };
        let WindowKind::Desk(tool) = win.kind else {
            return false;
        };
        if win.review.is_some() {
            return self.review_key(key);
        }
        match key {
            KeyEvent::Escape => self.close(id),
            KeyEvent::F2 | KeyEvent::F3 | KeyEvent::F5 | KeyEvent::Super => return false,
            _ => {
                if let Some(action) = self.desks[tool.slot()].key(key, &mut win.runtime) {
                    self.desk_action(id, action, 0);
                }
            }
        }
        true
    }
    pub(super) fn desk_action(&mut self, id: usize, action: Action, x: i32) {
        let Some(win) = self.shell.wm.windows.iter_mut().find(|w| w.id == id) else {
            return;
        };
        let WindowKind::Desk(tool) = win.kind else {
            return;
        };
        if win.review.is_some() {
            return;
        }
        let Some(md) = self.desks[tool.slot()].action(action, x) else {
            return;
        };
        let token = self
            .state
            .approvals
            .interaction_id("desk.worklist", &Value::Str(md.clone()));
        win.review = Some(mutations::Review::worklist(token, md));
        self.shell.control_hits = None;
        self.shell.wm.control_focus = None;
        self.shell.wm.pressed = None;
    }
}

// Separate from the virtual FsWrite target. Create a regular user-owned file
// exclusively, never follow a symlink or replace another user's document.
pub(super) fn write_worklist(text: &str) -> String {
    let path = "/home/worklist.md";
    let result = crate::home::with(|fs| {
        let file = fs.open(path, 1 | 64 | 128, 0o600, 1000)?;
        let written = fs.write(&file, text.as_bytes());
        drop(file);
        if written != Ok(text.len() as i64) {
            let _ = fs.remove(path, false, 1000);
            return Err(-5);
        }
        fs.sync()?;
        Ok(fs.status())
    });
    match result {
        Ok(mode) => format!("Saved {path} ({mode})"),
        Err(-17) => "worklist.md already exists. Rename it in Files first.".into(),
        Err(_) => "Could not verify the save. Check home storage.".into(),
    }
}

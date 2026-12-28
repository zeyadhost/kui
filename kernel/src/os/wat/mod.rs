//! The native Wat host. The remote side receives four projected fields.
//! Only the terminal snapshot supplies a command or argument.
mod view;
use super::{gateway, terminal, KeyEvent, KuiOs, WindowKind};
use crate::{arch::pic_pit, home};
use alloc::{format, string::String};
use openui_core::wat::{self, Card, Facts, Fix};
use zeroize::Zeroize;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Action {
    Review,
    Approve,
    Back,
    Guide,
    Sent,
    Close,
}
#[derive(Copy, Clone, PartialEq, Eq)]
enum Page {
    Card,
    Review,
    Guide,
    Sent,
}

const GUIDE: &str = "/home/.wat-guide";
#[derive(Default)]
struct Guide([u32; 3]);
impl Guide {
    fn load(fs: &mut home::Tree) -> home::Result<Self> {
        match fs.stat(GUIDE, 0) {
            Err(-2) => return Ok(Self::default()),
            Ok((_, 0o100600, 0, 0, n, _, 1)) if n <= 48 => {}
            _ => return Err(-13),
        }
        let bytes = fs.bytes(GUIDE, 0, false)?;
        let mut fields = core::str::from_utf8(&bytes)
            .map_err(|_| -22i64)?
            .split_ascii_whitespace();
        if fields.next() != Some("WAT1") {
            return Err(-22);
        }
        let mut counts = [0; 3];
        for count in &mut counts {
            *count = fields.next().and_then(|s| s.parse().ok()).ok_or(-22i64)?;
        }
        if fields.next().is_some() {
            return Err(-22);
        }
        Ok(Self(counts))
    }

    fn note(fix: Fix) -> home::Result<Self> {
        let slot = match fix {
            Fix::Create => 0,
            Fix::Retry => 1,
            Fix::Correct => 2,
            _ => return Err(-22),
        };
        home::with(|fs| {
            let mut guide = Self::load(fs)?;
            guide.0[slot] = guide.0[slot].saturating_add(1);
            let [a, b, c] = guide.0;
            let bytes = format!("WAT1 {a} {b} {c}\n");
            // All records grow monotonically, no truncate or unlink. Private,
            // single-link metadata was checked under this same home lock.
            let file = fs.open(GUIDE, 1 | 64, 0o600, 0)?;
            if fs.write(&file, bytes.as_bytes())? != bytes.len() as i64 {
                return Err(-5);
            }
            fs.sync()?;
            Ok(guide)
        })
    }
}

struct Plan {
    fix: Fix,
    command: String,
    target: String,
    cwd: String,
    epoch: u64,
}

fn folder(path: &str, create: bool) -> home::Result<Fix> {
    home::with(|fs| {
        if fs.walk("/", path, 1000, false)? != path {
            return Err(-13);
        }
        match fs.stat(path, 1000) {
            Err(-2) => {
                if create {
                    fs.mkdir(path, 0o700, 1000)?;
                }
                Ok(Fix::Create)
            }
            Ok((_, mode, ..)) if !create && mode & 0o170000 == 0o040000 => Ok(Fix::Retry),
            _ => Err(-13),
        }
    })
}

impl Plan {
    fn new(f: &mut terminal::Failure, epoch: u64) -> Self {
        let mut plan = Self {
            fix: Fix::Explain,
            command: String::new(),
            target: String::new(),
            cwd: String::new(),
            epoch,
        };
        if let Some(path) = wat::directory(&f.line, &f.cwd) {
            if let Ok(fix) = folder(&path, false) {
                plan.fix = fix;
                plan.target = path;
            }
        } else if let Some(cmd) = wat::correction(&f.line) {
            if f.tail.contains("Command not found. Try ls /bin.") {
                plan.fix = Fix::Correct;
                plan.target = cmd.into();
            }
        }
        if plan.fix != Fix::Explain {
            plan.command = core::mem::take(&mut f.line);
            plan.cwd = core::mem::take(&mut f.cwd);
        }
        f.line.zeroize();
        f.tail.zeroize();
        f.cwd.zeroize();
        plan
    }

    fn execute(&self, tty: &mut terminal::Terminal) -> Result<(), &'static str> {
        if self.epoch != tty.wat_epoch() || !tty.wat_ready(&self.cwd) {
            return Err("Terminal changed. Run the command again to start a fresh review.");
        }
        let line = match self.fix {
            Fix::Correct if wat::correction(&self.command) == Some(self.target.as_str()) => {
                &self.target
            }
            Fix::Create | Fix::Retry
                if wat::directory(&self.command, &self.cwd).as_deref() == Some(&self.target) =>
            {
                if folder(&self.target, self.fix == Fix::Create) != Ok(self.fix) {
                    return Err("The folder changed or is unavailable. Nothing was replayed.");
                }
                &self.command
            }
            _ => return Err("No matching repair."),
        };
        if !tty.wat_submit(&self.cwd, line) {
            return Err(if self.fix == Fix::Create {
                "Folder created. Terminal could not accept the retry."
            } else {
                "Terminal is busy. Nothing was replayed."
            });
        }
        Ok(())
    }
}

pub(super) struct Panel {
    plan: Plan,
    facts: Facts,
    card: Card,
    page: Page,
    guide: Option<Guide>,
    source: &'static str,
    requested: bool,
    waiting: bool,
    started: bool,
    deadline: u64,
    outcome: Option<&'static str>,
    pub(super) running: bool,
    success: bool,
    fixed_at: Option<u64>,
}

impl Panel {
    fn open(mut f: terminal::Failure, epoch: u64, paired: bool) -> Self {
        let facts = Facts::new(&f.line, f.status, &f.tail);
        let plan = Plan::new(&mut f, epoch);
        let mut p = Self {
            plan,
            facts,
            card: Card::default(),
            page: Page::Card,
            guide: home::with(Guide::load).ok(),
            source: "Sample",
            requested: false,
            waiting: false,
            started: false,
            deadline: pic_pit::uptime_ms() + 125_000,
            outcome: None,
            running: false,
            success: false,
            fixed_at: None,
        };
        // Only the existing trusted guest client may read a provider key.
        // Do not send terminal context to the serial bridge or to Run.
        let provider = if paired {
            Some(("wat", "Gateway"))
        } else if home::with(|fs| Ok(fs.stat("/home/.kui-keys/nebius", 0).is_ok())).unwrap_or(false)
        {
            Some(("wat-nebius", "Nebius"))
        } else {
            None
        };
        if let Some((cmd, label)) = provider {
            if gateway::launch(cmd, p.facts.prompt(p.plan.fix).into_bytes()) {
                p.requested = true;
                p.waiting = true;
                p.source = label;
            } else {
                p.fallback("Sample / client busy");
            }
        } else {
            p.fallback("Sample / offline");
        }
        p
    }

    fn fallback(&mut self, source: &'static str) {
        self.card = wat::sample(self.plan.fix, &self.facts);
        self.source = source;
        self.waiting = false;
        crate::serial_println!("wat: sample ready");
    }

    fn receive(&mut self, line: &str) {
        if !self.waiting {
            return;
        }
        match line {
            "KUI_BEGIN" if !self.started => self.started = true,
            "KUI_END" if self.started && self.card.complete(self.plan.fix) => {
                self.waiting = false;
                crate::serial_println!("wat: guarded model card ready");
            }
            "EXIT" => self.fallback("Sample / stream stopped"),
            _ if line.starts_with("KUI_ERR:") => self.fallback("Sample / request failed"),
            _ => {
                if !self.started
                    || line
                        .strip_prefix("OUI:")
                        .and_then(|s| self.card.push(s, self.plan.fix))
                        .is_none()
                {
                    self.fallback("Sample / invalid card");
                } else if !self.card.title.is_empty() {
                    crate::serial_println!("wat: drawing model card");
                }
            }
        }
    }
    fn ready(&self) -> bool {
        !self.waiting
            && self.outcome.is_none()
            && self.plan.fix != Fix::Explain
            && self.card.complete(self.plan.fix)
    }
    fn back(&mut self) {
        if self.page == Page::Review {
            crate::serial_println!("wat: cancelled");
        }
        self.page = Page::Card;
    }
}

impl KuiOs {
    pub(super) fn poll_wat(&mut self) {
        // Drain even when the old panel has closed. Late frames can never
        // become Run windows or mutate the next panel.
        for line in gateway::take_cards() {
            if let Some(p) = &mut self.wat {
                p.receive(&line);
            }
        }
        if let Some(p) = &mut self.wat {
            if p.waiting && pic_pit::uptime_ms() >= p.deadline {
                p.fallback("Sample / timed out");
            }
            if p.running {
                if let Some(status) = self.terminal.wat_result() {
                    p.running = false;
                    crate::serial_println!("wat: replay exit {}", status);
                    p.success = status == 0;
                    if p.success && p.fixed_at.is_none() {
                        p.fixed_at = Some(pic_pit::uptime_ms());
                    }
                    p.outcome = Some(if status != 0 {
                        "The command failed again. Check Terminal before trying another fix."
                    } else if let Ok(guide) = Guide::note(p.plan.fix) {
                        p.guide = Some(guide);
                        "Command completed. Your field guide has been updated."
                    } else {
                        "Command completed. Could not save the field guide."
                    });
                    // Closing the card does not cancel an already approved command.
                    if !self.shell.wm.windows.iter().any(|w| w.kind == WindowKind::Wat) {
                        self.wat = None;
                    }
                }
            }
        }
        if let Some(failure) = self.terminal.take_wat() {
            if let Some(id) = self
                .shell.wm
                .windows
                .iter()
                .find(|w| w.kind == WindowKind::Wat)
                .map(|w| w.id)
            {
                self.close(id);
            }
            self.wat = Some(Panel::open(
                failure,
                self.terminal.wat_epoch(),
                self.gateway_key.is_some(),
            ));
            self.open_shell(WindowKind::Wat);
        }
    }

    pub(super) fn wat_key(&mut self, key: KeyEvent) -> bool {
        let Some(id) = self.active_id().filter(|id| {
            self.shell.wm
                .windows
                .iter()
                .any(|w| w.id == *id && w.kind == WindowKind::Wat)
        }) else {
            return false;
        };
        if key == KeyEvent::Escape {
            if let Some(p) = &mut self.wat {
                if p.page != Page::Card {
                    p.back();
                    return true;
                }
            }
            self.close(id);
            return true;
        }
        // Enter repeat, typed text and keyboard focus cannot approve.
        !matches!(
            key,
            KeyEvent::F3 | KeyEvent::F2 | KeyEvent::Super | KeyEvent::F5
        )
    }

    pub(super) fn wat_action(&mut self, id: usize, a: Action) {
        if self.active_id() != Some(id)
            || !self
                .shell.wm
                .windows
                .iter()
                .any(|w| w.id == id && w.kind == WindowKind::Wat)
        {
            return;
        }
        if a == Action::Close {
            self.close(id);
            return;
        }
        let Some(p) = &mut self.wat else { return };
        match (p.page, a) {
            (Page::Card, Action::Review) if p.ready() => {
                p.page = Page::Review;
                crate::serial_println!("wat: review");
            }
            (Page::Review, Action::Approve) if p.ready() => {
                p.back_after_approval(&mut self.terminal);
            }
            (Page::Card, Action::Guide) => {
                p.page = Page::Guide;
                if let Some(Guide([a, b, c])) = &p.guide {
                    crate::serial_println!("wat: guide mkdir={} retry={} typo={}", a, b, c);
                }
            }
            (Page::Card, Action::Sent) => p.page = Page::Sent,
            (_, Action::Back) => p.back(),
            _ => {}
        }
    }
}
impl Panel {
    fn back_after_approval(&mut self, tty: &mut terminal::Terminal) {
        self.page = Page::Card;
        self.outcome = Some(match self.plan.execute(tty) {
            Ok(()) => {
                self.running = true;
                crate::serial_println!("wat: approved");
                "Waiting for Terminal..."
            }
            Err(e) => e,
        });
    }
}

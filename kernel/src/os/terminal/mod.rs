//! Desktop end of the raw and canonical TTY. The userspace shell supplies
//! running PIDs for display and input routing.
mod raw;
use crate::ui::terminal::vt;
use crate::input::KeyEvent;
use crate::task::sched::tty::{self, protocol::*};
use crate::{
    drivers::data::Volume,
    gfx::{typography::TextFace, Framebuffer, Rect},
    task,
    ui::text_edit::{paint_field, TextEdit},
};
use alloc::{
    collections::VecDeque,
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

type Disk = Result<&'static Volume, &'static str>;
const BUILTINS: &[&str] = &[
    "login", "guest", "runas", "standby", "recover", "give", "mount", "umount", "sync", "help", "clear", "pwd", "cd", "ls", "ps", "jobs",
    "fg", "bg", "kill", "status", "history", "wat", "exit",
];
const NORMAL: u32 = 0xe1e7ea;
const PROMPT: u32 = 0x83c7ab;
const ERROR: u32 = 0xffab98;
const DIM: u32 = 0x9eb8ca;

struct Job {
    partial: String,
    pids: Vec<u32>,
    results: Vec<Option<task::sched::JobOutput>>,
    background: bool,
    line: String,
}
impl Job {
    fn id(&self) -> u32 {
        self.pids[0]
    }
    fn stop(&self) {
        for &pid in &self.pids {
            task::kill_user(pid);
        }
    }
}

pub(super) struct Failure {
    pub line: String,
    pub cwd: String,
    pub status: u8,
    pub tail: String,
}

#[derive(Default)]
struct Wat {
    epoch: u64,
    failure: Option<Failure>,
    requested: bool,
    replay: bool,
    result: Option<u8>,
    completed: Option<u8>,
    interactive: bool,
    tail: VecDeque<u8>,
}

impl Wat {
    // Never scrape scrollback, stdout, interactive sessions or background jobs.
    // Only a short stderr tail survives until the shell reports its status.
    fn clear_tail(&mut self) {
        use zeroize::Zeroize;
        self.tail.make_contiguous().zeroize();
        self.tail.clear();
    }

    fn diagnostic(&mut self, bytes: impl Iterator<Item = u8>) {
        if !self.interactive {
            for b in bytes {
                if self.tail.len() == 512 {
                    self.tail.pop_front();
                }
                self.tail.push_back(if b.is_ascii() { b } else { b' ' });
            }
        }
    }

    fn finish(&mut self, line: &str, cwd: &str, status: u8) {
        use openui_core::wat::{correction, directory, Facts};
        if core::mem::take(&mut self.replay) {
            self.result = Some(status);
        }
        if status != 0 {
            // Discard arbitrary operands and output before retaining a record.
            let tail = core::str::from_utf8(self.tail.make_contiguous()).unwrap_or("");
            let facts = Facts::new(line, status, tail);
            let safe = correction(line).is_some() || directory(line, cwd).is_some();
            self.failure = Some(Failure {
                line: if safe { line } else { facts.verb }.into(),
                cwd: if safe { cwd.into() } else { String::new() },
                status,
                tail: facts.diagnostic.into(),
            });
        }
        self.clear_tail();
    }
}

pub(super) struct Terminal {
    shell: Option<u32>,
    reader: Option<u32>,
    size: [u16; 4],
    prompt: String,
    scratch: Vec<(bool, u8)>,
    last_line: String,
    cwd: String,
    input: String,
    edit: TextEdit,
    pending: VecDeque<KeyEvent>,
    history: VecDeque<String>,
    recall: Option<usize>,
    draft: String,
    lines: VecDeque<(u32, String)>,
    scroll: usize,
    jobs: Vec<Job>,
    screens: Vec<(u32, vt::Screen)>,

    status: u8,
    wat: Wat,
    autostart: Option<&'static str>,
}

impl Terminal {
    pub fn new() -> Self {
        Self {
            shell: None,
            reader: None,
            size: [24, 80, 0, 0],
            prompt: String::new(),
            scratch: Vec::new(),
            last_line: String::new(),
            cwd: "/".into(),
            input: String::new(),
            edit: TextEdit::default(),
            pending: VecDeque::new(),
            history: VecDeque::new(),
            recall: None,
            draft: String::new(),
            lines: VecDeque::new(),
            scroll: 0,
            jobs: Vec::new(),
            screens: Vec::new(),

            status: 0,
            wat: Wat::default(),
            autostart: None,
        }
    }
    pub fn wat_epoch(&self) -> u64 {
        self.wat.epoch
    }

    pub fn wat_ready(&self, cwd: &str) -> bool {
        self.shell.is_some()
            && self.reader == self.shell
            && self.foreground().is_none()
            && self.cwd == cwd
            && self.input.is_empty()
            && self.pending.is_empty()
            && !self.wat.replay
    }

    pub fn take_wat(&mut self) -> Option<Failure> {
        if !self.wat.requested || !self.wat_ready(&self.cwd) {
            return None;
        }
        self.wat.requested = false;
        self.wat.failure.take()
    }

    pub fn wat_result(&mut self) -> Option<u8> {
        self.wat.result.take()
    }

    // Only the host's reviewed actions reach this path. Limit replay to the
    // boot shell's builtins even if a future caller passes arbitrary text.
    pub fn wat_submit(&mut self, cwd: &str, line: &str) -> bool {
        if !self.wat_ready(cwd)
            || !(matches!(line, "ls" | "pwd" | "ps" | "help" | "jobs")
                || openui_core::wat::directory(line, cwd).is_some())
        {
            return false;
        }
        let Some(shell) = self.shell else { return false };
        if !tty::submit(shell, Some(format!("{line}\n").as_bytes())) {
            return false;
        }
        self.reader = None;
        self.shell_line(line);
        self.wat.result = None;
        self.wat.replay = true;
        true
    }

    fn shell_line(&mut self, line: &str) {
        self.wat.epoch = self.wat.epoch.wrapping_add(1);
        self.wat.requested = false;
        self.wat.interactive = false;
        self.wat.clear_tail();
        self.print(PROMPT, &format!("{}{}", self.prompt, line));
        self.prompt.clear();
        self.last_line = line.into();
        if !line.trim().is_empty() && self.history.back().map(String::as_str) != Some(line) {
            if self.history.len() == 64 {
                self.history.pop_front();
            }
            self.history.push_back(line.into());
        }
    }

    /// Queue a shell command exactly as if the user typed it. Keystrokes wait
    /// in the same pending queue used while the shell is still starting.
    pub fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            if self.pending.len() >= MAX_LINE {
                break;
            }
            self.pending.push_back(if ch == '\n' { KeyEvent::Enter } else { KeyEvent::Char(ch) });
        }
    }

    pub fn launch_command(&mut self, line: &'static str) {
        if self.foreground().is_some() || !self.input.is_empty() || !self.pending.is_empty() {
            self.print(DIM, "Terminal is busy. Finish the current command first.");
        } else if self.shell.is_some() {
            self.autostart = Some(line);
        }
    }

    pub fn start(&mut self) {
        if self.shell.is_some() {
            return;
        }
        self.shell = crate::boot_asset(b"sh.elf")
            .and_then(|image| {
                task::sched::spawn_terminal(
                    &[task::Stage {
                        image,
                        argv: vec!["/bin/sh"],
                    }],
                    Vec::new(),
                    None,
                    tty::Binding {
                        shell: true,
                        size: self.size,
                        input: true,
                        output: true,
                    },
                )
            })
            .map(|p| p[0]);
        if self.shell.is_none() {
            self.print(ERROR, "Cannot start /bin/sh")
        }
    }
    fn stream(&mut self, bytes: &[(bool, u8)], job: Option<usize>) {
        if job.is_none_or(|i| !self.jobs[i].background) {
            if job.is_some() && bytes.iter().any(|&(_, b)| b == 27) {
                self.wat.interactive = true;
                self.wat.clear_tail();
            }
            self.wat.diagnostic(bytes.iter().filter_map(|&(err, b)| err.then_some(b)));
        }
        for &(err, b) in bytes {
            if let Some(i) = job {
                let id = self.jobs[i].id();
                if b == 27 && !self.screens.iter().any(|(pid, _)| *pid == id) {
                    let mut screen = vt::Screen::new(self.size[1] as usize, self.size[0] as usize);
                    for b in core::mem::take(&mut self.jobs[i].partial).bytes() {
                        screen.feed(b)
                    }
                    self.screens.push((id, screen));
                }
                if let Some((_, screen)) = self.screens.iter_mut().find(|(pid, _)| *pid == id) {
                    screen.feed(b);
                    if !screen.active {
                        self.finish_screen(id);
                    }
                    continue;
                }
            }
            let line = match job {
                None => &mut self.prompt,
                Some(i) => &mut self.jobs[i].partial,
            };
            match b {
                b'\n' => {}
                b'\r' => {
                    line.clear();
                    continue;
                }
                b'\t' => line.push_str("    "),
                32..=126 => line.push(b as char),
                _ => continue,
            }
            if b == b'\n' || line.len() >= 1024 {
                let row = core::mem::take(line);
                self.print(
                    if err { ERROR } else { NORMAL },
                    if row.is_empty() { "\n" } else { &row },
                );
            }
        }
    }
    fn print(&mut self, color: u32, text: &str) {
        for line in text.lines() {
            if self.lines.len() == 512 {
                self.lines.pop_front();
            }
            let clean: String = line
                .chars()
                .map(|c| if c.is_ascii_graphic() { c } else { ' ' })
                .collect();
            // Bound scrollback even for output with no newlines.
            if clean.is_empty() {
                self.lines.push_back((color, clean));
            } else {
                for i in (0..clean.len()).step_by(1024) {
                    if self.lines.len() == 512 {
                        self.lines.pop_front();
                    }
                    self.lines
                        .push_back((color, clean[i..(i + 1024).min(clean.len())].into()));
                }
            }
        }
    }
    fn foreground(&self) -> Option<&Job> {
        self.jobs.iter().find(|j| !j.background)
    }
    pub fn poll(&mut self, disk: Disk) -> bool {
        let Some(shell) = self.shell else {
            return false;
        };
        let mut bytes = core::mem::take(&mut self.scratch);
        bytes.clear();
        bytes.reserve(4096);
        // Claim the request before draining, so its preceding writes are visible
        // even when the shell runs on another CPU between these operations.
        let request = tty::request(shell);
        self.reader = tty::drain(shell, self.size, &mut bytes).then_some(shell);
        self.stream(&bytes, None);
        if let Some(result) = task::take_job(shell) {
            self.stream(&result.tail, None);
            self.shell = None;
            if result.status == 0 {
                return true;
            }
            self.print(ERROR, &format!("/bin/sh exited ({})", result.status));
            self.stop_jobs();
            return false;
        }
        if let Some((op, payload)) = request {
            self.status = 0;
            if let Err(e) = self.service(op, &payload, disk) {
                self.wat.diagnostic(e.bytes());
                self.print(ERROR, e);
                self.status = 1;
            }
            if op == WATCH || self.foreground().is_none() {
                tty::reply(shell, self.status)
            }
        }

        for i in (0..self.jobs.len()).rev() {
            for j in 0..self.jobs[i].pids.len() {
                let pid = self.jobs[i].pids[j];
                bytes.clear();
                if let Some(reader) = tty::drain_job(pid, self.size, &mut bytes) {
                    if self.jobs[i].background {
                        // A background reader waits for fg while the shell
                        // keeps exclusive access to interactive keystrokes.
                        tty::suspend(&self.jobs[i].pids, true);
                        self.print(
                            DIM,
                            &format!("[{}] stopped  {}", self.jobs[i].id(), self.jobs[i].line),
                        );
                    } else {
                        self.wat.interactive = true;
                        self.wat.clear_tail();
                        self.reader = Some(reader)
                    }
                }
                self.stream(&bytes, Some(i));
                if self.jobs[i].results[j].is_none() {
                    if let Some(mut result) = task::take_job(pid) {
                        self.stream(&result.tail, Some(i));
                        result.tail = Vec::new();
                        self.jobs[i].results[j] = Some(result);
                    }
                }
            }
            let job = &self.jobs[i];
            if job.results.iter().any(Option::is_none) {
                continue;
            }
            let job = self.jobs.remove(i);
            self.finish_screen(job.id());
            let mut status = 0;
            for result in job.results.into_iter().flatten() {
                if result.status != 0 {
                    status = result.status;
                }
                if result.overflow {
                    self.print(ERROR, "Output limit exceeded");
                }
                if !job.background {
                    self.wat.diagnostic(result.err.iter().copied());
                }
                self.print(ERROR, &String::from_utf8_lossy(&result.err));
            }
            if !job.partial.is_empty() {
                self.print(NORMAL, &job.partial);
            }
            if !job.background {
                self.status = status;
                if self.reader != self.shell {
                    self.reader = None;
                }
                tty::reply(shell, status);
            }
            if job.background || status != 0 {
                self.print(
                    if status == 0 { DIM } else { ERROR },
                    &format!("[{}] exit {}  {}", job.pids[0], status, job.line),
                );
            }
        }
        if self.foreground().is_some_and(|job| tty::stopped(&job.pids)) {
            self.suspend_job();
        }
        // A child's final stderr can still be queued when waitpid returns.
        if self.foreground().is_none() {
            if let Some(status) = self.wat.completed.take() {
                self.wat.finish(&self.last_line, &self.cwd, status);
            }
        }
        // A newly opened shell may need several polls before its first read.
        if let Some(line) = self.autostart {
            if self.foreground().is_some() || !self.input.is_empty() || !self.pending.is_empty() {
                self.autostart = None;
            } else if self.reader == Some(shell)
                && tty::submit(shell, Some(format!("{line}\n").as_bytes()))
            {
                self.autostart = None;
                self.reader = None;
                self.shell_line(line);
            }
        }
        self.scratch = bytes;
        false
    }
    fn list(&self, dir: &str, disk: Disk) -> Result<Vec<String>, &'static str> {
        Ok(match dir {
            "/data" => disk?.list("")?,
            _ if dir.starts_with("/data/") => disk?.list(&dir[6..])?,
            _ => crate::home::with(|fs| fs.list(&fs.walk("/", dir, 1000, true)?, 1000))
                .map_err(|_| "No such directory or permission denied")?
                .into_iter()
                .map(|(name, _, kind)| if kind == 4 { format!("{name}/") } else { name })
                .collect(),
        })
    }
    fn service(&mut self, op: u64, b: &[u8], disk: Disk) -> Result<(), &'static str> {
        if op == COMMAND_END {
            let [status] = b else { return Err("Invalid shell status") };
            self.wat.completed = Some(*status);
            return Ok(());
        }
        if op == WATCH {
            let (background, pids) = job(b).ok_or("Invalid job")?;
            if !tty::children(self.shell.unwrap(), &pids) {
                return Err("Invalid child PID");
            }
            if background {
                self.print(DIM, &format!("[{}] started", pids[0]));
            }
            self.jobs.push(Job {
                partial: String::new(),
                results: (0..pids.len()).map(|_| None).collect(),
                pids,
                background,
                line: self.last_line.clone(),
            });
            return Ok(());
        }
        let arg = core::str::from_utf8(b).map_err(|_| "Invalid argument")?;
        match op {
            PREPARE => {
                if self.jobs.len() >= 8 {
                    return Err("Eight jobs already active");
                }
                tty::grant(
                    self.shell.unwrap(),
                    if arg.is_empty() {
                        None
                    } else {
                        disk.and_then(|d| d.grant(arg)).ok()
                    },
                );
            }
            VOLUME => {
                let label = crate::home::with(|fs| {
                    match arg {
                        "standby"=>{fs.sync()?;crate::drivers::power::request_blank();}
                        "sync" => fs.sync()?,
                        "mount" => {}
                        "mount /home" => fs.mount(true)?,
                        "umount /home" => fs.mount(false)?,
                        _ => match arg.split_whitespace().collect::<Vec<_>>().as_slice() {
                            ["mount","--bind",src,dest] => fs.bind(src,dest)?,
                            ["umount",dest] => fs.unbind(dest)?,
                            ["recover",src,dest] => fs.recover(src,dest)?,
                            ["give",id,name] => {
                                let uid=id.parse::<u32>().ok().filter(|id|(1000..=65534).contains(id)).ok_or(-22i64)?;
                                let path=fs.walk("/",name,1000,false)?;
                                if fs.stat(&path,1000)?.2!=1000 {return Err(-1);}
                                fs.chown(&path,uid,uid,0)?;
                                fs.sync()?;
                            }
                            _ =>return Err(-22),
                        },
                    }
                    Ok(fs.volumes())
                })
                .map_err(|_| "Check /home disk, open files and mount state")?;
                self.print(NORMAL, &label);
            }
            WAT => {
                self.wat.result = None;
                if self.wat.failure.is_some() {
                    self.wat.requested = true;
                } else {
                    self.print(DIM, "Wat: no failed command in this terminal.");
                }
            }
            CLEAR => self.lines.clear(),
            LIST | CD => {
                let items = self.list(arg, disk)?;
                if op == CD {
                    self.cwd = arg.into()
                } else {
                    self.print(NORMAL, &items.join("  "))
                }
            }
            PS => {
                self.print(DIM, "  PID  STATE      RING  PROGRAM");
                for p in task::snapshot().iter().filter(|p| p.state != "exited") {
                    self.print(
                        NORMAL,
                        &format!("{:>5}  {:<9}  {}     {}", p.pid, p.state, p.ring, p.name),
                    );
                }
            }
            HISTORY => {
                for i in 0..self.history.len() {
                    self.print(NORMAL, &format!("{:>3}  {}", i + 1, self.history[i]));
                }
            }

            JOBS => {
                if self.jobs.is_empty() {
                    self.print(DIM, "No active jobs");
                }
                for i in 0..self.jobs.len() {
                    self.print(
                        NORMAL,
                        &format!(
                            "[{}] {}{}",
                            self.jobs[i].id(),
                            if tty::stopped(&self.jobs[i].pids) {
                                "stopped  "
                            } else {
                                ""
                            },
                            self.jobs[i].line
                        ),
                    );
                }
            }
            KILL | FG | BG => {
                let id = arg.parse::<u32>().ok().ok_or("Expected a job PID")?;
                let job = self
                    .jobs
                    .iter_mut()
                    .find(|j| j.pids.contains(&id))
                    .ok_or("No such shell job")?;
                if op == KILL {
                    job.stop();
                } else {
                    tty::suspend(&job.pids, false);
                    job.background = op == BG;
                }
            }
            _ => return Err("Unsupported request"),
        }
        Ok(())
    }

    fn replace(&mut self, s: String) {
        self.input = s;
        self.edit.reset(self.input.len());
    }

    fn complete(&mut self, disk: Disk) {
        let start = self.input.rfind([' ', '|', '<', '>']).map_or(0, |i| i + 1);
        let partial = &self.input[start..];
        let mut choices = Vec::new();
        if !partial.contains('/') && (start == 0 || self.input[..start].trim_end().ends_with('|')) {
            choices.extend(BUILTINS.iter().map(|s| s.to_string()));
            choices.extend(self.list("/bin", disk).unwrap_or_default());
            choices.extend(self.list("/home/bin", disk).unwrap_or_default());
        } else {
            let prefix = partial.rfind('/').map_or("", |i| &partial[..=i]);
            for entry in self
                .list(&resolve(&self.cwd, prefix), disk)
                .unwrap_or_default()
            {
                choices.push(format!("{prefix}{entry}"));
            }
        }
        choices.retain(|s| s.starts_with(partial));
        if choices.len() == 1 {
            let suffix = if choices[0].ends_with('/') { "" } else { " " };
            let next = format!("{}{}{suffix}", &self.input[..start], choices[0]);
            if next.len() <= MAX_LINE {
                self.replace(next);
            }
        } else if !choices.is_empty() {
            self.print(DIM, &choices.join("  "));
        }
    }

    pub fn replay(&mut self, disk: Disk) -> bool {
        while self.reader.is_some() {
            let Some(key) = self.pending.pop_front() else {
                break;
            };
            if self.key(key, disk) {
                return true;
            }
        }
        false
    }

    pub fn key(&mut self, key: KeyEvent, disk: Disk) -> bool {
        use KeyEvent::*;
        if let Some(pid) = self.foreground().map(Job::id) {
            let reader = self
                .reader
                .filter(|&p| Some(p) != self.shell)
                .unwrap_or(pid);
            if let Some(settings) = tty::settings(reader) {
                if !settings.canonical()
                    && (!settings.isig() || !matches!(key, Interrupt | Control(0x1a)))
                {
                    if self.raw(reader, key) {
                        return false;
                    }
                }
                if settings.isig()
                    && matches!(key, Interrupt | Control(0x1a))
                    && tty::foreground_signal(pid, if key == Interrupt { 2 } else { 20 })
                {
                    self.reader = None;
                    self.pending.clear();
                    self.replace(String::new());
                    self.print(DIM, if key == Interrupt { "^C" } else { "^Z" });
                    return false;
                }
                if key == Control(0x1a) && settings.isig() {
                    self.suspend_job();
                    return false;
                }
            }
        }
        if key == Interrupt {
            self.pending.clear();
            if let Some(job) = self.foreground() {
                job.stop();
                self.print(ERROR, "^C");
            } else if let Some(pid) = self.reader {
                self.print(PROMPT, &format!("{}{}^C", self.prompt, self.input));
                self.prompt.clear();
                tty::submit(pid, None);
            }
            self.reader = None;
            self.replace(String::new());
            self.recall = None;
            self.scroll = 0;
            return false;
        }
        if key == PageUp {
            self.scroll = self.scroll.saturating_add(10);
            return false;
        }
        if key == PageDown {
            self.scroll = self.scroll.saturating_sub(10);
            return false;
        }
        if self.reader.is_none() {
            if self.pending.len() < MAX_LINE {
                self.pending.push_back(key);
            }
            return false;
        }
        self.scroll = 0;
        match key {
            Enter | Eof => {
                let pid = self.reader.take().unwrap();
                let mut line = core::mem::take(&mut self.input);
                self.edit.reset(0);
                self.recall = None;
                if self.shell == Some(pid) {
                    self.shell_line(&line);
                } else if (key == Enter || !line.is_empty())
                    && tty::settings(pid).is_some_and(|t| t.echo())
                {
                    let prefix = self
                        .jobs
                        .iter_mut()
                        .find(|j| !j.background)
                        .map(|j| core::mem::take(&mut j.partial))
                        .unwrap_or_default();
                    self.print(DIM, &format!("{prefix}{line}"));
                }
                if key == Enter {
                    line.push('\n')
                }
                tty::submit(pid, Some(line.as_bytes()));
            }
            Tab | Up | Down if self.reader != self.shell => {}
            Up if !self.history.is_empty() => {
                if self.recall.is_none() {
                    self.draft = self.input.clone();
                }
                let i = self.recall.unwrap_or(self.history.len()).saturating_sub(1);
                self.recall = Some(i);
                self.replace(self.history[i].clone());
            }
            Down => {
                if let Some(i) = self.recall {
                    self.recall = (i + 1 < self.history.len()).then_some(i + 1);
                    self.replace(
                        self.recall
                            .map_or_else(|| self.draft.clone(), |n| self.history[n].clone()),
                    );
                }
            }
            Escape => {
                self.recall = None;
                self.replace(String::new());
            }
            Tab => self.complete(disk),
            _ => {
                self.edit.key(&mut self.input, key, MAX_LINE);
            }
        }
        false
    }

    fn stop_jobs(&mut self) {
        for job in &self.jobs {
            job.stop();
            for &pid in &job.pids {
                task::take_job(pid);
            }
        }
        self.jobs.clear();
        self.screens.clear();
    }
    pub fn shutdown(&mut self) {
        self.stop_jobs();
        if let Some(pid) = self.shell.take() {
            task::kill_user(pid);
            task::take_job(pid);
        }
        self.wat.clear_tail();
        let epoch = self.wat.epoch.wrapping_add(1);
        *self = Self::new();
        self.wat.epoch = epoch;
    }

    fn row(fb: &mut Framebuffer, x: i32, y: i32, text: &str, color: u32, style: crate::gfx::controls::ControlStyle) {
        if style.is_compact() {
            let ink = match color { PROMPT => style.bright(), DIM => style.palette.muted, _ => style.palette.text };
            fb.draw_text(x,y,text,ink,false);
            return;
        }
        if color == PROMPT && text.starts_with("kui:") {
            if let Some((dir, cmd)) = text.split_once("$ ") {
                fb.draw_text(x, y, "kui", PROMPT, false);
                fb.draw_text(x + 24, y, &dir[3..], 0x94bce2, false);
                let end = x + dir.len() as i32 * 8;
                fb.draw_text(end, y, "$", 0xe8c888, false);
                fb.draw_text(end + 16, y, cmd, NORMAL, false);
                return;
            }
        }
        fb.draw_text(x, y, text, color, false);
    }
    pub fn draw(&mut self, fb: &mut Framebuffer, r: Rect, active: bool, style: crate::gfx::controls::ControlStyle) {
        let compact = style.is_compact();
        let face = fb.text_face();
        fb.set_text_face(if compact {
            TextFace::Terminal
        } else {
            TextFace::Bitmap
        });
        self.draw_contents(fb, r, active, style);
        fb.set_text_face(face);
    }
    fn draw_contents(&mut self, fb: &mut Framebuffer, r: Rect, active: bool, style: crate::gfx::controls::ControlStyle) {
        let compact = style.is_compact();
        let bg = if compact {style.plot()} else {0};
        if compact {style.well(fb,r,bg);} else {fb.fill_rect(r.x,r.y,r.w,r.h,bg);}
        let pitch = if compact && self.screens.is_empty() {17} else {18};
        let cols = ((r.w - 20) / 8).max(1) as usize;
        let rows = ((r.h - 16) / pitch).max(2) as usize;
        self.size = [
            rows as u16,
            cols as u16,
            (cols * 8) as u16,
            (rows * pitch as usize) as u16,
        ];
        if self.paint_screen(fb, r, cols, rows, active, bg) {
            return;
        }
        let count = |s: &String| s.len().max(1).div_ceil(cols);
        let total: usize = self.lines.iter().map(|(_, s)| count(s)).sum();
        self.scroll = self.scroll.min(total.saturating_sub(rows - 1));
        let end = total - self.scroll;
        let start = end.saturating_sub(rows - 1);
        let mut i = 0;
        let x = r.x + 10;
        let mut y = r.y + 8;
        for (ink, s) in &self.lines {
            let n = count(s);
            if i + n > start && i < end {
                for j in start.saturating_sub(i)..n.min(end - i) {
                    let part = &s[j * cols..((j + 1) * cols).min(s.len())];
                    Self::row(fb, x, y, part, *ink,style);
                    y += pitch;
                }
            }
            i += n;
        }
        if self.scroll > 0 {
            fb.draw_text_clipped(
                x,
                y,
                r.w - 20,
                &format!("{} rows back   PgDn to return", self.scroll),
                DIM,
                false,
            );
        } else {
            let prefix = if let Some(job) = self.foreground() {
                &job.partial
            } else {
                &self.prompt
            };
            let prefix = &prefix[prefix.len().saturating_sub(cols.saturating_sub(2))..];
            Self::row(
                fb,
                x,
                y,
                prefix,
                if self.foreground().is_some() {
                    NORMAL
                } else {
                    PROMPT
                },style,
            );
            if self.reader.is_none() {
                return;
            }
            if self
                .reader
                .and_then(tty::settings)
                .is_some_and(|term| !term.echo())
            {
                return;
            }
            let left = x + 8 * prefix.len() as i32;

            paint_field(
                fb,
                Rect::new(left - 6, y, r.x + r.w - left + 2, 16),
                &self.input,
                NORMAL,
                if compact {style.edit_colors()} else {(0x435e72,0xffffff,NORMAL)},
                Some(&self.edit),
                active,
            );
        }
    }
}
